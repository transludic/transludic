//! Which function an indirect call likely reaches, from the code alone:
//! callbacks and method tables that the program fills at startup, in one
//! module (`sites`) or through a setter that another module exports
//! (`setter_sites`, `looked_up`). Everything here is a prediction. The field
//! can be reassigned, the receiver can be unrelated, or a callee may clobber
//! a nominally saved register. Never use it to remove a guest load or the
//! comparison with the actual target.

use super::*;

const ESP: u32 = 6;
type Values<K> = BTreeMap<K, BTreeSet<u32>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Source {
    Argument(u32),
    /// What the function at this address returned.
    Returned(u32),
    /// What the indirect call that ends this block returned.
    Result(usize),
    /// The word at this address plus a constant.
    Global(u32, u32),
}

/// A block parameter can come from a number of switch arms. Preserve
/// distinct constant field offsets when walking back through the join.
struct Flow<'a> {
    r: &'a Region,
    incoming: Vec<Vec<(usize, &'a [V; NP], bool)>>,
}

impl<'a> Flow<'a> {
    fn new(r: &'a Region) -> Self {
        let mut incoming = vec![Vec::new(); r.blocks.len()];
        for (i, b) in r.blocks.iter().enumerate() {
            for op in &b.ops {
                match op {
                    Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => {
                        incoming[e.to as usize].push((i, &e.args, false))
                    }
                    Op::Call(c) if c.cont.is_some() => {
                        incoming[c.cont.unwrap() as usize].push((i, &c.exit.state, true))
                    }
                    _ => {}
                }
            }
        }
        Self { r, incoming }
    }

    fn sources(&self, i: usize, v: V) -> BTreeSet<Source> {
        let mut result = BTreeSet::new();
        let mut work = vec![(i, v, 0u32)];
        let mut seen = BTreeSet::new();
        while let Some((i, v, delta)) = work.pop() {
            if !seen.insert((i, v, delta)) {
                continue;
            }
            let b = &self.r.blocks[i];
            let (base, offset) = ranges::base_offset(&b.ops, v);
            let off = delta.wrapping_add(offset as u32);
            match b.ops[base as usize] {
                Op::Load { size: 4, addr, .. } => {
                    if let Some(global) = constant(b, addr) {
                        result.insert(Source::Global(global, off));
                    } else if b.pc == self.r.pc
                        && off == 0
                        && let Some((ESP, slot)) = ranges::displacement(&b.ops, addr)
                    {
                        result.insert(Source::Argument(slot as u32));
                    }
                }
                Op::Param(k @ 0..=7) => {
                    // Bound time even for large switches or induction cycles.
                    if seen.len() + work.len() + self.incoming[i].len() > 64 {
                        return BTreeSet::new();
                    }
                    for &(from, args, call) in &self.incoming[i] {
                        if !call || matches!(k, 3..=5 | 7) {
                            work.push((from, args[k as usize], off));
                        } else if k == 0 && off == 0 {
                            let prev = &self.r.blocks[from];
                            if let Some(Op::Call(c)) = prev.ops.last() {
                                result.insert(match constant(prev, c.exit.pc) {
                                    Some(pc) => Source::Returned(pc),
                                    None => Source::Result(from),
                                });
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        result
    }
}

/// The words a call's block stores at or above the ESP it calls with: the
/// callee's stack offset (4: its first argument) and the value, in order.
fn pushed(b: &Block, c: &Call) -> Vec<(u32, V)> {
    let Some((ESP, sp)) = ranges::displacement(&b.ops, c.exit.state[ESP as usize]) else {
        return Vec::new();
    };
    b.ops
        .iter()
        .filter_map(|op| match *op {
            Op::Store {
                size: 4, addr, val, ..
            } => match ranges::displacement(&b.ops, addr) {
                Some((ESP, at)) => Some((at.wrapping_sub(sp).wrapping_add(4) as u32, val)),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn calls(r: &Region) -> impl Iterator<Item = (usize, &Block, &Call)> {
    r.blocks
        .iter()
        .enumerate()
        .filter_map(|(i, b)| match b.ops.last() {
            Some(Op::Call(c)) => Some((i, b, &**c)),
            _ => None,
        })
}

/// The functions of one module, and those of them that direct calls pass on
/// the stack.
pub struct Callbacks<'a> {
    regions: &'a [Region],
    functions: BTreeSet<u32>,
    /// (callee, its stack offset) -> functions.
    arguments: Values<(u32, u32)>,
}

impl<'a> Callbacks<'a> {
    pub fn new(regions: &'a [Region]) -> Self {
        let functions: BTreeSet<_> = regions.iter().map(|r| r.pc).collect();
        let mut arguments = Values::new();
        for (_, b, c) in regions.iter().flat_map(calls) {
            let Some(pc) = constant(b, c.exit.pc) else {
                continue;
            };
            for (slot, val) in pushed(b, c) {
                if let Some(cb) = constant(b, val)
                    && functions.contains(&cb)
                {
                    arguments.entry((pc, slot)).or_default().insert(cb);
                }
            }
        }
        Self {
            regions,
            functions,
            arguments,
        }
    }

    /// The functions passed to `pc`, in any of its arguments.
    fn passed(&self, pc: u32) -> BTreeSet<u32> {
        self.arguments
            .range((pc, 0)..=(pc, u32::MAX))
            .flat_map(|(_, list)| list)
            .copied()
            .collect()
    }

    /// Indirect call -> its likely targets, at most four, all in this module.
    pub fn sites(&self) -> HashMap<u32, Vec<u32>> {
        let (regions, functions, arguments) = (self.regions, &self.functions, &self.arguments);
        let mut returns = Values::new();
        let mut bases = Values::new();
        for r in regions {
            for b in &r.blocks {
                let Some(Op::Call(c)) = b.ops.last() else {
                    if let Some(Op::Br(Target::Out(x))) = b.ops.last()
                        && x.kind == EXIT_RET
                        && let Some(pc) = constant(b, x.state[0])
                        && pc != 0
                    {
                        returns.entry(r.pc).or_default().insert(pc);
                    }
                    continue;
                };
                let Some(pc) = constant(b, c.exit.pc) else {
                    continue;
                };
                for (k, &v) in c.exit.state[..8].iter().enumerate() {
                    if let Some(a) = constant(b, v) {
                        bases.entry((pc, k as u32)).or_default().insert(a);
                    }
                }
            }
        }

        let passed: BTreeSet<_> = arguments.keys().map(|k| k.0).collect();
        let mut globals = Values::new();
        let mut table = Values::new();
        let mut fields = Values::new();
        for r in regions {
            let mut flow = None;
            for (i, b) in r.blocks.iter().enumerate() {
                for op in &b.ops {
                    let Op::Store {
                        size: 4, addr, val, ..
                    } = *op
                    else {
                        continue;
                    };
                    if let Some(target) = constant(b, val) {
                        if !functions.contains(&target) {
                            continue;
                        }
                        if let Some(slot) = constant(b, addr) {
                            table.entry(slot).or_default().insert(target);
                        } else if let Some((k, off)) = ranges::displacement(&b.ops, addr)
                            && k != ESP
                            && let Some(list) = bases.get(&(r.pc, k))
                        {
                            for base in list {
                                table
                                    .entry(base.wrapping_add(off as u32))
                                    .or_default()
                                    .insert(target);
                            }
                        }
                    } else if let Some(slot) = constant(b, addr) {
                        if !matches!(b.ops[val as usize], Op::Param(0)) {
                            continue;
                        }
                        for src in flow.get_or_insert_with(|| Flow::new(r)).sources(i, val) {
                            if let Source::Returned(pc) = src
                                && let Some(addrs) = returns.get(&pc)
                            {
                                globals.entry(slot).or_default().extend(addrs);
                            }
                        }
                    } else if let Some((k, off)) = ranges::displacement(&b.ops, addr)
                        && k < ESP
                        && (0..256).contains(&off)
                        && passed.contains(&r.pc)
                    {
                        for src in flow.get_or_insert_with(|| Flow::new(r)).sources(i, val) {
                            if let Source::Argument(at) = src
                                && let Some(pcs) = arguments.get(&(r.pc, at))
                            {
                                fields.entry(off as u32).or_default().extend(pcs);
                            }
                        }
                    }
                }
            }
        }
        let mut out = HashMap::new();
        for r in regions {
            let mut flow = None;
            for (i, b, c) in calls(r) {
                let Op::Load { size: 4, addr, .. } = b.ops[c.exit.pc as usize] else {
                    continue;
                };
                let mut targets = BTreeSet::<u32>::new();
                for src in flow.get_or_insert_with(|| Flow::new(r)).sources(i, addr) {
                    let Source::Global(g, off) = src else {
                        continue;
                    };
                    if let Some(list) = globals.get(&g) {
                        for base in list {
                            if let Some(values) = table.get(&base.wrapping_add(off)) {
                                targets.extend(values);
                            }
                        }
                    } else if let Some(values) = fields.get(&off)
                        && values.len() == 1
                    {
                        targets.extend(values);
                    }
                }
                if (1..=4).contains(&targets.len()) {
                    out.insert(c.exit.at, targets.into_iter().collect());
                }
            }
        }
        out
    }

    /// The exported functions that keep their first argument in a global
    /// that this module calls through: call site -> that function. Two
    /// modules agree on it from the program's layout alone, and the one that
    /// passes the callback can predict what the other calls (`looked_up`).
    pub fn setter_sites(&self, exports: &BTreeSet<u32>) -> BTreeMap<u32, u32> {
        let mut slots = BTreeMap::<u32, u32>::new();
        for r in self.regions.iter().filter(|r| exports.contains(&r.pc)) {
            // Only in the function's first block is ESP the one it is entered with.
            let Some(b) = r.blocks.iter().find(|b| b.pc == r.pc) else {
                continue;
            };
            for op in &b.ops {
                if let Op::Store {
                    size: 4, addr, val, ..
                } = *op
                    && let Some(slot) = constant(b, addr)
                    && let Op::Load {
                        size: 4,
                        addr: from,
                        ..
                    } = b.ops[val as usize]
                    && ranges::displacement(&b.ops, from) == Some((ESP, 4))
                {
                    let setter = slots.entry(slot).or_insert(r.pc);
                    *setter = r.pc.min(*setter);
                }
            }
        }
        let mut out = BTreeMap::new();
        if slots.is_empty() {
            return out;
        }
        for (_, b, c) in self.regions.iter().flat_map(calls) {
            if let Op::Load { size: 4, addr, .. } = b.ops[c.exit.pc as usize]
                && let Some(setter) = constant(b, addr).and_then(|slot| slots.get(&slot))
            {
                out.insert(c.exit.at, *setter);
            }
        }
        out
    }

    /// The callbacks this module hands to functions it looks up by name: a
    /// loader calls through the word at `lookup` (GetProcAddress's import
    /// slot) and passes one of its own arguments on as the result's first.
    /// `named` has the functions of other modules with the name at an
    /// address. One of those functions -> the callbacks it is given. A loader
    /// that is passed more than one function gives no prediction.
    pub fn looked_up(
        &self,
        lookup: u32,
        named: impl Fn(u32) -> Vec<u32>,
    ) -> BTreeMap<u32, BTreeSet<u32>> {
        let mut out = BTreeMap::<u32, BTreeSet<u32>>::new();
        for r in self.regions {
            let passed = self.passed(r.pc);
            let (Some(&callback), 1) = (passed.first(), passed.len()) else {
                continue;
            };
            let flow = Flow::new(r);
            let mut lookups = BTreeMap::new();
            for (i, b, c) in calls(r).filter(|(_, b, c)| constant(b, c.exit.pc).is_none()) {
                // GetProcAddress(module, name)
                if let Some(&(_, name)) = pushed(b, c).iter().rev().find(|(slot, _)| *slot == 8)
                    && let Some(name) = constant(b, name)
                    && flow
                        .sources(i, c.exit.pc)
                        .contains(&Source::Global(lookup, 0))
                {
                    lookups.insert(i, named(name));
                }
            }
            if lookups.is_empty() {
                continue;
            }
            for (i, b, c) in calls(r).filter(|(_, b, c)| constant(b, c.exit.pc).is_none()) {
                let argument = |v: V| {
                    matches!(b.ops[v as usize], Op::Load { size: 4, addr, .. }
                        if stack_slot(b, addr))
                        || flow
                            .sources(i, v)
                            .iter()
                            .any(|s| matches!(s, Source::Argument(_)))
                };
                if !pushed(b, c)
                    .iter()
                    .any(|&(slot, v)| slot == 4 && argument(v))
                {
                    continue;
                }
                for src in flow.sources(i, c.exit.pc) {
                    if let Source::Result(at) = src
                        && let Some(setters) = lookups.get(&at)
                    {
                        for &setter in setters {
                            out.entry(setter).or_default().insert(callback);
                        }
                    }
                }
            }
        }
        out
    }
}
