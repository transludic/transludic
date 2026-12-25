//! Variant type coercions (`VariantChangeTypeEx`, `VectorFromBstr`, `BstrFromVector`).
// provenance-default: wine-informed (dlls/oleaut32/variant.c and safearray.c behaviour; own structure)

#![allow(non_snake_case)]

use runtime::Context;

use super::safearray::{
    SafeArrayCopy, SafeArrayCreate, SafeArrayDestroy, SafeArrayGetDim, SafeArrayGetElemsize,
};
use super::variant_ops::VariantCopyInd;
use super::{ordinal6, ordinal9, ordinal10, ordinal149, ordinal150, valid_vartype};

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
const VARIANT_LOCALBOOL: u16 = 0x0010;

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
// provenance: wine-informed dlls/oleaut32/safearray.c VectorFromBstr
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
        let Some(data) = rd32(ctx, psa.wrapping_add(12)) else {
            SafeArrayDestroy(ctx, psa);
            return E_OUTOFMEMORY;
        };
        if !crate::guest::copy(&mut ctx.memory, data, bstr, len as usize) {
            SafeArrayDestroy(ctx, psa);
            return E_INVALIDARG;
        }
    }
    if !crate::guest::write_user(&mut ctx.memory, ppsa, &psa.to_le_bytes()) {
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
// provenance: wine-informed dlls/oleaut32/safearray.c BstrFromVector
// Wine: dlls/oleaut32/safearray.c BstrFromVector
#[win32_derive::dllexport]
pub fn BstrFromVector(ctx: &mut Context, psa: u32, pbstr: u32) -> u32 {
    if pbstr == 0 {
        return E_INVALIDARG;
    }
    if !crate::guest::write_user(&mut ctx.memory, pbstr, &0u32.to_le_bytes()) {
        crate::guest::bad_pointer("BstrFromVector", pbstr);
        return E_INVALIDARG;
    }
    if psa == 0 || SafeArrayGetDim(ctx, psa) != 1 || SafeArrayGetElemsize(ctx, psa) != 1 {
        return E_INVALIDARG;
    }
    let Some(data) = rd32(ctx, psa.wrapping_add(12)) else {
        return E_INVALIDARG;
    };
    let Some(count) = rd32(ctx, psa.wrapping_add(16)) else {
        return E_INVALIDARG;
    };
    let bstr = ordinal150(ctx, data, count);
    if bstr == 0 {
        return E_OUTOFMEMORY;
    }
    crate::guest::write_user(&mut ctx.memory, pbstr, &bstr.to_le_bytes());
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

fn read_bstr_string(ctx: &Context, bstr: u32) -> Option<String> {
    if bstr == 0 {
        return Some(String::new());
    }
    let byte_len = rd32(ctx, bstr.checked_sub(4)?)?;
    let slice = crate::guest::user_bytes(&ctx.memory, bstr, byte_len as usize)?;
    let units: Vec<u16> = slice
        .chunks_exact(2)
        .filter_map(|c| <[u8; 2]>::try_from(c).ok())
        .map(u16::from_le_bytes)
        .collect();
    Some(String::from_utf16_lossy(&units))
}

fn alloc_bstr_str(ctx: &mut Context, s: &str) -> u32 {
    let units: Vec<u16> = s.encode_utf16().collect();
    let mut bytes = Vec::with_capacity(units.len().saturating_mul(2));
    for u in units {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    let len = u32::try_from(bytes.len()).unwrap_or(0);
    let bstr = ordinal150(ctx, 0, len);
    if bstr != 0 && !bytes.is_empty() {
        crate::guest::write_user(&mut ctx.memory, bstr, &bytes);
    }
    bstr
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

/// Parsed numeric string modeled on Wine `VarParseNumFromStr` (`NUMPRS_STD`, en-US syntax):
/// leading/trailing whitespace, leading/trailing `+`/`-`, negative parentheses `"(5)"`,
/// thousands separator `','`, currency `'$'`, decimal `'.'`, exponent `'e'`/`'E'`, and
/// Basic hex/octal prefixes (`"&H"`/`"&O"`).
struct ParsedNum {
    neg: bool,
    digits: Vec<u8>,
    pwr10: i32,
    base_shift: u8,
}

impl ParsedNum {
    fn parse(s: &str) -> Result<Self, u32> {
        let chars: Vec<char> = s.chars().collect();
        let n = chars.len();
        let mut i = 0usize;

        let mut neg = false;
        let mut seen_lead_plus = false;
        let mut seen_lead_minus = false;
        let mut seen_currency = false;
        let mut seen_open_paren = false;
        let mut had_decimal = false;
        let mut had_leading_zero = false;
        let mut pwr10: i32 = 0;

        // Leading symbols and whitespace.
        while let Some(&ch) = chars.get(i) {
            if ch.is_whitespace() {
                i = i.saturating_add(1);
            } else if ch == ',' {
                // Thousands separator is not allowed before the first digit.
                return Err(DISP_E_TYPEMISMATCH);
            } else if ch == '.' {
                had_decimal = true;
                i = i.saturating_add(1);
                while chars.get(i).copied() == Some('0') {
                    had_leading_zero = true;
                    i = i.saturating_add(1);
                    pwr10 = pwr10.saturating_sub(1);
                }
                break;
            } else if ch == '+' && !seen_lead_plus && !seen_lead_minus {
                seen_lead_plus = true;
                i = i.saturating_add(1);
            } else if ch == '-' && !seen_lead_plus && !seen_lead_minus {
                seen_lead_minus = true;
                neg = true;
                i = i.saturating_add(1);
            } else if ch == '$' && !seen_currency {
                seen_currency = true;
                i = i.saturating_add(1);
            } else if ch == '(' && !seen_open_paren {
                seen_open_paren = true;
                i = i.saturating_add(1);
            } else {
                break;
            }
        }

        // Optional Basic hex (&H) or octal (&O) prefix (not after currency or decimal).
        let mut base_shift: u8 = 0;
        if !seen_currency
            && !had_decimal
            && chars.get(i).copied() == Some('&')
            && let Some(tag) = chars.get(i.saturating_add(1)).copied()
        {
            if tag == 'H' || tag == 'h' {
                base_shift = 4;
                i = i.saturating_add(2);
            } else if tag == 'O' || tag == 'o' {
                base_shift = 3;
                i = i.saturating_add(2);
            }
        }

        // Strip leading zeros.
        while chars.get(i).copied() == Some('0') {
            had_leading_zero = true;
            i = i.saturating_add(1);
        }

        const MAX_DIGITS: usize = 64;
        let mut digits: Vec<u8> = Vec::new();
        let mut had_exp = false;
        let mut in_exp = false;
        let mut exp_neg = false;
        let mut exp_sign_seen = false;

        while let Some(&ch) = chars.get(i) {
            if base_shift == 4 {
                if let Some(d) = ch.to_digit(16) {
                    if digits.len() >= MAX_DIGITS {
                        return Err(DISP_E_OVERFLOW);
                    }
                    digits.push(d as u8);
                    i = i.saturating_add(1);
                } else {
                    break;
                }
            } else if base_shift == 3 {
                if let Some(d) = ch.to_digit(8) {
                    if digits.len() >= MAX_DIGITS {
                        return Err(DISP_E_OVERFLOW);
                    }
                    digits.push(d as u8);
                    i = i.saturating_add(1);
                } else {
                    break;
                }
            } else if let Some(d) = ch.to_digit(10) {
                if in_exp {
                    let mut exp_val: i64 = 0;
                    while let Some(&ec) = chars.get(i) {
                        let Some(ed) = ec.to_digit(10) else {
                            break;
                        };
                        exp_val = exp_val
                            .saturating_mul(10)
                            .saturating_add(i64::from(ed))
                            .min(1_000_000);
                        i = i.saturating_add(1);
                    }
                    let signed_exp = if exp_neg { -exp_val } else { exp_val };
                    pwr10 = pwr10.saturating_add(signed_exp as i32);
                    in_exp = false;
                    // Exponent ends the numeric body.
                    break;
                } else {
                    if digits.len() >= MAX_DIGITS {
                        if !had_decimal {
                            pwr10 = pwr10.saturating_add(1);
                        }
                    } else {
                        if had_decimal {
                            pwr10 = pwr10.saturating_sub(1);
                        }
                        digits.push(d as u8);
                    }
                    i = i.saturating_add(1);
                }
            } else if in_exp && !exp_sign_seen && (ch == '+' || ch == '-') {
                exp_sign_seen = true;
                exp_neg = ch == '-';
                i = i.saturating_add(1);
            } else if ch == ',' && !in_exp && !had_exp {
                i = i.saturating_add(1);
            } else if ch == '.' && !had_decimal && !had_exp {
                had_decimal = true;
                i = i.saturating_add(1);
                if digits.is_empty() {
                    while chars.get(i).copied() == Some('0') {
                        had_leading_zero = true;
                        i = i.saturating_add(1);
                        pwr10 = pwr10.saturating_sub(1);
                    }
                }
            } else if (ch == 'e' || ch == 'E')
                && !seen_currency
                && !had_exp
                && (!digits.is_empty() || had_leading_zero)
            {
                had_exp = true;
                in_exp = true;
                i = i.saturating_add(1);
            } else {
                break;
            }
        }

        if in_exp {
            return Err(DISP_E_TYPEMISMATCH);
        }
        if digits.is_empty() && had_leading_zero {
            digits.push(0);
            pwr10 = 0;
        }
        if digits.is_empty() {
            return Err(DISP_E_TYPEMISMATCH);
        }

        if base_shift == 0 {
            while digits.len() > 1 && digits.last().copied() == Some(0) {
                digits.pop();
                pwr10 = pwr10.saturating_add(1);
            }
            if digits.len() == 1 && digits.first().copied() == Some(0) {
                pwr10 = 0;
            }
        } else {
            pwr10 = 0;
        }

        // Trailing symbols and whitespace.
        let mut seen_trail_sign = false;
        let mut seen_close_paren = false;
        while let Some(&ch) = chars.get(i) {
            if ch.is_whitespace() {
                i = i.saturating_add(1);
            } else if ch == ',' && base_shift == 0 {
                i = i.saturating_add(1);
            } else if ch == '+' && !seen_lead_plus && !seen_lead_minus && !seen_trail_sign {
                seen_trail_sign = true;
                i = i.saturating_add(1);
            } else if ch == '-' && !seen_lead_plus && !seen_lead_minus && !seen_trail_sign {
                seen_trail_sign = true;
                neg = true;
                i = i.saturating_add(1);
            } else if ch == ')' && seen_open_paren && !seen_close_paren {
                seen_close_paren = true;
                neg = true;
                i = i.saturating_add(1);
            } else if ch == '$' && !seen_currency && base_shift == 0 {
                seen_currency = true;
                i = i.saturating_add(1);
            } else {
                break;
            }
        }

        if seen_open_paren && !seen_close_paren {
            return Err(DISP_E_TYPEMISMATCH);
        }
        if i != n {
            return Err(DISP_E_TYPEMISMATCH);
        }

        Ok(Self {
            neg,
            digits,
            pwr10,
            base_shift,
        })
    }

    fn to_hex_or_oct_u64(&self) -> Result<u64, u32> {
        let shift = u32::from(self.base_shift);
        let mut acc: u64 = 0;
        for &d in &self.digits {
            if acc > (u64::MAX >> shift) {
                return Err(DISP_E_OVERFLOW);
            }
            acc = (acc << shift) | u64::from(d);
        }
        Ok(acc)
    }

    fn to_f64(&self) -> Result<f64, u32> {
        if self.base_shift != 0 {
            let u = self.to_hex_or_oct_u64()?;
            let v = u as f64;
            return Ok(if self.neg && u != 0 { -v } else { v });
        }
        if self.digits.len() == 1 && self.digits.first().copied() == Some(0) {
            return Ok(0.0);
        }
        let top_exp = i64::from(self.pwr10)
            .saturating_add(self.digits.len() as i64)
            .saturating_sub(1);
        if top_exp > 309 {
            return Err(DISP_E_OVERFLOW);
        }
        if top_exp < -325 {
            return Ok(0.0);
        }
        let mut ascii = String::with_capacity(self.digits.len().saturating_add(16));
        if self.neg {
            ascii.push('-');
        }
        for &d in &self.digits {
            ascii.push((b'0'.wrapping_add(d)) as char);
        }
        if self.pwr10 != 0 {
            ascii.push('e');
            ascii.push_str(&self.pwr10.to_string());
        }
        let v = ascii.parse::<f64>().map_err(|_| DISP_E_TYPEMISMATCH)?;
        if v.is_finite() {
            Ok(v)
        } else {
            Err(DISP_E_OVERFLOW)
        }
    }

    fn to_scalar(&self) -> Result<Scalar, u32> {
        if self.base_shift != 0 {
            let u = self.to_hex_or_oct_u64()?;
            if self.neg {
                let abs_min = (i64::MAX as u64).wrapping_add(1);
                if u == abs_min {
                    return Ok(Scalar::I64(i64::MIN));
                }
                if u <= i64::MAX as u64 {
                    return Ok(Scalar::I64(-(u as i64)));
                }
                return Err(DISP_E_OVERFLOW);
            }
            return Ok(if u <= i64::MAX as u64 {
                Scalar::I64(u as i64)
            } else {
                Scalar::U64(u)
            });
        }
        if self.digits.len() == 1 && self.digits.first().copied() == Some(0) {
            return Ok(Scalar::I64(0));
        }
        if self.pwr10 >= 0 && i64::from(self.pwr10).saturating_add(self.digits.len() as i64) <= 20 {
            let mut mag: u128 = 0;
            for &d in &self.digits {
                mag = mag.saturating_mul(10).saturating_add(u128::from(d));
            }
            for _ in 0..self.pwr10 {
                mag = mag.saturating_mul(10);
            }
            if !self.neg && mag <= u128::from(u64::MAX) {
                let u = mag as u64;
                return Ok(if u <= i64::MAX as u64 {
                    Scalar::I64(u as i64)
                } else {
                    Scalar::U64(u)
                });
            }
            let abs_min = u128::from(i64::MAX as u64).saturating_add(1);
            if self.neg && mag <= abs_min {
                let v = if mag == abs_min {
                    i64::MIN
                } else {
                    -(mag as i64)
                };
                return Ok(Scalar::I64(v));
            }
        }
        self.to_f64().map(Scalar::F64)
    }
}

/// Shared OLE number string parser for `VarCmp` (returns `DISP_E_OVERFLOW` on overflow such as
/// `"1e400"`, `DISP_E_TYPEMISMATCH` on invalid syntax).
pub(super) fn parse_ole_number_f64(s: &str) -> Result<f64, u32> {
    ParsedNum::parse(s)?.to_f64()
}

fn parse_bstr_number(s: &str) -> Result<Scalar, u32> {
    ParsedNum::parse(s)?.to_scalar()
}

/// Shared real-to-BSTR formatter matching Wine `VARIANT_BstrFromReal` (`VarBstrFromR4` uses 7
/// significant digits, `VarBstrFromR8` uses 15): behaves like C `%.7G`/`%.15G` with round-half-up
/// on ties, expands scientific notation to fixed-point when `|exp| + extra_decimals < sig_digits`,
/// and canonicalizes `"-0"` to `"0"`.
// provenance: wine-informed dlls/oleaut32/vartype.c VARIANT_BstrFromReal
// Wine: dlls/oleaut32/vartype.c VARIANT_BstrFromReal
pub(super) fn format_real_bstr(val: f64, sig_digits: usize) -> String {
    if !val.is_finite() {
        return format!("{val}");
    }
    if val == 0.0 {
        return "0".to_string();
    }
    let prec = sig_digits.max(1);
    let neg = val.is_sign_negative();
    let sci = format!("{:E}", val.abs());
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
    let t = s.trim();
    if t.eq_ignore_ascii_case("true") || t.eq_ignore_ascii_case("#true#") {
        return Ok(true);
    }
    if t.eq_ignore_ascii_case("false") || t.eq_ignore_ascii_case("#false#") {
        return Ok(false);
    }
    match parse_bstr_number(t)? {
        Scalar::I64(v) => Ok(v != 0),
        Scalar::U64(v) => Ok(v != 0),
        Scalar::F64(v) => Ok(v != 0.0),
        Scalar::Bool(b) => Ok(b != 0),
    }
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
            let s = read_bstr_string(ctx, p as u32).ok_or(E_INVALIDARG)?;
            if want_bool {
                parse_bstr_bool(&s)
                    .map(|b| Scalar::Bool(if b { VARIANT_TRUE } else { VARIANT_FALSE }))
            } else {
                parse_bstr_number(&s)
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
// provenance: wine-informed dlls/oleaut32/variant.c VariantChangeTypeEx, VARIANT_CoerceArray, VARIANT_Coerce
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
            let Some(data) = rd32(ctx, psa.wrapping_add(12)) else {
                return E_INVALIDARG;
            };
            let Some(count) = rd32(ctx, psa.wrapping_add(16)) else {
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
                .try_alloc(&mut ctx.memory, 4)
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
                .try_alloc(&mut ctx.memory, 4)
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
        if orig_src_vt & VT_BYREF == 0 {
            return ordinal10(ctx, pvargDest, pvargSrc);
        }
        // Source was VT_BYREF of same type: make a full owned copy into a separate temporary
        // first (VariantCopyInd) so a VT_BYREF pointing into pvargDest's own BSTR/interface
        // slot isn't freed before it is copied.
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

    // Log once when a non-English LCID is passed to a string-formatting or string-parsing coercion.
    if is_non_english_lcid(lcid) && (src_vt == VT_BSTR || vt == VT_BSTR) {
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
        VT_CY | VT_DATE | VT_DECIMAL | VT_DISPATCH | VT_UNKNOWN => {
            crate::faked::faked!(
                kind: "refused",
                "oleaut32",
                "VariantChangeTypeEx: coercion to VT_CY/VT_DATE/VT_DECIMAL/VT_DISPATCH/VT_UNKNOWN not implemented"
            );
            return DISP_E_TYPEMISMATCH;
        }
        _ => return DISP_E_TYPEMISMATCH,
    };

    commit_dest(ctx, pvargDest, make_var(vt, payload), |_| {})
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
    VariantChangeTypeEx(ctx, pvargDest, pvargSrc, lcid, wFlags, vt)
}
