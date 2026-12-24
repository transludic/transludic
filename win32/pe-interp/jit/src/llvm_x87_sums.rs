//! Amortize directed rounding on groups of exact sums. Corrections
//! use captured operands. Exceptional inputs retain the usual fallback.
use super::*;

pub(super) struct Sum {
    pub me: String,
    pub raw_f32: (bool, bool),
    pub a: String,
    pub b: String,
    pub op: FOp,
    pub bounds: Option<(u8, bool)>,
}

/// Stop before the first observation, including FST and FCOM. A live
/// input can be any f64. It costs a range check on each correction,
/// so even a group of three sums can pay for the shared check.
pub(super) fn end(ops: &[Op], range: Range<usize>, live: bool) -> Option<usize> {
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
            | Op::X87(
                X87::PushF32(_)
                | X87::PushI32(_)
                | X87::PushSt(_)
                | X87::Pop
                | X87::Xch(_)
                | X87::SetSt(_),
            ) => (),
            _ => return None,
        }
    }
    let min = if live { 3 } else { 4 };
    ((min..=8).contains(&count) && products + count <= 16).then_some(end)
}

/// A read-only leaf with an empty input stack can form differences
/// before multiplying. Check the first reduction together with its
/// inputs. A second layer compounds rounding error and would force
/// replay of the whole prefix for each inexact final sum.
pub(super) fn product_prefix(ops: &[Op]) -> Option<usize> {
    let (mut inputs, mut products, mut sums) = (0, 0, 0);
    let mut limit = 0;
    for (i, op) in ops.iter().enumerate() {
        match op {
            Op::X87(X87::Arith(FOp::Add | FOp::Sub | FOp::SubR, ..)) => {
                if products == 0 {
                    inputs += 1;
                } else {
                    sums += 1;
                    limit = i + 1;
                }
            }
            Op::X87(X87::Arith(FOp::Mul, ..)) if sums == 0 => products += 1,
            Op::X87(X87::Arith(..)) => break,
            _ => (),
        }
    }
    if inputs < 2 || products < 4 || sums < 2 {
        return None;
    }
    end(ops, 0..limit, false)
}

impl Stack {
    // At least one operand must be a raw single. The other can be
    // checked for 29 significant bits. Only the fixed entry replays
    // dependent products, including a multiplier formed by a sum.
    pub(super) fn before_arith(&mut self, lx: &mut Lx, op: FOp, d: u32, src: FSrc) {
        if self.sums.is_none() || op != FOp::Mul {
            return;
        }
        let max = if self.directed == Some(Precision::Double) {
            2
        } else {
            1
        };
        match (self.single(FSrc::St(d)), self.single(src)) {
            (Some(n), Some(0)) | (Some(0), Some(n)) if n <= max => (),
            _ => self.finish_sums(lx),
        }
    }

    pub(super) fn finish_sums(&mut self, lx: &mut Lx) {
        let Some(ops) = self.sums.take() else { return };
        let precision = self.directed.unwrap();
        let dependent = precision == Precision::Double;
        // The ordered inverse checks below already reject a nonfinite
        // operand. If every product is checked, move its finite guard
        // to the correction path. An unused or popped product can still
        // be visible in a stale slot, so keep the guards otherwise.
        let (products, sums): (Vec<_>, Vec<_>) = ops.iter().partition(|op| op.op == FOp::Mul);
        let covered = products.iter().all(|p| {
            let value = format!("{}r", p.me);
            sums.iter().any(|s| s.a == value || s.b == value)
        });
        // Emit just the finite checks. Mixed products get their own
        // directed correction below if the combined guard fails.
        let check = |lx: &mut Lx| {
            for p in &products {
                debug_assert!(matches!(p.bounds, Some((2 | 3, true))));
                lx.check_bounded_result(&p.me);
            }
        };
        if !covered {
            check(lx);
        }
        let factors: std::collections::BTreeSet<_> =
            products.iter().filter_map(|p| p.factor()).collect();
        if sums.is_empty() && factors.is_empty() {
            return;
        }
        let from = lx.cur.clone();
        let mut exact = Sum::exact(lx, &sums);
        if !factors.is_empty() {
            // The low 24 bits of every significand must be zero. Test
            // the union once, even if several products share a factor.
            let mut bits = "0".to_string();
            for value in factors {
                let n = lx.fresh("factor");
                let _ = writeln!(
                    lx.body,
                    "  %{n} = bitcast double {value} to i64\n  %{n}_all = or i64 {bits}, %{n}"
                );
                bits = format!("%{n}_all");
            }
            let n = lx.fresh("small");
            let _ = writeln!(
                lx.body,
                "  %{n}_low = and i64 {bits}, 16777215\n  %{n} = icmp eq i64 %{n}_low, 0\n  %{n}_exact = and i1 %{n}, {exact}"
            );
            exact = format!("%{n}_exact");
        }
        let slow = lx.fresh("correct_sums");
        let end = lx.fresh("join_sums");
        let _ = writeln!(
            lx.body,
            "  br i1 {exact}, label %{end}, label %{slow}, !prof !5"
        );
        lx.label(slow);
        // An outlined window only has independent products. Check
        // finiteness once and replay its mixed products first. For
        // dependent products replay in guest order, checking finiteness
        // on the corrected operands. Reuse all captured guest loads.
        let replay = if dependent {
            ops.iter().collect::<Vec<_>>()
        } else {
            if covered {
                check(lx);
            }
            products
                .into_iter()
                .filter(|p| p.factor().is_some())
                .chain(sums)
                .collect()
        };
        let mut corrected = BTreeMap::new();
        for v in replay {
            let a = corrected.get(&v.a).unwrap_or(&v.a);
            let b = corrected.get(&v.b).unwrap_or(&v.b);
            let ins = match v.op {
                FOp::Add => "fadd",
                FOp::Sub | FOp::SubR => "fsub",
                FOp::Mul => "fmul",
                _ => unreachable!(),
            };
            let fix = format!("{}fix", v.me);
            let _ = writeln!(lx.body, "  {fix}r = {ins} double {a}, {b}");
            let (bounds, raw) = if !dependent && v.op == FOp::Mul {
                (Some((2, false)), (false, false))
            } else {
                (v.bounds, v.raw_f32)
            };
            let val = lx.directed_result(&fix, v.op, a, b, bounds, precision, raw);
            corrected.insert(format!("{}r", v.me), val);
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
    fn factor(&self) -> Option<&str> {
        match (self.op, self.raw_f32) {
            (FOp::Mul, (true, false)) => Some(&self.b),
            (FOp::Mul, (false, true)) => Some(&self.a),
            _ => None,
        }
    }

    // If r-a == b and r-b == a, add_slow's TwoSum computes bb == b
    // and both terms in its residual vanish. This also works for
    // incoming f64 values with no grid bound. For subtraction use
    // -b in place of b. Ordered equality rejects nonfinite operands
    // (at least one inverse would be inf-inf or NaN) and finite
    // overflow. Zero residuals need no correction for ceil or chop.
    // Keep the actual nearest sum with its sign preserved.
    fn exact(lx: &mut Lx, sums: &[&Self]) -> String {
        // Group adjacent checks by operation. The sums themselves stay
        // in guest order. Reducing two independent lanes as we go avoids
        // transposes and packing individual i1 flags into a wider mask.
        let add = |sum: &Self| sum.op == FOp::Add;
        let paired = sums.len() >= 4
            && sums.len().is_multiple_of(2)
            && sums.chunks_exact(2).all(|p| add(p[0]) == add(p[1]));
        let (width, ty, mask, initial) = if paired {
            (2, "<2 x double>", "<2 x i1>", "<i1 true, i1 true>")
        } else {
            (1, "double", "i1", "true")
        };
        let mut exact = initial.to_owned();
        for chunk in sums.chunks(width) {
            let me = &chunk[0].me;
            let mut lanes = |name: &str, value: fn(&Self) -> String| {
                let first = value(chunk[0]);
                if !paired {
                    return first;
                }
                let second = value(chunk[1]);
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
            let (inv, pair) = if add(chunk[0]) {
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
