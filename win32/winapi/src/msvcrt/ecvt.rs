//! Floating-point digit string conversions: _ecvt and _fcvt.
//! Implemented from Microsoft's C runtime documentation (no Wine code).
// provenance: clean (C / Microsoft CRT documentation for _ecvt and _fcvt)

use runtime::Context;

use super::{Tls, tls};

const MAX_CVT_DIGITS: usize = 349;

/// Round or pad a special non-finite tag ("1#QNAN", "1#IND", "1#INF") to `ndig` bytes, matching
/// MSVC's digit-buffer truncation rule (if the first dropped byte >= '5', bump the last kept byte).
fn format_special(tag: &[u8], ndig: usize) -> Vec<u8> {
    if ndig == 0 {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(ndig);
    if ndig >= tag.len() {
        out.extend_from_slice(tag);
        out.resize(ndig, b'0');
    } else {
        out.extend_from_slice(tag.get(..ndig).unwrap_or(tag));
        if tag.get(ndig).copied().unwrap_or(0) >= b'5'
            && let Some(last) = out.last_mut()
        {
            *last = last.wrapping_add(1);
        }
    }
    out
}

/// Extract `(digits, decimal_exp)` from Rust's scientific formatting `"{v:.prec$e}"`,
/// where `digits` has `prec + 1` ASCII digits and `decimal_exp` is the power-of-10 exponent
/// of the first digit (so `decpt = decimal_exp + 1`).
fn sci_digits(v: f64, prec: usize) -> (Vec<u8>, i32) {
    let s = format!("{v:.prec$e}");
    let (mant, exp_str) = s.split_once('e').unwrap_or((&s, "0"));
    let exp = exp_str.parse::<i32>().unwrap_or(0);
    let digits: Vec<u8> = mant.bytes().filter(|&b| b != b'.').collect();
    (digits, exp)
}

/// Core formatter for `_ecvt` (`fixed = false`) and `_fcvt` (`fixed = true`).
/// Returns `(ascii_digits, decpt, sign)`.
pub(crate) fn cvt_format(value: f64, count: i32, fixed: bool) -> (Vec<u8>, i32, i32) {
    let sign = i32::from(value.is_sign_negative());
    if !value.is_finite() {
        let tag: &[u8] = if value.is_nan() {
            if sign != 0 { b"1#IND" } else { b"1#QNAN" }
        } else {
            b"1#INF"
        };
        let decpt: i32 = 1;
        let ndig = if fixed {
            decpt.saturating_add(count).clamp(0, MAX_CVT_DIGITS as i32) as usize
        } else {
            count.clamp(0, MAX_CVT_DIGITS as i32) as usize
        };
        return (format_special(tag, ndig), decpt, sign);
    }
    if value == 0.0 {
        let ndig = count.clamp(0, MAX_CVT_DIGITS as i32) as usize;
        return (vec![b'0'; ndig], 0, sign);
    }

    let abs = value.abs();
    // High-precision mantissa & exponent to determine raw decimal position and half-way rounding.
    let (raw_digits, raw_exp) = sci_digits(abs, 17);
    let raw_dec = raw_exp.saturating_add(1);
    let rounds_up_zero = raw_digits.first().copied().unwrap_or(b'0') >= b'5';

    if !fixed {
        if count <= 0 {
            let dec = if rounds_up_zero {
                raw_dec.saturating_add(1)
            } else {
                raw_dec
            };
            return (Vec::new(), dec, sign);
        }
        let ndig = (count as usize).min(MAX_CVT_DIGITS);
        let (digits, exp) = sci_digits(abs, ndig.saturating_sub(1));
        return (digits, exp.saturating_add(1), sign);
    }

    // Fixed-point (_fcvt): `count` digits after the decimal point.
    let wanted = raw_dec.saturating_add(count);
    if wanted < 0 {
        return (Vec::new(), raw_dec, sign);
    }
    if wanted == 0 {
        if rounds_up_zero {
            return (vec![b'1'], raw_dec.saturating_add(1), sign);
        }
        return (Vec::new(), raw_dec, sign);
    }
    let ndig = (wanted as usize).min(MAX_CVT_DIGITS);
    let (mut digits, exp) = sci_digits(abs, ndig.saturating_sub(1));
    let new_dec = exp.saturating_add(1);
    if new_dec > raw_dec && digits.len() < MAX_CVT_DIGITS {
        // Rounding carried into a new leading digit (e.g. 99.99 with count=1 -> 100.0):
        // keep `count` fractional digits by appending one trailing zero.
        digits.push(b'0');
    }
    (digits, new_dec, sign)
}

fn write_cvt_result(
    ctx: &mut Context,
    digits: &[u8],
    dec: i32,
    sign: i32,
    dec_ptr: u32,
    sign_ptr: u32,
) -> u32 {
    if dec_ptr != 0 {
        ctx.memory.write::<i32>(dec_ptr, dec);
    }
    if sign_ptr != 0 {
        ctx.memory.write::<i32>(sign_ptr, sign);
    }
    let buf = tls(ctx).wrapping_add(Tls::CVT);
    let n = digits.len().min(MAX_CVT_DIGITS);
    if let Some(src) = digits.get(..n) {
        let _ = crate::guest::write_bytes(&mut ctx.memory, buf, src);
    }
    ctx.memory.write::<u8>(buf.wrapping_add(n as u32), 0);
    buf
}

// Wine: dlls/msvcrt/wcs.c _ecvt
#[win32_derive::dllexport(cdecl)]
pub fn _ecvt(ctx: &mut Context, value: f64, count: i32, dec: u32, sign: u32) -> u32 {
    let (digits, d, s) = cvt_format(value, count, false);
    write_cvt_result(ctx, &digits, d, s, dec, sign)
}

// Wine: dlls/msvcrt/wcs.c _fcvt
#[win32_derive::dllexport(cdecl)]
pub fn _fcvt(ctx: &mut Context, value: f64, count: i32, dec: u32, sign: u32) -> u32 {
    let (digits, d, s) = cvt_format(value, count, true);
    write_cvt_result(ctx, &digits, d, s, dec, sign)
}
