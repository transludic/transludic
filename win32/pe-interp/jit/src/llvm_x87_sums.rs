//! Amortize directed rounding on groups of exact sums. No guest read
//! is repeated to correct an inexact result.
use super::*;

pub(super) struct Sum {
    pub me: String,
    pub a: String,
    pub b: String,
    pub op: FOp,
    pub bounds: (u8, bool),
}

/// Stop before the first observation, including FST and FCOM. The
/// existing width check handles wider stack inputs during emission.
pub(super) fn end(ops: &[Op], range: Range<usize>) -> Option<usize> {
    let add = |op: &Op| matches!(op, Op::X87(X87::Arith(FOp::Add | FOp::Sub | FOp::SubR, ..)));
    let end = range.start + ops[range.clone()].iter().rposition(add)? + 1;
    let mut count = 0;
    let mut products = 0;
    for op in &ops[range.start..end] {
        match op {
            _ if add(op) => count += 1,
            Op::X87(X87::Arith(FOp::Mul, ..)) => products += 1,
            Op::Const(_)
            | Op::Param(_)
            | Op::Bin(..)
            | Op::Load { .. }
            | Op::X87(X87::PushF32(_) | X87::PushSt(_) | X87::Pop | X87::Xch(_) | X87::SetSt(_)) => {
                ()
            }
            _ => return None,
        }
    }
    ((4..=8).contains(&count) && products + count <= 16).then_some(end)
}

impl Stack {
    // Two 24-bit factors give an exact product independent of pending
    // sums. A wider product or an unbounded input ends speculation.
    pub(super) fn before_arith(&mut self, lx: &mut Lx, op: FOp, d: u32, src: FSrc) {
        if self.sums.is_some()
            && (self.single_result(op, d, src).is_none()
                || op == FOp::Mul
                    && (self.single(FSrc::St(d)) != Some(0) || self.single(src) != Some(0)))
        {
            self.finish_sums(lx);
        }
    }

    pub(super) fn finish_sums(&mut self, lx: &mut Lx) {
        let Some(ops) = self.sums.take() else { return };
        // before_arith accepts only exact f32 x f32 products here.
        // The ordered inverse checks below already reject a nonfinite
        // operand. If every product is checked, move its finite guard
        // to the correction path. An unused or popped product can still
        // be visible in a stale slot, so keep the guards otherwise.
        let (products, sums): (Vec<_>, Vec<_>) = ops.into_iter().partition(|op| op.op == FOp::Mul);
        let covered = products.iter().all(|p| {
            let value = format!("{}r", p.me);
            sums.iter().any(|s| s.a == value || s.b == value)
        });
        let check = |lx: &mut Lx| {
            for p in &products {
                lx.directed_result(
                    &p.me,
                    p.op,
                    &p.a,
                    &p.b,
                    Some(p.bounds),
                    Precision::DoubleChop,
                    (true, true),
                );
            }
        };
        if !covered {
            check(lx);
        }
        if sums.is_empty() {
            return;
        }
        let from = lx.cur.clone();
        let mut exact = "true".to_owned();
        // For a bounded sum, one of the two FastTwoSum subtractions
        // recovers an operand minus the exact rounding error. If both
        // inverses match, the error is zero. Ordered equality rejects
        // NaNs and infinities (at least one inverse would be inf-inf).
        // Equality treats +/-0 alike, but the result is the actual
        // nearest sum with its sign preserved, as in directed_result.
        for Sum { me, a, b, op, .. } in &sums {
            let (inv, pair) = if *op == FOp::Add {
                ("fsub", format!("{me}r, {a}"))
            } else {
                ("fadd", format!("{a}, {me}r"))
            };
            let _ = writeln!(
                lx.body,
                "  {me}left = {inv} double {me}r, {b}
  {me}right = fsub double {pair}
  {me}samea = fcmp oeq double {a}, {me}left
  {me}sameb = fcmp oeq double {b}, {me}right
  {me}both = and i1 {me}samea, {me}sameb
  {me}same = and i1 {exact}, {me}both"
            );
            exact = format!("{me}same");
        }
        let slow = lx.fresh("correct_sums");
        let end = lx.fresh("join_sums");
        let _ = writeln!(
            lx.body,
            "  br i1 {exact}, label %{end}, label %{slow}, !prof !5"
        );
        lx.label(slow);
        if covered {
            check(lx);
        }
        // Execute all corrections in guest order. Each later sum must
        // use the corrected SSA result of any earlier one it consumes.
        let mut corrected = BTreeMap::new();
        for Sum {
            me,
            a,
            b,
            op,
            bounds,
        } in &sums
        {
            let a = corrected.get(a).unwrap_or(a);
            let b = corrected.get(b).unwrap_or(b);
            let ins = if *op == FOp::Add { "fadd" } else { "fsub" };
            let fix = format!("{me}fix");
            let _ = writeln!(lx.body, "  {fix}r = {ins} double {a}, {b}");
            let val = lx.directed_result(
                &fix,
                *op,
                a,
                b,
                Some(*bounds),
                Precision::DoubleChop,
                (false, false),
            );
            corrected.insert(format!("{me}r"), val);
        }
        let done = lx.cur.clone();
        let _ = writeln!(lx.body, "  br label %{end}");
        lx.label(end);
        // Include every physical slot, even if it has been popped or
        // the same provisional value was copied to multiple positions.
        for (value, _) in self.slots.values_mut() {
            if let Some(fixed) = corrected.get(value) {
                let name = lx.fresh("sum");
                let _ = writeln!(
                    lx.body,
                    "  %{name} = phi double [ {value}, %{from} ], [ {fixed}, %{done} ]"
                );
                *value = format!("%{name}");
            }
        }
    }
}
