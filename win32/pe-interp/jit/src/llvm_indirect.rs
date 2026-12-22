//! Bounded indirect-call promotion. Image data and callback literals are
//! hints only. Test the actual target and the runtime's resolved cache entry
//! before entering an inlined body. A miss always takes normal dispatch.

use super::*;
use std::collections::{BTreeMap, BTreeSet};

pub(super) type Sites<'a> = BTreeMap<usize, Vec<&'a Region>>;

/// The selected return-only bodies for each caller and call site.
#[derive(Default)]
pub struct Indirect<'a> {
    pub(super) sites: HashMap<u32, Sites<'a>>,
}

fn constant(b: &Block, v: V) -> Option<u32> {
    match b.ops[v as usize] {
        Op::Const(n) => Some(n),
        _ => None,
    }
}

/// A reference to an array of pointers or an array of small vtables:
/// base + (index << k). The table can change after translation.
fn table(b: &Block, addr: V) -> Option<(u32, u32)> {
    let Op::Bin(Bin::Add, base, index) = b.ops[addr as usize] else {
        return None;
    };
    let Op::Bin(Bin::Shl, _, shift) = b.ops[index as usize] else {
        return None;
    };
    let k = constant(b, shift)?;
    if !(2..=5).contains(&k) {
        return None;
    }
    Some((constant(b, base)?, 1 << k))
}

/// An indexed pointer load, or a constant slot in a possible vtable.
/// For the latter, look for table initializers in the same function.
fn sources(r: &Region, b: &Block, addr: V) -> Vec<(u32, u32)> {
    if let Some((base, 4)) = table(b, addr) {
        return vec![(base, 4)];
    }
    let (vtable, offset) = match b.ops[addr as usize] {
        Op::Bin(Bin::Add, v, k) => (v, constant(b, k).unwrap_or(u32::MAX)),
        _ => (addr, 0),
    };
    let mut result = Vec::new();
    if offset < 32 && matches!(b.ops[vtable as usize], Op::Load { size: 4, .. }) {
        for block in &r.blocks {
            for i in 0..block.ops.len() {
                if let Some((base, stride)) = table(block, i as V)
                    && stride > 4
                    && offset < stride
                    && let Some(start) = base.checked_add(offset)
                {
                    result.push((start, stride));
                }
            }
        }
    }
    result
}

impl<'a> Indirect<'a> {
    pub fn new(regions: &'a [Region], image: &[u8], available: impl Fn(u32) -> bool) -> Self {
        let mut plan = Self::default();
        // A function pointer passed as a stack argument is often called
        // through a register in the direct callee. Track one hop only.
        let leaves: HashMap<_, _> = regions
            .iter()
            .filter_map(|r| {
                if !leaf::eligible(r) {
                    return None;
                }
                let cost = r.blocks.iter().map(|b| b.ops.len()).sum::<usize>();
                (cost <= 256 && available(r.pc)).then_some((r.pc, (cost, r)))
            })
            .collect();
        let mut callbacks = HashMap::<u32, BTreeSet<u32>>::new();
        for r in regions {
            for b in &r.blocks {
                let Some(Op::Call(c)) = b.ops.last() else {
                    continue;
                };
                let Some(dst) = constant(b, c.exit.pc) else {
                    continue;
                };
                for op in &b.ops {
                    if let Op::Store { size: 4, val, .. } = op
                        && let Some(pc) = constant(b, *val)
                        && leaves.contains_key(&pc)
                    {
                        callbacks.entry(dst).or_default().insert(pc);
                    }
                }
            }
        }
        for r in regions {
            if r.split
                || r.blocks.len() > 64
                || r.blocks
                    .iter()
                    .flat_map(|b| &b.ops)
                    .any(|o| matches!(o, Op::Count(_)))
            {
                continue;
            }
            let mut budget = 2048;
            for (bi, b) in r.blocks.iter().enumerate() {
                let Some(Op::Call(c)) = b.ops.last() else {
                    continue;
                };
                let mut candidates = BTreeSet::new();
                match b.ops[c.exit.pc as usize] {
                    Op::Param(_) => {
                        if let Some(cb) = callbacks.get(&r.pc) {
                            candidates.extend(cb);
                        }
                    }
                    Op::Load { size: 4, addr, .. } => {
                        for (start, stride) in sources(r, b, addr) {
                            let Some(data) = image.get(start as usize..) else {
                                continue;
                            };
                            for bytes in data.windows(4).step_by(stride as usize).take(8) {
                                let pc = u32::from_le_bytes(bytes.try_into().unwrap());
                                if !leaves.contains_key(&pc) {
                                    break;
                                }
                                candidates.insert(pc);
                            }
                        }
                    }
                    _ => continue,
                }
                // Direct sites have a separate inlining budget. Adding a
                // body here must not promote unbounded direct calls to it.
                candidates.retain(|&pc| {
                    !r.blocks.iter().any(|b| {
                        matches!(b.ops.last(), Some(Op::Call(c))
                            if constant(b, c.exit.pc) == Some(pc))
                    })
                });
                if candidates.is_empty() || candidates.len() > 8 {
                    continue;
                }
                let cost = candidates.iter().map(|pc| leaves[pc].0).sum::<usize>();
                if cost > budget {
                    continue;
                }
                budget -= cost;
                let bodies = candidates.into_iter().map(|pc| leaves[&pc].1).collect();
                plan.sites.entry(r.pc).or_default().insert(bi, bodies);
            }
        }
        plan
    }

    pub fn targets(&self) -> BTreeSet<u32> {
        self.sites
            .values()
            .flat_map(|m| m.values().flatten().map(|r| r.pc))
            .collect()
    }
}

impl Lx<'_> {
    pub(super) fn call_indirect(&mut self, me: &str, target: &str, bodies: &[&Region], flags: V) {
        let slow = self.fresh("dispatch");
        let join = self.fresh("returned");
        let _ = writeln!(self.body, "  switch i32 {target}, label %{slow} [");
        for body in bodies {
            let pc = body.pc;
            let _ = writeln!(self.body, "    i32 {pc}, label %{slow}_{pc:x}");
        }
        self.body += "  ]\n";
        let mut incoming = vec![format!("[ {me}dispatch, %{slow} ]")];
        for body in bodies {
            let pc = body.pc;
            self.label(format!("{slow}_{pc:x}"));
            let hit = self.fresh("hit");
            let name = format!("{me}fn{pc:x}");
            let _ = writeln!(
                self.body,
                "  {name}cached = call i32 @tcic_{pc:x}(ptr %st)
  {name}hit = icmp ne i32 {name}cached, 0
  br i1 {name}hit, label %{hit}, label %{slow}, !prof !5"
            );
            self.label(hit);
            self.call_leaf(&name, pc, flags);
            incoming.push(format!("[ {name}r, %{} ]", self.cur));
            let _ = writeln!(self.body, "  br label %{join}");
        }
        self.label(slow);
        let _ = writeln!(
            self.body,
            "  {me}dispatch = call i32 @tcir_dispatch(ptr %st, i32 {target})
  br label %{join}"
        );
        self.label(join);
        let _ = writeln!(self.body, "  {me}r = phi i32 {}", incoming.join(", "));
    }
}
