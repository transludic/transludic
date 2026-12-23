//! Collapse repeated, identical trips around a nested numeric loop.
//! A fixed entry already checks TOP, precision and rounding. Require a
//! single reset store before any guest read, an unchanged live-in x87
//! stack, and an independent countdown. A runtime check covers every
//! general-purpose register that could carry a new value. No callbacks,
//! polls, helpers, or other state changes may intervene between trips.
use super::*;

/// A completed countdown trip can repeat the same computation from
/// identical inputs. Only cap the *next* count, so the real last trip
/// still computes all exit state, including flags and popped slots.
#[derive(Clone, Copy)]
pub(super) struct Repeat {
    head: B,
    count: usize,
    changed: u32,
}

impl Repeat {
    pub(super) fn guard(self, lx: &mut Lx<'_>, to: B, args: &mut [String]) {
        if to != self.head {
            return;
        }
        // The scheduler fixes this mode before guest entry. In parallel,
        // another thread can observe intermediate stores or change the
        // result of an identical load. Keep the real remaining count.
        let id = lx.fresh("repeat");
        let _ = writeln!(
            lx.body,
            "  %{id}parallel = load atomic i8, ptr @tcir_parallel monotonic, align 1
  %{id}serial = icmp eq i8 %{id}parallel, 0"
        );
        let mut same = format!("%{id}serial");
        for (k, arg) in args.iter().enumerate() {
            if self.changed & (1 << k) != 0 {
                let _ = writeln!(
                    lx.body,
                    "  %{id}eq{k} = icmp eq i32 %b{to}_p{k}, {arg}
  %{id}same{k} = and i1 {same}, %{id}eq{k}"
                );
                same = format!("%{id}same{k}");
            }
        }
        let next = &mut args[self.count];
        let _ = writeln!(
            lx.body,
            "  %{id}remaining = select i1 {same}, i32 1, i32 {next}"
        );
        *next = format!("%{id}remaining");
    }
}

pub(super) fn find(r: &Region, plan: &x87win::Fixed, latch: usize) -> Option<Repeat> {
    let [tail @ .., Op::BrIf(cond, Target::Block(back)), Op::Br(exit)] =
        r.blocks[latch].ops.as_slice()
    else {
        return None;
    };
    let head = back.to as usize;
    if !(2..=12).contains(&latch.checked_sub(head)?)
        || matches!(exit, Target::Block(e) if (head..=latch).contains(&(e.to as usize)))
        || back.poll.is_some()
        || r.blocks.len() > 64
        || !plan.plain_edges(r)
        || plan.relative()
        || plan.serial_only()
        || plan.tops.len() != r.blocks.len()
    {
        return None;
    }
    let Op::Bin(Bin::Ne, next, zero) = tail[*cond as usize] else {
        return None;
    };
    let Op::Bin(Bin::Sub, param, one) = tail[next as usize] else {
        return None;
    };
    let Op::Param(reg) = tail[param as usize] else {
        return None;
    };
    let count = reg as usize;
    if reg >= P_FLAGS
        || reg == P_ESP
        || !matches!(tail[zero as usize], Op::Const(0))
        || !matches!(tail[one as usize], Op::Const(1))
        || back.args[count] != next
        || back.args.iter().enumerate().any(|(k, &v)| {
            k != count && !matches!(tail[v as usize], Op::Param(p) if p as usize == k)
        })
    {
        return None;
    }
    // The fixed entry is the only dispatcher here. Every complete
    // trip must start at the header, even after an out-of-line call.
    let inside = head + 1..=latch;
    if inside.contains(&plan.entry) {
        return None;
    }
    let mut nested = false;
    let mut changed = 0;
    let mut reset = None;
    let base = plan.tops[head];
    for (i, b) in r.blocks.iter().enumerate() {
        if !(head..=latch).contains(&i) {
            for op in &b.ops {
                let to = match op {
                    Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e)) => e.to,
                    Op::Call(c) if c.cont.is_some() => c.cont?,
                    _ => continue,
                };
                if inside.contains(&(to as usize)) {
                    return None;
                }
            }
            continue;
        }
        let ops = if i == latch { tail } else { &b.ops };
        let is_count = |v: V| matches!(ops[v as usize], Op::Param(p) if p == reg);
        let mut top = plan.tops[i];
        let mut fcc = false;
        for (v, op) in ops.iter().enumerate() {
            // The latch only drops temporaries and tests DEC/JNZ.
            if i == latch {
                match op {
                    Op::Param(_) | Op::Const(_) => continue,
                    _ if v == next as usize || v == *cond as usize => continue,
                    Op::X87(X87::Pop | X87::SetSt(0)) => (),
                    _ => return None,
                }
            }
            if let Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e)) = op {
                if reset.is_none()
                    || e.poll.is_some()
                    || !inside.contains(&(e.to as usize))
                    || matches!(op, Op::BrIf(c,_) if is_count(*c))
                {
                    return None;
                }
                nested |= e.to as usize <= i;
                for (k, &a) in e.args.iter().enumerate() {
                    if !matches!(ops[a as usize], Op::Param(p) if p as usize == k) {
                        if k == count || k == P_ESP as usize || k == P_FLAGS as usize || is_count(a)
                        {
                            return None;
                        }
                        changed |= 1 << k;
                    }
                }
                continue;
            }
            // Even one use of the count as data (including an address)
            // makes the remaining iterations distinguishable.
            let mut used = false;
            x87win::inputs(op, |v| used |= is_count(v));
            if used {
                return None;
            }
            use Bin::{Add, And, Eq, LtS, Ne, Or, Shl, ShrU, Sub, Xor};
            match *op {
                Op::Param(_)
                | Op::Const(_)
                | Op::Bin(Add | And | Eq | LtS | Ne | Or | Shl | ShrU | Sub | Xor, ..) => (),
                Op::LoadState(S_FTOP) => (),
                Op::LoadState(S_FCC) if fcc => (),
                Op::StoreState(S_FCC, _) => fcc = true,
                // Full overwrite before any guest read. Every write
                // is the same eight bytes, even with i32 wrapping.
                // Any overlapping read therefore also repeats.
                Op::X87(X87::StoreF64(a)) => {
                    let (P_ESP, d) = ranges::displacement(ops, a)? else {
                        return None;
                    };
                    if *reset.get_or_insert(d) != d {
                        return None;
                    }
                }
                // The fixed plan proves every ST(i) is live. Never
                // pop or write the incoming stack. All temporaries
                // (including stale slots) are pushed before use.
                Op::X87(X87::LoadF64(_) | X87::PushSt(_)) if reset.is_some() => top -= 1,
                Op::X87(X87::Com(FSrc::St(_) | FSrc::Mem64(_))) if reset.is_some() => (),
                Op::X87(
                    X87::SetSt(k)
                    | X87::Xch(k)
                    | X87::Arith(
                        FOp::Add | FOp::Sub | FOp::SubR | FOp::Mul,
                        k,
                        FSrc::St(_) | FSrc::Mem64(_),
                    ),
                ) if reset.is_some() && top + (k as i32) < base => (),
                Op::X87(X87::Pop) if top < base => top += 1,
                _ => return None,
            }
        }
    }
    nested.then_some(Repeat {
        head: back.to,
        count,
        changed,
    })
}
