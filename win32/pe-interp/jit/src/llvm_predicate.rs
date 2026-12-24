use super::*;

/// Bits definitely one and definitely zero. All other bits (including
/// incoming flags and the TOP field of FNSTSW) are unconstrained.
#[derive(Clone, Copy, Default, PartialEq)]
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

pub(super) fn conversion(op: &Op) -> bool {
    matches!(
        op,
        Op::X87(X87::St0I16 | X87::St0I32 | X87::St0I64Lo | X87::St0I64Hi | X87::Un(FUn::Round))
    )
}

/// Arithmetic assumes nearest at ABI boundaries. Conversions must honor
/// the actual incoming RC, including when a saved word is restored.
pub(super) fn rounding(r: &Region) -> HashMap<(usize, usize), Option<u32>> {
    let mut modes = HashMap::new();
    if !r.blocks.iter().flat_map(|b| &b.ops).any(|op| {
        matches!(
            op,
            Op::StoreState(S_FCW, _)
                | Op::FpuImage(
                    FpuImage::Ldenv(_) | FpuImage::Rstor(_) | FpuImage::FxRstor,
                    _
                )
        )
    }) {
        return modes;
    }
    propagate(r, false, &mut modes);
    if r.blocks.iter().flat_map(|b| &b.ops).any(conversion) {
        propagate(r, true, &mut modes);
    }
    modes
}

fn propagate(r: &Region, conversions: bool, modes: &mut HashMap<(usize, usize), Option<u32>>) {
    const RC: u32 = 0xc00;
    let nearest = Bits(0, RC);
    let entry = if conversions {
        Bits::default()
    } else {
        nearest
    };
    let mut incoming = vec![None; r.blocks.len()];
    let mut work = vec![0];
    incoming[0] = Some(entry);
    while let Some(i) = work.pop() {
        let mut cw = incoming[i].unwrap();
        let ops = &r.blocks[i].ops;
        let mut values: Vec<Bits> = Vec::with_capacity(ops.len());
        // Remember saved words while no overlapping write is possible.
        // Offsets are guest u32s and can wrap in either direction.
        let mut words: HashMap<(u32, u32), Bits> = HashMap::new();
        let address = |v| match ops[v as usize] {
            Op::Const(a) => Some((u32::MAX, a)),
            _ => ranges::displacement(ops, v).map(|(k, d)| (k, d as u32)),
        };
        for (v, op) in ops.iter().enumerate() {
            let rc = ((cw.0 | cw.1) & RC == RC).then_some(cw.0 & RC);
            if conversion(op) == conversions && (conversions || rc != Some(0)) {
                modes.insert((i, v), rc);
            }
            let mut result = Bits::default();
            match *op {
                Op::Const(n) => result = Bits::exact(n),
                Op::Bin(bin, a, b) => result = values[a as usize].binary(bin, values[b as usize]),
                Op::LoadState(S_FCW) => result = cw,
                Op::StoreState(S_FCW, x) => {
                    let Bits(a, b) = values[x as usize];
                    cw = Bits(a & RC, b & RC);
                }
                Op::Load {
                    addr, size: 2 | 4, ..
                } => {
                    if let Some(bits) = address(addr).and_then(|p| words.get(&p)) {
                        result = *bits;
                    }
                }
                Op::Store { addr, val, size } => {
                    if let Some((k, d)) = address(addr) {
                        words.retain(|&(b, o), _| {
                            b == k && o.wrapping_sub(d) >= size as u32 && d.wrapping_sub(o) >= 2
                        });
                        if size >= 2 {
                            let Bits(a, b) = values[val as usize];
                            words.insert((k, d), Bits(a & 0xffff, b & 0xffff));
                        }
                    } else {
                        words.clear();
                    }
                }
                Op::FpuImage(k, _) => {
                    words.clear();
                    match k {
                        FpuImage::Save(_) => cw = nearest,
                        FpuImage::Ldenv(_) | FpuImage::Rstor(_) | FpuImage::FxRstor => {
                            cw = Bits::default()
                        }
                        _ => {}
                    }
                }
                Op::Store64(..)
                | Op::Store128(..)
                | Op::CmpXchg { .. }
                | Op::CmpXchg8 { .. }
                | Op::X87(X87::StoreF64(_))
                | Op::DivError { .. } => words.clear(),
                _ if op.is_helper() => words.clear(),
                _ => {}
            }
            values.push(result);
            let (to, next) = match op {
                Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => (e.to, cw),
                Op::Call(c) if c.cont.is_some() => (c.cont.unwrap(), entry),
                _ => continue,
            };
            let old = &mut incoming[to as usize];
            let joined = old.map_or(next, |b| Bits(b.0 & next.0, b.1 & next.1));
            if *old != Some(joined) {
                *old = Some(joined);
                work.push(to as usize);
            }
        }
    }
}
