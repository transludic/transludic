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
            // FSTP ST(i) after FNSTSW can drop another temporary before
            // TEST AH. The stack assignment and pop leave the FCC intact.
            Op::Param(_) | Op::Const(_) | Op::LoadState(_) | Op::X87(X87::Pop | X87::SetSt(_)) => {
                Bits::default()
            }
            _ => return None,
        };
        values.push(result);
    }
    values.get((value as usize).checked_sub(cmp)?).copied()
}

/// Prove that a boolean survives packing into and extracting from flags.
/// Leave all other inputs unconstrained for each of the two values.
pub(super) fn passes_bit(ops: &[Op], cmp: usize, value: V) -> bool {
    cmp <= value as usize
        && [0, 1].into_iter().all(|bit| {
            outcome(&ops[..=value as usize], cmp, value, bit).and_then(Bits::value) == Some(bit)
        })
}
