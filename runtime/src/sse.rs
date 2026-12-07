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

/// The NaN an SSE arithmetic instruction returns (Intel SDM vol. 1, 4.8.3.5, table 4-7): the
/// first source quieted when it is a NaN, else the second source quieted, else (an invalid
/// operation such as inf - inf or sqrt(-1)) the default NaN, which is negative. Rust and LLVM
/// leave a NaN result's payload unspecified: `a + b` may come back with b's NaN when both are
/// NaNs (LLVM commutes the operands), and wasm returns the positive canonical NaN.
pub trait SseNan: Copy {
    /// `self` (the result of an operation on a and b) with an x86 NaN when it's a NaN.
    fn sse(self, a: Self, b: Self) -> Self;
}
impl SseNan for f32 {
    #[inline(always)]
    fn sse(self, a: f32, b: f32) -> f32 {
        if !self.is_nan() {
            self
        } else {
            sse_nan32(a, b)
        }
    }
}
impl SseNan for f64 {
    #[inline(always)]
    fn sse(self, a: f64, b: f64) -> f64 {
        if !self.is_nan() {
            self
        } else {
            sse_nan64(a, b)
        }
    }
}
#[cold]
fn sse_nan32(a: f32, b: f32) -> f32 {
    let quiet = |x: f32| f32::from_bits(x.to_bits() | 0x40_0000);
    if a.is_nan() {
        quiet(a)
    } else if b.is_nan() {
        quiet(b)
    } else {
        f32::from_bits(0xffc0_0000)
    }
}
#[cold]
fn sse_nan64(a: f64, b: f64) -> f64 {
    let quiet = |x: f64| f64::from_bits(x.to_bits() | 1 << 51);
    if a.is_nan() {
        quiet(a)
    } else if b.is_nan() {
        quiet(b)
    } else {
        f64::from_bits(0xfff8_0000_0000_0000)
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
    addps addpd |a, b| (a + b).sse(a, b);
    subps subpd |a, b| (a - b).sse(a, b);
    mulps mulpd |a, b| (a * b).sse(a, b);
    divps divpd |a, b| (a / b).sse(a, b);
    // Like the scalar forms: the second operand when unordered or both zero.
    minps minpd |a, b| if a < b { a } else { b };
    maxps maxpd |a, b| if a > b { a } else { b };
}

#[inline]
pub fn sqrtps(x: u128) -> u128 {
    from_ps(ps(x).map(|a| a.sqrt().sse(a, a)))
}
#[inline]
pub fn sqrtpd(x: u128) -> u128 {
    from_pd(pd(x).map(|a| a.sqrt().sse(a, a)))
}
/// rcpss: the approximate reciprocal of the single `x` (as bits), bit for bit as Intel CPUs
/// compute it (rcp_tables.rs), on every target, so native and wasm runs agree. The result is
/// within 1.5 * 2^-12 of 1/x; its low 11 mantissa bits are zero. A denormal input counts as
/// zero (±inf); a result below the normal range is ±0; a NaN comes back quieted.
#[inline]
pub fn rcpss(x: u32) -> u32 {
    let (sign, exp, mant) = (x & 0x8000_0000, (x >> 23) & 0xff, x & 0x7f_ffff);
    match exp {
        0xff if mant != 0 => x | 0x40_0000,
        0xff => sign,
        0 => sign | 0x7f80_0000,
        // 1/x for x in [1, 2) has the exponent 126 (even for 1.0, whose result is just below 1).
        _ if exp >= 253 => sign,
        _ => {
            let m = crate::rcp_tables::RCP[(mant >> 12) as usize] as u32;
            sign | (253 - exp) << 23 | m << 11
        }
    }
}

/// rsqrtss: the approximate reciprocal square root of the single `x` (as bits), bit for bit as
/// Intel CPUs compute it (see rcpss). A denormal input counts as zero (±inf), a negative one
/// (-inf too) gives the default NaN, +inf gives 0, and a NaN comes back quieted.
#[inline]
pub fn rsqrtss(x: u32) -> u32 {
    let (sign, exp, mant) = (x & 0x8000_0000, (x >> 23) & 0xff, x & 0x7f_ffff);
    match exp {
        0xff if mant != 0 => x | 0x40_0000,
        0 => sign | 0x7f80_0000,
        _ if sign != 0 => 0xffc0_0000,
        0xff => 0,
        _ => {
            // The table covers [1, 4): an odd exponent is [1, 2), an even one [2, 4).
            let odd = exp & 1;
            let m = crate::rcp_tables::RSQRT[((odd ^ 1) << 10 | mant >> 13) as usize] as u32;
            (380 - exp) >> 1 << 23 | m << 11
        }
    }
}

/// rcpps/rsqrtps: rcpss/rsqrtss on each lane.
#[inline]
pub fn rcpps(x: u128) -> u128 {
    from_d(d(x).map(rcpss))
}
#[inline]
pub fn rsqrtps(x: u128) -> u128 {
    from_d(d(x).map(rsqrtss))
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
    fn reciprocal_approximations() {
        let r = |x: f32| f32::from_bits(rcpss(x.to_bits()));
        let s = |x: f32| f32::from_bits(rsqrtss(x.to_bits()));
        // Values read off an Intel Core i9-13900H.
        assert_eq!(rcpss(0x3f80_0000), 0x3f7f_f000); // 1.0
        assert_eq!(rcpss(0x4000_0000), 0x3eff_f000); // 2.0
        assert_eq!(rcpss(0xbf80_0000), 0xbf7f_f000); // -1.0
        assert_eq!(rsqrtss(0x3f80_0000), 0x3f7f_f000); // 1.0
        assert_eq!(rsqrtss(0x4000_0000), 0x3f34_f800); // 2.0
        // The ends of the exponent range: a result too small for a normal is ±0.
        assert_eq!(rcpss(0x0080_0000), 0x7e7f_f000);
        assert_eq!(rcpss(0x00ff_ffff), 0x7e00_0800);
        assert_eq!(rcpss(0x7e7f_ffff), 0x0080_0800);
        assert_eq!(rcpss(0x7e80_0000), 0);
        assert_eq!(rcpss(0xfe80_0000), 0x8000_0000);
        assert_eq!(rcpss(0x7f7f_ffff), 0);
        assert_eq!(rsqrtss(0x0080_0000), 0x5eff_f000);
        assert_eq!(rsqrtss(0x00ff_ffff), 0x5eb5_0800);
        assert_eq!(rsqrtss(0x7f7f_ffff), 0x1f80_0800);
        assert_eq!(rsqrtss(0x7e80_0000), 0x1fff_f000);
        // Zeros and denormals give infinities, infinities zeros.
        for (x, rc, rs) in [
            (0x0000_0000, 0x7f80_0000, 0x7f80_0000),
            (0x8000_0000, 0xff80_0000, 0xff80_0000),
            (0x0000_0001, 0x7f80_0000, 0x7f80_0000),
            (0x8000_0001, 0xff80_0000, 0xff80_0000),
            (0x007f_ffff, 0x7f80_0000, 0x7f80_0000),
            (0x7f80_0000, 0x0000_0000, 0x0000_0000),
            (0xff80_0000, 0x8000_0000, 0xffc0_0000),
            // Negative square roots: the default NaN.
            (0x8080_0000, 0xfe7f_f000, 0xffc0_0000),
            // NaNs are quieted, keeping sign and payload.
            (0x7fc0_0000, 0x7fc0_0000, 0x7fc0_0000),
            (0xffc0_0000, 0xffc0_0000, 0xffc0_0000),
            (0x7f80_0001, 0x7fc0_0001, 0x7fc0_0001),
            (0xff80_0001, 0xffc0_0001, 0xffc0_0001),
            (0x7fa0_0000, 0x7fe0_0000, 0x7fe0_0000),
        ] {
            assert_eq!((rcpss(x), rsqrtss(x)), (rc, rs), "{x:#x}");
        }
        // Within the documented error (|relative error| <= 1.5 * 2^-12) everywhere.
        let mut x = 0x2545_f491u32;
        for _ in 0..100_000 {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            let v = f32::from_bits(x & 0x7fff_ffff);
            // (Past 2^125 the reciprocal is below the normal range: 0.)
            if !v.is_normal() || v >= 2f32.powi(125) {
                continue;
            }
            let e = (r(v) as f64 * v as f64 - 1.0).abs();
            assert!(e <= 1.5 / 4096.0, "rcp {v}: {e}");
            let e = (s(v) as f64 * (v as f64).sqrt() - 1.0).abs();
            assert!(e <= 1.5 / 4096.0, "rsqrt {v}: {e}");
        }
        // The packed forms are the scalar ones per lane.
        let x = from_d([0x3f80_0000, 0x4000_0000, 0, 0xbf80_0000]);
        assert_eq!(
            d(rcpps(x)),
            [0x3f7f_f000, 0x3eff_f000, 0x7f80_0000, 0xbf7f_f000]
        );
        assert_eq!(
            d(rsqrtps(x)),
            [0x3f7f_f000, 0x3f34_f800, 0x7f80_0000, 0xffc0_0000]
        );
    }

    /// An Intel CPU: the tests below compare with the hardware (rcpss, rsqrtss, and the
    /// packed forms). AMD's approximations differ, so other CPUs skip them.
    #[cfg(target_arch = "x86_64")]
    #[allow(unused_unsafe)] // __cpuid is safe in newer Rust
    fn intel() -> bool {
        // SAFETY: cpuid leaf 0 exists on every x86-64 CPU.
        let r = unsafe { std::arch::x86_64::__cpuid(0) };
        (r.ebx, r.edx, r.ecx) == (0x756e_6547, 0x4965_6e69, 0x6c65_746e)
    }

    #[cfg(target_arch = "x86_64")]
    fn hardware(x: u32) -> (u32, u32, [u32; 4], [u32; 4]) {
        use std::arch::x86_64::*;
        // SAFETY: SSE is part of x86-64.
        unsafe {
            let v = _mm_set_ss(f32::from_bits(x));
            let p = _mm_set1_ps(f32::from_bits(x));
            let lanes = |v: __m128| -> [u32; 4] { std::mem::transmute(v) };
            (
                _mm_cvtss_f32(_mm_rcp_ss(v)).to_bits(),
                _mm_cvtss_f32(_mm_rsqrt_ss(v)).to_bits(),
                lanes(_mm_rcp_ps(p)),
                lanes(_mm_rsqrt_ps(p)),
            )
        }
    }

    #[cfg(target_arch = "x86_64")]
    fn check_hardware(x: u32) {
        let (rc, rs, rcp, rsp) = hardware(x);
        assert_eq!(rcpss(x), rc, "rcpss {x:#010x}");
        assert_eq!(rsqrtss(x), rs, "rsqrtss {x:#010x}");
        assert_eq!(d(rcpps(from_d([x; 4]))), rcp, "rcpps {x:#010x}");
        assert_eq!(d(rsqrtps(from_d([x; 4]))), rsp, "rsqrtps {x:#010x}");
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn reciprocal_approximations_match_intel() {
        if !intel() {
            return;
        }
        // Every mantissa the tables distinguish, at a few exponents, and a stride over all
        // 2^32 inputs.
        for m in 0..1u32 << 12 {
            for e in [1u32, 2, 126, 127, 128, 129, 252, 253, 254] {
                check_hardware(e << 23 | m << 11 | (m & 0x7ff));
                check_hardware(0x8000_0000 | e << 23 | m << 11);
            }
        }
        for x in (0..=u32::MAX).step_by(4093) {
            check_hardware(x);
        }
    }

    /// All 2^32 inputs against the hardware (a minute or so in release):
    /// `cargo test --release -p runtime -- --ignored all_reciprocal_approximations`.
    #[cfg(target_arch = "x86_64")]
    #[test]
    #[ignore]
    fn all_reciprocal_approximations_match_intel() {
        if !intel() {
            return;
        }
        for x in 0..=u32::MAX {
            let (rc, rs, ..) = hardware(x);
            assert_eq!((rcpss(x), rsqrtss(x)), (rc, rs), "{x:#010x}");
        }
    }

    #[test]
    fn sse_nan_results() {
        // Intel SDM vol. 1 table 4-7: both NaNs -> the first source (quieted); one NaN -> it,
        // quieted; an invalid operation -> the default NaN 0xffc00000.
        let (qa, qb, sb) = (0xffff_fffeu32, 0xfffe_ffffu32, 0x7f80_0001u32);
        let one = 0x3f80_0000u32;
        let inf = 0x7f80_0000u32;
        let x = from_d([qa, sb, one, inf]);
        let y = from_d([qb, qb, sb, 0xff80_0000]);
        assert_eq!(d(addps(x, y)), [qa, 0x7fc0_0001, 0x7fc0_0001, 0xffc0_0000]);
        assert_eq!(d(mulps(y, x)), [qb, qb, 0x7fc0_0001, 0xff80_0000]); // -inf * inf: valid
        assert_eq!(
            d(sqrtps(from_d([0xbf80_0000, sb, qa, one]))),
            [0xffc0_0000, 0x7fc0_0001, qa, one]
        );
        let (a, b) = (
            f64::from_bits(0x7ff0_0000_0000_0001),
            f64::from_bits(0xfff8_0000_0000_0002),
        );
        assert_eq!(
            d(addpd(from_pd([a, 1.0]), from_pd([b, -0.0]))),
            d(from_pd([f64::from_bits(0x7ff8_0000_0000_0001), 1.0]))
        );
        assert_eq!(
            (f64::INFINITY - f64::INFINITY)
                .sse(f64::INFINITY, f64::INFINITY)
                .to_bits(),
            0xfff8_0000_0000_0000
        );
    }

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
