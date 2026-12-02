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
