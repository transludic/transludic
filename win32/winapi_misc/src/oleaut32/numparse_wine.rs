// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/oleaut32/variant.c VarParseNumFromStr VarNumFromParseNum (LGPL-2.1-or-later)
//! OLE Automation string-to-number parser ported from Wine 12.0-rc1
//! (`dlls/oleaut32/variant.c`: `VarParseNumFromStr` and `VarNumFromParseNum`).
//!
//! Wine `dlls/oleaut32/variant.c`:
//!   Copyright 1998 Jean-Claude Cote
//!   Copyright 2003 Jon Griffiths
//!   Copyright 2005 Daniel Remenak
//!   Copyright 2006 Google (Benjamin Arai)
//!
//! Licensed under the GNU Lesser General Public License, version 2.1 or later
//! (`LICENSES/LGPL-2.1-or-later.txt`).

const DISP_E_TYPEMISMATCH: u32 = 0x8002_0005;
const DISP_E_OVERFLOW: u32 = 0x8002_000a;

const VT_I2: u16 = 2;
const VT_I4: u16 = 3;
const VT_R4: u16 = 4;
const VT_R8: u16 = 5;
const VT_I1: u16 = 16;
const VT_UI1: u16 = 17;
const VT_UI2: u16 = 18;
const VT_UI4: u16 = 19;
const VT_I8: u16 = 20;
const VT_UI8: u16 = 21;
const VT_INT: u16 = 22;
const VT_UINT: u16 = 23;

// NUMPRS_* output flags from Wine include/oleauto.h.
const NUMPRS_LEADING_WHITE: u32 = 0x0001;
const NUMPRS_TRAILING_WHITE: u32 = 0x0002;
const NUMPRS_LEADING_PLUS: u32 = 0x0004;
const NUMPRS_TRAILING_PLUS: u32 = 0x0008;
const NUMPRS_LEADING_MINUS: u32 = 0x0010;
const NUMPRS_TRAILING_MINUS: u32 = 0x0020;
const NUMPRS_HEX_OCT: u32 = 0x0040;
const NUMPRS_PARENS: u32 = 0x0080;
const NUMPRS_DECIMAL: u32 = 0x0100;
const NUMPRS_THOUSANDS: u32 = 0x0200;
const NUMPRS_CURRENCY: u32 = 0x0400;
const NUMPRS_EXPONENT: u32 = 0x0800;
const NUMPRS_NEG: u32 = 0x1_0000;
const NUMPRS_INEXACT: u32 = 0x2_0000;

// Internal parser state flags from Wine dlls/oleaut32/variant.c.
const B_PROCESSING_EXPONENT: u32 = 0x01;
const B_NEGATIVE_EXPONENT: u32 = 0x02;
const B_EXPONENT_START: u32 = 0x04;
const B_INEXACT_ZEROS: u32 = 0x08;
const B_LEADING_ZERO: u32 = 0x10;
const B_PROCESSING_HEX: u32 = 0x20;
const B_PROCESSING_OCT: u32 = 0x40;

const MAX_DIGITS: usize = 1024;

/// Parsed OLE numeric string (`NUMPARSE` + digit buffer from Wine `VarParseNumFromStr`).
pub(super) struct NumParse {
    out_flags: u32,
    base_shift: u8,
    pwr10: i32,
    digits: Vec<u8>,
}

/// Port of Wine `VarParseNumFromStr` (`NUMPRS_STD`, en-US number characters `'-'`, `'+'`, `'.'`,
/// `','`, `'$'`). Expects `s` already truncated at the first NUL if read from a BSTR.
pub(super) fn parse_num_from_str(s: &str) -> Result<NumParse, u32> {
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0usize;

    let mut out_flags: u32 = 0;
    let mut state: u32 = B_EXPONENT_START | B_INEXACT_ZEROS;
    let mut pwr10: i32 = 0;
    let mut base_shift: u8 = 0;
    let mut digits: Vec<u8> = Vec::new();

    // First consume all leading symbols and whitespace (Wine variant.c:1605-1695).
    while let Some(&ch) = chars.get(i) {
        if ch == '.' {
            out_flags |= NUMPRS_DECIMAL;
            i = i.saturating_add(1);
            if digits.is_empty() {
                while chars.get(i).copied() == Some('0') {
                    state |= B_LEADING_ZERO;
                    i = i.saturating_add(1);
                    pwr10 = pwr10.saturating_sub(1);
                }
            }
            break;
        } else if ch.is_whitespace() {
            out_flags |= NUMPRS_LEADING_WHITE;
            while chars.get(i).is_some_and(|c| c.is_whitespace()) {
                i = i.saturating_add(1);
            }
        } else if ch == ',' {
            return Err(DISP_E_TYPEMISMATCH);
        } else if ch == '+' && (out_flags & NUMPRS_LEADING_PLUS) == 0 {
            out_flags |= NUMPRS_LEADING_PLUS;
            i = i.saturating_add(1);
        } else if ch == '-' && (out_flags & NUMPRS_LEADING_MINUS) == 0 {
            out_flags |= NUMPRS_LEADING_MINUS | NUMPRS_NEG;
            i = i.saturating_add(1);
        } else if ch == '$' && (out_flags & NUMPRS_CURRENCY) == 0 {
            out_flags |= NUMPRS_CURRENCY;
            i = i.saturating_add(1);
        } else if ch == '(' && (out_flags & NUMPRS_PARENS) == 0 {
            out_flags |= NUMPRS_PARENS;
            i = i.saturating_add(1);
        } else {
            break;
        }
    }

    // Optional Basic hex (&H) or octal (&O) prefix (Wine variant.c:1697-1715).
    if (out_flags & (NUMPRS_CURRENCY | NUMPRS_DECIMAL)) == 0
        && chars.get(i).copied() == Some('&')
        && let Some(tag) = chars.get(i.saturating_add(1)).copied()
    {
        if tag == 'H' || tag == 'h' {
            state |= B_PROCESSING_HEX;
            out_flags |= NUMPRS_HEX_OCT;
            i = i.saturating_add(2);
        } else if tag == 'O' || tag == 'o' {
            state |= B_PROCESSING_OCT;
            out_flags |= NUMPRS_HEX_OCT;
            i = i.saturating_add(2);
        }
    }

    // Strip leading zeros (Wine variant.c:1718-1723).
    while chars.get(i).copied() == Some('0') {
        state |= B_LEADING_ZERO;
        i = i.saturating_add(1);
    }

    // Main digit/decimal/exponent loop (Wine variant.c:1725-1848).
    while let Some(&ch) = chars.get(i) {
        if ch.is_ascii_digit() {
            if (state & B_PROCESSING_EXPONENT) != 0 {
                if (state & B_EXPONENT_START) != 0 {
                    while chars.get(i).copied() == Some('0') {
                        i = i.saturating_add(1);
                    }
                }
                let mut exp_size: i32 = 0;
                while let Some(&ec) = chars.get(i) {
                    if !ec.is_ascii_digit() {
                        break;
                    }
                    let d = i32::from((ec as u8).wrapping_sub(b'0'));
                    exp_size = exp_size.saturating_mul(10).saturating_add(d).min(1_000_000);
                    i = i.saturating_add(1);
                }
                if (state & B_NEGATIVE_EXPONENT) != 0 {
                    exp_size = exp_size.wrapping_neg();
                }
                pwr10 = pwr10.saturating_add(exp_size);
                state &= !(B_PROCESSING_EXPONENT | B_EXPONENT_START);
                continue;
            } else {
                let d = (ch as u8).wrapping_sub(b'0');
                if digits.len() >= MAX_DIGITS
                    && (state & (B_PROCESSING_HEX | B_PROCESSING_OCT)) == 0
                {
                    out_flags |= NUMPRS_INEXACT;
                    if d != 0 {
                        state &= !B_INEXACT_ZEROS;
                    }
                    if (out_flags & NUMPRS_DECIMAL) != 0 {
                        pwr10 = pwr10.saturating_sub(1);
                    } else {
                        pwr10 = pwr10.saturating_add(1);
                    }
                } else {
                    if (state & B_PROCESSING_OCT) != 0 && (ch == '8' || ch == '9') {
                        break;
                    }
                    if digits.len() >= MAX_DIGITS {
                        return Err(DISP_E_OVERFLOW);
                    }
                    if (out_flags & NUMPRS_DECIMAL) != 0 {
                        pwr10 = pwr10.saturating_sub(1);
                    }
                    digits.push(d);
                }
            }
        } else if ch == ',' && (out_flags & NUMPRS_HEX_OCT) == 0 {
            out_flags |= NUMPRS_THOUSANDS;
        } else if ch == '.'
            && (out_flags & (NUMPRS_HEX_OCT | NUMPRS_DECIMAL | NUMPRS_EXPONENT)) == 0
        {
            out_flags |= NUMPRS_DECIMAL;
            if digits.is_empty() {
                while chars.get(i.saturating_add(1)).copied() == Some('0') {
                    state |= B_LEADING_ZERO;
                    i = i.saturating_add(1);
                    pwr10 = pwr10.saturating_sub(1);
                }
            }
        } else if (state & B_PROCESSING_HEX) != 0 && ch.is_ascii_hexdigit() {
            if digits.len() >= MAX_DIGITS {
                return Err(DISP_E_OVERFLOW);
            }
            let d = ch.to_digit(16).unwrap_or(0) as u8;
            digits.push(d);
        } else if (ch == 'e' || ch == 'E')
            && (out_flags & (NUMPRS_HEX_OCT | NUMPRS_CURRENCY | NUMPRS_EXPONENT)) == 0
        {
            state |= B_PROCESSING_EXPONENT;
            out_flags |= NUMPRS_EXPONENT;
        } else if (state & B_PROCESSING_EXPONENT) != 0 && ch == '+' {
            // Positive exponent sign ignored (Wine variant.c:1833).
        } else if (state & B_PROCESSING_EXPONENT) != 0 && ch == '-' {
            state |= B_NEGATIVE_EXPONENT;
        } else {
            break;
        }
        i = i.saturating_add(1);
    }

    if digits.is_empty() && (state & B_LEADING_ZERO) != 0 {
        digits.push(0);
    }

    if (out_flags & NUMPRS_EXPONENT) != 0 && (state & B_PROCESSING_EXPONENT) != 0 {
        return Err(DISP_E_TYPEMISMATCH);
    }

    if (out_flags & NUMPRS_INEXACT) != 0 {
        if (state & B_INEXACT_ZEROS) != 0 {
            out_flags &= !NUMPRS_INEXACT;
        }
    } else if (state & B_PROCESSING_HEX) != 0 {
        pwr10 = 0;
        base_shift = 4;
    } else if (state & B_PROCESSING_OCT) != 0 {
        pwr10 = 0;
        base_shift = 3;
    } else {
        while digits.len() > 1 && digits.last().copied() == Some(0) {
            pwr10 = pwr10.saturating_add(1);
            digits.pop();
        }
    }

    // Consume trailing symbols and whitespace (Wine variant.c:1894-1955).
    while let Some(&ch) = chars.get(i) {
        if ch == ',' {
            if (out_flags & NUMPRS_HEX_OCT) == 0 {
                out_flags |= NUMPRS_THOUSANDS;
                i = i.saturating_add(1);
            } else {
                break;
            }
        } else if ch.is_whitespace() {
            out_flags |= NUMPRS_TRAILING_WHITE;
            while chars.get(i).is_some_and(|c| c.is_whitespace()) {
                i = i.saturating_add(1);
            }
        } else if ch == '+' && (out_flags & NUMPRS_LEADING_PLUS) == 0 {
            out_flags |= NUMPRS_TRAILING_PLUS;
            i = i.saturating_add(1);
        } else if ch == '-' && (out_flags & NUMPRS_LEADING_MINUS) == 0 {
            out_flags |= NUMPRS_TRAILING_MINUS | NUMPRS_NEG;
            i = i.saturating_add(1);
        } else if ch == ')' && (out_flags & NUMPRS_PARENS) != 0 {
            out_flags |= NUMPRS_NEG;
            i = i.saturating_add(1);
        } else if ch == '$' && (out_flags & NUMPRS_HEX_OCT) == 0 {
            out_flags |= NUMPRS_CURRENCY;
            i = i.saturating_add(1);
        } else {
            break;
        }
    }

    if (out_flags & NUMPRS_PARENS) != 0 && (out_flags & NUMPRS_NEG) == 0 {
        return Err(DISP_E_TYPEMISMATCH);
    }
    if i != chars.len() {
        return Err(DISP_E_TYPEMISMATCH);
    }
    if digits.is_empty() {
        return Err(DISP_E_TYPEMISMATCH);
    }

    Ok(NumParse {
        out_flags,
        base_shift,
        pwr10,
        digits,
    })
}

/// Port of Wine `VarNumFromParseNum` for integer and real VARIANT target types, returning the
/// 64-bit little-endian VARIANT payload for `target_vt`.
pub(super) fn num_from_parse_num(np: &NumParse, target_vt: u16) -> Result<u64, u32> {
    if np.base_shift != 0 {
        // Hex or octal: Wine treats digits as unsigned bit patterns, ignoring NUMPRS_NEG
        // (Wine variant.c:2030-2135).
        let shift = u32::from(np.base_shift);
        let mut ul64: u64 = 0;
        for &d in &np.digits {
            let d64 = u64::from(d);
            if ul64 > (u64::MAX >> shift).saturating_sub(d64) {
                return Err(DISP_E_OVERFLOW);
            }
            ul64 = (ul64 << shift).wrapping_add(d64);
        }
        let l64 = ul64.wrapping_neg() as i64;
        return match target_vt {
            VT_I1 | VT_UI1 => {
                if (ul64 >> 8) == 0 {
                    Ok(ul64 & 0xff)
                } else {
                    Err(DISP_E_OVERFLOW)
                }
            }
            VT_I2 | VT_UI2 => {
                if (ul64 >> 16) == 0 {
                    Ok(ul64 & 0xffff)
                } else {
                    Err(DISP_E_OVERFLOW)
                }
            }
            VT_I4 | VT_INT | VT_UI4 | VT_UINT => {
                if (ul64 >> 32) == 0 {
                    Ok(ul64 & 0xffff_ffff)
                } else {
                    Err(DISP_E_OVERFLOW)
                }
            }
            VT_I8 | VT_UI8 => Ok(ul64),
            VT_R4 => {
                if ul64 <= i32::MAX as u64 {
                    Ok(u64::from((ul64 as f32).to_bits()))
                } else if l64 >= i64::from(i32::MIN) {
                    Ok(u64::from((l64 as f32).to_bits()))
                } else {
                    Err(DISP_E_OVERFLOW)
                }
            }
            VT_R8 => {
                if ul64 <= i32::MAX as u64 {
                    Ok((ul64 as f64).to_bits())
                } else if l64 >= i64::from(i32::MIN) {
                    Ok((l64 as f64).to_bits())
                } else {
                    Err(DISP_E_OVERFLOW)
                }
            }
            _ => Err(DISP_E_TYPEMISMATCH),
        };
    }

    // Decimal path: split into whole digits, fractional digits, and scale (Wine variant.c:2140-2172).
    let c_dig = np.digits.len();
    let (whole_digits, frac_digits, multiplier10, divisor10): (usize, usize, usize, usize) =
        if np.pwr10 < 0 {
            let neg_pwr = np.pwr10.unsigned_abs() as usize;
            if neg_pwr >= c_dig {
                (0, c_dig, 0, neg_pwr)
            } else {
                let w = c_dig.saturating_sub(neg_pwr);
                (w, neg_pwr, 0, neg_pwr)
            }
        } else {
            (c_dig, 0, np.pwr10 as usize, 0)
        };

    match target_vt {
        VT_I1 | VT_UI1 | VT_I2 | VT_UI2 | VT_I4 | VT_UI4 | VT_I8 | VT_UI8 | VT_INT | VT_UINT => {
            let mut ul64: u64 = 0;
            for &d in np.digits.get(..whole_digits).unwrap_or(&[]) {
                let d64 = u64::from(d);
                if ul64 > u64::MAX / 10 || (ul64 == u64::MAX / 10 && d64 > u64::MAX % 10) {
                    return Err(DISP_E_OVERFLOW);
                }
                ul64 = ul64.wrapping_mul(10).wrapping_add(d64);
            }
            for _ in 0..multiplier10 {
                if ul64 > u64::MAX / 10 {
                    return Err(DISP_E_OVERFLOW);
                }
                ul64 = ul64.wrapping_mul(10);
            }
            // Round fractional part with round-half-to-even (Dutch rounding, Wine variant.c:2218).
            // Only when divisor10 == frac_digits is digits[whole_digits] the tenths place;
            // when divisor10 > frac_digits, the fractional value is < 0.1 (< 0.5).
            if frac_digits > 0 && divisor10 == frac_digits {
                let frac = np.digits.get(whole_digits..).unwrap_or(&[]);
                let first = frac.first().copied().unwrap_or(0);
                let adjust = if first > 5 {
                    true
                } else if first == 5 {
                    let any_tail = frac.get(1..).unwrap_or(&[]).iter().any(|&x| x != 0);
                    any_tail || (ul64 & 1) != 0
                } else {
                    false
                };
                if adjust {
                    if ul64 == u64::MAX {
                        return Err(DISP_E_OVERFLOW);
                    }
                    ul64 = ul64.wrapping_add(1);
                }
            }
            let neg = (np.out_flags & NUMPRS_NEG) != 0 && ul64 != 0;
            if neg {
                let abs_i1_min = i8::MIN.unsigned_abs() as u64;
                let abs_i2_min = i16::MIN.unsigned_abs() as u64;
                let abs_i4_min = i32::MIN.unsigned_abs() as u64;
                let abs_i8_min = i64::MIN.unsigned_abs();
                match target_vt {
                    VT_I1 if ul64 <= abs_i1_min => Ok(ul64.wrapping_neg() & 0xff),
                    VT_I2 if ul64 <= abs_i2_min => Ok(ul64.wrapping_neg() & 0xffff),
                    VT_I4 | VT_INT if ul64 <= abs_i4_min => Ok(ul64.wrapping_neg() & 0xffff_ffff),
                    VT_I8 if ul64 <= abs_i8_min => Ok(ul64.wrapping_neg()),
                    _ => Err(DISP_E_OVERFLOW),
                }
            } else {
                match target_vt {
                    VT_I1 if ul64 <= i8::MAX as u64 => Ok(ul64 & 0xff),
                    VT_UI1 if ul64 <= u64::from(u8::MAX) => Ok(ul64 & 0xff),
                    VT_I2 if ul64 <= i16::MAX as u64 => Ok(ul64 & 0xffff),
                    VT_UI2 if ul64 <= u64::from(u16::MAX) => Ok(ul64 & 0xffff),
                    VT_I4 | VT_INT if ul64 <= i32::MAX as u64 => Ok(ul64 & 0xffff_ffff),
                    VT_UI4 | VT_UINT if ul64 <= u64::from(u32::MAX) => Ok(ul64 & 0xffff_ffff),
                    VT_I8 if ul64 <= i64::MAX as u64 => Ok(ul64),
                    VT_UI8 => Ok(ul64),
                    _ => Err(DISP_E_OVERFLOW),
                }
            }
        }
        VT_R4 | VT_R8 => {
            let whole = decimal_digits_to_f64(&np.digits, np.pwr10)?;
            let neg = (np.out_flags & NUMPRS_NEG) != 0 && whole != 0.0;
            if target_vt == VT_R4 {
                // Wine variant.c:2447: non-zero magnitude outside [FLT_MIN, FLT_MAX] overflows.
                if (whole <= f64::from(f32::MAX) && whole >= f64::from(f32::MIN_POSITIVE))
                    || whole == 0.0
                {
                    let f = if neg { -(whole as f32) } else { whole as f32 };
                    Ok(u64::from(f.to_bits()))
                } else {
                    Err(DISP_E_OVERFLOW)
                }
            } else {
                let f = if neg { -whole } else { whole };
                Ok(f.to_bits())
            }
        }
        _ => Err(DISP_E_TYPEMISMATCH),
    }
}

/// Convert non-negative decimal `digits * 10^pwr10` into an `f64` magnitude, returning
/// `DISP_E_OVERFLOW` when it exceeds `f64::MAX` and `0.0` when it underflows `f64::MIN_POSITIVE`
/// (matching Wine `VarNumFromParseNum` `dblMinimums`/`dblMaximums`).
fn decimal_digits_to_f64(digits: &[u8], pwr10: i32) -> Result<f64, u32> {
    if digits.iter().all(|&d| d == 0) {
        return Ok(0.0);
    }
    let top_exp = i64::from(pwr10)
        .saturating_add(digits.len() as i64)
        .saturating_sub(1);
    if top_exp > 309 {
        return Err(DISP_E_OVERFLOW);
    }
    if top_exp < -325 {
        return Ok(0.0);
    }
    let mut ascii = String::with_capacity(digits.len().saturating_add(16));
    for &d in digits {
        ascii.push((b'0'.wrapping_add(d)) as char);
    }
    if pwr10 != 0 {
        ascii.push('e');
        ascii.push_str(&pwr10.to_string());
    }
    let v = ascii.parse::<f64>().map_err(|_| DISP_E_TYPEMISMATCH)?;
    if !v.is_finite() {
        return Err(DISP_E_OVERFLOW);
    }
    // Wine variant.c:2434: values below R8_MIN (DBL_MIN) underflow to 0.0.
    if v < f64::MIN_POSITIVE {
        return Ok(0.0);
    }
    Ok(v)
}

/// Parse an OLE numeric string directly as `VT_R8` (`f64`), matching Wine `VarR8FromStr`.
pub(super) fn parse_num_f64(s: &str) -> Result<f64, u32> {
    let np = parse_num_from_str(s)?;
    let bits = num_from_parse_num(&np, VT_R8)?;
    Ok(f64::from_bits(bits))
}

/// Parse an OLE numeric string directly for a target integer or float `VARTYPE`.
pub(super) fn parse_num_for_vt(s: &str, target_vt: u16) -> Result<u64, u32> {
    let np = parse_num_from_str(s)?;
    num_from_parse_num(&np, target_vt)
}
