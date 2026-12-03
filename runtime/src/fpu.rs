//! FPU registers.

use bitflags::bitflags;

bitflags! {
    pub struct Status: u16 {
        const C3 = 1 << 14;
        const C2 = 1 << 10;
        const C1 = 1 << 9;
        const C0 = 1 << 8;
    }
}

#[derive(Clone, Copy)]
pub struct FPU {
    /// FPU ST0 through ST7 registers.
    pub st: [f64; 8],
    /// Index of top of FPU stack; 8 when stack empty.
    pub st_top: usize,
    /// The status word's condition codes (C0-C3), as the last fcom/ftst/fxam set them.
    pub cc: u16,
    /// Control word, as managed by fldcw/fnstcw. We only round-trip the value;
    /// precision/rounding control bits are not honored.
    pub control: u16,
}

impl Default for FPU {
    #[inline]
    fn default() -> Self {
        Self {
            st: [0.; 8],
            st_top: 8,
            cc: Status::C3.bits(),
            control: 0x037f,
        }
    }
}

impl FPU {
    #[inline]
    fn exception(_msg: &str) {
        // TODO: modify state bits etc.
        // At least ignoring these may allow programs to make some progress.
        // See note in https://github.com/joncampbell123/dosbox-x/issues/94 ,
        // "I've seen DOSBox SVN bail out on perfectly good demoscene programs because
        // of [not allowing underflow]."
        // Don't log because anatyda underflows thousands of times, eek.
        // log::warn!("{}", msg);
    }

    /// Get st(0), the current top of the FPU stack.
    #[inline]
    pub fn st0(&mut self) -> &mut f64 {
        &mut self.st[self.st_top]
    }

    #[inline]
    pub fn push(&mut self, val: f64) {
        if self.st_top == 0 {
            Self::exception("fpu stack overflow");
            return;
        }
        self.st_top -= 1;
        self.st[self.st_top] = val;
    }

    #[inline]
    pub fn pop(&mut self) {
        if self.st_top == 8 {
            Self::exception("fpu stack underflow");
            return;
        }
        self.st_top += 1;
    }

    /// Index in self.st for a given ST0, ST1 etc reg.
    #[inline]
    fn st_offset(&self, ofs: usize) -> usize {
        let new = self.st_top + ofs;
        if new >= 8 {
            Self::exception("fpu stack underflow");
            return 7;
        }
        new
    }

    #[inline]
    pub fn swap(&mut self, o1: usize, o2: usize) {
        let o1 = self.st_offset(o1);
        let o2 = self.st_offset(o2);
        self.st.swap(o1, o2);
    }

    #[inline]
    pub fn get(&self, ofs: usize) -> f64 {
        self.st[self.st_offset(ofs)]
    }

    #[inline]
    pub fn set(&mut self, ofs: usize, val: f64) {
        self.st[self.st_offset(ofs)] = val;
    }

    #[inline]
    pub fn status(&self) -> u16 {
        // Our status register impl doesn't include st_top so include it here.
        self.cc | (self.st_top as u16 & 0b111) << 11
    }

    /// The condition codes after fxam of `v`: its class, and its sign in C1. (Empty
    /// registers aren't tracked, so they report their stale value's class.)
    pub fn examine(v: f64) -> u16 {
        use std::num::FpCategory::*;
        let class = match v.classify() {
            Nan => Status::C0,
            Infinite => Status::C2 | Status::C0,
            Zero => Status::C3,
            Subnormal => Status::C3 | Status::C2,
            Normal => Status::C2,
        };
        let sign = if v.is_sign_negative() {
            Status::C1
        } else {
            Status::empty()
        };
        (class | sign).bits()
    }

    /// fprem (`nearest` false: quotient truncated) or fprem1 (rounded to nearest even): the
    /// remainder of a / b, and the condition codes. The reduction is always complete here
    /// (C2 clear, so a `fprem; fnstsw; sahf; jp` loop ends), and C0, C3, C1 hold the low three
    /// bits of the quotient, which trig routines use to find the octant.
    pub fn remainder(a: f64, b: f64, nearest: bool) -> (f64, u16) {
        let mut r = a % b;
        if !r.is_finite() {
            return (r, 0);
        }
        let mut q = ((a - r) / b).round().abs() as u64;
        let half = r.abs() * 2.0;
        if nearest && (half > b.abs() || (half == b.abs() && q & 1 == 1)) {
            r -= b.abs().copysign(r);
            q += 1;
        }
        // Intel: C0 = Q2, C3 = Q1, C1 = Q0.
        let mut cc = Status::empty();
        cc.set(Status::C0, q & 4 != 0);
        cc.set(Status::C3, q & 2 != 0);
        cc.set(Status::C1, q & 1 != 0);
        (r, cc.bits())
    }

    /// The condition codes after a compare with result `cmp` (None: unordered).
    #[inline]
    pub fn compared(cmp: Option<std::cmp::Ordering>) -> u16 {
        let status = match cmp {
            Some(std::cmp::Ordering::Less) => Status::C0,
            Some(std::cmp::Ordering::Equal) => Status::C3,
            Some(std::cmp::Ordering::Greater) => Status::empty(),
            // Unordered sets all three. After fnstsw/sahf, C2 lands in PF,
            // which is what the jp following a float compare tests for.
            None => Status::C0 | Status::C2 | Status::C3,
        };
        status.bits()
    }

    /// Round to an integer per the control word's rounding-control field.
    #[inline]
    pub fn round(&self, val: f64) -> f64 {
        match (self.control >> 10) & 3 {
            0 => val.round_ties_even(),
            1 => val.floor(),
            2 => val.ceil(),
            _ => val.trunc(),
        }
    }

    /// Whether the control word rounds to nearest, as it does unless a program changes it.
    #[inline(always)]
    fn rounds_to_nearest(&self) -> bool {
        self.control & 0xc00 == 0
    }

    /// fist/fistp to a 32-bit integer: the rounded value, or the "integer indefinite"
    /// 0x80000000 when it's out of range or NaN (where a Rust `as` would saturate).
    #[inline]
    pub fn to_i32(&self, val: f64) -> i32 {
        if self.rounds_to_nearest() {
            return nearest_i32(val);
        }
        let r = self.round(val);
        if r >= -2147483648.0 && r < 2147483648.0 {
            r as i32
        } else {
            i32::MIN
        }
    }

    #[inline]
    pub fn to_i16(&self, val: f64) -> i16 {
        if self.rounds_to_nearest() {
            let i = nearest_i32(val);
            return if i as i16 as i32 == i {
                i as i16
            } else {
                i16::MIN
            };
        }
        let r = self.round(val);
        if r >= -32768.0 && r < 32768.0 {
            r as i16
        } else {
            i16::MIN
        }
    }

    #[inline]
    pub fn to_i64(&self, val: f64) -> i64 {
        if self.rounds_to_nearest() {
            return nearest_i64(val);
        }
        let r = self.round(val);
        if r >= -9.223372036854776e18 && r < 9.223372036854776e18 {
            r as i64
        } else {
            i64::MIN
        }
    }
}

// fist's default case, rounding to nearest (ties to even), without the jump on the rounding
// mode. On x86-64 that is exactly cvtsd2si: SSE rounds to nearest (Rust never changes MXCSR),
// and an out-of-range or NaN input gives the same "integer indefinite" (the type's minimum).
// Elsewhere (wasm: f64.nearest), round and check the range.

#[inline(always)]
fn nearest_i32(val: f64) -> i32 {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::{_mm_cvtsd_si32, _mm_set_sd};
        // SAFETY: SSE2 is part of x86-64.
        unsafe { _mm_cvtsd_si32(_mm_set_sd(val)) }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let r = val.round_ties_even();
        if r >= -2147483648.0 && r < 2147483648.0 {
            r as i32
        } else {
            i32::MIN
        }
    }
}

#[inline(always)]
fn nearest_i64(val: f64) -> i64 {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::{_mm_cvtsd_si64, _mm_set_sd};
        // SAFETY: SSE2 is part of x86-64.
        unsafe { _mm_cvtsd_si64(_mm_set_sd(val)) }
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        let r = val.round_ties_even();
        if r >= -9.223372036854776e18 && r < 9.223372036854776e18 {
            r as i64
        } else {
            i64::MIN
        }
    }
}

/// Function-mode code with a statically mapped x87 stack reached an access the static analysis
/// said was impossible (tc only maps a function when its stack depth is consistent).
#[cold]
#[inline(never)]
pub fn fpu_stack_underflow() -> f64 {
    log::error!("x87 stack underflow in statically mapped code");
    f64::NAN
}

#[cold]
#[inline(never)]
pub fn fpu_stack_overflow() {
    log::error!("x87 stack overflow in statically mapped code");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Flags;

    fn condition_codes(fpu: &FPU) -> u16 {
        fpu.status() & Status::all().bits()
    }

    #[test]
    fn compare_condition_codes() {
        let mut fpu = FPU::default();
        fpu.cc = FPU::compared(1.0f64.partial_cmp(&2.0));
        assert_eq!(condition_codes(&fpu), Status::C0.bits());
        fpu.cc = FPU::compared(2.0f64.partial_cmp(&2.0));
        assert_eq!(condition_codes(&fpu), Status::C3.bits());
        fpu.cc = FPU::compared(2.0f64.partial_cmp(&1.0));
        assert_eq!(condition_codes(&fpu), 0);
        fpu.cc = FPU::compared(f64::NAN.partial_cmp(&1.0));
        assert_eq!(
            condition_codes(&fpu),
            (Status::C0 | Status::C2 | Status::C3).bits()
        );
    }

    #[test]
    fn remainder_codes() {
        // 7 / 2: quotient 3 (C3 and C1), remainder 1; fprem1 rounds to 4 (C0): -1.
        assert_eq!(
            FPU::remainder(7.0, 2.0, false),
            (1.0, (Status::C3 | Status::C1).bits())
        );
        assert_eq!(FPU::remainder(7.0, 2.0, true), (-1.0, Status::C0.bits()));
        // Quotient 2 (Q1): C3.
        assert_eq!(FPU::remainder(-5.5, 2.0, false), (-1.5, Status::C3.bits()));
        // Never leaves C2 set, which reads as "call me again".
        assert_eq!(FPU::remainder(1e300, 3.0, false).1 & Status::C2.bits(), 0);
    }

    #[test]
    fn examine_classes() {
        let c = |v: f64| FPU::examine(v);
        assert_eq!(c(1.5), Status::C2.bits());
        assert_eq!(c(-1.5), (Status::C2 | Status::C1).bits());
        assert_eq!(c(0.0), Status::C3.bits());
        assert_eq!(c(f64::INFINITY), (Status::C2 | Status::C0).bits());
        assert_eq!(c(f64::NAN), Status::C0.bits());
        assert_eq!(c(f64::MIN_POSITIVE / 2.0), (Status::C3 | Status::C2).bits());
    }

    #[test]
    fn fist_rounds_to_nearest() {
        // The fast path against the general one (rounding mode 0 through FPU::round).
        let fpu = FPU::default();
        let general = |v: f64| {
            let r = v.round_ties_even();
            let i32_ = if r >= -2147483648.0 && r < 2147483648.0 {
                r as i32
            } else {
                i32::MIN
            };
            let i16_ = if r >= -32768.0 && r < 32768.0 {
                r as i16
            } else {
                i16::MIN
            };
            let i64_ = if r >= -9.223372036854776e18 && r < 9.223372036854776e18 {
                r as i64
            } else {
                i64::MIN
            };
            (i32_, i16_, i64_)
        };
        for v in [
            0.0,
            -0.0,
            0.5,
            1.5,
            2.5,
            -0.5,
            -1.5,
            -2.5,
            0.49999999999999994,
            1e-300,
            123.456,
            -123.456,
            32766.5,
            32767.4,
            32767.5,
            -32768.5,
            -32768.6,
            -32769.0,
            2147483647.4,
            2147483647.5,
            2147483648.0,
            -2147483648.5,
            -2147483648.6,
            -2147483649.0,
            4294967296.5,
            9.223372036854775e18,
            9.223372036854776e18,
            -9.223372036854776e18,
            1e300,
            -1e300,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NAN,
        ] {
            let got = (fpu.to_i32(v), fpu.to_i16(v), fpu.to_i64(v));
            assert_eq!(got, general(v), "{v}");
        }
        // Random bit patterns, and random values at the scale of each integer type.
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        for i in 0..1_000_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            let v = match i % 4 {
                0 => f64::from_bits(x),
                1 => (x as i64 as f64) / 4.0,
                2 => (x as i32 as f64) / 4.0,
                _ => (x as i16 as f64 * 4.0 + (x >> 48) as f64) / 4.0,
            };
            let got = (fpu.to_i32(v), fpu.to_i16(v), fpu.to_i64(v));
            assert_eq!(got, general(v), "{v} ({:#x})", v.to_bits());
        }
    }

    #[test]
    fn unordered_reaches_parity_flag() {
        // fnstsw ax; sahf copies the high byte of the status word into flags.
        let mut fpu = FPU::default();
        fpu.cc = FPU::compared(1.0f64.partial_cmp(&1.0));
        let ah = (fpu.status() >> 8) as u32;
        assert!(!Flags::from_bits_retain(ah).contains(Flags::PF));
        fpu.cc = FPU::compared(f64::NAN.partial_cmp(&1.0));
        let ah = (fpu.status() >> 8) as u32;
        assert!(Flags::from_bits_retain(ah).contains(Flags::PF));
    }
}

/// An 80-bit extended-precision value (as `fld tbyte` reads it) as f64, the precision this
/// FPU model keeps.
pub fn f80_to_f64(b: [u8; 10]) -> f64 {
    let mant = u64::from_le_bytes(b[..8].try_into().unwrap());
    let se = u16::from_le_bytes([b[8], b[9]]);
    let sign = if se & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = (se & 0x7fff) as i32;
    if exp == 0x7fff {
        return if mant << 1 == 0 {
            sign * f64::INFINITY
        } else {
            f64::NAN
        };
    }
    if mant == 0 {
        return sign * 0.0;
    }
    // value = mant * 2^(exp - 16383 - 63); scale in two steps to stay in range.
    let e = exp - 16383 - 63;
    let half = e / 2;
    sign * (mant as f64) * 2f64.powi(half) * 2f64.powi(e - half)
}

/// An f64 as the 80-bit extended format `fstp tbyte` writes (exact: every f64 fits).
pub fn f64_to_f80(v: f64) -> [u8; 10] {
    let bits = v.to_bits();
    let sign = ((bits >> 63) as u16) << 15;
    let exp = ((bits >> 52) & 0x7ff) as i32;
    let frac = bits & ((1u64 << 52) - 1);
    let (e80, mant) = match exp {
        0 if frac == 0 => (0u16, 0u64),
        0 => {
            // Denormal: normalize. value = frac * 2^-1074 = (frac << lz) * 2^(-1074 - lz).
            let lz = frac.leading_zeros() as i32;
            ((16383 + 63 - 1074 - lz) as u16, frac << lz)
        }
        0x7ff => (0x7fff, (1u64 << 63) | (frac << 11)),
        _ => ((exp - 1023 + 16383) as u16, (1u64 << 63) | (frac << 11)),
    };
    let mut out = [0u8; 10];
    out[..8].copy_from_slice(&mant.to_le_bytes());
    out[8..].copy_from_slice(&(sign | e80).to_le_bytes());
    out
}

#[cfg(test)]
mod f80_tests {
    use super::*;

    #[test]
    fn round_trip() {
        for v in [
            0.0,
            -0.0,
            1.0,
            -2.5,
            1e300,
            -1e-300,
            5e-324,
            3.141592653589793,
            f64::INFINITY,
        ] {
            assert_eq!(f80_to_f64(f64_to_f80(v)).to_bits(), v.to_bits(), "{v}");
        }
        assert!(f80_to_f64(f64_to_f80(f64::NAN)).is_nan());
        // 1.0 in extended: exponent 0x3fff, explicit integer bit.
        assert_eq!(f64_to_f80(1.0), [0, 0, 0, 0, 0, 0, 0, 0x80, 0xff, 0x3f]);
    }
}
