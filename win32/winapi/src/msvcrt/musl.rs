// SPDX-License-Identifier: MIT
// provenance: other-MIT optimized-routines src/math/exp.c log.c pow.c (MIT)
// Ports of Arm's optimized-routines (the notice below). See NOTICE and doc/LICENSING.md.

//! exp, log and pow: Rust ports of Arm Limited's optimized-routines (MIT, notice below) as
//! musl ships them (src/math/exp.c, log.c, pow.c; read from the copy in Wine's libs/musl),
//! the variants without fused multiply-add, as an x86-64 build has them. They give what
//! msvcrt's exp, log and pow give under Wine (whose copy rounds exp's reduction with round()
//! instead of the shift; that only differs when x*128/ln2 is exactly halfway); the libm crate
//! has the older FreeBSD versions of these three, which differ in the last bit now and then
//! (exp(1.0) for one). The other math functions are the same FreeBSD code in musl and libm.
//!
//! Errors come back as `Err((kind, default result))` for the caller's math_error, from the
//! places where the upstream code calls __math_oflow, __math_uflow, __math_divzero and
//! __math_invalid. Added for msvcrt, which reports more than errno does: overflow and
//! underflow in exp's and pow's near-limit special cases, and pow(0, y < 0) as a
//! singularity.
//!
//! Arm's notice (MIT):
//!
//! Copyright (c) 2018, Arm Limited.
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy of this
//! software and associated documentation files (the "Software"), to deal in the Software
//! without restriction, including without limitation the rights to use, copy, modify, merge,
//! publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons
//! to whom the Software is furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all copies or
//! substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED,
//! INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR
//! PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE
//! FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR
//! OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
//! DEALINGS IN THE SOFTWARE.

use super::musl_data::*;

pub(super) type MathResult = Result<f64, (i32, f64)>;

use super::math::{DOMAIN, OVERFLOW, SING, UNDERFLOW, default_nan};

fn d(bits: u64) -> f64 {
    f64::from_bits(bits)
}

/// Sign and exponent bits.
fn top12(x: f64) -> u32 {
    (x.to_bits() >> 52) as u32
}

const ONE: u64 = 0x3ff0_0000_0000_0000;
const INF: u64 = 0x7ff0_0000_0000_0000;
const SIGN: u64 = 0x8000_0000_0000_0000;
/// 2^52, 2^27, 2^1009, 2^-1022 (DBL_MIN).
const P52: u64 = (1023 + 52) << 52;
const P27: u64 = (1023 + 27) << 52;
const P1009: u64 = (1023 + 1009) << 52;
const PM1022: u64 = 1 << 52;

/// exp's table index bits and the sign bias pow folds into its scale.
const EXP_BITS: u32 = 7;
const SIGN_BIAS: u64 = 0x800 << EXP_BITS;

/// The result scale * (1 + tmp) when it may overflow or underflow (musl's specialcase):
/// `sbits` holds scale with an exponent that may have overflowed, `ki` the reduction's k.
fn exp_special(tmp: f64, sbits: u64, ki: u64) -> MathResult {
    if ki & 0x8000_0000 == 0 {
        // k > 0: the exponent of scale might have overflowed by <= 460.
        let scale = d(sbits.wrapping_sub(1009 << 52));
        let y = d(P1009) * (scale + scale * tmp);
        return if y.is_infinite() {
            Err((OVERFLOW, y))
        } else {
            Ok(y)
        };
    }
    // k < 0: care is needed in the subnormal range.
    let sbits = sbits.wrapping_add(1022 << 52);
    let scale = d(sbits);
    let mut y = scale + scale * tmp;
    if y.abs() < 1.0 {
        // Round y to the right precision before scaling it into the subnormal range.
        let one = if y < 0.0 { -1.0 } else { 1.0 };
        let lo = scale - y + scale * tmp;
        let hi = one + y;
        let lo = one - hi + y + lo;
        y = (hi + lo) - one;
        if y == 0.0 {
            y = d(sbits & SIGN);
        }
        return Err((UNDERFLOW, d(PM1022) * y));
    }
    Ok(d(PM1022) * y)
}

/// sign * exp(x + xtail) (pow's exp_inline; exp itself is the case xtail = 0, no sign).
fn exp_inline(x: f64, xtail: f64, sign_bias: u64) -> MathResult {
    let (c2, c3, c4, c5) = (
        d(EXP_POLY[0]),
        d(EXP_POLY[1]),
        d(EXP_POLY[2]),
        d(EXP_POLY[3]),
    );
    let (invln2n, negln2hin, negln2lon) = (d(EXP_CONST[0]), d(EXP_CONST[2]), d(EXP_CONST[3]));
    let tiny = top12(f64::from_bits((1023 - 54) << 52));
    let mut abstop = top12(x) & 0x7ff;
    if abstop.wrapping_sub(tiny) >= top12(512.0) - tiny {
        if abstop.wrapping_sub(tiny) >= 0x8000_0000 {
            // Avoid spurious underflow for tiny x.
            let one = 1.0 + x;
            return Ok(if sign_bias != 0 { -one } else { one });
        }
        if abstop >= top12(1024.0) {
            // inf and nan are handled by the callers.
            let neg = sign_bias != 0;
            return if x.to_bits() >> 63 != 0 {
                let min = f64::MIN_POSITIVE;
                Err((UNDERFLOW, (if neg { -min } else { min }) * min))
            } else {
                let max = f64::MAX;
                Err((OVERFLOW, (if neg { -max } else { max }) * max))
            };
        }
        // Large x is special-cased below.
        abstop = 0;
    }
    // exp(x) = 2^(k/N) * exp(r), with exp(r) in [2^(-1/2N),2^(1/2N)]. k = round(x N/ln2)
    // through the 1.5*2^52 shift: ki's low bits are k.
    let shift = d(EXP_CONST[1]);
    let kd = invln2n * x + shift;
    let ki = kd.to_bits();
    let kd = kd - shift;
    let r = x + kd * negln2hin + kd * negln2lon + xtail;
    let idx = 2 * (ki % (1 << EXP_BITS)) as usize;
    let top = ki.wrapping_add(sign_bias) << (52 - EXP_BITS);
    let tail = d(EXP_TAB[idx]);
    let sbits = EXP_TAB[idx + 1].wrapping_add(top);
    let r2 = r * r;
    let tmp = tail + r + r2 * (c2 + r * c3) + r2 * r2 * (c4 + r * c5);
    if abstop == 0 {
        return exp_special(tmp, sbits, ki);
    }
    let scale = d(sbits);
    Ok(scale + scale * tmp)
}

/// e^x for a non-NaN x (msvcrt's exp reports NaN itself). The zero tail doesn't change r.
pub(super) fn exp(x: f64) -> MathResult {
    if x.is_infinite() {
        return Ok(if x < 0.0 { 0.0 } else { x });
    }
    exp_inline(x, 0.0, 0)
}

pub(super) fn log(x: f64) -> MathResult {
    let (ln2hi, ln2lo) = (d(LOG_LN2[0]), d(LOG_LN2[1]));
    let b = |i: usize| d(LOG_POLY1[i]);
    let a = |i: usize| d(LOG_POLY[i]);
    let mut ix = x.to_bits();
    let top = (ix >> 48) as u32;
    // 1 - 2^-4 and 1 + 0x1.09p-4
    const LO: u64 = 0x3fee_0000_0000_0000;
    const HI: u64 = 0x3ff1_0900_0000_0000;
    if ix.wrapping_sub(LO) < HI - LO {
        // Close to 1.0.
        if ix == ONE {
            return Ok(0.0);
        }
        let r = x - 1.0;
        let r2 = r * r;
        let r3 = r * r2;
        let mut y = r3
            * (b(1)
                + r * b(2)
                + r2 * b(3)
                + r3 * (b(4)
                    + r * b(5)
                    + r2 * b(6)
                    + r3 * (b(7) + r * b(8) + r2 * b(9) + r3 * b(10))));
        let w = r * d(P27);
        let rhi = r + w - w;
        let rlo = r - rhi;
        let w = rhi * rhi * b(0);
        let hi = r + w;
        let mut lo = r - hi + w;
        lo += b(0) * rlo * (rhi + r);
        y += lo;
        y += hi;
        return Ok(y);
    }
    if top.wrapping_sub(0x0010) >= 0x7ff0 - 0x0010 {
        // x < 0x1p-1022 or inf or nan.
        if ix.wrapping_mul(2) == 0 {
            return Err((SING, f64::NEG_INFINITY));
        }
        if ix == INF {
            return Ok(x);
        }
        if (top & 0x8000) != 0 || (top & 0x7ff0) == 0x7ff0 {
            // __math_invalid: NaN stays NaN without an error.
            return if x.is_nan() {
                Ok(x + x)
            } else {
                Err((DOMAIN, default_nan()))
            };
        }
        // Subnormal: normalize.
        ix = (x * d(P52)).to_bits().wrapping_sub(52 << 52);
    }
    // x = 2^k z, z in [OFF, 2*OFF) split into N subintervals, c near the ith's center.
    const OFF: u64 = 0x3fe6_0000_0000_0000;
    let tmp = ix.wrapping_sub(OFF);
    let i = ((tmp >> (52 - 7)) % 128) as usize;
    let k = (tmp as i64 >> 52) as i32;
    let iz = ix.wrapping_sub(tmp & (0xfff << 52));
    let (invc, logc) = (d(LOG_TAB[2 * i]), d(LOG_TAB[2 * i + 1]));
    let z = d(iz);
    // log(x) = log1p(z/c-1) + log(c) + k*Ln2, r ~= z/c - 1.
    let r = (z - d(LOG_TAB2[2 * i]) - d(LOG_TAB2[2 * i + 1])) * invc;
    let kd = k as f64;
    let w = kd * ln2hi + logc;
    let hi = w + r;
    let lo = w - hi + r + kd * ln2lo;
    let r2 = r * r;
    Ok(lo + r2 * a(0) + r * r2 * (a(1) + r * a(2) + r2 * (a(3) + r * a(4))) + hi)
}

/// log(x) as y + tail with about 15 extra bits (pow's log_inline). `ix` is x's bits,
/// normalized in the subnormal range.
fn pow_log(ix: u64) -> (f64, f64) {
    let (ln2hi, ln2lo) = (d(POW_LN2[0]), d(POW_LN2[1]));
    let a = |i: usize| d(POW_POLY[i]);
    const OFF: u64 = 0x3fe6_9555_0000_0000;
    let tmp = ix.wrapping_sub(OFF);
    let i = ((tmp >> (52 - 7)) % 128) as usize;
    let k = (tmp as i64 >> 52) as i32;
    let iz = ix.wrapping_sub(tmp & (0xfff << 52));
    let z = d(iz);
    let kd = k as f64;
    let (invc, logc, logctail) = (
        d(POW_TAB[3 * i]),
        d(POW_TAB[3 * i + 1]),
        d(POW_TAB[3 * i + 2]),
    );
    // Split z so that rhi, rlo and rhi*rhi are exact and |rlo| <= |r|.
    let zhi = d(iz.wrapping_add(1 << 31) & (u64::MAX << 32));
    let zlo = z - zhi;
    let rhi = zhi * invc - 1.0;
    let rlo = zlo * invc;
    let r = rhi + rlo;
    // k*Ln2 + log(c) + r.
    let t1 = kd * ln2hi + logc;
    let t2 = t1 + r;
    let lo1 = kd * ln2lo + logctail;
    let lo2 = t1 - t2 + r;
    let ar = a(0) * r;
    let ar2 = r * ar;
    let ar3 = r * ar2;
    let arhi = a(0) * rhi;
    let arhi2 = rhi * arhi;
    let hi = t2 + arhi2;
    let lo3 = rlo * (ar + arhi);
    let lo4 = t2 - hi + arhi2;
    // p = log1p(r) - r - A[0]*r*r.
    let p = ar3 * (a(1) + r * a(2) + ar2 * (a(3) + r * a(4) + ar2 * (a(5) + r * a(6))));
    let lo = lo1 + lo2 + lo3 + lo4 + p;
    let y = hi + lo;
    (y, hi - y + lo)
}

/// 0 if not an integer, 1 if odd, 2 if even (`iy`: a non-zero finite value's bits).
fn checkint(iy: u64) -> u32 {
    let e = (iy >> 52 & 0x7ff) as u32;
    if e < 0x3ff {
        return 0;
    }
    if e > 0x3ff + 52 {
        return 2;
    }
    if iy & ((1 << (0x3ff + 52 - e)) - 1) != 0 {
        return 0;
    }
    if iy & (1 << (0x3ff + 52 - e)) != 0 {
        return 1;
    }
    2
}

/// Whether `i` is the bit pattern of 0, infinity or NaN.
fn zeroinfnan(i: u64) -> bool {
    i.wrapping_mul(2).wrapping_sub(1) >= (2 * INF).wrapping_sub(1)
}

pub(super) fn pow(x: f64, y: f64) -> MathResult {
    let mut sign_bias = 0;
    let mut ix = x.to_bits();
    let iy = y.to_bits();
    let mut topx = top12(x);
    let topy = top12(y);
    if topx.wrapping_sub(0x001) >= 0x7ff - 0x001
        || (topy & 0x7ff).wrapping_sub(0x3be) >= 0x43e - 0x3be
    {
        // x < 0x1p-126 or inf or nan, or |y| < 0x1p-65 or |y| >= 0x1p63 or nan.
        if zeroinfnan(iy) {
            if iy.wrapping_mul(2) == 0 || ix == ONE {
                return Ok(1.0);
            }
            if ix.wrapping_mul(2) > 2 * INF || iy.wrapping_mul(2) > 2 * INF {
                return Ok(x + y);
            }
            if ix.wrapping_mul(2) == 2 * ONE {
                return Ok(1.0);
            }
            if (ix.wrapping_mul(2) < 2 * ONE) == (iy >> 63 == 0) {
                return Ok(0.0); // |x|<1 && y==inf or |x|>1 && y==-inf
            }
            return Ok(y * y);
        }
        if zeroinfnan(ix) {
            let mut x2 = x * x;
            if ix >> 63 != 0 && checkint(iy) == 1 {
                x2 = -x2;
            }
            if iy & SIGN != 0 && x2 == 0.0 {
                return Err((SING, 1.0 / x2));
            }
            return Ok(if iy >> 63 != 0 { 1.0 / x2 } else { x2 });
        }
        // x and y are non-zero finite.
        if ix >> 63 != 0 {
            // x < 0
            match checkint(iy) {
                0 => return Err((DOMAIN, default_nan())),
                1 => sign_bias = SIGN_BIAS,
                _ => {}
            }
            ix &= !SIGN;
            topx &= 0x7ff;
        }
        if (topy & 0x7ff).wrapping_sub(0x3be) >= 0x43e - 0x3be {
            // sign_bias is 0 here: y is not odd.
            if ix == ONE {
                return Ok(1.0);
            }
            if (topy & 0x7ff) < 0x3be {
                // |y| < 2^-65: x^y ~= 1 + y*log(x).
                return Ok(if ix > ONE { 1.0 + y } else { 1.0 - y });
            }
            return if (ix > ONE) == (topy < 0x800) {
                Err((OVERFLOW, f64::INFINITY))
            } else {
                Err((UNDERFLOW, 0.0))
            };
        }
        if topx == 0 {
            // Subnormal x: normalize so the exponent becomes negative.
            ix = ((x * d(P52)).to_bits() & !SIGN).wrapping_sub(52 << 52);
        }
    }
    let (hi, lo) = pow_log(ix);
    let yhi = d(iy & (u64::MAX << 27));
    let ylo = y - yhi;
    let lhi = d(hi.to_bits() & (u64::MAX << 27));
    let llo = hi - lhi + lo;
    let ehi = yhi * lhi;
    let elo = ylo * lhi + y * llo; // |elo| < |ehi| * 2^-25
    exp_inline(ehi, elo, sign_bias)
}
