// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// VectorFromBstr, BstrFromVector, format_real_bstr, VariantChangeTypeEx follow Wine's dlls/oleaut32/safearray.c, dlls/oleaut32/vartype.c, dlls/oleaut32/variant.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/oleaut32/vartype.c:
//   Copyright 2003 Jon Griffiths
// Wine 12.0-rc1 dlls/oleaut32/variant.c:
//   Copyright 1998 Jean-Claude Cote
//   Copyright 2003 Jon Griffiths
//   Copyright 2005 Daniel Remenak
//   Copyright 2006 Google (Benjamin Arai)
// Wine 12.0-rc1 dlls/oleaut32/safearray.c:
//   Copyright 1999 Sylvain St-Germain
//   Copyright 2002-2003 Marcus Meissner
//   Copyright 2003 Jon Griffiths
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! Variant type coercions (`VariantChangeTypeEx`, `VectorFromBstr`, `BstrFromVector`).
// provenance-default: wine-informed (dlls/oleaut32/variant.c and safearray.c behaviour; own structure)

#![allow(non_snake_case)]

use runtime::Context;

use super::safearray::{
    SafeArrayCopy, SafeArrayCreate, SafeArrayDestroy, SafeArrayGetDim, SafeArrayGetElemsize,
};
use super::variant_ops::VariantCopyInd;
use super::{
    alloc_bstr_str, ordinal6, ordinal9, ordinal149, ordinal150, read_bstr_cstr, valid_vartype,
};

const S_OK: u32 = 0;
const E_INVALIDARG: u32 = 0x8007_0057;
const E_OUTOFMEMORY: u32 = 0x8007_000e;
const DISP_E_TYPEMISMATCH: u32 = 0x8002_0005;
const DISP_E_BADVARTYPE: u32 = 0x8002_0008;
const DISP_E_OVERFLOW: u32 = 0x8002_000a;

const VT_EMPTY: u16 = 0;
const VT_NULL: u16 = 1;
const VT_I2: u16 = 2;
const VT_I4: u16 = 3;
const VT_R4: u16 = 4;
const VT_R8: u16 = 5;
const VT_CY: u16 = 6;
const VT_DATE: u16 = 7;
const VT_BSTR: u16 = 8;
const VT_DISPATCH: u16 = 9;
const VT_ERROR: u16 = 10;
const VT_BOOL: u16 = 11;
const VT_VARIANT: u16 = 12;
const VT_UNKNOWN: u16 = 13;
const VT_DECIMAL: u16 = 14;
const VT_I1: u16 = 16;
const VT_UI1: u16 = 17;
const VT_UI2: u16 = 18;
const VT_UI4: u16 = 19;
const VT_I8: u16 = 20;
const VT_UI8: u16 = 21;
const VT_INT: u16 = 22;
const VT_UINT: u16 = 23;
const VT_RECORD: u16 = 36;
const VT_CLSID: u16 = 72;
const VT_ARRAY: u16 = 0x2000;
const VT_BYREF: u16 = 0x4000;

const VARIANT_TRUE: i16 = -1;
const VARIANT_FALSE: i16 = 0;
const VARIANT_NOVALUEPROP: u16 = 0x0001;
const VARIANT_ALPHABOOL: u16 = 0x0002;
const VARIANT_NOUSEROVERRIDE: u16 = 0x0004;
const VARIANT_CALENDAR_HIJRI: u16 = 0x0008;
const VARIANT_LOCALBOOL: u16 = 0x0010;
const VARIANT_CALENDAR_THAI: u16 = 0x0020;
const VARIANT_CALENDAR_GREGORIAN: u16 = 0x0040;
const VARIANT_USE_NLS: u16 = 0x0080;
const VARIANT_CALENDAR_MASK: u16 =
    VARIANT_CALENDAR_HIJRI | VARIANT_CALENDAR_THAI | VARIANT_CALENDAR_GREGORIAN;

fn rd16(ctx: &Context, at: u32) -> Option<u16> {
    crate::guest::user_bytes(&ctx.memory, at, 2)
        .and_then(|b| <[u8; 2]>::try_from(b).ok())
        .map(u16::from_le_bytes)
}

fn rd32(ctx: &Context, at: u32) -> Option<u32> {
    crate::guest::user_bytes(&ctx.memory, at, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes)
}

fn rd64(ctx: &Context, at: u32) -> Option<u64> {
    crate::guest::user_bytes(&ctx.memory, at, 8)
        .and_then(|b| <[u8; 8]>::try_from(b).ok())
        .map(u64::from_le_bytes)
}

fn rd_var(ctx: &Context, at: u32) -> Option<[u8; 16]> {
    crate::guest::user_bytes(&ctx.memory, at, 16).and_then(|b| <[u8; 16]>::try_from(b).ok())
}

fn var_u16(raw: &[u8; 16], off: usize) -> u16 {
    raw.get(off..off.saturating_add(2))
        .and_then(|b| <[u8; 2]>::try_from(b).ok())
        .map_or(0, u16::from_le_bytes)
}

fn var_u32(raw: &[u8; 16], off: usize) -> u32 {
    raw.get(off..off.saturating_add(4))
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map_or(0, u32::from_le_bytes)
}

fn var_u64(raw: &[u8; 16], off: usize) -> u64 {
    raw.get(off..off.saturating_add(8))
        .and_then(|b| <[u8; 8]>::try_from(b).ok())
        .map_or(0, u64::from_le_bytes)
}

fn make_var(vt: u16, payload: u64) -> [u8; 16] {
    let [t0, t1] = vt.to_le_bytes();
    let [p0, p1, p2, p3, p4, p5, p6, p7] = payload.to_le_bytes();
    [t0, t1, 0, 0, 0, 0, 0, 0, p0, p1, p2, p3, p4, p5, p6, p7]
}

/// VectorFromBstr (ordinal 413): creates a 1D `VT_UI1` SAFEARRAY holding the raw bytes of `bstr`.
// provenance: wine-port dlls/oleaut32/safearray.c VectorFromBstr (LGPL-2.1-or-later)
// Wine: dlls/oleaut32/safearray.c VectorFromBstr
#[win32_derive::dllexport]
pub fn VectorFromBstr(ctx: &mut Context, bstr: u32, ppsa: u32) -> u32 {
    if ppsa == 0 {
        return E_INVALIDARG;
    }
    let len = ordinal149(ctx, bstr);
    let Some(sab) = crate::kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, 8)
    else {
        return E_OUTOFMEMORY;
    };
    let [b0, b1, b2, b3] = len.to_le_bytes();
    let sb = [b0, b1, b2, b3, 0, 0, 0, 0];
    crate::guest::write_user(&mut ctx.memory, sab, &sb);
    let psa = SafeArrayCreate(ctx, VT_UI1, 1, sab);
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, sab);
    if psa == 0 {
        return E_OUTOFMEMORY;
    }
    if len > 0 && bstr != 0 {
        let Some(data) = rd32(ctx, psa.wrapping_add(super::safearray::off_data(ctx))) else {
            SafeArrayDestroy(ctx, psa);
            return E_OUTOFMEMORY;
        };
        if !crate::guest::copy(&mut ctx.memory, data, bstr, len as usize) {
            SafeArrayDestroy(ctx, psa);
            return E_INVALIDARG;
        }
    }
    if !crate::guest::write_ptr(ctx, ppsa, psa.into()) {
        SafeArrayDestroy(ctx, psa);
        crate::guest::bad_pointer("VectorFromBstr", ppsa);
        return E_INVALIDARG;
    }
    S_OK
}

/// VectorFromBstr by ordinal (413).
// Wine: dlls/oleaut32/oleaut32.spec 413 VectorFromBstr
#[win32_derive::dllexport]
pub fn ordinal413(ctx: &mut Context, bstr: u32, ppsa: u32) -> u32 {
    VectorFromBstr(ctx, bstr, ppsa)
}

/// BstrFromVector (ordinal 414): creates a BSTR from the raw bytes of a 1D 1-byte-element SAFEARRAY.
// provenance: wine-port dlls/oleaut32/safearray.c BstrFromVector (LGPL-2.1-or-later)
// Wine: dlls/oleaut32/safearray.c BstrFromVector
#[win32_derive::dllexport]
pub fn BstrFromVector(ctx: &mut Context, psa: u32, pbstr: u32) -> u32 {
    if pbstr == 0 {
        return E_INVALIDARG;
    }
    if !crate::guest::write_ptr(ctx, pbstr, 0) {
        crate::guest::bad_pointer("BstrFromVector", pbstr);
        return E_INVALIDARG;
    }
    if psa == 0 || SafeArrayGetDim(ctx, psa) != 1 || SafeArrayGetElemsize(ctx, psa) != 1 {
        return E_INVALIDARG;
    }
    let Some(data) = rd32(ctx, psa.wrapping_add(super::safearray::off_data(ctx))) else {
        return E_INVALIDARG;
    };
    let Some(count) = rd32(ctx, psa.wrapping_add(super::safearray::off_bounds(ctx))) else {
        return E_INVALIDARG;
    };
    let bstr = ordinal150(ctx, data, count);
    if bstr == 0 {
        return E_OUTOFMEMORY;
    }
    crate::guest::write_ptr(ctx, pbstr, bstr.into());
    S_OK
}

/// BstrFromVector by ordinal (414).
// Wine: dlls/oleaut32/oleaut32.spec 414 BstrFromVector
#[win32_derive::dllexport]
pub fn ordinal414(ctx: &mut Context, psa: u32, pbstr: u32) -> u32 {
    BstrFromVector(ctx, psa, pbstr)
}

/// Dereference a `VT_BYREF` variant into a by-value 16-byte snapshot (does not AddRef/copy).
/// Allows at most one `VT_VARIANT | VT_BYREF` indirection followed by one typed `VT_BYREF`
/// indirection; chained `VT_VARIANT | VT_BYREF -> VT_VARIANT | VT_BYREF` returns `E_INVALIDARG`.
fn deref_byref(ctx: &Context, mut raw: [u8; 16]) -> Result<[u8; 16], u32> {
    if var_u16(&raw, 0) == (VT_VARIANT | VT_BYREF) {
        let ptr = var_u32(&raw, 8);
        if ptr == 0 {
            return Err(DISP_E_TYPEMISMATCH);
        }
        let inner = rd_var(ctx, ptr).ok_or(E_INVALIDARG)?;
        if var_u16(&inner, 0) == (VT_VARIANT | VT_BYREF) {
            return Err(E_INVALIDARG);
        }
        raw = inner;
    }
    let vt = var_u16(&raw, 0);
    if vt & VT_BYREF == 0 {
        return Ok(raw);
    }
    let ptr = var_u32(&raw, 8);
    if ptr == 0 {
        return Err(DISP_E_TYPEMISMATCH);
    }
    let base = vt & !VT_BYREF;
    if base == VT_VARIANT {
        return Err(E_INVALIDARG);
    }
    if base & VT_ARRAY != 0 {
        let psa = rd32(ctx, ptr).ok_or(E_INVALIDARG)?;
        return Ok(make_var(base, u64::from(psa)));
    }
    let payload = match base {
        VT_I1 | VT_UI1 => {
            let b = crate::guest::user_bytes(&ctx.memory, ptr, 1)
                .and_then(|s| s.first().copied())
                .ok_or(E_INVALIDARG)?;
            u64::from(b)
        }
        VT_I2 | VT_UI2 | VT_BOOL => u64::from(rd16(ctx, ptr).ok_or(E_INVALIDARG)?),
        VT_I4 | VT_UI4 | VT_R4 | VT_ERROR | VT_INT | VT_UINT | VT_BSTR | VT_DISPATCH
        | VT_UNKNOWN => u64::from(rd32(ctx, ptr).ok_or(E_INVALIDARG)?),
        VT_R8 | VT_CY | VT_DATE | VT_I8 | VT_UI8 => rd64(ctx, ptr).ok_or(E_INVALIDARG)?,
        VT_DECIMAL => {
            let mut dec = rd_var(ctx, ptr).ok_or(E_INVALIDARG)?;
            let [t0, t1] = VT_DECIMAL.to_le_bytes();
            dec[0] = t0;
            dec[1] = t1;
            return Ok(dec);
        }
        VT_RECORD => {
            crate::faked::faked!(
                kind: "refused",
                "oleaut32",
                "VariantChangeTypeEx: VT_RECORD|VT_BYREF dereference not implemented"
            );
            return Err(DISP_E_BADVARTYPE);
        }
        _ => return Err(DISP_E_BADVARTYPE),
    };
    Ok(make_var(base, payload))
}

/// Extract a numeric value from a scalar variant as `f64` (or exact `i64`/`u64` where applicable).
enum Scalar {
    I64(i64),
    U64(u64),
    F64(f64),
    /// Raw `VARIANT_BOOL` (`i16`) so `VarUI1FromBool`/`VarUI2FromBool`/`VarUI4FromBool`/
    /// `VarUI8FromBool`/`VarI1FromBool` preserve bit truncation of `-1` (and non-canonical values).
    Bool(i16),
}

/// Shared real-to-BSTR formatter matching Wine `VARIANT_BstrFromReal` (`VarBstrFromR4` uses 7
/// significant digits, `VarBstrFromR8` uses 15): behaves like C `%.7G`/`%.15G` with round-half-up
/// on ties, expands scientific notation to fixed-point when `|exp| + extra_decimals < sig_digits`,
/// and canonicalizes `"-0"` to `"0"`.
// provenance: wine-port dlls/oleaut32/vartype.c VARIANT_BstrFromReal (LGPL-2.1-or-later)
// Wine: dlls/oleaut32/vartype.c VARIANT_BstrFromReal
pub(super) fn format_real_bstr(val: f64, sig_digits: usize) -> String {
    if !val.is_finite() {
        // Wine dlls/oleaut32/vartype.c VARIANT_BstrFromReal delegates to UCRT _swprintf_l("%.*G")
        // (dlls/msvcrt/printf.h pf_output_special_fp): "INF", "-INF", "NAN", "-NAN(IND)".
        if val.is_nan() {
            return if val.is_sign_negative() {
                "-NAN(IND)".to_string()
            } else {
                "NAN".to_string()
            };
        }
        return if val.is_sign_negative() {
            "-INF".to_string()
        } else {
            "INF".to_string()
        };
    }
    if val == 0.0 {
        return "0".to_string();
    }
    let prec = sig_digits.max(1);
    let neg = val.is_sign_negative();
    // Format enough exact decimal digits (81 sig digits, well past the worst-case binary64
    // distance to a 15-digit midpoint) so we round half-up ONCE at `prec` without double-rounding
    // from Rust's 17-digit shortest form.
    let sci = format!("{:.80E}", val.abs());
    let Some((mant_str, exp_str)) = sci.split_once('E') else {
        return sci;
    };
    let mut exp = exp_str.parse::<i32>().unwrap_or(0);
    let mut digits: Vec<u8> = mant_str
        .bytes()
        .filter(|b| b.is_ascii_digit())
        .map(|b| b.wrapping_sub(b'0'))
        .collect();
    if digits.is_empty() {
        return "0".to_string();
    }

    // Round to `prec` significant digits (half away from zero, matching Windows/Wine UCRT %.7G/%.15G).
    if digits.len() > prec {
        let round_up = digits.get(prec).copied().unwrap_or(0) >= 5;
        digits.truncate(prec);
        if round_up {
            let mut carry = true;
            for d in digits.iter_mut().rev() {
                if *d < 9 {
                    *d = d.wrapping_add(1);
                    carry = false;
                    break;
                }
                *d = 0;
            }
            if carry {
                digits.clear();
                digits.push(1);
                exp = exp.saturating_add(1);
            }
        }
    }

    // Trim trailing fractional zeros (keeping at least one digit).
    while digits.len() > 1 && digits.last().copied() == Some(0) {
        digits.pop();
    }
    if digits.len() == 1 && digits.first().copied() == Some(0) {
        return "0".to_string();
    }

    // Wine VARIANT_BstrFromReal: C %.*G uses fixed notation for -4 <= exp < prec; when %.*G
    // emits E notation, Wine expands back to fixed if |exp| + extra_decimals < prec.
    let extra_decimals = digits.len().saturating_sub(2);
    let use_fixed = if exp >= 0 {
        exp < (prec as i32)
    } else {
        exp >= -4 || (exp.unsigned_abs() as usize).saturating_add(extra_decimals) < prec
    };

    let mut out = String::new();
    if neg {
        out.push('-');
    }
    if use_fixed {
        if exp >= 0 {
            let int_len = (exp as usize).saturating_add(1);
            if int_len >= digits.len() {
                for &d in &digits {
                    out.push((b'0'.wrapping_add(d)) as char);
                }
                for _ in 0..int_len.saturating_sub(digits.len()) {
                    out.push('0');
                }
            } else {
                for &d in digits.get(..int_len).unwrap_or(&[]) {
                    out.push((b'0'.wrapping_add(d)) as char);
                }
                out.push('.');
                for &d in digits.get(int_len..).unwrap_or(&[]) {
                    out.push((b'0'.wrapping_add(d)) as char);
                }
            }
        } else {
            out.push_str("0.");
            let lead_zeros = (exp.unsigned_abs() as usize).saturating_sub(1);
            for _ in 0..lead_zeros {
                out.push('0');
            }
            for &d in &digits {
                out.push((b'0'.wrapping_add(d)) as char);
            }
        }
    } else {
        if let Some(&first) = digits.first() {
            out.push((b'0'.wrapping_add(first)) as char);
        }
        if digits.len() > 1 {
            out.push('.');
            for &d in digits.get(1..).unwrap_or(&[]) {
                out.push((b'0'.wrapping_add(d)) as char);
            }
        }
        let exp_sign = if exp < 0 { '-' } else { '+' };
        out.push('E');
        out.push(exp_sign);
        out.push_str(&format!("{:02}", exp.unsigned_abs()));
    }
    out
}

fn parse_bstr_bool(s: &str) -> Result<bool, u32> {
    // Wine dlls/oleaut32/vartype.c VarBoolFromStr: try VarR8FromStr first; on
    // DISP_E_TYPEMISMATCH check exact "#TRUE#"/"#FALSE#" (case-sensitive) and
    // "true"/"false" (case-insensitive, without trimming whitespace).
    match super::numparse_wine::parse_num_f64(s) {
        Ok(v) => return Ok(v != 0.0),
        Err(DISP_E_TYPEMISMATCH) => {}
        Err(hr) => return Err(hr),
    }
    if s == "#TRUE#" || s.eq_ignore_ascii_case("true") {
        return Ok(true);
    }
    if s == "#FALSE#" || s.eq_ignore_ascii_case("false") {
        return Ok(false);
    }
    Err(DISP_E_TYPEMISMATCH)
}

fn read_scalar(ctx: &Context, src_vt: u16, raw: &[u8; 16], want_bool: bool) -> Result<Scalar, u32> {
    let p = var_u64(raw, 8);
    match src_vt {
        VT_EMPTY => Ok(Scalar::I64(0)),
        VT_I1 => Ok(Scalar::I64(i64::from(p as u8 as i8))),
        VT_UI1 => Ok(Scalar::U64(u64::from(p as u8))),
        VT_I2 => Ok(Scalar::I64(i64::from(p as u16 as i16))),
        VT_UI2 => Ok(Scalar::U64(u64::from(p as u16))),
        VT_I4 | VT_INT => Ok(Scalar::I64(i64::from(p as u32 as i32))),
        VT_UI4 | VT_UINT => Ok(Scalar::U64(u64::from(p as u32))),
        VT_I8 => Ok(Scalar::I64(p as i64)),
        VT_UI8 => Ok(Scalar::U64(p)),
        VT_R4 => Ok(Scalar::F64(f64::from(f32::from_bits(p as u32)))),
        VT_R8 => Ok(Scalar::F64(f64::from_bits(p))),
        VT_BOOL => Ok(Scalar::Bool(p as u16 as i16)),
        VT_BSTR => {
            let s = read_bstr_cstr(ctx, p as u32).ok_or(E_INVALIDARG)?;
            if want_bool {
                parse_bstr_bool(&s)
                    .map(|b| Scalar::Bool(if b { VARIANT_TRUE } else { VARIANT_FALSE }))
            } else {
                super::numparse_wine::parse_num_f64(&s).map(Scalar::F64)
            }
        }
        VT_NULL | VT_ERROR | VT_UNKNOWN | VT_RECORD => Err(DISP_E_TYPEMISMATCH),
        VT_CY | VT_DATE | VT_DECIMAL | VT_DISPATCH => {
            crate::faked::faked!(
                kind: "refused",
                "oleaut32",
                "VariantChangeTypeEx: coercion from VT_CY/VT_DATE/VT_DECIMAL/VT_DISPATCH not implemented"
            );
            Err(DISP_E_TYPEMISMATCH)
        }
        _ => Err(DISP_E_BADVARTYPE),
    }
}

fn scalar_to_i64(s: &Scalar, min: i64, max: i64) -> Result<i64, u32> {
    let v = match *s {
        Scalar::I64(n) => n,
        Scalar::U64(n) => i64::try_from(n).map_err(|_| DISP_E_OVERFLOW)?,
        Scalar::Bool(b) => i64::from(b),
        Scalar::F64(f) => {
            if !f.is_finite() {
                return Err(DISP_E_OVERFLOW);
            }
            let r = f.round_ties_even();
            // 2^63 is not representable as i64; i64::MAX as f64 rounds up to 2^63.
            const TWO_POW_63: f64 = 9_223_372_036_854_775_808.0;
            if r < (min as f64) || r >= TWO_POW_63 || (max < i64::MAX && r > (max as f64)) {
                return Err(DISP_E_OVERFLOW);
            }
            r as i64
        }
    };
    if v < min || v > max {
        Err(DISP_E_OVERFLOW)
    } else {
        Ok(v)
    }
}

fn scalar_to_u64(s: &Scalar, max: u64) -> Result<u64, u32> {
    let v = match *s {
        Scalar::I64(n) => u64::try_from(n).map_err(|_| DISP_E_OVERFLOW)?,
        Scalar::U64(n) => n,
        // Wine VarUI1/2/4/8FromBool cast VARIANT_BOOL (i16) to the target unsigned width
        // (truncating/sign-extending -1 to 255 / 0xffff / 0xffff_ffff / u64::MAX).
        Scalar::Bool(b) => (i64::from(b) as u64) & max,
        Scalar::F64(f) => {
            if !f.is_finite() {
                return Err(DISP_E_OVERFLOW);
            }
            let r = f.round_ties_even();
            // 2^64 is not representable as u64; u64::MAX as f64 rounds up to 2^64.
            const TWO_POW_64: f64 = 18_446_744_073_709_551_616.0;
            if r < 0.0 || r >= TWO_POW_64 || (max < u64::MAX && r > (max as f64)) {
                return Err(DISP_E_OVERFLOW);
            }
            r as u64
        }
    };
    if v > max { Err(DISP_E_OVERFLOW) } else { Ok(v) }
}

fn scalar_to_f64(s: &Scalar) -> f64 {
    match *s {
        Scalar::I64(n) => n as f64,
        Scalar::U64(n) => n as f64,
        Scalar::F64(f) => f,
        Scalar::Bool(b) => f64::from(b),
    }
}

/// Wine `VARIANT_Coerce` copies raw bits without range checking for same-width signed/unsigned
/// integer pairs (`I1<->UI1`, `I2<->UI2`, `I4|INT<->UI4|UINT`, `I8<->UI8`) and `INT<->I4`,
/// `UINT<->UI4`.
fn same_width_int_bits(src_vt: u16, dst_vt: u16, raw: &[u8; 16]) -> Option<u64> {
    let p = var_u64(raw, 8);
    match (src_vt, dst_vt) {
        (VT_I1, VT_UI1) | (VT_UI1, VT_I1) => Some(p & 0xff),
        (VT_I2, VT_UI2) | (VT_UI2, VT_I2) => Some(p & 0xffff),
        (VT_I4 | VT_INT, VT_UI4 | VT_UINT | VT_I4 | VT_INT)
        | (VT_UI4 | VT_UINT, VT_I4 | VT_INT | VT_UI4 | VT_UINT) => Some(p & 0xffff_ffff),
        (VT_I8, VT_UI8) | (VT_UI8, VT_I8) => Some(p),
        _ => None,
    }
}

/// True when `lcid` explicitly names a non-English locale (not 0, `LOCALE_INVARIANT`,
/// `LOCALE_USER_DEFAULT`, `LOCALE_SYSTEM_DEFAULT`, or primary `LANG_ENGLISH` = 0x09).
pub(super) fn is_non_english_lcid(lcid: u32) -> bool {
    let lang = lcid & 0xffff;
    if matches!(lang, 0 | 0x007f | 0x0400 | 0x0800 | 0x0c00 | 0x1000) {
        return false;
    }
    (lang & 0x03ff) != 0x0009
}

fn format_scalar_bstr(
    ctx: &mut Context,
    src_vt: u16,
    raw: &[u8; 16],
    lcid: u32,
    wFlags: u16,
) -> Result<u32, u32> {
    let p = var_u64(raw, 8);
    let text = match src_vt {
        VT_EMPTY => String::new(),
        VT_I1 => format!("{}", p as u8 as i8),
        VT_UI1 => format!("{}", p as u8),
        VT_I2 => format!("{}", p as u16 as i16),
        VT_UI2 => format!("{}", p as u16),
        VT_I4 | VT_INT => format!("{}", p as u32 as i32),
        VT_UI4 | VT_UINT => format!("{}", p as u32),
        VT_I8 => format!("{}", p as i64),
        VT_UI8 => format!("{p}"),
        VT_R4 => format_real_bstr(f64::from(f32::from_bits(p as u32)), 7),
        VT_R8 => format_real_bstr(f64::from_bits(p), 15),
        VT_BOOL => {
            let is_true = (p as u16 as i16) != 0;
            if wFlags & (VARIANT_ALPHABOOL | VARIANT_LOCALBOOL) != 0 {
                if (wFlags & VARIANT_LOCALBOOL) != 0 && is_non_english_lcid(lcid) {
                    crate::faked::faked!(
                        kind: "flag",
                        "oleaut32",
                        "VariantChangeTypeEx: VARIANT_LOCALBOOL with non-English LCID returns English True/False"
                    );
                }
                if is_true { "True" } else { "False" }
            } else if is_true {
                "-1"
            } else {
                "0"
            }
            .to_string()
        }
        VT_BSTR => {
            let bstr = p as u32;
            let n = ordinal149(ctx, bstr);
            let copy = ordinal150(ctx, bstr, n);
            return if copy == 0 {
                Err(E_OUTOFMEMORY)
            } else {
                Ok(copy)
            };
        }
        VT_NULL | VT_ERROR | VT_UNKNOWN | VT_RECORD => return Err(DISP_E_TYPEMISMATCH),
        VT_CY | VT_DATE | VT_DECIMAL | VT_DISPATCH => {
            crate::faked::faked!(
                kind: "refused",
                "oleaut32",
                "VariantChangeTypeEx: BSTR coercion from VT_CY/VT_DATE/VT_DECIMAL/VT_DISPATCH not implemented"
            );
            return Err(DISP_E_TYPEMISMATCH);
        }
        _ => return Err(DISP_E_BADVARTYPE),
    };
    let bstr = alloc_bstr_str(ctx, &text);
    if bstr == 0 {
        Err(E_OUTOFMEMORY)
    } else {
        Ok(bstr)
    }
}

/// Commit `result` into `pvargDest` by clearing `pvargDest` first; if clearing fails, runs
/// `cleanup` so any newly allocated value isn't leaked.
fn commit_dest(
    ctx: &mut Context,
    pvargDest: u32,
    result: [u8; 16],
    cleanup: impl FnOnce(&mut Context),
) -> u32 {
    let hr = ordinal9(ctx, pvargDest);
    if (hr as i32) < 0 {
        cleanup(ctx);
        return hr;
    }
    if !crate::guest::write_user(&mut ctx.memory, pvargDest, &result) {
        cleanup(ctx);
        crate::guest::bad_pointer("VariantChangeTypeEx", pvargDest);
        return E_INVALIDARG;
    }
    S_OK
}

/// VariantChangeTypeEx (ordinal 147): validates source and target VARTYPEs, dereferences
/// `VT_BYREF` sources, supports array coercions (same-type `VT_ARRAY`, `VT_ARRAY|VT_UI1 <-> VT_BSTR`)
/// and standard scalar coercions (`VT_EMPTY`, `VT_I1`/`I2`/`I4`/`I8`/`INT`, `VT_UI1`/`UI2`/`UI4`/`UI8`/`UINT`,
/// `VT_R4`/`R8`, `VT_BOOL`, `VT_BSTR`). Supports in-place conversion (`pvargDest == pvargSrc`).
// provenance: wine-port dlls/oleaut32/variant.c VariantChangeTypeEx VARIANT_Coerce VARIANT_CoerceArray (LGPL-2.1-or-later)
// Wine: dlls/oleaut32/variant.c VariantChangeTypeEx
#[win32_derive::dllexport]
pub fn VariantChangeTypeEx(
    ctx: &mut Context,
    pvargDest: u32,
    pvargSrc: u32,
    lcid: u32,
    wFlags: u16,
    vt: u16,
) -> u32 {
    if pvargDest == 0 || pvargSrc == 0 {
        return E_INVALIDARG;
    }
    let Some(src_raw) = rd_var(ctx, pvargSrc) else {
        crate::guest::bad_pointer("VariantChangeTypeEx", pvargSrc);
        return DISP_E_BADVARTYPE;
    };
    let Some(dest_raw) = rd_var(ctx, pvargDest) else {
        crate::guest::bad_pointer("VariantChangeTypeEx", pvargDest);
        return DISP_E_BADVARTYPE;
    };
    let orig_src_vt = var_u16(&src_raw, 0);
    if (vt & 0x0fff) == VT_CLSID
        || (orig_src_vt & 0x0fff) == VT_CLSID
        || !valid_vartype(orig_src_vt)
        || !valid_vartype(vt)
    {
        return DISP_E_BADVARTYPE;
    }
    let dest_vt = var_u16(&dest_raw, 0);
    if !valid_vartype(dest_vt) {
        return DISP_E_BADVARTYPE;
    }
    if vt & VT_BYREF != 0 {
        return DISP_E_TYPEMISMATCH;
    }

    let deref = match deref_byref(ctx, src_raw) {
        Ok(v) => v,
        Err(hr) => return hr,
    };
    let src_vt = var_u16(&deref, 0);
    if (src_vt & 0x0fff) == VT_CLSID || !valid_vartype(src_vt) {
        return DISP_E_BADVARTYPE;
    }

    // Array coercions (Wine: VARIANT_CoerceArray).
    if (src_vt & VT_ARRAY != 0) || (vt & VT_ARRAY != 0) {
        if src_vt == (VT_ARRAY | VT_UI1) && vt == VT_BSTR {
            let psa = var_u32(&deref, 8);
            if psa == 0 || SafeArrayGetDim(ctx, psa) != 1 || SafeArrayGetElemsize(ctx, psa) != 1 {
                return E_INVALIDARG;
            }
            let Some(data) = rd32(ctx, psa.wrapping_add(super::safearray::off_data(ctx))) else {
                return E_INVALIDARG;
            };
            let Some(count) = rd32(ctx, psa.wrapping_add(super::safearray::off_bounds(ctx))) else {
                return E_INVALIDARG;
            };
            let bstr = ordinal150(ctx, data, count);
            if bstr == 0 {
                return E_OUTOFMEMORY;
            }
            return commit_dest(ctx, pvargDest, make_var(VT_BSTR, u64::from(bstr)), |ctx| {
                ordinal6(ctx, bstr);
            });
        }
        if src_vt == VT_BSTR && vt == (VT_ARRAY | VT_UI1) {
            let bstr = var_u32(&deref, 8);
            let Some(out_psa) = crate::kernel32::lock()
                .process_heap
                .try_alloc(&mut ctx.memory, 8)
            // a SAFEARRAY*, 8 bytes in 64-bit
            else {
                return E_OUTOFMEMORY;
            };
            let hr = VectorFromBstr(ctx, bstr, out_psa);
            let psa = rd32(ctx, out_psa).unwrap_or(0);
            crate::kernel32::lock()
                .process_heap
                .free(&mut ctx.memory, out_psa);
            if (hr as i32) < 0 {
                return hr;
            }
            return commit_dest(
                ctx,
                pvargDest,
                make_var(VT_ARRAY | VT_UI1, u64::from(psa)),
                |ctx| {
                    SafeArrayDestroy(ctx, psa);
                },
            );
        }
        if src_vt == vt {
            if pvargDest == pvargSrc && orig_src_vt & VT_BYREF == 0 {
                return S_OK;
            }
            let psa = var_u32(&deref, 8);
            let Some(out_psa) = crate::kernel32::lock()
                .process_heap
                .try_alloc(&mut ctx.memory, 8)
            // a SAFEARRAY*, 8 bytes in 64-bit
            else {
                return E_OUTOFMEMORY;
            };
            let hr = SafeArrayCopy(ctx, psa, out_psa);
            let copy = rd32(ctx, out_psa).unwrap_or(0);
            crate::kernel32::lock()
                .process_heap
                .free(&mut ctx.memory, out_psa);
            if (hr as i32) < 0 {
                return hr;
            }
            return commit_dest(ctx, pvargDest, make_var(vt, u64::from(copy)), |ctx| {
                SafeArrayDestroy(ctx, copy);
            });
        }
        return DISP_E_TYPEMISMATCH;
    }

    // Same-type non-array fast path.
    if src_vt == vt {
        if pvargDest == pvargSrc && orig_src_vt & VT_BYREF == 0 {
            return S_OK;
        }
        // Always make a full owned copy into a separate temporary first (matching Wine
        // VariantCopyInd into vSrcDeref) before clearing pvargDest, so neither a VT_BYREF
        // pointing into pvargDest nor a by-value source inside pvargDest's own SAFEARRAY
        // can be freed before it is copied (M1, X2).
        let Some(tmp) = crate::kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, 16)
        else {
            return E_OUTOFMEMORY;
        };
        crate::guest::write_user(&mut ctx.memory, tmp, &[0u8; 16]);
        let hr = VariantCopyInd(ctx, tmp, pvargSrc);
        if (hr as i32) < 0 {
            crate::kernel32::lock()
                .process_heap
                .free(&mut ctx.memory, tmp);
            return hr;
        }
        let clear_hr = ordinal9(ctx, pvargDest);
        if (clear_hr as i32) < 0 {
            ordinal9(ctx, tmp);
            crate::kernel32::lock()
                .process_heap
                .free(&mut ctx.memory, tmp);
            return clear_hr;
        }
        let copied = rd_var(ctx, tmp).unwrap_or([0u8; 16]);
        let ok = crate::guest::write_user(&mut ctx.memory, pvargDest, &copied);
        if !ok {
            ordinal9(ctx, tmp);
        }
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, tmp);
        return if ok {
            S_OK
        } else {
            crate::guest::bad_pointer("VariantChangeTypeEx", pvargDest);
            E_INVALIDARG
        };
    }

    // Wine VARIANT_Coerce: VARIANT_NOVALUEPROP prevents coercing IDispatch via its default
    // property (except to VT_UNKNOWN or same-type VT_DISPATCH handled above).
    if (wFlags & VARIANT_NOVALUEPROP) != 0 && src_vt == VT_DISPATCH && vt != VT_UNKNOWN {
        return DISP_E_TYPEMISMATCH;
    }

    // Target is VT_EMPTY: allowed for every type up to VT_UINT except 15, VT_ERROR, VT_NULL
    // (including VT_DISPATCH, VT_UNKNOWN, VT_VARIANT; matching Wine VARIANT_Coerce).
    if vt == VT_EMPTY {
        let ok = src_vt <= VT_UINT && src_vt != 15 && src_vt != VT_ERROR && src_vt != VT_NULL;
        if !ok {
            return DISP_E_TYPEMISMATCH;
        }
        return commit_dest(ctx, pvargDest, make_var(VT_EMPTY, 0), |_| {});
    }
    // Target is VT_NULL: allowed for standard scalar types (VT_EMPTY..=VT_UINT except 15/VT_ERROR).
    if vt == VT_NULL {
        let ok = src_vt <= VT_UINT && src_vt != 15 && src_vt != VT_ERROR;
        if !ok {
            return DISP_E_TYPEMISMATCH;
        }
        return commit_dest(ctx, pvargDest, make_var(VT_NULL, 0), |_| {});
    }

    // Same-width signed/unsigned integer pairs copy raw bits without range checks (Wine VARIANT_Coerce).
    if let Some(bits) = same_width_int_bits(src_vt, vt, &deref) {
        return commit_dest(ctx, pvargDest, make_var(vt, bits), |_| {});
    }

    // Log once when ignored flags or a non-English LCID (for real/date/currency string
    // conversions where locale actually changes formatting/parsing) are passed (X12).
    if (wFlags & VARIANT_USE_NLS) != 0 {
        crate::faked::faked!(
            kind: "flag",
            "oleaut32",
            "VariantChangeTypeEx: VARIANT_USE_NLS flag ignored"
        );
    }
    if (wFlags & VARIANT_NOUSEROVERRIDE) != 0 {
        crate::faked::faked!(
            kind: "flag",
            "oleaut32",
            "VariantChangeTypeEx: VARIANT_NOUSEROVERRIDE flag ignored"
        );
    }
    if (wFlags & VARIANT_CALENDAR_MASK) != 0 {
        crate::faked::faked!(
            kind: "flag",
            "oleaut32",
            "VariantChangeTypeEx: VARIANT_CALENDAR_* flag ignored"
        );
    }
    if is_non_english_lcid(lcid)
        && (src_vt == VT_BSTR || vt == VT_BSTR)
        && (matches!(src_vt, VT_R4 | VT_R8 | VT_DATE | VT_CY)
            || matches!(vt, VT_R4 | VT_R8 | VT_DATE | VT_CY))
    {
        crate::faked::faked!(
            kind: "flag",
            "oleaut32",
            "VariantChangeTypeEx: non-English LCID ignored (using en-US formatting/parsing)"
        );
    }

    // Target is VT_BSTR.
    if vt == VT_BSTR {
        let bstr = match format_scalar_bstr(ctx, src_vt, &deref, lcid, wFlags) {
            Ok(b) => b,
            Err(hr) => return hr,
        };
        return commit_dest(ctx, pvargDest, make_var(VT_BSTR, u64::from(bstr)), |ctx| {
            ordinal6(ctx, bstr);
        });
    }

    // Unimplemented target types must log and refuse BEFORE reading/parsing the source so
    // non-numeric date strings ("1/1/2001" -> VT_DATE) and interface conversions
    // (VT_UNKNOWN -> VT_DISPATCH) are never refused silently (X3).
    if matches!(vt, VT_CY | VT_DATE | VT_DECIMAL | VT_DISPATCH | VT_UNKNOWN) {
        crate::faked::faked!(
            kind: "refused",
            "oleaut32",
            "VariantChangeTypeEx: coercion to VT_CY/VT_DATE/VT_DECIMAL/VT_DISPATCH/VT_UNKNOWN not implemented"
        );
        return DISP_E_TYPEMISMATCH;
    }

    // Source is VT_BSTR -> numeric target: dispatch directly to Wine's VarParseNumFromStr +
    // VarNumFromParseNum port so hex/octal bit patterns, Dutch rounding, and VT_R4 underflow
    // match Wine exactly.
    if src_vt == VT_BSTR
        && matches!(
            vt,
            VT_I1
                | VT_UI1
                | VT_I2
                | VT_UI2
                | VT_I4
                | VT_UI4
                | VT_I8
                | VT_UI8
                | VT_INT
                | VT_UINT
                | VT_R4
                | VT_R8
        )
    {
        let Some(s) = read_bstr_cstr(ctx, var_u32(&deref, 8)) else {
            return E_INVALIDARG;
        };
        let payload = match super::numparse_wine::parse_num_for_vt(&s, vt) {
            Ok(p) => p,
            Err(hr) => return hr,
        };
        return commit_dest(ctx, pvargDest, make_var(vt, payload), |_| {});
    }

    // Target is numeric or VT_BOOL.
    let want_bool = vt == VT_BOOL;
    let scalar = match read_scalar(ctx, src_vt, &deref, want_bool) {
        Ok(s) => s,
        Err(hr) => return hr,
    };

    let payload: u64 = match vt {
        VT_I1 => match scalar {
            // Wine VarI1FromBool truncates VARIANT_BOOL (i16) to CHAR (i8).
            Scalar::Bool(b) => u64::from(b as i8 as u8),
            _ => match scalar_to_i64(&scalar, i64::from(i8::MIN), i64::from(i8::MAX)) {
                Ok(v) => u64::from(v as i8 as u8),
                Err(hr) => return hr,
            },
        },
        VT_UI1 => match scalar_to_u64(&scalar, u64::from(u8::MAX)) {
            Ok(v) => v,
            Err(hr) => return hr,
        },
        VT_I2 => match scalar_to_i64(&scalar, i64::from(i16::MIN), i64::from(i16::MAX)) {
            Ok(v) => u64::from(v as i16 as u16),
            Err(hr) => return hr,
        },
        VT_UI2 => match scalar_to_u64(&scalar, u64::from(u16::MAX)) {
            Ok(v) => v,
            Err(hr) => return hr,
        },
        VT_I4 | VT_INT => match scalar_to_i64(&scalar, i64::from(i32::MIN), i64::from(i32::MAX)) {
            Ok(v) => u64::from(v as i32 as u32),
            Err(hr) => return hr,
        },
        VT_UI4 | VT_UINT => match scalar_to_u64(&scalar, u64::from(u32::MAX)) {
            Ok(v) => v,
            Err(hr) => return hr,
        },
        VT_I8 => match scalar_to_i64(&scalar, i64::MIN, i64::MAX) {
            Ok(v) => v as u64,
            Err(hr) => return hr,
        },
        VT_UI8 => match scalar_to_u64(&scalar, u64::MAX) {
            Ok(v) => v,
            Err(hr) => return hr,
        },
        VT_R4 => {
            let f = scalar_to_f64(&scalar);
            let f32v = f as f32;
            if !f32v.is_finite() {
                return DISP_E_OVERFLOW;
            }
            u64::from(f32v.to_bits())
        }
        VT_R8 => scalar_to_f64(&scalar).to_bits(),
        VT_BOOL => {
            let b = match scalar {
                Scalar::I64(n) => n != 0,
                Scalar::U64(n) => n != 0,
                Scalar::F64(f) => f != 0.0,
                Scalar::Bool(b) => b != 0,
            };
            u64::from((if b { VARIANT_TRUE } else { VARIANT_FALSE }) as u16)
        }
        _ => return DISP_E_TYPEMISMATCH,
    };

    commit_dest(ctx, pvargDest, make_var(vt, payload), |_| {})
}

/// A 64-bit program's VARIANT changed to the type it already has, into another VARIANT, is a
/// VariantCopy of all its 24 bytes, with no temporary of VariantChangeTypeEx's 16. None for
/// every other call.
pub(super) fn change_to_same_type(
    ctx: &mut Context,
    pvargDest: u32,
    pvargSrc: u32,
    vt: u16,
) -> Option<u32> {
    if !ctx.cpu.long_mode() || pvargDest == pvargSrc {
        return None;
    }
    let held = crate::guest::user_bytes(&ctx.memory, pvargSrc, 24)?
        .get(..2)
        .and_then(|b| <[u8; 2]>::try_from(b).ok())
        .map(u16::from_le_bytes)?;
    (held == vt).then(|| super::ordinal10(ctx, pvargDest, pvargSrc))
}

/// VariantChangeTypeEx by ordinal (147).
// Wine: dlls/oleaut32/oleaut32.spec 147 VariantChangeTypeEx
#[win32_derive::dllexport]
pub fn ordinal147(
    ctx: &mut Context,
    pvargDest: u32,
    pvargSrc: u32,
    lcid: u32,
    wFlags: u16,
    vt: u16,
) -> u32 {
    if let Some(hr) = change_to_same_type(ctx, pvargDest, pvargSrc, vt) {
        return hr;
    }
    VariantChangeTypeEx(ctx, pvargDest, pvargSrc, lcid, wFlags, vt)
}
