//! What the index of a jump or call through a table can be: a range for each register, over all
//! blocks (deusex-web issue 3429).
//!
//! `jmp [r*4 + table]` has no more cases than were found when r's range is known there and each
//! entry in the range is one of them. The bound need not stand right before the jump: the C
//! runtime's memcpy masks edx once and jumps by it after three other tables.
//!
//! A range is an interval of signed 32-bit numbers. A branch narrows it as that branch reads the
//! comparison (jb unsigned, jl signed). It ends at any write not followed here, one to a part of
//! the register too (al, cl, dl and bl have ranges of their own); at a call, a divide, an
//! interpreter's step and an instruction the program may write to for every register, those a callee
//! keeps included; and at each block entered by something else than the branches seen (`entries`).
//!
//! **Cases nobody found.** Such a case runs in the interpreter, with anything in the registers,
//! and it may lead back to any block. Compiled code is entered again only at the blocks dispatch
//! keeps (codegen/kept.rs: a pc not in that list goes on in the interpreter to the next one that
//! is), whatever led there: a caller, an exception handler, longjmp, another chunk, the second
//! body of a function. So codegen asks again with exactly those as `entries` (`Kept::
//! recheck_tables`), and what holds then holds wherever compiled code gets to the jump, also when
//! another jump misses a case. Discovery, which only wants to know how far to read a table, asks
//! before that list exists.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use iced_x86::{
    Code as Op, ConditionCode, FlowControl, Instruction, InstructionInfoFactory, Mnemonic,
    OpAccess, OpKind, Register,
};

use crate::codegen::Steps;
use crate::memory::Memory;
use crate::{Block, BlockType, Instr, Module};

/// The values a register may have, as signed numbers, both ends included.
pub(crate) type Range = (i32, i32);
pub(crate) const ANY: Range = (i32::MIN, i32::MAX);

/// The longest table a range is believed for (as the scan's limit).
const LONGEST: i64 = 2048;

/// `lo..=hi`; anything where that wraps.
fn range(lo: i64, hi: i64) -> Range {
    match (i32::try_from(lo), i32::try_from(hi)) {
        (Ok(lo), Ok(hi)) if lo <= hi => (lo, hi),
        _ => ANY,
    }
}

/// The place in `State::vals` of the one word on the stack that is followed.
const CELL: usize = 8;
/// And of al; behind it cl, dl, bl.
const LOW: usize = 9;

#[derive(Clone, PartialEq)]
struct State {
    /// The registers', then `cell`'s, then the low bytes', 0 to 255 (`ANY` is that too).
    vals: [Range; LOW + 4],
    /// A word a comparison read, by its base register (esp, ebp) and offset; until any store.
    cell: Option<(usize, u32)>,
    /// The flags are those of comparing (the value at a place + .1) with .2.
    flags: Option<(usize, i32, i32)>,
}

const UNKNOWN: State = State {
    vals: [ANY; LOW + 4],
    cell: None,
    flags: None,
};

fn gpr32(r: Register) -> Option<usize> {
    r.is_gpr32().then(|| r.number())
}

/// Of al, cl, dl and bl: the register it is a part of.
fn low(r: Register) -> Option<usize> {
    (r.is_gpr8() && r.number() < 4).then(|| r.number())
}

/// The word on the stack operand `n` is.
fn cell(i: &Instruction, n: u32) -> Option<(usize, u32)> {
    (i.op_kind(n) == OpKind::Memory
        && matches!(i.memory_base(), Register::EBP | Register::ESP)
        && i.memory_index() == Register::None
        && !matches!(i.segment_prefix(), Register::FS | Register::GS)
        && i.memory_size().size() == 4)
        .then(|| (i.memory_base().number(), i.memory_displacement32()))
}

impl State {
    /// Where operand `n` is, if it is followed.
    fn place(&self, i: &Instruction, n: u32) -> Option<usize> {
        match i.op_kind(n) {
            OpKind::Register => {
                let r = i.op_register(n);
                gpr32(r).or_else(|| Some(LOW + low(r)?))
            }
            _ => cell(i, n).filter(|c| self.cell == Some(*c)).map(|_| CELL),
        }
    }

    fn value(&self, i: &Instruction, n: u32) -> Range {
        match i.op_kind(n) {
            OpKind::Immediate32 | OpKind::Immediate8to32 | OpKind::Immediate8 => {
                let v = i.immediate(n) as i32;
                (v, v)
            }
            _ => self.place(i, n).map_or(ANY, |p| self.vals[p]),
        }
    }

    /// What the low byte of register `r` can be. Two bounds that don't meet are of a path that never
    /// runs: only the byte's own then (deusex-web issue 3429).
    fn byte(&self, r: usize) -> Range {
        let (b, all) = (self.vals[LOW + r], self.vals[r]);
        let own = (b.0.max(0), b.1.min(0xff));
        if all.0 < 0 || all.1 > 0xff {
            return own;
        }
        let both = (own.0.max(all.0), own.1.min(all.1));
        if both.0 <= both.1 { both } else { own }
    }

    /// Nothing is known of the value at `p` any more, nor of its low byte.
    fn lose(&mut self, p: usize) {
        self.vals[p] = ANY;
        self.flags = self.flags.filter(|f| f.0 != p);
        if p < 4 {
            self.vals[LOW + p] = ANY;
            self.flags = self.flags.filter(|f| f.0 != LOW + p);
        }
        if p == CELL || self.cell.is_some_and(|c| c.0 == p) {
            self.cell = None;
            self.vals[CELL] = ANY;
            self.flags = self.flags.filter(|f| f.0 != CELL);
        }
    }

    /// The state where the conditional jump `i` goes, or where it goes on.
    fn after(&self, i: &Instruction, taken: bool) -> State {
        let mut s = self.clone();
        let Some((p, add, k)) = self.flags.filter(|_| i.is_jcc_short_or_near()) else {
            return s;
        };
        let mut i = *i;
        if !taken {
            i.negate_condition_code();
        }
        let (min, max) = (i32::MIN as i64, i32::MAX as i64);
        let (add, k) = (add as i64, k as i64);
        // The compared value as a signed number. What an unsigned comparison lets through is one
        // interval of those only if it is all below 2^31 or all from there on.
        let signed = [
            ConditionCode::l,
            ConditionCode::le,
            ConditionCode::ge,
            ConditionCode::g,
        ];
        let (lo, hi) = match i.condition_code() {
            // Of a byte that is its top bit.
            c if p >= LOW && signed.contains(&c) => return s,
            ConditionCode::b if k > 0 => (0, k - 1),
            ConditionCode::be if k >= 0 => (0, k),
            ConditionCode::ae if k < 0 => (k, -1),
            ConditionCode::a if k < -1 => (k + 1, -1),
            ConditionCode::l => (min, k - 1),
            ConditionCode::le => (min, k),
            ConditionCode::ge => (k, max),
            ConditionCode::g => (k + 1, max),
            ConditionCode::e => (k, k),
            _ => return s,
        };
        let now = range(lo - add, hi - add);
        let mut narrow = |p: usize| {
            let had = s.vals[p];
            let both = (had.0.max(now.0), had.1.min(now.1));
            if both.0 <= both.1 {
                s.vals[p] = both;
            }
        };
        narrow(p);
        // The register is its low byte.
        if let Some(r) = p.checked_sub(LOW)
            && self.vals[r].0 >= 0
            && self.vals[r].1 <= 0xff
        {
            narrow(r);
        }
        s
    }

    /// Takes in what another way here has; whether that changed anything. `widen`: an end that
    /// still moves goes all the way, so that a loop comes to an end.
    fn join(&mut self, o: &State, widen: bool) -> bool {
        let old = self.clone();
        for (a, b) in self.vals.iter_mut().zip(&o.vals) {
            if b.0 < a.0 {
                a.0 = if widen { i32::MIN } else { b.0 };
            }
            if b.1 > a.1 {
                a.1 = if widen { i32::MAX } else { b.1 };
            }
        }
        if self.flags != o.flags {
            self.flags = None;
        }
        if self.cell != o.cell {
            self.lose(CELL);
        }
        *self != old
    }
}

/// Whether nothing writes to any of `at`, and it starts in the program's own image. The loader
/// writes the functions' addresses to the import table, whether the program can or not. `writable`
/// says nothing of a DOS program's data: only its code counts.
pub(crate) fn readonly(module: &Module, mem: &Memory, at: std::ops::Range<u32>) -> bool {
    let Module::Windows(m) = module else {
        return false;
    };
    let overlaps = |w: &std::ops::Range<u32>| w.start < at.end && at.start < w.end;
    let image = |m: &runtime::Mapping| m.section && m.addr != 0 && m.contains(at.start);
    let import = |i: &crate::Import| overlaps(&(i.iat_addr..i.iat_addr.saturating_add(4)));
    let code = m.code_memory.contains(&at.start) && at.end <= m.code_memory.end;
    (code || !m.flat_dos)
        && !m.writable.iter().any(overlaps)
        && !m.imports.iter().any(import)
        && mem.mappings.vec().iter().any(image)
}

/// The addresses of the entries of `table` with an index in `index`: read-only ones, and at least
/// one.
pub(crate) fn entries(
    module: &Module,
    mem: &Memory,
    table: u32,
    (lo, hi): Range,
) -> Option<std::ops::Range<u32>> {
    if lo > hi {
        return None;
    }
    let (lo, hi) = (lo as i64, hi as i64);
    let at = |n: i64| u32::try_from(table as i64 + 4 * n).ok();
    let at = at(lo)?..at(hi + 1)?;
    (hi - lo < LONGEST && at.end as usize <= mem.bytes.len() && readonly(module, mem, at.clone()))
        .then_some(at)
}

/// Whether there can be code at `at`. Windows gives a program nothing below 64 KB, nor from 2 GB
/// on unless its exe says that it can take that (LARGE_ADDRESS_AWARE; tc doesn't know a DLL's
/// exe). Under a DOS extender it may be anywhere.
fn may_be_code(module: &Module, mem: &Memory, at: u32) -> bool {
    let Module::Windows(m) = module else {
        return true;
    };
    // 0x16 bytes into the PE header: IMAGE_FILE_HEADER's Characteristics.
    let small = || {
        let pe = mem.read::<u32>(m.headers.start + 0x3c);
        let flags = pe.saturating_add(m.headers.start + 0x16);
        m.headers.contains(&flags.saturating_add(1)) && mem.read::<u16>(flags) & 0x20 == 0
    };
    let high = m.is_dll || m.headers.len() < 0x40 || !small();
    m.flat_dos || m.code_memory.contains(&at) || at >= 0x1_0000 && (at < 0x8000_0000 || high)
}

/// Whether the entries of `table` with an index in `index` can't change and are all among
/// `targets`. One where no code can be is no case (MSVC's memcpy has such a word as entry 0 of a
/// table it reads from 1 on: the end of the code before the table).
pub(crate) fn reads_only(
    module: &Module,
    mem: &Memory,
    table: u32,
    index: Range,
    targets: &[u32],
) -> bool {
    entries(module, mem, table, index).is_some_and(|at| {
        at.step_by(4).all(|at| {
            let t = mem.read::<u32>(at);
            targets.contains(&t) || !may_be_code(module, mem, t)
        })
    })
}

/// Whether the program may write to `i`: compiled code then reads its operands from memory, or has
/// a second version of it (codegen/smc.rs), and none of that is in the instruction seen here.
pub(crate) fn rewritten(module: &Module, i: &Instruction) -> bool {
    let (at, end) = (i.ip32(), i.next_ip32());
    let Module::Windows(m) = module else {
        return true;
    };
    m.writable.iter().any(|w| w.start < end && at < w.end)
}

/// A jump or call through a pointer.
pub(crate) struct Site {
    pub at: u32,
    pub call: bool,
    /// For one through `[r*4 + table]`: the table, and what r can be.
    pub table: Option<(u32, Range)>,
}

struct Ranges<'a> {
    module: &'a Module,
    mem: &'a Memory,
    blocks: BTreeMap<u32, &'a [Instr]>,
    stepped: HashSet<u32>,
    info: InstructionInfoFactory,
}

/// The jumps and calls through a pointer that end a block. `entries`: see above; `targets`: the
/// known targets of the jump at an address.
pub(crate) fn sites<'a>(
    module: &'a Module,
    mem: &'a Memory,
    steps: Option<&Steps>,
    blocks: impl Iterator<Item = (u32, &'a Block)>,
    entries: HashSet<u32>,
    targets: impl Fn(u32) -> Option<&'a Vec<u32>>,
) -> Vec<Site> {
    let blocks: BTreeMap<u32, &[Instr]> = blocks
        .filter_map(|(at, b)| match &b.ty {
            BlockType::Instrs(is) if !is.is_empty() => Some((at, &is[..])),
            _ => None,
        })
        .collect();
    let code: Vec<_> = blocks.iter().map(|(&at, &is)| (at, is)).collect();
    let stepped = steps
        .filter(|_| Steps::apply_to(module))
        .map_or_else(HashSet::new, |s| s.of(&code, module.is_flat_dos()));
    let mut r = Ranges {
        module,
        mem,
        blocks,
        stepped,
        info: InstructionInfoFactory::new(),
    };
    let at = r.solve(entries, targets);
    let mut out = Vec::new();
    for (b, is) in r.blocks.clone() {
        let i = is.last().unwrap().iced;
        let call = i.flow_control() == FlowControl::IndirectCall;
        if !call && i.flow_control() != FlowControl::IndirectBranch {
            continue;
        }
        let index = (matches!(i.code(), Op::Jmp_rm32 | Op::Call_rm32)
            && i.op0_kind() == OpKind::Memory
            && i.memory_base() == Register::None
            && i.memory_index_scale() == 4
            && !rewritten(module, &i))
        .then(|| gpr32(i.memory_index()))
        .flatten();
        let table = index.map(|n| {
            let s = r.run(b, at[&b].clone(), false);
            (i.memory_displacement32(), s.vals[n])
        });
        let at = i.ip32();
        out.push(Site { at, call, table });
    }
    out
}

impl Ranges<'_> {
    /// What the byte operand 1 of `i` can be. Of a table read by a known index: its bytes.
    fn byte(&self, i: &Instruction, s: &State) -> Range {
        if i.op1_kind() == OpKind::Register
            && let Some(r) = low(i.op1_register())
        {
            return s.byte(r);
        }
        let index = match (i.memory_base(), i.memory_index()) {
            _ if i.op1_kind() != OpKind::Memory => None,
            (r, Register::None) => gpr32(r),
            (Register::None, r) if i.memory_index_scale() == 1 => gpr32(r),
            _ => None,
        };
        let bytes = || {
            let (lo, hi) = s.vals[index?];
            let table = i.memory_displacement32() as i64;
            let at = |n: i64| u32::try_from(table + n).ok();
            let at = at(lo as i64)?..at(hi as i64 + 1)?;
            let bytes = (self.mem.bytes).get(at.start as usize..at.end as usize)?;
            let known = at.len() as i64 <= LONGEST && readonly(self.module, self.mem, at);
            let (lo, hi) = (bytes.iter().min()?, bytes.iter().max()?);
            known.then_some((*lo as i32, *hi as i32))
        };
        bytes().unwrap_or((0, 0xff))
    }

    /// Runs `i`. `pushed`: what this block has pushed and not yet popped.
    fn step(&mut self, s: &mut State, i: &Instruction, pushed: &mut Vec<Range>) {
        use Mnemonic::*;
        let two = i.op_count() == 2;
        let a = (i.op_count() > 0).then(|| s.value(i, 0)).unwrap_or(ANY);
        let b = two.then(|| s.value(i, 1)).unwrap_or(ANY);
        let ((al, ah), (bl, bh)) = ((a.0 as i64, a.1 as i64), (b.0 as i64, b.1 as i64));
        let mut to = two.then(|| i.op0_register()).and_then(gpr32);
        let same = to.is_some() && i.op1_kind() == OpKind::Register && s.place(i, 1) == to;
        let mut byte = None;
        let new = match i.mnemonic() {
            Mov if low(i.op0_register()).is_some() => {
                // The register is known only if its other bytes, which stay, are zero.
                let full = i.op0_register().number();
                to = (s.vals[full].0 >= 0 && s.vals[full].1 <= 0xff).then_some(full);
                let new = self.byte(i, s);
                byte = Some((full, new));
                new
            }
            Mov => b,
            Movzx if i.code() == Op::Movzx_r32_rm8 => self.byte(i, s),
            Movzx if i.code() == Op::Movzx_r32_rm16 => (0, 0xffff),
            Xor | Sub if same => (0, 0),
            Add if two => range(al + bl, ah + bh),
            Sub if two => range(al - bh, ah - bl),
            // A side that isn't negative bounds the result.
            And if two => match (al >= 0, bl >= 0) {
                (true, true) => (0, a.1.min(b.1)),
                (true, false) => (0, a.1),
                (false, true) => (0, b.1),
                _ => ANY,
            },
            Shr if bl == bh && bl & 31 != 0 => match (bl & 31, al >= 0) {
                (n, true) => (a.0 >> n, a.1 >> n),
                (n, false) => (0, (u32::MAX >> n) as i32),
            },
            Inc | Dec | Neg | Pop => {
                to = s.place(i, 0).filter(|&p| p < CELL);
                match i.mnemonic() {
                    Inc => range(al + 1, ah + 1),
                    Dec => range(al - 1, ah - 1),
                    Neg => range(-ah, -al),
                    _ => pushed.pop().unwrap_or(ANY),
                }
            }
            _ => ANY,
        };
        let k = Some(b.0).filter(|_| two && b.0 == b.1);
        let compared = match (i.mnemonic(), k) {
            (Cmp, Some(k)) => {
                if s.place(i, 0).is_none()
                    && let Some(c) = cell(i, 0)
                {
                    s.lose(CELL);
                    s.cell = Some(c);
                }
                s.place(i, 0).map(|p| (p, 0, k))
            }
            (Sub, Some(k)) if !same => to.map(|p| (p, k, k)),
            _ => None,
        };
        let info = self.info.info(i);
        let writes = |a: OpAccess| {
            use OpAccess::*;
            !matches!(a, None | Read | CondRead | NoMemAccess)
        };
        let (mut esp, mut written) = (false, false);
        for u in info.used_registers().iter().filter(|u| writes(u.access())) {
            if let Some(r) = gpr32(u.register().full_register32()) {
                esp |= r == Register::ESP.number();
                written |= to == Some(r);
                s.lose(r);
            }
        }
        let stores = info.used_memory().iter().any(|m| writes(m.access()));
        if stores {
            s.lose(CELL);
        }
        if let Some(to) = to.filter(|_| written) {
            s.vals[to] = new;
        }
        if let Some((r, new)) = byte {
            s.vals[LOW + r] = new;
        }
        if i.rflags_modified() != 0 {
            s.flags = compared;
        }
        match i.stack_pointer_increment() {
            -4 if i.mnemonic() == Push => pushed.push(a),
            4 if i.mnemonic() == Pop && !stores && to != Some(4) => {}
            _ if esp || stores => pushed.clear(),
            _ => {}
        }
    }

    /// The state at the end of block `b`, after its last instruction or (`last` is false) before.
    fn run(&mut self, b: u32, mut s: State, last: bool) -> State {
        let is = self.blocks[&b];
        let mut pushed = Vec::new();
        for i in is[..is.len() - !last as usize].iter().map(|i| &i.iced) {
            use FlowControl::*;
            self.step(&mut s, i, &mut pushed);
            let branch = matches!(
                i.flow_control(),
                Next | UnconditionalBranch | ConditionalBranch | IndirectBranch | Return
            );
            // The handler of a divide error may go on behind it with other registers.
            let divides = matches!(i.mnemonic(), Mnemonic::Div | Mnemonic::Idiv);
            // A call, a trap, a step: what comes back has other registers.
            if !branch || divides || self.stepped.contains(&i.ip32()) || rewritten(self.module, i) {
                s = UNKNOWN;
                pushed.clear();
            }
        }
        s
    }

    /// The state at the start of each block.
    fn solve<'a>(
        &mut self,
        mut entries: HashSet<u32>,
        targets: impl Fn(u32) -> Option<&'a Vec<u32>>,
    ) -> HashMap<u32, State> {
        // Where a block leads, and for a conditional jump whether that is where it is taken.
        let mut ways: BTreeMap<u32, Vec<(u32, Option<bool>)>> = BTreeMap::new();
        for (&b, is) in &self.blocks {
            let i = &is.last().unwrap().iced;
            let near = (i.op0_kind() == OpKind::NearBranch32).then(|| i.near_branch32());
            let next = i.next_ip32();
            let to = match i.flow_control() {
                FlowControl::ConditionalBranch => {
                    let taken = near.map(|t| (t, Some(true)));
                    taken.into_iter().chain([(next, Some(false))]).collect()
                }
                FlowControl::UnconditionalBranch => near.map(|t| (t, None)).into_iter().collect(),
                FlowControl::IndirectBranch => {
                    let to = targets(i.ip32()).into_iter().flatten();
                    to.map(|&t| (t, None)).collect()
                }
                FlowControl::Return => Vec::new(),
                FlowControl::Call => {
                    entries.extend(near);
                    vec![(next, None)]
                }
                _ => vec![(next, None)],
            };
            ways.insert(b, to);
        }
        let mut at: HashMap<u32, (State, u32)> = HashMap::new();
        let mut todo: BTreeSet<u32> = BTreeSet::new();
        let mut enter: Vec<u32> = entries.into_iter().collect();
        while !enter.is_empty() {
            for b in enter.drain(..).filter(|b| self.blocks.contains_key(b)) {
                at.insert(b, (UNKNOWN, 0));
                todo.insert(b);
            }
            while let Some(b) = todo.pop_first() {
                let s = self.run(b, at[&b].0.clone(), true);
                let last = self.blocks[&b].last().unwrap().iced;
                for &(t, side) in ways[&b].iter().filter(|w| self.blocks.contains_key(&w.0)) {
                    let new = side.map_or_else(|| s.clone(), |side| s.after(&last, side));
                    let changed = match at.get_mut(&t) {
                        Some((old, n)) => {
                            let changed = old.join(&new, *n > 30);
                            *n += changed as u32;
                            changed
                        }
                        None => at.insert(t, (new, 0)).is_none(),
                    };
                    if changed {
                        todo.insert(t);
                    }
                }
            }
            // Blocks nothing leads to.
            enter.extend(self.blocks.keys().filter(|b| !at.contains_key(b)));
        }
        at.into_iter().map(|(b, (s, _))| (b, s)).collect()
    }
}
