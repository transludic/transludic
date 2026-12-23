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
        let exact = Sum::exact(lx, &sums);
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

impl Sum {
    // For a bounded sum, one of the two FastTwoSum subtractions
    // recovers an operand minus the exact rounding error. If both
    // inverses match, the error is zero. Ordered equality rejects
    // NaNs and infinities (at least one inverse would be inf-inf).
    // Equality treats +/-0 alike, but the result is the actual
    // nearest sum with its sign preserved, as in directed_result.
    fn exact(lx: &mut Lx, sums: &[Self]) -> String {
        // Group adjacent checks by operation. The sums themselves stay
        // in guest order. Reducing two independent lanes as we go avoids
        // transposes and packing individual i1 flags into a wider mask.
        let add = |sum: &Self| sum.op == FOp::Add;
        let paired = sums.len() >= 4
            && sums.len().is_multiple_of(2)
            && sums.chunks_exact(2).all(|p| add(&p[0]) == add(&p[1]));
        let (width, ty, mask, initial) = if paired {
            (2, "<2 x double>", "<2 x i1>", "<i1 true, i1 true>")
        } else {
            (1, "double", "i1", "true")
        };
        let mut exact = initial.to_owned();
        for chunk in sums.chunks(width) {
            let me = &chunk[0].me;
            let mut lanes = |name: &str, value: fn(&Self) -> String| {
                let first = value(&chunk[0]);
                if !paired {
                    return first;
                }
                let second = value(&chunk[1]);
                let _ = writeln!(
                    lx.body,
                    "  {me}{name}0 = insertelement {ty} poison, double {first}, i32 0
  {me}{name} = insertelement {ty} {me}{name}0, double {second}, i32 1"
                );
                format!("{me}{name}")
            };
            let a = lanes("va", |s| s.a.clone());
            let b = lanes("vb", |s| s.b.clone());
            let r = lanes("vr", |s| format!("{}r", s.me));
            let (inv, pair) = if add(&chunk[0]) {
                ("fsub", format!("{r}, {a}"))
            } else {
                ("fadd", format!("{a}, {r}"))
            };
            let _ = writeln!(
                lx.body,
                "  {me}left = {inv} {ty} {r}, {b}
  {me}right = fsub {ty} {pair}
  {me}samea = fcmp oeq {ty} {a}, {me}left
  {me}sameb = fcmp oeq {ty} {b}, {me}right
  {me}both = and {mask} {me}samea, {me}sameb
  {me}same = and {mask} {exact}, {me}both"
            );
            exact = format!("{me}same");
        }
        if paired {
            let name = lx.fresh("sum_mask");
            let _ = writeln!(
                lx.body,
                "  %{name} = bitcast {mask} {exact} to i2\n  %{name}_all = icmp eq i2 %{name}, -1"
            );
            return format!("%{name}_all");
        }
        exact
    }
}
