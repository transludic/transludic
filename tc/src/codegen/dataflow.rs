//! A small worklist dataflow framework over one function's blocks (func::Func).
//!
//! An analysis gives a state type, a block transfer function and a join. `forward` starts
//! at the function's entry and visits blocks first-in first-out, successors in the order
//! `func::edges` gives them; `backward` runs on the reversed graph from every block. Both
//! stop at the first error an analysis returns, so a rejection is deterministic.

use super::func::{Func, Partition, edges};
use crate::{Block, BlockType, Instr};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

/// One function's control-flow graph.
pub struct Cfg<'a> {
    pub f: &'a Func,
    pub blocks: &'a HashMap<u32, Block>,
    pub jump_targets: &'a HashMap<u32, Vec<u32>>,
    pub incomplete_jumps: Option<&'a HashSet<u32>>,
}

impl<'a> Cfg<'a> {
    pub fn new(
        f: &'a Func,
        blocks: &'a HashMap<u32, Block>,
        jump_targets: &'a HashMap<u32, Vec<u32>>,
    ) -> Self {
        Cfg {
            f,
            blocks,
            jump_targets,
            incomplete_jumps: None,
        }
    }

    pub fn for_part(f: &'a Func, blocks: &'a HashMap<u32, Block>, part: &'a Partition) -> Self {
        Cfg {
            f,
            blocks,
            jump_targets: &part.jump_targets,
            incomplete_jumps: Some(&part.incomplete_jumps),
        }
    }

    pub fn with_incomplete(mut self, incomplete_jumps: &'a HashSet<u32>) -> Self {
        self.incomplete_jumps = Some(incomplete_jumps);
        self
    }

    pub fn is_incomplete_jump(&self, ip: u32) -> bool {
        self.incomplete_jumps.is_some_and(|s| s.contains(&ip))
    }

    /// A block's instructions (none for a block that isn't code).
    pub fn code(&self, b: u32) -> &'a [Instr] {
        match self.blocks.get(&b).map(|b| &b.ty) {
            Some(BlockType::Instrs(i)) => i,
            _ => &[],
        }
    }

    /// Successors of a block, including ones outside the function (tail jumps).
    pub fn succs(&self, b: u32) -> Vec<u32> {
        let code = self.code(b);
        if code.is_empty() {
            Vec::new()
        } else {
            edges(code, self.jump_targets).0
        }
    }

    /// Every instruction as (block, index, instruction), in address order.
    pub fn instrs(&self) -> impl Iterator<Item = (u32, usize, &'a Instr)> + '_ {
        self.f
            .blocks
            .iter()
            .flat_map(move |&b| self.code(b).iter().enumerate().map(move |(k, i)| (b, k, i)))
    }
}

pub trait Analysis {
    type State: Clone;
    type Err;
    /// Run block `b` on the state at its start (forward) or end (backward).
    fn transfer(&mut self, cfg: &Cfg, b: u32, s: &mut Self::State) -> Result<(), Self::Err>;
    /// Merge `s` into `into`; whether `into` changed.
    fn join(&mut self, into: &mut Self::State, s: &Self::State) -> Result<bool, Self::Err>;
    /// Forward only: an edge leaving the function (a tail jump), with the state at the jump.
    fn exit(&mut self, _to: u32, _s: &Self::State) -> Result<(), Self::Err> {
        Ok(())
    }
}

/// Fixpoint from `init` at block `start` (usually the entry): the state at the start of every
/// block reachable from it.
pub fn forward<A: Analysis>(
    cfg: &Cfg,
    a: &mut A,
    start: u32,
    init: A::State,
) -> Result<HashMap<u32, A::State>, A::Err> {
    let mut at = HashMap::from([(start, init)]);
    let mut work = VecDeque::from([start]);
    while let Some(b) = work.pop_front() {
        let mut s = at[&b].clone();
        a.transfer(cfg, b, &mut s)?;
        for t in cfg.succs(b) {
            if !cfg.f.blocks.contains(&t) {
                a.exit(t, &s)?;
            } else if let Some(old) = at.get_mut(&t) {
                if a.join(old, &s)? {
                    work.push_back(t);
                }
            } else {
                at.insert(t, s.clone());
                work.push_back(t);
            }
        }
    }
    Ok(at)
}

/// Fixpoint on the reversed graph: the state at the start of every block, where a block's end
/// state is the join of its successors' (in the function) start states, `Default` if none.
pub fn backward<A: Analysis>(cfg: &Cfg, a: &mut A) -> Result<HashMap<u32, A::State>, A::Err>
where
    A::State: Default,
{
    let mut preds: HashMap<u32, Vec<u32>> = HashMap::new();
    for &b in &cfg.f.blocks {
        for t in cfg.succs(b) {
            preds.entry(t).or_default().push(b);
        }
    }
    let mut at: HashMap<u32, A::State> = HashMap::new();
    let mut work: VecDeque<u32> = cfg.f.blocks.iter().rev().copied().collect();
    let mut queued: std::collections::HashSet<u32> = cfg.f.blocks.clone().into_iter().collect();
    while let Some(b) = work.pop_front() {
        queued.remove(&b);
        let mut s = A::State::default();
        for t in cfg.succs(b) {
            if let Some(st) = at.get(&t).filter(|_| cfg.f.blocks.contains(&t)) {
                a.join(&mut s, st)?;
            }
        }
        a.transfer(cfg, b, &mut s)?;
        let changed = match at.get_mut(&b) {
            Some(old) => a.join(old, &s)?,
            None => {
                at.insert(b, s);
                true
            }
        };
        if changed {
            for &p in preds.get(&b).into_iter().flatten() {
                if queued.insert(p) {
                    work.push_back(p);
                }
            }
        }
    }
    Ok(at)
}

/// Innermost loops: strongly connected sets of at least two blocks, at most `max` of them.
/// Codegen gives each its own small `loop { match pc }`, so a hot loop's blocks pass control
/// among themselves instead of through the function-wide switch, where every local of the
/// function meets. A loop with one entry is opened up (without its header) to find loops
/// nested in it; those are preferred.
pub fn inner_loops(cfg: &Cfg, max: usize) -> Vec<Vec<u32>> {
    let all: BTreeSet<u32> = cfg.f.blocks.iter().copied().collect();
    let mut out = Vec::new();
    loops_in(cfg, &all, max, &mut out);
    out
}

fn loops_in(cfg: &Cfg, set: &BTreeSet<u32>, max: usize, out: &mut Vec<Vec<u32>>) {
    for scc in sccs(cfg, set) {
        if scc.len() < 2 {
            continue;
        }
        let entries: Vec<u32> = scc
            .iter()
            .copied()
            .filter(|&b| {
                b == cfg.f.entry
                    || set
                        .iter()
                        .any(|&p| !scc.contains(&p) && cfg.succs(p).contains(&b))
            })
            .collect();
        let n = out.len();
        if entries.len() == 1 {
            let mut rest = scc.clone();
            rest.remove(&entries[0]);
            loops_in(cfg, &rest, max, out);
        }
        if out.len() == n && scc.len() <= max {
            out.push(scc.into_iter().collect());
        }
    }
}

/// Strongly connected components of the graph restricted to `set` (Tarjan).
fn sccs(cfg: &Cfg, set: &BTreeSet<u32>) -> Vec<BTreeSet<u32>> {
    struct T<'c, 'a> {
        cfg: &'c Cfg<'a>,
        set: &'c BTreeSet<u32>,
        index: HashMap<u32, usize>,
        low: HashMap<u32, usize>,
        stack: Vec<u32>,
        on: std::collections::HashSet<u32>,
        out: Vec<BTreeSet<u32>>,
    }
    impl T<'_, '_> {
        fn visit(&mut self, v: u32) {
            let i = self.index.len();
            self.index.insert(v, i);
            self.low.insert(v, i);
            self.stack.push(v);
            self.on.insert(v);
            for w in self
                .cfg
                .succs(v)
                .into_iter()
                .filter(|w| self.set.contains(w))
            {
                if !self.index.contains_key(&w) {
                    self.visit(w);
                    let l = self.low[&v].min(self.low[&w]);
                    self.low.insert(v, l);
                } else if self.on.contains(&w) {
                    let l = self.low[&v].min(self.index[&w]);
                    self.low.insert(v, l);
                }
            }
            if self.low[&v] == self.index[&v] {
                let mut c = BTreeSet::new();
                while let Some(w) = self.stack.pop() {
                    self.on.remove(&w);
                    c.insert(w);
                    if w == v {
                        break;
                    }
                }
                self.out.push(c);
            }
        }
    }
    let mut t = T {
        cfg,
        set,
        index: HashMap::new(),
        low: HashMap::new(),
        stack: Vec::new(),
        on: Default::default(),
        out: Vec::new(),
    };
    for &b in set {
        if !t.index.contains_key(&b) {
            t.visit(b);
        }
    }
    t.out
}
