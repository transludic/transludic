//! Truncating arithmetic in a fixed x87 frame. A window can retry from
//! its first operation. Here stores and calls may already have occurred,
//! so prove the finite exponent bounds on *every* path before emission.
use super::*;

// One unit bounds both magnitude and spacing by 8 powers of two.
// A finite value is strictly below 2^(8*n) in magnitude, on the
// 2^(-8*n) grid. All f32 values and i32 inputs fit n=19. Zero
// denotes this same bound and at most 24 significant bits. Reserve
// seven units for a quotient. Even 2*UNKNOWN + 7 fits in one byte.
const INPUT: u8 = 19;
const UNKNOWN: u8 = 124;

pub(in super::super) struct Chop {
    exact: std::collections::BTreeSet<(usize, usize)>,
}

fn integer(ops: &[Op], v: V) -> u8 {
    match ops[v as usize] {
        Op::Load { size: 1 | 2, .. } => 0,
        Op::Bin(Bin::ShrS | Bin::ShrU, _, k) if matches!(ops[k as usize], Op::Const(8..=31)) => 0,
        Op::Const(n) if (n as i32).unsigned_abs() <= 1 << 24 => 0,
        _ => INPUT,
    }
}

impl Chop {
    pub(in super::super) fn transform(ops: &[Op]) -> bool {
        let mut integers = 0;
        let mut multiplies = 0;
        let mut outputs = 0;
        for op in ops {
            match op {
                Op::X87(X87::PushI32(_)) => integers += 1,
                Op::X87(X87::Arith(FOp::Mul, _, FSrc::F32(_))) => multiplies += 1,
                Op::X87(X87::St0F32) => outputs += 1,
                _ => {}
            }
        }
        integers >= 6 && multiplies >= 6 && outputs >= 2
    }

    pub(in super::super) fn plan(r: &Region, plan: &Fixed) -> Option<Self> {
        if plan.relative()
            || plan.directed
            || plan.serial_only()
            || plan.transfer_call
            || !plan.resume.is_empty()
            || !plan.divisors.is_empty()
            || !plan.divide_prefix.is_empty()
            || r.split
            || vec_mask(r) != TC_X87
            || r.blocks.len() > 64
            || r.blocks.iter().map(|b| b.ops.len()).sum::<usize>() > 4096
        {
            return None;
        }
        // Require two mixed integer/f32 comparisons, a reciprocal
        // projection, or a register divide and two 3D dot products.
        // Ordinary matrix products do not warrant another body.
        let products = |ops: &[Op]| {
            ops.iter()
                .filter(|o| matches!(o, Op::X87(X87::Arith(FOp::Mul, _, FSrc::F32(_)))))
                .count()
        };
        let dots = r.blocks.iter().filter(|b| {
            b.ops
                .iter()
                .filter(|o| matches!(o, Op::X87(X87::PushI32(_))))
                .count()
                >= 2
                && products(&b.ops) >= 2
        });
        let projection = dots.clone().any(|b| {
            b.ops
                .iter()
                .any(|o| matches!(o, Op::X87(X87::Arith(FOp::DivR, _, FSrc::F32(_)))))
        });
        let interpolation = r.blocks.iter().any(|b| products(&b.ops) >= 6)
            && r.blocks.iter().flat_map(|b| &b.ops).any(|op| {
                matches!(
                    op,
                    Op::X87(X87::Arith(FOp::Div | FOp::DivR, _, FSrc::St(_)))
                )
            });
        if !interpolation
            && !projection
            && !r.blocks.iter().any(|b| Self::transform(&b.ops))
            && dots
                .filter(|b| b.ops.iter().any(|o| matches!(o, Op::X87(X87::Com(_)))))
                .nth(1)
                .is_none()
        {
            return None;
        }

        // The primary guard requires TOP=8. Merge each live physical
        // slot by maximum, widening monotonically on back edges. Stale
        // slots are still committed by the ordinary fixed emitter.
        let mut exact = std::collections::BTreeSet::new();
        let mut work = vec![plan.entry];
        let mut incoming = vec![None; r.blocks.len()];
        incoming[plan.entry] = Some([UNKNOWN; 8]);
        while let Some(bi) = work.pop() {
            let mut slots = incoming[bi]?;
            let mut top = (8 + plan.tops[bi]) as usize;
            let ops = &r.blocks[bi].ops;
            for (i, op) in ops.iter().enumerate() {
                let to = match op {
                    Op::X87(x) => {
                        match *x {
                            X87::PushF32(_)
                            | X87::PushI32(_)
                            | X87::PushSt(_)
                            | X87::LoadF64(_) => {
                                let width = match *x {
                                    X87::PushF32(_) => 0,
                                    X87::PushI32(v) => integer(ops, v),
                                    X87::PushSt(k) => slots[top + k as usize],
                                    _ => UNKNOWN, // e.g. a comparison input
                                };
                                top -= 1;
                                slots[top] = width;
                            }
                            X87::Pop => top += 1,
                            X87::Xch(k) => slots.swap(top, top + k as usize),
                            X87::SetSt(k) => slots[top + k as usize] = slots[top],
                            X87::Com(_) | X87::St0I32 | X87::St0F32 | X87::StoreF64(_) => {}
                            X87::Arith(op, d, src) => {
                                let dst = top + d as usize;
                                let a = slots[dst];
                                let b = match src {
                                    FSrc::St(k) => slots[top + k as usize],
                                    FSrc::I32(v) => integer(ops, v),
                                    FSrc::F32(_) => 0,
                                    _ => return None,
                                };
                                let width = match op {
                                    FOp::Add | FOp::Sub | FOp::SubR => a.max(b).max(INPUT) + 1,
                                    FOp::Mul => {
                                        if a == 0 && b == 0 {
                                            exact.insert((bi, i));
                                        } else {
                                            exact.remove(&(bi, i));
                                        }
                                        a.max(INPUT) + b.max(INPUT)
                                    }
                                    // A finite quotient of nonzero finite
                                    // operands is between the product grid
                                    // and its reciprocal. Reserve another
                                    // 56 bits for the rounded significand.
                                    // Dividing by infinity can produce zero.
                                    FOp::Div | FOp::DivR
                                        if matches!(src, FSrc::St(_))
                                            || matches!((op, src), (FOp::DivR, FSrc::F32(_))) =>
                                    {
                                        a.max(INPUT) + b.max(INPUT) + 7
                                    }
                                    _ => return None,
                                };
                                // Up to 123 units (984 bits), all finite
                                // arithmetic stays clear of overflow and
                                // nonzero results stay normal.
                                if width >= UNKNOWN {
                                    return None;
                                }
                                slots[dst] = width;
                            }
                            _ => return None,
                        }
                        continue;
                    }
                    Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e))
                        if e.poll.is_none() =>
                    {
                        e.to as usize
                    }
                    Op::Call(c) => {
                        // The normal post-call checks re-establish TOP
                        // and the rounding mode. Even an unchanged depth
                        // tells us nothing about the values in those slots.
                        let to = c.cont? as usize;
                        top = (8 + plan.tops[to]) as usize;
                        slots.fill(UNKNOWN);
                        to
                    }
                    Op::Br(Target::Out(_))
                    | Op::BrIf(_, Target::Out(_))
                    | Op::LoadState(S_FCC | S_FTOP) => continue,
                    _ if barrier(op) => return None,
                    _ => continue,
                };
                if (8 + plan.tops[to]) as usize != top {
                    return None;
                }
                let mut edge = slots;
                if let Some(old) = incoming[to] {
                    for k in top..8 {
                        edge[k] = old[k].max(slots[k]);
                    }
                    if old[top..] == edge[top..] {
                        continue;
                    }
                }
                incoming[to] = Some(edge);
                work.push(to);
            }
        }
        Some(Self { exact })
    }
}

impl Lx<'_> {
    pub(super) fn chop_arithmetic(&mut self, st: &mut Stack, x: X87, me: &str, i: usize) {
        let X87::Arith(op, d, src) = x else {
            unreachable!()
        };
        let a = st.get(self, d);
        let b = self.fast_src(st, src, me, i);
        let reverse = matches!(op, FOp::SubR | FOp::DivR);
        let (a, b) = if reverse { (b, a) } else { (a, b) };
        let ins = match op {
            FOp::Add => "fadd",
            FOp::Sub | FOp::SubR => "fsub",
            FOp::Mul => "fmul",
            FOp::Div | FOp::DivR => "fdiv",
        };
        let _ = writeln!(self.body, "  {me}r = {ins} double {a}, {b}");
        if matches!(op, FOp::Div | FOp::DivR) {
            let _ = writeln!(self.body, "  {me}zero = fcmp oeq double {me}r, 0.0");
        }
        let result = if self.chop.unwrap().exact.contains(&(self.bi, i)) {
            format!("{me}r")
        } else {
            // Bounds proved above. For infinite results the residual
            // is NaN, so the ordered correction predicate is false.
            // A zero divisor gives the same exact infinity or NaN as
            // div_slow. A quotient of either signed zero is unchanged.
            // Most converted i32 factors have at most 29 significant
            // bits. Check that on the live value before computing a
            // residual for a product with an f32 memory operand.
            let check = matches!(src, FSrc::F32(_)) && st.integer(FSrc::St(d));
            self.directed_result(
                me,
                op,
                &a,
                &b,
                Some((6, false)),
                Precision::DoubleChop,
                (false, check),
            )
        };
        // A directed window retries the original operation on NaN. Here
        // repair the result in place, including the signalling bit of m32.
        let from = self.cur.clone();
        let (nan, join) = (self.fresh("nan"), self.fresh("join"));
        let _ = writeln!(
            self.body,
            "  {me}ord = fcmp ord double {result}, {result}\n  br i1 {me}ord, label %{join}, label %{nan}, !prof !5"
        );
        self.label(nan.clone());
        for (side, value, memory) in [("left", a, reverse), ("right", b, !reverse)] {
            if memory && let FSrc::F32(v) = src {
                self.widen_raw32(&self.val(v), &format!("{me}{side}"));
            } else {
                let _ = writeln!(self.body, "  {me}{side}w = bitcast double {value} to i64");
            }
        }
        let _ = writeln!(
            self.body,
            "  {me}fix = call i64 @tcir_x87_nan(i64 {me}leftw, i64 {me}rightw)\n  {me}nan = bitcast i64 {me}fix to double\n  br label %{join}"
        );
        self.label(join);
        let _ = writeln!(
            self.body,
            "  {me}result = phi double [ {result}, %{from} ], [ {me}nan, %{nan} ]"
        );
        st.slots
            .insert(st.delta + d as i32, (format!("{me}result"), Slot::Quiet));
    }
}
