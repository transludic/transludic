//! esp tracking and register liveness at calls. `Stack`'s summaries are used by codegen:
//! `clobbers`, the registers each function may change, decides which registers function mode
//! reloads after a call (regmask::writes, on by default; TC_REGMASK=0 turns it off). The
//! rest, `Live` and the statistics (TC_DATAFLOW_STATS=1), isn't used by codegen yet: it is
//! toward lifting [esp+x] locals in frame-pointer-less functions and reloading only live
//! registers after calls.
//!
//! - `Stack` (forward): esp and ebp as offsets from esp at entry, and which registers still
//!   hold their entry value, also through push/pop: a register popped from the slot it was
//!   pushed to is restored. A function's summary is its stack cleanup (`ret N`, only if esp is
//!   known and back at the return address at every ret and tail jump) and the registers it may
//!   change. A call to anything without a cleanup (indirect calls, imports) leaves esp unknown
//!   unless `add esp, N` follows (cdecl). Assumes stores not addressed by esp, or by ebp while
//!   it holds a stack address, don't hit the slots of saved registers.
//! - `Live` (backward): liveness of eax..edi (not esp; flags are ignored). A function's
//!   summary is the registers it reads before writing them, not counting prologue pushes of
//!   registers it preserves. At a call site, the registers live after the call that the callee
//!   may change are the ones a reload has to restore.
//!
//! Summaries are iterated over the module to a fixed point. Unknown callees read and change
//! every register; the "abi" row assumes instead that they read ecx/edx, change eax/ecx/edx,
//! and pop what was pushed for them (`St::args`) unless the caller pops it (`caller_pops`
//! looks further). Liveness is an upper bound: calls kill nothing (except ABI-volatile
//! registers at unknown callees in the "abi" row). A function split into chunks (func::MAX_FUNC_BLOCKS) is analyzed whole.

use super::dataflow::{self, Analysis, Cfg};
use super::frame::{stores, writes};
use super::func::{CallTarget, Func, Partition, near_target, resolve_call};
use crate::{Block, Instr};
use iced_x86::{FlowControl, InstructionInfoFactory, Mnemonic, OpAccess, OpKind, Register as R};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::convert::Infallible;

/// Register sets as bit masks: eax ecx edx ebx (esp) ebp esi edi.
const ALL: u8 = 0b1110_1111;
const SAVED: u8 = 0b1110_1000; // ebx ebp esi edi
const VOLATILE: u8 = 0b0000_0111; // eax ecx edx

fn bit(r: R) -> u8 {
    let n = (r.full_register32() as u32).wrapping_sub(R::EAX as u32);
    if n < 8 { (1 << n) & ALL } else { 0 }
}

#[derive(Clone, Copy, PartialEq)]
struct Summary {
    cleanup: Option<u16>,
    clobbers: u8,
    inputs: u8,
}

struct Module<'a> {
    blocks: &'a HashMap<u32, Block>,
    jump_targets: &'a HashMap<u32, Vec<u32>>,
    incomplete_jumps: &'a std::collections::HashSet<u32>,
    sums: HashMap<u32, Summary>,
    abi: bool,
    /// Take an unknown callee's stack cleanup to be the arguments pushed for it (as the
    /// compiler did); set with `abi`, and for `clobbers`.
    guess: bool,
}

impl<'a> Module<'a> {
    /// The summary of a call's target, if it is a function of this module.
    fn callee(&self, i: &Instr) -> Option<Summary> {
        match resolve_call(
            self.blocks,
            near_target(&i.iced).filter(|_| i.hint.is_none())?,
        ) {
            CallTarget::Code(c) => self.sums.get(&c).copied(),
            CallTarget::Builtin(_) => None,
        }
    }

    /// What the call at `i` may do: its summary, a builtin's (system calls keep ebx, esi, edi
    /// and ebp, except the ones restoring whole register contexts), or an unknown callee's.
    fn effect(&self, i: &Instr) -> Summary {
        if let Some(s) = self.callee(i) {
            return s;
        }
        let name = i.hint.as_deref().or_else(|| {
            match near_target(&i.iced).map(|t| resolve_call(self.blocks, t)) {
                Some(CallTarget::Builtin(h)) => Some(h),
                _ => None,
            }
        });
        match name {
            Some(n) if !self.abi => Summary {
                cleanup: None,
                clobbers: super::regmask::builtin_writes(n) & ALL,
                inputs: ALL,
            },
            _ => self.unknown(),
        }
    }

    fn unknown(&self) -> Summary {
        let (clobbers, inputs) = if self.abi {
            (VOLATILE, 0b110)
        } else {
            (ALL, ALL)
        };
        Summary {
            cleanup: None,
            clobbers,
            inputs,
        }
    }

    /// The instruction after code[k], following a fall-through into the next block.
    fn next(&self, code: &'a [Instr], k: usize) -> Option<(&'a [Instr], usize)> {
        if k + 1 < code.len() {
            return Some((code, k + 1));
        }
        match &self.blocks.get(&code[k].next_ip().to_addr())?.ty {
            crate::BlockType::Instrs(i) if !i.is_empty() => Some((i, 0)),
            _ => None,
        }
    }

    /// Whether the caller pops the arguments of the call at code[k] (cdecl): `add esp, N`
    /// right after it; in the "abi" row also later, before anything else uses the stack, or
    /// MSVC's `pop ecx` right after the call.
    fn caller_pops(&self, code: &'a [Instr], k: usize) -> bool {
        let mut at = self.next(code, k);
        for n in 0..if self.guess { 32 } else { 1 } {
            let Some((c, j)) = at else { break };
            let x = &c[j].iced;
            let r0 = (x.op_kind(0) == OpKind::Register).then(|| x.op_register(0));
            match (x.mnemonic(), r0) {
                (Mnemonic::Add, Some(R::ESP)) => return true,
                (Mnemonic::Pop, Some(R::ECX)) if n == 0 && self.guess => return true,
                _ if x.flow_control() != FlowControl::Next
                    || x.stack_pointer_increment() != 0
                    || r0 == Some(R::ESP) =>
                {
                    return false;
                }
                _ => at = self.next(c, j),
            }
        }
        false
    }

    fn cfg<'f>(&self, f: &'f Func) -> Cfg<'f>
    where
        'a: 'f,
    {
        Cfg::new(f, self.blocks, self.jump_targets).with_incomplete(self.incomplete_jumps)
    }
}

// ---------------------------------------------------------------------------------------
// esp tracking and preserved registers

#[derive(Clone, PartialEq)]
struct St {
    esp: Option<i32>,
    ebp: Option<i32>,
    /// Registers holding their value at entry.
    orig: u8,
    /// Stack slots (offset, register bit) holding a register's entry value.
    saved: Vec<(i32, u8)>,
    /// Bytes pushed since the last call or `sub esp, N`, not counting pushes of registers
    /// holding their entry value (saves, and `push ecx` reserving a local). The "abi" row
    /// takes it as an unknown callee's stack cleanup; that is wrong for a stdcall callee with
    /// such an argument, which shows as esp other than 0 at a return.
    args: Option<i32>,
}

struct Stack<'m, 'a> {
    m: &'m Module<'a>,
    info: InstructionInfoFactory,
}

impl<'a> Stack<'_, 'a> {
    /// Run one instruction; why esp became unknown, if it did.
    fn step(&mut self, code: &'a [Instr], k: usize, s: &mut St) -> Option<&'static str> {
        let (i, had) = (&code[k], s.esp.is_some());
        let x = &i.iced;
        let m = x.mnemonic();
        let reg = |n: u32| (x.op_kind(n) == OpKind::Register).then(|| x.op_register(n));
        let imm = matches!(x.op_kind(1), OpKind::Immediate8to32 | OpKind::Immediate32)
            .then(|| x.immediate32() as i32);
        let addr = |base: Option<i32>| {
            base.filter(|_| x.memory_index() == R::None)
                .map(|b| b.wrapping_add(x.memory_displacement32() as i32))
        };
        // A store into the stack overwrites what it held. (ebp not known to point into the
        // stack, as in FPO code, is an ordinary register.)
        let base = match x.memory_base() {
            R::ESP => Some(s.esp),
            R::EBP => s.ebp.map(Some),
            _ => None,
        };
        if let Some(base) = base.filter(|_| stores(x)) {
            match addr(base) {
                Some(a) => {
                    let n = x.memory_size().size() as i32;
                    s.saved.retain(|&(o, _)| o + 4 <= a || a + n <= o);
                }
                None => s.saved.clear(),
            }
        }
        let (mut w_esp, mut w_ebp) = (false, false);
        if m == Mnemonic::Int || super::smc::in_site(x.ip32()) {
            // A DOS software interrupt (flat DOS programs) may change any register but esp, as
            // may an instruction the program rewrites (smc.rs).
            s.orig &= 1 << 4;
        }
        for u in self.info.info(x).used_registers() {
            if writes(u.access()) {
                s.orig &= !bit(u.register());
                w_esp |= u.register().full_register32() == R::ESP;
                w_ebp |= u.register().full_register32() == R::EBP;
            }
        }
        let restore = |s: &mut St, r: R, at: Option<i32>| {
            if at.is_some_and(|e| s.saved.contains(&(e, bit(r)))) {
                s.orig |= bit(r);
            }
        };
        let spi = x.stack_pointer_increment();
        match m {
            Mnemonic::Call => {
                let sum = self.m.callee(i);
                s.orig &= !self.m.effect(i).clobbers;
                let cdecl = self.m.caller_pops(code, k);
                let guess = s.args.filter(|_| self.m.guess).map(|n| n as u16);
                let cleanup = sum.and_then(|c| c.cleanup).or(cdecl.then_some(0)).or(guess);
                s.args = Some(0);
                if let Some(e) = s.esp {
                    s.saved.retain(|&(o, _)| o >= e);
                }
                s.esp = s.esp.zip(cleanup).map(|(e, n)| e + n as i32);
                if had && s.esp.is_none() {
                    return Some(if sum.is_some() {
                        "call to a function whose cleanup is unknown"
                    } else {
                        "indirect or import call"
                    });
                }
                return None;
            }
            Mnemonic::Ret => return None,
            Mnemonic::Leave => {
                restore(s, R::EBP, s.ebp);
                s.esp = s.ebp.map(|e| e + 4);
                s.ebp = None;
            }
            Mnemonic::Push => {
                if reg(0).is_none_or(|r| s.orig & bit(r) == 0) {
                    s.args = s.args.map(|n| n - spi);
                }
                s.esp = s.esp.map(|e| e + spi);
                if let Some(e) = s.esp {
                    s.saved.retain(|&(o, _)| o + 4 <= e || e - spi <= o);
                    match reg(0) {
                        // Only callee-saved registers: compilers push those to preserve them,
                        // but `push ecx` reserves a local, which may be written through a
                        // pointer before `pop ecx` frees it.
                        Some(r) if r.size() == 4 && s.orig & bit(r) & SAVED != 0 => {
                            s.saved.push((e, bit(r)))
                        }
                        _ => {}
                    }
                }
            }
            Mnemonic::Pop if reg(0).is_some_and(|r| r.size() == 4 && r != R::ESP) => {
                let r = reg(0).unwrap();
                s.args = None;
                restore(s, r, s.esp);
                if r == R::EBP {
                    s.ebp = None;
                }
                s.esp = s.esp.map(|e| e + spi);
            }
            _ if spi != 0 || m == Mnemonic::Enter => {
                s.esp = s.esp.map(|e| e + spi).filter(|_| m != Mnemonic::Enter);
                if w_ebp {
                    s.ebp = None;
                }
            }
            _ => {
                let esp = s.esp;
                if w_esp {
                    s.args = match m {
                        Mnemonic::Sub => Some(0),
                        Mnemonic::Add => s.args.filter(|&n| n == 0),
                        _ => None,
                    };
                    s.esp = match (m, reg(1)) {
                        (Mnemonic::Add, _) => s.esp.zip(imm).map(|(e, n)| e + n),
                        (Mnemonic::Sub, _) => s.esp.zip(imm).map(|(e, n)| e - n),
                        (Mnemonic::Mov, Some(R::EBP)) => s.ebp,
                        (Mnemonic::Lea, _) if x.memory_base() == R::ESP => addr(s.esp),
                        (Mnemonic::Lea, _) if x.memory_base() == R::EBP => addr(s.ebp),
                        _ => None,
                    };
                }
                if w_ebp {
                    s.ebp = match (m, reg(1)) {
                        (Mnemonic::Mov, Some(R::ESP)) => esp,
                        (Mnemonic::Lea, _) if x.memory_base() == R::ESP => addr(esp),
                        _ => None,
                    };
                }
            }
        }
        (had && s.esp.is_none()).then_some(match m {
            Mnemonic::And => "and esp",
            Mnemonic::Leave | Mnemonic::Mov => "esp from an unknown ebp",
            _ => "other write to esp",
        })
    }

    /// The function's stack cleanup and the registers it may change, from its converged states.
    fn summarize(&mut self, cfg: &Cfg<'a>, at: &HashMap<u32, St>) -> (Option<u16>, u8) {
        let (mut exits, mut clobbers) = (Vec::new(), 0u8);
        for (&b, s) in at {
            let (code, mut s) = (cfg.code(b), s.clone());
            for k in 0..code.len() {
                let x = &code[k].iced;
                if x.flow_control() == FlowControl::Return {
                    clobbers |= ALL & !s.orig;
                    let n = if x.op_count() == 1 {
                        x.immediate16()
                    } else {
                        0
                    };
                    exits.push((x.mnemonic() == Mnemonic::Ret && s.esp == Some(0)).then_some(n));
                }
                self.step(code, k, &mut s);
            }
            let last = code.last().unwrap();
            if last.iced.flow_control() == FlowControl::IndirectBranch
                && (!cfg.jump_targets.contains_key(&last.ip.to_addr())
                    || cfg.is_incomplete_jump(last.ip.to_addr()))
            {
                clobbers |= ALL & !s.orig | self.m.unknown().clobbers;
                exits.push(None);
            }
            for t in cfg
                .succs(b)
                .into_iter()
                .filter(|t| !cfg.f.blocks.contains(t))
            {
                let c = self.m.sums.get(&t).copied().unwrap_or(self.m.unknown());
                clobbers |= ALL & !s.orig | c.clobbers;
                exits.push(c.cleanup.filter(|_| s.esp == Some(0)));
            }
        }
        let cleanup = exits
            .first()
            .copied()
            .flatten()
            .filter(|_| exits.iter().all(|&e| e == exits[0]));
        (cleanup, clobbers)
    }
}

impl<'a> Analysis for Stack<'_, 'a> {
    type State = St;
    type Err = Infallible;

    fn transfer(&mut self, _: &Cfg, b: u32, s: &mut St) -> Result<(), Infallible> {
        let code: &'a [Instr] = match &self.m.blocks[&b].ty {
            crate::BlockType::Instrs(i) => i,
            _ => return Ok(()),
        };
        for k in 0..code.len() {
            self.step(code, k, s);
        }
        Ok(())
    }

    fn join(&mut self, into: &mut St, s: &St) -> Result<bool, Infallible> {
        let old = into.clone();
        into.esp = into.esp.filter(|&e| s.esp == Some(e));
        into.ebp = into.ebp.filter(|&e| s.ebp == Some(e));
        into.orig &= s.orig;
        into.saved.retain(|x| s.saved.contains(x));
        into.args = into.args.filter(|&n| s.args == Some(n));
        Ok(*into != old)
    }
}

// ---------------------------------------------------------------------------------------
// Liveness

struct Live<'m, 'a> {
    m: &'m Module<'a>,
    info: InstructionInfoFactory,
    /// Live at a return (and after a tail jump's callee returns).
    boundary: u8,
    /// Registers the function preserves: pushing them in the entry block before writing
    /// them is a save, not a use.
    preserved: u8,
    /// Per call site (with `Some`): registers live after it, and those of them it may change.
    calls: Option<Vec<(u8, u8)>>,
}

impl Live<'_, '_> {
    fn step(&mut self, i: &Instr, live: u8, save: bool) -> u8 {
        let x = &i.iced;
        let (mut uses, mut defs) = (0, 0);
        if x.mnemonic() == Mnemonic::Int || super::smc::in_site(x.ip32()) {
            uses = ALL;
        }
        for u in self.info.info(x).used_registers() {
            match u.access() {
                OpAccess::Write if u.register().size() == 4 => defs |= bit(u.register()),
                OpAccess::Read
                | OpAccess::CondRead
                | OpAccess::ReadWrite
                | OpAccess::ReadCondWrite => uses |= bit(u.register()),
                _ => {}
            }
        }
        if save {
            uses &= !bit(x.op_register(0));
        }
        if matches!(
            x.flow_control(),
            FlowControl::Call | FlowControl::IndirectCall
        ) {
            let c = self.m.callee(i);
            let c_or = c.unwrap_or(self.m.unknown());
            if let Some(calls) = &mut self.calls {
                calls.push((live, live & c_or.clobbers));
            }
            let kill = if c.is_none() && self.m.abi {
                VOLATILE
            } else {
                0
            };
            return live & !kill | c_or.inputs | uses;
        }
        live & !defs | uses
    }
}

impl Analysis for Live<'_, '_> {
    type State = u8;
    type Err = Infallible;

    fn transfer(&mut self, cfg: &Cfg, b: u32, live: &mut u8) -> Result<(), Infallible> {
        let code = cfg.code(b);
        let Some(last) = code.last() else {
            return Ok(());
        };
        if last.iced.flow_control() == FlowControl::Return {
            *live |= self.boundary;
        }
        if last.iced.flow_control() == FlowControl::IndirectBranch
            && (!cfg.jump_targets.contains_key(&last.ip.to_addr())
                || cfg.is_incomplete_jump(last.ip.to_addr()))
        {
            *live |= self.boundary | self.m.unknown().inputs;
        }
        for t in cfg
            .succs(b)
            .into_iter()
            .filter(|t| !cfg.f.blocks.contains(t))
        {
            *live |= self.boundary | self.m.sums.get(&t).unwrap_or(&self.m.unknown()).inputs;
        }
        // Prologue saves: pushes in the entry block of preserved registers not yet written.
        let mut saves = vec![false; code.len()];
        if b == cfg.f.entry {
            let mut written = 0;
            for (k, i) in code.iter().enumerate() {
                let r = i.iced.op_register(0);
                saves[k] = i.iced.mnemonic() == Mnemonic::Push
                    && i.iced.op_kind(0) == OpKind::Register
                    && r.size() == 4
                    && bit(r) & self.preserved & SAVED & !written != 0;
                if i.iced.mnemonic() == Mnemonic::Int || super::smc::in_site(i.iced.ip32()) {
                    written |= ALL;
                }
                for u in self.info.info(&i.iced).used_registers() {
                    if writes(u.access()) {
                        written |= bit(u.register());
                    }
                }
            }
        }
        for k in (0..code.len()).rev() {
            *live = self.step(&code[k], *live, saves[k]);
        }
        Ok(())
    }

    fn join(&mut self, into: &mut u8, s: &u8) -> Result<bool, Infallible> {
        let old = *into;
        *into |= s;
        Ok(*into != old)
    }
}

// ---------------------------------------------------------------------------------------
// Driver

/// Per function, the registers it may change (eax..edi, esp not included) as its caller sees
/// them: a register it saves with push and restores with pop before every ret counts as kept,
/// whatever its callees do. Unknown callees change every register (system calls: see
/// `effect`) and pop what was pushed for them; stores through pointers other than esp/ebp are
/// assumed to miss the saved registers' slots (tc TC_REGMASK=check verifies this at run
/// time). Chunked functions change everything. None if the summaries didn't converge.
pub fn clobbers(part: &Partition, blocks: &HashMap<u32, Block>) -> Option<HashMap<u32, u8>> {
    let sums = summaries(part, blocks, true)?;
    Some(sums.into_iter().map(|(e, s)| (e, s.1)).collect())
}

/// `clobbers`' summaries whole, for the facts census (tcir_facts.rs; nothing else reads them):
/// per function its stack cleanup (`ret N`'s N, None: unknown) and the registers it may change.
/// `guess`: take an unknown callee's cleanup to be the arguments pushed for it, as `clobbers`
/// does; without it only a callee whose caller pops right after the call gets one.
pub fn summaries(
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    guess: bool,
) -> Option<HashMap<u32, (Option<u16>, u8)>> {
    let mut m = Module {
        blocks,
        jump_targets: &part.jump_targets,
        incomplete_jumps: &part.incomplete_jumps,
        sums: HashMap::new(),
        abi: false,
        guess,
    };
    let init = St {
        esp: Some(0),
        ebp: None,
        orig: ALL,
        saved: Vec::new(),
        args: Some(0),
    };
    let chunk = |f: &Func| part.split.contains_key(&f.entry);
    for f in &part.funcs {
        let c = if chunk(f) { m.unknown().clobbers } else { 0 };
        m.sums.insert(
            f.entry,
            Summary {
                cleanup: None,
                clobbers: c,
                inputs: ALL,
            },
        );
    }
    for _ in 0..50 {
        let mut changed = false;
        for f in part.funcs.iter().filter(|f| !chunk(f)) {
            let cfg = m.cfg(f);
            let mut a = Stack {
                m: &m,
                info: InstructionInfoFactory::new(),
            };
            let Ok(at) = dataflow::forward(&cfg, &mut a, f.entry, init.clone());
            let (cleanup, clobbers) = a.summarize(&cfg, &at);
            let s = m.sums.get_mut(&f.entry).unwrap();
            changed |= (s.cleanup, s.clobbers) != (cleanup, clobbers);
            (s.cleanup, s.clobbers) = (cleanup, clobbers);
        }
        if !changed {
            let sums = m.sums.into_iter();
            return Some(sums.map(|(e, s)| (e, (s.cleanup, s.clobbers))).collect());
        }
    }
    None
}

fn is_fpo(code: &[Instr]) -> bool {
    let is = |k: usize, m: Mnemonic, ops: &[R]| {
        code.get(k).is_some_and(|i| {
            i.iced.mnemonic() == m
                && ops.iter().enumerate().all(|(n, &r)| {
                    i.iced.op_kind(n as u32) == OpKind::Register
                        && i.iced.op_register(n as u32) == r
                })
        })
    };
    !(is(0, Mnemonic::Push, &[R::EBP]) && is(1, Mnemonic::Mov, &[R::EBP, R::ESP]))
}

fn pct(a: usize, b: usize) -> String {
    format!("{a}/{b} ({:.1}%)", 100.0 * a as f64 / b.max(1) as f64)
}

/// Compute and log the statistics for a module.
pub fn stats(part: &Partition, blocks: &HashMap<u32, Block>) {
    let mut whole: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    for f in &part.funcs {
        whole
            .entry(*part.split.get(&f.entry).unwrap_or(&f.entry))
            .or_default()
            .extend(&f.blocks);
    }
    let funcs: Vec<Func> = whole
        .into_iter()
        .map(|(entry, blocks)| Func { entry, blocks })
        .collect();
    let init = St {
        esp: Some(0),
        ebp: None,
        orig: ALL,
        saved: Vec::new(),
        args: Some(0),
    };
    for abi in [false, true] {
        let mut m = Module {
            blocks,
            jump_targets: &part.jump_targets,
            incomplete_jumps: &part.incomplete_jumps,
            sums: HashMap::new(),
            abi,
            guess: abi,
        };
        // Optimistic start: every ret's immediate, nothing changed, nothing read.
        for f in &funcs {
            let rets: BTreeSet<u16> = m
                .cfg(f)
                .instrs()
                .filter(|(_, _, i)| i.iced.mnemonic() == Mnemonic::Ret)
                .map(|(_, _, i)| {
                    if i.iced.op_count() == 1 {
                        i.iced.immediate16()
                    } else {
                        0
                    }
                })
                .collect();
            let cleanup = rets.first().copied().filter(|_| rets.len() == 1);
            m.sums.insert(
                f.entry,
                Summary {
                    cleanup,
                    clobbers: 0,
                    inputs: 0,
                },
            );
        }
        let mut rounds = (0, 0);
        for round in 1..=30 {
            rounds.0 = round;
            let mut changed = false;
            for f in &funcs {
                let cfg = m.cfg(f);
                let mut a = Stack {
                    m: &m,
                    info: InstructionInfoFactory::new(),
                };
                let Ok(at) = dataflow::forward(&cfg, &mut a, f.entry, init.clone());
                let (cleanup, clobbers) = a.summarize(&cfg, &at);
                let s = m.sums.get_mut(&f.entry).unwrap();
                changed |= (s.cleanup, s.clobbers) != (cleanup, clobbers);
                (s.cleanup, s.clobbers) = (cleanup, clobbers);
            }
            if !changed {
                break;
            }
        }
        for round in 1..=30 {
            rounds.1 = round;
            let mut changed = false;
            for f in &funcs {
                let cfg = m.cfg(f);
                let preserved = !m.sums[&f.entry].clobbers;
                let mut a = Live {
                    m: &m,
                    info: InstructionInfoFactory::new(),
                    boundary: 0,
                    preserved,
                    calls: None,
                };
                let Ok(at) = dataflow::backward(&cfg, &mut a);
                let inputs = at.get(&f.entry).copied().unwrap_or(0);
                let s = m.sums.get_mut(&f.entry).unwrap();
                changed |= s.inputs != inputs;
                s.inputs = inputs;
            }
            if !changed {
                break;
            }
        }

        // Call sites, with everything live at returns.
        let mut calls = Vec::new();
        for f in &funcs {
            let cfg = m.cfg(f);
            let preserved = !m.sums[&f.entry].clobbers;
            let mut a = Live {
                m: &m,
                info: InstructionInfoFactory::new(),
                boundary: ALL,
                preserved,
                calls: None,
            };
            let Ok(at) = dataflow::backward(&cfg, &mut a);
            a.calls = Some(Vec::new());
            for &b in &f.blocks {
                let mut live = cfg
                    .succs(b)
                    .iter()
                    .filter(|t| f.blocks.contains(t))
                    .fold(0, |l, t| l | at.get(t).copied().unwrap_or(0));
                let Ok(()) = a.transfer(&cfg, b, &mut live);
            }
            calls.extend(a.calls.unwrap());
        }
        let n = calls.len();
        let live: u32 = calls.iter().map(|c| c.0.count_ones()).sum();
        let reload: u32 = calls.iter().map(|c| c.1.count_ones()).sum();
        let no_saved = calls.iter().filter(|c| c.1 & SAVED == 0).count();
        let sums = m.sums.values();
        log::info!(
            "dataflow: liveness ({}): {n} call sites, live after {:.2} avg, to reload {:.2} avg, none of ebx/esi/edi/ebp to reload at {}; functions preserving ebx/esi/edi/ebp: {}, avg inputs {:.2}; rounds {:?}",
            if abi {
                "abi: unknown callees read ecx/edx, change eax/ecx/edx, pop their pushed arguments"
            } else {
                "strict: unknown callees read and change all"
            },
            live as f64 / n.max(1) as f64,
            reload as f64 / n.max(1) as f64,
            pct(no_saved, n),
            pct(
                sums.clone().filter(|s| s.clobbers & SAVED == 0).count(),
                funcs.len()
            ),
            sums.map(|s| s.inputs.count_ones()).sum::<u32>() as f64 / funcs.len().max(1) as f64,
            rounds,
        );

        // esp at every instruction.
        let (mut known, mut fpo, mut fpo_acc, mut fpo_ok, mut acc, mut acc_ok, mut bad) =
            (0, 0, 0, 0, 0, 0, 0);
        // Calls at a known esp to callees without a known cleanup, and those after which
        // esp stays known.
        let (mut ucalls, mut ukept) = (0, 0);
        let mut lost: BTreeMap<&str, usize> = BTreeMap::new();
        for f in &funcs {
            let cfg = m.cfg(f);
            let mut a = Stack {
                m: &m,
                info: InstructionInfoFactory::new(),
            };
            let Ok(at) = dataflow::forward(&cfg, &mut a, f.entry, init.clone());
            let (mut all_known, mut accesses, mut resolved, mut why, mut bad_ret) =
                (at.len() == f.blocks.len(), 0, 0, None, false);
            for &b in &f.blocks {
                let Some(s) = at.get(&b) else { continue };
                let (code, mut s) = (cfg.code(b), s.clone());
                for k in 0..code.len() {
                    let x = &code[k].iced;
                    all_known &= s.esp.is_some();
                    bad_ret |= x.mnemonic() == Mnemonic::Ret && s.esp.is_some_and(|e| e != 0);
                    if (0..x.op_count()).any(|n| x.op_kind(n) == OpKind::Memory)
                        && x.memory_base() == R::ESP
                    {
                        accesses += 1;
                        resolved += s.esp.is_some() as usize;
                    }
                    let ucall = x.mnemonic() == Mnemonic::Call
                        && s.esp.is_some()
                        && m.callee(&code[k]).and_then(|c| c.cleanup).is_none();
                    if let Some(w) = a.step(code, k, &mut s) {
                        why.get_or_insert(w);
                    }
                    ucalls += ucall as usize;
                    ukept += (ucall && s.esp.is_some()) as usize;
                }
            }
            // A return at another esp means a wrong cleanup somewhere: count nothing as known.
            if bad_ret {
                (all_known, resolved, bad) = (false, 0, bad + 1);
                why = Some("return at esp other than 0");
            }
            known += all_known as usize;
            if !all_known {
                *lost
                    .entry(why.unwrap_or("paths merge with different esp"))
                    .or_default() += 1;
            }
            acc += accesses;
            acc_ok += resolved;
            if is_fpo(cfg.code(f.entry)) {
                fpo += 1;
                fpo_acc += (accesses > 0) as usize;
                fpo_ok += (accesses > 0 && accesses == resolved) as usize;
            }
        }
        log::info!(
            "dataflow: esp ({}): known everywhere in {}; first lost by {lost:?}; [esp+x] accesses resolved {}; FPO functions {fpo}, {} with [esp+x] accesses, all resolved in {}; stack cleanup known for {}; returns at esp other than 0 in {bad}; calls without a known cleanup after which esp stays known {}",
            if abi { "abi" } else { "strict" },
            pct(known, funcs.len()),
            pct(acc_ok, acc),
            fpo_acc,
            pct(fpo_ok, fpo_acc),
            pct(
                m.sums.values().filter(|s| s.cleanup.is_some()).count(),
                funcs.len()
            ),
            pct(ukept, ucalls),
        );
    }
}
