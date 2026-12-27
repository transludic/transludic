//! Function mode (`tc --functions`): translate each recovered x86 function into one Rust
//! function instead of one Rust function per basic block.
//!
//! Shape of the output, for a function whose entry block is at X:
//!
//! ```ignore
//! pub fn f_X(ctx: &mut Context, entry: u32) -> u32 {
//!     if ctx.depth >= runtime::max_depth() { return entry; } // see gen_wrapper
//!     ctx.depth += 1; let r = f_X_b(ctx, entry); ctx.depth -= 1; r
//! }
//! fn f_X_b(ctx: &mut Context, entry: u32) -> u32 {
//!     let mut regs = Regs::entry(&ctx.cpu.regs); // registers and flags live in locals
//!     let mut flags = LFlags::from_flags(ctx.cpu.flags);
//!     let mut pc = entry;
//!     loop {
//!         match pc {
//!             0x... => { ...block...; pc = <successor>; }
//!             _ => { regs.spill(&mut ctx.cpu.regs); return ctx.dispatch_cold(pc); }
//!         }
//!     }
//! }
//! ```
//!
//! - The function returns the address its `ret` popped, i.e. where the guest continues.
//! - A direct call is a Rust call. The caller compares the returned address with the one it
//!   pushed; on a mismatch (exceptions, longjmp) it returns that address upward, and the
//!   trampoline (`Context::enter_func`) eventually dispatches it.
//! - Registers are spilled to `ctx` around calls and exits. Flags are not spilled at call/ret
//!   (dead by ABI) except DF, so LLVM can delete flag computations nothing reads.
//! - That dispatcher form is the fallback. Functions whose control flow is reducible are
//!   emitted as structured Rust (loops, labeled blocks, ifs) instead; see structure.rs and
//!   gen_structured (TC_STRUCT=0 turns it off).
//! - A block that branches to itself becomes an inner `loop`, so simple loops never go
//!   through the `match`.
//! - MMX registers become locals too in functions that use them.
//! - x87: when a function's stack depth is statically consistent (it starts empty, as the
//!   ABI requires at calls), st(i) becomes the local f{depth-1-i}. Values cross to the
//!   dynamic stack in ctx only around builtin calls, float returns and `ret`, and between
//!   the chunks of a split function (which share the whole function's plan). Functions
//!   that don't analyze cleanly keep using ctx.cpu.fpu.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use iced_x86::{FlowControl, Mnemonic, OpKind};

use super::CodeGen;
use super::dataflow::{self, Analysis, Cfg};
use crate::{Block, BlockType, Instr};

#[path = "refused.rs"]
pub(super) mod refused;

pub struct Func {
    pub entry: u32,
    pub blocks: BTreeSet<u32>,
}

pub struct Partition {
    pub jump_targets: HashMap<u32, Vec<u32>>,
    /// Jump-table dispatches in `jump_targets` whose target list is incomplete (trimmed against
    /// a suspected neighbour): their fallback exit to the runtime dispatcher (and interpreter if
    /// the target is not a kept entry) is reachable (H181/H182, H251).
    pub incomplete_jumps: HashSet<u32>,
    pub funcs: Vec<Func>,
    /// block address -> entry of the function that dispatch uses for it
    pub owner: BTreeMap<u32, u32>,
    /// total block instances emitted, counting blocks shared by several functions
    pub emitted_blocks: usize,
    /// Chunks of functions too big to compile as one (see MAX_FUNC_BLOCKS): chunk entry ->
    /// the entry of the function it was split from.
    pub split: HashMap<u32, u32>,
}

/// Larger functions are split into consecutive chunks, each compiled as its own function,
/// except for compact IR switches below and, with --target native, every function lowered to
/// IR. rustc's time grows faster than linearly with function size (SoftDrv's 2127-block
/// DrawComplexSurface took 20+ minutes on its own; opt and llc take its IR whole in under a
/// minute), and in a browser a large body with many entries has more locals than its first
/// compiler tier's frames bear. A split function costs run time: a chunk can't be structured,
/// a jump into another chunk goes through the trampoline, and the first one after a call
/// unwinds every caller, which resumes mid-function. (The trampoline also serves interrupts: a
/// loop without calls in one function isn't interrupted, whatever its size.) Render's OccludeBsp
/// has 485 blocks.
pub(super) const MAX_FUNC_BLOCKS: usize = 500;

/// TC_CALL_PROFILE=1: count calls at run time (runtime::call_profile).
pub(super) fn call_profile_on() -> bool {
    std::env::var_os("TC_CALL_PROFILE").is_some()
}

/// Whether a flat DOS function loads ds (mov ds,r/m; pop ds; lds): Watcom's startup points ds
/// at the environment's selector to scan it (Intel SDM: ds is the default segment of every
/// access not through esp/ebp), so that function's ds-relative accesses must add the base.
pub(super) fn loads_ds(f: &Func, blocks: &HashMap<u32, Block>) -> bool {
    f.blocks
        .iter()
        .filter_map(|a| blocks.get(a).and_then(instrs))
        .flatten()
        .any(|i| {
            let i = &i.iced;
            i.mnemonic() == Mnemonic::Lds
                || matches!(i.mnemonic(), Mnemonic::Mov | Mnemonic::Pop)
                    && i.op_count() >= 1
                    && i.op0_kind() == iced_x86::OpKind::Register
                    && i.op0_register() == iced_x86::Register::DS
        })
}

pub(super) fn instrs(block: &Block) -> Option<&[Instr]> {
    match &block.ty {
        BlockType::Instrs(i) => Some(i),
        _ => None,
    }
}

pub(super) fn near_target(instr: &iced_x86::Instruction) -> Option<u32> {
    match instr.op0_kind() {
        OpKind::NearBranch32 => Some(instr.near_branch32()),
        OpKind::NearBranch16 => Some(instr.near_branch16() as u32),
        // 64-bit code: code lives below 4 GB.
        OpKind::NearBranch64 => Some(instr.near_branch64() as u32),
        _ => None,
    }
}

/// Intra-procedural successors and direct call targets of a block. `jump_targets` gives the
/// switch-table targets of indirect jumps, when gather found the table, and the other targets
/// of a direct branch the program retargets (State::add_smc_retarget_edges).
pub(super) fn edges(
    block: &[Instr],
    jump_targets: &HashMap<u32, Vec<u32>>,
) -> (Vec<u32>, Vec<u32>) {
    let last = block.last().unwrap();
    let next = last.next_ip().to_addr();
    let mut succ = Vec::new();
    let mut calls = Vec::new();
    for instr in block {
        if instr.iced.mnemonic() == Mnemonic::Call && instr.hint.is_none() {
            if let Some(t) = near_target(&instr.iced) {
                calls.push(t);
            }
        }
    }
    match last.iced.flow_control() {
        FlowControl::Next | FlowControl::Call | FlowControl::IndirectCall => succ.push(next),
        FlowControl::ConditionalBranch => {
            succ.extend(near_target(&last.iced));
            succ.push(next);
            succ.extend(jump_targets.get(&last.ip.to_addr()).into_iter().flatten());
        }
        FlowControl::UnconditionalBranch => {
            succ.extend(near_target(&last.iced));
            succ.extend(jump_targets.get(&last.ip.to_addr()).into_iter().flatten());
        }
        FlowControl::IndirectBranch => {
            if let Some(t) = jump_targets.get(&last.ip.to_addr()) {
                succ.extend(t.iter().copied());
            }
        }
        FlowControl::Interrupt if last.iced.mnemonic() == Mnemonic::Int => succ.push(next),
        _ => {}
    }
    (succ, calls)
}

/// Addresses from --entry-points-file, with --force-entries: function entries even when a block
/// falls or jumps into them, so an indirect jump the translator didn't resolve can still reach
/// them at run time (a jump-table target inside a function, e.g. msvcr71's memcpy indexing its
/// tail table with a negative count). Opt-in: other programs' entries files (Duke Nukem 3D's)
/// list addresses discovery missed, which needn't become separate functions.
pub static FORCED_ENTRIES: std::sync::OnceLock<Vec<u32>> = std::sync::OnceLock::new();

/// A jump from one chunk of a switch into the other unwinds every guest
/// caller to the trampoline. Keep a compact table together if the arms
/// across the normal cut explain the extra blocks. Bound LLVM's work by
/// both block and instruction count, even for very large tables.
fn compact_switch(f: &Func, blocks: &HashMap<u32, Block>, succs: &BTreeMap<u32, Vec<u32>>) -> bool {
    let n = f.blocks.len();
    if !(MAX_FUNC_BLOCKS + 1..=MAX_FUNC_BLOCKS * 3 / 2).contains(&n) {
        return false;
    }
    let cut = *f.blocks.iter().nth(n.div_ceil(2)).unwrap();
    let mut insns = 0;
    let mut spans = false;
    let mut back = Vec::new();
    for &pc in &f.blocks {
        let is = instrs(&blocks[&pc]).unwrap();
        insns += is.len();
        if insns > 4096 {
            return false;
        }
        let next = &succs[&pc];
        if pc >= cut {
            back.extend(next.iter().copied().filter(|&t| t < cut));
        }
        if is.last().unwrap().iced.flow_control() == FlowControl::IndirectBranch {
            // Unresolved tail jumps have no local successors. They
            // remain dispatches, with a depth check on the target.
            let across = next
                .iter()
                .copied()
                .filter(|&t| (t < cut) != (pc < cut) && f.blocks.contains(&t))
                .collect::<BTreeSet<_>>();
            spans |= across.len() >= (n - MAX_FUNC_BLOCKS).max(32);
        }
    }
    if !spans {
        return false;
    }
    // Preserve trampoline interrupt checks on cycles spanning the cut.
    // A shared epilogue below the cut is fine if it cannot re-enter the
    // upper half. Loops entirely in one half keep their usual checks.
    let mut seen = BTreeSet::new();
    while let Some(pc) = back.pop() {
        if f.blocks.contains(&pc) && seen.insert(pc) {
            if pc >= cut {
                return false;
            }
            back.extend(succs[&pc].iter().copied());
        }
    }
    true
}

#[cfg(test)]
pub fn partition(
    blocks: &HashMap<u32, Block>,
    jump_targets: &HashMap<u32, Vec<u32>>,
    module_entry: u32,
    extra_entries: &[u32],
) -> Partition {
    partition_selected(
        blocks,
        jump_targets,
        module_entry,
        extra_entries,
        |_| false,
        |_| false,
        None,
    )
}

/// `whole`: the functions that stay whole at any size, unless `limit` sets one.
pub(super) fn partition_selected(
    blocks: &HashMap<u32, Block>,
    jump_targets: &HashMap<u32, Vec<u32>>,
    module_entry: u32,
    extra_entries: &[u32],
    wants_ir: impl Fn(u32) -> bool,
    whole: impl Fn(&Func) -> bool,
    limit: Option<usize>,
) -> Partition {
    let mut succs: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut has_pred: BTreeSet<u32> = BTreeSet::new();
    let mut entries: BTreeSet<u32> = BTreeSet::new();
    for (&addr, block) in blocks {
        let Some(instrs) = instrs(block) else {
            continue;
        };
        let (s, c) = edges(instrs, jump_targets);
        for &t in &s {
            if t != addr {
                has_pred.insert(t);
            }
        }
        for t in c {
            if matches!(blocks.get(&t).map(|b| &b.ty), Some(BlockType::Instrs(_))) {
                entries.insert(t);
            }
        }
        succs.insert(addr, s);
    }
    if succs.contains_key(&module_entry) {
        entries.insert(module_entry);
    }
    for &addr in FORCED_ENTRIES
        .get()
        .into_iter()
        .flatten()
        .chain(extra_entries)
    {
        if succs.contains_key(&addr) {
            entries.insert(addr);
        }
    }
    for &addr in succs.keys() {
        if !has_pred.contains(&addr) {
            entries.insert(addr);
        }
    }
    // An entry that is a jmp thunk (incremental linking: exports, vtables and calls all point
    // at thunks) stands for the thunk's target: make that a function of its own, or every
    // thunk's function would absorb the body behind it, and the bodies it tail-jumps into.
    let thunk_targets: Vec<u32> = entries
        .iter()
        .filter_map(|&e| match resolve_call(blocks, e) {
            CallTarget::Code(real) if real != e && succs.contains_key(&real) => Some(real),
            _ => None,
        })
        .collect();
    entries.extend(thunk_targets);

    let mut funcs = Vec::new();
    let mut assigned: BTreeSet<u32> = BTreeSet::new();
    let mut pending: Vec<u32> = entries.iter().copied().collect();
    loop {
        for entry in std::mem::take(&mut pending) {
            let mut set = BTreeSet::new();
            let mut stack = vec![entry];
            while let Some(b) = stack.pop() {
                if !succs.contains_key(&b) || !set.insert(b) {
                    continue;
                }
                for &t in &succs[&b] {
                    // Jumping to another function's entry is a tail call, not part of this one.
                    if t == entry || !entries.contains(&t) {
                        stack.push(t);
                    }
                }
            }
            assigned.extend(set.iter().copied());
            funcs.push(Func { entry, blocks: set });
        }
        // Blocks only reachable from unreachable cycles: root a function at the lowest one.
        match succs.keys().find(|a| !assigned.contains(a)) {
            Some(&a) => {
                entries.insert(a);
                pending.push(a);
            }
            None => break,
        }
    }
    let mut split = HashMap::new();
    let mut chunks = Vec::new();
    let mut new_entries = Vec::new();
    let max = limit.unwrap_or(MAX_FUNC_BLOCKS);
    funcs.retain(|f| {
        if f.blocks.len() <= max
            || (limit.is_none()
                && (whole(f)
                    || (f.blocks.iter().copied().all(&wants_ir)
                        && compact_switch(f, blocks, &succs))))
        {
            return true;
        }
        let all: Vec<u32> = f.blocks.iter().copied().collect();
        // Chunks of equal size (the largest function body is what LLVM and wasm tiers mind).
        let size = all.len().div_ceil(all.len().div_ceil(max));
        for c in all.chunks(size) {
            // A chunk is named by (and dispatched through) the function's own entry if it has
            // it, else by its first block that isn't some other function's (or chunk's) entry.
            // Blocks
            // that are other functions' entries are reached through those functions.
            let name = if c.contains(&f.entry) {
                Some(f.entry)
            } else {
                c.iter()
                    .copied()
                    .find(|b| !entries.contains(b) && !new_entries.contains(b))
            };
            let Some(name) = name else { continue };
            new_entries.push(name);
            split.insert(name, f.entry);
            chunks.push(Func {
                entry: name,
                blocks: c.iter().copied().collect(),
            });
        }
        false
    });
    entries.extend(new_entries);
    funcs.extend(chunks);
    funcs.sort_by_key(|f| f.entry);

    let mut owner = BTreeMap::new();
    let mut emitted_blocks = 0;
    for f in &funcs {
        emitted_blocks += f.blocks.len();
        for &b in &f.blocks {
            let o = if entries.contains(&b) { b } else { f.entry };
            owner.entry(b).or_insert(o);
            if entries.contains(&b) {
                owner.insert(b, b);
            }
        }
    }
    Partition {
        jump_targets: jump_targets.clone(),
        incomplete_jumps: HashSet::new(),
        funcs,
        owner,
        emitted_blocks,
        split,
    }
}

/// The blocks of `f` that a jump from a block of it at or after them targets (its loop heads).
/// A flat DOS program serves interrupts at each (gen_func_block_code), so x87cw counts a
/// function with one as one that can change the control word.
pub fn loop_heads(
    f: &Func,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
) -> std::collections::HashSet<u32> {
    let code = pieces(f, blocks);
    back_edges(&code, part).map(|(_, t)| t).collect()
}

/// The code of `f` by the blocks it has in the IR. front::tcfn::form starts a block after each
/// call, trap and repeated string instruction inside a block of tc's, and where two of them start
/// at one address it keeps the first, from the lowest of tc's blocks (the entry's before all): a
/// jump to that address goes to the kept one, which may run on past the end of tc's block there,
/// and jump back to itself (deusex-web issue 3037). So what is said about a function's loops
/// goes by these.
pub(super) fn pieces<'a>(f: &Func, blocks: &'a HashMap<u32, Block>) -> BTreeMap<u32, &'a [Instr]> {
    let ends = |i: &Instr| {
        matches!(
            i.iced.flow_control(),
            FlowControl::Call | FlowControl::IndirectCall
        ) || crate::front::tcfn::is_trap(&i.iced)
            || crate::front::tcfn::is_rep_string(&i.iced)
    };
    let mut order: Vec<u32> = f.blocks.iter().copied().collect();
    order.sort_by_key(|&b| (b != f.entry, b));
    let mut code = BTreeMap::new();
    for b in order {
        let mut at = b;
        let mut rest = blocks.get(&b).and_then(instrs).unwrap_or(&[]);
        while !rest.is_empty() {
            let n = rest.iter().position(&ends).map_or(rest.len(), |k| k + 1);
            let (piece, after) = rest.split_at(n);
            code.entry(at).or_insert(piece);
            at = piece[n - 1].next_ip().to_addr();
            rest = after;
        }
    }
    code
}

/// The jumps back in `code` (`pieces`), as the block each is in and the loop head it goes to.
pub(super) fn back_edges(
    code: &BTreeMap<u32, &[Instr]>,
    part: &Partition,
) -> impl Iterator<Item = (u32, u32)> {
    code.iter().flat_map(move |(&b, is)| {
        let mut to = edges(is, &part.jump_targets).0;
        to.retain(|t| *t <= b && code.contains_key(t));
        to.into_iter().map(move |t| (b, t))
    })
}

/// TC_SPIN_CHECK=0 turns the spin checks (spin_heads) off.
pub(super) fn spin_checks() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("TC_SPIN_CHECK").as_deref() != Ok("0"))
}

/// The most instructions in a loop of the spin-wait shape (spin_heads).
const SPIN_MAX: usize = 8;

/// The loop heads in `f` that get a spin check, true where the loop has `pause`. Threads take
/// turns (winapi gil.rs), and the turn changes hands only in winapi calls: a loop with no call
/// that waits for another thread to change memory never ends unless it hands the turn over.
/// The single-block read-only self-loop gets `spin_wait()` (gen_block, frame::is_spin_wait);
/// these are the others:
/// - a loop with `pause` (a spin-wait by its own account, e.g. a spinlock's retry);
/// - the spin-wait shape (spin_shape): no call, no store, at most SPIN_MAX instructions, not a
///   scan. A struct member spin through a pointer, `while (obj->state == BUSY) n += obj->seen +
///   1;` (two blocks: deusex-web threads/hangs.c statespin), hung. A count, and the hand-over
///   every 4096 times round, in case a loop of that shape that isn't waiting runs long;
/// - a loop with a way round that waits by what it reads (waits.rs), likewise.
/// A loop is approximated by its head's address range: from the head to the furthest block that
/// jumps back to it.
pub(super) fn spin_heads(
    module: &crate::Module,
    f: &Func,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
) -> HashMap<u32, bool> {
    let code = pieces(f, blocks);
    // By rising block: the last one stands.
    let ends: BTreeMap<u32, u32> = back_edges(&code, part).map(|(b, t)| (t, b)).collect();
    let mut info = iced_x86::InstructionInfoFactory::new();
    let mut waits = super::waits::Waits::new(module, f, part, blocks);
    let mut heads = HashMap::new();
    for (&head, &last) in &ends {
        let body: Vec<&iced_x86::Instruction> = code
            .range(head..=last)
            .flat_map(|(_, is)| is.iter())
            .map(|i| &i.iced)
            .collect();
        if body.iter().any(|i| i.mnemonic() == Mnemonic::Pause) {
            heads.insert(head, true);
        } else if spin_shape(&mut info, &body)
            || calling_spin(&mut info, &body, part, blocks)
            || waits.waits(head)
        {
            heads.insert(head, false);
        }
    }
    heads
}

/// The most instructions in a callee of a calling spin-wait (calling_spin).
const SPIN_CALLEE_MAX: usize = 48;

/// Whether a loop's instructions are a spin-wait that tests its condition in a function it
/// calls (spin_heads; deusex-web issue 2820): at most SPIN_MAX, the only stores the pushes of
/// arguments, at least one call, every call direct to a small leaf of `part` that only reads
/// (spin_leaf), and not a scan (spin_shape's rule, the stack pointer aside). Hitman: Blood
/// Money's main thread polls `loop { mov eax,[esi+14h]; mov ecx,[esi+0Ch]; push eax; call
/// 4679A0h; test al,al; je }`, the callee comparing floats another thread writes, and hung
/// under deterministic turns.
pub(super) fn calling_spin(
    info: &mut iced_x86::InstructionInfoFactory,
    body: &[&iced_x86::Instruction],
    part: &Partition,
    blocks: &HashMap<u32, Block>,
) -> bool {
    use iced_x86::Register;
    if body.len() > SPIN_MAX {
        return false;
    }
    let mut calls = 0;
    for i in body {
        match i.flow_control() {
            FlowControl::Call => {
                let leaf = near_target(i)
                    .and_then(|t| part.funcs.iter().find(|g| g.entry == t))
                    .is_some_and(|g| spin_leaf(info, g, blocks));
                if !leaf {
                    return false;
                }
                calls += 1;
            }
            FlowControl::IndirectCall | FlowControl::Interrupt => return false,
            _ if i.mnemonic() != Mnemonic::Push && stores_memory(info, i) => return false,
            _ => {}
        }
    }
    if calls == 0 {
        return false;
    }
    // The scan rule without the stack pointer, which the pushes and calls step.
    let rest: Vec<&iced_x86::Instruction> = body
        .iter()
        .copied()
        .filter(|i| {
            i.flow_control() != FlowControl::Call
                && i.mnemonic() != Mnemonic::Push
                && !(0..i.op_count()).any(|n| i.op_register(n).full_register32() == Register::ESP)
        })
        .collect();
    spin_shape(info, &rest)
}

/// A calling spin-wait's callee (calling_spin): at most SPIN_CALLEE_MAX instructions, no call
/// or interrupt, and no store but to its own stack frame (push, or an address based on esp or
/// ebp).
fn spin_leaf(
    info: &mut iced_x86::InstructionInfoFactory,
    g: &Func,
    blocks: &HashMap<u32, Block>,
) -> bool {
    use iced_x86::Register;
    let mut n = 0;
    for b in &g.blocks {
        let Some(is) = blocks.get(b).and_then(instrs) else {
            return false;
        };
        for i in is.iter().map(|i| &i.iced) {
            n += 1;
            let frame = i.mnemonic() == Mnemonic::Push
                || matches!(i.memory_base(), Register::ESP | Register::EBP);
            if n > SPIN_CALLEE_MAX
                || matches!(
                    i.flow_control(),
                    FlowControl::Call | FlowControl::IndirectCall | FlowControl::Interrupt
                )
                || !frame && stores_memory(info, i)
            {
                return false;
            }
        }
    }
    n > 0
}

/// Whether a loop's instructions have the spin-wait shape (spin_heads): at most SPIN_MAX, no
/// call, no store, and not a scan. A scan (strlen, memchr) steps an address register through
/// memory: some instruction writes a register that a memory operand of the loop addresses with
/// and reads it too (`inc eax`, `lea eax,[eax+1]`), so it ends by itself; a spin reads the same
/// places each time round, or a pointer it loads again (`mov ecx,[esi+4]; cmp [ecx],1`).
pub(super) fn spin_shape(
    info: &mut iced_x86::InstructionInfoFactory,
    body: &[&iced_x86::Instruction],
) -> bool {
    use iced_x86::{OpAccess, Register};
    if body.len() > SPIN_MAX
        || body.iter().any(|i| {
            matches!(
                i.flow_control(),
                FlowControl::Call | FlowControl::IndirectCall | FlowControl::Interrupt
            ) || stores_memory(info, i)
        })
    {
        return false;
    }
    let mut addr: Vec<Register> = Vec::new();
    for i in body {
        if (0..i.op_count()).any(|n| i.op_kind(n) == OpKind::Memory) {
            for r in [i.memory_base(), i.memory_index()] {
                if r != Register::None {
                    addr.push(r.full_register32());
                }
            }
        }
    }
    let reads = |a: OpAccess| {
        matches!(
            a,
            OpAccess::Read | OpAccess::CondRead | OpAccess::ReadWrite | OpAccess::ReadCondWrite
        )
    };
    let writes = |a: OpAccess| {
        matches!(
            a,
            OpAccess::Write | OpAccess::CondWrite | OpAccess::ReadWrite | OpAccess::ReadCondWrite
        )
    };
    // VC++ can copy the induction variable before a load, e.g.
    // mov ecx,eax / fadd [ecx] / add eax,8 / cmp eax,esi / jne head.
    // Only discard the poll when the back edge depends entirely on a
    // register advancing by a constant and an unchanged register bound.
    if let [copy, work @ .., step, cmp, branch] = body
        && copy.mnemonic() == Mnemonic::Mov
        && copy.op0_kind() == OpKind::Register
        && copy.op1_kind() == OpKind::Register
        && copy.op1_register().is_gpr32()
        && addr.contains(&copy.op0_register())
        && matches!(step.mnemonic(), Mnemonic::Add | Mnemonic::Sub)
        && step.op0_kind() == OpKind::Register
        && step.op0_register() == copy.op1_register()
        && matches!(
            step.op1_kind(),
            OpKind::Immediate8to32 | OpKind::Immediate32
        )
        && step.immediate(1) != 0
        && cmp.mnemonic() == Mnemonic::Cmp
        && cmp.op0_kind() == OpKind::Register
        && cmp.op0_register() == step.op0_register()
        && cmp.op1_kind() == OpKind::Register
        && branch.mnemonic() == Mnemonic::Jne
        && branch.near_branch32() == copy.ip32()
        && body
            .windows(2)
            .all(|pair| pair[0].next_ip32() == pair[1].ip32())
    {
        let (ptr, tmp, end) = (step.op0_register(), copy.op0_register(), cmp.op1_register());
        let stable = work.iter().all(|i| {
            i.flow_control() == FlowControl::Next
                && i.mnemonic() != Mnemonic::Pause
                && info.info(i).used_registers().iter().all(|u| {
                    !writes(u.access())
                        || ![ptr, tmp, end].contains(&u.register().full_register32())
                })
        });
        if stable && end != tmp && end != ptr {
            return false;
        }
    }
    !body.iter().any(|i| {
        let used = info.info(i).used_registers().to_vec();
        used.iter().any(|u| {
            let r = u.register().full_register32();
            writes(u.access())
                && addr.contains(&r)
                && used
                    .iter()
                    .any(|v| v.register().full_register32() == r && reads(v.access()))
        })
    })
}

/// Whether `i` writes memory (a store, a read-modify-write, a push).
fn stores_memory(info: &mut iced_x86::InstructionInfoFactory, i: &iced_x86::Instruction) -> bool {
    info.info(i).used_memory().iter().any(|m| {
        matches!(
            m.access(),
            iced_x86::OpAccess::Write
                | iced_x86::OpAccess::CondWrite
                | iced_x86::OpAccess::ReadWrite
                | iced_x86::OpAccess::ReadCondWrite
        )
    })
}

/// CodeGen::needs_barrier's loop heads in `f`.
pub(super) fn barrier_heads(
    module: &crate::Module,
    f: &Func,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
) -> std::collections::HashSet<u32> {
    loops(module, f, part, blocks)
        .into_iter()
        .filter(|(_, l)| l.barrier)
        .map(|(head, _)| head)
        .collect()
}

/// One loop of a function, as CodeGen::needs_barrier judges it.
pub(super) struct Loop {
    pub barrier: bool,
    /// What gives it a barrier, or what kind of loop goes without (needs_barrier's list).
    pub why: &'static str,
}

/// Every loop of `f` that needs_barrier judges, by its head: the heads are `loop_heads`.
pub(super) fn loops(
    module: &crate::Module,
    f: &Func,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
) -> BTreeMap<u32, Loop> {
    // Each loop head and the furthest block that jumps back to it.
    let code = pieces(f, blocks);
    // By rising block: the last one stands.
    let ends: BTreeMap<u32, u32> = back_edges(&code, part).map(|(b, t)| (t, b)).collect();
    let mut set = BTreeMap::new();
    let mut info = iced_x86::InstructionInfoFactory::new();
    let mut waits = super::waits::Waits::new(module, f, part, blocks);
    for (&head, &last) in &ends {
        let body: Vec<&[Instr]> = code.range(head..=last).map(|(_, &is)| is).collect();
        let end = body
            .last()
            .and_then(|is| is.last())
            .map_or(last, |i| i.next_ip().to_addr());
        let inside = |t: u32| t >= head && t < end;
        let mut exits = false;
        let mut needs: Option<&'static str> = None;
        for is in &body {
            let lastf = is.last().map(|i| i.iced.flow_control());
            if matches!(
                lastf,
                Some(FlowControl::Return | FlowControl::Exception | FlowControl::IndirectBranch)
            ) || edges(is, &part.jump_targets)
                .0
                .into_iter()
                .any(|t| !inside(t))
            {
                exits = true;
            }
            for i in is.iter() {
                let fc = i.iced.flow_control();
                if matches!(
                    fc,
                    FlowControl::Call | FlowControl::IndirectCall | FlowControl::Interrupt
                ) {
                    needs = needs.or(Some("call"));
                } else if shared_access(module, &i.iced) {
                    needs = needs.or(Some("global"));
                } else if i.iced.mnemonic() == Mnemonic::Pause {
                    needs = needs.or(Some("pause"));
                }
            }
        }
        // The spin-wait shape (spin_shape: a few instructions that only read, and not a scan;
        // `while (obj->state == BUSY) {}` through a pointer): LLVM may read the flag once.
        let flat: Vec<&iced_x86::Instruction> = body
            .iter()
            .flat_map(|is| is.iter())
            .map(|i| &i.iced)
            .collect();
        if spin_shape(&mut info, &flat) {
            needs = needs.or(Some("spin"));
        }
        if needs.is_none() && exits && waits.waits(head) {
            needs = Some("wait");
        }
        let why = needs.unwrap_or(if !exits {
            "noexit"
        } else if flat.iter().any(|i| stores_memory(&mut info, i)) {
            "stores"
        } else if flat.len() > SPIN_MAX {
            "long"
        } else {
            "scan"
        });
        let barrier = needs.is_some() || !exits;
        set.insert(head, Loop { barrier, why });
    }
    set
}

/// A memory operand at a fixed address that may be shared: not `fs:`'s thread block, not
/// `lea`, and not in the module's read-only sections (x87 code's float constants).
fn shared_access(module: &crate::Module, i: &iced_x86::Instruction) -> bool {
    if i.mnemonic() == Mnemonic::Lea
        || matches!(
            i.memory_segment(),
            iced_x86::Register::FS | iced_x86::Register::GS
        )
        || !(0..i.op_count()).any(|n| i.op_kind(n) == OpKind::Memory)
        || i.memory_base() != iced_x86::Register::None
        || i.memory_index() != iced_x86::Register::None
    {
        return false;
    }
    let crate::Module::Windows(m) = module else {
        return true;
    };
    let at = i.memory_displacement32();
    let in_image = at.wrapping_sub(m.image_base) < m.image_size;
    !in_image || m.writable.iter().any(|r| r.contains(&at))
}

/// TC_IR_COUNT=1: the counted build (issue 2693). Each Rust-mode block adds its guest
/// instructions to runtime::ircount's `rust` counter, and tc IR functions count theirs by how they
/// run (jit Op::Count); the runtime writes the totals at exit (THESEUS_IRCOUNT). For the dynamic
/// share; the counts change no guest state.
pub(crate) fn count_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("TC_IR_COUNT").is_some_and(|v| v != "0"))
}

/// TC_LOOP_BARRIER: a compiler barrier at loop heads not proven terminating (see waits.rs,
/// barrier_heads, gen_block), which guest threads in parallel need so a spin on guest memory
/// rereads it and `SuspendThread` can stop call-free loops. =1 on, =0 off; unset, it defaults
/// to on for native Win32 modules whenever TC_ATOMICS is on (default on; TC_ATOMICS=0 turns both
/// off) and off for `--target wasm` (web builds always run in Turn mode). On native register rows
/// the barrier folds into the single per-loop attention poll. DOS modules never emit loop barriers
/// (gen_block / tcir.rs). A module without barriers never notes atomic locks (gen_init).
pub(crate) fn loop_barriers_for(target: Option<super::Target>) -> bool {
    #[cfg(test)]
    if let Some(on) = super::LOOP_BARRIER_TEST.get() {
        return on;
    }
    static ENV: std::sync::OnceLock<(Option<bool>, bool)> = std::sync::OnceLock::new();
    let &(explicit, atomics) = ENV.get_or_init(|| {
        let explicit = match std::env::var("TC_LOOP_BARRIER").as_deref() {
            Ok("0") => Some(false),
            Ok("1") => Some(true),
            _ => None,
        };
        (explicit, std::env::var("TC_ATOMICS").as_deref() != Ok("0"))
    });
    explicit.unwrap_or_else(|| target != Some(super::Target::Wasm) && atomics)
}

pub(crate) fn loop_barriers() -> bool {
    loop_barriers_for(super::target())
}

// ---------------------------------------------------------------------------------------
// x87 stack depth analysis

/// Static x87 plan for one function: the stack depth on entry to each block and the depth
/// change assumed for each call.
pub struct FpuPlan {
    depth_in: HashMap<u32, usize>,
    /// Return address of each call -> the x87 depth change the plan assumes for it.
    call_effect: HashMap<u32, i32>,
    ret: Option<usize>,
}

fn mnemonic_name(m: Mnemonic) -> String {
    format!("{m:?}")
}

/// x87 instructions that don't touch the register stack.
fn is_fpu_control(m: Mnemonic) -> bool {
    use Mnemonic::*;
    matches!(
        m,
        Fnstsw
            | Fstsw
            | Fnstcw
            | Fstcw
            | Fldcw
            | Fnclex
            | Fclex
            | Wait
            | Ffree
            | Fnop
            | Fnstenv
            | Fldenv
    )
}

/// x87 state images (fnsave, fnstenv, fxsave...): the runtime implements them on the x87 and
/// MMX state in ctx. A function using one keeps MMX there (no MMX locals). With a static stack
/// plan, the mapped values go to ctx around each (fpu.rs); fnsave leaves the stack empty, and
/// fldenv/frstor/fxrstor, which set TOP from memory, are assumed to restore the depth they are
/// at, as they do in the usual pairs: MSVCRT's math error paths (fnsave at depth 0, call the
/// handler, frstor) and _adj_fprem (fnstenv to read the tags, fldenv).
fn is_fpu_state_image(m: Mnemonic) -> bool {
    use Mnemonic::*;
    matches!(
        m,
        Fnsave
            | Fsave
            | Frstor
            | Fnstenv
            | Fstenv
            | Fldenv
            | Fxsave
            | Fxsave64
            | Fxrstor
            | Fxrstor64
    )
}

/// The state image instructions after which the x87 stack is no longer what it was: the loads
/// (frstor, fldenv, fxrstor) and fnsave (which reinitializes the FPU). fnstenv and fxsave only
/// store the state.
fn replaces_fpu_stack(m: Mnemonic) -> bool {
    use Mnemonic::*;
    matches!(m, Fnsave | Fsave | Frstor | Fldenv | Fxrstor | Fxrstor64)
}

fn is_fpu(instr: &iced_x86::Instruction) -> bool {
    let m = instr.mnemonic();
    // femms is 3DNow!'s emms (mmx.rs): an F name, but no x87 instruction.
    mnemonic_name(m).starts_with('F') && !is_fpu_control(m) && m != Mnemonic::Femms
}

/// Where a direct call really goes once single-instruction jump thunks are followed.
pub enum CallTarget<'b> {
    /// `jmp [IAT]` thunk: a builtin, by its hint.
    Builtin(&'b str),
    /// Translated code (possibly reached through `jmp rel32` thunks, e.g. incremental-link ones).
    Code(u32),
}

/// TC_KEEP_FUNCS=<file>: prune to profile (deusex-web plans/MODULE_USAGE.md, option 3b).
/// Kept for IR-mode cold-code pruning (ticket 3395); currently refused at entry by `check_ir_env`.
#[allow(dead_code)] // ticket 3395: cold-code pruning returning in IR mode
pub fn keep_list() -> Option<&'static std::collections::HashSet<u32>> {
    static KEEP: std::sync::OnceLock<Option<std::collections::HashSet<u32>>> =
        std::sync::OnceLock::new();
    KEEP.get_or_init(|| {
        let path = std::env::var("TC_KEEP_FUNCS").ok()?;
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("TC_KEEP_FUNCS: can't read {path}: {e}"));
        Some(
            text.lines()
                .map(|l| l.split('#').next().unwrap_or(""))
                .flat_map(str::split_whitespace)
                .map(|w| {
                    u32::from_str_radix(w.trim_start_matches("0x"), 16)
                        .unwrap_or_else(|_| panic!("TC_KEEP_FUNCS: bad address {w:?} in {path}"))
                })
                .collect(),
        )
    })
    .as_ref()
}

/// The cold functions (entries, chunks included) of a partition under `keep` (see keep_list):
/// everything but the closure of the kept functions over direct references. `guards`: guarded
/// call sites and their targets (guards.rs). A split function's chunks are hot or cold together.
#[allow(dead_code)] // ticket 3395: cold-code pruning returning in IR mode
pub fn cold_functions(
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    guards: &HashMap<u32, Vec<u32>>,
    keep: &std::collections::HashSet<u32>,
    module_entry: u32,
) -> BTreeSet<u32> {
    let group = |e: u32| part.split.get(&e).copied().unwrap_or(e);
    let mut by_group: HashMap<u32, Vec<&Func>> = HashMap::new();
    for f in &part.funcs {
        by_group.entry(group(f.entry)).or_default().push(f);
    }
    let mut hot: BTreeSet<u32> = BTreeSet::new();
    let mut work: Vec<u32> = Vec::new();
    for f in &part.funcs {
        let g = group(f.entry);
        if keep.contains(&f.entry)
            || keep.contains(&g)
            || f.blocks.iter().any(|b| keep.contains(b))
            || f.entry == module_entry
            || f.blocks.contains(&module_entry)
            || is_hooked(f.entry)
        {
            work.push(g);
        }
    }
    // Code a hot function names directly: the function dispatch would use for it.
    let owner_of = |t: u32| -> Option<u32> {
        match resolve_call(blocks, t) {
            CallTarget::Code(c) => part.owner.get(&c).copied(),
            _ => None,
        }
    };
    while let Some(g) = work.pop() {
        if !hot.insert(g) {
            continue;
        }
        for f in by_group.get(&g).into_iter().flatten() {
            for &b in &f.blocks {
                let Some(is) = blocks.get(&b).and_then(instrs) else {
                    continue;
                };
                let (succ, calls) = edges(is, &part.jump_targets);
                let mut named: Vec<u32> = succ
                    .iter()
                    .filter_map(|t| part.owner.get(t).copied())
                    .chain(calls.iter().filter_map(|&t| owner_of(t)))
                    .collect();
                for i in is {
                    if let Some(ts) = guards.get(&i.ip.to_addr()) {
                        named.extend(ts.iter().filter_map(|&t| owner_of(t)));
                    }
                }
                for o in named {
                    let og = group(o);
                    if !hot.contains(&og) {
                        work.push(og);
                    }
                }
            }
        }
    }
    // A thunk (a lone `jmp`: to an import, or an incremental-link one) is never cold: translated
    // callers go through it straight to its target (resolve_call), so a coverage run never sees
    // it run, but dispatch (a function pointer, a vtable) enters it, and it is a few bytes.
    // Its target stays as cold as it was: a hot thunk to cold code dispatches there.
    let thunk = |e: u32| {
        blocks
            .get(&e)
            .and_then(instrs)
            .is_some_and(|is| matches!(is, [only] if only.iced.mnemonic() == Mnemonic::Jmp))
    };
    part.funcs
        .iter()
        .map(|f| f.entry)
        .filter(|&e| !hot.contains(&group(e)) && !thunk(e))
        .collect()
}

#[cfg(test)]
thread_local! {
    static TEST_HOOKED: std::cell::RefCell<Option<Result<Vec<u32>, String>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub fn with_hooked_for_test<T>(addrs: &[u32], f: impl FnOnce() -> T) -> T {
    with_hook_result_for_test(Ok(addrs.to_vec()), f)
}

#[cfg(test)]
pub fn with_hook_env_for_test<T>(val: &str, f: impl FnOnce() -> T) -> T {
    with_hook_result_for_test(parse_hook_list(val), f)
}

#[cfg(test)]
fn with_hook_result_for_test<T>(res: Result<Vec<u32>, String>, f: impl FnOnce() -> T) -> T {
    struct Guard(Option<Result<Vec<u32>, String>>);
    impl Drop for Guard {
        fn drop(&mut self) {
            TEST_HOOKED.with(|h| *h.borrow_mut() = self.0.take());
        }
    }
    let prev = TEST_HOOKED.with(|h| h.borrow_mut().replace(res));
    let _g = Guard(prev);
    f()
}

/// Parse `TC_HOOK=<hex address>[,...]`: empty/whitespace is empty, any malformed or empty comma
/// element is a hard error so a typo is never silently ignored.
pub(crate) fn parse_hook_list(v: &str) -> Result<Vec<u32>, String> {
    if v.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for raw in v.split(',') {
        let s = raw.trim();
        if s.is_empty() {
            return Err(format!("TC_HOOK: empty address in {v:?}"));
        }
        let h = s
            .strip_prefix("0x")
            .or_else(|| s.strip_prefix("0X"))
            .unwrap_or(s);
        let addr =
            u32::from_str_radix(h, 16).map_err(|e| format!("TC_HOOK: bad address {s:?}: {e}"))?;
        out.push(addr);
    }
    Ok(out)
}

fn with_hooked<T>(f: impl FnOnce(&Result<Vec<u32>, String>) -> T) -> T {
    #[cfg(test)]
    {
        let override_val = TEST_HOOKED.with(|h| h.borrow().clone());
        if let Some(res) = override_val {
            return f(&res);
        }
    }
    static HOOKED: std::sync::OnceLock<Result<Vec<u32>, String>> = std::sync::OnceLock::new();
    let res = HOOKED.get_or_init(|| match std::env::var("TC_HOOK") {
        Ok(v) => parse_hook_list(&v),
        Err(_) => Ok(Vec::new()),
    });
    f(res)
}

/// Validated `TC_HOOK` address list (returns an error on malformed addresses).
pub fn hooked_addrs() -> anyhow::Result<Vec<u32>> {
    with_hooked(|r| r.clone().map_err(anyhow::Error::msg))
}

/// TC_HOOK=<hex address>[,...]: the functions that get an entry hook.
pub fn is_hooked(addr: u32) -> bool {
    with_hooked(|r| r.as_ref().is_ok_and(|v| v.contains(&addr)))
}

pub fn resolve_call(blocks: &HashMap<u32, Block>, mut t: u32) -> CallTarget<'_> {
    for _ in 0..4 {
        // A hooked thunk is called as it is, for its hook to run.
        if is_hooked(t) {
            break;
        }
        let Some(BlockType::Instrs(instrs)) = blocks.get(&t).map(|b| &b.ty) else {
            break;
        };
        let [only] = instrs.as_slice() else { break };
        if only.iced.mnemonic() != Mnemonic::Jmp {
            break;
        }
        if let Some(h) = &only.hint {
            return CallTarget::Builtin(h);
        }
        match near_target(&only.iced) {
            Some(next) if next != t => t = next,
            _ => break,
        }
    }
    CallTarget::Code(t)
}

/// The plain function name of a builtin call hint: "msvcrt::_ftol_stdcall" and
/// "stub_imports::msvcrt___ftol_stdcall" (tc --stub-imports) both give "_ftol".
pub fn builtin_base_name(hint: &str) -> &str {
    let name = hint.rsplit("::").next().unwrap_or(hint);
    let name = name.strip_suffix("_stdcall").unwrap_or(name);
    let name = name.strip_suffix("_win64").unwrap_or(name);
    name.strip_prefix("msvcrt__").unwrap_or(name)
}

/// Builtins whose effect is emitted inline instead of as a call (see gen_func_instr).
pub fn is_inlined_builtin(hint: &str) -> bool {
    matches!(builtin_base_name(hint), "_ftol")
}

/// Builtins that return a second time through longjmp (msvcrt's setjmp family): the
/// instruction after a call to one must start a block, so that the trampoline can resume
/// there (see winapi's msvcrt::setjmp).
pub fn returns_twice(hint: &str) -> bool {
    matches!(
        builtin_base_name(hint),
        "_setjmp" | "_setjmp3" | "_setjmpex" | "setjmp"
    )
}

/// Builtin prologue helpers (msvcrt `_EH_prolog` / `__SEH_prolog` family) that link an
/// exception-handler frame onto `fs:[0]` for their caller.
pub fn links_eh_frame(hint: &str) -> bool {
    matches!(
        builtin_base_name(hint),
        "_EH_prolog"
            | "_EH_prolog3"
            | "_EH_prolog3_catch"
            | "_EH_prolog3_GS"
            | "__EH_prolog"
            | "__SEH_prolog"
            | "__SEH_prolog4"
            | "__SEH_prolog4_GS"
    )
}

/// Known `ebp - call_esp` offset established by an external EH prologue helper when its body is
/// not present in the module (H45). Only `_EH_prolog` / `__EH_prolog` set `ebp = call_esp - 4`;
/// `_EH_prolog3*` and `__SEH_prolog*` take stack arguments / allocate locals with different
/// layouts and must not assume `-4`.
pub fn eh_prolog_ebp_offset(hint: &str) -> Option<i32> {
    match builtin_base_name(hint) {
        "_EH_prolog" | "__EH_prolog" => Some(-4),
        _ => None,
    }
}

/// Known x87 stack effect of a builtin (msvcrt helper) call.
fn builtin_fpu_effect(hint: &str) -> Option<i32> {
    let name = builtin_base_name(hint);
    Some(match name {
        "_ftol" | "_ftol2" => -1,
        "_CIpow" | "_CIfmod" | "_CIatan2" => -1,
        n if n.starts_with("_CI") => 0,
        "atof" | "floor" | "ceil" | "sqrt" | "pow" | "fabs" | "sin" | "cos" | "tan" | "atan"
        | "atan2" | "exp" | "log" | "log10" | "fmod" | "acos" | "asin" | "strtod" | "_hypot"
        | "ldexp" | "modf" | "frexp" => 1,
        _ => return None,
    })
}

/// Did a call whose effect is unknown leave a float in st(0)? Guess from the code that
/// follows: if the first x87 instruction reads the stack instead of pushing, it did. A
/// builtin that takes its argument in st(0) (`_ftol`, `_CIsin`...) counts as such a read;
/// one that pushes its own result (`floor`...), or unknown code, ends the guess.
fn returns_float(blocks: &HashMap<u32, Block>, following: &[Instr]) -> usize {
    for instr in following {
        // A state image loaded after the call (MSVCRT's `fnsave; call handler; frstor`), or
        // fnsave, which reinitializes the FPU once saved, replaces the stack: the call's result
        // doesn't matter. fnstenv and fxsave only store the state, leaving the stack as it is:
        // look on past them.
        // FXAM can ask whether an empty stack is empty.
        if replaces_fpu_stack(instr.iced.mnemonic())
            || matches!(
                instr.iced.mnemonic(),
                Mnemonic::Fxam | Mnemonic::Fninit | Mnemonic::Finit
            )
        {
            return 0;
        }
        if is_fpu_state_image(instr.iced.mnemonic()) {
            continue;
        }
        if is_fpu(&instr.iced) {
            return if instr.iced.fpu_stack_increment_info().increment() < 0 {
                0
            } else {
                1
            };
        }
        if matches!(
            instr.iced.flow_control(),
            FlowControl::Call | FlowControl::IndirectCall
        ) {
            let thunk_hint = match near_target(&instr.iced).map(|t| resolve_call(blocks, t)) {
                Some(CallTarget::Builtin(h)) => Some(h),
                _ => None,
            };
            match instr.hint.as_deref().or(thunk_hint).map(builtin_fpu_effect) {
                Some(Some(e)) => return (e <= 0) as usize,
                Some(None) => {} // a builtin without x87 use
                None => return 0,
            }
        }
    }
    0
}

fn function_has_fpu(f: &Func, blocks: &HashMap<u32, Block>) -> bool {
    f.blocks
        .iter()
        .any(|b| instrs(&blocks[b]).unwrap().iter().any(|i| is_fpu(&i.iced)))
}

fn function_fpu(
    f: &Func,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    ret_depths: &HashMap<u32, usize>,
    extra: Option<&mut HashMap<u32, usize>>,
) -> Result<Option<FpuPlan>, &'static str> {
    // A chunk of a split function uses the whole function's plan: a sibling chunk jumping
    // in leaves the stack in ctx (goto), and the prologue takes it from there at the depth
    // the plan has for the block it enters at.
    let whole = whole_function(f, part);
    let plan_of = match &whole {
        Some(w) => Some(w),
        None if part.split.contains_key(&f.entry) => None,
        None => Some(f),
    };
    plan_of
        .filter(|_| function_has_fpu(f, blocks))
        .map(|pf| analyze_fpu_why(pf, part, blocks, ret_depths, extra))
        .transpose()
}

/// Project the x87 depth plan onto the IR block entries, including splits within a block.
pub(super) fn ir_depths(
    f: &Func,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    ret_depths: &HashMap<u32, usize>,
    pcs: impl Iterator<Item = u32>,
) -> Option<HashMap<u32, usize>> {
    let mut depths = pcs.map(|pc| (pc, 0)).collect();
    let plan = function_fpu(f, part, blocks, ret_depths, Some(&mut depths)).ok()??;
    for (pc, d) in &mut depths {
        if let Some(&entry) = plan.depth_in.get(pc) {
            *d = entry;
        }
    }
    Some(depths)
}

/// Feed the JIT execution tests' decoded blocks through tc's production planner.
#[doc(hidden)]
pub fn x87_test_plan(
    entry: u32,
    code: &[(u32, Vec<iced_x86::Instruction>)],
    jumps: &HashMap<u32, Vec<u32>>,
    pcs: impl Iterator<Item = u32>,
) -> Option<HashMap<u32, usize>> {
    let blocks = code
        .iter()
        .map(|(pc, body)| {
            (
                *pc,
                Block {
                    name: None,
                    ty: BlockType::Instrs(
                        body.iter()
                            .map(|&iced| Instr {
                                ip: crate::IP::Flat(iced.ip32()),
                                iced,
                                hint: None,
                            })
                            .collect(),
                    ),
                },
            )
        })
        .collect();
    let part = partition_selected(&blocks, jumps, entry, &[], |_| true, |_| false, None);
    let f = part.funcs.iter().find(|f| f.entry == entry)?;
    ir_depths(f, &part, &blocks, &ret_depths(&part, &blocks), pcs)
}

/// Compute the static x87 plan for `f`, or None if its stack depth isn't consistent.
fn analyze_fpu(
    f: &Func,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    ret_depths: &HashMap<u32, usize>,
) -> Option<FpuPlan> {
    analyze_fpu_why(f, part, blocks, ret_depths, None).ok()
}

/// analyze_fpu, with the reason a plan was rejected.
fn analyze_fpu_why(
    f: &Func,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    ret_depths: &HashMap<u32, usize>,
    extra: Option<&mut HashMap<u32, usize>>,
) -> Result<FpuPlan, &'static str> {
    let cfg = Cfg::for_part(f, blocks, part);
    let mut a = FpuDepth {
        extra,
        part,
        ret_depths,
        after_call: HashMap::new(),
        call_effect: HashMap::new(),
        ret: None,
    };
    let depth_in = dataflow::forward(&cfg, &mut a, f.entry, 0)?;
    Ok(FpuPlan {
        depth_in,
        call_effect: a.call_effect,
        ret: a.ret,
    })
}

/// TC_FPU_DEBUG: log where a function's static x87 plan was rejected, and why.
fn reject(cfg: &Cfg, instr: &Instr, d: i32, why: &'static str) -> &'static str {
    if std::env::var_os("TC_FPU_DEBUG").is_some() {
        eprintln!(
            "fpu {:x}: {why} at {} {} (depth {d})",
            cfg.f.entry, instr.ip, instr.iced
        );
    }
    why
}

/// The x87 stack depth at block entry: one consistent value, or the plan is rejected.
struct FpuDepth<'p> {
    extra: Option<&'p mut HashMap<u32, usize>>,
    part: &'p Partition,
    ret_depths: &'p HashMap<u32, usize>,
    after_call: HashMap<u32, usize>,
    call_effect: HashMap<u32, i32>,
    ret: Option<usize>,
}

impl Analysis for FpuDepth<'_> {
    type State = usize;
    type Err = &'static str;

    fn transfer(&mut self, cfg: &Cfg, b: u32, depth: &mut usize) -> Result<(), &'static str> {
        let (part, blocks) = (self.part, cfg.blocks);
        let block = cfg.code(b);
        let mut d = *depth as i32;
        for (k, instr) in block.iter().enumerate() {
            // tcfn also splits at builtin calls, REP and traps.
            if k != 0
                && let Some(slot) = self
                    .extra
                    .as_deref_mut()
                    .and_then(|m| m.get_mut(&instr.ip.to_addr()))
            {
                *slot = d as usize;
            }
            let m = instr.iced.mnemonic();
            if matches!(m, Mnemonic::Fninit | Mnemonic::Finit) {
                d = 0;
                continue;
            }
            if m == Mnemonic::Fxam && d == 0 {
                return Err(reject(cfg, instr, d, "fxam examines the incoming stack"));
            }
            if is_fpu_state_image(m) {
                // fnsave empties the stack; the restores are assumed to bring back the depth
                // they are at (fpu.rs checks it).
                if matches!(m, Mnemonic::Fnsave | Mnemonic::Fsave) {
                    d = 0;
                }
                continue;
            }
            match instr.iced.flow_control() {
                FlowControl::Call | FlowControl::IndirectCall => {
                    let before = d;
                    let thunk_hint = match near_target(&instr.iced).map(|t| resolve_call(blocks, t))
                    {
                        Some(CallTarget::Builtin(h)) => Some(h),
                        _ => None,
                    };
                    if let Some(hint) = instr.hint.as_deref().or(thunk_hint) {
                        d += builtin_fpu_effect(hint)
                            .unwrap_or_else(|| returns_float(blocks, &block[k + 1..]) as i32);
                    } else {
                        if d != 0 {
                            // ABI: empty at calls
                            return Err(reject(cfg, instr, d, "values on the stack at a call"));
                        }
                        let next = instr.next_ip().to_addr();
                        let following = blocks.get(&next).and_then(instrs).unwrap_or(&[]);
                        let target =
                            near_target(&instr.iced).map(|t| match resolve_call(blocks, t) {
                                CallTarget::Code(c) => c,
                                CallTarget::Builtin(_) => t,
                            });
                        // A callee without a known return depth (its own x87 use doesn't
                        // analyze, or it is a thunk into another module): guess, as for
                        // indirect calls.
                        d = match target.and_then(|t| part.owner.get(&t)) {
                            Some(o) if self.ret_depths.contains_key(o) => self.ret_depths[o] as i32,
                            _ => returns_float(blocks, following) as i32,
                        };
                    }
                    self.after_call
                        .insert(instr.ip.to_addr(), d.max(0) as usize);
                    self.call_effect
                        .insert(instr.iced.next_ip32(), d.max(0) - before);
                }
                FlowControl::Return => {
                    if m != Mnemonic::Ret {
                        return Err(reject(cfg, instr, d, "far/interrupt return"));
                    }
                    if self.ret.is_some_and(|r| r as i32 != d) {
                        return Err(reject(cfg, instr, d, "returns with different depths"));
                    }
                    self.ret = Some(d.max(0) as usize);
                }
                FlowControl::IndirectBranch
                    if d != 0
                        && (!part.jump_targets.contains_key(&instr.ip.to_addr())
                            || part.incomplete_jumps.contains(&instr.ip.to_addr())) =>
                {
                    return Err(reject(
                        cfg,
                        instr,
                        d,
                        "computed jump with values on the stack",
                    ));
                }
                // `ffree st(0)` pops as translated (fpu.rs), and a `fincstp` right after it is
                // part of that pop.
                _ if m == Mnemonic::Ffree
                    && instr.iced.op0_register() == iced_x86::Register::ST0 =>
                {
                    d -= 1;
                }
                _ if m == Mnemonic::Fincstp
                    && k > 0
                    && block[k - 1].iced.mnemonic() == Mnemonic::Ffree
                    && block[k - 1].iced.op0_register() == iced_x86::Register::ST0 => {}
                _ if is_fpu(&instr.iced) => {
                    let info = instr.iced.fpu_stack_increment_info();
                    if info.conditional() {
                        return Err(reject(cfg, instr, d, "conditional stack effect"));
                    }
                    d -= info.increment();
                }
                _ => {}
            }
            if d < 0 {
                return Err(reject(cfg, instr, d, "depth below zero"));
            }
            if d > 8 {
                return Err(reject(cfg, instr, d, "depth above eight"));
            }
        }
        *depth = d as usize;
        Ok(())
    }

    fn join(&mut self, into: &mut usize, d: &usize) -> Result<bool, &'static str> {
        if into != d {
            Err("paths merge with different depths")
        } else {
            Ok(false)
        }
    }

    fn exit(&mut self, to: u32, &d: &usize) -> Result<(), &'static str> {
        if d != 0 && self.part.owner.contains_key(&to) {
            Err("tail jump with values on the stack")
        } else {
            Ok(())
        }
    }
}

/// The function a chunk of a split function was cut from (all its chunks' blocks, from the
/// original entry): the chunks share its x87 plan. None for an unsplit function, or with
/// TC_CHUNK_FPU=0 (chunks keep the dynamic stack).
fn whole_function(f: &Func, part: &Partition) -> Option<Func> {
    let &orig = part.split.get(&f.entry)?;
    if std::env::var("TC_CHUNK_FPU").as_deref() == Ok("0") {
        return None;
    }
    let chunks = part
        .funcs
        .iter()
        .filter(|c| part.split.get(&c.entry) == Some(&orig));
    Some(Func {
        entry: orig,
        blocks: chunks.flat_map(|c| c.blocks.iter().copied()).collect(),
    })
}

/// Return depth (0, or 1 for a float result) of every function whose x87 use analyzes
/// cleanly, iterated to a fixed point since a function may return its callee's result.
fn fpu_ret_depths(part: &Partition, blocks: &HashMap<u32, Block>) -> HashMap<u32, usize> {
    let mut ret_depths = HashMap::new();
    for _ in 0..8 {
        let mut changed = false;
        for f in &part.funcs {
            // A split function's return depth is the whole function's, under its entry.
            let whole = match part.split.get(&f.entry) {
                Some(&orig) if orig != f.entry => continue,
                Some(_) => match whole_function(f, part) {
                    Some(w) => Some(w),
                    None => continue,
                },
                None => None,
            };
            let f = whole.as_ref().unwrap_or(f);
            if let Some(r) = analyze_fpu(f, part, blocks, &ret_depths).and_then(|p| p.ret) {
                if ret_depths.insert(f.entry, r) != Some(r) {
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    ret_depths
}

/// Per-function codegen settings.
/// Flag-reader and flag-returner fixpoint for flat DOS and Windows IR. `taken`: the code
/// addresses the program stores (an LE's fixups to code): the callees a call through a pointer
/// may reach.
#[cfg(test)]
pub fn flag_modes(
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    taken: &std::collections::HashSet<u32>,
) -> super::flaglive::CallFlags {
    let pops = direct_ret_pops(part, blocks, |_| false);
    flag_modes_with_pops(part, blocks, taken, &pops)
}

/// `flag_modes` reusing a precomputed `direct_ret_pops` map (H367, H368).
pub fn flag_modes_with_pops(
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    taken: &std::collections::HashSet<u32>,
    known_pops: &HashMap<u32, i32>,
) -> super::flaglive::CallFlags {
    use super::flaglive::CallFlags;
    use std::collections::HashSet;
    // A function that hands its flags back hands back those of the functions it tail-jumps
    // to or transfers to via `push T; ret` (their ret is its ret, H367); through a jump or
    // dynamic `push reg; ret` with no known target, those of any function whose address is
    // taken, as for a call through a pointer.
    let exits: HashMap<u32, (Vec<u32>, bool)> = part
        .funcs
        .iter()
        .map(|f| {
            let cfg = Cfg::for_part(f, blocks, part);
            let (mut targets, mut unknown) = super::flaglive::exits(&cfg);
            let (pr_targets, pr_unknown) = push_ret_exits(f, part, blocks, known_pops);
            targets.extend(pr_targets);
            unknown |= pr_unknown;
            (f.entry, (targets, unknown))
        })
        .collect();
    // The functions a taken address belongs to (a block or chunk of one counts as it).
    let taken_funcs: HashSet<u32> = taken
        .iter()
        .filter_map(|t| part.owner.get(t))
        .map(|&o| part.split.get(&o).copied().unwrap_or(o))
        .collect();
    // Direct calls and out-of-function jumps into the middle of a function (not to an entry):
    // the callee/target is the block there, whose flags in are what the edge hands; its function
    // returns for it.
    let entries: HashSet<u32> = part.funcs.iter().map(|f| f.entry).collect();
    let mut inner_calls: HashSet<u32> = part
        .funcs
        .iter()
        .flat_map(|f| f.blocks.iter())
        .filter_map(|b| blocks.get(b).and_then(instrs))
        .flatten()
        .filter(|i| i.iced.mnemonic() == iced_x86::Mnemonic::Call)
        .filter_map(|i| near_target(&i.iced))
        .filter(|t| !entries.contains(t))
        .collect();
    for (targets, _) in exits.values() {
        for &t in targets {
            if !entries.contains(&t) && part.owner.contains_key(&t) {
                inner_calls.insert(t);
            }
        }
    }
    let mut readers = HashSet::new();
    let mut returners: HashSet<u32> = HashSet::new();
    loop {
        let mode = CallFlags::Readers {
            entry: readers.clone(),
            ret: returners.clone(),
        };
        let mut next = HashSet::new();
        let mut consumed = HashSet::new();
        let mut indirect = false;
        for f in &part.funcs {
            let (live, c, ind) = flags_live_in_calls(f, part, blocks, &mode);
            if live.get(&f.entry).copied().unwrap_or(1) != 0 {
                next.insert(f.entry);
            }
            for &t in f.blocks.iter().filter(|t| inner_calls.contains(t)) {
                if live.get(&t).copied().unwrap_or(1) != 0 {
                    next.insert(t);
                }
            }
            // A call into the middle of a function returns through that function's ret.
            for t in c {
                let real = match resolve_call(blocks, t) {
                    CallTarget::Code(r) => r,
                    CallTarget::Builtin(_) => t,
                };
                for target in [t, real] {
                    let owner = match entries.contains(&target) {
                        true => target,
                        false => part.owner.get(&target).copied().unwrap_or(target),
                    };
                    consumed.insert(owner);
                }
            }
            indirect |= ind;
        }
        // Close over chunks split from a returning function (they return for it), the
        // functions a returning one tail-jumps to, and, once flags are live after a call or
        // jump through a pointer, every function whose address is taken (issue 880).
        let mut work: Vec<u32> = consumed.iter().copied().collect();
        let mut taken_added = false;
        loop {
            if indirect && !taken_added {
                taken_added = true;
                work.extend(taken_funcs.iter().copied().filter(|&f| consumed.insert(f)));
            }
            let Some(f) = work.pop() else {
                break;
            };
            let parent = part.split.get(&f).copied().into_iter();
            let chunks = part
                .split
                .iter()
                .filter(|&(_, &parent)| parent == f)
                .map(|(&c, _)| c);
            let (targets, unknown) = exits.get(&f).cloned().unwrap_or_default();
            indirect |= unknown;
            let owners = targets
                .into_iter()
                .map(|t| part.owner.get(&t).copied().unwrap_or(t));
            for g in parent.chain(chunks).chain(owners).collect::<Vec<_>>() {
                if consumed.insert(g) {
                    work.push(g);
                }
            }
        }
        if next == readers && consumed == returners {
            log::info!(
                "flags: {} functions read flags at entry, {} hand them back at ret",
                readers.len(),
                returners.len()
            );
            return mode;
        }
        readers = next;
        returners = consumed;
    }
}

fn flags_live_off() -> bool {
    #[cfg(test)]
    if let Some(on) = super::FLAGS_LIVE_TEST.get() {
        return !on;
    }
    std::env::var("TC_FLAGS_LIVE").as_deref() == Ok("0")
}

/// Inter-procedural AF-only fixpoint (companion to `flag_modes`): returns `(af_entry, af_ret)`,
/// where `af_entry` are functions/chunks/blocks that can reach an AF reader before AF is killed
/// and `af_ret` are functions/chunks whose callers can read AF after calling them.
pub fn af_modes(
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    taken: &std::collections::HashSet<u32>,
    known_pops: &HashMap<u32, i32>,
) -> (
    std::collections::HashSet<u32>,
    std::collections::HashSet<u32>,
) {
    use std::collections::HashSet;
    let exits: HashMap<u32, (Vec<u32>, bool)> = part
        .funcs
        .iter()
        .map(|f| {
            let cfg = Cfg::for_part(f, blocks, part);
            let (mut targets, mut unknown) = super::flaglive::exits(&cfg);
            let (pr_targets, pr_unknown) = push_ret_exits(f, part, blocks, known_pops);
            targets.extend(pr_targets);
            unknown |= pr_unknown;
            (f.entry, (targets, unknown))
        })
        .collect();
    let taken_funcs: HashSet<u32> = taken
        .iter()
        .filter_map(|t| part.owner.get(t))
        .map(|&o| part.split.get(&o).copied().unwrap_or(o))
        .collect();
    let entries: HashSet<u32> = part.funcs.iter().map(|f| f.entry).collect();
    let mut inner_calls: HashSet<u32> = part
        .funcs
        .iter()
        .flat_map(|f| f.blocks.iter())
        .filter_map(|b| blocks.get(b).and_then(instrs))
        .flatten()
        .filter(|i| i.iced.mnemonic() == iced_x86::Mnemonic::Call)
        .filter_map(|i| near_target(&i.iced))
        .filter(|t| !entries.contains(t))
        .collect();
    for (targets, _) in exits.values() {
        for &t in targets {
            if !entries.contains(&t) && part.owner.contains_key(&t) {
                inner_calls.insert(t);
            }
        }
    }
    let mut readers = HashSet::new();
    let mut returners: HashSet<u32> = HashSet::new();
    loop {
        let mut next = HashSet::new();
        let mut consumed = HashSet::new();
        let mut indirect = false;
        // For split chunks with an unresolved indirect jump, conservatively seed AF if any
        // sibling chunk in the same whole function already has AF live at entry.
        let mut split_af: HashSet<u32> = HashSet::new();
        for (&chunk, &whole) in &part.split {
            if readers.contains(&chunk) {
                split_af.insert(whole);
            }
        }
        for f in &part.funcs {
            let cfg = Cfg::for_part(f, blocks, part);
            let unknown_reads = part
                .split
                .get(&f.entry)
                .is_some_and(|w| split_af.contains(w));
            let (live, c, ind) =
                super::flaglive::af_live_in_calls(&cfg, &readers, &returners, unknown_reads);
            if live.get(&f.entry).copied().unwrap_or(false) {
                next.insert(f.entry);
            }
            for &t in f.blocks.iter().filter(|t| inner_calls.contains(t)) {
                if live.get(&t).copied().unwrap_or(false) {
                    next.insert(t);
                }
            }
            for t in c {
                let real = match resolve_call(blocks, t) {
                    CallTarget::Code(r) => r,
                    CallTarget::Builtin(_) => t,
                };
                consumed.extend([t, real].map(|t| match entries.contains(&t) {
                    true => t,
                    false => part.owner.get(&t).copied().unwrap_or(t),
                }));
            }
            indirect |= ind;
        }
        let mut work: Vec<u32> = consumed.iter().copied().collect();
        let mut taken_added = false;
        loop {
            if indirect && !taken_added {
                taken_added = true;
                work.extend(taken_funcs.iter().copied().filter(|&f| consumed.insert(f)));
            }
            let Some(f) = work.pop() else {
                break;
            };
            let parent = part.split.get(&f).copied().into_iter();
            let chunks = part
                .split
                .iter()
                .filter(|&(_, &parent)| parent == f)
                .map(|(&c, _)| c);
            let (targets, unknown) = exits.get(&f).cloned().unwrap_or_default();
            indirect |= unknown;
            let owners = targets
                .into_iter()
                .map(|t| part.owner.get(&t).copied().unwrap_or(t));
            for g in parent.chain(chunks).chain(owners).collect::<Vec<_>>() {
                if consumed.insert(g) {
                    work.push(g);
                }
            }
        }
        if next == readers && consumed == returners {
            return (readers, returners);
        }
        readers = next;
        returners = consumed;
    }
}

/// flaglive::live_in_calls of one function (TC_FLAGS_LIVE=0: everything live).
pub fn flags_live_in_calls(
    f: &Func,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    mode: &super::flaglive::CallFlags,
) -> (HashMap<u32, u32>, std::collections::HashSet<u32>, bool) {
    if flags_live_off() {
        let live = f
            .blocks
            .iter()
            .map(|&b| (b, super::flaglive::ALL))
            .collect();
        if matches!(mode, super::flaglive::CallFlags::Abi) {
            return (live, Default::default(), false);
        }
        let mut consumed = std::collections::HashSet::new();
        let mut indirect = false;
        for i in f
            .blocks
            .iter()
            .filter_map(|b| blocks.get(b).and_then(instrs))
            .flatten()
            .filter(|i| i.iced.mnemonic() == Mnemonic::Call)
        {
            match near_target(&i.iced) {
                Some(t) => {
                    consumed.insert(t);
                }
                None => indirect = true,
            }
        }
        return (live, consumed, indirect);
    }
    super::flaglive::live_in_calls(&Cfg::for_part(f, blocks, part), mode)
}

/// The x87 instructions that set the control word: fldcw, and the state loads and resets.
pub(super) fn writes_fpu_control(m: Mnemonic) -> bool {
    use Mnemonic::*;
    matches!(
        m,
        Fldcw
            | Fldenv
            | Frstor
            | Fxrstor
            | Fxrstor64
            | Xrstor
            | Xrstor64
            | Xrstors
            | Xrstors64
            | Fninit
            | Finit
            | Fnsave
            | Fsave
    )
}

impl<'a> CodeGen<'a> {
    pub fn func_name(entry: u32) -> String {
        format!("f_{entry:x}")
    }
}

pub fn ret_depths(part: &Partition, blocks: &HashMap<u32, Block>) -> HashMap<u32, usize> {
    fpu_ret_depths(part, blocks)
}

/// Extra control-flow targets of `f` reached via intra-frame `push T; ret` (H367), so
/// `flag_modes` propagates `returns_flags` from `MID` (`call MID; jc x`) into `T`.
/// Skips functions already proved by `known_pops` to pop `[entry_esp]` at every `ret`.
fn push_ret_exits(
    f: &Func,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    known_pops: &HashMap<u32, i32>,
) -> (Vec<u32>, bool) {
    if known_pops.contains_key(&f.entry) {
        return (Vec::new(), false);
    }
    let mut has_ret = false;
    let mut targets = Vec::new();
    let mut unknown = false;
    let mut reg_const: HashMap<iced_x86::Register, u32> = HashMap::new();
    for &bpc in &f.blocks {
        let Some(is) = instrs(&blocks[&bpc]) else {
            continue;
        };
        let ends_ret = is
            .last()
            .is_some_and(|l| matches!(l.iced.mnemonic(), Mnemonic::Ret | Mnemonic::Retf));
        has_ret |= ends_ret;
        reg_const.clear();
        let mut last_push_nonconst = false;
        for ins in is {
            let i = &ins.iced;
            match i.mnemonic() {
                Mnemonic::Mov
                    if i.op0_kind() == OpKind::Register && i.op1_kind() == OpKind::Immediate32 =>
                {
                    reg_const.insert(i.op0_register(), i.immediate32());
                }
                Mnemonic::Mov
                    if i.op0_kind() == OpKind::Memory
                        && i.op1_kind() == OpKind::Immediate32
                        && matches!(
                            i.memory_base(),
                            iced_x86::Register::ESP | iced_x86::Register::EBP
                        ) =>
                {
                    let imm = i.immediate32();
                    if part.owner.contains_key(&imm) {
                        targets.push(imm);
                    }
                }
                Mnemonic::Push if i.op_count() == 1 => match i.op0_kind() {
                    OpKind::Immediate32 => {
                        let imm = i.immediate32();
                        if part.owner.contains_key(&imm) {
                            targets.push(imm);
                        }
                        last_push_nonconst = false;
                    }
                    OpKind::Register => {
                        if let Some(&c) = reg_const.get(&i.op0_register())
                            && part.owner.contains_key(&c)
                        {
                            targets.push(c);
                            last_push_nonconst = false;
                        } else {
                            last_push_nonconst = true;
                        }
                    }
                    OpKind::Memory => {
                        last_push_nonconst = true;
                    }
                    _ => {}
                },
                Mnemonic::Pop | Mnemonic::Call => {
                    last_push_nonconst = false;
                    if i.op_count() > 0 && i.op0_kind() == OpKind::Register {
                        reg_const.remove(&i.op0_register());
                    }
                }
                Mnemonic::Test | Mnemonic::Cmp => {}
                _ => {
                    if i.op_count() > 0 && i.op0_kind() == OpKind::Register {
                        reg_const.remove(&i.op0_register());
                    }
                }
            }
        }
        if ends_ret && last_push_nonconst {
            unknown = true;
        }
    }
    if !has_ret {
        return (Vec::new(), false);
    }
    (targets, unknown)
}

/// Known net stack-pop (`ret N`, bytes popped past the return address) of each non-split,
/// non-hooked, non-patched 32-bit function whose reachable `ret`s (and direct tail jumps, H366)
/// all agree on an exact `ESP = entry + d` with `d >= 0` (H320). Computed before IR lowering so
/// `front::Formed` preserves exact `ESP` across direct calls and detects intra-frame `push; ret`
/// / overwritten return slots (unknown-ESP `ret`s do not keep flags and are warned, H433).
///
/// Uses a caller-dependency worklist (`O(N + E)`) and skips immediately only if the module
/// contains no `ret` instructions (H368, H406).
pub fn direct_ret_pops(
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    is_patched: impl Fn(&iced_x86::Instruction) -> bool,
) -> HashMap<u32, i32> {
    use iced_x86::{Code, Register};
    use std::collections::VecDeque;

    let has_ret = part.funcs.iter().any(|f| {
        f.blocks.iter().any(|b| {
            blocks
                .get(b)
                .and_then(instrs)
                .and_then(|is| is.last())
                .is_some_and(|l| matches!(l.iced.mnemonic(), Mnemonic::Ret | Mnemonic::Retf))
        })
    });
    if !has_ret {
        return HashMap::new();
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Esp {
        Exact(i32),
        Unknown,
    }
    impl Esp {
        fn add(self, d: i32) -> Self {
            match self {
                Esp::Exact(a) => a.checked_add(d).map_or(Esp::Unknown, Esp::Exact),
                Esp::Unknown => Esp::Unknown,
            }
        }
        fn join(self, other: Self) -> Self {
            if self == other { self } else { Esp::Unknown }
        }
    }
    let slot = |r: Register| -> Option<usize> {
        match r {
            Register::ESP => Some(0),
            Register::EBP => Some(1),
            Register::EBX => Some(2),
            Register::ESI => Some(3),
            Register::EDI => Some(4),
            _ => None,
        }
    };
    let sub_slot = |r: Register| -> Option<usize> {
        match r {
            Register::ESP | Register::SP => Some(0),
            Register::EBP | Register::BP => Some(1),
            Register::EBX | Register::BX | Register::BL | Register::BH => Some(2),
            Register::ESI | Register::SI => Some(3),
            Register::EDI | Register::DI => Some(4),
            _ => None,
        }
    };

    let mut info = iced_x86::InstructionInfoFactory::new();
    let mut pops: HashMap<u32, i32> = HashMap::new();
    let mut step = |i: &iced_x86::Instruction, st: &mut [Esp; 5]| {
        use Mnemonic::*;
        if st.iter().all(|&s| s == Esp::Unknown) {
            return;
        }
        match i.mnemonic() {
            Push if i.op_count() == 1
                && !matches!(
                    i.code(),
                    Code::Push_r16 | Code::Push_rm16 | Code::Pushw_imm8 | Code::Push_imm16
                ) =>
            {
                st[0] = st[0].add(-4);
            }
            Pusha | Pushad => st[0] = st[0].add(-32),
            Pushfd => st[0] = st[0].add(-4),
            Pushf => st[0] = st[0].add(-2),
            Pop if i.op_count() == 1
                && !matches!(i.code(), Code::Pop_r16 | Code::Pop_rm16)
                && !(i.op0_kind() == OpKind::Register
                    && matches!(i.op0_register(), Register::ESP | Register::SP)) =>
            {
                if i.op0_kind() == OpKind::Register
                    && let Some(k) = sub_slot(i.op0_register())
                {
                    st[k] = Esp::Unknown;
                }
                st[0] = st[0].add(4);
            }
            Popa | Popad => {
                st[0] = st[0].add(32);
                for s in &mut st[1..] {
                    *s = Esp::Unknown;
                }
            }
            Popfd => st[0] = st[0].add(4),
            Popf => st[0] = st[0].add(2),
            Add | Sub
                if i.op0_kind() == OpKind::Register
                    && slot(i.op0_register()).is_some()
                    && matches!(
                        i.op1_kind(),
                        OpKind::Immediate8 | OpKind::Immediate8to32 | OpKind::Immediate32
                    ) =>
            {
                let k = slot(i.op0_register()).unwrap();
                let imm = match i.op1_kind() {
                    OpKind::Immediate8 => i.immediate8() as i32,
                    OpKind::Immediate8to32 => i.immediate8to32(),
                    OpKind::Immediate32 => i.immediate32() as i32,
                    _ => unreachable!(),
                };
                let delta = if i.mnemonic() == Add {
                    imm
                } else {
                    imm.wrapping_neg()
                };
                st[k] = st[k].add(delta);
            }
            Mov if i.op0_kind() == OpKind::Register && i.op1_kind() == OpKind::Register => {
                if let Some(dst) = slot(i.op0_register()) {
                    st[dst] = slot(i.op1_register()).map_or(Esp::Unknown, |src| st[src]);
                } else if let Some(dst) = sub_slot(i.op0_register()) {
                    st[dst] = Esp::Unknown;
                }
            }
            Lea if i.op0_kind() == OpKind::Register
                && slot(i.op0_register()).is_some()
                && i.memory_index() == Register::None =>
            {
                let dst = slot(i.op0_register()).unwrap();
                let disp = i.memory_displacement32() as i32;
                st[dst] = slot(i.memory_base()).map_or(Esp::Unknown, |b| st[b].add(disp));
            }
            Leave => {
                st[0] = st[1].add(4);
                st[1] = Esp::Unknown;
            }
            // Fast path: common instructions that cannot write tracked regs when op0 isn't tracked.
            Cmp | Test | Nop | Fninit | Fld | Fstp | Fst | Fadd | Fsub | Fmul | Fdiv => {}
            _ if st[1..].iter().all(|&s| s == Esp::Unknown)
                && !i.is_stack_instruction()
                && !matches!(i.mnemonic(), Xchg | Xadd)
                && !(i.op_count() > 0
                    && i.op0_kind() == OpKind::Register
                    && matches!(i.op0_register(), Register::ESP | Register::SP)) => {}
            _ => {
                for u in info.info(i).used_registers() {
                    if matches!(
                        u.access(),
                        iced_x86::OpAccess::Write
                            | iced_x86::OpAccess::CondWrite
                            | iced_x86::OpAccess::ReadWrite
                            | iced_x86::OpAccess::ReadCondWrite
                    ) && let Some(k) = sub_slot(u.register())
                    {
                        st[k] = Esp::Unknown;
                    }
                }
            }
        }
    };

    // Pre-filter eligible functions (non-split, non-hooked, all blocks decoded & unpatched).
    let eligible: Vec<&Func> =
        part.funcs
            .iter()
            .filter(|f| {
                !part.split.contains_key(&f.entry)
                    && !is_hooked(f.entry)
                    && f.blocks.contains(&f.entry)
                    && f.blocks.iter().all(|b| {
                        blocks.get(b).and_then(instrs).is_some_and(|is| {
                            !is.is_empty() && is.iter().all(|i| !is_patched(&i.iced))
                        })
                    })
            })
            .collect();
    let eligible_entries: HashSet<u32> = eligible.iter().map(|f| f.entry).collect();
    let mut waiters: HashMap<u32, Vec<usize>> = HashMap::new();
    let mut queue: VecDeque<usize> = (0..eligible.len()).collect();
    let mut in_queue = vec![true; eligible.len()];
    let mut state: HashMap<u32, [Esp; 5]> = HashMap::new();
    let mut work: Vec<u32> = Vec::new();
    let mut blocked: Vec<u32> = Vec::new();

    while let Some(idx) = queue.pop_front() {
        in_queue[idx] = false;
        let f = eligible[idx];
        if pops.contains_key(&f.entry) {
            continue;
        }
        state.clear();
        work.clear();
        blocked.clear();
        state.insert(
            f.entry,
            [
                Esp::Exact(0),
                Esp::Unknown,
                Esp::Unknown,
                Esp::Unknown,
                Esp::Unknown,
            ],
        );
        work.push(f.entry);
        let mut pop: Option<i32> = None;
        let mut ok = true;
        let push_edge =
            |to: u32, next: [Esp; 5], state: &mut HashMap<u32, [Esp; 5]>, work: &mut Vec<u32>| {
                match state.get_mut(&to) {
                    None => {
                        state.insert(to, next);
                        work.push(to);
                    }
                    Some(old) => {
                        let joined = std::array::from_fn(|k| old[k].join(next[k]));
                        if joined != *old {
                            *old = joined;
                            work.push(to);
                        }
                    }
                }
            };
        while let Some(bpc) = work.pop() {
            let Some(mut st) = state.get(&bpc).copied() else {
                continue;
            };
            let is = instrs(&blocks[&bpc]).unwrap();
            let (last, body) = is.split_last().unwrap();
            for i in body {
                step(&i.iced, &mut st);
            }
            let l = &last.iced;
            match l.flow_control() {
                FlowControl::Return => {
                    if !matches!(l.code(), Code::Retnd | Code::Retnd_imm16) {
                        ok = false;
                        break;
                    }
                    let Esp::Exact(d) = st[0] else {
                        ok = false;
                        break;
                    };
                    let imm = if l.op_count() == 1 && l.op0_kind() == OpKind::Immediate16 {
                        i32::from(l.immediate16())
                    } else {
                        0
                    };
                    if d < 0 || d.checked_add(imm).is_none_or(|p| p < 0) {
                        ok = false;
                        break;
                    }
                    let p = d + imm;
                    if pop.is_some_and(|prev| prev != p) {
                        ok = false;
                        break;
                    }
                    pop = Some(p);
                }
                FlowControl::Next => {
                    step(l, &mut st);
                    let next_pc = l.next_ip32();
                    if f.blocks.contains(&next_pc) {
                        push_edge(next_pc, st, &mut state, &mut work);
                    } else {
                        ok = false;
                        break;
                    }
                }
                FlowControl::UnconditionalBranch => {
                    let t = l.near_branch32();
                    if f.blocks.contains(&t) {
                        push_edge(t, st, &mut state, &mut work);
                    } else if let Some(&callee_pop) = pops.get(&t) {
                        // H366: follow direct tail jumps and jmp thunks, as facts.rs does.
                        let Esp::Exact(d) = st[0] else {
                            ok = false;
                            break;
                        };
                        if d < 0 || d.checked_add(callee_pop).is_none_or(|p| p < 0) {
                            ok = false;
                            break;
                        }
                        let p = d + callee_pop;
                        if pop.is_some_and(|prev| prev != p) {
                            ok = false;
                            break;
                        }
                        pop = Some(p);
                    } else {
                        if eligible_entries.contains(&t) && t != f.entry {
                            blocked.push(t);
                        }
                        ok = false;
                        break;
                    }
                }
                FlowControl::ConditionalBranch => {
                    let t = l.near_branch32();
                    let next_pc = l.next_ip32();
                    if !f.blocks.contains(&t) || !f.blocks.contains(&next_pc) {
                        ok = false;
                        break;
                    }
                    push_edge(t, st, &mut state, &mut work);
                    push_edge(next_pc, st, &mut state, &mut work);
                }
                FlowControl::IndirectBranch => {
                    let ip = l.ip32();
                    if part.incomplete_jumps.contains(&ip) {
                        ok = false;
                        break;
                    }
                    let Some(ts) = part.jump_targets.get(&ip) else {
                        ok = false;
                        break;
                    };
                    if ts.is_empty() || !ts.iter().all(|t| f.blocks.contains(t)) {
                        ok = false;
                        break;
                    }
                    for &t in ts {
                        push_edge(t, st, &mut state, &mut work);
                    }
                }
                FlowControl::Call => {
                    let next_pc = l.next_ip32();
                    if !f.blocks.contains(&next_pc) {
                        ok = false;
                        break;
                    }
                    let mut next = st;
                    next[0] = if l.op_count() == 1 && l.op0_kind() == OpKind::NearBranch32 {
                        let t = l.near_branch32();
                        match pops.get(&t).copied() {
                            Some(p) => st[0].add(p),
                            None => {
                                if eligible_entries.contains(&t) && t != f.entry {
                                    blocked.push(t);
                                }
                                Esp::Unknown
                            }
                        }
                    } else {
                        Esp::Unknown
                    };
                    push_edge(next_pc, next, &mut state, &mut work);
                }
                FlowControl::IndirectCall => {
                    let next_pc = l.next_ip32();
                    if !f.blocks.contains(&next_pc) {
                        ok = false;
                        break;
                    }
                    let mut next = st;
                    next[0] = Esp::Unknown;
                    push_edge(next_pc, next, &mut state, &mut work);
                }
                _ => {
                    ok = false;
                    break;
                }
            }
        }
        if ok && let Some(p) = pop {
            pops.insert(f.entry, p);
            if let Some(ws) = waiters.remove(&f.entry) {
                for w in ws {
                    if !in_queue[w] && !pops.contains_key(&eligible[w].entry) {
                        in_queue[w] = true;
                        queue.push_back(w);
                    }
                }
            }
        } else {
            for t in &blocked {
                waiters.entry(*t).or_default().push(idx);
            }
        }
    }
    pops
}

#[cfg(test)]
mod returns_float_tests {
    use super::*;

    /// The instructions in `bytes`, decoded as 32-bit code at 0x1000.
    fn decode(bytes: &[u8]) -> Vec<Instr> {
        let state = crate::State::default();
        iced_x86::Decoder::with_ip(32, bytes, 0x1000, iced_x86::DecoderOptions::NONE)
            .into_iter()
            .map(|iced| Instr {
                ip: state.module.local_addr(iced.ip32()),
                iced,
                hint: None,
            })
            .collect()
    }

    /// A call followed by fnstenv or fxsave (which store the x87 state, leaving the stack) and
    /// then fstp: the call returned a float in st(0). After fnsave or frstor the stack is
    /// replaced, so the result doesn't matter.
    #[test]
    fn state_stores_are_transparent() {
        let blocks = HashMap::default();
        // fnstenv [esp]; fstp dword [eax]
        assert_eq!(
            returns_float(&blocks, &decode(&[0xd9, 0x34, 0x24, 0xd9, 0x18])),
            1
        );
        // fxsave [eax]; fstp dword [eax]
        assert_eq!(
            returns_float(&blocks, &decode(&[0x0f, 0xae, 0x00, 0xd9, 0x18])),
            1
        );
        // fnsave [eax]; fstp dword [eax]
        assert_eq!(
            returns_float(&blocks, &decode(&[0xdd, 0x30, 0xd9, 0x18])),
            0
        );
        // frstor [eax]; fstp dword [eax]
        assert_eq!(
            returns_float(&blocks, &decode(&[0xdd, 0x20, 0xd9, 0x18])),
            0
        );
    }

    /// femms (0f 0e, AMD 3DNow!) is emms (0f 77) but for the registers' contents: not an x87
    /// instruction that takes a call's result, whatever its name. After a call, each is looked
    /// past: with fld1 (d9 e8) next, a push, the call returned no float; with fstp dword [eax]
    /// next, it did.
    #[test]
    fn femms_is_looked_past_as_emms_is() {
        let blocks = HashMap::default();
        for op in [0x0e, 0x77] {
            assert_eq!(
                returns_float(&blocks, &decode(&[0x0f, op, 0xd9, 0xe8])),
                0,
                "0f {op:02x}"
            );
            assert_eq!(
                returns_float(&blocks, &decode(&[0x0f, op, 0xd9, 0x18])),
                1,
                "0f {op:02x}"
            );
        }
    }
}

/// `<out>/funcs.map`: `S <1 if translated with --sse>`, then each translated function's extent, for tools that run one function on its
/// own (deusex-web tools/difftest: a translated function against a CPU emulator). Per function,
/// `F <entry> <group> <ret pop> <float ret> <has call> <blocks>` (group: the entry of the function
/// a chunk was split from, else its own; ret pop: the bytes its `ret imm16` pops, -1 without a
/// ret; float ret: x87 depth at its return), then `b <start> <end>` per block (end exclusive).
pub fn write_funcs_map(
    outdir: &str,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    ret_depths: &HashMap<u32, usize>,
) -> anyhow::Result<()> {
    use std::fmt::Write;
    let mut out = String::with_capacity(part.owner.len() * 24);
    let _ = writeln!(out, "# theseus funcs map 1");
    // Translated with --sse: cpuid reports SSE2 (runtime cpuid_sse2), so feature checks choose
    // the SSE paths.
    let _ = writeln!(out, "S {}", super::sse() as u8);
    for f in &part.funcs {
        let group = part.split.get(&f.entry).copied().unwrap_or(f.entry);
        let mut pop = -1i64;
        let mut call = false;
        let mut lines = String::new();
        let mut inlined = String::new();
        for &b in &f.blocks {
            let Some(ins) = blocks.get(&b).and_then(instrs) else {
                continue;
            };
            let Some(last) = ins.last() else { continue };
            for i in ins {
                // A call tc emits inline (_ftol): no call at run time.
                if i.iced.mnemonic() == Mnemonic::Call {
                    let hint = i.hint.as_deref().or_else(|| match near_target(&i.iced) {
                        Some(t) => match resolve_call(blocks, t) {
                            CallTarget::Builtin(h) => Some(h),
                            CallTarget::Code(_) => None,
                        },
                        None => None,
                    });
                    if hint.is_some_and(is_inlined_builtin) {
                        let _ = writeln!(inlined, "i {:#x}", i.iced.next_ip32());
                    }
                }
                match i.iced.mnemonic() {
                    Mnemonic::Ret => {
                        let n = if i.iced.op_count() == 1 {
                            i.iced.immediate16() as i64
                        } else {
                            0
                        };
                        pop = pop.max(n);
                    }
                    Mnemonic::Call => call = true,
                    _ => {}
                }
            }
            let _ = writeln!(lines, "b {b:#x} {:#x}", last.iced.next_ip32());
        }
        let fret = ret_depths.get(&group).copied().unwrap_or(0);
        let _ = writeln!(
            out,
            "F {:#x} {group:#x} {pop} {fret} {} {}",
            f.entry,
            call as u8,
            f.blocks.len()
        );
        out.push_str(&lines);
        out.push_str(&inlined);
        // The x87 depth change the static plan assumes at each call (the stack in locals is
        // taken from ctx after it, so a stub standing in for the callee must match it).
        if let Some(plan) = function_has_fpu(f, blocks)
            .then(|| analyze_fpu(f, part, blocks, ret_depths))
            .flatten()
        {
            let mut effects: Vec<_> = plan.call_effect.iter().collect();
            effects.sort();
            for (ret, e) in effects {
                let _ = writeln!(out, "x {ret:#x} {e}");
            }
        }
    }
    crate::write_if_changed(&format!("{outdir}/funcs.map"), out.as_bytes())
}

#[cfg(test)]
mod spin_tests {
    use super::*;

    fn decode(bytes: &[u8]) -> iced_x86::Instruction {
        iced_x86::Decoder::with_ip(32, bytes, 0x401000, iced_x86::DecoderOptions::NONE).decode()
    }

    /// The globals a loop may share with other threads get a barrier: a writable section's,
    /// or outside the image. A read-only section's (x87 float constants), a register-based
    /// address, `lea` and the thread block (`fs:`) don't.
    #[test]
    #[allow(clippy::single_range_in_vec_init)] // one writable section: a Vec of ranges, not of addresses
    fn shared_access_is_writable_globals() {
        let module = crate::Module::Windows(crate::WindowsModule {
            image_base: 0x400000,
            image_size: 0x5000,
            writable: vec![0x403000..0x404000],
            ..Default::default()
        });
        let shared = |bytes: &[u8]| shared_access(&module, &decode(bytes));
        assert!(shared(&[0xff, 0x05, 0x0c, 0x30, 0x40, 0x00])); // inc dword [40300Ch]
        assert!(shared(&[0x83, 0x3d, 0x10, 0x30, 0x40, 0x00, 0x00])); // cmp dword [403010h],0
        assert!(shared(&[0xa1, 0x00, 0x00, 0x80, 0x00])); // mov eax,[800000h]: outside
        assert!(!shared(&[0xd8, 0x0d, 0x08, 0x20, 0x40, 0x00])); // fmul dword [402008h]
        assert!(!shared(&[0x8b, 0x06])); // mov eax,[esi]
        assert!(!shared(&[0x8d, 0x05, 0x0c, 0x30, 0x40, 0x00])); // lea eax,[40300Ch]
        assert!(!shared(&[0x64, 0xa1, 0x18, 0x00, 0x00, 0x00])); // mov eax,fs:[18h]
    }

    /// Stores, read-modify-writes and pushes write memory (no spin check: spin_heads); loads,
    /// compares and `lea` don't.
    #[test]
    fn stores_memory_is_writes() {
        let mut info = iced_x86::InstructionInfoFactory::new();
        let mut stores = |bytes: &[u8]| stores_memory(&mut info, &decode(bytes));
        assert!(stores(&[0x89, 0x06])); // mov [esi],eax
        assert!(stores(&[0xff, 0x05, 0x0c, 0x30, 0x40, 0x00])); // inc dword [40300Ch]
        assert!(stores(&[0x50])); // push eax
        assert!(!stores(&[0x8b, 0x41, 0x04])); // mov eax,[ecx+4]
        assert!(!stores(&[0x83, 0x39, 0x00])); // cmp dword [ecx],0
        assert!(!stores(&[0x8d, 0x41, 0x04])); // lea eax,[ecx+4]
    }

    #[test]
    fn spin_shape_copied_pointer() {
        let spin = |bytes: &[u8]| {
            let code: Vec<_> =
                iced_x86::Decoder::with_ip(32, bytes, 0x401000, iced_x86::DecoderOptions::NONE)
                    .into_iter()
                    .collect();
            spin_shape(
                &mut iced_x86::InstructionInfoFactory::new(),
                &code.iter().collect::<Vec<_>>(),
            )
        };
        // mov ecx,eax / fadd [ecx] / add eax,8 / cmp eax,esi / jne head
        assert!(!spin(&[
            0x8b, 0xc8, 0xdc, 0x01, 0x83, 0xc0, 8, 0x3b, 0xc6, 0x75, 0xf5
        ]));
        // A bound reloaded from shared memory can change on every trip.
        assert!(spin(&[
            0x8b, 0xc8, 0x8b, 0x31, 0x83, 0xc0, 8, 0x3b, 0xc6, 0x75, 0xf5
        ]));
        // Even a partial write to the induction variable is significant.
        assert!(spin(&[
            0x8b, 0xc8, 0x8a, 0x01, 0x83, 0xc0, 8, 0x3b, 0xc6, 0x75, 0xf5
        ]));
        // A shared flag can also control an early loop exit.
        assert!(spin(&[
            0x8b, 0xc8, 0x39, 0x11, 0x74, 0x07, 0x83, 0xc0, 8, 0x3b, 0xc6, 0x75, 0xf3
        ]));
        // The branch may instead test a shared flag through the copy.
        assert!(spin(&[0x8b, 0xc8, 0x83, 0xc0, 8, 0x3b, 0x31, 0x75, 0xf7]));
    }

    /// The spin-wait shape: a struct member spin and a double indirection are spins; strlen and
    /// memchr (an address register stepped) and a loop that stores are not.
    #[test]
    fn spin_shape_is_not_a_scan() {
        let mut info = iced_x86::InstructionInfoFactory::new();
        let mut spin = |code: &[&[u8]]| {
            let is: Vec<iced_x86::Instruction> = code.iter().map(|b| decode(b)).collect();
            spin_shape(&mut info, &is.iter().collect::<Vec<_>>())
        };
        // mov eax,[ecx+4]; cmp eax,1; jne; mov eax,[ecx+8]; jmp (hangs.c statespin)
        assert!(spin(&[
            &[0x8b, 0x41, 0x04],
            &[0x83, 0xf8, 0x01],
            &[0x75, 0x05],
            &[0x8b, 0x41, 0x08],
            &[0xeb, 0xf3]
        ]));
        // mov ecx,[esi+4]; cmp dword [ecx],1; je
        assert!(spin(&[
            &[0x8b, 0x4e, 0x04],
            &[0x83, 0x39, 0x01],
            &[0x74, 0xf8]
        ]));
        // cmp byte [ecx+eax+1],0; lea eax,[eax+1]; jne (strlen)
        assert!(!spin(&[
            &[0x80, 0x7c, 0x01, 0x01, 0x00],
            &[0x8d, 0x40, 0x01],
            &[0x75, 0xf6]
        ]));
        // cmp byte [ecx+eax],21h; je; inc eax; cmp eax,0FF0h; jne (memchr)
        assert!(!spin(&[
            &[0x80, 0x3c, 0x01, 0x21],
            &[0x74, 0x0d],
            &[0x40],
            &[0x3d, 0xf0, 0x0f, 0x00, 0x00],
            &[0x75, 0xf2]
        ]));
        // inc dword [40300Ch]; jmp (stores)
        assert!(!spin(&[
            &[0xff, 0x05, 0x0c, 0x30, 0x40, 0x00],
            &[0xeb, 0xf8]
        ]));
    }
}
