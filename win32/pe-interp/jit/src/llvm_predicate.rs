//! Recover a direct floating predicate from an x87 comparison followed by
//! status-word and flag operations. Evaluate outgoing flags from the same
//! predicate when fully known. Preserve observable AX and x87 status.

use super::*;

/// Bits definitely one and definitely zero. All other bits (including
/// incoming flags and the TOP field of FNSTSW) are unconstrained.
#[derive(Clone, Copy, Default)]
struct Bits(u32, u32);

impl Bits {
    fn exact(x: u32) -> Self {
        Self(x, !x)
    }
    fn value(self) -> Option<u32> {
        (self.0 == !self.1).then_some(self.0)
    }
    fn condition(self) -> Option<bool> {
        (self.0 != 0 || self.1 == u32::MAX).then_some(self.0 != 0)
    }
    fn binary(self, op: Bin, b: Self) -> Self {
        match op {
            Bin::And => Self(self.0 & b.0, self.1 | b.1),
            Bin::Or => Self(self.0 | b.0, self.1 & b.1),
            Bin::Xor => Self(self.0 & b.1 | self.1 & b.0, self.0 & b.0 | self.1 & b.1),
            Bin::Shl | Bin::ShrU if b.value().is_some() && b.0 < 32 => {
                if op == Bin::Shl {
                    Self(self.0 << b.0, !(!self.1 << b.0))
                } else {
                    Self(self.0 >> b.0, !(!self.1 >> b.0))
                }
            }
            Bin::Eq | Bin::Ne if self.value().is_some() && b.value().is_some() => {
                Self::exact(((self.0 == b.0) == (op == Bin::Eq)) as u32)
            }
            _ => Self::default(),
        }
    }
}

/// Evaluate the straight-line suffix for one of the four possible results.
/// A state load may depend on the comparison only via an explicit FCC store.
fn outcome(ops: &[Op], cmp: usize, value: V, status: u32) -> Option<Bits> {
    let mut values = Vec::with_capacity(ops.len() - cmp);
    values.push(Bits::exact(status));
    let mut fcc = Bits::default();
    for op in &ops[cmp + 1..] {
        let get = |v: V| match ops[v as usize] {
            Op::Const(c) => Bits::exact(c),
            _ if v as usize >= cmp => values[v as usize - cmp],
            _ => Bits::default(),
        };
        let result = match *op {
            Op::StoreState(S_FCC, x) => {
                fcc = get(x);
                Bits::default()
            }
            Op::LoadState(S_FCC) => fcc,
            Op::Bin(op, x, y) => get(x).binary(op, get(y)),
            Op::Eqz(x) => get(x).binary(Bin::Eq, Bits::exact(0)),
            Op::Popcnt(x) => Bits::exact(get(x).value()?.count_ones()),
            Op::Param(_) | Op::Const(_) | Op::LoadState(_) | Op::X87(X87::Pop) => Bits::default(),
            _ => return None,
        };
        values.push(result);
    }
    values.get((value as usize).checked_sub(cmp)?).copied()
}

fn comparison(ops: &[Op]) -> Option<(usize, [u32; 4])> {
    let cmp = (ops.len().saturating_sub(128)..ops.len())
        .rev()
        .find(|&i| matches!(ops[i], Op::X87(X87::Com(_) | X87::Comi(_))))?;
    Some((
        cmp,
        match ops[cmp] {
            Op::X87(X87::Com(_)) => [0x100, 0x4000, 0x4500, 0],
            _ => [1, 64, 69, 0],
        },
    ))
}

impl Lx<'_> {
    /// TEST AH after FNSTSW can leave parity and zero flags live on a
    /// return edge. Reuse the direct comparison bits instead of rebuilding
    /// them from the packed status. Require a constant update for every
    /// outcome, including unordered, and keep the incoming flags mask.
    pub(super) fn flag_update(&mut self, end: usize, kept: V, update: V) -> Option<String> {
        let ops = &self.r.blocks[self.bi].ops[..end];
        let Op::Bin(Bin::And, old, _) = ops[kept as usize] else {
            return None;
        };
        if !matches!(ops[old as usize], Op::Param(P_FLAGS)) {
            return None;
        }
        let (cmp, codes) = comparison(ops)?;
        if !ops[cmp..].iter().any(|op| matches!(op, Op::Popcnt(_))) {
            return None;
        }
        let [lt, eq, un, gt] = codes.map(|code| outcome(ops, cmp, update, code)?.value());
        let gt = gt?;
        let cases = [("un", un?), ("eq", eq?), ("lt", lt?)];
        if cases.iter().all(|&(_, n)| n != gt) {
            return None;
        }
        let mut value = (gt as i32).to_string();
        for (suffix, n) in cases {
            if n != gt {
                let bit = self.val(cmp as V);
                let next = self.fresh("fflags");
                let _ = writeln!(
                    self.body,
                    "  %{next} = select i1 {bit}{suffix}, i32 {}, i32 {value}",
                    n as i32
                );
                value = format!("%{next}");
            }
        }
        Some(value)
    }

    /// Only called in a fixed block, where the comparison dominates the branch
    /// and its i1 results don't have to cross a slow-window join.
    pub(super) fn predicate(&mut self, end: usize, cond: V) -> Option<String> {
        let ops = &self.r.blocks[self.bi].ops[..end];
        let (cmp, codes) = comparison(ops)?;
        // Greater has no set condition bits. If it succeeds, construct
        // the complementary predicate and invert it once.
        let invert = outcome(ops, cmp, cond, codes[3])?.condition()?;
        let mut result = None;
        for (suffix, code) in ["lt", "eq", "un"].into_iter().zip(codes) {
            if outcome(ops, cmp, cond, code)?.condition()? == invert {
                continue;
            }
            let bit = format!("{}{suffix}", self.val(cmp as V));
            result = Some(match result {
                None => bit,
                Some(old) => {
                    let merged = self.fresh("fcond");
                    let _ = writeln!(self.body, "  %{merged} = or i1 {old}, {bit}");
                    format!("%{merged}")
                }
            });
        }
        let value = result?;
        if !invert {
            return Some(value);
        }
        let inv = self.fresh("fcond");
        let _ = writeln!(self.body, "  %{inv} = xor i1 {value}, true");
        Some(format!("%{inv}"))
    }
}
