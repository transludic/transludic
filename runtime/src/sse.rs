//! SSE/SSE2 helpers for 64-bit code (x86-64 does its float math in SSE, not x87). The XMM
//! registers live in `CPU::xmm` as u128s; translated code works on their lanes in place.
//! See x64/PLAN.md for what is and isn't modelled (MXCSR rounding modes, FTZ/DAZ).

use crate::{FlagSet, Flags};

/// The low 32 bits of `x` replaced by `lane` (a scalar single-precision result).
#[inline(always)]
pub fn set_lo32(x: u128, lane: u32) -> u128 {
    x & !0xffff_ffff | lane as u128
}

/// The low 64 bits of `x` replaced by `lane` (a scalar double-precision result).
#[inline(always)]
pub fn set_lo64(x: u128, lane: u64) -> u128 {
    x & !0xffff_ffff_ffff_ffff | lane as u128
}

/// cvt(t)ss2si/cvt(t)sd2si to 32 bits: truncated (`round` false) or rounded to nearest even
/// (MXCSR's default); NaN and out-of-range values give the "integer indefinite" 0x80000000.
#[inline(always)]
pub fn cvt_i32(v: f64, round: bool) -> u32 {
    let v = if round {
        v.round_ties_even()
    } else {
        v.trunc()
    };
    if v >= -2147483648.0 && v < 2147483648.0 {
        v as i32 as u32
    } else {
        0x8000_0000
    }
}

/// `cvt_i32` to 64 bits: indefinite is 0x8000_0000_0000_0000.
#[inline(always)]
pub fn cvt_i64(v: f64, round: bool) -> u64 {
    let v = if round {
        v.round_ties_even()
    } else {
        v.trunc()
    };
    if v >= -9223372036854775808.0 && v < 9223372036854775808.0 {
        v as i64 as u64
    } else {
        0x8000_0000_0000_0000
    }
}

/// ucomiss/comiss/ucomisd/comisd: ZF PF CF = 111 unordered, 001 less, 100 equal, 000
/// greater; OF and SF cleared.
#[inline(always)]
pub fn ucomi(a: f64, b: f64, flags: &mut impl FlagSet) {
    let (zf, pf, cf) = if a.is_nan() || b.is_nan() {
        (true, true, true)
    } else if a < b {
        (false, false, true)
    } else if a == b {
        (true, false, false)
    } else {
        (false, false, false)
    };
    flags.set(Flags::ZF, zf);
    flags.set(Flags::PF, pf);
    flags.set(Flags::CF, cf);
    flags.set(Flags::OF, false);
    flags.set(Flags::SF, false);
}

/// cmpss/cmpsd predicate (imm8 0-7: eq lt le unord neq nlt nle ord) on two scalars.
#[inline(always)]
pub fn cmp_pred(a: f64, b: f64, pred: u8) -> bool {
    match pred & 7 {
        0 => a == b,
        1 => a < b,
        2 => a <= b,
        3 => a.is_nan() || b.is_nan(),
        4 => !(a == b),
        5 => !(a < b),
        6 => !(a <= b),
        _ => !(a.is_nan() || b.is_nan()),
    }
}

// ---- Packed float ops: four f32 or two f64 lanes of a u128.

#[inline(always)]
fn ps(x: u128) -> [f32; 4] {
    std::array::from_fn(|i| f32::from_bits((x >> (32 * i)) as u32))
}
#[inline(always)]
fn from_ps(v: [f32; 4]) -> u128 {
    from_d(v.map(f32::to_bits))
}
#[inline(always)]
fn pd(x: u128) -> [f64; 2] {
    [f64::from_bits(x as u64), f64::from_bits((x >> 64) as u64)]
}
#[inline(always)]
fn from_pd(v: [f64; 2]) -> u128 {
    v[0].to_bits() as u128 | (v[1].to_bits() as u128) << 64
}
/// The four dwords of x.
#[inline(always)]
fn d(x: u128) -> [u32; 4] {
    std::array::from_fn(|i| (x >> (32 * i)) as u32)
}
#[inline(always)]
fn from_d(v: [u32; 4]) -> u128 {
    v.iter()
        .enumerate()
        .fold(0, |r, (i, &l)| r | (l as u128) << (32 * i))
}

macro_rules! packed {
    ($($ps:ident $pd:ident |$a:ident, $b:ident| $e:expr;)*) => {$(
        #[inline]
        pub fn $ps(x: u128, y: u128) -> u128 {
            let (x, y) = (ps(x), ps(y));
            from_ps(std::array::from_fn(|i| { let ($a, $b) = (x[i], y[i]); $e }))
        }
        #[inline]
        pub fn $pd(x: u128, y: u128) -> u128 {
            let (x, y) = (pd(x), pd(y));
            from_pd(std::array::from_fn(|i| { let ($a, $b) = (x[i], y[i]); $e }))
        }
    )*};
}
packed! {
    addps addpd |a, b| a + b;
    subps subpd |a, b| a - b;
    mulps mulpd |a, b| a * b;
    divps divpd |a, b| a / b;
    // Like the scalar forms: the second operand when unordered or both zero.
    minps minpd |a, b| if a < b { a } else { b };
    maxps maxpd |a, b| if a > b { a } else { b };
}

#[inline]
pub fn sqrtps(x: u128) -> u128 {
    from_ps(ps(x).map(f32::sqrt))
}
#[inline]
pub fn sqrtpd(x: u128) -> u128 {
    from_pd(pd(x).map(f64::sqrt))
}
/// rcpps/rsqrtps: exact instead of the hardware's 12-bit approximations.
#[inline]
pub fn rcpps(x: u128) -> u128 {
    from_ps(ps(x).map(|a| 1.0 / a))
}
#[inline]
pub fn rsqrtps(x: u128) -> u128 {
    from_ps(ps(x).map(|a| 1.0 / a.sqrt()))
}

/// SSE3 horizontal ops: adjacent pairs of x, then of y.
#[inline]
pub fn haddps(x: u128, y: u128) -> u128 {
    let (a, b) = (ps(x), ps(y));
    from_ps([a[0] + a[1], a[2] + a[3], b[0] + b[1], b[2] + b[3]])
}
#[inline]
pub fn hsubps(x: u128, y: u128) -> u128 {
    let (a, b) = (ps(x), ps(y));
    from_ps([a[0] - a[1], a[2] - a[3], b[0] - b[1], b[2] - b[3]])
}
#[inline]
pub fn haddpd(x: u128, y: u128) -> u128 {
    let (a, b) = (pd(x), pd(y));
    from_pd([a[0] + a[1], b[0] + b[1]])
}
#[inline]
pub fn hsubpd(x: u128, y: u128) -> u128 {
    let (a, b) = (pd(x), pd(y));
    from_pd([a[0] - a[1], b[0] - b[1]])
}
/// addsubps/pd: even lanes subtract, odd lanes add.
#[inline]
pub fn addsubps(x: u128, y: u128) -> u128 {
    let (a, b) = (ps(x), ps(y));
    from_ps([a[0] - b[0], a[1] + b[1], a[2] - b[2], a[3] + b[3]])
}
#[inline]
pub fn addsubpd(x: u128, y: u128) -> u128 {
    let (a, b) = (pd(x), pd(y));
    from_pd([a[0] - b[0], a[1] + b[1]])
}

/// movsldup/movshdup (SSE3): the even (odd) dwords duplicated.
#[inline]
pub fn movsldup(x: u128) -> u128 {
    let a = d(x);
    from_d([a[0], a[0], a[2], a[2]])
}
#[inline]
pub fn movshdup(x: u128) -> u128 {
    let a = d(x);
    from_d([a[1], a[1], a[3], a[3]])
}

/// shufps: the low two dwords picked from x, the high two from y, by 2-bit fields of imm.
#[inline]
pub fn shufps(x: u128, y: u128, imm: u8) -> u128 {
    let (a, b, i) = (d(x), d(y), imm as usize);
    from_d([a[i & 3], a[i >> 2 & 3], b[i >> 4 & 3], b[i >> 6 & 3]])
}
#[inline]
pub fn shufpd(x: u128, y: u128, imm: u8) -> u128 {
    let q = |v: u128, i: u8| (v >> (64 * (i & 1) as u32)) as u64 as u128;
    q(x, imm) | q(y, imm >> 1) << 64
}

#[inline]
pub fn cmpps(x: u128, y: u128, pred: u8) -> u128 {
    let (a, b) = (ps(x), ps(y));
    from_d(std::array::from_fn(|i| {
        if cmp_pred(a[i] as f64, b[i] as f64, pred) {
            !0
        } else {
            0
        }
    }))
}
#[inline]
pub fn cmppd(x: u128, y: u128, pred: u8) -> u128 {
    let (a, b) = (pd(x), pd(y));
    let m = |i: usize| if cmp_pred(a[i], b[i], pred) { !0u64 } else { 0 };
    m(0) as u128 | (m(1) as u128) << 64
}
#[inline]
pub fn movmskps(x: u128) -> u32 {
    d(x).iter()
        .enumerate()
        .fold(0, |m, (i, &l)| m | (l >> 31) << i)
}
#[inline]
pub fn movmskpd(x: u128) -> u32 {
    (x >> 63) as u32 & 1 | ((x >> 127) as u32) << 1
}

// Conversions. To integers they give the "integer indefinite" value for NaN and out of range
// (cvt_i32); the `t` forms truncate, the others round to nearest even.
#[inline]
pub fn cvtps2pd(x: u128) -> u128 {
    let a = ps(x);
    from_pd([a[0] as f64, a[1] as f64])
}
#[inline]
pub fn cvtpd2ps(x: u128) -> u128 {
    let a = pd(x);
    from_ps([a[0] as f32, a[1] as f32, 0.0, 0.0])
}
#[inline]
pub fn cvtdq2ps(x: u128) -> u128 {
    // LLVM's WebAssembly backend fails on this conversion when its input is a sign-extended
    // half of a vector (pcmpgtw + punpckhwd, as in ioquake3 at 0x415a70): "Cannot select:
    // v4f32 = WebAssemblyISD::CONVERT_LOW_S". An opaque input keeps that combine away.
    #[cfg(target_family = "wasm")]
    let x = std::hint::black_box(x);
    from_ps(d(x).map(|l| l as i32 as f32))
}
#[inline]
pub fn cvtdq2pd(x: u128) -> u128 {
    let a = d(x);
    from_pd([a[0] as i32 as f64, a[1] as i32 as f64])
}
#[inline]
pub fn cvttps2dq(x: u128) -> u128 {
    from_d(ps(x).map(|a| cvt_i32(a as f64, false)))
}
#[inline]
pub fn cvtps2dq(x: u128) -> u128 {
    from_d(ps(x).map(|a| cvt_i32(a as f64, true)))
}
/// cvt(t)ps2pi: the two low singles of `x` (an XMM register's low half, or 64 bits of
/// memory) to two dwords for an MMX register, truncated or rounded as `cvt_i32`.
#[inline]
pub fn cvtps2pi(x: u64, round: bool) -> u64 {
    let lo = cvt_i32(f32::from_bits(x as u32) as f64, round);
    let hi = cvt_i32(f32::from_bits((x >> 32) as u32) as f64, round);
    lo as u64 | (hi as u64) << 32
}
/// cvtpi2ps: two dwords (an MMX register or 64 bits of memory) to singles in the low half of
/// `x`; the high half is kept.
#[inline]
pub fn cvtpi2ps(x: u128, src: u64) -> u128 {
    let lo = (src as u32 as i32 as f32).to_bits();
    let hi = ((src >> 32) as u32 as i32 as f32).to_bits();
    set_lo64(x, lo as u64 | (hi as u64) << 32)
}
#[inline]
pub fn cvttpd2dq(x: u128) -> u128 {
    let a = pd(x);
    from_d([cvt_i32(a[0], false), cvt_i32(a[1], false), 0, 0])
}
#[inline]
pub fn cvtpd2dq(x: u128) -> u128 {
    let a = pd(x);
    from_d([cvt_i32(a[0], true), cvt_i32(a[1], true), 0, 0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_float() {
        let x = from_ps([1.0, 2.0, 3.0, 4.0]);
        let y = from_ps([10.0, 20.0, 30.0, 40.0]);
        assert_eq!(ps(addps(x, y)), [11.0, 22.0, 33.0, 44.0]);
        assert_eq!(ps(haddps(x, y)), [3.0, 7.0, 30.0, 70.0]);
        assert_eq!(ps(shufps(x, y, 0b01_00_11_10)), [3.0, 4.0, 10.0, 20.0]);
        assert_eq!(movmskps(from_ps([-1.0, 1.0, -0.0, 2.0])), 0b0101);
        assert_eq!(
            d(cvttps2dq(from_ps([1.9, -1.9, f32::NAN, 3e9]))),
            [1, -1i32 as u32, 0x8000_0000, 0x8000_0000]
        );
        assert_eq!(
            d(cvtps2dq(from_ps([2.5, 3.5, -2.5, 0.0]))),
            [2, 4, -2i32 as u32, 0]
        );
        assert_eq!(pd(cvtps2pd(x)), [1.0, 2.0]);
        assert_eq!(
            d(cmpps(x, from_ps([1.0, 1.0, 5.0, f32::NAN]), 2)),
            [!0, 0, !0, 0]
        );
        assert_eq!(
            pd(shufpd(from_pd([1.0, 2.0]), from_pd([3.0, 4.0]), 0b01)),
            [2.0, 3.0]
        );
        assert_eq!(
            ps(minps(
                from_ps([1.0, f32::NAN, -0.0, 5.0]),
                from_ps([2.0, 1.0, 0.0, 4.0])
            )),
            [1.0, 1.0, 0.0, 4.0]
        );
    }
}
