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
//! whether they are kept is up to the target (`returns`; the emitter's target table, jit
//! calls.rs `resumes_at_returns`): yes while a call can be refused (the bound on nested calls,
//! which an interrupt lowers), since every live frame is then unwound and resumed.
//!
//! The backend may add blocks of its own to a function's switch (where a guard of its own
//! bails out and resumes). It may not leave one of these out, and it may not hand a function
//! a constant pc that isn't in the list: `need` is the check for both.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use iced_x86::{FlowControl, Mnemonic};

use super::func::{self, CallTarget, Partition};
use crate::Block;

/// Why a block is kept; a block can have several reasons.
pub const START: u8 = 1;
pub const RETURN: u8 = 2;
pub const OUTSIDE: u8 = 4;
pub const TAKEN: u8 = 8;
pub const WHOLE: u8 = 16;
pub const LOOP: u8 = 32;
pub const STEP: u8 = 64;
const REASONS: [(u8, char); 7] = [
    (START, 's'),
    (RETURN, 'r'),
    (OUTSIDE, 'o'),
    (TAKEN, 't'),
    (WHOLE, 'w'),
    (LOOP, 'l'),
    (STEP, 'i'),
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
    /// Functions with an unresolved indirect jump, and the blocks kept for that alone.
    pub whole_funcs: usize,
    pub whole_only: usize,
    /// Functions only their start enters.
    pub single: usize,
}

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
                    FlowControl::Call | FlowControl::IndirectCall if returns => {
                        *why.entry(last.next_ip().to_addr()).or_default() |= RETURN;
                    }
                    FlowControl::Interrupt if last.iced.mnemonic() == Mnemonic::Int => {
                        *why.entry(last.next_ip().to_addr()).or_default() |= RETURN;
                    }
                    FlowControl::IndirectBranch => {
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

    /// Every block stays enterable: for modules whose code addresses can't be told from
    /// numbers (segmented code), and builds whose runtime has no interpreter to run a
    /// dropped pc in.
    pub fn every(part: &Partition) -> Kept {
        let why = part.owner.keys().map(|&a| (a, WHOLE)).collect();
        Self::finish(part, why, part.funcs.len())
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
