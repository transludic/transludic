//! Recover a direct floating predicate from an x87 comparison followed by
//! status-word and flag operations. Preserve the original operations for
//! observable flags, AX and status. LLVM can sink those to the loop exit.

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
fn outcome(ops: &[Op], cmp: usize, cond: V, status: u32) -> Option<bool> {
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
    let result = values.get((cond as usize).checked_sub(cmp)?)?;
    (result.0 != 0 || result.1 == u32::MAX).then_some(result.0 != 0)
}

impl Lx<'_> {
    /// Only called in a fixed block, where the comparison dominates the branch
    /// and its i1 results don't have to cross a slow-window join.
    pub(super) fn predicate(&mut self, end: usize, cond: V) -> Option<String> {
        let ops = &self.r.blocks[self.bi].ops[..end];
        let cmp = (end.saturating_sub(128)..end)
            .rev()
            .find(|&i| matches!(ops[i], Op::X87(X87::Com(_) | X87::Comi(_))))?;
        let codes = match ops[cmp] {
            Op::X87(X87::Com(_)) => [0x100, 0x4000, 0x4500, 0],
            _ => [1, 64, 69, 0],
        };
        // Greater has no set condition bits. If it succeeds, construct
        // the complementary predicate and invert it once.
        let invert = outcome(ops, cmp, cond, codes[3])?;
        let mut result = None;
        for (suffix, code) in ["lt", "eq", "un"].into_iter().zip(codes) {
            if outcome(ops, cmp, cond, code)? == invert {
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
