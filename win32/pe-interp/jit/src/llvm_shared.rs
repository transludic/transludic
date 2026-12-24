//! Some guest dispatch tables name many short entry sequences leading
//! into the same large loop. Separate tc functions for those sequences
//! duplicate the loop, its x87 guards and all of its correction paths.
//! Keep each function's own entry contract and emit the common body once.
use super::*;
use std::collections::{BTreeMap, BTreeSet, HashSet};

#[derive(Default)]
pub(super) struct Groups<'a> {
    members: HashMap<u32, (&'a Region, u32)>,
    bodies: HashMap<u32, Region>,
}

fn candidate(r: &Region, plan: &Indirect, callbacks: &BTreeSet<u32>) -> bool {
    // Only ordinary, call-free x87 functions. Never subsume a specialized
    // ABI, a private callback, a split continuation or a counted copy.
    !r.split
        && r.blocks[0].ops.len() <= 512
        && r.blocks.len() == r.entries.len()
        && r.entries[0] == (r.pc, 0)
        && r.slots == 0
        && r.frames.len() <= 1
        && r.x87 == X87Mode::Generic
        && !plan.dead_returns.contains(&r.pc)
        && !plan.sites.contains_key(&r.pc)
        && !plan.signatures.contains_key(&r.pc)
        && !plan.summaries.contains_key(&r.pc)
        && !callbacks.contains(&r.pc)
        && matches!(r.blocks[0].ops.last(), Some(Op::Br(Target::Block(e))) if e.to != 0)
        && !r.blocks[0]
            .ops
            .iter()
            .any(|op| matches!(op, Op::BrIf(..) | Op::X87(..)))
        && r.blocks.iter().map(|b| b.ops.len()).sum::<usize>() <= 32768
        && r.blocks.iter().enumerate().all(|(i, b)| {
            r.entries[i] == (b.pc, i as B)
                && b.ops.iter().all(|op| {
                    matches!(
                        op,
                        Op::Param(_)
                            | Op::Const(_)
                            | Op::Bin(..)
                            | Op::Eqz(_)
                            | Op::Popcnt(_)
                            | Op::Select(..)
                            | Op::Load { .. }
                            | Op::Store { .. }
                            | Op::LoadState(_)
                            | Op::StoreState(..)
                            | Op::Spin(_)
                            | Op::X87(_)
                            | Op::BrIf(..)
                            | Op::Br(_)
                    )
                })
        })
        && r.entries.iter().map(|e| e.0).collect::<HashSet<_>>().len() == r.entries.len()
        && vec_mask(r) == TC_X87
        && !leaf::eligible(r)
        && x87win::fixed_stack(r, &[]).is_none()
}

// The only new block is the entry. Translate block numbers by guest PC,
// then compare all ops, including edge arguments, polls and exit states.
// In particular, a shared address does not imply identical instructions.
fn prefix(r: &Region, owner: &Region, ids: &HashMap<u32, B>, next: B) -> Option<Block> {
    if r.frames != owner.frames || ids.contains_key(&r.pc) {
        return None;
    }
    let mut map = vec![next];
    for b in &r.blocks[1..] {
        map.push(*ids.get(&b.pc)?);
    }
    let remap = |b: &Block| {
        let mut b = b.clone();
        for op in &mut b.ops {
            if let Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e)) = op {
                e.to = *map.get(e.to as usize)?;
            }
        }
        Some(b)
    };
    for (b, &dst) in r.blocks[1..].iter().zip(&map[1..]) {
        if remap(b)?.ops != owner.blocks[dst as usize].ops {
            return None;
        }
    }
    remap(&r.blocks[0])
}

impl<'a> Groups<'a> {
    pub(super) fn new(regions: &'a [Region], plan: &Indirect) -> Self {
        let mut groups = Self::default();
        let mut buckets = BTreeMap::<u32, Vec<&Region>>::new();
        let callbacks = plan.targets();
        // A common last block is just an inexpensive way to find
        // candidates. Bound the number and size of all comparisons.
        for r in regions {
            if (16..=128).contains(&r.blocks.len()) {
                buckets
                    .entry(r.blocks.last().unwrap().pc)
                    .or_default()
                    .push(r);
            }
        }
        for mut bucket in buckets.into_values() {
            if !(3..=32).contains(&bucket.len()) {
                continue;
            }
            bucket.retain(|r| candidate(r, plan, &callbacks));
            if bucket.len() < 3 {
                continue;
            }
            bucket.sort_unstable_by_key(|r| (r.blocks.len(), r.pc));
            let owner = bucket.pop().unwrap();
            let ids = owner.entries.iter().copied().collect();
            let mut body = owner.clone();
            let mut members = vec![owner];
            for r in bucket {
                let next = body.blocks.len() as B;
                if let Some(first) = prefix(r, owner, &ids, next) {
                    body.entries.push((r.pc, next));
                    body.blocks.push(first);
                    members.push(r);
                }
            }
            if members.len() >= 3 {
                debug_assert!(crate::ir::verify(&body).is_ok());
                for r in members {
                    groups.members.insert(r.pc, (r, owner.pc));
                }
                groups.bodies.insert(owner.pc, body);
            }
        }
        groups
    }

    /// A nonmember address must return EXIT_ENTRY even when it would
    /// be valid for a sibling. The ordinary Rust wrapper still owns the
    /// depth, entry flags, dispatch and unwind behavior of each function.
    pub(super) fn wrapper(
        &self,
        r: &Region,
        by_pc: &HashMap<u32, &Region>,
        kept: Option<&BTreeSet<u32>>,
    ) -> Option<(String, Option<&Region>)> {
        let &(source, owner) = self.members.get(&r.pc)?;
        if !std::ptr::eq(source, r) || !std::ptr::eq(*by_pc.get(&owner)?, self.members[&owner].0) {
            return None;
        }
        let name = format!("@t_{owner:x}_shared");
        let mut s = String::new();
        if owner != r.pc {
            let _ = writeln!(s, "declare hidden i64 {name}(ptr, ptr, i32)");
        }
        let _ = write!(
            s,
            "define i64 @t_{:x}(ptr %st, ptr %mem, i32 %pc_in) {{\nentry:\n  switch i32 %pc_in, label %noentry [",
            r.pc
        );
        let listed = |pc: &u32| kept.is_none_or(|k| k.contains(pc));
        for pc in r.entries.iter().map(|e| e.0).filter(listed) {
            let _ = write!(s, " i32 {pc}, label %shared");
        }
        let _ = writeln!(
            s,
            " ]
noentry:
  %ne = zext i32 %pc_in to i64
  %ner = or i64 %ne, {}
  ret i64 %ner
shared:
  %r = tail call i64 {name}(ptr %st, ptr %mem, i32 %pc_in)
  ret i64 %r
}}",
            u64::from(EXIT_ENTRY) << 32
        );
        Some((s, self.bodies.get(&r.pc)))
    }

    /// The owners of shared bodies.
    pub(super) fn owners(&self) -> impl Iterator<Item = u32> + '_ {
        let of = |&(_, owner): &(&Region, u32)| owner;
        self.members
            .values()
            .map(of)
            .collect::<BTreeSet<_>>()
            .into_iter()
    }

    /// The functions that enter the body owned by `owner`.
    pub(super) fn sharing(&self, owner: u32) -> impl Iterator<Item = u32> + '_ {
        let of = move |(&pc, &(_, o)): (&u32, &(&Region, u32))| (o == owner).then_some(pc);
        self.members.iter().filter_map(of)
    }
}
