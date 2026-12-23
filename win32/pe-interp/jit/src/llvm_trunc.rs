//! Recover a truncating i64 conversion from a nearest x87 conversion
//! followed by a sign-dependent correction of its two integer words.
//! Keep the original instructions for every other effect, including
//! stores, flags and stale x87 slots. Only replace the two edge values.

use super::*;

pub(super) struct Trunc {
    pub entry: usize,
    pub sources: [usize; 3],
}

fn ops(r: &Region, i: usize) -> &[Op] {
    &r.blocks[i].ops
}

fn x87(b: &[Op]) -> Vec<(V, X87)> {
    b.iter()
        .enumerate()
        .filter_map(|(i, op)| match op {
            Op::X87(x) => Some((i as V, *x)),
            _ => None,
        })
        .collect()
}

fn binary(b: &[Op], v: V, kind: Bin) -> Option<(V, V)> {
    let Op::Bin(bin, x, y) = b[v as usize] else {
        return None;
    };
    (bin == kind).then_some((x, y))
}

fn branch(b: &[Op], cmp: Bin) -> Option<(V, V, &Edge, &Edge)> {
    let [.., Op::Br(Target::Block(f))] = b else {
        return None;
    };
    let at = b.iter().position(|o| matches!(o, Op::BrIf(..)))?;
    let Op::BrIf(c, Target::Block(t)) = &b[at] else {
        return None;
    };
    // Flag materialization on the fallthrough can follow the comparison.
    if !b[at + 1..b.len() - 1]
        .iter()
        .all(|o| matches!(o, Op::Const(_) | Op::Param(_) | Op::Bin(..)))
    {
        return None;
    }
    let (a, z) = binary(b, *c, cmp)?;
    let (x, y) = binary(b, a, Bin::And)?;
    matches!(b[z as usize], Op::Const(0)).then_some((x, y, t, f))
}

fn adjustment(b: &[Op], k: V, kind: Bin) -> Option<(V, V)> {
    let (input, amount) = binary(b, k, kind)?;
    // SBB low, 0 subtracts 0 + CF.
    if kind == Bin::Sub {
        let (z, cf) = binary(b, amount, Bin::Add)?;
        matches!(b[z as usize], Op::Const(0)).then_some((input, cf))
    } else {
        Some((input, amount))
    }
}

fn high_load(b: &[Op], v: V, high: i32) -> bool {
    matches!(b[v as usize], Op::Load {size: 4, addr, ..}
        if ranges::displacement(b, addr) == Some((6, high)))
}

fn correction(b: &[Op], edge: &Edge, high: i32, kind: Bin) -> Option<()> {
    let &[(res, X87::St0F32), (_, X87::Pop)] = x87(b).as_slice() else {
        return None;
    };
    let (lo, cf) = adjustment(b, edge.args[0], kind)?;
    let (hi, next) = adjustment(b, edge.args[2], kind)?;
    if !matches!(b[lo as usize], Op::Param(0)) || !high_load(b, hi, high) {
        return None;
    }

    // Adding INT_MAX to the bits of the (optionally negated) residual
    // carries exactly for bits > 0x80000000, excluding negative zero.
    (0..cf).find_map(|v| {
        let (sum, value) = binary(b, v, Bin::LtU)?;
        let (x, bias) = binary(b, sum, Bin::Add)?;
        let signed = if kind == Bin::Sub {
            x == res
        } else {
            let (a, mask) = binary(b, x, Bin::Xor)?;
            a == res && matches!(b[mask as usize], Op::Const(0x8000_0000))
        };
        (signed
            && x == value
            && matches!(b[bias as usize], Op::Const(0x7fff_ffff))
            && predicate::passes_bit(b, v as usize, cf))
        .then_some(())
    })?;

    // The second ADC/SBB receives the carry out of the first. Check
    // the actual SSA values used by both comparisons and by the edge.
    (0..next).find_map(|v| {
        // SBB by zero compares the old low word directly with CF.
        if kind == Bin::Sub {
            return (binary(b, v, Bin::LtU)? == (lo, cf)
                && predicate::passes_bit(b, v as usize, next))
            .then_some(());
        }
        let (lt, more) = binary(b, v, Bin::Or)?;
        let (x, y) = binary(b, lt, Bin::LtU)?;
        let (eq, c) = binary(b, more, Bin::And)?;
        (x == edge.args[0]
            && y == lo
            && c == cf
            && binary(b, eq, Bin::Eq)? == (x, y)
            && predicate::passes_bit(b, v as usize, next))
        .then_some(())
    })?;
    Some(())
}

/// Only the serial private aligned leaf, under the fixed nearest guard.
/// The x87 input is still live at entry. NaNs and out-of-range inputs
/// give integer indefinite under either conversion, and the split zero
/// test skips the correction both for it and for zero. The finite gap
/// below 2^63 exceeds 1, so nearest cannot overflow a truncatable input.
///
/// Otherwise |x| >= 1/2 and the nearest integer is exactly representable
/// in f64. The subtraction is exact by Sterbenz. A nonzero residual has
/// magnitude >= 2^-54, so its sign and nonzero status survive f32. A
/// residual opposite in sign to x requires moving the integer one unit
/// towards zero, including at a tie. This is exactly CVTTSD2SI.
pub(super) fn plan(r: &Region, entry: usize) -> Option<Trunc> {
    let head = ops(r, entry);
    let &[
        (_, X87::PushSt(0)),
        (sign, X87::St0F32),
        (low, X87::St0I64Lo),
        (upper, X87::St0I64Hi),
        (_, X87::Pop),
        (_, X87::PushI64(l, h)),
    ] = x87(head).as_slice()
    else {
        return None;
    };
    let (a, b, check, sub) = branch(head, Bin::Eq)?;
    if (l, h, a, b) != (low, upper, low, low)
        || [check, sub]
            .iter()
            .any(|e| e.args[0] != low || e.args[2] != sign)
    {
        return None;
    }
    // The Aligned proof keeps ESP equal to this base on every edge.
    let (write, high) = head.iter().enumerate().find_map(|(i, op)| {
        let Op::Store { size: 4, addr, val } = *op else {
            return None;
        };
        let (base, offset) = ranges::base_offset(head, addr);
        (base == check.args[6] && val == upper).then_some((i, offset))
    })?;
    for (i, block) in r.blocks.iter().enumerate() {
        for (j, op) in block.ops.iter().enumerate() {
            match *op {
                Op::Store { .. } if i == entry && j <= write => {}
                Op::Store { size: 4, addr, .. } if i != entry => {
                    let (6, d) = ranges::displacement(&block.ops, addr)? else {
                        return None;
                    };
                    // Use guest-width subtraction even when either word wraps.
                    if d.wrapping_sub(high).unsigned_abs() < 4 {
                        return None;
                    }
                }
                Op::Const(_)
                | Op::Param(_)
                | Op::Bin(..)
                | Op::Eqz(_)
                | Op::Popcnt(_)
                | Op::Load { .. }
                | Op::X87(_)
                | Op::BrIf(..)
                | Op::Br(_) => {}
                _ => return None,
            }
        }
    }
    let test = ops(r, check.to as usize);
    let (hi, mask, nonzero, zero) = branch(test, Bin::Ne)?;
    if !x87(test).is_empty()
        || !high_load(test, hi, high)
        || !matches!(test[mask as usize], Op::Const(0x7fff_ffff))
        || nonzero.to != sub.to
        || [nonzero, zero]
            .iter()
            .any(|e| !matches!(test[e.args[0] as usize], Op::Param(0)) || e.args[2] != hi)
    {
        return None;
    }

    // On the high-word path its sign is also the input's sign.
    let diff = ops(r, sub.to as usize);
    let (x, y, pos, neg) = branch(diff, Bin::GeS)?;
    if !matches!(
        x87(diff).as_slice(),
        [(_, X87::Arith(FOp::Sub, 1, FSrc::St(0))), (_, X87::Pop)]
    ) || x != y
        || !matches!(diff[x as usize], Op::Param(2))
        || [pos, neg]
            .iter()
            .any(|e| !matches!(diff[e.args[0] as usize], Op::Param(0)))
    {
        return None;
    }

    let sources = [zero, pos, neg].map(|e| e.to as usize);
    for (i, kind) in sources
        .into_iter()
        .zip([None, Some(Bin::Sub), Some(Bin::Add)])
    {
        let b = ops(r, i);
        let [.., Op::Br(Target::Block(end))] = b else {
            return None;
        };
        let ret = ops(r, end.to as usize);
        if !matches!(ret.last(), Some(Op::Br(Target::Out(x))) if x.kind == EXIT_RET)
            || b.iter().chain(ret).any(|o| matches!(o, Op::BrIf(..)))
        {
            return None;
        }
        if let Some(kind) = kind {
            correction(b, end, high, kind)?;
        } else if !matches!(b[end.args[0] as usize], Op::Param(0))
            || !matches!(b[end.args[2] as usize], Op::Param(2))
        {
            return None;
        }
    }
    Some(Trunc { entry, sources })
}
