//! A short byte-writing loop may spill its cursor and remaining count
//! every trip. Keep the actual stores, but let LLVM see a counted loop
//! when the output cannot overwrite the spill slots.
use super::*;
use ranges::displacement;

struct Slot {
    load: V,
    next: V,
    offset: i32,
}

fn update(ops: &[Op], addr: V, next: V, op: Bin) -> Option<Slot> {
    let Op::Bin(bin, load, one) = ops[next as usize] else {
        return None;
    };
    let Op::Load {
        size: 4, addr: a, ..
    } = ops[load as usize]
    else {
        return None;
    };
    let (6, offset) = displacement(ops, addr)? else {
        return None;
    };
    (op == bin
        && matches!(ops[one as usize], Op::Const(1))
        && displacement(ops, a) == Some((6, offset)))
    .then_some(Slot { load, next, offset })
}

/// Choose a candidate from constants this function actually writes to
/// the count slot. Neither path nor value is assumed at the loop entry.
fn hint(r: &Region, slot: i32) -> Option<u32> {
    let mut n = None;
    for b in &r.blocks {
        for op in &b.ops {
            if let Op::Store { size: 4, addr, val } = *op
                && let Op::Const(k @ 4..=16) = b.ops[val as usize]
                && displacement(&b.ops, addr) == Some((6, slot))
                && n.replace(k).is_some_and(|old| old != k)
            {
                return None;
            }
        }
    }
    n
}

fn pure(op: &Op) -> bool {
    matches!(
        op,
        Op::Const(_) | Op::Param(_) | Op::Bin(..) | Op::Eqz(_) | Op::Popcnt(_) | Op::Select(..)
    )
}

struct Spills {
    cursor: Slot,
    count: Slot,
    trips: u32,
    slots: Vec<(V, i32)>,
    lo: i32,
    width: u32,
}

// Two nonoverlapping word slots are updated exactly once per trip.
// The byte store uses the old cursor. Remaining forwarded loads must
// be disjoint from both words. Other loads and all stores stay ordered.
fn spills(r: &Region, ops: &[Op], cond: V) -> Option<Spills> {
    let mut stores = Vec::new();
    let mut slots = Vec::new();
    for (v, op) in ops.iter().enumerate() {
        match *op {
            _ if pure(op) => {}
            Op::Load { size, addr, .. } => {
                if size == 4
                    && let Some((6, off)) = displacement(ops, addr)
                {
                    slots.push((v as V, off));
                } else if slots.is_empty() {
                    return None;
                }
            }
            Op::Store { size, addr, val } if !slots.is_empty() => stores.push((size, addr, val)),
            _ => return None,
        }
    }
    let &[(1, byte, _), (4, a, x), (4, b, y)] = stores.as_slice() else {
        return None;
    };
    let (cursor, count) = update(ops, a, x, Bin::Add)
        .zip(update(ops, b, y, Bin::Sub))
        .or_else(|| update(ops, b, y, Bin::Add).zip(update(ops, a, x, Bin::Sub)))?;
    if cursor.load != byte || cursor.offset.abs_diff(count.offset) < 4 {
        return None;
    }
    let Op::Bin(Bin::Ne | Bin::GtS, mut test, z) = ops[cond as usize] else {
        return None;
    };
    if let Op::Bin(Bin::And, a, b) = ops[test as usize]
        && a == b
    {
        test = a;
    }
    if !matches!(ops[z as usize], Op::Const(0)) || test != count.next {
        return None;
    }
    let trips = hint(r, count.offset)?;
    let lo = slots.iter().map(|p| p.1).min()?;
    let hi = slots.iter().map(|p| p.1).max()?;
    let width = hi.abs_diff(lo).checked_add(4)?;
    if width > 4096 {
        return None;
    }
    slots.retain(|&(v, d)| {
        v == count.load
            || v == cursor.load
            || (d.abs_diff(count.offset) >= 4 && d.abs_diff(cursor.offset) >= 4)
    });
    Some(Spills {
        cursor,
        count,
        trips,
        slots,
        lo,
        width,
    })
}

impl Lx<'_> {
    pub(super) fn spill_loop(&mut self) -> Option<()> {
        let bi = self.bi;
        let ops = &self.r.blocks[bi].ops;
        let [body @ .., Op::Br(Target::Block(exit))] = ops.as_slice() else {
            return None;
        };
        // Only ESP is invariant in both local loops. A widened
        // address derived from another register could become stale.
        if self.linear_bases & !(1 << 6) != 0
            || body.len() > 256
            || exit.to as usize == bi
            || exit.poll.is_some()
            || self.loops.get(bi)?.is_some()
            || self.loops.get(exit.to as usize)?.is_some()
        {
            return None;
        }
        let at = body.iter().position(|o| matches!(o, Op::BrIf(..)))?;
        let Op::BrIf(cond, Target::Block(back)) = &ops[at] else {
            return None;
        };
        if back.to as usize != bi
            || back.poll.is_some()
            || displacement(ops, back.args[6]) != Some((6, 0))
            || !body[at + 1..].iter().all(pure)
        {
            return None;
        }
        let Spills {
            cursor,
            count,
            trips,
            slots,
            lo,
            width,
        } = spills(self.r, &body[..at], *cond)?;
        // Every fast load is an unconditional dword load from the
        // same page as the first guest access. No helper, poll or
        // concurrent guest can intervene. Check the whole byte stream
        // modulo 2^32 against the contiguous range of stack words.
        let id = self.fresh("spill");
        let from = self.cur.clone();
        let _ = writeln!(
            self.body,
            "  %{id}mode = load atomic i8, ptr @tcir_parallel monotonic, align 1
  %{id}serial = icmp eq i8 %{id}mode, 0
  %{id}low = add i32 %b{bi}_p6, {lo}
  %{id}page = and i32 %{id}low, 4095
  %{id}fits = icmp ule i32 %{id}page, {}
  %{id}can = and i1 %{id}fits, %{id}serial
  br i1 %{id}can, label %{id}check, label %{id}slow, !prof !5
{id}check:
  %{id}z = zext i32 %{id}low to i64
  %{id}base = getelementptr i8, ptr %mem, i64 %{id}z",
            4096 - width
        );
        for &(v, d) in &slots {
            let _ = writeln!(
                self.body,
                "  %{id}ptr{v} = getelementptr i8, ptr %{id}base, i64 {}
  %{id}init{v} = load i32, ptr %{id}ptr{v}, align 1, !tbaa !4",
                d - lo
            );
        }
        let _ = writeln!(
            self.body,
            "  %{id}count = icmp eq i32 %{id}init{}, {trips}
  %{id}delta = sub i32 %{id}init{}, %{id}low
  %{id}bias = add i32 %{id}delta, {}
  %{id}far = icmp uge i32 %{id}bias, {}
  %{id}good = and i1 %{id}far, %{id}count
  br i1 %{id}good, label %{id}fast, label %{id}slow, !prof !5",
            count.load,
            cursor.load,
            trips - 1,
            width + trips - 1
        );
        // The fallback also covers parallel guests. Keep volatile
        // accesses there. Both versions carry the original register
        // values around their own back edge and join at the same exit.
        for slow in [true, false] {
            let name = if slow { "slow" } else { "fast" };
            self.spill_slow = slow;
            if !slow {
                self.fast = 0..ops.len();
            }
            self.label(format!("{id}{name}"));
            let again = format!("{id}{name}back");
            for (k, &v) in back.args.iter().enumerate() {
                let next = self.val(v);
                let extra = if slow {
                    format!("[ %b{bi}_p{k}, %{from} ], ")
                } else {
                    String::new()
                };
                let _ = writeln!(
                    self.body,
                    "  %b{bi}_p{k}{name} = phi i32 {extra}[ %b{bi}_p{k}, %{id}check ], [ {next}, %{again} ]"
                );
            }
            let mut start = 0;
            if !slow {
                for (slot, initial) in [
                    (&cursor, format!("%{id}init{}", cursor.load)),
                    (&count, trips.to_string()),
                ] {
                    let dst = self.val(slot.load);
                    let next = self.val(slot.next);
                    let _ = writeln!(
                        self.body,
                        "  {dst} = phi i32 [ {initial}, %{id}check ], [ {next}, %{again} ]"
                    );
                }
                for &(v, _) in &slots {
                    self.ops(start..v as usize, None);
                    if v != cursor.load && v != count.load {
                        let dst = self.val(v);
                        let _ = writeln!(self.body, "  {dst} = add i32 %{id}init{v}, 0");
                    }
                    start = v as usize + 1;
                }
            }
            self.ops(start..at, None);
            let bit = self.val(*cond);
            let _ = writeln!(
                self.body,
                "  %{again}cond = icmp ne i32 {bit}, 0
  br i1 %{again}cond, label %{again}, label %{again}done
{again}:
  br label %{id}{name}"
            );
            self.label(format!("{again}done"));
            self.ops(at + 1..body.len(), None);
            self.edge(exit.to, exit.args.iter().map(|&v| self.val(v)).collect());
        }
        self.fast = 0..0;
        Some(())
    }
}
