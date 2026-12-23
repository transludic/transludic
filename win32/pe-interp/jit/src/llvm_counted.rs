//! Separate a memory-resident countdown from two read-only streams.
//! Some unrolled dot products address one input through the difference
//! between the original pointers. The latch reloads that saved difference.
//! Only the counter needs to be disjoint. The input streams may overlap
//! each other and may read the stored difference.

use super::*;

#[derive(Clone, Copy)]
pub(in super::super) struct Counted {
    pred: usize,
    trips: V,
    counter: (u32, i32),
    streams: [(u32, i32); 2],
    stride: u32,
    indexed: V,
    offset: i32,
    pub(in super::super) scope: StackScope,
}

fn pure(op: &Op) -> bool {
    matches!(
        op,
        Op::Const(_) | Op::Param(_) | Op::Bin(..) | Op::Eqz(_) | Op::Popcnt(_)
    )
}

fn unchanged(ops: &[Op], e: &Edge, reg: u32) -> bool {
    matches!(ops[e.args[reg as usize] as usize], Op::Param(p) if p == reg)
}

pub(super) fn plan(
    r: &Region,
    i: usize,
    fixed: &x87win::Fixed,
    decls: &mut Vec<String>,
) -> Option<Loop> {
    let entry = fixed.entry;
    let b = &r.blocks[i];
    let [ops @ .., Op::Br(Target::Block(exit))] = b.ops.as_slice() else {
        return None;
    };
    let branch = ops.iter().rposition(|op| matches!(op, Op::BrIf(..)))?;
    let Op::BrIf(cond, Target::Block(back)) = &ops[branch] else {
        return None;
    };
    if !ops[branch + 1..].iter().all(pure) {
        return None;
    }
    let body = &ops[..branch];
    let latch = back.to as usize;
    if latch == i
        || entry == latch
        || entry == i
        || back.poll.is_some()
        || exit.poll.is_some()
        || exit.to as usize == i
        || exit.to == back.to
        || !body
            .iter()
            .any(|op| matches!(op, Op::X87(X87::Arith(FOp::Mul, ..))))
    {
        return None;
    }
    let Op::Bin(Bin::Ne, next, zero) = body[*cond as usize] else {
        return None;
    };
    let Op::Bin(Bin::Sub, count, one) = body[next as usize] else {
        return None;
    };
    let Op::Load { addr, size: 4, .. } = body[count as usize] else {
        return None;
    };
    let counter = displacement(body, addr)?;
    if !matches!(body[zero as usize], Op::Const(0))
        || !matches!(body[one as usize], Op::Const(1))
        || !unchanged(body, back, counter.0)
    {
        return None;
    }
    let spans = advancing(b, back, MIN_ACCESSES);
    let [(x, a), (y, c)] = spans.into_iter().collect::<Vec<_>>().try_into().ok()?;
    let stride = a.stride;
    if stride != c.stride
        || !stride.cast_unsigned().is_power_of_two()
        || a.hi.checked_sub(a.lo)?.checked_add(4)? != stride
        || c.hi.checked_sub(c.lo)?.checked_add(4)? != stride
    {
        return None;
    }
    // Every access other than the one decrement and a single indexed
    // read belongs to a range checked above. No other side effects.
    let mut indexed = None;
    let mut store = false;
    for (j, op) in body.iter().enumerate() {
        match *op {
            Op::Load { addr, size: 4, .. } if j != count as usize => {
                if !matches!(displacement(body, addr), Some((k, _)) if k == x || k == y)
                    && indexed.replace(addr).is_some()
                {
                    return None;
                }
            }
            Op::Store { addr, size: 4, val }
                if val == next && displacement(body, addr) == Some(counter) && !store =>
            {
                store = true
            }
            Op::Load { .. } if j == count as usize => (),
            Op::X87(
                X87::PushF32(_)
                | X87::PushSt(_)
                | X87::Pop
                | X87::Xch(_)
                | X87::SetSt(_)
                | X87::Arith(_, _, FSrc::St(_) | FSrc::F32(_)),
            ) => (),
            _ if pure(op) => (),
            _ => return None,
        }
    }
    if !store {
        return None;
    }
    let indexed = indexed?;
    let Op::Bin(Bin::Add, a1, a2) = body[indexed as usize] else {
        return None;
    };
    // Either input of the indexed address can be the advancing base.
    let left = displacement(body, a1)?;
    let right = displacement(body, a2)?;
    let ((root, disp), (diff, d)) = if left.0 == x {
        (left, right)
    } else {
        (right, left)
    };
    if root != x || [x, y, counter.0].contains(&diff) {
        return None;
    }
    let [reload @ .., Op::Br(Target::Block(edge))] = r.blocks[latch].ops.as_slice() else {
        return None;
    };
    let input = edge.args[diff as usize];
    let Op::Load { size: 4, addr, .. } = reload[input as usize] else {
        return None;
    };
    let saved = displacement(reload, addr)?;
    if edge.to as usize != i
        || edge.poll.is_some()
        || saved.0 != counter.0
        // With a common stationary base, the two dwords intersect
        // precisely at modular offsets -3 through +3, even across zero.
        || saved.1.wrapping_sub(counter.1).unsigned_abs() < 4
        || ![x, y, counter.0]
            .into_iter()
            .all(|k| unchanged(reload, edge, k))
        || !reload
            .iter()
            .enumerate()
            .all(|(j, op)| j == input as usize || pure(op))
    {
        return None;
    }
    // Require one ordinary preheader, with no continuation or side
    // entry that could bypass the bounds and thread checks. None of
    // these blocks can be a switch with alternate resume destinations.
    let mut start = None;
    for (j, block) in r.blocks.iter().enumerate() {
        for op in &block.ops {
            match op {
                Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => {
                    let to = e.to as usize;
                    if to == latch && j != i {
                        return None;
                    }
                    if to == i && j != latch && start.replace((j, e)).is_some() {
                        return None;
                    }
                }
                Op::Call(c) if c.cont.is_some_and(|k| [i, latch].contains(&(k as usize))) => {
                    return None;
                }
                _ => (),
            }
        }
    }
    let (pred, e) = start?;
    let src = &r.blocks[pred].ops;
    if !fixed.can_count([pred, i, latch]) || e.poll.is_some() || !unchanged(src, e, counter.0) {
        return None;
    }
    let delta = e.args[diff as usize];
    let Op::Bin(Bin::Sub, second, first) = src[delta as usize] else {
        return None;
    };
    let (root_x, dx) = displacement(src, e.args[x as usize])?;
    let (root_y, dy) = displacement(src, e.args[y as usize])?;
    if !matches!(src[first as usize], Op::Param(k) if k == root_x)
        || !matches!(src[second as usize], Op::Param(k) if k == root_y)
    {
        return None;
    }
    // x = first + dx + n*stride and y = second + dy + n*stride.
    // (second - first) + d + x + disp therefore equals y + offset,
    // even if the subtraction or an intermediate add wraps.
    let offset = dx.wrapping_add(disp).wrapping_add(d).wrapping_sub(dy);
    if !(c.lo..=c.hi).contains(&offset) {
        return None;
    }
    let mut effects = src.iter().filter(|op| !pure(op));
    let Op::Load { .. } = effects.next()? else {
        return None;
    };
    let &Op::Store {
        size: 4,
        addr: slot,
        val: trips,
    } = effects.next()?
    else {
        return None;
    };
    let &Op::Store {
        size: 4,
        addr: save,
        val,
    } = effects.next()?
    else {
        return None;
    };
    if val != delta
        || displacement(src, save) != Some(saved)
        || displacement(src, slot) != Some(counter)
        || !matches!(effects.next()?, Op::Br(Target::Block(_)))
        || effects.next().is_some()
    {
        return None;
    }
    Some(Loop {
        input: counter.0,
        version: Version::Original,
        scalar: None,
        forwarded: BTreeMap::new(),
        bounds: Bounds::Counted(Counted {
            pred,
            trips,
            counter,
            streams: [(x, a.lo), (y, c.lo)],
            stride: stride as u32,
            indexed,
            offset,
            scope: StackScope::new(0, decls),
        }),
        spill: None,
        unroll: None,
        update: None,
        scope: None,
    })
}

impl Counted {
    pub(super) fn guard(self, l: &mut Lx<'_>, e: &Edge) {
        // Use named predecessors for the shared byte offset PHI, even if
        // guard lowering has already split the incoming guest block.
        let tag = format!("b{}_stream", e.to);
        let shortcut = l.ebp_frame.is_some();
        let label = if l.bi != self.pred {
            "step"
        } else if shortcut {
            "bounds"
        } else {
            "entry"
        };
        let _ = writeln!(l.body, "  br label %{tag}{label}");
        l.label(format!("{tag}{label}"));
        if l.bi != self.pred {
            let _ = writeln!(
                l.body,
                "  %{tag}next = add i64 %{tag}offset, {}",
                self.stride
            );
            return;
        }
        let [(x, lx), (y, ly)] = self.streams;
        let a = l.val(e.args[x as usize]);
        let b = l.val(e.args[y as usize]);
        let slot = l.val(e.args[self.counter.0 as usize]);
        let count = l.val(self.trips);
        l.declare("declare i32 @llvm.umin.i32(i32, i32)".into());
        l.declare("declare i32 @llvm.umax.i32(i32, i32)".into());
        // In modular arithmetic, [slot,slot+4) intersects a range of n
        // bytes exactly when slot+3-start is in [0,n+3). Check both
        // ranges. A zero initial count would take 2^32 trips.
        let _ = writeln!(
            l.body,
            "  %{tag}mode = load atomic i8, ptr @tcir_parallel monotonic, align 1
  %{tag}serial = icmp eq i8 %{tag}mode, 0
  %{tag}positive = icmp ne i32 {count}, 0
  %{tag}ok = and i1 %{tag}serial, %{tag}positive
  %{tag}n = zext i32 {count} to i64
  %{tag}bytes = mul i64 %{tag}n, {}
  %{tag}span = add i64 %{tag}bytes, 3
  %{tag}a = add i32 {a}, {lx}
  %{tag}b = add i32 {b}, {ly}
  %{tag}last = add i32 {slot}, {}
  %{tag}hi = call i32 @llvm.umax.i32(i32 %{tag}a, i32 %{tag}b)
  %{tag}start = zext i32 %{tag}hi to i64
  %{tag}end = add i64 %{tag}start, %{tag}bytes",
            self.stride,
            self.counter.1.wrapping_add(3),
        );
        if shortcut {
            // With a shared frame, the two streams often end below the
            // stack counter. One comparison then proves both disjointness
            // and no wrap. Include the counter's three trailing bytes on
            // both sides so a wrapped last byte cannot pass the check.
            let _ = writeln!(
                l.body,
                "  %{tag}limit = zext i32 %{tag}last to i64
  %{tag}full = add i64 %{tag}end, 3
  %{tag}below = icmp ule i64 %{tag}full, %{tag}limit
  br i1 %{tag}below, label %{tag}entry, label %{tag}check, !prof !5"
            );
            l.label(format!("{tag}check"));
        }
        let _ = writeln!(
            l.body,
            "  %{tag}x = sub i32 %{tag}last, %{tag}a
  %{tag}y = sub i32 %{tag}last, %{tag}b
  %{tag}near = call i32 @llvm.umin.i32(i32 %{tag}x, i32 %{tag}y)
  %{tag}dist = zext i32 %{tag}near to i64
  %{tag}apart = icmp uge i64 %{tag}dist, %{tag}span
  %{tag}fits = icmp ule i64 %{tag}end, 4294967296
  %{tag}safe = and i1 %{tag}apart, %{tag}fits"
        );
        let proof = if shortcut {
            let _ = writeln!(l.body, "  br label %{tag}entry");
            l.label(format!("{tag}entry"));
            let _ = writeln!(
                l.body,
                "  %{tag}proved = phi i1 [ true, %{tag}bounds ], [ %{tag}safe, %{tag}check ]"
            );
            "proved"
        } else {
            "safe"
        };
        let _ = writeln!(
            l.body,
            "  %b{}_separate = and i1 %{tag}{proof}, %{tag}ok
  %{tag}first{x} = zext i32 {a} to i64
  %{tag}first{y} = zext i32 {b} to i64",
            e.to
        );
        self.scope.declare(&mut l.body);
    }

    pub(super) fn pointer(self, addr: V) -> Option<(u32, i32)> {
        (addr == self.indexed).then_some((self.streams[1].0, self.offset))
    }
    pub(super) fn alias(self, ops: &[Op], addr: V) -> String {
        let kind = if displacement(ops, addr) == Some(self.counter) {
            "alias.scope"
        } else {
            "noalias"
        };
        format!(", !{kind} !{}", self.scope.list)
    }
    pub(in super::super) fn bases(self, l: &mut Lx<'_>) {
        // Every span includes its base (lo <= 0 <= hi). The fit proof
        // therefore covers the base of each executed trip as well as
        // each access. The final register updates can still wrap. Keep
        // those and the ordered copy in the original guest arithmetic.
        let bi = l.bi;
        for (k, _) in self.streams {
            l.linear_bases |= 1 << k;
            let _ = writeln!(
                l.body,
                "  %b{bi}_base{k}z = add nuw i64 %b{bi}_streamfirst{k}, %b{bi}_streamoffset
  %b{bi}_base{k} = getelementptr i8, ptr %mem, i64 %b{bi}_base{k}z"
            );
        }
    }
}
