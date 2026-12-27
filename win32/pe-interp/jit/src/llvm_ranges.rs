//! Guest addresses are computed modulo 2^32. Share the host pointer only
//! where the guest additions are proved not to cross zero.
use super::*;
use std::collections::{BTreeMap, HashSet};

/// Peel constant displacements in the same wrapping arithmetic as the guest.
/// Handles constants on either side of `Add` and on the right of `Sub`.
pub(super) fn base_offset(ops: &[Op], mut v: V) -> (V, i32) {
    let mut offset = 0i32;
    loop {
        match ops[v as usize] {
            Op::Bin(Bin::Add, a, b) => {
                if let Op::Const(n) = ops[b as usize] {
                    offset = offset.wrapping_add(n as i32);
                    v = a;
                } else if let Op::Const(n) = ops[a as usize] {
                    offset = offset.wrapping_add(n as i32);
                    v = b;
                } else {
                    break;
                }
            }
            Op::Bin(Bin::Sub, a, b) => {
                if let Op::Const(n) = ops[b as usize] {
                    offset = offset.wrapping_sub(n as i32);
                    v = a;
                } else {
                    break;
                }
            }
            _ => break,
        }
    }
    (v, offset)
}

/// A block parameter and an i32 displacement. Ignore dynamic indices
/// and non-affine terms.
pub(super) fn displacement(ops: &[Op], v: V) -> Option<(u32, i32)> {
    let (base, offset) = base_offset(ops, v);
    let Op::Param(k) = ops[base as usize] else {
        return None;
    };
    Some((k, offset))
}

/// The largest constant, of either sign, that Addresses::Flat adds outside
/// the 32-bit sum. The runtime reserves NATIVE_GUARD bytes on both sides of
/// the guest's 4 GiB; 64 of them are for the widest access.
pub(super) const FLAT_MAX: i32 = (64 << 10) - 64;
const _: () = assert!(FLAT_MAX as usize + 64 <= runtime::NATIVE_GUARD);

/// Addresses::Checked: the wrapping and the flat index of one access.
/// Kept `noinline` so the check does not leak range assumptions into LLVM
/// optimizations that are absent under `Addresses::Flat`.
const ADDR_SAME: &str = "define internal void @tcir_addr_same(i64 %wrapping, i64 %flat) noinline {
  %same = icmp eq i64 %wrapping, %flat
  br i1 %same, label %ok, label %differ
differ:
  call void @llvm.trap()
  unreachable
ok:
  ret void
}";

/// What a guest address widens modulo 2^32:
/// `(base + (index << shift) + disp) mod 2^32`, where `shift` is in 0..=3 (scales 1, 2, 4, 8).
/// Canonicalized so:
/// - `base: None, index: None`: pure constant `disp`.
/// - `base: Some(b), index: None`: single value `b` (never `base: None, index: Some((b, 0))`).
/// - `base: None, index: Some((x, s))`: scaled index alone (`s` in 1..=3).
/// - `base: Some(b), index: Some((x, 0))`: `b <= x` (commutative unscaled sum).
/// - `base: Some(b), index: Some((x, s))`: base + scaled index (`s` in 1..=3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct Root {
    pub base: Option<V>,
    pub index: Option<(V, u32)>,
}

impl Root {
    pub(super) fn is_const(self) -> bool {
        self.base.is_none() && self.index.is_none()
    }
}

/// Recognize a scaled term `(x + inner_c) * (1 << s)` modulo 2^32, with `s` in 1..=3.
fn scaled_term(ops: &[Op], v: V) -> Option<((V, u32), i32)> {
    let (v, outer_c) = base_offset(ops, v);
    let (raw_x, shift) = match ops[v as usize] {
        Op::Bin(Bin::Shl, x, n) => match ops[n as usize] {
            Op::Const(s @ 1..=3) => (x, s),
            _ => return None,
        },
        Op::Bin(Bin::Mul, a, b) => match (&ops[a as usize], &ops[b as usize]) {
            (_, Op::Const(2)) => (a, 1),
            (_, Op::Const(4)) => (a, 2),
            (_, Op::Const(8)) => (a, 3),
            (Op::Const(2), _) => (b, 1),
            (Op::Const(4), _) => (b, 2),
            (Op::Const(8), _) => (b, 3),
            _ => return None,
        },
        Op::Bin(Bin::Add, a, b) if a == b => (a, 1),
        _ => return None,
    };
    let (x, inner_c) = base_offset(ops, raw_x);
    if matches!(ops[x as usize], Op::Const(_)) {
        return None;
    }
    let disp = outer_c.wrapping_add(inner_c.wrapping_shl(shift));
    Some(((x, shift), disp))
}

/// A guest address as a canonical root and a constant displacement, modulo 2^32.
/// Normalizes constants on either side of `Add`, constant subtractions, index alone,
/// scales 1/2/4/8, and constants under either operand of the outermost sum.
pub(super) fn root_offset(ops: &[Op], addr: V) -> (Root, i32) {
    let (v, c) = base_offset(ops, addr);
    if let Op::Const(n) = ops[v as usize] {
        return (
            Root {
                base: None,
                index: None,
            },
            c.wrapping_add(n as i32),
        );
    }
    if let Some((index, sc)) = scaled_term(ops, v) {
        return (
            Root {
                base: None,
                index: Some(index),
            },
            c.wrapping_add(sc),
        );
    }
    let Op::Bin(Bin::Add, l, r) = ops[v as usize] else {
        return (
            Root {
                base: Some(v),
                index: None,
            },
            c,
        );
    };
    let ((l, cl), (r, cr)) = (base_offset(ops, l), base_offset(ops, r));
    let c = c.wrapping_add(cl).wrapping_add(cr);
    if let Op::Const(n) = ops[l as usize] {
        let (root, rc) = root_offset(ops, r);
        return (root, c.wrapping_add(n as i32).wrapping_add(rc));
    }
    if let Op::Const(n) = ops[r as usize] {
        let (root, lc) = root_offset(ops, l);
        return (root, c.wrapping_add(n as i32).wrapping_add(lc));
    }
    match (scaled_term(ops, l), scaled_term(ops, r)) {
        (Some((index, sc)), None) => (
            Root {
                base: Some(r),
                index: Some(index),
            },
            c.wrapping_add(sc),
        ),
        (None, Some((index, sc))) => (
            Root {
                base: Some(l),
                index: Some(index),
            },
            c.wrapping_add(sc),
        ),
        (Some(_), Some((index, sc))) => (
            Root {
                base: Some(l),
                index: Some(index),
            },
            c.wrapping_add(sc),
        ),
        (None, None) => {
            if l == r {
                (
                    Root {
                        base: None,
                        index: Some((l, 1)),
                    },
                    c,
                )
            } else {
                let (lo, hi) = if l <= r { (l, r) } else { (r, l) };
                (
                    Root {
                        base: Some(lo),
                        index: Some((hi, 0)),
                    },
                    c,
                )
            }
        }
    }
}

/// Sound inclusive unsigned `[lo, hi]` range of a block-local 32-bit SSA value,
/// derived from constants, unsigned narrow loads, masks, right shifts, and non-wrapping ops.
pub(super) fn local_u32_range(ops: &[Op], v: V) -> (u32, u32) {
    fn go(ops: &[Op], v: V, depth: u32) -> (u32, u32) {
        if depth == 0 {
            return (0, u32::MAX);
        }
        let d = depth - 1;
        match ops[v as usize] {
            Op::Const(c) => (c, c),
            Op::Load {
                size: 1,
                signed: false,
                ..
            } => (0, 0xff),
            Op::Load {
                size: 2,
                signed: false,
                ..
            } => (0, 0xffff),
            Op::Eqz(_)
            | Op::Bin(
                Bin::Eq
                | Bin::Ne
                | Bin::LtU
                | Bin::LtS
                | Bin::LeU
                | Bin::LeS
                | Bin::GtU
                | Bin::GtS
                | Bin::GeU
                | Bin::GeS
                | Bin::FEq
                | Bin::FLt
                | Bin::FLe
                | Bin::FUno,
                ..,
            ) => (0, 1),
            Op::Popcnt(_) => (0, 32),
            Op::Bin(Bin::And, a, b) => {
                let (_, ha) = go(ops, a, d);
                let (_, hb) = go(ops, b, d);
                (0, ha.min(hb))
            }
            Op::Bin(Bin::ShrU, a, b) => {
                if let Op::Const(k @ 0..=31) = ops[b as usize] {
                    let (la, ha) = go(ops, a, d);
                    (la >> k, ha >> k)
                } else {
                    (0, u32::MAX)
                }
            }
            Op::Bin(Bin::Or, a, b) => {
                let (la, ha) = go(ops, a, d);
                let (lb, hb) = go(ops, b, d);
                let m = ha | hb;
                let hi = if m == 0 {
                    0
                } else {
                    u32::MAX >> m.leading_zeros()
                };
                (la.max(lb), hi)
            }
            Op::Bin(Bin::Add, a, b) => {
                let (la, ha) = go(ops, a, d);
                let (lb, hb) = go(ops, b, d);
                if u64::from(ha) + u64::from(hb) <= u64::from(u32::MAX) {
                    (la + lb, ha + hb)
                } else {
                    (0, u32::MAX)
                }
            }
            Op::Bin(Bin::Sub, a, b) => {
                let (la, ha) = go(ops, a, d);
                let (lb, hb) = go(ops, b, d);
                if la >= hb {
                    (la - hb, ha - lb)
                } else {
                    (0, u32::MAX)
                }
            }
            Op::Bin(Bin::Shl, a, b) => {
                if let Op::Const(k @ 0..=31) = ops[b as usize] {
                    let (la, ha) = go(ops, a, d);
                    if (u64::from(ha) << k) <= u64::from(u32::MAX) {
                        (la << k, ha << k)
                    } else {
                        (0, u32::MAX)
                    }
                } else {
                    (0, u32::MAX)
                }
            }
            Op::Select(_, a, b) => {
                let (la, ha) = go(ops, a, d);
                let (lb, hb) = go(ops, b, d);
                (la.min(lb), ha.max(hb))
            }
            _ => (0, u32::MAX),
        }
    }
    go(ops, v, 12)
}

/// `guest-fold` (`Addresses::Folded`, `TC_FOLD_LOW=1`): mask that folds every
/// 32-bit guest effective address into `[0, 512 MiB)` (matches `runtime::memory::FOLD_MASK`
/// when `feature = "guest-fold"` is enabled, hardcoded here because `theseus-jit` and `tc`
/// compile without `guest-fold`).
pub(super) const FOLD_MASK: u32 = 0x1fff_ffff;

/// Whether `((x << shift) + disp)` is proved not to wrap (or cross a 512 MiB
/// fold boundary under `Addresses::Folded`) using block-local unsigned bounds on `x`.
/// Returns the effective base displacement (masked under `Folded`) when proved safe.
fn bounded_const_disp(
    ops: &[Op],
    x: V,
    shift: u32,
    disp: i32,
    addresses: Addresses,
) -> Option<u32> {
    let (_, hi) = local_u32_range(ops, x);
    let scaled_hi = u64::from(hi) << shift;
    let (disp_u, max_u) = if addresses.is_folded() {
        ((disp as u32) & FOLD_MASK, FOLD_MASK)
    } else {
        (disp as u32, u32::MAX)
    };
    u64::from(disp_u)
        .checked_add(scaled_hi)
        .is_some_and(|m| m <= u64::from(max_u))
        .then_some(disp_u)
}

/// Extension kind for a proved loop index interval.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum IdxExt {
    /// Index proved in `[0, u32::MAX]`: widen with `zext i32 -> i64`.
    Zext,
    /// Index proved in `[i32::MIN, i32::MAX]` with negative lower bound: widen with `sext i32 -> i64`.
    Sext,
}

#[derive(Clone, Copy, Debug)]
struct IvBound {
    ext: IdxExt,
    lo: i128,
    hi: i128,
}

/// Guarded preheader base promotion for one natural loop.
pub(super) struct GuardedLoop {
    head: B,
    /// `(base_param_k, b_lo, b_hi)` inclusive allowed u32 range for each invariant base.
    bases: Vec<(u32, u32, u32)>,
}

/// Generalized loop base & host-pointer extrema plan (superseding ad-hoc loop bounds
/// while keeping `ByteBases` for descending byte-lookup loops):
/// - `const_accesses`: statically proved wrap-free `0 <= B_const + idx * scale` and
///   `B_const + idx * scale + width - 1 <= u32::MAX` (zero guard, zero versioning).
/// - `guards` + `guarded_accesses`: one preheader range guard per invariant base register `B`
///   branching to exact i32 addressing (`enter_mid` / `_resume`) on failure before effects.
/// - `dom_u32`: dominating unsigned comparison bounds `(bi, param_k) -> (lo, hi)`.
#[derive(Default)]
pub(super) struct LoopBases {
    const_accesses: HashMap<(usize, V), (u32, u32, IdxExt, u64)>,
    /// Inclusive `[min_ea, max_ea]` byte start addresses for each `const_accesses` entry.
    const_extrema: HashMap<(usize, V), (u64, u64)>,
    guards: HashMap<(usize, B), GuardedLoop>,
    guarded_accesses: HashMap<(usize, V), (B, u32, Option<(u32, u32, IdxExt)>, i32)>,
    dom_u32: HashMap<(usize, u32), (u32, u32)>,
    /// Per-block bitmask of GPR params used with `IdxExt::Zext` in proved accesses.
    pub zext_indices: Vec<u8>,
}

fn flip_cmp(c: Bin) -> Bin {
    match c {
        Bin::Eq => Bin::Ne,
        Bin::Ne => Bin::Eq,
        Bin::LtU => Bin::GeU,
        Bin::LeU => Bin::GtU,
        Bin::GtU => Bin::LeU,
        Bin::GeU => Bin::LtU,
        Bin::LtS => Bin::GeS,
        Bin::LeS => Bin::GtS,
        Bin::GtS => Bin::LeS,
        Bin::GeS => Bin::LtS,
        _ => unreachable!(),
    }
}

fn swap_cmp(c: Bin) -> Bin {
    match c {
        Bin::Eq => Bin::Eq,
        Bin::Ne => Bin::Ne,
        Bin::LtU => Bin::GtU,
        Bin::LeU => Bin::GeU,
        Bin::GtU => Bin::LtU,
        Bin::GeU => Bin::LeU,
        Bin::LtS => Bin::GtS,
        Bin::LeS => Bin::GeS,
        Bin::GtS => Bin::LtS,
        Bin::GeS => Bin::LeS,
        _ => unreachable!(),
    }
}

/// Decode `cond != 0` into `(cmp, lhs, const_rhs)`.
fn decode_cmp(ops: &[Op], cond: V) -> Option<(Bin, V, u32)> {
    match ops[cond as usize] {
        Op::Eqz(x) => match decode_cmp(ops, x) {
            Some((c, lhs, rhs)) => Some((flip_cmp(c), lhs, rhs)),
            None => Some((Bin::Eq, x, 0)),
        },
        Op::Bin(
            c @ (Bin::Eq
            | Bin::Ne
            | Bin::LtU
            | Bin::LeU
            | Bin::GtU
            | Bin::GeU
            | Bin::LtS
            | Bin::LeS
            | Bin::GtS
            | Bin::GeS),
            a,
            b,
        ) => {
            if let Op::Const(rhs) = ops[b as usize] {
                if rhs == 0 && matches!(c, Bin::Eq | Bin::Ne) {
                    if let Some((ic, lhs, irhs)) = decode_cmp(ops, a) {
                        return Some((if c == Bin::Eq { flip_cmp(ic) } else { ic }, lhs, irhs));
                    }
                }
                Some((c, a, rhs))
            } else if let Op::Const(lhs) = ops[a as usize] {
                if lhs == 0 && matches!(c, Bin::Eq | Bin::Ne) {
                    if let Some((ic, inner_lhs, irhs)) = decode_cmp(ops, b) {
                        return Some((
                            if c == Bin::Eq { flip_cmp(ic) } else { ic },
                            inner_lhs,
                            irhs,
                        ));
                    }
                }
                Some((swap_cmp(c), b, lhs))
            } else {
                None
            }
        }
        _ => None,
    }
}

/// All memory accesses `(addr_v, width_bytes)` in a block, including wide accesses.
fn all_memory(op: &Op) -> Option<(V, u32)> {
    match *op {
        Op::Load64(a) | Op::Store64(a, _) => Some((a, 8)),
        Op::Load128(a) | Op::Store128(a, _) => Some((a, 16)),
        _ => memory(op),
    }
}

/// Whether a block contains an operation that kills loop address proofs
/// (calls, fallbacks, helpers, reentry, replacement memory, or polled backedges).
fn kills_loop_proof(b: &Block) -> bool {
    b.ops.iter().any(|op| match op {
        Op::Call(_)
        | Op::Fallback { .. }
        | Op::Ext { .. }
        | Op::DivError { .. }
        | Op::Dos { .. }
        | Op::RepStr { .. }
        | Op::Swap { .. }
        | Op::Locked { .. }
        | Op::CmpXchg { .. }
        | Op::CmpXchg8 { .. }
        | Op::Spin(true)
        | Op::FpuImage(..) => true,
        Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => e.poll.is_some(),
        _ => false,
    })
}

/// Find the natural loop blocks for backedge `(latch -> head)` inside `head..=latch`.
/// Returns `None` if any block outside `head..=latch` is reached on the reverse walk.
fn natural_loop(r: &Region, head: usize, latch: usize) -> Option<Vec<usize>> {
    let mut preds = vec![Vec::new(); r.blocks.len()];
    for (bi, b) in r.blocks.iter().enumerate() {
        for op in &b.ops {
            if let Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) = op {
                preds[e.to as usize].push(bi);
            }
        }
    }
    let mut in_loop = vec![false; r.blocks.len()];
    in_loop[head] = true;
    let mut work = Vec::new();
    if !in_loop[latch] {
        in_loop[latch] = true;
        work.push(latch);
    }
    while let Some(b) = work.pop() {
        for &p in &preds[b] {
            if p < head || p > latch {
                return None;
            }
            if !in_loop[p] {
                in_loop[p] = true;
                work.push(p);
            }
        }
    }
    Some((head..=latch).filter(|&b| in_loop[b]).collect())
}

/// Prove an inclusive `[lo, hi]` interval for a constant-step induction variable `ki`
/// given its constant initial value `init`, non-zero step `step`, and a latch condition
/// `(cmp, tested_is_next, lim)` that continues the loop when true.
/// Checks both all accessed iterations AND the latch update itself in `i128` so
/// neither the index nor the latch increment can wrap silently.
fn prove_latch_iv(
    init: u32,
    step: i32,
    cmp: Bin,
    tested_is_next: bool,
    lim: u32,
) -> Option<IvBound> {
    let step_i = i128::from(step);
    let init_u = i128::from(init);
    let lim_u = i128::from(lim);
    let init_s = i128::from(init as i32);
    let lim_s = i128::from(lim as i32);
    let umax = i128::from(u32::MAX);
    let imin = i128::from(i32::MIN);
    let imax = i128::from(i32::MAX);
    if step_i == 0 {
        return None;
    }
    match cmp {
        Bin::Ne => {
            if !tested_is_next {
                // `cmp I, lim; jne head` with `I_next = I + step`: stops when I == lim (after accessing lim).
                if step_i > 0 {
                    if lim_u >= init_u && (lim_u - init_u) % step_i == 0 && lim_u + step_i <= umax {
                        return Some(IvBound {
                            ext: IdxExt::Zext,
                            lo: init_u,
                            hi: lim_u,
                        });
                    }
                    if lim_s >= init_s && (lim_s - init_s) % step_i == 0 && lim_s + step_i <= imax {
                        return Some(IvBound {
                            ext: if init_s >= 0 {
                                IdxExt::Zext
                            } else {
                                IdxExt::Sext
                            },
                            lo: init_s,
                            hi: lim_s,
                        });
                    }
                } else {
                    let abs = -step_i;
                    if init_u >= lim_u && (init_u - lim_u) % abs == 0 && lim_u + step_i >= 0 {
                        return Some(IvBound {
                            ext: IdxExt::Zext,
                            lo: lim_u,
                            hi: init_u,
                        });
                    }
                    if init_s >= lim_s && (init_s - lim_s) % abs == 0 && lim_s + step_i >= imin {
                        return Some(IvBound {
                            ext: if lim_s >= 0 {
                                IdxExt::Zext
                            } else {
                                IdxExt::Sext
                            },
                            lo: lim_s,
                            hi: init_s,
                        });
                    }
                }
                return None;
            }
            // `I_next != lim` (e.g., `inc i; cmp i, 9; jne head` or `dec ecx; jnz head`).
            if step_i > 0 {
                if lim_u > init_u && (lim_u - init_u) % step_i == 0 {
                    return Some(IvBound {
                        ext: IdxExt::Zext,
                        lo: init_u,
                        hi: lim_u - step_i,
                    });
                }
                if lim_s > init_s && (lim_s - init_s) % step_i == 0 {
                    return Some(IvBound {
                        ext: if init_s >= 0 {
                            IdxExt::Zext
                        } else {
                            IdxExt::Sext
                        },
                        lo: init_s,
                        hi: lim_s - step_i,
                    });
                }
            } else {
                let abs = -step_i;
                if init_u > lim_u && (init_u - lim_u) % abs == 0 {
                    return Some(IvBound {
                        ext: IdxExt::Zext,
                        lo: lim_u - step_i,
                        hi: init_u,
                    });
                }
                if init_s > lim_s && (init_s - lim_s) % abs == 0 {
                    let lo = lim_s - step_i;
                    return Some(IvBound {
                        ext: if lo >= 0 { IdxExt::Zext } else { IdxExt::Sext },
                        lo,
                        hi: init_s,
                    });
                }
            }
            None
        }
        Bin::LtU | Bin::LeU if step_i > 0 => {
            let bound = if cmp == Bin::LtU { lim_u - 1 } else { lim_u };
            if bound < 0 {
                return None;
            }
            let hi = if tested_is_next {
                init_u.max(bound)
            } else {
                init_u.max(bound + step_i)
            };
            // Check latch update cannot wrap u32 on the final iteration.
            if hi <= umax && hi + step_i <= umax {
                Some(IvBound {
                    ext: IdxExt::Zext,
                    lo: init_u,
                    hi,
                })
            } else {
                None
            }
        }
        Bin::GtU | Bin::GeU if step_i < 0 => {
            let bound = if cmp == Bin::GtU { lim_u + 1 } else { lim_u };
            if bound > umax {
                return None;
            }
            let lo = if tested_is_next {
                bound
            } else {
                bound + step_i
            };
            // Require init >= lo AND latch update from lo cannot underflow below 0.
            if lo >= 0 && init_u >= lo && lo + step_i >= 0 {
                Some(IvBound {
                    ext: IdxExt::Zext,
                    lo,
                    hi: init_u,
                })
            } else {
                None
            }
        }
        Bin::LtS | Bin::LeS if step_i > 0 => {
            let bound = if cmp == Bin::LtS { lim_s - 1 } else { lim_s };
            if bound < imin {
                return None;
            }
            let hi = if tested_is_next {
                init_s.max(bound)
            } else {
                init_s.max(bound + step_i)
            };
            // Check latch update cannot overflow i32 on the final iteration.
            if hi <= imax && hi + step_i <= imax {
                Some(IvBound {
                    ext: if init_s >= 0 {
                        IdxExt::Zext
                    } else {
                        IdxExt::Sext
                    },
                    lo: init_s,
                    hi,
                })
            } else {
                None
            }
        }
        Bin::GtS | Bin::GeS if step_i < 0 => {
            let bound = if cmp == Bin::GtS { lim_s + 1 } else { lim_s };
            if bound > imax {
                return None;
            }
            let lo = if tested_is_next {
                bound
            } else {
                bound + step_i
            };
            // Require init >= lo AND latch update from lo cannot underflow i32::MIN.
            if lo >= imin && init_s >= lo && lo + step_i >= imin {
                Some(IvBound {
                    ext: if lo >= 0 { IdxExt::Zext } else { IdxExt::Sext },
                    lo,
                    hi: init_s,
                })
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Extract a header-tested bound for `ki` when `head` exits the loop before any memory
/// accesses if the condition fails (e.g., `for (i = init; i < lim; i += step)`).
fn prove_header_iv(
    r: &Region,
    head: usize,
    loop_set: &HashSet<usize>,
    ki: u32,
    init: Option<u32>,
    step: Option<i32>,
) -> Option<IvBound> {
    let ops = &r.blocks[head].ops;
    // Header must not access memory before the exit check.
    if ops.iter().any(|op| all_memory(op).is_some()) {
        return None;
    }
    let [.., Op::BrIf(cond, t_yes), Op::Br(t_no)] = ops.as_slice() else {
        return None;
    };
    let (cmp, lhs, lim) = decode_cmp(ops, *cond)?;
    if !matches!(ops[lhs as usize], Op::Param(k) if k == ki) {
        return None;
    }
    let in_yes = matches!(t_yes, Target::Block(e) if loop_set.contains(&(e.to as usize)));
    let in_no = matches!(t_no, Target::Block(e) if loop_set.contains(&(e.to as usize)));
    let cont_cmp = match (in_yes, in_no) {
        (true, false) => cmp,
        (false, true) => flip_cmp(cmp),
        _ => return None,
    };
    let umax = i128::from(u32::MAX);
    let imin = i128::from(i32::MIN);
    let imax = i128::from(i32::MAX);
    // Unsigned upper bound at header holds even without known init or step!
    match cont_cmp {
        Bin::LtU if lim > 0 => {
            let hi = i128::from(lim - 1);
            let lo = init
                .filter(|&i| {
                    step.is_some_and(|s| s > 0)
                        && i128::from(i) <= hi
                        && hi + i128::from(step.unwrap()) <= umax
                })
                .map_or(0, i128::from);
            return Some(IvBound {
                ext: IdxExt::Zext,
                lo,
                hi,
            });
        }
        Bin::LeU => {
            let hi = i128::from(lim);
            let lo = init
                .filter(|&i| {
                    step.is_some_and(|s| s > 0)
                        && i128::from(i) <= hi
                        && hi + i128::from(step.unwrap()) <= umax
                })
                .map_or(0, i128::from);
            return Some(IvBound {
                ext: IdxExt::Zext,
                lo,
                hi,
            });
        }
        _ => {}
    }
    let (init, step) = (init?, step?);
    let step_i = i128::from(step);
    let init_u = i128::from(init);
    let lim_u = i128::from(lim);
    let init_s = i128::from(init as i32);
    let lim_s = i128::from(lim as i32);
    match cont_cmp {
        Bin::LtS | Bin::LeS if step_i > 0 => {
            let hi = if cont_cmp == Bin::LtS {
                lim_s - 1
            } else {
                lim_s
            };
            if init_s <= hi && hi + step_i <= imax {
                Some(IvBound {
                    ext: if init_s >= 0 {
                        IdxExt::Zext
                    } else {
                        IdxExt::Sext
                    },
                    lo: init_s,
                    hi,
                })
            } else {
                None
            }
        }
        Bin::GtS | Bin::GeS if step_i < 0 => {
            let lo = if cont_cmp == Bin::GtS {
                lim_s + 1
            } else {
                lim_s
            };
            if init_s >= lo && lo + step_i >= imin {
                Some(IvBound {
                    ext: if lo >= 0 { IdxExt::Zext } else { IdxExt::Sext },
                    lo,
                    hi: init_s,
                })
            } else {
                None
            }
        }
        Bin::GtU | Bin::GeU if step_i < 0 => {
            let lo = if cont_cmp == Bin::GtU {
                lim_u + 1
            } else {
                lim_u
            };
            if init_u >= lo && lo + step_i >= 0 {
                Some(IvBound {
                    ext: IdxExt::Zext,
                    lo,
                    hi: init_u,
                })
            } else {
                None
            }
        }
        _ => None,
    }
}

impl LoopBases {
    /// Quick check for `primary_entry`: does `r` (entered at `entry`) contain a small
    /// loop with proved constant-base or guarded invariant-base indexed accesses?
    pub(super) fn has_loop_candidate(r: &Region, entry: usize, addresses: Addresses) -> bool {
        if addresses == Addresses::Wrapping || r.split || r.blocks.len() > 16 {
            return false;
        }
        let entries: HashSet<usize> = [entry].into_iter().collect();
        let plan = Self::analyze(
            r,
            addresses,
            &entries,
            true,
            |pc| r.entries.iter().any(|&(p, _)| p == pc),
            None,
        );
        !plan.guards.is_empty() || !plan.const_accesses.is_empty()
    }

    pub(super) fn analyze(
        r: &Region,
        addresses: Addresses,
        entry_targets: &HashSet<usize>,
        can_guard: bool,
        can_resume_pc: impl Fn(u32) -> bool,
        skip_head: Option<B>,
    ) -> Self {
        let n = r.blocks.len();
        let mut plan = Self {
            zext_indices: vec![0; n],
            ..Self::default()
        };
        if addresses == Addresses::Wrapping {
            return plan;
        }
        // Build predecessor lists for dominating unsigned comparison bounds and loop checks.
        let mut preds: Vec<Vec<(usize, usize)>> = vec![Vec::new(); n];
        for (bi, b) in r.blocks.iter().enumerate() {
            for (oi, op) in b.ops.iter().enumerate() {
                if let Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) = op {
                    preds[e.to as usize].push((bi, oi));
                }
            }
        }
        // 1. Dominating single-predecessor unsigned comparisons (`cmp reg, C; jb/jbe body`).
        for bi in 0..n {
            if entry_targets.contains(&bi) || preds[bi].len() != 1 {
                continue;
            }
            let (pred, oi) = preds[bi][0];
            let pops = &r.blocks[pred].ops;
            let (cmp, lhs, lim, edge) = match &pops[oi] {
                Op::BrIf(cond, Target::Block(e)) => {
                    let Some((c, l, r)) = decode_cmp(pops, *cond) else {
                        continue;
                    };
                    (c, l, r, e)
                }
                Op::Br(Target::Block(e)) if oi > 0 => {
                    let Op::BrIf(cond, _) = pops[oi - 1] else {
                        continue;
                    };
                    let Some((c, l, r)) = decode_cmp(pops, cond) else {
                        continue;
                    };
                    (flip_cmp(c), l, r, e)
                }
                _ => continue,
            };
            let bound = match cmp {
                Bin::LtU if lim > 0 => (0u32, lim - 1),
                Bin::LeU => (0u32, lim),
                _ => continue,
            };
            for k in 0..8u32 {
                if edge.args[k as usize] == lhs {
                    plan.dom_u32.insert((bi, k), bound);
                }
            }
        }
        // Check constant-base + dominating-bounded Param accesses on all blocks.
        for bi in 0..n {
            let ops = &r.blocks[bi].ops;
            for op in ops {
                let Some((addr, width)) = all_memory(op) else {
                    continue;
                };
                let (root, disp) = root_offset(ops, addr);
                let (idx_v, shift) = match (root.base, root.index) {
                    (Some(x), None) => (x, 0u32),
                    (None, Some((x, s))) => (x, s),
                    _ => continue,
                };
                let Op::Param(ki) = ops[idx_v as usize] else {
                    continue;
                };
                let Some(&(lo, hi)) = plan.dom_u32.get(&(bi, ki)) else {
                    continue;
                };
                let raw_base = u64::from(disp as u32);
                let (eff_base, max_u) = if addresses.is_folded() {
                    (u64::from((disp as u32) & FOLD_MASK), u64::from(FOLD_MASK))
                } else {
                    (raw_base, u64::from(u32::MAX))
                };
                let scale = 1i128 << shift;
                let min_ea = i128::from(eff_base) + i128::from(lo) * scale;
                let max_start = i128::from(eff_base) + i128::from(hi) * scale;
                let max_ea = max_start + i128::from(width) - 1;
                if min_ea >= 0 && max_ea <= i128::from(max_u) {
                    plan.const_accesses
                        .insert((bi, addr), (ki, shift, IdxExt::Zext, eff_base));
                    // Keep `const_extrema` in unmasked guest address space so `ro_load_tag`
                    // never aliases a high folded address onto a low read-only PE section.
                    let raw_min = i128::from(raw_base) + i128::from(lo) * scale;
                    let raw_max_start = i128::from(raw_base) + i128::from(hi) * scale;
                    if raw_min >= 0 && raw_max_start + i128::from(width) - 1 <= i128::from(u32::MAX)
                    {
                        plan.const_extrema
                            .insert((bi, addr), (raw_min as u64, raw_max_start as u64));
                    }
                    plan.zext_indices[bi] |= 1 << ki;
                }
            }
        }
        // 2. Natural loops: analyze induction variables, invariant bases, and extrema.
        let mut seen_heads = HashSet::new();
        for (latch, block) in r.blocks.iter().enumerate() {
            let mut back_edges = Vec::new();
            for (oi, op) in block.ops.iter().enumerate() {
                if let Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e)) = op
                    && e.to as usize <= latch
                    && e.poll.is_none()
                {
                    back_edges.push((oi, e));
                }
            }
            for (back_oi, back) in back_edges {
                let head = back.to as usize;
                if !seen_heads.insert(head) {
                    continue;
                }
                let Some(loop_blocks) = natural_loop(r, head, latch) else {
                    continue;
                };
                let loop_set: HashSet<usize> = loop_blocks.iter().copied().collect();
                // Kill proofs on unknown predecessors (entry dispatch or side entries into loop).
                if loop_blocks.iter().any(|b| entry_targets.contains(b)) {
                    continue;
                }
                if loop_blocks
                    .iter()
                    .any(|&b| b != head && preds[b].iter().any(|&(p, _)| !loop_set.contains(&p)))
                {
                    continue;
                }
                // Kill proofs on calls, fallbacks, helpers, reentry, or replacement memory.
                if loop_blocks.iter().any(|&b| kills_loop_proof(&r.blocks[b])) {
                    continue;
                }
                // Require a single backedge into `head` so latch updates are unique.
                let internal_to_head: Vec<(usize, usize)> = preds[head]
                    .iter()
                    .copied()
                    .filter(|&(p, _)| loop_set.contains(&p))
                    .collect();
                if internal_to_head != [(latch, back_oi)] {
                    continue;
                }
                let outside_to_head: Vec<(usize, usize)> = preds[head]
                    .iter()
                    .copied()
                    .filter(|&(p, _)| !loop_set.contains(&p))
                    .collect();
                if outside_to_head.is_empty() {
                    continue;
                }
                // Classify loop-invariant registers and constant-step IVs.
                let mut inv_mask = 0u8;
                let mut iv_bounds: [Option<IvBound>; 8] = [None; 8];
                let latch_ops = &r.blocks[latch].ops;
                let latch_cond = match &latch_ops[back_oi] {
                    Op::BrIf(cond, _) => decode_cmp(latch_ops, *cond),
                    Op::Br(_) if back_oi > 0 => match latch_ops[back_oi - 1] {
                        Op::BrIf(cond, _) => {
                            decode_cmp(latch_ops, cond).map(|(c, lhs, lim)| (flip_cmp(c), lhs, lim))
                        }
                        _ => None,
                    },
                    _ => None,
                };
                for k in 0..8u32 {
                    let ks = k as usize;
                    // Check if k is unchanged on all internal non-backedge edges.
                    let unchanged_internal = loop_blocks.iter().all(|&bi| {
                        let ops = &r.blocks[bi].ops;
                        ops.iter().enumerate().all(|(oi, op)| {
                            let (Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e))) = op
                            else {
                                return true;
                            };
                            let to = e.to as usize;
                            if !loop_set.contains(&to) || (bi == latch && oi == back_oi) {
                                return true;
                            }
                            matches!(ops[e.args[ks] as usize], Op::Param(p) if p == k)
                        })
                    });
                    if !unchanged_internal {
                        continue;
                    }
                    let back_arg = back.args[ks];
                    if matches!(latch_ops[back_arg as usize], Op::Param(p) if p == k) {
                        inv_mask |= 1 << k;
                        continue;
                    }
                    // Check for constant-step IV `next = Param(k) + step`.
                    let step = displacement(latch_ops, back_arg)
                        .and_then(|(root, s)| (root == k && s != 0).then_some(s));
                    // Check common constant initial value across all outside edges into `head`.
                    let init = {
                        let mut val: Option<u32> = None;
                        let mut ok = true;
                        for &(p, oi) in &outside_to_head {
                            let pops = &r.blocks[p].ops;
                            let arg = match &pops[oi] {
                                Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => {
                                    e.args[ks]
                                }
                                _ => {
                                    ok = false;
                                    break;
                                }
                            };
                            if let Op::Const(n) = pops[arg as usize] {
                                if *val.get_or_insert(n) != n {
                                    ok = false;
                                    break;
                                }
                            } else {
                                ok = false;
                                break;
                            }
                        }
                        ok.then_some(val).flatten()
                    };
                    // Method A: header-tested IV (unsigned `<`/`<=` or constant-init signed/unsigned).
                    if let Some(b) = prove_header_iv(r, head, &loop_set, k, init, step) {
                        iv_bounds[ks] = Some(b);
                        continue;
                    }
                    // Method B: latch-tested constant-step IV with known initial value.
                    if let (Some(init), Some(step), Some((cmp, lhs, lim))) =
                        (init, step, latch_cond)
                    {
                        let tested_is_next = if lhs == back_arg {
                            Some(true)
                        } else if matches!(latch_ops[lhs as usize], Op::Param(p) if p == k) {
                            Some(false)
                        } else if matches!(cmp, Bin::Eq | Bin::Ne) {
                            // `sub reg, C; jnz` normalizes `(reg - C) != 0` to `reg != C`.
                            let (base_l, off_l) = base_offset(latch_ops, lhs);
                            if base_l == back_arg {
                                // `back_arg + off_l != lim` <=> `back_arg != lim - off_l`
                                let adj_lim = lim.wrapping_sub(off_l as u32);
                                if let Some(b) = prove_latch_iv(init, step, cmp, true, adj_lim) {
                                    iv_bounds[ks] = Some(b);
                                    continue;
                                }
                                None
                            } else if matches!(latch_ops[base_l as usize], Op::Param(p) if p == k) {
                                let adj_lim = lim.wrapping_sub(off_l as u32);
                                if let Some(b) = prove_latch_iv(init, step, cmp, false, adj_lim) {
                                    iv_bounds[ks] = Some(b);
                                    continue;
                                }
                                None
                            } else {
                                None
                            }
                        } else {
                            None
                        };
                        if let Some(is_next) = tested_is_next
                            && let Some(b) = prove_latch_iv(init, step, cmp, is_next, lim)
                        {
                            iv_bounds[ks] = Some(b);
                            continue;
                        }
                    }
                    // Method C: mask/zext range holding on ALL incoming edges to `head`.
                    let mut all_hi = 0u32;
                    let mut all_lo = u32::MAX;
                    let mut all_bounded = true;
                    for &(p, oi) in &preds[head] {
                        let pops = &r.blocks[p].ops;
                        let arg = match &pops[oi] {
                            Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => e.args[ks],
                            _ => {
                                all_bounded = false;
                                break;
                            }
                        };
                        let (lo, hi) = local_u32_range(pops, arg);
                        if hi == u32::MAX {
                            all_bounded = false;
                            break;
                        }
                        all_lo = all_lo.min(lo);
                        all_hi = all_hi.max(hi);
                    }
                    if all_bounded && all_lo <= all_hi {
                        iv_bounds[ks] = Some(IvBound {
                            ext: IdxExt::Zext,
                            lo: i128::from(all_lo),
                            hi: i128::from(all_hi),
                        });
                    }
                }
                // Tier 1: static wrap-free constant-base + bounded-IV accesses (zero guard!).
                for &bi in &loop_blocks {
                    let ops = &r.blocks[bi].ops;
                    for op in ops {
                        let Some((addr, width)) = all_memory(op) else {
                            continue;
                        };
                        let (root, disp) = root_offset(ops, addr);
                        let (idx_v, shift) = match (root.base, root.index) {
                            (Some(x), None) => (x, 0u32),
                            (None, Some((x, s))) => (x, s),
                            _ => continue,
                        };
                        let Op::Param(ki) = ops[idx_v as usize] else {
                            continue;
                        };
                        let Some(bound) = iv_bounds[ki as usize] else {
                            continue;
                        };
                        let raw_base = u64::from(disp as u32);
                        let (eff_base, max_u) = if addresses.is_folded() {
                            (u64::from((disp as u32) & FOLD_MASK), u64::from(FOLD_MASK))
                        } else {
                            (raw_base, u64::from(u32::MAX))
                        };
                        let scale = 1i128 << shift;
                        let min_ea = i128::from(eff_base) + bound.lo * scale;
                        let max_start = i128::from(eff_base) + bound.hi * scale;
                        let max_ea = max_start + i128::from(width) - 1;
                        if min_ea >= 0 && max_ea <= i128::from(max_u) {
                            plan.const_accesses
                                .insert((bi, addr), (ki, shift, bound.ext, eff_base));
                            let raw_min = i128::from(raw_base) + bound.lo * scale;
                            let raw_max_start = i128::from(raw_base) + bound.hi * scale;
                            if raw_min >= 0
                                && raw_max_start + i128::from(width) - 1 <= i128::from(u32::MAX)
                            {
                                plan.const_extrema
                                    .insert((bi, addr), (raw_min as u64, raw_max_start as u64));
                            }
                            if bound.ext == IdxExt::Zext {
                                plan.zext_indices[bi] |= 1 << ki;
                            }
                        }
                    }
                }
                // Tier 2: guarded preheader host-ptr promotion for invariant base registers.
                if !can_guard
                    || skip_head == Some(head as B)
                    || loop_blocks.len() > 4
                    || loop_blocks
                        .iter()
                        .map(|&b| r.blocks[b].ops.len())
                        .sum::<usize>()
                        > 192
                    || outside_to_head.len() != 1
                {
                    continue;
                }
                let (preheader, _) = outside_to_head[0];
                let head_pc = r.blocks[head].pc;
                if loop_set.contains(&preheader)
                    || kills_loop_proof(&r.blocks[preheader])
                    || !r.entries.contains(&(head_pc, head as B))
                    || !can_resume_pc(head_pc)
                {
                    continue;
                }
                // Ensure `preheader` has only one edge targeting `head` (dominance).
                let pre_edges_to_head = r.blocks[preheader]
                    .ops
                    .iter()
                    .filter(|op| {
                        matches!(
                            op,
                            Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e))
                                if e.to as usize == head
                        )
                    })
                    .count();
                if pre_edges_to_head != 1 {
                    continue;
                }
                // Collect all loop accesses anchored at an invariant base register `kb`
                // with a bounded IV index `ki` (or plain displacement off the same `kb`).
                type AccessSpec = (usize, V, Option<(u32, u32, IdxExt)>, i32, u32);
                let mut by_base: BTreeMap<u32, Vec<AccessSpec>> = BTreeMap::new();
                for &bi in &loop_blocks {
                    let ops = &r.blocks[bi].ops;
                    for op in ops {
                        let Some((addr, width)) = all_memory(op) else {
                            continue;
                        };
                        let (root, disp) = root_offset(ops, addr);
                        match (root.base, root.index) {
                            (Some(b_v), Some((i_v, shift))) => {
                                let (&Op::Param(b0), &Op::Param(i0)) =
                                    (&ops[b_v as usize], &ops[i_v as usize])
                                else {
                                    continue;
                                };
                                // When shift == 0, either operand could be the invariant base.
                                if inv_mask & (1 << b0) != 0
                                    && let Some(bound) = iv_bounds[i0 as usize]
                                {
                                    by_base.entry(b0).or_default().push((
                                        bi,
                                        addr,
                                        Some((i0, shift, bound.ext)),
                                        disp,
                                        width,
                                    ));
                                } else if shift == 0
                                    && inv_mask & (1 << i0) != 0
                                    && let Some(bound) = iv_bounds[b0 as usize]
                                {
                                    by_base.entry(i0).or_default().push((
                                        bi,
                                        addr,
                                        Some((b0, 0, bound.ext)),
                                        disp,
                                        width,
                                    ));
                                }
                            }
                            (Some(b_v), None) => {
                                if let Op::Param(b0) = ops[b_v as usize]
                                    && inv_mask & (1 << b0) != 0
                                {
                                    by_base
                                        .entry(b0)
                                        .or_default()
                                        .push((bi, addr, None, disp, width));
                                }
                            }
                            _ => {}
                        }
                    }
                }
                let mut guarded_bases = Vec::new();
                for (kb, accesses) in by_base {
                    // Require at least one indexed access on `kb` (plain displacements
                    // already take Flat without needing a preheader guard).
                    if !accesses.iter().any(|a| a.2.is_some()) {
                        continue;
                    }
                    let mut min_off = i128::MAX;
                    let mut max_off_end = i128::MIN;
                    for &(_, _, idx, disp, width) in &accesses {
                        let (lo_i, hi_i, scale) = match idx {
                            Some((ki, shift, _)) => {
                                let b = iv_bounds[ki as usize].unwrap();
                                (b.lo, b.hi, 1i128 << shift)
                            }
                            None => (0, 0, 1),
                        };
                        let d = i128::from(disp);
                        min_off = min_off.min(lo_i * scale + d);
                        max_off_end = max_off_end.max(hi_i * scale + d + i128::from(width) - 1);
                    }
                    let umax = i128::from(if addresses.is_folded() {
                        FOLD_MASK
                    } else {
                        u32::MAX
                    });
                    let b_lo = (-min_off).max(0);
                    let b_hi = (umax - max_off_end).min(umax);
                    if b_lo > b_hi || b_lo > umax || b_hi < 0 {
                        continue;
                    }
                    guarded_bases.push((kb, b_lo as u32, b_hi as u32));
                    for (bi, addr, idx, disp, _) in accesses {
                        plan.guarded_accesses
                            .insert((bi, addr), (head as B, kb, idx, disp));
                        if let Some((ki, _, IdxExt::Zext)) = idx {
                            plan.zext_indices[bi] |= 1 << ki;
                        }
                    }
                }
                if !guarded_bases.is_empty() {
                    plan.guards.insert(
                        (preheader, head as B),
                        GuardedLoop {
                            head: head as B,
                            bases: guarded_bases,
                        },
                    );
                }
            }
        }
        plan
    }
}

/// Region-wide zero-extended representative plan for address-used GPRs and SSA defs.
pub(super) struct ZextPlan {
    /// Per-block bitmask of GPR params (0..8) that get a `phi i64` representative `%b{bi}_p{k}z`.
    pub phis: Vec<u8>,
    /// Per-block set of SSA op indices `v` that emit `{me}z = zext i32 {me} to i64` at def.
    pub defs: Vec<HashSet<V>>,
    /// Bitmask of entry GPRs (0..8) that need `%ez{k} = zext i32 ... to i64` in `entry:`.
    pub entry_mask: u8,
}

impl ZextPlan {
    pub(super) fn empty(blocks: usize) -> Self {
        Self {
            phis: vec![0; blocks],
            defs: vec![HashSet::new(); blocks],
            entry_mask: 0,
        }
    }

    pub(super) fn def_eligible(op: &Op) -> bool {
        matches!(
            op,
            Op::Bin(..)
                | Op::Eqz(_)
                | Op::Popcnt(_)
                | Op::Select(..)
                | Op::Load { .. }
                | Op::Load64(_)
                | Op::Load128(_)
                | Op::LoadState(_)
                | Op::LoadSlot(_)
                | Op::Div { .. }
                | Op::PackedLane { .. }
        )
    }

    /// Analyze address operands across `r` to decide which block parameters get `phi i64`
    /// representatives and which block-local 32-bit defs get `zext i32 -> i64` at definition.
    pub(super) fn analyze(
        r: &Region,
        addresses: Addresses,
        enable_phis: bool,
        entry_blocks: impl IntoIterator<Item = usize>,
        need_entry_esp: bool,
        loop_zext_indices: &[u8],
        polled: &std::collections::BTreeSet<usize>,
    ) -> Self {
        let n = r.blocks.len();
        let mut phis = vec![0u8; n];
        let mut defs = vec![HashSet::new(); n];
        if enable_phis {
            for (bi, &mask) in loop_zext_indices.iter().enumerate() {
                if mask != 0 && !polled.contains(&bi) && !reduce::register_spin(&r.blocks[bi].ops) {
                    phis[bi] |= mask;
                }
            }
        }
        let mut record_use = |bi: usize, ops: &[Op], v: V| match ops[v as usize] {
            Op::Param(k) if k < 8 => {
                if enable_phis && !polled.contains(&bi) && !reduce::register_spin(ops) {
                    phis[bi] |= 1 << k;
                }
            }
            ref op if Self::def_eligible(op) => {
                defs[bi].insert(v);
            }
            _ => {}
        };
        for (bi, b) in r.blocks.iter().enumerate() {
            let ops = &b.ops;
            for op in ops {
                let access = match *op {
                    Op::Load { addr, .. }
                    | Op::Store { addr, .. }
                    | Op::Load64(addr)
                    | Op::Store64(addr, _)
                    | Op::Load128(addr)
                    | Op::Store128(addr, _)
                    | Op::X87(
                        X87::LoadF64(addr)
                        | X87::StoreF64(addr)
                        | X87::Arith(_, _, FSrc::Mem64(addr))
                        | X87::Com(FSrc::Mem64(addr)),
                    ) => Some((addr, 0i32)),
                    Op::Call(ref c) => Some((c.exit.state[P_ESP as usize], -4i32)),
                    _ => None,
                };
                let Some((addr, below)) = access else {
                    continue;
                };
                let (root, c) = root_offset(ops, addr);
                let c = c.wrapping_add(below);
                if root.is_const() {
                    continue;
                }
                if addresses == Addresses::Wrapping {
                    if below == 0 {
                        record_use(bi, ops, addr);
                    }
                    continue;
                }
                if addresses.is_folded() {
                    // Under Folded, unmasked addresses are folded before zext; only
                    // bounded constant-base index operands are zext'd directly.
                    match (root.base, root.index) {
                        (Some(base), None)
                            if bounded_const_disp(ops, base, 0, c, addresses).is_some() =>
                        {
                            record_use(bi, ops, base);
                        }
                        (None, Some((x, shift)))
                            if bounded_const_disp(ops, x, shift, c, addresses).is_some() =>
                        {
                            record_use(bi, ops, x);
                        }
                        _ => {}
                    }
                    continue;
                }
                match (root.base, root.index) {
                    (Some(base), None) => {
                        if c == 0
                            || (-FLAT_MAX..=FLAT_MAX).contains(&c)
                            || bounded_const_disp(ops, base, 0, c, addresses).is_some()
                        {
                            record_use(bi, ops, base);
                        } else if below == 0 {
                            record_use(bi, ops, addr);
                        }
                    }
                    (None, Some((x, shift))) => {
                        if bounded_const_disp(ops, x, shift, c, addresses).is_some() {
                            record_use(bi, ops, x);
                        } else if below == 0 && c != 0 && !(-FLAT_MAX..=FLAT_MAX).contains(&c) {
                            record_use(bi, ops, addr);
                        }
                    }
                    (Some(_), Some(_)) => {
                        if below == 0 && c != 0 && !(-FLAT_MAX..=FLAT_MAX).contains(&c) {
                            record_use(bi, ops, addr);
                        }
                    }
                    (None, None) => {}
                }
            }
        }
        if enable_phis {
            // Identify blocks that participate in any loop (have a backedge or lie between
            // a loop header and its latch).
            let mut in_loop = vec![false; n];
            for (bi, b) in r.blocks.iter().enumerate() {
                for op in &b.ops {
                    if let Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) = op {
                        let to = e.to as usize;
                        if to <= bi {
                            for slot in &mut in_loop[to..=bi] {
                                *slot = true;
                            }
                        }
                    }
                }
            }
            let mut changed = true;
            while changed {
                changed = false;
                for (bi, b) in r.blocks.iter().enumerate() {
                    let ops = &b.ops;
                    let can_phi = !polled.contains(&bi) && !reduce::register_spin(ops);
                    for op in ops {
                        let (Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e))) = op else {
                            continue;
                        };
                        let to = e.to as usize;
                        let mask = phis[to];
                        if mask == 0 {
                            continue;
                        }
                        for k in 0..8usize {
                            if mask & (1 << k) == 0 {
                                continue;
                            }
                            let arg = e.args[k];
                            match ops[arg as usize] {
                                Op::Param(src)
                                    if src < 8 && can_phi && (in_loop[bi] || bi >= to) =>
                                {
                                    let bit = 1u8 << src;
                                    if phis[bi] & bit == 0 {
                                        phis[bi] |= bit;
                                        changed = true;
                                    }
                                }
                                ref o if Self::def_eligible(o) => {
                                    defs[bi].insert(arg);
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
        }
        let mut entry_mask = if need_entry_esp { 1u8 << P_ESP } else { 0 };
        for bi in entry_blocks {
            if let Some(&m) = phis.get(bi) {
                entry_mask |= m;
            }
        }
        Self {
            phis,
            defs,
            entry_mask,
        }
    }
}

/// Per-block interning cache for normalized guest address computations.
/// Entries are only read/written on the block's dominating spine (`can_cache()`).
#[derive(Default)]
pub(super) struct AddrCache {
    /// i32 SSA name -> zero-extended i64 SSA name.
    pub zexts: HashMap<String, String>,
    /// i32 SSA name -> `and i32 {val}, FOLD_MASK` SSA name (`Addresses::Folded`).
    folded_i32: HashMap<String, String>,
    /// (x, shift) -> 32-bit `shl i32` SSA name.
    scaled_i32: HashMap<(V, u32), String>,
    /// Root -> 32-bit root SSA name.
    roots_i32: HashMap<Root, String>,
    /// (zext_i64_name, shift) -> 64-bit `shl i64` SSA name.
    scaled_i64: HashMap<(String, u32), String>,
    /// (mem_base, offset_i64) -> `getelementptr i8, ptr mem_base, i64 offset_i64`.
    base_ptrs: HashMap<(String, String), String>,
    /// (base_ptr, disp_i64) -> `getelementptr i8, ptr base_ptr, i64 disp_i64`.
    final_ptrs: HashMap<(String, i64), String>,
    /// Roots that have at least one non-zero flat displacement in this block.
    flat_roots: HashSet<Root>,
    /// Monotonic id for interned SSA names in this block.
    next_id: u32,
}

impl AddrCache {
    pub(super) fn seed_block(
        &mut self,
        bi: usize,
        ops: &[Op],
        addresses: Addresses,
        apart: &Apart,
        phi_mask: u8,
        entry_esp_zext: bool,
    ) {
        for k in 0..8u32 {
            if phi_mask & (1 << k) != 0 {
                self.zexts
                    .insert(format!("%b{bi}_p{k}"), format!("%b{bi}_p{k}z"));
            }
        }
        if entry_esp_zext {
            self.zexts.insert("%esp".into(), format!("%ez{P_ESP}"));
        }
        if !addresses.is_flat() {
            return;
        }
        for op in ops {
            let access = match *op {
                Op::Load { addr, .. }
                | Op::Store { addr, .. }
                | Op::Load64(addr)
                | Op::Store64(addr, _)
                | Op::Load128(addr)
                | Op::Store128(addr, _)
                | Op::X87(
                    X87::LoadF64(addr)
                    | X87::StoreF64(addr)
                    | X87::Arith(_, _, FSrc::Mem64(addr))
                    | X87::Com(FSrc::Mem64(addr)),
                ) => Some((addr, 0i32)),
                Op::Call(ref c) => Some((c.exit.state[P_ESP as usize], -4i32)),
                _ => None,
            };
            let Some((addr, below)) = access else {
                continue;
            };
            let (root, c) = root_offset(ops, addr);
            let c = c.wrapping_add(below);
            if !root.is_const()
                && c != 0
                && (-FLAT_MAX..=FLAT_MAX).contains(&c)
                && !apart.contains(&(root, c))
            {
                self.flat_roots.insert(root);
            }
        }
    }
}

/// A block's addresses that keep the wrapping form (neighbours_apart).
pub(super) type Apart = HashSet<(Root, i32)>;

/// The register values an op hands on: to the state struct (an exit, a
/// call, a fallback) or to another block's parameters.
fn states(op: &Op) -> Vec<&[V; NP]> {
    fn target(t: &Target) -> Vec<&[V; NP]> {
        match t {
            Target::Block(e) => {
                let mut v = vec![&e.args];
                v.extend(e.poll.as_deref().map(|x| &x.state));
                v
            }
            Target::Out(x) => vec![&x.state],
        }
    }
    match op {
        Op::Fallback { state, .. } | Op::Ext { state, .. } => vec![state],
        Op::BrIf(_, t) | Op::Br(t) => target(t),
        Op::Call(c) => vec![&c.exit.state],
        _ => Vec::new(),
    }
}

/// The register struct and the guest stack hold the same pairs of words:
/// `push esi; push edi` stores two neighbouring registers to neighbouring
/// guest words, `pop edi; pop esi` (or arguments read back before a call)
/// loads them again. Each is two 4-byte loads feeding two 4-byte stores,
/// one side in the struct and one in guest memory. Where LLVM can prove
/// both sides adjacent, its SLP vectorizer makes them one 8-byte load and
/// one 8-byte store. The words it loads were written as two 4-byte stores
/// a moment before (the pushes of the prologue or of the caller; the
/// caller's stores to the struct before the call), so the wide load can't
/// be forwarded from the store buffer and waits for both to retire: about
/// a dozen cycles at every call or return. The struct's fields are always
/// adjacent; the flat form is what lets LLVM see the guest words as
/// adjacent too. So one address of each such pair keeps the wrapping form
/// (for every access of the block to it: a store and a load of one word
/// stay one expression):
///  - two registers that are neighbours in the struct, handed on by the
///    block as unchanged 4-byte loads of neighbouring words;
///  - the incoming values of two such registers stored to neighbouring
///    words.
/// Only a choice of form; either is right for any address.
pub(super) fn neighbours_apart(b: &Block) -> Apart {
    type At = (Root, i32);
    let pair = |(r0, c0): At, (r1, c1): At| {
        (!r0.is_const() && r0 == r1 && c0.wrapping_sub(c1).unsigned_abs() == 4)
            .then(|| (r0, c0.min(c1), c0.max(c1)))
    };
    let mut pairs = Vec::new();
    let word = |v: V| match b.ops[v as usize] {
        Op::Load { size: 4, addr, .. } => Some(root_offset(&b.ops, addr)),
        _ => None,
    };
    for state in b.ops.iter().flat_map(states) {
        // The eight registers; the flags word after them is no reload.
        for w in state[..8].windows(2) {
            if let (Some(at0), Some(at1)) = (word(w[0]), word(w[1])) {
                pairs.extend(pair(at0, at1));
            }
        }
    }
    let pushed: Vec<(u32, At)> = b
        .ops
        .iter()
        .filter_map(|op| match *op {
            Op::Store { size: 4, addr, val } => match b.ops[val as usize] {
                Op::Param(k) if k < 8 => Some((k, root_offset(&b.ops, addr))),
                _ => None,
            },
            _ => None,
        })
        .collect();
    for (i, &(k0, at0)) in pushed.iter().enumerate() {
        for &(k1, at1) in &pushed[i + 1..] {
            if k0.abs_diff(k1) == 1 {
                pairs.extend(pair(at0, at1));
            }
        }
    }
    // A run of neighbours (three pops) needs only every second one.
    pairs.sort_unstable_by_key(|&(_, lo, _)| lo);
    let mut apart = Apart::new();
    for (root, lo, hi) in pairs {
        if !apart.contains(&(root, lo)) {
            apart.insert((root, hi));
        }
    }
    apart
}

/// A loop follows a link and retains the successor in a field or
/// a register. Predict that value to shorten the next dependent load
/// chain. Arbitrary dispatch entries and aliasing stores require both
/// the original guest load and the exact equality check.
#[derive(Clone, Copy)]
pub(super) struct Link {
    pub load: usize,
    source: Prediction,
}

#[derive(Clone, Copy)]
enum Prediction {
    Store(usize),
    Register(usize),
}

impl Link {
    pub(super) fn store(self) -> Option<usize> {
        match self.source {
            Prediction::Store(i) => Some(i),
            Prediction::Register(_) => None,
        }
    }
}

pub(super) fn link(r: &Region, bi: usize) -> Option<Link> {
    let ops = &r.blocks[bi].ops;
    if ops.len() > 128 {
        return None;
    }
    let mut access = ops
        .iter()
        .enumerate()
        .filter(|(_, op)| matches!(op, Op::Load { .. } | Op::Store { .. }));
    let (load, Op::Load { addr, size: 4, .. }) = access.next()? else {
        return None;
    };
    let field = displacement(ops, *addr)?;
    let (next, Op::Load { addr, size: 4, .. }) = access.next()? else {
        return None;
    };
    let (base, offset) = base_offset(ops, *addr);
    if base as usize != load {
        return None;
    }
    // A traversal can read the next link to test for the end, then
    // carry both that address and its contents around the loop.
    // Predict from the saved register if they reach this load again.
    // The comparison still catches incoming dispatch, a changed
    // pointer and writes through aliases between the two loads.
    let reg = field.0 as usize;
    for op in ops {
        if let Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) = op
            && (bi.saturating_sub(1)..=bi).contains(&(e.to as usize))
            && base_offset(ops, e.args[reg]) == (base, offset.wrapping_sub(field.1))
            && let Some(k) = e.args[..P_FLAGS as usize]
                .iter()
                .position(|&v| v as usize == next)
        {
            let middle = &r.blocks[e.to as usize];
            if e.to as usize == bi || middle.ops.iter().any(|op| {
                matches!(op, Op::Br(Target::Block(out)) | Op::BrIf(_, Target::Block(out))
                    if out.to as usize == bi && changed_args(middle, &out.args) & ((1 << reg) | (1 << k)) == 0)
            }) {
                return Some(Link { load, source: Prediction::Register(k) });
            }
        }
    }
    let (store, _) = access.find(|&(_, op)| {
        matches!(op, Op::Store { addr, size: 4, val }
            if displacement(ops, *addr) == Some(field) && *val as usize == next)
    })?;
    // Profitability only. A nearby backedge with the same base is
    // likely to reload this pointer. Dispatch can still enter anywhere.
    for (i, b) in r.blocks.iter().enumerate().skip(bi).take(4) {
        for op in &b.ops {
            if let Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) = op
                && (i.saturating_sub(3)..=bi).contains(&(e.to as usize))
                && matches!(b.ops[e.args[field.0 as usize] as usize], Op::Param(n) if n == field.0)
            {
                return Some(Link {
                    load,
                    source: Prediction::Store(store),
                });
            }
        }
    }
    None
}

impl Lx<'_> {
    pub(super) fn predict_link(&mut self, me: &str, link: Link) {
        let miss = self.fresh("changed");
        let ready = self.fresh("linked");
        let from = self.cur.clone();
        let guess = match link.source {
            Prediction::Register(k) => format!("%b{}_p{k}", self.bi),
            Prediction::Store(_) => {
                let _ = writeln!(
                    self.body,
                    "  {me}guess = load i32, ptr %b{}_link, align 4",
                    self.bi
                );
                format!("{me}guess")
            }
        };
        let _ = writeln!(
            self.body,
            "  {me}hit = icmp eq i32 {me}l, {guess}
  br i1 {me}hit, label %{ready}, label %{miss}, !prof !5"
        );
        self.label(miss.clone());
        let _ = writeln!(self.body, "  br label %{ready}");
        self.label(ready);
        let _ = writeln!(
            self.body,
            "  {me} = phi i32 [ {guess}, %{from} ], [ {me}l, %{miss} ]"
        );
    }
}

/// Return the one edge worth fully unrolling in a single-entry copy.
pub(super) fn lookup_loop(r: &Region, entry: usize) -> Option<(B, B)> {
    byte_lookup_loop(r, entry)
        .map(|i| (i, i))
        .or_else(|| indexed_loop(r, entry))
}

/// A branchy loop over a small, fixed set of dword addresses. Arbitrary
/// resume entries obscure the initial index and introduce side entries
/// into the loop. In the primary copy LLVM can fold each address into
/// its memory operand. No memory is assumed disjoint or reordered here.
fn indexed_loop(r: &Region, entry: usize) -> Option<(B, B)> {
    let edges = || {
        r.blocks.iter().enumerate().flat_map(|(i, b)| {
            b.ops.iter().filter_map(move |op| match op {
                Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e)) => Some((i, e)),
                _ => None,
            })
        })
    };
    for (latch, block) in r.blocks.iter().enumerate() {
        for op in &block.ops {
            let Op::BrIf(c, Target::Block(back)) = op else {
                continue;
            };
            let head = back.to as usize;
            if head >= latch || (head..=latch).contains(&entry) || back.poll.is_some() {
                continue;
            }
            let Op::Bin(cmp @ (Bin::GtS | Bin::LtS | Bin::Ne), next, limit) =
                block.ops[*c as usize]
            else {
                continue;
            };
            let (Some((reg, step)), Op::Const(end)) =
                (displacement(&block.ops, next), &block.ops[limit as usize])
            else {
                continue;
            };
            let k = reg as usize;
            if back.args[k] != next || step == 0 || step % 4 != 0 {
                continue;
            }
            // Require a single initial value and an unchanged index on
            // every internal edge except for the increment on the latch.
            let mut start = None;
            if !edges().all(|(i, edge)| {
                let to = edge.to as usize;
                if !(head..=latch).contains(&to) || std::ptr::eq(edge, back) {
                    return true;
                }
                let ops = &r.blocks[i].ops;
                let arg = edge.args[k];
                if (head..=latch).contains(&i) {
                    return i < to && matches!(ops[arg as usize], Op::Param(p) if p == reg);
                }
                to == head
                    && matches!(ops[arg as usize], Op::Const(n) if *start.get_or_insert(n) == n)
            }) {
                continue;
            }
            let Some(start) = start else { continue };
            let span = i64::from(*end as i32) - i64::from(start as i32);
            let trips = span / i64::from(step);
            if !(2..=4).contains(&trips)
                || trips * i64::from(step) != span
                || cmp == Bin::GtS && step > 0
                || cmp == Bin::LtS && step < 0
            {
                continue;
            }
            let body = &r.blocks[head..=latch];
            let cost: usize = body.iter().map(|b| b.ops.len()).sum();
            let mut indexed = body.iter().filter(|b| {
                b.ops.iter().any(|op| match *op {
                    Op::Load { addr, size: 4, .. } | Op::Store { addr, size: 4, .. } => {
                        displacement(&b.ops, addr).is_some_and(|(p, _)| p == reg)
                    }
                    _ => false,
                })
            });
            if cost * trips as usize <= 2048 && indexed.nth(1).is_some() {
                return Some((latch as B, back.to));
            }
        }
    }
    None
}

/// A byte lookup with a small constant trip count. Removing the dispatch
/// input lets LLVM see the induction variable without asserting that the
/// loads, stores, or lookup table are independent. Only hint one loop per
/// function, bounding the cost of unrolling and the cold entry copy.
fn byte_lookup_loop(r: &Region, entry: usize) -> Option<B> {
    for (i, b) in r.blocks.iter().enumerate() {
        if i == entry || b.ops.len() > 128 {
            continue;
        }
        let [
            ..,
            Op::BrIf(cond, Target::Block(back)),
            Op::Br(Target::Block(exit)),
        ] = b.ops.as_slice()
        else {
            continue;
        };
        if back.to as usize != i || exit.to == back.to || back.poll.is_some() {
            continue;
        }
        let Op::Bin(Bin::Ne, next, zero) = b.ops[*cond as usize] else {
            continue;
        };
        let Some((param, -1)) = displacement(&b.ops, next) else {
            continue;
        };
        if back.args[param as usize] != next || !matches!(b.ops[zero as usize], Op::Const(0)) {
            continue;
        }
        let mut reads = 0;
        let mut writes = 0;
        if !b.ops[..b.ops.len() - 2].iter().all(|op| match op {
            Op::Param(_)
            | Op::Const(_)
            | Op::Bin(..)
            | Op::Eqz(_)
            | Op::Popcnt(_)
            | Op::Load { size: 4, .. } => true,
            Op::Load { size: 1, .. } => {
                reads += 1;
                true
            }
            Op::Store { size: 1, .. } => {
                writes += 1;
                true
            }
            _ => false,
        }) || reads != 2
            || writes != 1
        {
            continue;
        }
        let mut inputs = r
            .blocks
            .iter()
            .enumerate()
            .filter(|(j, _)| *j != i)
            .flat_map(|(_, block)| {
                block.ops.iter().filter_map(move |op| match op {
                    Op::BrIf(_, Target::Block(e)) | Op::Br(Target::Block(e)) if e.to == back.to => {
                        Some(&block.ops[e.args[param as usize] as usize])
                    }
                    _ => None,
                })
            });
        if matches!(inputs.next(), Some(Op::Const(4..=16))) && inputs.next().is_none() {
            return Some(back.to);
        }
    }
    None
}

/// Two descending byte streams. Express each address as a constant
/// host base plus the remaining count. The bounds check covers the
/// subtraction forming that base, including the unused count-zero
/// address. The table lookup can depend on earlier stores as usual.
#[derive(Clone, Copy)]
pub(super) struct ByteBases {
    pub(super) head: B,
    count: u32,
    streams: [(V, u32, Option<u32>); 2],
}

impl ByteBases {
    /// Only byte_lookup_loop returns a self edge. It proves one input
    /// with a small positive constant count, decremented until zero.
    pub(super) fn find(r: &Region, (head, latch): (B, B)) -> Option<Self> {
        let b = &r.blocks[head as usize];
        if head != latch
            || r.split
            || !r.entries.contains(&(b.pc, head))
            || r.blocks
                .iter()
                .any(|b| matches!(b.ops.last(), Some(Op::Call(_))))
        {
            return None;
        }
        // A specialized divide or a second loop could emit several
        // versions of its outgoing edge. Require a single straight-line
        // predecessor so the two base definitions dominate every use.
        if !r.blocks.iter().any(|from| {
            matches!(&from.ops[..], [ops @ .., Op::Br(Target::Block(e))]
                if e.to == head && ops.iter().all(|op| matches!(op,
                    Op::Param(_) | Op::Const(_) | Op::Bin(..) | Op::Eqz(_) | Op::Popcnt(_)
                    | Op::Load { .. } | Op::Store { .. })))
        }) {
            return None;
        }
        let [.., Op::BrIf(cond, Target::Block(back)), _] = &b.ops[..] else {
            return None;
        };
        let ops = &b.ops;
        let Op::Bin(Bin::Ne, next, _) = ops[*cond as usize] else {
            return None;
        };
        let (count, _) = displacement(ops, next)?;
        let step = |v: V| {
            let Op::Param(k) = ops[v as usize] else {
                return None;
            };
            let (root, step) = displacement(ops, back.args[k as usize])?;
            (root == k).then_some((k, step))
        };
        let stream = |addr: V| {
            if let Some((i, -1)) = step(addr) {
                return Some((addr, i, None));
            }
            let Op::Bin(Bin::Add, a, b) = ops[addr as usize] else {
                return None;
            };
            match (step(a)?, step(b)?) {
                ((i, -1), (k, 0)) | ((k, 0), (i, -1)) => Some((addr, i, Some(k))),
                _ => None,
            }
        };
        let source = ops.iter().find_map(|op| match op {
            Op::Load { size: 1, addr, .. } => stream(*addr),
            _ => None,
        })?;
        let dest = ops.iter().find_map(|op| match op {
            Op::Store { size: 1, addr, .. } => stream(*addr),
            _ => None,
        })?;
        Some(Self {
            head,
            count,
            streams: [source, dest],
        })
    }

    fn guard(self, c: &mut Lx<'_>, args: &[String]) {
        let n = &args[self.count as usize];
        for (j, (_, k, extra)) in self.streams.iter().enumerate() {
            let top = &args[*k as usize];
            let other = extra.map_or("0", |p| &args[p as usize]);
            let _ = writeln!(
                c.body,
                "  %lookup{j}top = add i32 {top}, {other}
  %lookup{j}fits = icmp uge i32 %lookup{j}top, {n}
  %lookup{j}base = sub i32 %lookup{j}top, {n}
  %lookup{j}offset = zext i32 %lookup{j}base to i64
  %lookup{j} = getelementptr i8, ptr %mem, i64 %lookup{j}offset"
            );
        }
        c.body += "  %lookup_fits = and i1 %lookup0fits, %lookup1fits
  br i1 %lookup_fits, label %lookup_start, label %lookup_wrap, !prof !5\n";
        c.label("lookup_wrap".into());
        // The predecessor may have written memory already. Continue at
        // the first iteration, with its actual incoming register values.
        let pc = c.r.blocks[self.head as usize].pc;
        if c.row.is_some() {
            c.enter_mid(args, pc);
            c.label("lookup_start".into());
            return;
        }
        for (k, arg) in args.iter().enumerate() {
            c.store_state(param_off(k as u32), arg);
        }
        let pc = c.r.blocks[self.head as usize].pc;
        c.fn_rec
            .call_static(&format!("t_{:x}_resume", c.r.pc), &["ptr", "ptr", "i32"]);
        c.fn_rec.narrow(pc);
        let _ = writeln!(
            c.body,
            "  %lookup_resume = tail call i64 @t_{:x}_resume(ptr %st, ptr %mem, i32 {pc})
  ret i64 %lookup_resume",
            c.r.pc
        );
        c.label("lookup_start".into());
    }
}

/// A short scalar loop carrying a product across successive byte reads.
/// This is a cost hint only. Keep every guest load, test and wrapping
/// pointer update in the loop and leave copies and polled loops alone.
pub(super) fn byte_product(b: &Block, id: B) -> bool {
    if b.ops.len() > 128 {
        return false;
    }
    let (mut byte, mut back) = (None, None);
    for op in &b.ops {
        match op {
            Op::Param(_)
            | Op::Const(_)
            | Op::Bin(..)
            | Op::Eqz(_)
            | Op::Popcnt(_)
            | Op::Select(..) => {}
            Op::Load { size: 1, addr, .. } if byte.is_none() => byte = Some(*addr),
            Op::BrIf(_, Target::Block(e)) if back.is_none() && e.poll.is_none() && e.to == id => {
                back = Some(e)
            }
            Op::Br(Target::Block(e)) if e.poll.is_none() && e.to != id => {}
            _ => return false,
        }
    }
    let (Some(addr), Some(back)) = (byte, back) else {
        return false;
    };
    let Some((ptr, _)) = displacement(&b.ops, addr) else {
        return false;
    };
    displacement(&b.ops, back.args[ptr as usize]) == Some((ptr, 1))
        && back.args[..P_FLAGS as usize]
            .iter()
            .any(|&v| matches!(b.ops[v as usize], Op::Bin(Bin::Mul, ..)))
}

const MIN_ACCESSES: usize = 5;

fn ranges(b: &Block) -> BTreeMap<u32, (i32, i32, usize)> {
    repeated_ranges(b, MIN_ACCESSES)
}

fn repeated_ranges(b: &Block, minimum: usize) -> BTreeMap<u32, (i32, i32, usize)> {
    let mut ranges = all_ranges(b);
    // Amortise the check over several distinct accesses.
    ranges.retain(|_, (lo, hi, count)| *count >= minimum && *lo < *hi);
    ranges
}

/// Guest accesses that participate in the displacement proof. Include
/// both operands of a possible alias, including absolute stores.
fn memory(op: &Op) -> Option<(V, u32)> {
    match *op {
        Op::X87(
            X87::LoadF64(a)
            | X87::StoreF64(a)
            | X87::Arith(_, _, FSrc::Mem64(a))
            | X87::Com(FSrc::Mem64(a)),
        ) => Some((a, 8)),
        Op::Load { addr, size, .. } | Op::Store { addr, size, .. } => Some((addr, u32::from(size))),
        _ => None,
    }
}

fn all_ranges(b: &Block) -> BTreeMap<u32, (i32, i32, usize)> {
    let mut ranges = BTreeMap::new();
    for (a, _) in b.ops.iter().filter_map(memory) {
        if let Some((k, offset)) = displacement(&b.ops, a) {
            let (lo, hi, count) = ranges.entry(k).or_insert((offset, offset, 0));
            *lo = offset.min(*lo);
            *hi = offset.max(*hi);
            *count += 1;
        }
    }
    ranges
}

/// Amortize a single ESP guard over a wrapper that both saves registers
/// and accesses arguments. Other bases would require additional checks.
pub(super) fn stack_frame(b: &Block) -> bool {
    let ranges = ranges(b);
    ranges.len() == 1 && ranges.get(&6).is_some_and(|r| r.2 >= 7)
}

impl Lx<'_> {
    pub(super) fn guest_volatile(&self) -> &'static str {
        if self.preserve_accesses {
            "volatile "
        } else {
            ""
        }
    }
    pub(super) fn check_displacements(&mut self) {
        let bi = self.bi;
        let b = &self.r.blocks[bi];
        let mut ranges = ranges(b);
        if self.addresses.is_folded() {
            ranges.retain(|_, &mut (lo, hi, _)| {
                let (lo, hi) = (lo.min(0), hi.max(0));
                i64::from(hi) - i64::from(lo) <= i64::from(FOLD_MASK)
            });
        }
        if ranges.is_empty() {
            return;
        }
        if !self.r.entries.contains(&(b.pc, bi as B)) {
            return;
        }
        let folded = self.addresses.is_folded();
        let mut ok = "true".to_string();
        for (&k, &(lo, hi, _)) in &ranges {
            let (lo, hi) = (lo.min(0), hi.max(0));
            let name = format!("%b{bi}_base{k}");
            let base = if folded {
                let _ = writeln!(self.body, "  {name}m = and i32 %b{bi}_p{k}, {FOLD_MASK}");
                format!("{name}m")
            } else {
                format!("%b{bi}_p{k}")
            };
            // lo <= 0 <= hi. In unsigned arithmetic the accepted interval is
            // [-lo, max_u - hi]. Bias its lower bound down to zero.
            let max_u = if folded { FOLD_MASK } else { u32::MAX };
            let limit = max_u - hi.wrapping_sub(lo) as u32;
            let _ = writeln!(
                self.body,
                "  {name}low = add i32 {base}, {lo}\n  {name}fits = icmp ule i32 {name}low, {limit}\n  {name}ok = and i1 {ok}, {name}fits"
            );
            ok = format!("{name}ok");
        }
        let _ = writeln!(
            self.body,
            "  br i1 {ok}, label %b{bi}_linear, label %b{bi}_wrap, !prof !5"
        );
        self.label(format!("b{bi}_wrap"));
        self.resume_block(&format!("b{bi}"), &format!("wrap{bi}"));
        self.label(format!("b{bi}_linear"));
        for &k in ranges.keys() {
            self.linear_base(k);
        }
    }

    pub(super) fn resume_block(&mut self, name: &str, _tag: &str) {
        let bi = self.bi;
        let b = &self.r.blocks[bi];
        if self.row.is_some() {
            let args: Vec<_> = (0..NP).map(|k| format!("%b{bi}_p{k}")).collect();
            return self.enter_mid(&args, b.pc);
        }
        for k in 0..NP as u32 {
            if self.dirty & (1 << k) != 0 {
                self.store_state(param_off(k), &format!("%b{bi}_p{k}"));
            }
        }
        // The cold copy has the function's own parameters.
        let mut params = "ptr %st".to_string();
        if self.private_regs {
            params += ", ptr %leaf_regs";
        }
        if self.borrowed_check {
            params += ", ptr %checked";
        }
        let arg_tys: &'static [&'static str] = match (self.private_regs, self.borrowed_check) {
            (false, false) => &["ptr", "ptr", "i32"],
            (true, false) | (false, true) => &["ptr", "ptr", "ptr", "i32"],
            (true, true) => &["ptr", "ptr", "ptr", "ptr", "i32"],
        };
        self.fn_rec
            .call_static(&format!("t_{:x}_resume", self.r.pc), arg_tys);
        self.fn_rec.narrow(b.pc);
        let _ = writeln!(
            self.body,
            "  %{name}_resume = tail call i64 @t_{:x}_resume({params}, ptr %mem, i32 {})\n  ret i64 %{name}_resume",
            self.r.pc, b.pc
        );
    }

    fn linear_base(&mut self, k: u32) {
        let bi = self.bi;
        self.linear_bases |= 1 << k;
        let src = if self.addresses.is_folded() {
            format!("%b{bi}_base{k}m")
        } else {
            format!("%b{bi}_p{k}")
        };
        let z = self.zext_i32(&src, &format!("%b{bi}_base{k}z"));
        let _ = writeln!(
            self.body,
            "  %b{bi}_base{k} = getelementptr i8, ptr %mem, i64 {z}"
        );
    }

    pub(super) fn check_byte_bases(&mut self, to: B, args: &[String]) {
        if let Some(plan) = self.byte_bases
            && to == plan.head
            && self.bi != to as usize
        {
            plan.guard(self, args);
        }
    }

    /// Emit the preheader bounds check and precomputed `%loopbase_{head}_{kb}` host base
    /// pointers for a guarded `LoopBases` loop. Failure branches to exact i32 addressing
    /// at `head.pc` before any loop effects.
    pub(super) fn check_loop_bases(&mut self, to: B, args: &[String]) {
        let Some(guard) = self.loop_bases.guards.get(&(self.bi, to)) else {
            return;
        };
        let head = guard.head;
        let bases = guard.bases.clone();
        let folded = self.addresses.is_folded();
        let max_u = if folded { FOLD_MASK } else { u32::MAX };
        let tag = self.fresh("lb");
        let mut ok = "true".to_string();
        for &(kb, b_lo, b_hi) in &bases {
            let b = if folded {
                let _ = writeln!(
                    self.body,
                    "  %{tag}_m{kb} = and i32 {}, {FOLD_MASK}",
                    args[kb as usize]
                );
                format!("%{tag}_m{kb}")
            } else {
                args[kb as usize].clone()
            };
            let c_name = format!("%{tag}_ok{kb}");
            let fit = if b_lo == 0 && b_hi == max_u {
                "true".to_string()
            } else if b_lo == 0 {
                let _ = writeln!(self.body, "  %{tag}_f{kb} = icmp ule i32 {b}, {b_hi}");
                format!("%{tag}_f{kb}")
            } else if b_hi == max_u {
                let _ = writeln!(self.body, "  %{tag}_f{kb} = icmp uge i32 {b}, {b_lo}");
                format!("%{tag}_f{kb}")
            } else {
                let span = b_hi - b_lo;
                let _ = writeln!(
                    self.body,
                    "  %{tag}_s{kb} = sub i32 {b}, {b_lo}\n  %{tag}_f{kb} = icmp ule i32 %{tag}_s{kb}, {span}"
                );
                format!("%{tag}_f{kb}")
            };
            let _ = writeln!(self.body, "  {c_name} = and i1 {ok}, {fit}");
            ok = c_name;
        }
        let pass = format!("{tag}_go");
        let fail = format!("{tag}_wrap");
        let _ = writeln!(
            self.body,
            "  br i1 {ok}, label %{pass}, label %{fail}, !prof !5"
        );
        self.label(fail);
        let pc = self.r.blocks[head as usize].pc;
        if self.row.is_some() {
            self.enter_mid(args, pc);
        } else {
            for (k, arg) in args.iter().enumerate() {
                self.store_state(param_off(k as u32), arg);
            }
            self.fn_rec
                .call_static(&format!("t_{:x}_resume", self.r.pc), &["ptr", "ptr", "i32"]);
            self.fn_rec.narrow(pc);
            let _ = writeln!(
                self.body,
                "  %{tag}_resume = tail call i64 @t_{:x}_resume(ptr %st, ptr %mem, i32 {pc})\n  ret i64 %{tag}_resume",
                self.r.pc
            );
        }
        self.label(pass);
        let prev_cache = self.cache_write;
        self.cache_write = false;
        // Precompute biased host base pointer(s) ONCE before entering the loop.
        for &(kb, _, _) in &bases {
            let b = if folded {
                format!("%{tag}_m{kb}")
            } else {
                args[kb as usize].clone()
            };
            let z = self.zext_i32(&b, &format!("%{tag}_z{kb}"));
            let _ = writeln!(
                self.body,
                "  %loopbase_{head}_{kb} = getelementptr i8, ptr %mem, i64 {z}"
            );
        }
        self.cache_write = prev_cache;
    }

    /// Emit a widened `LoopBases` access (either static constant-base or preheader-guarded
    /// invariant-base), using `zext` or `sext` per proven interval and verifying with
    /// `@tcir_addr_same` under `Addresses::Checked`.
    fn loop_base_ptr(&mut self, addr: V, exact: &str, names: [&str; 3]) -> Option<String> {
        let [me, index, ptr] = names;
        if !self.fast.is_empty() || self.copy_flags.is_some() || self.index_alias.is_some() {
            return None;
        }
        if let Some(&(ki, shift, ext, disp_u)) =
            self.loop_bases.const_accesses.get(&(self.bi, addr))
        {
            let iv = format!("%b{}_p{ki}", self.bi);
            let ext_i64 = match ext {
                IdxExt::Zext => self.zext_i32(&iv, &format!("{me}{index}")),
                IdxExt::Sext => {
                    let name = format!("%{}", self.fresh("lsx"));
                    let _ = writeln!(self.body, "  {name} = sext i32 {iv} to i64");
                    name
                }
            };
            let ix = if shift == 0 {
                ext_i64
            } else {
                let name = format!("%{}", self.fresh("lsh"));
                let _ = writeln!(self.body, "  {name} = shl i64 {ext_i64}, {shift}");
                name
            };
            if self.addresses == Addresses::Checked {
                let widened = if disp_u == 0 {
                    ix.clone()
                } else {
                    let f = format!("%{}", self.fresh("laf"));
                    let _ = writeln!(self.body, "  {f} = add i64 {ix}, {disp_u}");
                    f
                };
                self.emit_addr_check(exact, &widened, &format!("{me}{index}"));
            }
            return Some(if disp_u == 0 {
                self.intern_base_ptr("%mem", &ix, false, &format!("{me}{ptr}"))
            } else if disp_u <= i32::MAX as u64 {
                let p0 = self.intern_base_ptr("%mem", &ix, false, &format!("{me}{ptr}b"));
                self.intern_final_ptr(&p0, disp_u as i64, &format!("{me}{ptr}"))
            } else {
                let biased = self.intern_base_ptr(
                    "%mem",
                    &disp_u.to_string(),
                    false,
                    &format!("{me}{ptr}b"),
                );
                self.intern_base_ptr(&biased, &ix, false, &format!("{me}{ptr}"))
            });
        }
        if let Some(&(head, kb, idx, disp)) = self.loop_bases.guarded_accesses.get(&(self.bi, addr))
        {
            let base_ptr = format!("%loopbase_{head}_{kb}");
            let (p0, ix_opt) = match idx {
                Some((ki, shift, ext)) => {
                    let iv = format!("%b{}_p{ki}", self.bi);
                    let ext_i64 = match ext {
                        IdxExt::Zext => self.zext_i32(&iv, &format!("{me}{index}")),
                        IdxExt::Sext => {
                            let name = format!("%{}", self.fresh("lsx"));
                            let _ = writeln!(self.body, "  {name} = sext i32 {iv} to i64");
                            name
                        }
                    };
                    let ix = if shift == 0 {
                        ext_i64
                    } else {
                        let name = format!("%{}", self.fresh("lsh"));
                        let _ = writeln!(self.body, "  {name} = shl i64 {ext_i64}, {shift}");
                        name
                    };
                    let p0 = self.intern_base_ptr(&base_ptr, &ix, false, &format!("{me}{ptr}b"));
                    (p0, Some(ix))
                }
                None => (base_ptr, None),
            };
            if self.addresses == Addresses::Checked {
                let bv = format!("%b{}_p{kb}", self.bi);
                let bz = self.zext_i32(&bv, &format!("{me}{index}b"));
                let mut widened = bz;
                if let Some(ix) = ix_opt {
                    let s = format!("%{}", self.fresh("las"));
                    let _ = writeln!(self.body, "  {s} = add i64 {widened}, {ix}");
                    widened = s;
                }
                if disp != 0 {
                    let f = format!("%{}", self.fresh("laf"));
                    let _ = writeln!(self.body, "  {f} = add i64 {widened}, {}", i64::from(disp));
                    widened = f;
                }
                self.emit_addr_check(exact, &widened, &format!("{me}{index}"));
            }
            return Some(self.intern_final_ptr(&p0, i64::from(disp), &format!("{me}{ptr}")));
        }
        None
    }

    /// Whether address interning can safely read from `addr_cache`.
    pub(super) fn can_read_addr_cache(&self) -> bool {
        self.fast.is_empty() && self.copy_flags.is_none() && self.index_alias.is_none()
    }

    /// Whether address interning can safely write new entries to `addr_cache`
    /// (must dominate all subsequent ops in the block).
    pub(super) fn can_write_addr_cache(&self) -> bool {
        self.cache_write && self.can_read_addr_cache()
    }

    /// Under `Addresses::Folded`, mask `val` (`i32`) with `FOLD_MASK` (`0x1fff_ffff`),
    /// folding integer literals at compile time and interning `and i32` per block.
    /// In all other address modes, returns `val` unchanged.
    pub(super) fn fold_i32(&mut self, val: &str, fallback_name: &str) -> String {
        if !self.addresses.is_folded() {
            return val.to_string();
        }
        if let Ok(n) = val.parse::<i32>() {
            return ((n as u32 & FOLD_MASK) as i32).to_string();
        }
        if self.can_read_addr_cache()
            && let Some(f) = self.addr_cache.folded_i32.get(val)
        {
            return f.clone();
        }
        let name = if self.can_write_addr_cache() {
            self.addr_cache.next_id += 1;
            format!("%b{}_af{}", self.bi, self.addr_cache.next_id)
        } else {
            fallback_name.to_string()
        };
        let _ = writeln!(self.body, "  {name} = and i32 {val}, {FOLD_MASK}");
        if self.can_write_addr_cache() {
            self.addr_cache
                .folded_i32
                .insert(val.to_string(), name.clone());
        }
        name
    }

    /// Return a zero-extended `i64` SSA name for `val` (`i32`), reusing any cached
    /// representative or emitting `zext i32 {val} to i64` as `{fallback_name}`.
    pub(super) fn zext_i32(&mut self, val: &str, fallback_name: &str) -> String {
        if let Ok(n) = val.parse::<i32>() {
            return u64::from(n as u32).to_string();
        }
        if self.can_read_addr_cache()
            && let Some(z) = self.addr_cache.zexts.get(val)
        {
            return z.clone();
        }
        let name = if self.can_write_addr_cache() {
            self.addr_cache.next_id += 1;
            format!("%b{}_az{}", self.bi, self.addr_cache.next_id)
        } else {
            fallback_name.to_string()
        };
        let _ = writeln!(self.body, "  {name} = zext i32 {val} to i64");
        if self.can_write_addr_cache() {
            self.addr_cache.zexts.insert(val.to_string(), name.clone());
        }
        name
    }

    /// Interned `getelementptr i8, ptr {mem_base}, i64 {offset_i64}`.
    fn intern_base_ptr(
        &mut self,
        mem_base: &str,
        offset_i64: &str,
        is_flat: bool,
        fallback_name: &str,
    ) -> String {
        let key = (mem_base.to_string(), offset_i64.to_string());
        if self.can_read_addr_cache()
            && let Some(p) = self.addr_cache.base_ptrs.get(&key)
        {
            return p.clone();
        }
        let name = if self.can_write_addr_cache() {
            self.addr_cache.next_id += 1;
            let suffix = if is_flat { "flat" } else { "" };
            format!("%b{}_ar{}{suffix}", self.bi, self.addr_cache.next_id)
        } else {
            fallback_name.to_string()
        };
        let _ = writeln!(
            self.body,
            "  {name} = getelementptr i8, ptr {mem_base}, i64 {offset_i64}"
        );
        if self.can_write_addr_cache() {
            self.addr_cache.base_ptrs.insert(key, name.clone());
        }
        name
    }

    /// Interned `getelementptr i8, ptr {base_ptr}, i64 {disp}`.
    fn intern_final_ptr(&mut self, base_ptr: &str, disp: i64, fallback_name: &str) -> String {
        if disp == 0 {
            return base_ptr.to_string();
        }
        let key = (base_ptr.to_string(), disp);
        if self.can_read_addr_cache()
            && let Some(p) = self.addr_cache.final_ptrs.get(&key)
        {
            return p.clone();
        }
        let name = if self.can_write_addr_cache() {
            self.addr_cache.next_id += 1;
            format!("%b{}_ap{}", self.bi, self.addr_cache.next_id)
        } else {
            fallback_name.to_string()
        };
        let _ = writeln!(
            self.body,
            "  {name} = getelementptr i8, ptr {base_ptr}, i64 {disp}"
        );
        if self.can_write_addr_cache() {
            self.addr_cache.final_ptrs.insert(key, name.clone());
        }
        name
    }

    /// Interned 32-bit scaled index `shl i32 {val(x)}, {shift}`.
    fn intern_scaled_i32(&mut self, x: V, shift: u32, fallback_name: &str) -> String {
        if shift == 0 {
            return self.val(x);
        }
        let key = (x, shift);
        if self.can_read_addr_cache()
            && let Some(s) = self.addr_cache.scaled_i32.get(&key)
        {
            return s.clone();
        }
        let xv = self.val(x);
        let name = if self.can_write_addr_cache() {
            self.addr_cache.next_id += 1;
            format!("%b{}_as{}", self.bi, self.addr_cache.next_id)
        } else {
            fallback_name.to_string()
        };
        let _ = writeln!(self.body, "  {name} = shl i32 {xv}, {shift}");
        if self.can_write_addr_cache() {
            self.addr_cache.scaled_i32.insert(key, name.clone());
        }
        name
    }

    /// Interned 32-bit root value `(base + (index << shift)) mod 2^32`.
    fn intern_root_i32(&mut self, root: Root, me: &str, index: &str) -> String {
        match (root.base, root.index) {
            (Some(b), None) => self.val(b),
            (None, Some((x, shift))) => self.intern_scaled_i32(x, shift, &format!("{me}{index}s")),
            (Some(b), Some((x, shift))) => {
                if self.can_read_addr_cache()
                    && let Some(r) = self.addr_cache.roots_i32.get(&root)
                {
                    return r.clone();
                }
                let bv = self.val(b);
                let other = self.intern_scaled_i32(x, shift, &format!("{me}{index}s"));
                let name = if self.can_write_addr_cache() {
                    self.addr_cache.next_id += 1;
                    format!("%b{}_a32_{}", self.bi, self.addr_cache.next_id)
                } else {
                    format!("{me}{index}r")
                };
                let _ = writeln!(self.body, "  {name} = add i32 {bv}, {other}");
                if self.can_write_addr_cache() {
                    self.addr_cache.roots_i32.insert(root, name.clone());
                }
                name
            }
            (None, None) => "0".into(),
        }
    }

    /// Emit `Addresses::Checked` dynamic assertion comparing `exact` (`i32`) against
    /// widened `i64` byte offset `widened_i64`.
    fn emit_addr_check(&mut self, exact: &str, widened_i64: &str, tag: &str) {
        self.declare("declare void @llvm.trap()".into());
        self.declare(ADDR_SAME.into());
        let w = self.zext_i32(exact, &format!("{tag}w"));
        let _ = writeln!(
            self.body,
            "  call void @tcir_addr_same(i64 {w}, i64 {widened_i64})"
        );
    }

    /// The guest address `addr + below` as a root and the constant that
    /// Addresses::Flat adds outside the 32-bit sum, if it takes that form.
    /// (`apart` is of the block being emitted; for a callback's latch in
    /// its caller's block it only picks another form.)
    fn flat(&self, addr: V, below: i32) -> Option<(Root, i32)> {
        if !self.addresses.is_flat() {
            return None;
        }
        let ops = &self.r.blocks[self.bi].ops;
        let (root, c) = root_offset(ops, addr);
        let c = c.wrapping_add(below);
        let flat = !root.is_const()
            && c != 0
            && (-FLAT_MAX..=FLAT_MAX).contains(&c)
            && !self.apart.contains(&(root, c));
        flat.then_some((root, c))
    }

    /// Emit a provably wrap-free constant-base + bounded-index address:
    /// `%mem + (zext(x) << shift) + disp_u` (using `disp32` when `disp_u <= i32::MAX`,
    /// or `biased = %mem + disp_u` when outside signed `disp32`).
    fn bounded_const_ptr(
        &mut self,
        x: V,
        shift: u32,
        disp: i32,
        exact: &str,
        [me, index, ptr]: [&str; 3],
    ) -> String {
        let disp_u = u64::from(disp as u32);
        let xv = self.val(x);
        let xz = self.zext_i32(&xv, &format!("{me}{index}"));
        let ix = if shift == 0 {
            xz
        } else {
            let key = (xz.clone(), shift);
            if self.can_read_addr_cache()
                && let Some(s) = self.addr_cache.scaled_i64.get(&key)
            {
                s.clone()
            } else {
                let name = if self.can_write_addr_cache() {
                    self.addr_cache.next_id += 1;
                    format!("%b{}_as64_{}", self.bi, self.addr_cache.next_id)
                } else {
                    format!("{me}{index}s64")
                };
                let _ = writeln!(self.body, "  {name} = shl i64 {xz}, {shift}");
                if self.can_write_addr_cache() {
                    self.addr_cache.scaled_i64.insert(key, name.clone());
                }
                name
            }
        };
        if self.addresses == Addresses::Checked {
            let widened = if disp_u == 0 {
                ix.clone()
            } else {
                let f = format!("%{}", self.fresh("af"));
                let _ = writeln!(self.body, "  {f} = add i64 {ix}, {disp_u}");
                f
            };
            self.emit_addr_check(exact, &widened, &format!("{me}{index}"));
        }
        if disp_u == 0 {
            return self.intern_base_ptr("%mem", &ix, false, &format!("{me}{ptr}"));
        }
        if disp_u <= i32::MAX as u64 {
            let p0 = self.intern_base_ptr("%mem", &ix, false, &format!("{me}{ptr}b"));
            self.intern_final_ptr(&p0, disp_u as i64, &format!("{me}{ptr}"))
        } else {
            // Displacement outside signed disp32: include it in an interned biased base.
            let biased =
                self.intern_base_ptr("%mem", &disp_u.to_string(), false, &format!("{me}{ptr}b"));
            self.intern_base_ptr(&biased, &ix, false, &format!("{me}{ptr}"))
        }
    }

    /// The host pointer `{me}{ptr}` of the guest address `addr + below`,
    /// in the form guest_ptr documents, and nothing but that form: no
    /// check made for other accesses applies. `exact` is the guest's own
    /// 32-bit sum.
    fn plain_ptr(&mut self, addr: V, below: i32, exact: &str, names: [&str; 3]) -> String {
        let [me, index, ptr] = names;
        if below == 0
            && self.addresses != Addresses::Wrapping
            && let Some(p) = self.loop_base_ptr(addr, exact, names)
        {
            return p;
        }
        if below == 0
            && self.fast.is_empty()
            && self.addresses.is_flat()
            && let Some((base, d)) = self.frame.slot(self.at, addr)
            && (-FLAT_MAX..=FLAT_MAX).contains(&d)
        {
            let base = base.to_string();
            return self.flat_ptr(&base, d, exact, names, d != 0);
        }
        let ops = &self.r.blocks[self.bi].ops;
        let (root, raw_c) = root_offset(ops, addr);
        let c = raw_c.wrapping_add(below);
        if root.is_const() {
            let masked = if self.addresses.is_folded() {
                (c as u32) & FOLD_MASK
            } else {
                c as u32
            };
            let disp_u = u64::from(masked).to_string();
            return self.intern_base_ptr("%mem", &disp_u, false, &format!("{me}{ptr}"));
        }
        if self.addresses != Addresses::Wrapping {
            if self.addresses.is_flat() {
                if let Some((root, c)) = self.flat(addr, below) {
                    let base = self.intern_root_i32(root, me, index);
                    return self.flat_ptr(&base, c, exact, names, true);
                }
                if c == 0 && !self.apart.contains(&(root, 0)) {
                    let is_flat = self.addr_cache.flat_roots.contains(&root);
                    let base = self.intern_root_i32(root, me, index);
                    return self.flat_ptr(&base, 0, exact, names, is_flat);
                }
            }
            // Constant base + bounded single register or bounded scaled index:
            // proved wrap-free (and fold-boundary-free under Folded), so the
            // widened sum equals zext(fold(guest_ea)).
            match (root.base, root.index) {
                (Some(x), None) if !self.apart.contains(&(root, c)) => {
                    if let Some(disp_u) = bounded_const_disp(ops, x, 0, c, self.addresses) {
                        return self.bounded_const_ptr(x, 0, disp_u as i32, exact, names);
                    }
                }
                (None, Some((x, shift))) if !self.apart.contains(&(root, c)) => {
                    if let Some(disp_u) = bounded_const_disp(ops, x, shift, c, self.addresses) {
                        return self.bounded_const_ptr(x, shift, disp_u as i32, exact, names);
                    }
                }
                _ => {}
            }
        }
        let exact = self.fold_i32(exact, &format!("{me}{index}f"));
        let z = self.zext_i32(&exact, &format!("{me}{index}"));
        self.intern_base_ptr("%mem", &z, false, &format!("{me}{ptr}"))
    }

    /// Where a call's return address goes: `{me}sp`, four below the
    /// outgoing ESP `sp`. The same form as guest_ptr's, so that another
    /// access to the slot is visibly the same address.
    pub(super) fn return_slot(&mut self, sp: V, me: &str) -> String {
        self.plain_ptr(sp, -4, &format!("{me}sp"), [me, "spz", "spp"])
    }

    /// The operand of an 8- or 16-byte integer access, which the
    /// displacement checks behind guest_ptr's other forms leave out.
    pub(super) fn wide_ptr(&mut self, addr: V, me: &str) -> String {
        let exact = self.val(addr);
        self.plain_ptr(addr, 0, &exact, [me, "a", "p"])
    }

    /// `%mem + zext(base) + d` as an interned pointer. `exact` is the guest's own
    /// 32-bit sum, compared first under Addresses::Checked. No `inbounds`
    /// or `nuw` on either step: where the sum wraps, a 32-bit target must
    /// wrap with it (wasm folds only a non-wrapping constant into the
    /// access's offset, which does not wrap).
    fn flat_ptr(
        &mut self,
        base: &str,
        d: i32,
        exact: &str,
        [me, index, ptr]: [&str; 3],
        is_flat: bool,
    ) -> String {
        let z = self.zext_i32(base, &format!("{me}{index}"));
        let base_ptr = self.intern_base_ptr("%mem", &z, is_flat, &format!("{me}{ptr}flat"));
        if d == 0 {
            return base_ptr;
        }
        let key = (base_ptr.clone(), i64::from(d));
        if self.can_read_addr_cache()
            && let Some(p) = self.addr_cache.final_ptrs.get(&key)
        {
            return p.clone();
        }
        if self.addresses == Addresses::Checked {
            // A call, not a branch: callers name their own blocks in PHIs.
            let f = format!("%{}", self.fresh("af"));
            let _ = writeln!(self.body, "  {f} = add i64 {z}, {d}");
            self.emit_addr_check(exact, &f, &format!("{me}{index}"));
        }
        self.intern_final_ptr(&base_ptr, i64::from(d), &format!("{me}{ptr}"))
    }

    /// Share the base only for address operands covered by check_displacements.
    /// Keep the short scalar operand names stable in unchanged modules.
    ///
    /// Otherwise, under Addresses::Flat, an address `r + c` with a constant
    /// 0 < |c| <= FLAT_MAX is `%mem + zext(r) + c`, which a host addressing
    /// mode holds: the wrapping form costs an instruction to form r + c
    /// first. A field or stack slot is then one expression in every block
    /// that has the same r. r is a value or the 32-bit sum of two
    /// (root_offset: a base and a scaled index, whose sum can wrap and so
    /// stays 32-bit; several fields then share it).
    ///
    /// The two forms differ only where r + c leaves the 32-bit range: the
    /// wrapping form then touches the other end of the guest (its first
    /// 64 KiB going up, its last going down), this one the bytes the
    /// runtime reserves beyond the end that was crossed. tc asks for it
    /// only where neither end is memory the program has (tc tcir.rs
    /// flat_addresses):
    ///  - a 32-bit Windows image. Windows maps nothing in the first 64 KiB
    ///    (the null page and the rest of its allocation unit) or the last
    ///    (the kernel's), nor does the runtime (mapping.rs LOWEST_AUTO, the
    ///    image's own mappings checked by tc), so a program that runs on
    ///    Windows forms such an address only for an access that faults.
    ///    The runtime raises no exception for one in either form, and the
    ///    reserve in front has the protection of the guest's top
    ///    (runtime memory.rs NATIVE_GUARD, winapi crash.rs guard_guest). A
    ///    null pointer's own field, [0 + c] with c > 0, crosses nothing:
    ///    one address in both forms;
    ///  - not a DOS program: its first 64 KiB hold the BIOS data area and
    ///    the interrupt vectors, and a real mode or flat pointer may wrap
    ///    into them on purpose;
    ///  - no runtime feature that gives meaning to an access there:
    ///    null_page_check reports accesses in the null page, guest-fold
    ///    maps high addresses onto low ones. IR mode refuses to build
    ///    with either (runtime ir_mode_check!), and this depends on it.
    ///
    /// On a 32-bit target (wasm32) the host pointer itself wraps, both
    /// forms are the same address and nothing is reserved (flat_ptr keeps
    /// it so). No step of a guest address carries `inbounds` or `nuw`, here
    /// or anywhere else in the shared text: with either flag llc for wasm32
    /// folds the constant into the access's offset operand, which is added
    /// without wrapping, and the access traps where the guest's sum wraps
    /// (tests_tcexec_addr.rs guest_steps_may_wrap and
    /// wasm32_adds_the_constant_before_the_access).
    ///
    /// The JIT keeps Addresses::Wrapping, and so does one of two
    /// neighbouring words that hold neighbouring registers
    /// (neighbours_apart).
    pub(super) fn guest_ptr(&mut self, addr: V, me: &str, wide: bool) -> String {
        let (index, ptr) = if wide { ("addr", "mem") } else { ("a", "p") };
        if let Some(plan) = self.byte_bases
            && plan.head as usize == self.bi
            && let Some(j) = plan.streams.iter().position(|&(v, ..)| v == addr)
        {
            let count = format!("%b{}_p{}", self.bi, plan.count);
            let z = self.zext_i32(&count, &format!("{me}{index}"));
            return self.intern_base_ptr(&format!("%lookup{j}"), &z, false, &format!("{me}{ptr}"));
        } else if self.linear_bases != 0
            && let Some((k, offset)) = displacement(&self.r.blocks[self.bi].ops, addr)
            && self.linear_bases & (1 << k) != 0
        {
            return self.intern_final_ptr(
                &format!("%b{}_base{k}", self.bi),
                i64::from(offset),
                &format!("{me}{ptr}"),
            );
        } else {
            let exact = self.val(addr);
            return self.plain_ptr(addr, 0, &exact, [me, index, ptr]);
        }
    }

    /// Whether `[start, end_incl]` lies completely inside one provably immutable PE range.
    fn in_ro_range(&self, start: u64, end_incl: u64) -> bool {
        if self.ro_ranges.is_empty() || end_incl < start || end_incl > u64::from(u32::MAX) {
            return false;
        }
        let (s, e_incl) = (start as u32, end_incl as u32);
        self.ro_ranges
            .iter()
            .any(|r| s >= r.start && e_incl < r.end)
    }

    /// Return `, !invariant.load !{}` for a non-volatile guest load whose entire access
    /// `[addr, addr + size)` is proved to stay strictly inside a single read-only PE range.
    pub(super) fn ro_load_tag(&self, addr: V, size: u32) -> &'static str {
        if self.ro_ranges.is_empty() || !self.guest_volatile().is_empty() || size == 0 {
            return "";
        }
        let ops = &self.r.blocks[self.bi].ops;
        let (root, disp) = root_offset(ops, addr);
        if root.is_const() {
            let start = u64::from(disp as u32);
            if self.in_ro_range(start, start + u64::from(size - 1)) {
                return ", !invariant.load !{}";
            }
            return "";
        }
        if let Some(&(min_ea, max_start)) = self.loop_bases.const_extrema.get(&(self.bi, addr))
            && self.in_ro_range(min_ea, max_start + u64::from(size - 1))
        {
            return ", !invariant.load !{}";
        }
        match (root.base, root.index) {
            (Some(x), None) => {
                let (lo, hi) = local_u32_range(ops, x);
                let base = u64::from(disp as u32);
                if let Some(end_incl) = base
                    .checked_add(u64::from(hi))
                    .and_then(|v| v.checked_add(u64::from(size - 1)))
                    && self.in_ro_range(base + u64::from(lo), end_incl)
                {
                    return ", !invariant.load !{}";
                }
            }
            (None, Some((x, shift))) => {
                let (lo, hi) = local_u32_range(ops, x);
                let base = u64::from(disp as u32);
                let lo_s = u64::from(lo) << shift;
                let hi_s = u64::from(hi) << shift;
                if let Some(end_incl) = base
                    .checked_add(hi_s)
                    .and_then(|v| v.checked_add(u64::from(size - 1)))
                    && self.in_ro_range(base + lo_s, end_incl)
                {
                    return ", !invariant.load !{}";
                }
            }
            _ => {}
        }
        ""
    }

    /// Emit a K18-folded single-use 4-byte load directly as `float` at `{dst}`.
    pub(super) fn emit_folded_f32(&mut self, load_idx: usize, dst: &str) {
        let Op::Load { addr, .. } = self.r.blocks[self.bi].ops[load_idx] else {
            unreachable!("folded f32 source must be Op::Load");
        };
        let saved_at = self.at;
        self.at = load_idx;
        let me = format!("%b{}_v{load_idx}", self.bi);
        let p = self.guest_ptr(addr, &me, false);
        let tag = self.frame.of(load_idx);
        let ro = self.ro_load_tag(addr, 4);
        self.at = saved_at;
        self.emit_guest_load(load_idx, addr, &p, "float", 4, "", &tag, ro, dst);
    }

    /// Emit a K18-folded single-use 4-byte load directly as `i32` at `{dst}`.
    pub(super) fn emit_folded_i32(&mut self, load_idx: usize, dst: &str) {
        let Op::Load { addr, .. } = self.r.blocks[self.bi].ops[load_idx] else {
            unreachable!("folded i32 source must be Op::Load");
        };
        let saved_at = self.at;
        self.at = load_idx;
        let me = format!("%b{}_v{load_idx}", self.bi);
        let p = self.guest_ptr(addr, &me, false);
        let tag = self.frame.of(load_idx);
        let ro = self.ro_load_tag(addr, 4);
        self.at = saved_at;
        self.emit_guest_load(load_idx, addr, &p, "i32", 4, "", &tag, ro, dst);
    }

    /// Emit a K18-folded single-use 8-byte load directly as `double` at `{dst}`.
    pub(super) fn emit_folded_f64(&mut self, spec: FoldF64, dst: &str) {
        let saved_at = self.at;
        match spec {
            FoldF64::Wide { load_idx, addr } => {
                self.at = load_idx;
                let me = format!("%b{}_v{load_idx}", self.bi);
                let p = self.wide_ptr(addr, &me);
                let tag = self.frame.of(load_idx);
                let ro = self.ro_load_tag(addr, 8);
                self.at = saved_at;
                self.emit_guest_load(load_idx, addr, &p, "double", 8, "", &tag, ro, dst);
            }
            FoldF64::Pair {
                lo_idx,
                addr_lo,
                addr_hi,
            } => {
                self.at = lo_idx;
                let me = format!("%b{}_v{lo_idx}", self.bi);
                let p = self.guest_ptr(addr_lo, &me, false);
                let tag = self.frame.of(lo_idx);
                let ro = self.ro_load_tag(addr_lo, 8);
                if self.addresses == Addresses::Checked {
                    let lo_v = self.val(addr_lo);
                    let hi_v = self.val(addr_hi);
                    let lo_z = self.zext_i32(&lo_v, &format!("{me}fz"));
                    let hi_f = format!("%{}", self.fresh("pf"));
                    let _ = writeln!(self.body, "  {hi_f} = add i64 {lo_z}, 4");
                    self.emit_addr_check(&hi_v, &hi_f, &format!("{me}p"));
                }
                self.at = saved_at;
                self.emit_guest_load(lo_idx, addr_lo, &p, "double", 8, "", &tag, ro, dst);
            }
        }
    }
}

/// Source of a single-use 64-bit load folded directly into a `double` consumer (K18).
#[derive(Clone, Copy)]
pub(super) enum FoldF64 {
    /// `Op::Load64(addr)` + `Op::PackedLane { of, lane: 1 }`.
    Wide { load_idx: usize, addr: V },
    /// Adjacent 4-byte `Op::Load` pair (`addr_hi == addr_lo + 4`) under `Flat`/`Checked`.
    Pair {
        lo_idx: usize,
        addr_lo: V,
        addr_hi: V,
    },
}

/// Same-block single-use load folding plan (K18).
/// Sinks single-use loads next to their sole consumer ONLY across pure nontrapping ops,
/// emitting the consumer's scalar type (`float`, `double`, `i32`) directly and preserving
/// FP operand order, fault order, volatile/atomic count, helper, and alias boundaries.
#[derive(Default)]
pub(super) struct FoldPlan {
    pub skip: HashSet<usize>,
    pub f32_loads: HashMap<(usize, V), usize>,
    pub f64_loads: HashMap<usize, FoldF64>,
    pub i32_loads: HashMap<(usize, V), usize>,
}

fn is_pure_nontrapping(op: &Op) -> bool {
    matches!(
        op,
        Op::Param(_)
            | Op::Const(_)
            | Op::Bin(..)
            | Op::Eqz(_)
            | Op::Popcnt(_)
            | Op::Select(..)
            | Op::I32ToF32(_)
            | Op::F32ToI32(_)
            | Op::F32ToI32Near(_)
            | Op::F32Sqrt(_)
            | Op::InRanges(..)
            | Op::Packed { .. }
            | Op::PackedLane { .. }
    )
}

impl FoldPlan {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn analyze(
        ops: &[Op],
        range: std::ops::Range<usize>,
        addresses: Addresses,
        apart: &Apart,
        frame: &frame::Tags,
        zext_defs: &HashSet<V>,
        blocked_loads: &HashSet<usize>,
    ) -> Self {
        let mut plan = Self::default();
        let mut uses = vec![0u32; ops.len()];
        let mut root_blocked = HashSet::new();
        for op in ops {
            inputs(op, |v| {
                if let Some(u) = uses.get_mut(v as usize) {
                    *u = u.saturating_add(1);
                }
            });
            let addr = match *op {
                Op::Load { addr, .. }
                | Op::Store { addr, .. }
                | Op::Load64(addr)
                | Op::Store64(addr, _)
                | Op::Load128(addr)
                | Op::Store128(addr, _)
                | Op::X87(
                    X87::LoadF64(addr)
                    | X87::StoreF64(addr)
                    | X87::Arith(_, _, FSrc::Mem64(addr))
                    | X87::Com(FSrc::Mem64(addr)),
                ) => Some(addr),
                Op::Call(ref c) => Some(c.exit.state[P_ESP as usize]),
                _ => None,
            };
            if let Some(addr) = addr {
                let (root, _) = root_offset(ops, addr);
                if let Some(b) = root.base {
                    root_blocked.insert(b as usize);
                }
                if let Some((i, _)) = root.index {
                    root_blocked.insert(i as usize);
                }
            }
        }
        let pure_between = |from: usize, to: usize, allow: Option<usize>| -> bool {
            if from >= to {
                return false;
            }
            ((from + 1)..to).all(|k| Some(k) == allow || is_pure_nontrapping(&ops[k]))
        };
        let eligible_f32_or_i32 =
            |ld: V, consumer: usize, skip: &HashSet<usize>| -> Option<usize> {
                let li = ld as usize;
                if !range.contains(&li)
                    || li >= consumer
                    || uses[li] != 1
                    || blocked_loads.contains(&li)
                    || root_blocked.contains(&li)
                    || zext_defs.contains(&ld)
                    || skip.contains(&li)
                {
                    return None;
                }
                if !matches!(ops[li], Op::Load { size: 4, .. }) {
                    return None;
                }
                pure_between(li, consumer, None).then_some(li)
            };
        let try_f64 = |lo: V,
                       hi: V,
                       consumer: usize,
                       skip: &HashSet<usize>|
         -> Option<(FoldF64, [usize; 2])> {
            let (li, hi_i) = (lo as usize, hi as usize);
            if li == hi_i
                || !range.contains(&li)
                || !range.contains(&hi_i)
                || li >= consumer
                || hi_i >= consumer
                || blocked_loads.contains(&li)
                || blocked_loads.contains(&hi_i)
                || root_blocked.contains(&li)
                || root_blocked.contains(&hi_i)
                || skip.contains(&li)
                || skip.contains(&hi_i)
            {
                return None;
            }
            // Case 1: Op::Load64(addr) + Op::PackedLane { of: lo, lane: 1 } (valid in all modes).
            if let (Op::Load64(addr), Op::PackedLane { of, lane: 1 }) = (&ops[li], &ops[hi_i])
                && *of == lo
                && uses[li] == 2
                && uses[hi_i] == 1
                && !zext_defs.contains(&lo)
                && !zext_defs.contains(&hi)
                && pure_between(li, consumer, Some(hi_i))
            {
                return Some((
                    FoldF64::Wide {
                        load_idx: li,
                        addr: *addr,
                    },
                    [li, hi_i],
                ));
            }
            // Case 2: Adjacent 4-byte Op::Load pair under Flat/Checked (not Wrapping or Folded,
            // where `a0` and `a0 + 4` may straddle 4 GiB wrap or a 512 MiB fold boundary).
            if addresses.is_flat()
                && let (
                    Op::Load {
                        size: 4,
                        signed: false,
                        addr: a0,
                    },
                    Op::Load {
                        size: 4,
                        signed: false,
                        addr: a4,
                    },
                ) = (&ops[li], &ops[hi_i])
                && uses[li] == 1
                && uses[hi_i] == 1
                && !zext_defs.contains(&lo)
                && !zext_defs.contains(&hi)
                && frame.of(li) == frame.of(hi_i)
            {
                let (r0, d0) = root_offset(ops, *a0);
                let (r4, d4) = root_offset(ops, *a4);
                if r0 == r4
                    && d0.checked_add(4) == Some(d4)
                    && !apart.contains(&(r0, d0))
                    && !apart.contains(&(r4, d4))
                {
                    let (first, second) = if li < hi_i { (li, hi_i) } else { (hi_i, li) };
                    if pure_between(first, consumer, Some(second)) {
                        return Some((
                            FoldF64::Pair {
                                lo_idx: li,
                                addr_lo: *a0,
                                addr_hi: *a4,
                            },
                            [li, hi_i],
                        ));
                    }
                }
            }
            None
        };

        for c in range.clone() {
            match ops[c] {
                Op::Bin(
                    Bin::FAdd
                    | Bin::FSub
                    | Bin::FMul
                    | Bin::FDiv
                    | Bin::FEq
                    | Bin::FLt
                    | Bin::FLe
                    | Bin::FUno,
                    x,
                    y,
                ) => {
                    // Prefer RHS (memory-capable side) without swapping FP operand order.
                    if let Some(li) = eligible_f32_or_i32(y, c, &plan.skip) {
                        plan.skip.insert(li);
                        plan.f32_loads.insert((c, y), li);
                    } else if let Some(li) = eligible_f32_or_i32(x, c, &plan.skip) {
                        plan.skip.insert(li);
                        plan.f32_loads.insert((c, x), li);
                    }
                }
                Op::X87(
                    X87::PushF32(v) | X87::Arith(_, _, FSrc::F32(v)) | X87::Com(FSrc::F32(v)),
                )
                | Op::Sd(
                    Sd::Arith(_, _, SdSrc::F32(v))
                    | Sd::ArithHi(_, _, SdSrc::F32(v))
                    | Sd::Cmp(_, SdSrc::F32(v))
                    | Sd::ToI32(SdSrc::F32(v), _)
                    | Sd::ToF32(SdSrc::F32(v)),
                )
                | Op::F32ToI32(v)
                | Op::F32ToI32Near(v)
                | Op::F32Sqrt(v) => {
                    if let Some(li) = eligible_f32_or_i32(v, c, &plan.skip) {
                        plan.skip.insert(li);
                        plan.f32_loads.insert((c, v), li);
                    }
                }
                Op::Sd(
                    Sd::Arith(_, _, SdSrc::Mem(lo, hi))
                    | Sd::ArithHi(_, _, SdSrc::Mem(lo, hi))
                    | Sd::Cmp(_, SdSrc::Mem(lo, hi))
                    | Sd::ToI32(SdSrc::Mem(lo, hi), _)
                    | Sd::ToF32(SdSrc::Mem(lo, hi)),
                )
                | Op::X87(
                    X87::PushF64(lo, hi)
                    | X87::Arith(_, _, FSrc::F64(lo, hi))
                    | X87::Com(FSrc::F64(lo, hi)),
                ) => {
                    if let Some((spec, [a, b])) = try_f64(lo, hi, c, &plan.skip) {
                        plan.skip.insert(a);
                        plan.skip.insert(b);
                        plan.f64_loads.insert(c, spec);
                    }
                }
                Op::Bin(
                    Bin::Add
                    | Bin::Sub
                    | Bin::And
                    | Bin::Or
                    | Bin::Xor
                    | Bin::Mul
                    | Bin::Eq
                    | Bin::Ne
                    | Bin::LtU
                    | Bin::LtS
                    | Bin::LeU
                    | Bin::LeS
                    | Bin::GtU
                    | Bin::GtS
                    | Bin::GeU
                    | Bin::GeS,
                    x,
                    y,
                ) => {
                    if let Some(li) = eligible_f32_or_i32(y, c, &plan.skip) {
                        plan.skip.insert(li);
                        plan.i32_loads.insert((c, y), li);
                    } else if let Some(li) = eligible_f32_or_i32(x, c, &plan.skip) {
                        plan.skip.insert(li);
                        plan.i32_loads.insert((c, x), li);
                    }
                }
                Op::Eqz(v) => {
                    if let Some(li) = eligible_f32_or_i32(v, c, &plan.skip) {
                        plan.skip.insert(li);
                        plan.i32_loads.insert((c, v), li);
                    }
                }
                _ => {}
            }
        }
        plan
    }
}
