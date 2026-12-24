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
//! - in a function with an instruction the interpreter runs (`stops`: a trap, code the program
//!   rewrites), the heads of its loops: the interpreter goes on from there, and without an
//!   entry in each cycle it would run the rest of a loop that long, however hot. The targets of
//!   a depth-first walk's back edges are at least one block of every cycle.
//!
//! Return addresses are most of the list, and an ordinary return never uses one: the caller
//! is still running and goes on by itself. Only a frame that was unwound is entered there. So
//! which of them are kept is a policy (`Returns`), and the target decides it:
//! - the browser keeps all of them (`Returns::All`): unwinding is routine there (the bound on
//!   nested calls, the page's ticker) and the interpreter is the slowest code it has;
//! - x86-64 and ARM keep those a cycle of the function can be reached from
//!   (`Returns::BeforeLoops`). After the others comes straight-line code to the function's
//!   end, which the interpreter runs once per resumed frame. The function is taken whole
//!   for this: a path may lead through its other chunks when it was split.
//!
//! The other reasons always hold. `LoopFuncs` and `None` are there to be counted.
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
const REASONS: [(u8, char); 6] = [
    (START, 's'),
    (RETURN, 'r'),
    (OUTSIDE, 'o'),
    (TAKEN, 't'),
    (WHOLE, 'w'),
    (LOOP, 'l'),
];

/// Which return addresses stay entries (see the module comment).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Returns {
    All,
    /// Those of functions whose blocks form a cycle.
    LoopFuncs,
    /// Those from which a cycle of the function can be reached.
    BeforeLoops,
    None,
}

const POLICIES: [Returns; 4] = [
    Returns::All,
    Returns::LoopFuncs,
    Returns::BeforeLoops,
    Returns::None,
];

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
    /// Functions with an unresolved indirect jump, and the blocks kept for that alone.
    pub whole_funcs: usize,
    pub whole_only: usize,
    /// Functions only their start enters.
    pub single: usize,
    /// Functions whose blocks form a cycle (a split function counts once).
    pub loop_funcs: usize,
    /// Per `Returns` policy, in POLICIES' order: (kept blocks, functions entered anywhere
    /// but their start).
    pub by_returns: [(usize, usize); 4],
    /// Return addresses no cycle can be reached from: how many instructions the longest path
    /// from one to its function's end has, at most and in total. That is what the interpreter
    /// runs of this function when such a frame is resumed and the address is no entry.
    pub tail_max: usize,
    pub tail_total: usize,
}

pub struct Kept {
    /// Kept block -> reasons.
    why: BTreeMap<u32, u8>,
    /// Blocks with a reason that the policy drops: return addresses only.
    dropped: BTreeMap<u32, u8>,
    /// Blocks with a reason from which no cycle of their function can be reached.
    ends: BTreeSet<u32>,
    /// Function entry -> its kept blocks, sorted; the start is always among them.
    lists: BTreeMap<u32, Vec<u32>>,
    pub stats: Stats,
}

impl Kept {
    /// `taken`: State::taken. `resolved`: State::resolved_indirect. `stops`: whether the
    /// function may go over to the interpreter at instruction `k` of a block.
    pub fn new(
        part: &Partition,
        blocks: &HashMap<u32, Block>,
        taken: &[u32],
        resolved: &HashMap<u32, u32>,
        returns: Returns,
        stops: &dyn Fn(&[crate::Instr], usize) -> bool,
    ) -> Kept {
        let mut why: BTreeMap<u32, u8> = BTreeMap::new();
        let mut whole_funcs = 0;
        // A function, whole: the chunks it was split into count as one.
        let group = |entry: u32| part.split.get(&entry).copied().unwrap_or(entry);
        // Function -> its blocks -> (successors, instructions).
        let mut graphs: BTreeMap<u32, BTreeMap<u32, (Vec<u32>, usize)>> = BTreeMap::new();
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
                let leaves = succ.iter().filter(|t| !f.blocks.contains(t));
                leaves.copied().for_each(&mut outside);
                // A call names its target in the caller's own function too: it is entered anew.
                for c in calls {
                    // It may be emitted to what its thunks lead to.
                    if let CallTarget::Code(t) = func::resolve_call(blocks, c) {
                        outside(t);
                    }
                    outside(c);
                }
                if (0..ins.len()).any(|k| stops(ins, k)) {
                    stopping.insert(group(f.entry));
                }
                graph.insert(b, (succ, ins.len()));
                let at = last.ip.to_addr();
                match last.iced.flow_control() {
                    FlowControl::Call | FlowControl::IndirectCall => {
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
        // Blocks a cycle of their function can be reached from; functions that have one.
        let mut before_loop: BTreeSet<u32> = BTreeSet::new();
        let mut loop_funcs: BTreeSet<u32> = BTreeSet::new();
        // For the other blocks: instructions on the longest path to the function's end.
        let mut tails: BTreeMap<u32, usize> = BTreeMap::new();
        for (&whole, graph) in &graphs {
            // What is left when blocks without a successor left are taken away, again and
            // again: the blocks a path from which never ends, that is, reaches a cycle. A branch
            // into another chunk of the function is followed; one that leaves the function
            // (a jump to another function, a return) ends the path.
            let mut left: BTreeSet<u32> = graph.keys().copied().collect();
            let mut tail: BTreeMap<u32, usize> = BTreeMap::new();
            loop {
                let dead: Vec<u32> = left
                    .iter()
                    .copied()
                    .filter(|b| !graph[b].0.iter().any(|t| left.contains(t)))
                    .collect();
                if dead.is_empty() {
                    break;
                }
                for b in dead {
                    left.remove(&b);
                    // Its successors went in earlier rounds.
                    let (succ, n) = &graph[&b];
                    let after = succ.iter().filter_map(|t| tail.get(t)).max();
                    tail.insert(b, n + after.copied().unwrap_or(0));
                }
            }
            if !left.is_empty() {
                loop_funcs.insert(whole);
            }
            // In the function dispatch has for the block: that is the one a resume enters.
            let own = |b: &u32| part.owner.get(b).is_some_and(|&o| group(o) == whole);
            before_loop.extend(left.into_iter().filter(own));
            tails.extend(tail.into_iter().filter(|(b, _)| own(b)));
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
        let under = |policy: Returns, a: u32, w: u8| {
            w != RETURN
                || match policy {
                    Returns::All => true,
                    Returns::LoopFuncs => loop_funcs.contains(&group(part.owner[&a])),
                    Returns::BeforeLoops => before_loop.contains(&a),
                    Returns::None => false,
                }
        };
        let by_returns = POLICIES.map(|p| {
            let kept = why.iter().filter(|&(&a, &w)| under(p, a, w));
            let entered: BTreeSet<u32> = kept
                .clone()
                .filter(|&(_, &w)| w & START == 0)
                .map(|(a, _)| part.owner[a])
                .collect();
            (kept.count(), entered.len())
        });
        let (why, dropped) = why.into_iter().partition(|&(a, w)| under(returns, a, w));
        let mut k = Self::finish(part, why, whole_funcs);
        k.dropped = dropped;
        k.stats.loop_funcs = loop_funcs.len();
        k.stats.by_returns = by_returns;
        let reasoned = k.why.iter().chain(&k.dropped);
        let ends = reasoned.filter(|&(a, _)| !before_loop.contains(a));
        let ends: Vec<(u32, u8)> = ends.map(|(&a, &w)| (a, w)).collect();
        for (a, w) in ends {
            k.ends.insert(a);
            if w == RETURN {
                let n = tails.get(&a).copied().unwrap_or(0);
                k.stats.tail_max = k.stats.tail_max.max(n);
                k.stats.tail_total += n;
            }
        }
        k
    }

    /// Every block stays enterable: for modules whose code addresses can't be told from
    /// numbers (segmented code), and builds whose runtime has no interpreter to run a
    /// dropped pc in.
    pub fn every(part: &Partition) -> Kept {
        let why = part.owner.keys().map(|&a| (a, WHOLE)).collect();
        let mut k = Self::finish(part, why, part.funcs.len());
        let entered = k.lists.values().filter(|l| l.len() > 1).count();
        k.stats.by_returns = [(k.stats.kept, entered); 4];
        k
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
            whole_funcs,
            whole_only: why.values().filter(|&&w| w == WHOLE).count(),
            single: lists.values().filter(|l| l.len() == 1).count(),
            ..Default::default()
        };
        Kept {
            why,
            dropped: BTreeMap::new(),
            ends: BTreeSet::new(),
            lists,
            stats,
        }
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
             leaves at; {} functions with an unresolved \
             indirect jump keep {} more); {} functions are entered at their start only",
            s.kept,
            s.blocks,
            s.funcs,
            s.start,
            s.returns,
            s.outside,
            s.taken,
            s.loops,
            s.whole_funcs,
            s.whole_only,
            s.single
        );
        let [all, funcs, before, none] = s.by_returns;
        log::info!(
            "kept entries by which return addresses stay (blocks kept, functions entered \
             anywhere but their start): all {} {}; those of the {} functions with a cycle {} {}; \
             those a cycle can be reached from {} {}; none {} {}",
            all.0,
            all.1,
            s.loop_funcs,
            funcs.0,
            funcs.1,
            before.0,
            before.1,
            none.0,
            none.1
        );
        log::info!(
            "kept entries: the {} return addresses no cycle can be reached from have at most {} \
             instructions to their function's end, {} in all",
            all.0 - before.0,
            s.tail_max,
            s.tail_total
        );
    }

    /// `<out>/kept.map`: `F <entry> <blocks owned> <kept>` per function, then `k <pc>
    /// <reasons>` per kept block (s start, r return address, o entered from another function,
    /// t address taken, w its function has an unresolved indirect jump, l loop head the
    /// interpreter leaves at), for tools that work on the generated code; and `d <pc> r` per return address the policy dropped. An `e`
    /// after the reasons: no cycle of the function can be reached from the block (what
    /// `Returns::BeforeLoops` drops when `r` is the only reason), whatever the policy was.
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
                let e = if self.ends.contains(a) { "e" } else { "" };
                let _ = writeln!(out, "k {a:#x} {r}{e}");
            }
            let own = self.dropped.keys().filter(|a| part.owner.get(a) == Some(f));
            for a in own {
                let e = if self.ends.contains(a) { "e" } else { "" };
                let _ = writeln!(out, "d {a:#x} r{e}");
            }
        }
        crate::write_if_changed(&format!("{outdir}/kept.map"), out.as_bytes())?;
        Ok(())
    }
}

/// The targets of the back edges of a depth-first walk from `entry`, then from each block the
/// walk hasn't reached: every cycle has one.
fn loop_heads(entry: u32, graph: &BTreeMap<u32, (Vec<u32>, usize)>) -> Vec<u32> {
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
            let Some(&t) = graph.get(b).and_then(|(succ, _)| succ.get(*k)) else {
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
