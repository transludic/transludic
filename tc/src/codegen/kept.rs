//! Function mode: which blocks of a function stay enterable by address.
//!
//! A function is entered at its start. It also has to be enterable at some of its other
//! blocks, because run-time dispatch can be handed their address: a caller resumes after a
//! call that came back through the trampoline (an interrupt, the depth limit, an exception, a
//! callee that ran in the interpreter), another function jumps into it, the program holds
//! the address as a value. Every other block is reached only by the function's own branches,
//! and making it enterable anyway is what keeps a native compiler from treating the
//! function as one: each loop gets a second way in.
//!
//! `Kept` is that list, K, per function, from facts of the partition and of discovery alone,
//! so that it means the same in either backend and for either way of using it:
//! - as the cases of the function's entry switch and its rows in the code map (a pc that is
//!   not in K and still reaches dispatch runs in the interpreter to the next kept entry);
//! - as "does this function need a second, enterable copy beside its body, and entered
//!   where": `mid` is empty for a function that only its start enters.
//!
//! K of a function is, of the blocks it owns (dispatch's function for the block,
//! `Partition::owner`):
//! - its start;
//! - return addresses: the block after one that ends in a call or an `int`;
//! - targets of a direct branch or call from a function the block isn't part of (a sibling
//!   chunk of a split function, a jump into another function's code);
//! - blocks whose address is taken (State::taken, gather/taken.rs);
//! - every block, when the function has an indirect jump nothing resolved: its targets are
//!   most likely labels of its own that no table gather recognised lists;
//! - where an instruction left to an interpreter step (tcir_steps.rs) leads: the runtime runs
//!   that one alone and dispatches to the address after it, or to its jump's target;
//! - in a function with an instruction the interpreter runs (`Leaves`: a trap, code the program
//!   rewrites, a step), the heads of its loops: the interpreter goes on from there (after a
//!   step while the direction flag is set), and without an entry in each cycle it would run the
//!   rest of a loop that long, however hot. The targets of a depth-first walk's back edges are
//!   at least one block of every cycle.
//!
//! Return addresses are most of the list, and an ordinary return never uses one: the caller
//! is still running and goes on by itself. Only a frame that was unwound is entered there. So
//! whether they are kept is a question of the target (`returns`): yes while a call can be
//! refused (the bound on nested calls, which an interrupt lowers), since every live frame is
//! then unwound and resumed.
//!
//! The backend may add blocks of its own to a function's switch (where a guard of its own
//! bails out and resumes). It may not leave one of these out, and it may not hand a function
//! a constant pc that isn't in the list: `need` is the check for both.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use iced_x86::{FlowControl, Mnemonic};

use super::Steps;
use super::func::{self, CallTarget, Partition};
use crate::gather::ranges;
use crate::memory::Memory;
use crate::{Block, Module};

/// Why a block is kept; a block can have several reasons.
pub const START: u8 = 1;
pub const RETURN: u8 = 2;
pub const OUTSIDE: u8 = 4;
pub const TAKEN: u8 = 8;
pub const WHOLE: u8 = 16;
pub const LOOP: u8 = 32;
pub const STEP: u8 = 64;
pub const SETJMP: u8 = 128;
const REASONS: [(u8, char); 8] = [
    (START, 's'),
    (RETURN, 'r'),
    (OUTSIDE, 'o'),
    (TAKEN, 't'),
    (WHOLE, 'w'),
    (LOOP, 'l'),
    (STEP, 'i'),
    (SETJMP, 'j'),
];

/// Whether a function leaves its compiled code at an instruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leaves {
    No,
    /// The interpreter runs it and goes on from there, to the next entry.
    Interpreter,
    /// The runtime runs it alone and dispatches to where it leads.
    Step,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    pub funcs: usize,
    /// Blocks with an owner: what the code map lists today.
    pub blocks: usize,
    pub kept: usize,
    /// Kept blocks by reason; one with several reasons counts under each.
    pub start: usize,
    pub returns: usize,
    pub outside: usize,
    pub taken: usize,
    /// Loop heads of functions the interpreter may be left in.
    pub loops: usize,
    /// Where interpreter steps lead.
    pub steps: usize,
    /// Return addresses of `setjmp` calls (imports and dataflow-proved linked-in `setjmp`).
    pub setjmp: usize,
    /// Functions with an unresolved indirect jump, and the blocks kept for that alone.
    pub whole_funcs: usize,
    pub whole_only: usize,
    /// Functions only their start enters.
    pub single: usize,
}

#[derive(Clone)]
pub struct Kept {
    /// Kept block -> reasons.
    why: BTreeMap<u32, u8>,
    /// Function entry -> its kept blocks, sorted; the start is always among them.
    lists: BTreeMap<u32, Vec<u32>>,
    pub stats: Stats,
}

impl Kept {
    /// `taken`: State::taken. `resolved`: State::resolved_indirect. `returns`: return
    /// addresses are entries. `leaves`: whether the function leaves its compiled code at
    /// instruction `k` of a block.
    pub fn new(
        part: &Partition,
        blocks: &HashMap<u32, Block>,
        taken: &[u32],
        resolved: &HashMap<u32, u32>,
        returns: bool,
        leaves: &dyn Fn(&[crate::Instr], usize) -> Leaves,
    ) -> Kept {
        let mut why: BTreeMap<u32, u8> = BTreeMap::new();
        let mut whole_funcs = 0;
        // A function, whole: the chunks it was split into count as one.
        let group = |entry: u32| part.split.get(&entry).copied().unwrap_or(entry);
        // Function -> its blocks -> successors.
        let mut graphs: BTreeMap<u32, BTreeMap<u32, Vec<u32>>> = BTreeMap::new();
        // Functions, whole, with an instruction the interpreter runs.
        let mut stopping: BTreeSet<u32> = BTreeSet::new();
        for f in &part.funcs {
            *why.entry(f.entry).or_default() |= START;
            let mut whole = false;
            let graph = graphs.entry(group(f.entry)).or_default();
            for &b in &f.blocks {
                let Some(ins) = blocks.get(&b).and_then(func::instrs) else {
                    continue;
                };
                let Some(last) = ins.last() else { continue };
                let (succ, calls) = func::edges(ins, &part.jump_targets);
                let mut outside = |t: u32| *why.entry(t).or_default() |= OUTSIDE;
                let away = succ.iter().filter(|t| !f.blocks.contains(t));
                away.copied().for_each(&mut outside);
                // A call names its target in the caller's own function too: it is entered anew.
                for c in calls {
                    // It may be emitted to what its thunks lead to.
                    if let CallTarget::Code(t) = func::resolve_call(blocks, c) {
                        outside(t);
                    }
                    outside(c);
                }
                if (0..ins.len()).any(|k| leaves(ins, k) != Leaves::No) {
                    stopping.insert(group(f.entry));
                }
                // Discovery ends a block at each step (gather/steps.rs).
                if leaves(ins, ins.len() - 1) == Leaves::Step {
                    for &t in &succ {
                        *why.entry(t).or_default() |= STEP;
                    }
                }
                graph.insert(b, succ);
                let at = last.ip.to_addr();
                match last.iced.flow_control() {
                    FlowControl::Call | FlowControl::IndirectCall => {
                        if let Some(&t) = resolved.get(&at)
                            && t != 0
                        {
                            *why.entry(t).or_default() |= OUTSIDE;
                        }
                        let next = last.next_ip().to_addr();
                        if returns {
                            *why.entry(next).or_default() |= RETURN;
                        }
                        let is_setjmp_import =
                            last.hint.as_deref().is_some_and(func::returns_twice)
                                || (last.iced.flow_control() == FlowControl::Call && {
                                    let t = last.iced.near_branch32();
                                    matches!(
                                        func::resolve_call(blocks, t),
                                        CallTarget::Builtin(name) if func::returns_twice(name)
                                    )
                                });
                        if is_setjmp_import {
                            *why.entry(next).or_default() |= SETJMP;
                        }
                    }
                    FlowControl::Interrupt if last.iced.mnemonic() == Mnemonic::Int => {
                        *why.entry(last.next_ip().to_addr()).or_default() |= RETURN;
                    }
                    FlowControl::IndirectBranch => {
                        if let Some(&t) = resolved.get(&at)
                            && t != 0
                        {
                            *why.entry(t).or_default() |= OUTSIDE;
                        }
                        // H215 / H243: trimmed targets already in `f.blocks` are restored directly
                        // into `part.jump_targets[&at]` by `Partition::attach_trimmed` (direct
                        // in-function switch arms, zero `tm_*` bloat). Keep only trimmed valid-code
                        // targets residing in a sibling chunk of the same split function
                        // (`!f.blocks.contains(&t) && group(o) == my_group`) as `OUTSIDE`.
                        if part.incomplete_jumps.contains(&at)
                            && let Some(trimmed) = part.trimmed_jump_targets.get(&at)
                        {
                            let my_group = group(f.entry);
                            for &t in trimmed {
                                if !f.blocks.contains(&t)
                                    && part.owner.get(&t).is_some_and(|&o| group(o) == my_group)
                                {
                                    *why.entry(t).or_default() |= OUTSIDE;
                                }
                            }
                        }
                        whole |= last.hint.is_none()
                            && !part.jump_targets.contains_key(&at)
                            && !resolved.contains_key(&at);
                    }
                    _ => {}
                }
            }
            if whole {
                whole_funcs += 1;
                // Shared blocks too: the jump's target enters the function dispatch has for it.
                for &b in &f.blocks {
                    *why.entry(b).or_default() |= WHOLE;
                }
            }
        }
        for &a in taken {
            *why.entry(a).or_default() |= TAKEN;
        }
        for whole in &stopping {
            let graph = graphs.get(whole);
            for b in graph.map_or_else(Vec::new, |g| loop_heads(*whole, g)) {
                *why.entry(b).or_default() |= LOOP;
            }
        }
        // Only blocks dispatch has a function for can be entered.
        why.retain(|a, _| part.owner.contains_key(a));
        Self::finish(part, why, whole_funcs)
    }

    /// Marks a jump through a table incomplete when dispatch enters a block between it and what
    /// bounds its index (gather/ranges.rs): a block of this list or of `wasm`, the one for wasm; or
    /// any block of a function that is in `rust`, those with a body in Rust mode, enterable at each,
    /// or that the program may rewrite, as a rewritten branch leads anywhere in it. Returns the
    /// calls through a table whose entries are all known, by the same rule.
    pub fn recheck_tables(
        &self,
        module: &Module,
        mem: &Memory,
        steps: Option<&Steps>,
        blocks: &HashMap<u32, Block>,
        wasm: &Kept,
        rust: &HashSet<u32>,
        part: &mut Partition,
    ) -> HashSet<u32> {
        let mut calls = HashSet::new();
        if !Steps::apply_to(module) {
            return calls;
        }
        let rewritten = |b: &u32| {
            let code = blocks.get(b).and_then(func::instrs).unwrap_or_default();
            code.iter().any(|i| ranges::rewritten(module, &i.iced))
        };
        let any = part.funcs.iter();
        let any = any.filter(|f| rust.contains(&f.entry) || f.blocks.iter().any(rewritten));
        let any = any.flat_map(|f| &f.blocks);
        let entries = (self.why.keys().chain(wasm.why.keys()).chain(any)).copied();
        let code = blocks.iter().map(|(&at, b)| (at, b));
        let sites = ranges::sites(module, mem, steps, code, entries.collect(), |at| {
            part.jump_targets.get(&at)
        });
        let (mut all, mut whole) = (0, 0);
        for s in sites {
            let Some(known) = part.jump_targets.get(&s.at) else {
                continue;
            };
            let read = (s.table)
                .is_some_and(|(t, index)| ranges::reads_only(module, mem, t, index, known));
            if s.call {
                calls.extend(read.then_some(s.at));
                continue;
            }
            all += 1;
            if part.incomplete_jumps.contains(&s.at) {
                continue;
            }
            if read {
                whole += 1;
            } else {
                log::info!("jump at {:08x}: entered behind its table's bound", s.at);
                part.incomplete_jumps.insert(s.at);
            }
        }
        log::info!("jump tables: {whole} of {all} jumps are known to have no other cases");
        calls
    }

    /// Every block stays enterable: for modules whose code addresses can't be told from
    /// numbers (segmented code), and builds whose runtime has no interpreter to run a
    /// dropped pc in.
    pub fn every(part: &Partition) -> Kept {
        let why = part.owner.keys().map(|&a| (a, WHOLE)).collect();
        Self::finish(part, why, part.funcs.len())
    }

    /// Add return addresses of direct calls targeting any callee in `callees` (e.g., dataflow-
    /// proved linked-in `setjmp` or stack-switching callees) with `reason` (e.g. `SETJMP` or
    /// `RETURN`). Returns the number of newly added entry blocks.
    pub fn add_return_sites(
        &mut self,
        part: &Partition,
        blocks: &HashMap<u32, Block>,
        callees: &BTreeSet<u32>,
        reason: u8,
    ) -> usize {
        if callees.is_empty() {
            return 0;
        }
        let before = self.why.len();
        let mut changed = false;
        for f in &part.funcs {
            for &b in &f.blocks {
                let Some(ins) = blocks.get(&b).and_then(func::instrs) else {
                    continue;
                };
                let Some(last) = ins.last() else { continue };
                if last.iced.flow_control() != FlowControl::Call {
                    continue;
                }
                let raw = last.iced.near_branch32();
                let hit = callees.contains(&raw)
                    || matches!(
                        func::resolve_call(blocks, raw),
                        CallTarget::Code(t) if callees.contains(&t)
                    );
                if hit {
                    let next = last.next_ip().to_addr();
                    if part.owner.contains_key(&next) {
                        let e = self.why.entry(next).or_default();
                        if *e & reason == 0 {
                            *e |= reason;
                            changed = true;
                        }
                    }
                }
            }
        }
        if changed {
            let whole = self.stats.whole_funcs;
            let why = std::mem::take(&mut self.why);
            *self = Self::finish(part, why, whole);
        }
        self.why.len().saturating_sub(before)
    }

    /// Add specific block addresses (e.g. return addresses of pointer calls whose returned flags
    /// are checked on resume) to the kept set under `reason`. Returns the number of newly kept
    /// addresses.
    pub fn add_entries(
        &mut self,
        part: &Partition,
        pcs: impl IntoIterator<Item = u32>,
        reason: u8,
    ) -> usize {
        let before = self.why.len();
        let mut changed = false;
        for pc in pcs {
            if part.owner.contains_key(&pc) {
                let e = self.why.entry(pc).or_default();
                if *e & reason == 0 {
                    *e |= reason;
                    changed = true;
                }
            }
        }
        if changed {
            let whole = self.stats.whole_funcs;
            let why = std::mem::take(&mut self.why);
            *self = Self::finish(part, why, whole);
        }
        self.why.len().saturating_sub(before)
    }

    /// Build the Wasm32 / depth-checked entry list from this native `Kept` (design2-03-code-size
    /// §3): in addition to every native entry, keeps:
    /// 1. Every loop header whose loop body contains a call (so a depth refusal or timer tick
    ///    inside an inner call-bearing loop re-enters compiled code on the next iteration).
    /// 2. Return addresses of recursive functions (call-graph SCCs of size > 1 or self-recursive),
    ///    so refused frames of recursive descents re-enter compiled code immediately.
    /// 3. Outermost call-free loop headers reachable from an unkept call return address without
    ///    passing through another kept entry (H104): prevents a timer tick at a call immediately
    ///    before a compute loop from interpreting all N iterations, while keeping inner nested
    ///    loops and pre-call loops single-entry (smaller than keeping return addresses on both
    ///    kept-entry count and compiled Wasm32 code size).
    pub fn for_wasm(&self, part: &Partition, blocks: &HashMap<u32, Block>) -> Kept {
        let mut why = self.why.clone();
        let group = |entry: u32| part.split.get(&entry).copied().unwrap_or(entry);
        let mut graphs: BTreeMap<u32, BTreeMap<u32, Vec<u32>>> = BTreeMap::new();
        let mut calls_in: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
        let mut call_blocks: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
        let mut ret_sites: BTreeMap<u32, Vec<u32>> = BTreeMap::new();

        for f in &part.funcs {
            let g = group(f.entry);
            let graph = graphs.entry(g).or_default();
            for &b in &f.blocks {
                let Some(ins) = blocks.get(&b).and_then(func::instrs) else {
                    continue;
                };
                let Some(last) = ins.last() else { continue };
                let (succ, calls) = func::edges(ins, &part.jump_targets);
                graph.insert(b, succ);
                for c in calls {
                    let target = match func::resolve_call(blocks, c) {
                        CallTarget::Code(t) => t,
                        _ => c,
                    };
                    if let Some(&o) = part.owner.get(&target) {
                        calls_in.entry(g).or_default().insert(group(o));
                    }
                }
                if matches!(
                    last.iced.flow_control(),
                    FlowControl::Call | FlowControl::IndirectCall
                ) {
                    call_blocks.entry(g).or_default().insert(b);
                    ret_sites
                        .entry(g)
                        .or_default()
                        .push(last.next_ip().to_addr());
                }
            }
        }

        // 1. Loop headers whose loop body contains at least one call.
        for (g, cblocks) in &call_blocks {
            if let Some(graph) = graphs.get(g) {
                for h in call_loop_heads(*g, graph, cblocks) {
                    if part.owner.contains_key(&h) {
                        *why.entry(h).or_default() |= LOOP;
                    }
                }
            }
        }

        // 2. Return addresses of recursive functions (self-recursive or multi-node call SCC).
        for g in recursive_groups(&calls_in) {
            if let Some(sites) = ret_sites.get(&g) {
                for &next in sites {
                    if part.owner.contains_key(&next) {
                        *why.entry(next).or_default() |= RETURN;
                    }
                }
            }
        }

        // 3. Outermost call-free loop headers reachable from an unkept call return address before
        //    hitting another kept entry (H104).
        for (g, sites) in &ret_sites {
            if let Some(graph) = graphs.get(g) {
                for h in post_call_loop_heads(graph, sites, &why) {
                    if part.owner.contains_key(&h) {
                        *why.entry(h).or_default() |= LOOP;
                    }
                }
            }
        }

        why.retain(|a, _| part.owner.contains_key(a));
        Self::finish(part, why, self.stats.whole_funcs)
    }

    fn finish(part: &Partition, mut why: BTreeMap<u32, u8>, whole_funcs: usize) -> Kept {
        let mut lists: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
        for f in &part.funcs {
            *why.entry(f.entry).or_default() |= START;
            lists.insert(f.entry, Vec::new());
        }
        for &a in why.keys() {
            // BTreeMap order: each list comes out sorted.
            if let Some(&o) = part.owner.get(&a) {
                lists.entry(o).or_default().push(a);
            }
        }
        let count = |bit: u8| why.values().filter(|&&w| w & bit != 0).count();
        let stats = Stats {
            funcs: part.funcs.len(),
            blocks: part.owner.len(),
            kept: why.len(),
            start: count(START),
            returns: count(RETURN),
            outside: count(OUTSIDE),
            taken: count(TAKEN),
            loops: count(LOOP),
            steps: count(STEP),
            setjmp: count(SETJMP),
            whole_funcs,
            whole_only: why.values().filter(|&&w| w == WHOLE).count(),
            single: lists.values().filter(|l| l.len() == 1).count(),
        };
        Kept { why, lists, stats }
    }

    /// The kept blocks of the function that starts at `entry`, sorted.
    pub fn list(&self, entry: u32) -> &[u32] {
        self.lists.get(&entry).map_or(&[], |l| l)
    }

    /// The kept blocks other than the start: empty for a function that needs no enterable
    /// copy beside its body.
    #[cfg(test)]
    pub fn mid(&self, entry: u32) -> impl Iterator<Item = u32> + '_ {
        self.list(entry)
            .iter()
            .copied()
            .filter(move |&a| a != entry)
    }

    pub fn keeps(&self, pc: u32) -> bool {
        self.why.contains_key(&pc)
    }

    /// Why `pc` is kept (START, RETURN, ...): 0 for a block that isn't.
    pub fn why(&self, pc: u32) -> u8 {
        self.why.get(&pc).copied().unwrap_or(0)
    }

    /// A constant pc generated code hands to dispatch or to a function directly (a jump out of
    /// a function, a call, a resume point of the backend's own that goes through dispatch)
    /// must be an entry of the function that owns it. An error here is a gap in the rules
    /// above, not a property of the program translated.
    pub fn need(&self, part: &Partition, pc: u32) -> Result<(), String> {
        match part.owner.get(&pc) {
            // Not translated code: dispatch takes it elsewhere (a builtin, the interpreter).
            None => Ok(()),
            Some(_) if self.keeps(pc) => Ok(()),
            Some(o) => Err(format!(
                "kept entries: {pc:#x} is handed to function {o:#x}, which is not entered there"
            )),
        }
    }

    /// A backend's final list for a function (what its entry switch has) must hold all of K.
    pub fn need_all(&self, entry: u32, cases: &BTreeSet<u32>) -> Result<(), String> {
        match self.list(entry).iter().find(|a| !cases.contains(a)) {
            None => Ok(()),
            Some(a) => Err(format!(
                "kept entries: function {entry:#x} has no entry at {a:#x}"
            )),
        }
    }

    pub fn log(&self) {
        let s = &self.stats;
        log::info!(
            "kept entries: {} of {} blocks in {} functions ({} start, {} return addresses, {} \
             entered from another function, {} address taken, {} loop heads the interpreter \
             leaves at, {} after an interpreter step; {} functions with an unresolved \
             indirect jump keep {} more); {} functions are entered at their start only",
            s.kept,
            s.blocks,
            s.funcs,
            s.start,
            s.returns,
            s.outside,
            s.taken,
            s.loops,
            s.steps,
            s.whole_funcs,
            s.whole_only,
            s.single
        );
    }

    /// `<out>/kept.map`: `F <entry> <blocks owned> <kept>` per function, then `k <pc>
    /// <reasons>` per kept block (s start, r return address, o entered from another function,
    /// t address taken, w its function has an unresolved indirect jump, l loop head the
    /// interpreter leaves at, i where an interpreter step leads), for tools that work on the generated code.
    pub fn write(&self, outdir: &str, part: &Partition) -> anyhow::Result<()> {
        use std::fmt::Write;
        let mut owned: BTreeMap<u32, usize> = BTreeMap::new();
        for &o in part.owner.values() {
            *owned.entry(o).or_default() += 1;
        }
        let mut out = String::with_capacity(self.why.len() * 16);
        let _ = writeln!(out, "# theseus kept entries 1");
        for (f, list) in &self.lists {
            let n = owned.get(f).copied().unwrap_or(0);
            let _ = writeln!(out, "F {f:#x} {n} {}", list.len());
            for a in list {
                let w = self.why[a];
                let r: String = REASONS
                    .iter()
                    .filter(|(bit, _)| w & bit != 0)
                    .map(|&(_, c)| c)
                    .collect();
                let _ = writeln!(out, "k {a:#x} {r}");
            }
        }
        crate::write_if_changed(&format!("{outdir}/kept.map"), out.as_bytes())?;
        Ok(())
    }
}

/// The targets of the back edges of a depth-first walk from `entry`, then from each block the
/// walk hasn't reached: every cycle has one.
fn loop_heads(entry: u32, graph: &BTreeMap<u32, Vec<u32>>) -> Vec<u32> {
    let mut heads = BTreeSet::new();
    // On the walk's path (true), or done with (false).
    let mut seen: HashMap<u32, bool> = HashMap::new();
    for root in std::iter::once(entry).chain(graph.keys().copied()) {
        if seen.contains_key(&root) || !graph.contains_key(&root) {
            continue;
        }
        seen.insert(root, true);
        let mut path = vec![(root, 0)];
        while let Some((b, k)) = path.last_mut() {
            let Some(&t) = graph.get(b).and_then(|succ| succ.get(*k)) else {
                seen.insert(*b, false);
                path.pop();
                continue;
            };
            *k += 1;
            match seen.get(&t) {
                Some(true) => {
                    heads.insert(t);
                }
                Some(false) => {}
                None if graph.contains_key(&t) => {
                    seen.insert(t, true);
                    path.push((t, 0));
                }
                None => {}
            }
        }
    }
    heads.into_iter().collect()
}

/// Loop headers of a function's CFG (`entry`, `graph`) whose loop body contains at least one
/// block in `call_blocks`, for Wasm32 depth-refusal recovery (H33):
/// - Computes dominators over nodes reachable from `entry` to find natural loops `(u -> h)`
///   where `h` dominates `u`, and keeps every natural header whose body contains a call block.
/// - Inner compute loops without calls stay single-entry.
/// - Also includes any irreducible cycle back-edge header discovered by DFS when the function
///   contains a call.
fn call_loop_heads(
    entry: u32,
    graph: &BTreeMap<u32, Vec<u32>>,
    call_blocks: &BTreeSet<u32>,
) -> Vec<u32> {
    if call_blocks.is_empty() || !graph.contains_key(&entry) {
        return Vec::new();
    }
    // 1. Collect reachable nodes in reverse postorder (RPO) from `entry`.
    let mut visited: HashMap<u32, bool> = HashMap::new();
    let mut postorder: Vec<u32> = Vec::new();
    let mut dfs_back: BTreeSet<u32> = BTreeSet::new();
    let mut stack: Vec<(u32, usize)> = vec![(entry, 0)];
    visited.insert(entry, true);
    while let Some((u, k)) = stack.last_mut() {
        let u = *u;
        let Some(&v) = graph.get(&u).and_then(|s| s.get(*k)) else {
            visited.insert(u, false);
            postorder.push(u);
            stack.pop();
            continue;
        };
        *k += 1;
        match visited.get(&v) {
            Some(true) => {
                dfs_back.insert(v);
            }
            Some(false) => {}
            None if graph.contains_key(&v) => {
                visited.insert(v, true);
                stack.push((v, 0));
            }
            None => {}
        }
    }
    if dfs_back.is_empty() {
        return Vec::new();
    }
    postorder.reverse();
    let rpo = postorder;
    let n = rpo.len();
    let idx: HashMap<u32, usize> = rpo.iter().enumerate().map(|(i, &pc)| (pc, i)).collect();

    // Build internal predecessor and successor lists in RPO index space.
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut succs: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (ui, &u) in rpo.iter().enumerate() {
        if let Some(s) = graph.get(&u) {
            for &v in s {
                if let Some(&vi) = idx.get(&v) {
                    succs[ui].push(vi);
                    preds[vi].push(ui);
                }
            }
        }
    }

    // 2. Cooper-Harvey-Kennedy immediate dominators.
    let mut idom: Vec<Option<usize>> = vec![None; n];
    idom[0] = Some(0);
    let intersect = |mut a: usize, mut b: usize, idom: &[Option<usize>]| -> usize {
        while a != b {
            while a > b {
                let Some(next) = idom[a] else {
                    return 0;
                };
                a = next;
            }
            while b > a {
                let Some(next) = idom[b] else {
                    return 0;
                };
                b = next;
            }
        }
        a
    };
    let mut changed = true;
    while changed {
        changed = false;
        for b in 1..n {
            let mut new_idom = None;
            for &p in &preds[b] {
                if idom[p].is_some() {
                    new_idom = Some(match new_idom {
                        None => p,
                        Some(cur) => intersect(p, cur, &idom),
                    });
                }
            }
            if new_idom != idom[b] {
                idom[b] = new_idom;
                changed = true;
            }
        }
    }
    let dominates = |h: usize, mut u: usize| -> bool {
        loop {
            if u == h {
                return true;
            }
            if u == 0 {
                return false;
            }
            let Some(p) = idom[u] else {
                return false;
            };
            if p == u {
                return false;
            }
            u = p;
        }
    };

    // 3. Natural loop bodies for every back edge (u -> h) where h dominates u.
    let mut bodies: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for u in 0..n {
        for &h in &succs[u] {
            if dominates(h, u) {
                let body = bodies.entry(h).or_default();
                body.insert(h);
                if body.insert(u) {
                    let mut work = vec![u];
                    while let Some(cur) = work.pop() {
                        for &p in &preds[cur] {
                            if body.insert(p) {
                                work.push(p);
                            }
                        }
                    }
                }
            }
        }
    }

    // 4. Keep every natural loop header whose body contains a call block, plus any irreducible
    //    DFS back-edge header (which has no single dominator natural body).
    let call_idx: BTreeSet<usize> = call_blocks
        .iter()
        .filter_map(|pc| idx.get(pc).copied())
        .collect();
    let mut out = Vec::new();
    for (&h, body) in &bodies {
        if body.iter().any(|b| call_idx.contains(b)) {
            out.push(rpo[h]);
        }
    }
    if !call_idx.is_empty() {
        for pc in dfs_back {
            if let Some(&hi) = idx.get(&pc)
                && !bodies.contains_key(&hi)
            {
                out.push(pc);
            }
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// Outermost loop headers of cycles reachable from unkept call `ret_sites` in the unkept subgraph
/// of `graph` (H104).
///
/// Only blocks not already in `why` are traversed (any edge into a kept entry immediately
/// re-enters compiled code). Keeping each outermost reachable cycle header breaks every cycle
/// reachable from a call return address while leaving inner nested compute loops and loops before
/// calls single-entry.
fn post_call_loop_heads(
    graph: &BTreeMap<u32, Vec<u32>>,
    ret_sites: &[u32],
    why: &BTreeMap<u32, u8>,
) -> Vec<u32> {
    use std::collections::VecDeque;

    let mut added: BTreeSet<u32> = BTreeSet::new();
    loop {
        let is_kept = |b: u32| why.contains_key(&b) || added.contains(&b);
        let unkept_sites: Vec<u32> = ret_sites
            .iter()
            .copied()
            .filter(|&r| graph.contains_key(&r) && !is_kept(r))
            .collect();
        if unkept_sites.is_empty() {
            break;
        }
        // 1. Iterative DFS from unkept return sites over the unkept subgraph to find back-edge
        //    targets (every unbroken cycle reachable from an unkept return site has at least one).
        let mut heads: BTreeSet<u32> = BTreeSet::new();
        let mut seen: HashMap<u32, bool> = HashMap::new();
        for &root in &unkept_sites {
            if seen.contains_key(&root) {
                continue;
            }
            seen.insert(root, true);
            let mut path = vec![(root, 0usize)];
            while let Some((b, k)) = path.last_mut() {
                let Some(&t) = graph.get(b).and_then(|s| s.get(*k)) else {
                    seen.insert(*b, false);
                    path.pop();
                    continue;
                };
                *k += 1;
                if !graph.contains_key(&t) || is_kept(t) {
                    continue;
                }
                match seen.get(&t) {
                    Some(true) => {
                        heads.insert(t);
                    }
                    Some(false) => {}
                    None => {
                        seen.insert(t, true);
                        path.push((t, 0));
                    }
                }
            }
        }
        if heads.is_empty() {
            break;
        }
        // 2. Forward BFS from unkept return sites stopping at the first (outermost) cycle header
        //    hit along each path; nested inner loop headers behind it stay single-entry.
        let mut new_heads = Vec::new();
        let mut visited: BTreeSet<u32> = BTreeSet::new();
        let mut queue: VecDeque<u32> = VecDeque::new();
        for &r in &unkept_sites {
            if visited.insert(r) {
                queue.push_back(r);
            }
        }
        while let Some(u) = queue.pop_front() {
            if heads.contains(&u) {
                new_heads.push(u);
                continue;
            }
            if let Some(succs) = graph.get(&u) {
                for &v in succs {
                    if graph.contains_key(&v) && !is_kept(v) && visited.insert(v) {
                        queue.push_back(v);
                    }
                }
            }
        }
        let mut newly = 0usize;
        for h in new_heads {
            if added.insert(h) {
                newly += 1;
            }
        }
        if newly == 0 {
            break;
        }
    }
    added.into_iter().collect()
}

/// Whole function groups belonging to a direct call-graph cycle (SCC of size > 1 or self-edge),
/// via iterative Tarjan's SCC algorithm (H43: bounded stack on deep call graphs, no panicking
/// indexing).
pub(super) fn recursive_groups(calls_in: &BTreeMap<u32, BTreeSet<u32>>) -> BTreeSet<u32> {
    struct Frame<'a> {
        v: u32,
        callees: std::collections::btree_set::Iter<'a, u32>,
        waiting: Option<u32>,
    }

    let mut index = 0usize;
    let mut indices: HashMap<u32, usize> = HashMap::new();
    let mut lowlink: HashMap<u32, usize> = HashMap::new();
    let mut on_stack: BTreeSet<u32> = BTreeSet::new();
    let mut tarjan_stack: Vec<u32> = Vec::new();
    let mut recursive: BTreeSet<u32> = BTreeSet::new();
    let mut frames: Vec<Frame<'_>> = Vec::new();
    let empty: BTreeSet<u32> = BTreeSet::new();

    for &root in calls_in.keys() {
        if indices.contains_key(&root) {
            continue;
        }
        let cur = index;
        index += 1;
        indices.insert(root, cur);
        lowlink.insert(root, cur);
        tarjan_stack.push(root);
        on_stack.insert(root);
        frames.push(Frame {
            v: root,
            callees: calls_in.get(&root).unwrap_or(&empty).iter(),
            waiting: None,
        });

        while let Some(frame) = frames.last_mut() {
            if let Some(w) = frame.waiting.take()
                && let Some(lw) = lowlink.get(&w).copied()
                && let Some(lv) = lowlink.get_mut(&frame.v)
                && lw < *lv
            {
                *lv = lw;
            }
            if let Some(&w) = frame.callees.next() {
                if !indices.contains_key(&w) {
                    frame.waiting = Some(w);
                    let cur = index;
                    index += 1;
                    indices.insert(w, cur);
                    lowlink.insert(w, cur);
                    tarjan_stack.push(w);
                    on_stack.insert(w);
                    frames.push(Frame {
                        v: w,
                        callees: calls_in.get(&w).unwrap_or(&empty).iter(),
                        waiting: None,
                    });
                } else if on_stack.contains(&w)
                    && let (Some(&iw), Some(lv)) = (indices.get(&w), lowlink.get_mut(&frame.v))
                    && iw < *lv
                {
                    *lv = iw;
                }
            } else {
                let v = frame.v;
                frames.pop();
                if lowlink.get(&v) == indices.get(&v) {
                    let mut scc = Vec::new();
                    while let Some(w) = tarjan_stack.pop() {
                        on_stack.remove(&w);
                        scc.push(w);
                        if w == v {
                            break;
                        }
                    }
                    if scc.len() > 1 || calls_in.get(&v).is_some_and(|c| c.contains(&v)) {
                        recursive.extend(scc);
                    }
                }
            }
        }
    }
    recursive
}
