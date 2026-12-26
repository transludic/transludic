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

use super::dataflow::{self, Analysis, Cfg};
use super::guards;
use super::structure;
use super::{CodeGen, get_reg, long_mode};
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
    /// a suspected neighbour): their fallback exit to the dispatcher is reachable (H181/H182).
    pub incomplete_jumps: HashSet<u32>,
    /// Trimmed valid-code targets per incomplete jump-table dispatch (H215): kept enterable in
    /// `Kept::new` so real cases cut off by `trim_adjacent_tables` stay compiled.
    pub trimmed_jump_targets: HashMap<u32, Vec<u32>>,
    pub funcs: Vec<Func>,
    /// block address -> entry of the function that dispatch uses for it
    pub owner: BTreeMap<u32, u32>,
    /// total block instances emitted, counting blocks shared by several functions
    pub emitted_blocks: usize,
    /// Chunks of functions too big to compile as one (see MAX_FUNC_BLOCKS): chunk entry ->
    /// the entry of the function it was split from.
    pub split: HashMap<u32, u32>,
}

impl Partition {
    /// H215 / H243: attach `incomplete_jumps` and `trimmed_jump_targets` after partitioning.
    /// Any trimmed valid-code target already inside the jump's own function (`f.blocks`) is
    /// restored directly into `self.jump_targets[&at]` (while keeping `at` in `incomplete_jumps`),
    /// so real in-function cases (overlapping interior tables H181, biased bases H181, negative
    /// indices H182) stay compiled as direct in-function branches — consistent across `tcir`,
    /// `ir_depths`, `callflags`, and `looplist` — without marking them `OUTSIDE` in `Kept::new`
    /// and forcing spurious `tm_*` second bodies on large switch-heavy functions.
    pub fn attach_trimmed(
        &mut self,
        incomplete_jumps: HashSet<u32>,
        trimmed_jump_targets: HashMap<u32, Vec<u32>>,
        blocks: &HashMap<u32, Block>,
    ) {
        self.incomplete_jumps = incomplete_jumps;
        self.trimmed_jump_targets = trimmed_jump_targets;
        if self.incomplete_jumps.is_empty() || self.trimmed_jump_targets.is_empty() {
            return;
        }
        for f in &self.funcs {
            for &b in &f.blocks {
                let Some(last) = blocks.get(&b).and_then(instrs).and_then(|is| is.last()) else {
                    continue;
                };
                let at = last.ip.to_addr();
                if !self.incomplete_jumps.contains(&at) {
                    continue;
                }
                let Some(trimmed) = self.trimmed_jump_targets.get(&at) else {
                    continue;
                };
                let entry = self.jump_targets.entry(at).or_default();
                let mut added = false;
                for &t in trimmed {
                    if f.blocks.contains(&t) && !entry.contains(&t) {
                        entry.push(t);
                        added = true;
                    }
                }
                if added {
                    entry.sort();
                    entry.dedup();
                }
            }
        }
    }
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

thread_local! {
    /// Set while gen_func_instr catches a codegen panic, whose message the panic hook (see
    /// gen_funcs) keeps out of the log; other panics are reported.
    pub(super) static CATCHING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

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
        trimmed_jump_targets: HashMap::new(),
        funcs,
        owner,
        emitted_blocks,
        split,
    }
}

/// The ABI has DF clear at every call and return, and flags dead there; translated code
/// starts with default flags (DF=0), so nothing needs to cross. String ops, which do read DF,
/// sync the full flags through ctx themselves.
const SPILL_DF: &str = "";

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

impl CodeGen<'_> {
    /// Whether `addr` is the target of a jump back from a later block of `f` (a loop head).
    fn is_loop_head(
        &self,
        f: &Func,
        part: &Partition,
        blocks: &HashMap<u32, Block>,
        addr: u32,
    ) -> bool {
        let mut heads = self.loop_heads.borrow_mut();
        if heads.0 != f.entry || heads.1.is_empty() && f.entry != 0 {
            *heads = (f.entry, loop_heads(f, part, blocks));
        }
        heads.1.contains(&addr)
    }

    /// Whether `addr` heads a loop that gets `runtime::loop_barrier()` (TC_LOOP_BARRIER=1, for
    /// guest threads in parallel). The barrier makes the loop's guest memory accesses
    /// happen in memory each time round, and is a safepoint (SuspendThread). Without it LLVM
    /// keeps guest words in registers across iterations of a loop with no call:
    /// `for (;;) counter++;` never stored at all, and `while (!stop) n++;` reads `stop` once
    /// (deusex-web threads/PARALLEL.md, hangs.c counting and suspend).
    ///
    /// But any barrier in a loop also stops LLVM unrolling, vectorizing and keeping values in
    /// registers there (the benchmark's palette loop took 2x as long), so only loops that may
    /// wait on or be watched by another thread get one:
    /// - a loop with no exit (it ends only when another thread changes something, if ever);
    /// - a loop that accesses memory at an absolute address outside the module's read-only
    ///   sections: the globals threads share as flags and counters;
    /// - a loop with a call or an interrupt (the barrier costs nothing beside it, and an inlined
    ///   callee may touch anything);
    /// - a loop with `pause` (a spin-wait by its own account);
    /// - a loop of the spin-wait shape (spin_shape: at most SPIN_MAX instructions, no store, not a
    ///   scan; `while (obj->state == BUSY) {}` through a pointer);
    /// - a loop with a way round that waits for another thread by what it reads, however long it
    ///   is (waits.rs).
    ///
    /// Others, the counted loops over pointers that are most of a game's hot loops, end on their
    /// own: their stores are in memory when they do, and a SuspendThread waits for the next
    /// safepoint after. A loop is approximated by its head's address range: from the head to
    /// the furthest block that jumps back to it.
    fn needs_barrier(
        &self,
        f: &Func,
        part: &Partition,
        blocks: &HashMap<u32, Block>,
        addr: u32,
    ) -> bool {
        let mut heads = self.barrier_heads.borrow_mut();
        heads.take_if(|(entry, _)| *entry != f.entry);
        let make = || (f.entry, barrier_heads(self.module, f, part, blocks));
        heads.get_or_insert_with(make).1.contains(&addr)
    }

    /// Whether `addr` heads a loop that may wait for another thread with no call in it, and so
    /// gets a spin check (spin_heads): Some(true) for a loop with `pause`.
    fn spin_kind(
        &self,
        f: &Func,
        part: &Partition,
        blocks: &HashMap<u32, Block>,
        addr: u32,
    ) -> Option<bool> {
        if !spin_checks() {
            return None;
        }
        let mut heads = self.spin_heads.borrow_mut();
        heads.take_if(|(entry, _)| *entry != f.entry);
        let make = || (f.entry, spin_heads(self.module, f, part, blocks));
        heads.get_or_insert_with(make).1.get(&addr).copied()
    }

    /// What crosses a flat-DOS call or return for `flags`:
    /// - Arithmetic flags only when the callee/caller reads them (`arith_live`).
    /// - `DF` only when this function can write `DF` (`mode.writes_df`).
    /// When neither is needed, nothing is spilled so `ctx.cpu.flags`'s existing `DF` stays intact.
    fn spill_flags_kind(&self, mode: &FnMode, arith_live: bool) -> &'static str {
        if !self.module.is_flat_dos() {
            return SPILL_DF;
        }
        match (arith_live, mode.writes_df) {
            (true, true) => "ctx.cpu.flags = flags.to_flags();",
            (true, false) => "flags.spill_arith(&mut ctx.cpu.flags);",
            (false, true) => "ctx.cpu.flags.set(Flags::DF, flags.df);",
            (false, false) => "",
        }
    }

    /// Spill all flags for non-call/non-ret boundaries (syncs, tail jumps, interrupts, gaps):
    /// flat-DOS functions that never write `DF` preserve `ctx.cpu.flags`'s `DF` bit.
    fn spill_all_flags(&self, mode: &FnMode) -> &'static str {
        if self.module.is_flat_dos() && !mode.writes_df {
            "flags.spill_arith(&mut ctx.cpu.flags);"
        } else {
            "ctx.cpu.flags = flags.to_flags();"
        }
    }
}

fn flag(f: &str) -> String {
    format!("flags.contains(Flags::{f})")
}

/// The condition under which a conditional jump is taken.
fn jcc_cond(m: Mnemonic) -> Option<String> {
    use Mnemonic::*;
    Some(match m {
        Je => flag("ZF"),
        Jne => format!("!{}", flag("ZF")),
        Jb => flag("CF"),
        Jae => format!("!{}", flag("CF")),
        Ja => format!("!{} && !{}", flag("CF"), flag("ZF")),
        Jbe => format!("({} || {})", flag("CF"), flag("ZF")),
        Js => flag("SF"),
        Jns => format!("!{}", flag("SF")),
        Jl => format!("({} != {})", flag("SF"), flag("OF")),
        Jge => format!("({} == {})", flag("SF"), flag("OF")),
        Jg => format!("(!{} && {} == {})", flag("ZF"), flag("SF"), flag("OF")),
        Jle => format!("({} || {} != {})", flag("ZF"), flag("SF"), flag("OF")),
        Jp => flag("PF"),
        Jnp => format!("!{}", flag("PF")),
        Jo => flag("OF"),
        Jno => format!("!{}", flag("OF")),
        Jecxz if long_mode() => "(regs.rcx as u32) == 0".into(),
        Jrcxz => "regs.rcx == 0".into(),
        Jecxz => "regs.ecx == 0".into(),
        Jcxz => "(regs.ecx & 0xffff) == 0".into(),
        _ => return None,
    })
}

/// Does generated statement text call a Context method that reads or writes the CPU state
/// behind our back (anything but ctx.memory / ctx.cpu / ctx.cpu64.xmm field access, and
/// ctx.cpu64.regs field access in 64-bit code)?
///
/// The XMM registers (`ctx.cpu64.xmm`) are never held in locals, and nothing else lives
/// there: SSE text works on them in place while its general registers, flags (comiss's
/// `&mut ctx.cpu.flags`) and memory are rewritten to the locals like any instruction's
/// (issue 2288: the sync around every SSE instruction was over a quarter of Crysis's
/// translated time). 64-bit code keeps rax..r15 (and gs_base) in `Regs64` locals, so its
/// `ctx.cpu64.regs.<field>` is rewritten like 32-bit code's `ctx.cpu.regs.<field>`
/// (issue 890: every 64-bit instruction was wrapped in a 16-register spill/reload).
fn needs_sync(text: &str) -> bool {
    let long = long_mode();
    let bytes = text.as_bytes();
    let is_ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut i = 0;
    while let Some(off) = text[i..].find("ctx") {
        let at = i + off;
        let end = at + 3;
        i = end;
        if at > 0 && is_ident(bytes[at - 1]) || end < bytes.len() && is_ident(bytes[end]) {
            continue; // part of a longer identifier
        }
        let after = &text[end..];
        // Field accesses on memory and CPU state are rewritten or safe; anything else
        // (a method call, or ctx passed to a helper like `sahf(ctx)`) needs real state.
        if !(after.starts_with(".memory")
            || after.starts_with(".cpu.")
            || after.starts_with(".cpu64.xmm[")
            || long && after.starts_with(".cpu64.regs."))
        {
            return true;
        }
    }
    false
}

/// Rewrite block-mode instruction text to operate on the function's local registers/flags
/// (and MMX registers, when the function keeps them in locals; x87 arithmetic tests the
/// function's `x87p` when `x87p`, see X87P_REFRESH).
#[cfg(test)]
pub(super) fn localize(text: &str, mmx: bool, static_fpu: bool, x87p: bool) -> String {
    localize_in(text, mmx, static_fpu, x87p, false)
}

fn localize_in(text: &str, mmx: bool, static_fpu: bool, x87p: bool, preserve_df: bool) -> String {
    let mut text = if mmx {
        text.replace("ctx.cpu.mmx", "mmx")
    } else {
        text.to_string()
    };
    if x87p {
        for op in ["add", "sub", "mul", "div", "sqrt", "to_f32"] {
            text = text.replace(
                &format!("x87_{op}(ctx.cpu.fpu.control, "),
                &format!("x87_{op}_p(x87p, &ctx.cpu.fpu.control, "),
            );
        }
    }
    if static_fpu {
        // The last compare result lives in a local too (fcom -> fnstsw -> sahf -> jcc).
        text = text
            .replace("ctx.cpu.fpu.cc", "fcc")
            .replace("ctx.cpu.fpu.status()", "fcc");
    }
    let text = text.as_str();
    let mut out = String::new();
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("//") {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        let mut line = line.to_string();
        for w in ["32", "64"] {
            if let Some(inner) = t
                .strip_prefix(&format!("ctx.push{w}("))
                .and_then(|r| r.strip_suffix(");"))
            {
                line = format!(
                    "{{ let pushed: u{w} = {inner}; push{w}(&mut regs, &mut mem, pushed); }}"
                );
            }
            let pop = format!("ctx.pop{w}()");
            if line.contains(&pop) {
                line = format!(
                    "let popped = pop{w}(&mut regs, &mem); {}",
                    line.replace(&pop, "popped")
                );
            }
        }
        out.push_str(&line);
        out.push('\n');
    }
    if needs_sync(&out) {
        // Rare instructions implemented as Context methods (string ops, cpuid, enter/leave,
        // pushad...): run them on the real CPU state. Inner text keeps using ctx.cpu.
        let (w, cpu) = if long_mode() {
            ("64", "cpu64")
        } else {
            ("", "cpu")
        };
        // A Context method may run other code (a flat DOS program's interrupt handler).
        let x87p = if x87p { X87P_REFRESH } else { "" };
        let spill_flags = if preserve_df {
            "flags.spill_arith(&mut ctx.cpu.flags);"
        } else {
            "ctx.cpu.flags = flags.to_flags();"
        };
        return format!(
            "regs.spill{w}(&mut ctx.{cpu}.regs); {spill_flags}\n{text}regs.reload{w}(&ctx.{cpu}.regs); flags = LFlags::from_flags(ctx.cpu.flags);{x87p}\n"
        );
    }
    // A string op leaves DF in the Context (above), and nothing stores the flags at a call: the
    // instruction that clears it does so there too.
    if text.contains("ctx.cpu.flags.set(Flags::DF, false);") {
        out.push_str("CTX.cpu.flags.remove(Flags::DF);\n");
    } else if text.contains("ctx.cpu.flags = Flags::from_bits_retain(") {
        out.push_str("CTX.cpu.flags = flags.to_flags();\n");
    }
    out.replace("ctx.memory.", "mem.")
        .replace("ctx.cpu64.regs", "regs")
        .replace("ctx.cpu.regs", "regs")
        .replace(
            "ctx.cpu.flags = Flags::from_bits_retain(",
            "flags = LFlags::from_bits_retain(",
        )
        .replace("ctx.cpu.flags", "flags")
        .replace("CTX.", "ctx.")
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
    /// The furthest block that jumps back to the head.
    pub last: u32,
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
        set.insert(head, Loop { last, barrier, why });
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

/// Static x87 plan for one function: the stack depth on entry to each block, and after each
/// call instruction.
pub struct FpuPlan {
    depth_in: HashMap<u32, usize>,
    after_call: HashMap<u32, usize>,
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

fn uses_fpu_state_image(f: &Func, blocks: &HashMap<u32, Block>) -> bool {
    f.blocks.iter().any(|b| {
        instrs(&blocks[b])
            .unwrap()
            .iter()
            .any(|i| is_fpu_state_image(i.iced.mnemonic()))
    })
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

/// TC_KEEP_FUNCS=<file>: prune to profile (deusex-web plans/MODULE_USAGE.md, option 3b). The
/// file lists, in hex (whitespace-separated, `#` comments), the program's code a profile reached:
/// function entries or block addresses, of any module. A function of this module is kept ("hot")
/// if its entry or one of its blocks is listed, it is the module's entry or hooked (TC_HOOK), or
/// hot code here names it directly (a call, a tail jump, a guarded call: the closure, so that no
/// direct call has to leave the hot code). The rest is "cold": generated into
/// `generated/cold_NN.rs` (build-wasm.sh moves it into a wasm module of its own) and listed in
/// `<out>/cold.funcs`, which the runtime reads (THESEUS_COLD, runtime cold.rs) to run it in the
/// interpreter until that module is there. Unset: nothing is cold, and the output is as without.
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
    static TEST_HOOKED: std::cell::RefCell<Option<Vec<u32>>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub fn with_hooked_for_test<T>(addrs: &[u32], f: impl FnOnce() -> T) -> T {
    struct Guard(Option<Vec<u32>>);
    impl Drop for Guard {
        fn drop(&mut self) {
            TEST_HOOKED.with(|h| *h.borrow_mut() = self.0.take());
        }
    }
    let prev = TEST_HOOKED.with(|h| h.borrow_mut().replace(addrs.to_vec()));
    let _g = Guard(prev);
    f()
}

/// TC_HOOK=<hex address>[,...]: the functions that get an entry hook (gen_hook).
pub fn is_hooked(addr: u32) -> bool {
    #[cfg(test)]
    if let Some(found) = TEST_HOOKED.with(|h| h.borrow().as_ref().map(|v| v.contains(&addr))) {
        return found;
    }
    static HOOKED: std::sync::OnceLock<Vec<u32>> = std::sync::OnceLock::new();
    HOOKED
        .get_or_init(|| {
            std::env::var("TC_HOOK")
                .map(|v| {
                    v.split(',')
                        .filter_map(|a| u32::from_str_radix(a.trim_start_matches("0x"), 16).ok())
                        .collect()
                })
                .unwrap_or_default()
        })
        .contains(&addr)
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

fn function_has_mmx(f: &Func, blocks: &HashMap<u32, Block>) -> bool {
    if uses_fpu_state_image(f, blocks) {
        return false;
    }
    f.blocks.iter().any(|b| {
        instrs(&blocks[b]).unwrap().iter().any(|i| {
            (0..i.iced.op_count())
                .any(|n| i.iced.op_kind(n) == OpKind::Register && i.iced.op_register(n).is_mm())
        })
    })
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

/// Project Rust mode's plan onto the IR block entries, including splits within a block.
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
    let cfg = Cfg::new(f, blocks, &part.jump_targets);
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
        after_call: a.after_call,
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
/// Flat DOS: the functions that read flags at their entry (see flaglive::CallFlags): those that
/// do themselves, then those that call one of them first; and the functions whose callers
/// read the flags they return (their ret keeps the flags live, issue 880); until nothing
/// changes.
pub fn find_flag_readers(
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    taken: &std::collections::HashSet<u32>,
) {
    let mode = flag_modes(part, blocks, taken);
    *super::flaglive::CALL_FLAGS
        .write()
        .unwrap_or_else(|e| e.into_inner()) = mode;
}

/// find_flag_readers' fixpoint, without setting CALL_FLAGS. `taken`: the code addresses the
/// program stores (an LE's fixups to code): the callees a call through a pointer may reach.
pub fn flag_modes(
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    taken: &std::collections::HashSet<u32>,
) -> super::flaglive::CallFlags {
    use super::flaglive::CallFlags;
    use std::collections::HashSet;
    // A function that hands its flags back hands back those of the functions it tail-jumps
    // to (their ret is its ret); through a jump with no known target, those of any function
    // whose address is taken, as for a call through a pointer.
    let exits: HashMap<u32, (Vec<u32>, bool)> = part
        .funcs
        .iter()
        .map(|f| {
            let cfg = Cfg::new(f, blocks, &part.jump_targets);
            (f.entry, super::flaglive::exits(&cfg))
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

/// flaglive::live_in_calls of one function (TC_FLAGS_LIVE=0: everything live).
pub fn flags_live_in_calls(
    f: &Func,
    part: &Partition,
    blocks: &HashMap<u32, Block>,
    mode: &super::flaglive::CallFlags,
) -> (HashMap<u32, u32>, std::collections::HashSet<u32>, bool) {
    if std::env::var("TC_FLAGS_LIVE").as_deref() == Ok("0") {
        return (HashMap::new(), Default::default(), false);
    }
    super::flaglive::live_in_calls(&Cfg::for_part(f, blocks, part), mode)
}

fn flags_live_in(f: &Func, part: &Partition, blocks: &HashMap<u32, Block>) -> HashMap<u32, u32> {
    if std::env::var("TC_FLAGS_LIVE").as_deref() == Ok("0") {
        return HashMap::new();
    }
    super::flaglive::live_in(&Cfg::for_part(f, blocks, part))
}

struct FnMode {
    mmx: bool,
    fpu: Option<FpuPlan>,
    /// Flags live at each block's start (flaglive); TC_FLAGS_LIVE=0 turns it off (all live).
    flags_in: HashMap<u32, u32>,
    /// Flat DOS: whether the function reads or writes `DF` (split chunks count as both).
    reads_df: bool,
    writes_df: bool,
    /// Register masks (regmask.rs): the registers kept in locals, and the dirty ones at each
    /// call and ret. None: every spill and reload moves all eight.
    regs: Option<(u8, HashMap<u32, u8>)>,
    /// Generating block code for structure.rs: jumps within the function are placeholders.
    structured: bool,
    /// The function has x87 arithmetic, which tests the local `x87p` (X87P_REFRESH) rather than
    /// the control word in ctx (runtime fpu_pc.rs x87_add_p; deusex-web issue 2620).
    x87p: bool,
}

/// Whether function `f` reads or writes the direction flag (`DF`).
/// Split chunks count as both because control transfers between siblings carry full flags.
fn function_df_access(f: &Func, part: &Partition, blocks: &HashMap<u32, Block>) -> (bool, bool) {
    if part.split.contains_key(&f.entry) {
        return (true, true);
    }
    let (mut reads, mut writes) = (false, false);
    for b in &f.blocks {
        let Some(code) = blocks.get(b).and_then(instrs) else {
            continue;
        };
        for i in code {
            let x = &i.iced;
            let m = x.mnemonic();
            if matches!(
                m,
                Mnemonic::Cld
                    | Mnemonic::Std
                    | Mnemonic::Popf
                    | Mnemonic::Popfd
                    | Mnemonic::Popfq
                    | Mnemonic::Iret
                    | Mnemonic::Iretd
            ) || (x.rflags_written() & iced_x86::RflagsBits::DF) != 0
            {
                writes = true;
            }
            if matches!(m, Mnemonic::Pushf | Mnemonic::Pushfd | Mnemonic::Pushfq)
                || (x.rflags_read() & iced_x86::RflagsBits::DF) != 0
            {
                reads = true;
            }
            if reads && writes {
                return (true, true);
            }
        }
    }
    (reads, writes)
}

fn ret_reads_flags(entry: u32, split: bool) -> bool {
    if split || std::env::var("TC_FLAGS_LIVE").as_deref() == Ok("0") {
        return true;
    }
    let mode = super::flaglive::CALL_FLAGS
        .read()
        .unwrap_or_else(|e| e.into_inner());
    match &*mode {
        super::flaglive::CallFlags::Readers { ret, .. } => ret.contains(&entry),
        _ => true,
    }
}

fn call_reads_flags(last: &Instr, blocks: &HashMap<u32, Block>) -> bool {
    if std::env::var("TC_FLAGS_LIVE").as_deref() == Ok("0") {
        return true;
    }
    let Some(t) = near_target(&last.iced) else {
        return true;
    };
    let mode = super::flaglive::CALL_FLAGS
        .read()
        .unwrap_or_else(|e| e.into_inner());
    match &*mode {
        super::flaglive::CallFlags::Readers { entry, .. } => {
            if entry.contains(&t) {
                return true;
            }
            match resolve_call(blocks, t) {
                CallTarget::Code(real) => entry.contains(&real),
                CallTarget::Builtin(_) => true,
            }
        }
        _ => true,
    }
}

/// `x87p`, the function's copy of whether the control word is plain (runtime x87_cw_plain: RC
/// nearest, PC 53 or 64 bits): set at every entry into the function body (gen_prologue, which
/// also covers resumed return addresses and the structured form's entries) and again wherever
/// other code may have changed the control word since: after each call (reload, reload_after),
/// each instruction that loads the control word (writes_fpu_control), each Context method
/// (localize), a divide-error handler's resume (func_divide_error) and a flat DOS interrupt
/// (gen_func_block_code). Paths that leave the function (translation gaps, unwinding) need none.
const X87P_REFRESH: &str = "x87p = x87_cw_plain(ctx.cpu.fpu.control);";

/// An x87 operation testing `x87p` (localize), as version_x87_segment finds it.
const X87P_OP: &str = "_p(x87p, ";

/// The start of a versioned segment (version_x87_segment), as x87p_generic finds it.
const X87P_SEGMENT: &str = "if x87p {\n";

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

    fn reg_plan(
        &self,
        f: &Func,
        part: &Partition,
        blocks: &HashMap<u32, Block>,
    ) -> Option<(u8, HashMap<u32, u8>)> {
        if self.reg_writes.is_empty() {
            return None;
        }
        Some((
            super::regmask::local(f, blocks, part),
            super::regmask::dirty_at(f, blocks, part),
        ))
    }

    /// Store the registers dirty at call or ret `ip` (plus esp, which the call's push or the
    /// ret's pop just changed); everything the function keeps if `ip` wasn't analyzed.
    fn spill_at(&self, mode: &FnMode, ip: u32) -> String {
        let Some((local, dirty)) = &mode.regs else {
            return self.spill(mode);
        };
        let m = dirty.get(&ip).map_or(*local, |d| (d | 1 << 4) & local);
        let mut s = format!("regs.spill_m::<{m:#x}>(&mut ctx.cpu.regs);");
        if mode.mmx {
            s.push_str(" mmx.spill(&mut ctx.cpu.mmx);");
        }
        s
    }

    /// After a call: reload the registers the callee may change (`changes`) that this
    /// function keeps in locals, and `x87p` unless the callee `keeps` the control word
    /// (x87cw.rs).
    fn reload_after(&self, mode: &FnMode, changes: u8, keeps: bool) -> String {
        let Some((local, _)) = &mode.regs else {
            return self.reload(mode, keeps);
        };
        let mut s = format!("regs.reload_m::<{:#x}>(&ctx.cpu.regs);", changes & local);
        if mode.mmx {
            s.push_str(" mmx.reload(&ctx.cpu.mmx);");
        }
        if mode.x87p && !keeps {
            s.push(' ');
            s.push_str(X87P_REFRESH);
        }
        s
    }

    /// TC_REGMASK=check: after a call returns normally, the registers kept in locals that the
    /// callee's summary says it doesn't change must equal ctx's (runtime::regmask_check).
    fn regmask_check(&self, mode: &FnMode, ip: u32, changes: u8) -> String {
        match &mode.regs {
            Some((local, _))
                if local & !changes != 0
                    && std::env::var("TC_REGMASK").as_deref() == Ok("check") =>
            {
                format!(
                    "regmask_check({ip:#x}, {:#x}, &regs, &ctx.cpu.regs);",
                    local & !changes
                )
            }
            _ => String::new(),
        }
    }

    fn spill(&self, mode: &FnMode) -> String {
        let mut s = "regs.spill(&mut ctx.cpu.regs);".to_string();
        if long_mode() {
            s = "regs.spill64(&mut ctx.cpu64.regs);".to_string();
        }
        if self.abi_trust {
            s = "regs.spill_volatile(&mut ctx.cpu.regs);".to_string();
        }
        if mode.mmx {
            s.push_str(" mmx.spill(&mut ctx.cpu.mmx);");
        }
        s
    }

    /// After a call. TC_ABI=check (survey for --abi-trust): reload everything, keeping the
    /// callee-saved registers for abi_after to compare; `x87p` as in reload_after.
    fn reload(&self, mode: &FnMode, keeps: bool) -> String {
        let mut s = "regs.reload(&ctx.cpu.regs);".to_string();
        if long_mode() {
            s = "regs.reload64(&ctx.cpu64.regs);".to_string();
        } else if self.abi_trust {
            s = "regs.reload_volatile(&ctx.cpu.regs);".to_string();
        } else if std::env::var("TC_ABI").as_deref() == Ok("check") {
            // The comparison (abi_after) goes after the check for a return elsewhere (an
            // exception unwinding past the call), where the registers legitimately differ.
            s = "let abi_saved = [regs.ebx, regs.esi, regs.edi, regs.ebp]; regs.reload(&ctx.cpu.regs);".to_string();
        }
        if mode.mmx {
            s.push_str(" mmx.reload(&ctx.cpu.mmx);");
        }
        if mode.x87p && !keeps {
            s.push(' ');
            s.push_str(X87P_REFRESH);
        }
        s
    }

    /// TC_ABI=check: compare the callee-saved registers with their values before the call.
    fn abi_after(&self, ip: u32) -> String {
        if self.abi_trust || std::env::var("TC_ABI").as_deref() != Ok("check") {
            return String::new();
        }
        format!("abi_check({ip:#x}, abi_saved, [regs.ebx, regs.esi, regs.edi, regs.ebp]);")
    }

    /// Move the statically mapped x87 stack (depth d) onto the dynamic stack in ctx.
    pub(super) fn fpu_to_ctx(d: usize) -> String {
        (0..d)
            .map(|k| format!("ctx.cpu.fpu.push(f{k});"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Take d values off the dynamic stack in ctx into the statically mapped locals.
    pub(super) fn fpu_from_ctx(d: usize) -> String {
        (0..d)
            .rev()
            .map(|k| format!("f{k} = ctx.cpu.fpu.get(0); ctx.cpu.fpu.pop();"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Lifted frame slots read again from guest memory (`all`: whether or not the function
    /// escapes, as at entry; see frame.rs).
    fn frame_reload(&self, ip: u32) -> String {
        let frame = self.frame.borrow();
        let Some(frame) = frame.as_ref().filter(|f| f.escapes) else {
            return String::new();
        };
        let live = frame
            .live_after
            .get(&ip)
            .map(|v| v.as_slice())
            .unwrap_or(&[]);
        live.iter()
            .map(|&d| {
                format!(
                    "{} = mem.read::<u{}>(fb.wrapping_add({:#x})); ",
                    super::frame::slot_name(d),
                    frame.slots[&d],
                    d as u32
                )
            })
            .collect()
    }

    /// After an instruction in an escaping function: if it stored into the local area,
    /// reload the live slots (it may have been through a pointer to a local).
    fn frame_store_check(&self, x: &iced_x86::Instruction) -> String {
        let reload = self.frame_reload(x.ip32());
        if reload.is_empty() || !super::frame::stores(x) || self.slot(x).is_some() {
            return String::new();
        }
        let has_mem = (0..x.op_count()).any(|n| x.op_kind(n) == OpKind::Memory);
        if !has_mem || super::frame::moves_own_address(x) {
            return format!("{reload}\n");
        }
        let (lo, hi) = self.frame.borrow().as_ref().map(|f| (f.lo, f.hi)).unwrap();
        let addr = self
            .gen_addr_raw(x)
            .replace("ctx.cpu64.regs", "regs")
            .replace("ctx.cpu.regs", "regs")
            .replace("ctx.memory.", "mem.");
        format!(
            "if ({addr}).wrapping_sub(fb.wrapping_add({:#x})) < {:#x} {{ {reload}}}\n",
            lo as u32,
            hi - lo
        )
    }

    /// A translation gap at `addr` (an instruction tc couldn't translate, `what` naming it):
    /// all of the function's state to ctx (registers, flags, MMX, the statically mapped x87
    /// stack and compare result; stack frame slots are written through to memory), then return
    /// what the interpreter returns, run from `addr` with this function's contract
    /// (runtime::translation_gap, which reports the gap once). A `return` expression, of type
    /// `!`, usable as a statement or in a condition's place.
    fn gap_exit(&self, mode: &FnMode, addr: u32, what: &str) -> String {
        let mut s = String::new();
        if let Some(d) = self.fpu_depth.get() {
            s.push_str(&Self::fpu_to_ctx(d));
            s.push(' ');
        }
        if mode.fpu.is_some() {
            s.push_str("ctx.cpu.fpu.cc = fcc; ");
        }
        let spill_flags = self.spill_all_flags(mode);
        format!(
            "return {{ {s}{} {spill_flags} translation_gap(ctx, {addr:#x}, {what:?}) }}",
            self.spill_full(mode)
        )
    }

    /// Function mode's divide-error path (see math.rs codegen_divide): all of the function's
    /// state to ctx, as for a translation gap, for the handler to see and change; then either
    /// the division completes truncated (no handler: nothing changed), the code carries on
    /// after the instruction with the state the handler left, or it leaves for where the
    /// handler resumed. Lifted frame slots are written through (frame.rs); a handler that
    /// writes the faulting function's locals isn't covered.
    pub(super) fn func_divide_error(
        &self,
        mode: &FnMode,
        ip: u32,
        next: u32,
        trunc: &str,
    ) -> String {
        let (mut pre, mut back, mut fpu_back) = (String::new(), String::new(), String::new());
        if let Some(d) = self.fpu_depth.get() {
            pre.push_str(&Self::fpu_to_ctx(d));
            pre.push(' ');
            fpu_back = Self::fpu_from_ctx(d);
        }
        if mode.fpu.is_some() {
            pre.push_str("ctx.cpu.fpu.cc = fcc; ");
            back.push_str("fcc = ctx.cpu.fpu.cc; ");
        }
        if mode.x87p {
            // The handler may have changed the control word in the context it resumes.
            back.push_str(X87P_REFRESH);
            back.push(' ');
        }
        let reload = if long_mode() {
            "regs.reload64(&ctx.cpu64.regs);"
        } else {
            "regs.reload(&ctx.cpu.regs);"
        };
        let mmx = if mode.mmx {
            " mmx.reload(&ctx.cpu.mmx);"
        } else {
            ""
        };
        let spill_flags = self.spill_all_flags(mode);
        format!(
            "{pre}{} {spill_flags} \
             match ctx.divide_error({ip:#x}, {next:#x}, y == 0) {{ \
             None => {{ {fpu_back} {trunc}(x, y) }} \
             Some(to) if to == {next:#x} => {{ {reload}{mmx} flags = LFlags::from_flags(ctx.cpu.flags); {fpu_back} {back}break 'de }} \
             Some(to) => {{ ctx.unwinding = true; return to; }} }}",
            self.spill_full(mode)
        )
    }

    /// Full spill, for exits that aren't a call or `ret` (tail jumps, dispatch of a computed
    /// target): the target may be any code, so even under --abi-trust it gets every register.
    fn spill_full(&self, mode: &FnMode) -> String {
        let mut s = "regs.spill(&mut ctx.cpu.regs);".to_string();
        if long_mode() {
            s = "regs.spill64(&mut ctx.cpu64.regs);".to_string();
        }
        if mode.mmx {
            s.push_str(" mmx.spill(&mut ctx.cpu.mmx);");
        }
        s
    }

    /// Code for transferring control to block `t` from inside function `f`.
    fn goto(&mut self, f: &Func, part: &Partition, mode: &FnMode, t: u32) -> String {
        if f.blocks.contains(&t) {
            let kill = super::flaglive::kill_dead(&mode.flags_in, t);
            if mode.structured {
                return format!("{kill}{}", structure::mark(t));
            }
            return format!("{kill}pc = {t:#x};");
        }
        let mut spill = self.spill_full(mode);
        let group = |e: u32| part.split.get(&e).copied();
        // A chunk leaving its statically mapped x87 stack (to a sibling, which enters at a block
        // the plan may have values on the stack at): the values, and the last compare result,
        // go to ctx for the target's prologue.
        if let Some(d) = self.fpu_depth.get().filter(|_| group(f.entry).is_some()) {
            spill = format!("{} ctx.cpu.fpu.cc = fcc; {spill}", Self::fpu_to_ctx(d));
        }
        let spill_flags = self.spill_all_flags(mode);
        match part.owner.get(&t) {
            // To a sibling chunk: return the address to the trampoline, which dispatches it,
            // instead of calling the chunk (a loop across chunks would grow the Rust stack).
            Some(&o) if group(f.entry).is_some() && group(f.entry) == group(o) => {
                format!("{spill} {spill_flags} return {t:#x};")
            }
            // Hot code never names cold code (TC_KEEP_FUNCS), nor x86-64 IR functions (which
            // have no per-function `f_X` wrapper): dispatch takes them.
            Some(&o) if self.cold_target(o) || self.ir_lowered.contains(&o) => {
                format!("{spill} {spill_flags} return ctx.dispatch({t:#x});")
            }
            Some(&o) => format!(
                "{spill} {spill_flags} return {}(ctx, {t:#x});",
                Self::func_name(o)
            ),
            None => {
                log::warn!("function-mode jump to unknown block {t:08x}");
                // The flags too: the code there may read them (SSHOCK.EXE's divide-error
                // handler jumps to an instruction it writes, then branches on its own flags).
                format!("{spill} {spill_flags} return ctx.dispatch({t:#x});")
            }
        }
    }

    /// Emit one non-terminator instruction (including builtin calls, which don't end blocks).
    /// A call to builtin `func` (directly through the IAT, or through a `jmp [IAT]` thunk).
    fn gen_builtin_call(&mut self, instr: &Instr, func: &str, mode: &FnMode) {
        if is_inlined_builtin(func) {
            // _ftol: truncate st(0) to a 64-bit integer in edx:eax and pop. MSVC calls it
            // for every float-to-int conversion, with the argument on the x87 stack.
            self.line(format!("// {} {}  (inlined {func})", instr.ip, instr.iced));
            let st0 = self.fpu_get_reg(0);
            self.line(format!(
                "{{ let t = {st0}.trunc(); let v: i64 = if t >= -9.223372036854776e18 && t < 9.223372036854776e18 {{ t as i64 }} else {{ i64::MIN }}; regs.eax = v as u32; regs.edx = (v >> 32) as u32; }}"
            ));
            let pop = self.fpu_pop();
            self.line(pop);
            return;
        }
        self.line(format!("// {} {}", instr.ip, instr.iced));
        let depth = self.fpu_depth.get();
        if let Some(d) = depth {
            self.line(Self::fpu_to_ctx(d));
        }
        let (spill, reload) = (
            self.spill_at(mode, instr.iced.ip32()),
            self.reload_after(
                mode,
                super::regmask::builtin_writes(func),
                super::x87cw::builtin_keeps(func),
            ),
        );
        let w = if long_mode() { "64" } else { "" };
        let call = match self.builtin_addrs.get(func) {
            Some(addr) => format!(
                "ctx.call_builtin_at{w}({:#x}, {addr:#x})",
                instr.next_ip().to_addr()
            ),
            None if self.layout.is_some() => panic!("no builtin address for {func}"),
            None => format!(
                "ctx.call_builtin{w}({:#x}, {func})",
                instr.next_ip().to_addr()
            ),
        };
        let abi = self.abi_after(instr.iced.ip32());
        self.line(format!("{spill} {call}; {reload} {abi}"));
        self.line("if ctx.redirect != 0 { ctx.unwinding = true; return std::mem::take(&mut ctx.redirect); }");
        let slots = self.frame_reload(instr.iced.ip32());
        self.line(slots);
        if depth.is_some() {
            let after = mode.fpu.as_ref().unwrap().after_call[&instr.ip.to_addr()];
            self.line(Self::fpu_from_ctx(after));
            self.fpu_depth.set(Some(after));
        }
    }

    /// Test `x87p` once for an x87 segment, `(start, end, ops)`: the text from `start` to `end`
    /// of a run of a block's instructions with no refresh point (X87P_REFRESH) inside, so the
    /// control word can't change within it, from the first instruction with an x87 operation
    /// to the last, which have `ops` operations. With two or more, the text is emitted twice:
    /// the plain version's operations are the bare f64 ones (x87_add_p(true, ..)), the other's
    /// test the control word each (x87_add_p(false, ..) = x87_add); one operation keeps its own
    /// test. The plain version calls nothing that values would have to be saved around
    /// (deusex-web issue 2620: the per-op test and its never-taken call cost fp_matmul +31%
    /// instructions on the dynamic x87 stack).
    fn version_x87_segment(&mut self, (start, end, ops): (usize, usize, usize)) {
        if ops < 2 {
            return;
        }
        let rest = self.buf.split_off(end);
        let text = self.buf.split_off(start);
        let plain = text.replace(X87P_OP, "_p(true, ");
        let other = text.replace(X87P_OP, "_p(false, ");
        self.line(format!("{X87P_SEGMENT}{plain}}} else {{\n{other}}}"));
        self.buf.push_str(&rest);
    }

    fn gen_func_instr(&mut self, instr: &Instr, mode: &FnMode) {
        if instr.iced.mnemonic() == Mnemonic::Call {
            if let Some(func) = &instr.hint {
                self.gen_builtin_call(instr, func, mode);
                return;
            }
        }
        let start = self.buf.len();
        // A codegen gap (an instruction or operand form the generators don't handle) becomes a
        // translation gap: the function hands its state and the instruction to the interpreter
        // (gap_exit) instead of aborting the whole translation.
        if let Err(what) = self.gen_instr_caught(instr) {
            self.buf.truncate(start);
            self.line(format!("// {} {}", instr.ip, instr.iced));
            let exit = self.gap_exit(mode, instr.ip.to_addr(), &what);
            self.line(format!("{exit};"));
            return;
        }
        let text = self.buf.split_off(start);
        let text = localize_in(
            &text,
            mode.mmx,
            mode.fpu.is_some(),
            mode.x87p,
            self.module.is_flat_dos() && !mode.writes_df,
        );
        let text = super::math::expand_divide_errors(&text, |ip, next, trunc| {
            self.func_divide_error(mode, ip, next, trunc)
        });
        self.buf.push_str(&text);
        if mode.x87p && writes_fpu_control(instr.iced.mnemonic()) {
            self.line(X87P_REFRESH);
        }
        let check = self.frame_store_check(&instr.iced);
        self.buf.push_str(&check);
    }

    /// A signed jcc right after `cmp a, b`: compare a and b as signed integers. Through the
    /// flags (SF == OF) LLVM computes the sign and the overflow of a - b, six instructions
    /// where one compare does. The flags are still set for anyone else reading them.
    /// TC_CMP=check evaluates both and checks they agree (runtime::check_cmp).
    pub(super) fn cmp_cond(&self, body: &[Instr], jcc: &Instr) -> Option<String> {
        let m = jcc.iced.mnemonic();
        let op = match m {
            Mnemonic::Jl => "<",
            Mnemonic::Jge => ">=",
            Mnemonic::Jg => ">",
            Mnemonic::Jle => "<=",
            _ => return None,
        };
        let last = body.last()?;
        // A compare the program may rewrite (smc.rs) isn't the one to regenerate.
        if super::smc::in_site(last.iced.ip32()) {
            return None;
        }
        let cmp = &last.iced;
        // A cmp that became a translation gap has no operands to compare (issue 881).
        if cmp.mnemonic() != Mnemonic::Cmp || self.last_gap == Some(last.ip.to_addr()) {
            return None;
        }
        let size = super::op_size(cmp, 0);
        // The operands translated with the cmp; should one still be a codegen gap, fall back to
        // the flags rather than unwind out of the translation.
        let outer = CATCHING.with(|c| c.replace(true));
        let ops = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (self.get_op(cmp, 0), self.get_op(cmp, 1))
        }));
        CATCHING.with(|c| c.set(outer));
        let (a, b) = ops.ok()?;
        let mut cond = format!("((({a}) as i{size}) {op} (({b}) as i{size}))")
            .replace("ctx.memory.", "mem.")
            .replace("ctx.cpu64.regs", "regs")
            .replace("ctx.cpu.regs", "regs");
        if std::env::var("TC_CMP").as_deref() == Ok("check") {
            let flags = jcc_cond(m)?;
            cond = format!("check_cmp({cond}, {flags}, {:#x})", jcc.iced.ip32());
        }
        Some(cond)
    }

    /// tc --layout: the code in another module that a `call [abs]` through an import table slot
    /// reaches (unless the program patches its imports, which the guard allows for).
    fn iat_slot(&self, instr: &Instr) -> Option<u32> {
        let x = &instr.iced;
        if x.op0_kind() != OpKind::Memory
            || x.memory_base() != iced_x86::Register::None
            || x.memory_index() != iced_x86::Register::None
            || x.memory_segment() != iced_x86::Register::DS
        {
            return None;
        }
        self.iat_code.get(&x.memory_displacement32()).copied()
    }

    /// A guarded direct call to `a` (guards.rs): (a, the call, the registers it may change).
    fn guarded_call(
        &mut self,
        a: u32,
        part: &Partition,
        blocks: &HashMap<u32, Block>,
    ) -> Option<(u32, String, u8, bool)> {
        let other = self
            .layout
            .and_then(|(l, me)| guards::module_at(l, a).filter(|m| m != me));
        if let (Some(m), Some((l, _))) = (other, self.layout) {
            // Another module's code, through its crate's exports, if it can be a dependency.
            if !self.callable.get(m).copied().unwrap_or(false) {
                return None;
            }
            let name = guards::crate_name(&l.modules[m].stem);
            let call = format!("m_{name}::exports::x_{a:x}(ctx)");
            self.deps_used.insert(name);
            return Some((a, call, 0xff, false));
        }
        // Translated code of this module, past jmp thunks (as for direct calls).
        let CallTarget::Code(c) = resolve_call(blocks, a) else {
            return None;
        };
        let o = *part.owner.get(&c)?;
        // A profile can name a block that isn't an entry (kept.rs), or an x86-64 IR function
        // without a per-function `f_X` wrapper: dispatch's then.
        if self.cold_target(o) || !self.is_entry(c) || self.ir_lowered.contains(&o) {
            return None;
        }
        let w = if part.split.contains_key(&o) || c != o {
            0xff
        } else {
            self.reg_writes.get(&o).copied().unwrap_or(0xff)
        };
        let keeps = c == o && self.cw_keeps.contains(&o);
        Some((a, format!("{}(ctx, {c:#x})", Self::func_name(o)), w, keeps))
    }

    /// Code for an indirect operand (call/jmp target) as a u32 expression on local regs.
    fn indirect_target(&self, instr: &Instr) -> String {
        // 64-bit code: the low half of the pointer (code is below 4 GB), which is also what
        // a u32 read of a 64-bit slot gives.
        let expr = match instr.iced.op0_kind() {
            OpKind::Memory => format!("mem.read::<u32>({})", self.gen_addr(&instr.iced)),
            OpKind::Register if long_mode() => {
                format!("({} as u32)", get_reg(instr.iced.op0_register()))
            }
            OpKind::Register => get_reg(instr.iced.op0_register()),
            // Invariant: iced decodes every indirect call or jump with a register or memory
            // operand (far branches with immediate operands are FarBranch flow, not here).
            k => panic!("indirect branch {} with operand kind {k:?}", instr.iced),
        };
        expr.replace("ctx.cpu64.regs", "regs")
            .replace("ctx.cpu.regs", "regs")
    }

    fn gen_func_block(
        &mut self,
        f: &Func,
        part: &Partition,
        mode: &FnMode,
        blocks: &HashMap<u32, Block>,
        addr: u32,
    ) {
        let start = self.buf.len();
        self.gen_func_block_code(f, part, mode, blocks, addr);
        // TC_COVERAGE: a block whose code panics or has a translation gap (an unsupported
        // instruction, gap_exit) is tagged in coverage.map.
        if let Some(cov) = &mut self.coverage {
            let text = &self.buf[start..];
            if text.contains("panic!(") || text.contains("translation_gap(") {
                cov.gaps.insert(addr);
            }
        }
    }

    fn gen_func_block_code(
        &mut self,
        f: &Func,
        part: &Partition,
        mode: &FnMode,
        blocks: &HashMap<u32, Block>,
        addr: u32,
    ) {
        let instrs = instrs(&blocks[&addr]).unwrap();
        let last = instrs.last().unwrap();
        let next = last.next_ip().to_addr();
        let m = last.iced.mnemonic();
        let flow = last.iced.flow_control();
        // `int` in a flat DOS program is a call into the runtime that continues after it.
        let is_terminator = !(flow == FlowControl::Next
            || (m == Mnemonic::Call && last.hint.is_some())
            || (m == Mnemonic::Int && self.module.is_flat_dos()));
        let body = if is_terminator {
            &instrs[..instrs.len() - 1]
        } else {
            &instrs[..]
        };
        let self_loop = flow == FlowControl::ConditionalBranch
            && near_target(&last.iced) == Some(addr)
            && next != addr
            && !mode.structured;
        self.fpu_depth.set(
            mode.fpu
                .as_ref()
                .map(|p| p.depth_in.get(&addr).copied().unwrap_or(0)),
        );

        // Structured mode: just the block's code (see structure.rs).
        let (open, close) = if mode.structured {
            (String::new(), "")
        } else {
            (format!("{addr:#x} => {{"), "}")
        };
        self.line(open);
        if self_loop {
            self.line("loop {");
        }
        // Inside a self-loop's `loop`: the mark also counts the bots' preemption budget down
        // (coverage.rs), which a spin on this one block must reach on every iteration.
        if let Some(cov) = &self.coverage {
            let mark = cov.mark(addr);
            self.line(mark);
        }
        if count_on() {
            // The block's instructions, its last included (a block left early overcounts its
            // tail: Rust mode is the not-lowered remainder, counted per block).
            self.line(format!(
                "runtime::ircount::add(runtime::ircount::RUST, {});",
                instrs.len()
            ));
        }
        if loop_barriers()
            && !self.module.is_dos()
            && !self.module.is_flat_dos()
            && self.needs_barrier(f, part, blocks, addr)
        {
            // Guest threads in parallel (TC_LOOP_BARRIER): see barrier_heads.
            self.line("runtime::loop_barrier();");
        }
        if self.module.is_flat_dos() && self.is_loop_head(f, part, blocks, addr) {
            // Flat DOS programs busy-wait on what their interrupt handlers change (the timer
            // tick, the keyboard state) in loops without calls, where runtime interrupts can't
            // reach them (see runtime::interrupt): each loop iteration checks for one.
            let x87p = if mode.x87p { X87P_REFRESH } else { "" };
            let spill_flags = self.spill_all_flags(mode);
            self.line(format!(
                "if runtime::interrupt::max_depth() == 0 {{ regs.spill(&mut ctx.cpu.regs); \
                 {spill_flags} runtime::interrupt::serve(ctx); \
                 regs.reload(&ctx.cpu.regs); flags = LFlags::from_flags(ctx.cpu.flags); {x87p} }}",
            ));
        }
        // A spin-wait: a loop on one block that only reads (no store, no call), waiting for
        // another thread to change what it reads (Halo's main thread waits so for its file
        // thread's completion routine). Threads take turns here (winapi gil.rs), so such a
        // loop must hand the turn over, as a PAUSE-ing CPU would let the other thread run.
        // (Structured mode emits the same loop as a labeled `loop` around the block.) The call
        // is opaque, so it also keeps the compiler from hoisting the loop's reads out of it.
        let loops_on_itself = flow == FlowControl::ConditionalBranch
            && near_target(&last.iced) == Some(addr)
            && next != addr;
        if loops_on_itself
            && !self.module.is_flat_dos()
            && super::frame::is_spin_wait(body.iter().map(|i| &i.iced))
        {
            self.line("runtime::spin_wait();");
        } else if !self.module.is_flat_dos() {
            // Other loops that may wait for another thread (spin_heads): with `pause`, the
            // hand-over every time round, as above; the spin-wait shape every 4096 times round,
            // since a scan (strlen) has that shape too and mustn't pay a call per iteration.
            match self.spin_kind(f, part, blocks, addr) {
                Some(true) => self.line("runtime::spin_wait();"),
                Some(false) => self.line(
                    "spins = spins.wrapping_add(1); if spins & 0xfff == 0 { runtime::spin_wait(); }",
                ),
                None => {}
            }
        }
        let mut skip = 0;
        // The current x87 segment (version_x87_segment): where its first unit with an x87
        // operation starts, where its last ends, and how many operations it has.
        let mut segment: Option<(usize, usize, usize)> = None;
        for (k, instr) in body.iter().enumerate() {
            if skip > 0 {
                skip -= 1;
                continue;
            }
            let unit = self.buf.len();
            // Instructions the program rewrites (smc.rs). The interpreter's exit is appended
            // as is: localize would rewrite its spill to ctx.
            match self.smc_emit(body, k) {
                super::smc::SiteEmit::None => self.gen_func_instr(instr, mode),
                super::smc::SiteEmit::Check(site) => {
                    let what = Self::smc_what(site);
                    // Resume at this instruction (a jump may enter a site in its middle).
                    let exit = format!("{};", self.gap_exit(mode, instr.iced.ip32(), &what));
                    self.gen_smc_check(site, instr.iced.ip32(), &exit, "mem");
                    self.gen_func_instr(instr, mode);
                }
                super::smc::SiteEmit::Full(site, n) => {
                    let what = Self::smc_what(site);
                    let exit = format!("{};", self.gap_exit(mode, site.start, &what));
                    let mut emit = |cg: &mut Self, i: &Instr| cg.gen_func_instr(i, mode);
                    self.gen_smc_site(site, &body[k..k + n], &mut emit, &exit, "mem");
                    skip = n - 1;
                }
            }
            if !mode.x87p {
                continue;
            }
            if self.buf[unit..].contains(X87P_REFRESH) {
                // This unit may change the control word: it ends the segment before it.
                if let Some(seg) = segment.take() {
                    self.version_x87_segment(seg);
                }
            } else {
                let ops = self.buf[unit..].matches(X87P_OP).count();
                if ops > 0 {
                    let (start, _, n) = segment.unwrap_or((unit, 0, 0));
                    segment = Some((start, self.buf.len(), n + ops));
                }
            }
        }
        if let Some(seg) = segment {
            self.version_x87_segment(seg);
        }
        if !is_terminator {
            let g = self.goto(f, part, mode, next);
            self.line(g);
            self.line(close);
            return;
        }
        // A rewritten terminator (a jcc patched into jmp, a branch's displacement, ret's count;
        // issues 1764/1765): its bytes are checked as block mode checks them, the interpreter
        // running it otherwise. A site that starts in `body` was checked there (None here).
        // A site that is only this branch, with variants that retarget it (another
        // displacement: Thief II's span loop), is checked below, once its condition is known.
        let mut retargets = None;
        match self.smc_emit(instrs, instrs.len() - 1) {
            super::smc::SiteEmit::None => {}
            super::smc::SiteEmit::Check(site) | super::smc::SiteEmit::Full(site, _) => {
                let what = Self::smc_what(site);
                let exit = format!("{};", self.gap_exit(mode, last.iced.ip32(), &what));
                let alts = self.smc_retargets(site, last.iced.ip32(), "mem");
                if alts.is_empty() {
                    self.gen_smc_check(site, last.iced.ip32(), &exit, "mem");
                } else {
                    retargets = Some((site, alts, exit));
                }
            }
        }
        self.line(format!("// {} {}", last.ip, last.iced));
        let c = if long_mode() { "rcx" } else { "ecx" };
        // The count register is the address size's (Intel SDM vol. 2A, LOOP/LOOPcc): with a 0x67
        // prefix in 32-bit code, CX alone, ECX's high word untouched (deusex-web issue 1915).
        let dec = if super::loop_counts_cx(&last.iced) {
            "let n = (regs.ecx as u16).wrapping_sub(1); \
             regs.ecx = (regs.ecx & 0xffff_0000) | n as u32; n != 0"
                .to_string()
        } else {
            format!("regs.{c} = regs.{c}.wrapping_sub(1); regs.{c} != 0")
        };
        let cond = match m {
            Mnemonic::Loop => Some(format!("{{ {dec} }}")),
            Mnemonic::Loopne => Some(format!("{{ {dec} && !{} }}", flag("ZF"))),
            Mnemonic::Loope => Some(format!("{{ {dec} && {} }}", flag("ZF"))),
            _ => self.cmp_cond(body, last).or_else(|| jcc_cond(m)),
        };
        // A retargeted branch: its condition decides between the variant's target and the
        // fall-through, both reached through goto (the targets are edges of the function:
        // State::add_smc_retarget_edges), never a nested dispatch call that a long loop would
        // grow the stack with; bytes no variant has run in the interpreter.
        if let Some((site, alts, exit)) = retargets {
            let mut arms = String::new();
            for (c, t) in &alts {
                // Only a jump inside the function: a goto elsewhere is a call (another
                // function) or ctx.dispatch, so those run in the interpreter instead.
                let inside = |a: u32| f.blocks.contains(&a);
                // The dispatcher form's goto only sets pc: `continue` takes it to the loop's
                // match before the original terminator, emitted next, sets pc again. In a
                // self-loop block the innermost loop is the block's own, so that exits instead.
                let leave = if mode.structured { "" } else { " continue;" };
                let go = match (flow, &cond) {
                    _ if !inside(*t) || self_loop => exit.clone(),
                    (FlowControl::ConditionalBranch, _) if !inside(next) => exit.clone(),
                    (FlowControl::UnconditionalBranch, _) => {
                        format!("{{ {}{leave} }}", self.goto(f, part, mode, *t))
                    }
                    (FlowControl::ConditionalBranch, Some(cond)) => {
                        let (taken, not) =
                            (self.goto(f, part, mode, *t), self.goto(f, part, mode, next));
                        format!("if {cond} {{ {taken}{leave} }} else {{ {not}{leave} }}")
                    }
                    _ => exit.clone(),
                };
                arms.push_str(&format!("if {c} {{ {go} }} else "));
            }
            self.line(format!(
                "// smc: {:x}..{:x} rewritten at run time ({} retargets)",
                site.start,
                site.end,
                alts.len()
            ));
            let orig = self.smc_check_cond(site, last.iced.ip32(), "mem");
            self.line(format!("if !({orig}) {{ {arms}{{ {exit} }} }}"));
        }
        let spill = self.spill_at(mode, last.iced.ip32());
        let spill_ret = self.spill_flags_kind(
            mode,
            ret_reads_flags(f.entry, part.split.contains_key(&f.entry)),
        );
        let spill_all = self.spill_all_flags(mode);
        match flow {
            FlowControl::ConditionalBranch => {
                // No condition for this jcc: a translation gap, as a diverging block in the
                // condition's place (type `!`), so the control flow around it stays as is.
                let cond = cond.unwrap_or_else(|| {
                    let what = format!("{} {}: no condition for {m:?}", last.ip, last.iced);
                    log::warn!("translation gap: {what}");
                    format!("{{ {} }}", self.gap_exit(mode, last.ip.to_addr(), &what))
                });
                let target = near_target(&last.iced).unwrap();
                if self_loop {
                    self.line(format!("if {cond} {{ continue; }}"));
                    self.line("break;");
                    self.line("}");
                    let g = self.goto(f, part, mode, next);
                    self.line(g);
                } else if mode.structured {
                    let gt = self.goto(f, part, mode, target);
                    let gn = self.goto(f, part, mode, next);
                    self.line(structure::cond(&cond, &gt, &gn));
                } else {
                    let gt = self.goto(f, part, mode, target);
                    let gn = self.goto(f, part, mode, next);
                    self.line(format!("if {cond} {{ {gt} }} else {{ {gn} }}"));
                }
            }
            FlowControl::UnconditionalBranch => {
                let g = self.goto(f, part, mode, near_target(&last.iced).unwrap());
                self.line(g);
            }
            FlowControl::IndirectBranch => {
                // pc may land in this function (switch tables); otherwise the default arm
                // dispatches it. Flags may be live across a jump out, so spill them here.
                let t = self.indirect_target(last);
                // The switch table's targets; anything else leaves through dispatch (the
                // dispatcher's default arm).
                let mut targets = part
                    .jump_targets
                    .get(&last.ip.to_addr())
                    .cloned()
                    .unwrap_or_default();
                targets.sort();
                targets.dedup();
                if call_profile_on() {
                    let pats: Vec<String> = targets.iter().map(|t| format!("{t:#x}")).collect();
                    let profile = format!(
                        "call_profile(CallKind::IndirectJump, {:#x}, target);",
                        last.iced.ip32()
                    );
                    let line = if pats.is_empty() {
                        format!("{{ let target = {t}; {profile} }}")
                    } else {
                        format!(
                            "{{ let target = {t}; if !matches!(target, {}) {{ {profile} }} }}",
                            pats.join(" | ")
                        )
                    };
                    self.line(line);
                }
                // Values on the x87 stack: a target in a sibling chunk takes them from ctx (goto).
                let fpu_values = self.fpu_depth.get().is_some_and(|d| d > 0);
                if mode.structured || fpu_values {
                    let arms: String = targets
                        .into_iter()
                        .map(|t| format!("{t:#x} => {{ {} }}\n", self.goto(f, part, mode, t)))
                        .collect();
                    // A target outside the table with values on the x87 stack: FpuDepth only
                    // allows them at a jump with a table, so this is a target gather didn't
                    // see. It leaves the function with the values and the last compare
                    // result in ctx, where the target's prologue (this function's too, for one
                    // of its own blocks) takes them from.
                    let other = match self.fpu_depth.get().filter(|&d| d > 0) {
                        Some(d) => format!(
                            "{} ctx.cpu.fpu.cc = fcc; {} return ctx.dispatch(target);",
                            Self::fpu_to_ctx(d),
                            self.spill_full(mode)
                        ),
                        None if mode.structured => structure::dispatch(),
                        None => String::new(),
                    };
                    self.line(format!(
                        "let target = {t}; {spill_all} match target {{\n{arms}_ => {{ pc = target; {other} }} }}"
                    ));
                } else {
                    self.line(format!("let target = {t}; {spill_all} pc = target;"));
                }
            }
            FlowControl::Call | FlowControl::IndirectCall
                if matches!(
                    near_target(&last.iced).map(|t| resolve_call(blocks, t)),
                    Some(CallTarget::Builtin(_))
                ) =>
            {
                let Some(CallTarget::Builtin(func)) =
                    near_target(&last.iced).map(|t| resolve_call(blocks, t))
                else {
                    unreachable!()
                };
                self.gen_builtin_call(last, func, mode);
                let g = self.goto(f, part, mode, next);
                self.line(g);
            }
            FlowControl::Call | FlowControl::IndirectCall => {
                // Guarded direct calls (guards.rs): (expected target, call, registers it
                // changes, whether it keeps the x87 control word).
                let mut guards: Vec<(u32, String, u8, bool)> = Vec::new();
                let (call, changes, keeps) = match (
                    flow,
                    near_target(&last.iced).map(|t| resolve_call(blocks, t)),
                ) {
                    (FlowControl::Call, Some(CallTarget::Code(t))) => match part.owner.get(&t) {
                        Some(&o) if self.cold_target(o) || self.ir_lowered.contains(&o) => {
                            (format!("ctx.dispatch({t:#x})"), 0xff, false)
                        }
                        Some(&o) => {
                            if call_profile_on() {
                                self.line(format!(
                                    "call_profile(CallKind::Direct, {:#x}, {t:#x});",
                                    last.iced.ip32()
                                ));
                            }
                            (
                                format!("{}(ctx, {t:#x})", Self::func_name(o)),
                                // A call into the middle of a function: its summary doesn't apply.
                                if part.split.contains_key(&o) || t != o {
                                    0xff
                                } else {
                                    self.reg_writes.get(&o).copied().unwrap_or(0xff)
                                },
                                t == o && self.cw_keeps.contains(&o),
                            )
                        }
                        None => (format!("ctx.dispatch({t:#x})"), 0xff, false),
                    },
                    _ => {
                        let t = self.indirect_target(last);
                        self.line(format!("let target = {t};"));
                        if call_profile_on() {
                            self.line(format!(
                                "call_profile(CallKind::Indirect, {:#x}, target);",
                                last.iced.ip32()
                            ));
                        }
                        // Expected targets: what the loader put in an import table slot, and
                        // the profile's.
                        let mut expected: Vec<u32> = self.iat_slot(last).into_iter().collect();
                        for &a in self
                            .call_guards
                            .get(&last.iced.ip32())
                            .into_iter()
                            .flatten()
                        {
                            if !expected.contains(&a) {
                                expected.push(a);
                            }
                        }
                        for a in expected {
                            if let Some(g) = self.guarded_call(a, part, blocks) {
                                guards.push(g);
                            }
                        }
                        ("ctx.dispatch(target)".to_string(), 0xff, false)
                    }
                };
                let mut reload = self.reload_after(mode, changes, keeps);
                let mut check = self.regmask_check(mode, last.iced.ip32(), changes);
                let mut call = call;
                if !guards.is_empty() {
                    // Each arm reloads what its callee may change.
                    let ip = last.iced.ip32();
                    let arm = |call: &str, w: u8, keeps: bool| {
                        let check = self.regmask_check(mode, ip, w);
                        let check = if check.is_empty() {
                            check
                        } else {
                            format!("if r == {next:#x} {{ {check} }}")
                        };
                        format!(
                            "{{ let r = {call}; {} {check} r }}",
                            self.reload_after(mode, w, keeps)
                        )
                    };
                    let arms: String = guards
                        .iter()
                        .map(|(a, c, w, k)| format!("{a:#x} => {}, ", arm(c, *w, *k)))
                        .collect();
                    call = format!(
                        "match target {{ {arms}_ => {} }}",
                        arm(&call, changes, keeps)
                    );
                    (reload, check) = (String::new(), String::new());
                }
                let far = last.iced.op0_kind() == OpKind::Memory
                    && last.iced.memory_size() == iced_x86::MemorySize::SegPtr32;
                let push = if long_mode() {
                    format!("push64(&mut regs, &mut mem, {next:#x})")
                } else if far && self.module.is_flat_dos() {
                    // `call fword ptr [m]` (m16:32) in a flat DOS program: Intel SDM CALL, far
                    // call: CS then EIP, 4 bytes each, which the callee's retf or iretd pops
                    // (X-COM's timer handler chains to the old int 08h vector with `pushfd;
                    // call fword ptr [old]`; issue 1505). The offset is the target; CS stays the
                    // flat code selector's, as every flat code segment has base 0.
                    format!(
                        "push32(&mut regs, &mut mem, ctx.get_sreg(1) as u32); push32(&mut regs, &mut mem, {next:#x})"
                    )
                } else {
                    format!("push32(&mut regs, &mut mem, {next:#x})")
                };
                let spill_call = self.spill_flags_kind(mode, call_reads_flags(last, blocks));
                self.line(format!("{push}; {spill} {spill_call}"));
                // A return to somewhere else: hand it upward. Under --abi-trust the callee-saved
                // registers only live in our locals, so the first frame to see the transfer
                // writes them back for whoever resumes.
                let unwind = if self.abi_trust {
                    "if !ctx.unwinding { regs.spill(&mut ctx.cpu.regs); ctx.unwinding = true; } "
                } else {
                    ""
                };
                // The depth check (see Context::depth) is the callee's: gen_wrapper.
                let slots = self.frame_reload(last.iced.ip32());
                let abi = self.abi_after(last.iced.ip32());
                // Flat DOS: asm routines return status in arithmetic flags when live (`flags_in`),
                // and functions that read or write DF reload DF so callee changes propagate;
                // functions that never touch DF leave it untouched in `ctx.cpu.flags`.
                let flags_back = if self.module.is_flat_dos() {
                    if mode.flags_in.get(&next).copied().unwrap_or(1) != 0 {
                        "flags = LFlags::from_flags(ctx.cpu.flags);"
                    } else if mode.reads_df || mode.writes_df {
                        "flags.df = ctx.cpu.flags.contains(Flags::DF);"
                    } else {
                        ""
                    }
                } else {
                    ""
                };
                self.line(format!(
                    "let ret = {call}; \
                     {reload} if ret != {next:#x} {{ {unwind}return ret; }} {check} {abi} {slots} {flags_back}"
                ));
                if let Some(plan) = &mode.fpu {
                    let after = plan.after_call[&last.ip.to_addr()];
                    self.line(Self::fpu_from_ctx(after));
                    self.fpu_depth.set(Some(after)); // for goto: next may be in a sibling chunk
                }
                let g = self.goto(f, part, mode, next);
                self.line(g);
            }
            // An interrupt handler's iretd (flat DOS): the runtime called it with eip, cs and
            // eflags pushed, and restores the flags itself (runtime::dos).
            // A far return in a flat DOS program (Watcom's _chain_intr jumps to the previous
            // interrupt handler with one): the code selector is popped and ignored, as every
            // selector is flat. With a 66 prefix (retfw) ip and cs are words, 4 bytes in all,
            // and eip is ip zero-extended (Intel SDM vol. 2B RET; runtime interp_isa.rs Retf).
            FlowControl::Return if m == Mnemonic::Retf && self.module.is_flat_dos() => {
                let ip = match last.iced.code() {
                    iced_x86::Code::Retfw | iced_x86::Code::Retfw_imm16 => {
                        "mem.read::<u16>(regs.esp) as u32"
                    }
                    _ => "pop32(&mut regs, &mem)",
                };
                let n = if last.iced.op_count() == 1 {
                    last.iced.immediate16() as u32
                } else {
                    0
                };
                if let Some(d) = self.fpu_depth.get() {
                    self.line(Self::fpu_to_ctx(d));
                }
                self.line(format!(
                    "let ret = {ip}; regs.esp = regs.esp.wrapping_add({}); \
                     {spill} {spill_ret} return ret;",
                    4 + n
                ));
            }
            // irops: a far return in a Win32 program, to cs itself (Intel SDM vol. 2B RET):
            // eip popped, then the selector's dword. Another selector is a translation gap,
            // whose interpreter step reports it (runtime interp_isa.rs retf_far). 32-bit code
            // only: a 64-bit function's regs is a Regs64 (no esp or cs, and pop32 takes Regs),
            // so there a retf (o32 by default) stays a translation gap (2876).
            FlowControl::Return
                if matches!(
                    last.iced.code(),
                    iced_x86::Code::Retfd | iced_x86::Code::Retfd_imm16
                ) && !long_mode() =>
            {
                let n = if last.iced.op_count() == 1 {
                    last.iced.immediate16() as u32
                } else {
                    0
                };
                let exit = self.gap_exit(mode, last.ip.to_addr(), "retf to another code segment");
                self.line(format!(
                    "if mem.read::<u32>(regs.esp.wrapping_add(4)) as u16 != regs.cs {{ {exit}; }}"
                ));
                if let Some(d) = self.fpu_depth.get() {
                    self.line(Self::fpu_to_ctx(d));
                }
                self.line(format!(
                    "let ret = pop32(&mut regs, &mem); regs.esp = regs.esp.wrapping_add({}); \
                     {spill} {spill_ret} return ret;",
                    4 + n
                ));
            }
            FlowControl::Return if m == Mnemonic::Iretd => {
                if let Some(d) = self.fpu_depth.get() {
                    self.line(Self::fpu_to_ctx(d));
                }
                self.line(format!(
                    "let ret = pop32(&mut regs, &mem); regs.esp = regs.esp.wrapping_add(8); \
                     {spill} {spill_all} return ret;"
                ));
            }
            FlowControl::Return if m == Mnemonic::Ret => {
                let n = if last.iced.op_count() == 1 {
                    last.iced.immediate16() as u32
                } else {
                    0
                };
                if let Some(d) = self.fpu_depth.get() {
                    self.line(Self::fpu_to_ctx(d));
                }
                let pop = if long_mode() {
                    format!(
                        "let ret = pop64(&mut regs, &mem) as u32; regs.rsp = regs.rsp.wrapping_add({n});"
                    )
                } else {
                    format!(
                        "let ret = pop32(&mut regs, &mem); regs.esp = regs.esp.wrapping_add({n});"
                    )
                };
                self.line(format!("{pop} {spill} {spill_ret} return ret;"));
            }
            _ => {
                let what = format!(
                    "{} {}: unsupported terminator in function mode",
                    last.ip, last.iced
                );
                log::warn!("translation gap: {what}");
                let exit = self.gap_exit(mode, last.ip.to_addr(), &what);
                self.line(format!("{exit};"));
            }
        }
        self.line(close);
    }

    pub fn gen_function(
        &mut self,
        f: &Func,
        part: &Partition,
        blocks: &HashMap<u32, Block>,
        ret_depths: &HashMap<u32, usize>,
    ) -> bool {
        self.ds_moves
            .set(self.module.is_flat_dos() && loads_ds(f, blocks));
        self.ebp_frame.set(
            self.fold_low
                && !part.split.contains_key(&f.entry)
                && super::frame::ebp_is_frame(&Cfg::new(f, blocks, &part.jump_targets)),
        );
        // Try with the stack frame lifted; if some instruction's code computed a lifted
        // slot's address anyway (a path that doesn't know about slots), do it again without.
        if self.lift != super::frame::Lift::Off
            && !part.split.contains_key(&f.entry)
            && super::frame::in_range(f.entry)
        {
            match super::frame::analyze(&Cfg::new(f, blocks, &part.jump_targets)) {
                Ok(frame) => {
                    let (start, slots) = (self.buf.len(), frame.slots.len());
                    *self.frame.borrow_mut() = Some(frame);
                    self.frame_bypass.set(false);
                    let r = self.gen_function_unlifted(f, part, blocks, ret_depths);
                    *self.frame.borrow_mut() = None;
                    // Each reload re-reads every slot; until reloads are limited to live slots,
                    // cap their code (TC_LIFT_MAX_RELOADS statements, default 5000).
                    let max: usize = std::env::var("TC_LIFT_MAX_RELOADS")
                        .ok()
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(5000);
                    let reloads = self.buf[start..]
                        .matches("(fb.wrapping_add(")
                        .count()
                        .saturating_sub(slots);
                    if reloads > max {
                        *self.frame_stats.entry("too many reloads").or_default() += 1;
                        self.buf.truncate(start);
                        return self.gen_function_unlifted(f, part, blocks, ret_depths);
                    }
                    if !self.frame_bypass.get() {
                        *self.frame_stats.entry("lifted functions").or_default() += 1;
                        *self.frame_stats.entry("lifted slots").or_default() += slots;
                        return r;
                    }
                    *self
                        .frame_stats
                        .entry("slot address computed directly")
                        .or_default() += 1;
                    self.buf.truncate(start);
                }
                Err(why) => {
                    if std::env::var_os("TC_LIFT_WHY").is_some() {
                        eprintln!("frame {:x}: {why}", f.entry);
                        let mut fates = BTreeMap::new();
                        super::frame::classify_escapes(
                            &Cfg::new(f, blocks, &part.jump_targets),
                            &mut fates,
                        );
                        for (fate, n) in fates {
                            eprintln!("lea-fate {fate}: {n}");
                        }
                    }
                    *self.frame_stats.entry(why).or_default() += 1
                }
            }
        }
        self.gen_function_unlifted(f, part, blocks, ret_depths)
    }

    fn gen_function_unlifted(
        &mut self,
        f: &Func,
        part: &Partition,
        blocks: &HashMap<u32, Block>,
        ret_depths: &HashMap<u32, usize>,
    ) -> bool {
        let fpu = match function_fpu(f, part, blocks, ret_depths, None) {
            Ok(p) => p,
            Err(why) => {
                if std::env::var_os("TC_FPU_DEBUG").is_some() {
                    eprintln!("fpu {:x}: dynamic ({why})", f.entry);
                }
                *self.fpu_fallbacks.entry(why).or_default() += 1;
                None
            }
        };
        let mmx = function_has_mmx(f, blocks);
        let x87p = function_has_fpu(f, blocks);
        let (reads_df, writes_df) = if self.module.is_flat_dos() {
            function_df_access(f, part, blocks)
        } else {
            (false, false)
        };
        if fpu.is_some() {
            // The depth analysis only checks stack heights. If an instruction still reads a
            // slot below the mapped stack (real depth exceeds the assumed one), the plan is
            // wrong: emit the function again against the dynamic stack.
            let start = self.buf.len();
            let flags_in = flags_live_in(f, part, blocks);
            self.gen_function_mode(
                f,
                part,
                blocks,
                FnMode {
                    mmx,
                    fpu,
                    flags_in,
                    reads_df,
                    writes_df,
                    regs: self.reg_plan(f, part, blocks),
                    structured: false,
                    x87p,
                },
            );
            let text = &self.buf[start..];
            if !(text.contains("fpu_stack_underflow(") || text.contains("fpu_stack_overflow(")) {
                return true;
            }
            *self
                .fpu_fallbacks
                .entry("reads below the mapped stack")
                .or_default() += 1;
            self.buf.truncate(start);
        }
        let flags_in = flags_live_in(f, part, blocks);
        self.gen_function_mode(
            f,
            part,
            blocks,
            FnMode {
                mmx,
                fpu: None,
                flags_in,
                reads_df,
                writes_df,
                regs: self.reg_plan(f, part, blocks),
                structured: false,
                x87p,
            },
        );
        false
    }

    /// Why function `f` keeps the dispatcher form, before trying to structure it.
    fn struct_skip(&self, f: &Func, part: &Partition) -> Option<&'static str> {
        if std::env::var("TC_STRUCT").as_deref() == Ok("0") {
            return Some("off (TC_STRUCT=0)");
        }
        if part.split.contains_key(&f.entry) {
            return Some("chunk of a split function");
        }
        // TC_STRUCT_RANGE=<lo>-<hi> (hex): structure only functions in [lo, hi), for bisecting.
        if let Ok(r) = std::env::var("TC_STRUCT_RANGE") {
            let parse = |s: &str| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok();
            if let Some((lo, hi)) = r
                .split_once('-')
                .and_then(|(lo, hi)| Some((parse(lo)?, parse(hi)?)))
            {
                if !(lo..hi).contains(&f.entry) {
                    return Some("outside TC_STRUCT_RANGE");
                }
            }
        }
        None
    }

    /// Locals set up at function entry (registers, flags, memory handle, lifted frame slots,
    /// MMX and x87 locals), for an entry at `entry`. `mid`: the code is entered mid-function
    /// (see below), not just at return addresses.
    fn gen_prologue(&mut self, f: &Func, part: &Partition, mode: &FnMode, mid: bool) {
        // A chunk of a split function is entered mid-function from its siblings (goto stores
        // the flags in ctx), where arithmetic flags may still be live, and DF, which is clear
        // at the function's own entry.
        // Likewise structured code entered mid-function (`mid`): its dispatcher form, entered
        // by a computed jump that left through dispatch, and the structured form itself,
        // entered from the dispatcher form (see gen_structured).
        let whole = part.split.get(&f.entry).unwrap_or(&f.entry);
        let dos = self.module.is_flat_dos();
        let ctx_flags = if dos {
            "{ LFlags::from_flags(ctx.cpu.flags) }".to_string()
        } else {
            format!(
                "{{ let mut f = LFlags::from_flags(ctx.cpu.flags); if entry == {whole:#x} {{ f.df = false; }} f }}"
            )
        };
        // Flat DOS: reload arithmetic flags at entry only when live (`flags_in`), and carry DF
        // only for functions that read or write DF; other functions leave DF untouched in ctx.
        let entry_reads = dos && mode.flags_in.get(&f.entry).copied().unwrap_or(1) != 0;
        let touches_df = dos && (mode.reads_df || mode.writes_df);
        let dos_df_only =
            "{ let mut f = LFlags::default(); f.df = ctx.cpu.flags.contains(Flags::DF); f }";
        let flags = if part.split.contains_key(&f.entry) || entry_reads {
            ctx_flags
        } else if touches_df {
            if mid {
                format!("if entry == {:#x} {dos_df_only} else {ctx_flags}", f.entry)
            } else {
                dos_df_only.to_string()
            }
        } else if mid {
            format!(
                "if entry == {:#x} {{ LFlags::default() }} else {ctx_flags}",
                f.entry
            )
        } else {
            "LFlags::default()".to_string()
        };
        let entry = if long_mode() {
            "Regs64::entry64(&ctx.cpu64.regs)"
        } else {
            "Regs::entry(&ctx.cpu.regs)"
        };
        self.line(format!(
            "let mut regs = {entry}; let mut flags = {flags}; let mut pc = entry;"
        ));
        // Guest memory never moves, so a local handle keeps its base, length and null-page
        // setting in registers instead of reloading them from ctx after every guest store.
        self.line("let mut mem = ctx.memory.unsafe_clone();");
        if spin_checks() {
            // The spin checks' iteration count (spin_heads), shared by the function's loops.
            self.line("let mut spins: u32 = 0;");
        }
        if let Some(frame) = self.frame.borrow().as_ref() {
            // The frame base: ebp once the prologue has run. Slots are written through, so guest
            // memory holds them whichever block the function is entered at.
            let e = f.entry;
            self.buf.push_str(&format!("let fb: u32 = if entry == {e:#x} {{ regs.esp.wrapping_sub(4) }} else {{ regs.ebp }};\n"));
            // Entering at the start, only slots read before being written need loading;
            // entering mid-way (rare), all of them.
            for (&d, &bits) in &frame.slots {
                let load = format!("mem.read::<u{bits}>(fb.wrapping_add({:#x}))", d as u32);
                let init = if frame.live_at_entry.contains(&d) {
                    load
                } else {
                    format!("if entry == {e:#x} {{ 0 }} else {{ {load} }}")
                };
                self.buf.push_str(&format!(
                    "let mut {}: u{bits} = {init};\n",
                    super::frame::slot_name(d)
                ));
            }
        }
        if mode.mmx {
            self.line("let mut mmx = MMX::entry(&ctx.cpu.mmx);");
        }
        if mode.x87p {
            self.line(format!("let mut {X87P_REFRESH}"));
        }
        if let Some(plan) = &mode.fpu {
            self.line("let (mut f0, mut f1, mut f2, mut f3, mut f4, mut f5, mut f6, mut f7) = (0f64, 0f64, 0f64, 0f64, 0f64, 0f64, 0f64, 0f64);");
            self.line("let mut fcc: u16 = ctx.cpu.fpu.cc;");
            // Entering mid-function (a resumed return address) with values on the stack:
            // take them from the dynamic stack.
            let mut by_depth: BTreeMap<usize, Vec<u32>> = BTreeMap::new();
            for (&b, &d) in &plan.depth_in {
                if d > 0 && f.blocks.contains(&b) {
                    by_depth.entry(d).or_default().push(b);
                }
            }
            if !by_depth.is_empty() {
                self.line("match entry {");
                for (d, mut addrs) in by_depth {
                    addrs.sort();
                    let pats = addrs
                        .iter()
                        .map(|a| format!("{a:#x}"))
                        .collect::<Vec<_>>()
                        .join(" | ");
                    self.line(format!("{pats} => {{ {} }}", Self::fpu_from_ctx(d)));
                }
                self.line("_ => {} }");
            }
        }
    }

    /// Structured form (structure.rs). `f_X` is structured code that can be entered at the
    /// function's start, at any block outside loops and at the header of an outermost loop.
    /// Entries at other blocks (inside loops) go to `f_X_r`, #[cold]: the dispatcher form of
    /// just the blocks inside loops, which hands over to `f_X` (with its state in ctx) as soon
    /// as it reaches a block `f_X` can be entered at. Mid-function entries are rare (return
    /// addresses resumed by the trampoline after a depth bail-out or an unwind, computed
    /// jumps). None if the function can't be structured (the reason is in struct_last).
    fn gen_structured(
        &mut self,
        f: &Func,
        part: &Partition,
        blocks: &HashMap<u32, Block>,
        mode: &mut FnMode,
    ) -> Option<()> {
        let why_log = std::env::var_os("TC_STRUCT_WHY").is_some();
        if let Some(why) = self.struct_skip(f, part) {
            if why_log {
                eprintln!("struct {:x}: {why}, {} blocks", f.entry, f.blocks.len());
            }
            self.struct_last = why;
            return None;
        }
        mode.structured = true;
        let mut code = BTreeMap::new();
        for &b in &f.blocks {
            let s = self.buf.len();
            self.gen_func_block(f, part, mode, blocks, b);
            code.insert(b, self.buf.split_off(s));
        }
        mode.structured = false;
        let spill = self.spill_full(mode);
        let (name, e) = (Self::func_name(f.entry), f.entry);
        // An unknown entry (not a block of this function) is dispatched, as by the dispatcher.
        let unknown = format!("{spill} return ctx.dispatch_cold(entry);");
        let dispatch = format!("{spill} return ctx.dispatch_cold(pc);");
        let layout = match structure::structure(e, &code, &dispatch, Some(&unknown)) {
            Ok(l) => l,
            Err(why) => {
                if why_log {
                    eprintln!("struct {e:x}: {why}, {} blocks", f.blocks.len());
                }
                self.struct_last = why;
                return None;
            }
        };
        self.struct_last = if layout.body.contains(": loop {") {
            "structured, with loops"
        } else {
            "structured, loop-free"
        };
        if why_log {
            let (mut depth, mut max) = (0usize, 0usize);
            for c in layout.body.chars() {
                match c {
                    '{' => {
                        depth += 1;
                        max = max.max(depth)
                    }
                    '}' => depth = depth.saturating_sub(1),
                    _ => {}
                }
            }
            eprintln!(
                "struct {e:x}: {}, {} blocks, {} inner, nesting {max}",
                self.struct_last,
                f.blocks.len(),
                layout.inner.len()
            );
        }
        self.line(format!(
            "#[allow(unused_labels)]\n#[inline(always)]\nfn {name}_b(ctx: &mut Context, entry: u32) -> u32 {{"
        ));
        self.gen_hook(f);
        if !layout.inner.is_empty() {
            // Before the prologue, which takes an entry's x87 values off the dynamic stack.
            let pats = layout
                .inner
                .iter()
                .map(|a| format!("{a:#x}"))
                .collect::<Vec<_>>()
                .join(" | ");
            self.line(format!(
                "if entry != {e:#x} && matches!(entry, {pats}) {{ return {name}_r(ctx, entry); }}"
            ));
        }
        self.gen_prologue(f, part, mode, true);
        self.buf.push_str(&layout.body);
        self.line("}\n");
        if layout.inner.is_empty() {
            return Some(());
        }
        self.line(format!(
            "#[cold]\n#[inline(never)]\nfn {name}_r(ctx: &mut Context, entry: u32) -> u32 {{"
        ));
        self.gen_prologue(f, part, mode, true);
        self.line("loop { match pc {");
        let inner: BTreeSet<u32> = layout.inner.iter().copied().collect();
        let handoff_flags = self.spill_all_flags(mode);
        for &b in &layout.inner {
            // A jump out of the inner blocks enters f_X there, with the state in ctx.
            let handoff = |t: u32| {
                // `continue`: a retargeted branch's arm (see gen_block) is followed by the
                // original branch, which would set pc again.
                if inner.contains(&t) {
                    return format!("pc = {t:#x}; continue;");
                }
                let fpu = match &mode.fpu {
                    Some(plan) => format!(
                        "ctx.cpu.fpu.cc = fcc; {}",
                        Self::fpu_to_ctx(plan.depth_in.get(&t).copied().unwrap_or(0))
                    ),
                    None => String::new(),
                };
                let trace = if std::env::var_os("TC_STRUCT_TRACE").is_some() {
                    format!("eprintln!(\"handoff {name} {t:#x}\");")
                } else {
                    String::new()
                };
                format!("{spill} {handoff_flags} {fpu} {trace} return {name}(ctx, {t:#x});")
            };
            let c = structure::switch(&code[&b], handoff);
            let c: Vec<&str> = c.lines().map(|l| l.trim_end()).collect();
            self.line(format!("{b:#x} => {{\n{}\n}}", c.join("\n")));
        }
        self.line(format!("_ => {{ {spill} return ctx.dispatch_cold(pc); }}"));
        self.line("} }");
        self.line("}\n");
        Some(())
    }

    /// TC_HOOK=<hex address>[,...]: entry hook (runtime hooks.rs): runs a lifted replacement
    /// of the function if one is registered, or a benchmark / differential test. ctx holds
    /// every register here (callers store their dirty ones before a call).
    fn gen_hook(&mut self, f: &Func) {
        if is_hooked(f.entry) {
            let e = f.entry;
            self.line(format!(
                "if entry == {e:#x} {{ if let Some(r) = entry_hook(ctx, {e:#x}) {{ return r; }} }}"
            ));
        }
    }

    fn gen_function_mode(
        &mut self,
        f: &Func,
        part: &Partition,
        blocks: &HashMap<u32, Block>,
        mut mode: FnMode,
    ) {
        let start = self.buf.len();
        self.gen_wrapper(f, blocks);
        if self.gen_structured(f, part, blocks, &mut mode).is_none() {
            self.gen_dispatcher(f, part, blocks, &mode);
        }
        self.fpu_depth.set(None);
        // Every remaining full sync (entry, exits, instructions run on ctx) moves only the
        // registers this function keeps in locals: ctx holds the others (regmask.rs).
        if let Some((local, _)) = &mode.regs {
            let text = self
                .buf
                .split_off(start)
                .replace(
                    "Regs::entry(&ctx.cpu.regs)",
                    &format!("Regs::entry_m::<{local:#x}>(&ctx.cpu.regs)"),
                )
                .replace(
                    "regs.spill(&mut ctx.cpu.regs)",
                    &format!("regs.spill_m::<{local:#x}>(&mut ctx.cpu.regs)"),
                )
                .replace(
                    "regs.reload(&ctx.cpu.regs)",
                    &format!("regs.reload_m::<{local:#x}>(&ctx.cpu.regs)"),
                );
            self.buf.push_str(&text);
        }
        if mode.x87p {
            self.x87p_generic(f.entry, start);
        }
    }

    /// x87 (deusex-web issue 2620): in a function where nothing may change the control word
    /// (its only X87P_REFRESH are the declarations at its entries: no call, fldcw, resumable
    /// fault or interrupt serve), `x87p` is the entry's throughout. If it has a versioned
    /// segment (version_x87_segment), the body, from `start`, becomes generic over it (`P`).
    /// The wrapper tests the control word once and runs the plain instance, where every
    /// segment's other version and every single operation's test fold away, so a caller
    /// inlines about base's code. The other instance is a cold function of its own (f_X_s).
    /// Versioning the segments inside the one body had doubled small functions' code, and LLVM
    /// stopped inlining them: app_ray +10.8% instructions. A function with single operations
    /// only keeps one body: its tests are cheap, and a second instance would double its code.
    fn x87p_generic(&mut self, entry: u32, start: usize) {
        let decl = format!("let mut {X87P_REFRESH}");
        let text = &self.buf[start..];
        if !text.contains(X87P_SEGMENT)
            || text.matches(X87P_REFRESH).count() != text.matches(decl.as_str()).count()
        {
            return;
        }
        let name = Self::func_name(entry);
        let text = self
            .buf
            .split_off(start)
            .replacen(
                &format!("{name}_b(ctx, entry)"),
                &format!(
                    "if x87_cw_plain(ctx.cpu.fpu.control) {{ {name}_b::<true>(ctx, entry) }} \
                     else {{ {name}_s(ctx, entry) }}"
                ),
                1,
            )
            .replace(&decl, "let x87p = P;")
            .replace(
                &format!("fn {name}_b(ctx"),
                &format!("fn {name}_b<const P: bool>(ctx"),
            )
            .replace(
                &format!("fn {name}_r(ctx"),
                &format!("fn {name}_r<const P: bool>(ctx"),
            )
            .replace(
                &format!("return {name}_r(ctx, entry)"),
                &format!("return {name}_r::<P>(ctx, entry)"),
            );
        self.buf.push_str(&text);
        self.line(format!(
            "#[cold]\n#[inline(never)]\nfn {name}_s(ctx: &mut Context, entry: u32) -> u32 {{ \
             {name}_b::<false>(ctx, entry) }}\n"
        ));
    }

    /// f_X itself, around its body f_X_b: the depth check (Context::depth, interrupt.rs). A call
    /// it refuses returns its own entry, which every frame hands upward like a return elsewhere,
    /// and the trampoline (enter_func) serves the interrupt and calls it again. Checked here, once
    /// per function, rather than at each of the 64k call sites in Deus Ex: that was 7% of the
    /// wasm. A leaf (no calls) still checks, for interrupts, but adds no host stack frames to
    /// count beyond its own.
    fn gen_wrapper(&mut self, f: &Func, blocks: &HashMap<u32, Block>) {
        let leaf = f.blocks.iter().all(|b| {
            blocks
                .get(b)
                .and_then(instrs)
                .is_none_or(|i| i.iter().all(|x| x.iced.mnemonic() != Mnemonic::Call))
        });
        let name = Self::func_name(f.entry);
        let body = if leaf {
            format!("{name}_b(ctx, entry)")
        } else {
            format!("ctx.depth += 1; let r = {name}_b(ctx, entry); ctx.depth -= 1; r")
        };
        self.line(format!(
            "pub fn {name}(ctx: &mut Context, entry: u32) -> u32 {{ \
             if ctx.depth >= runtime::max_depth() {{ return entry; }} {body} }}"
        ));
    }

    /// The dispatcher form: `loop { match pc { ... } }` over every block.
    fn gen_dispatcher(
        &mut self,
        f: &Func,
        part: &Partition,
        blocks: &HashMap<u32, Block>,
        mode: &FnMode,
    ) {
        self.line(format!(
            "#[inline(always)]\nfn {}_b(ctx: &mut Context, entry: u32) -> u32 {{",
            Self::func_name(f.entry)
        ));
        self.gen_hook(f);
        self.gen_prologue(f, part, mode, false);
        self.line("loop { match pc {");
        // Inner loops get an arm of their own with a nested dispatch (dataflow::inner_loops);
        // TC_INNER_LOOPS=<max blocks>, 0 for none.
        let max: usize = std::env::var("TC_INNER_LOOPS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(32);
        let loops = super::dataflow::inner_loops(&Cfg::new(f, blocks, &part.jump_targets), max);
        let in_loop: HashMap<u32, usize> = loops
            .iter()
            .enumerate()
            .flat_map(|(i, l)| l.iter().map(move |&b| (b, i)))
            .collect();
        for &b in &f.blocks {
            match in_loop.get(&b) {
                None => self.gen_func_block(f, part, mode, blocks, b),
                Some(&i) if loops[i][0] == b => {
                    let pats = loops[i]
                        .iter()
                        .map(|a| format!("{a:#x}"))
                        .collect::<Vec<_>>()
                        .join(" | ");
                    self.line(format!("{pats} => loop {{ match pc {{"));
                    for &lb in &loops[i] {
                        self.gen_func_block(f, part, mode, blocks, lb);
                    }
                    self.line("_ => break, } },");
                }
                Some(_) => {}
            }
        }
        let spill = self.spill_full(mode);
        if part.split.contains_key(&f.entry) {
            // Most likely a computed jump into a sibling chunk: go through the trampoline.
            self.line(format!("_ => {{ {spill} return pc; }}"));
        } else {
            self.line(format!("_ => {{ {spill} return ctx.dispatch_cold(pc); }}"));
        }
        self.line("} }");
        self.line("}\n");
    }
}

pub fn ret_depths(part: &Partition, blocks: &HashMap<u32, Block>) -> HashMap<u32, usize> {
    fpu_ret_depths(part, blocks)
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
