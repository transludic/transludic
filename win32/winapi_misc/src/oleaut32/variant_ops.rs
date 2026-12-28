// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// VariantCopyInd and VarBstrCmp follow Wine's dlls/oleaut32/variant.c and vartype.c; the rest
// is this project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/oleaut32/variant.c:
//   Copyright 1998 Jean-Claude Cote
//   Copyright 2003 Jon Griffiths
//   Copyright 2005 Daniel Remenak
//   Copyright 2006 Google (Benjamin Arai)
// Wine 12.0-rc1 dlls/oleaut32/vartype.c:
//   Copyright 2003 Jon Griffiths
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! Variant operations: `VariantCopyInd`, `VarBstrFromBool`, `VarBstrCat`, `VarBstrCmp`,
//! `VarCat`, and `VarCmp`.
// provenance-default: wine-informed dlls/oleaut32/variant.c, dlls/oleaut32/vartype.c

#![allow(non_snake_case)]

use runtime::Context;

use super::date::udate_from_date;
use super::safearray::SafeArrayCopy;
use super::variant::VariantChangeTypeEx;
use super::{
    alloc_bstr_str, ordinal6, ordinal9, ordinal10, ordinal149, ordinal150, read_bstr_cstr,
};

const S_OK: u32 = 0;
const E_NOTIMPL: u32 = 0x8000_4001;
const E_OUTOFMEMORY: u32 = 0x8007_000e;
const E_INVALIDARG: u32 = 0x8007_0057;
const DISP_E_TYPEMISMATCH: u32 = 0x8002_0005;
const DISP_E_BADVARTYPE: u32 = 0x8002_0008;
const DISP_E_OVERFLOW: u32 = 0x8002_000a;

const VARCMP_LT: u32 = 0;
const VARCMP_EQ: u32 = 1;
const VARCMP_GT: u32 = 2;
const VARCMP_NULL: u32 = 3;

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
const VT_VOID: u16 = 24;
const VT_RECORD: u16 = 36;
const VT_VECTOR: u16 = 0x1000;
const VT_ARRAY: u16 = 0x2000;
const VT_BYREF: u16 = 0x4000;
const VT_RESERVED: u16 = 0x8000;
const VT_TYPEMASK: u16 = 0x0fff;

const VARIANT_ALPHABOOL: u16 = 0x0002;
const VARIANT_LOCALBOOL: u16 = 0x0010;
const VAR_BOOLONOFF: u32 = 0x0400;
const VAR_BOOLYESNO: u32 = 0x0800;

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

fn scalar_byref_size(base_vt: u16) -> usize {
    match base_vt {
        VT_I1 | VT_UI1 => 1,
        VT_I2 | VT_UI2 | VT_BOOL => 2,
        VT_I4 | VT_UI4 | VT_R4 | VT_ERROR | VT_INT | VT_UINT => 4,
        VT_R8 | VT_CY | VT_DATE | VT_I8 | VT_UI8 => 8,
        _ => 0,
    }
}

/// VariantCopyInd (ordinal 11): copies `pvargSrc` into `pvargDest`, dereferencing one level of
/// `VT_BYREF` (or `VT_VARIANT|VT_BYREF` to a non-variant-byref target). Supports in-place
/// dereferencing when `pvargDest == pvargSrc`.
// provenance: wine-port dlls/oleaut32/variant.c VariantCopyInd (LGPL-2.1-or-later)
// Wine: dlls/oleaut32/variant.c VariantCopyInd, oleaut32.spec 11 VariantCopyInd
#[win32_derive::dllexport]
pub fn VariantCopyInd(ctx: &mut Context, pvargDest: u32, pvargSrc: u32) -> u32 {
    if pvargDest == 0 || pvargSrc == 0 {
        return E_INVALIDARG;
    }
    let Some(src_raw) = rd_var(ctx, pvargSrc) else {
        crate::guest::bad_pointer("VariantCopyInd", pvargSrc);
        return E_INVALIDARG;
    };
    let src_vt = var_u16(&src_raw, 0);
    if src_vt & VT_BYREF == 0 {
        return ordinal10(ctx, pvargDest, pvargSrc);
    }

    let base = src_vt & VT_TYPEMASK;
    let no_bad_flags = (src_vt & (VT_VECTOR | VT_RESERVED)) == 0;
    let valid_base = base > VT_NULL && base != 15 && base < VT_VOID;
    let valid_byref = no_bad_flags
        && ((src_vt & VT_ARRAY != 0 && (valid_base || base == VT_RECORD))
            || src_vt == (VT_RECORD | VT_BYREF)
            || valid_base);
    if !valid_byref {
        return E_INVALIDARG;
    }

    let byref_ptr = var_u32(&src_raw, 8);
    // Validate nested VT_VARIANT|VT_BYREF before clearing pvargDest so in-place self-referential
    // variants (pvargDest == pvargSrc == byref_ptr) are rejected without corrupting the source.
    if src_vt == (VT_VARIANT | VT_BYREF) {
        let Some(inner_vt) = rd16(ctx, byref_ptr) else {
            crate::guest::bad_pointer("VariantCopyInd", byref_ptr);
            return E_INVALIDARG;
        };
        if inner_vt == (VT_VARIANT | VT_BYREF) {
            return E_INVALIDARG;
        }
        return VariantCopyInd(ctx, pvargDest, byref_ptr);
    }

    if pvargSrc == pvargDest {
        if !crate::guest::write_user(&mut ctx.memory, pvargDest, &VT_EMPTY.to_le_bytes()) {
            crate::guest::bad_pointer("VariantCopyInd", pvargDest);
            return E_INVALIDARG;
        }
    } else {
        let hr = ordinal9(ctx, pvargDest);
        if (hr as i32) < 0 {
            return hr;
        }
    }

    if src_vt & VT_ARRAY != 0 {
        let Some(psa) = rd32(ctx, byref_ptr) else {
            crate::guest::bad_pointer("VariantCopyInd", byref_ptr);
            return E_INVALIDARG;
        };
        let hr = SafeArrayCopy(ctx, psa, pvargDest.wrapping_add(8));
        if (hr as i32) >= 0 {
            let out_vt = src_vt & !VT_BYREF;
            crate::guest::write_user(&mut ctx.memory, pvargDest, &out_vt.to_le_bytes());
        }
        return hr;
    }
    if src_vt == (VT_BSTR | VT_BYREF) {
        let Some(bstr) = rd32(ctx, byref_ptr) else {
            crate::guest::bad_pointer("VariantCopyInd", byref_ptr);
            return E_INVALIDARG;
        };
        let n = ordinal149(ctx, bstr);
        let copy = ordinal150(ctx, bstr, n);
        crate::guest::write_ptr(ctx, pvargDest.wrapping_add(8), copy.into());
        crate::guest::write_user(&mut ctx.memory, pvargDest, &VT_BSTR.to_le_bytes());
        return if copy == 0 { E_OUTOFMEMORY } else { S_OK };
    }
    if src_vt == (VT_RECORD | VT_BYREF) {
        crate::faked::faked!(
            kind: "refused",
            "oleaut32",
            "VariantCopyInd: VT_RECORD|VT_BYREF not copied (no IRecordInfo::GetSize/RecordCopy)"
        );
        return E_NOTIMPL;
    }
    if src_vt == (VT_DISPATCH | VT_BYREF) || src_vt == (VT_UNKNOWN | VT_BYREF) {
        let Some(unk) = rd32(ctx, byref_ptr) else {
            crate::guest::bad_pointer("VariantCopyInd", byref_ptr);
            return E_INVALIDARG;
        };
        if unk != 0 {
            crate::ole32::guest_method(ctx, unk, 1, &[]);
        }
        crate::guest::write_ptr(ctx, pvargDest.wrapping_add(8), unk.into());
        crate::guest::write_user(&mut ctx.memory, pvargDest, &base.to_le_bytes());
        return S_OK;
    }
    if src_vt == (VT_DECIMAL | VT_BYREF) {
        let Some(src_dec) = crate::guest::user_bytes(&ctx.memory, byref_ptr.wrapping_add(2), 14)
            .map(<[u8]>::to_vec)
        else {
            crate::guest::bad_pointer("VariantCopyInd", byref_ptr);
            return E_INVALIDARG;
        };
        crate::guest::write_user(&mut ctx.memory, pvargDest.wrapping_add(2), &src_dec);
        crate::guest::write_user(&mut ctx.memory, pvargDest, &VT_DECIMAL.to_le_bytes());
        return S_OK;
    }

    let size = scalar_byref_size(base);
    if size > 0 {
        let Some(val_bytes) =
            crate::guest::user_bytes(&ctx.memory, byref_ptr, size).map(<[u8]>::to_vec)
        else {
            crate::guest::bad_pointer("VariantCopyInd", byref_ptr);
            return E_INVALIDARG;
        };
        crate::guest::write_user(&mut ctx.memory, pvargDest.wrapping_add(8), &val_bytes);
    }
    let out_vt = src_vt & !VT_BYREF;
    crate::guest::write_user(&mut ctx.memory, pvargDest, &out_vt.to_le_bytes());
    S_OK
}

/// Whether a 64-bit program's VARIANT at `at`, or the one it refers to, holds a by-reference
/// pointer above 4 GB: none of ours, and not to be read by its low half.
fn refers_above_4g(ctx: &Context, mut at: u32) -> bool {
    const BY_REF: u16 = 0x4000;
    const BY_REF_VARIANT: u16 = BY_REF | 12;
    if !ctx.cpu.long_mode() {
        return false;
    }
    // VT_VARIANT | VT_BYREF leads to one more VARIANT.
    for _ in 0..2 {
        let Some(raw) = rd_var(ctx, at) else {
            return false;
        };
        let vt = var_u16(&raw, 0);
        if vt & BY_REF == 0 {
            return false;
        }
        let Ok(next) = u32::try_from(var_u64(&raw, 8)) else {
            return true;
        };
        if vt != BY_REF_VARIANT {
            return false;
        }
        at = next;
    }
    false
}

/// VariantCopyInd by ordinal (11).
// Wine: dlls/oleaut32/oleaut32.spec 11 VariantCopyInd
#[win32_derive::dllexport]
pub fn ordinal11(ctx: &mut Context, pvargDest: u32, pvargSrc: u32) -> u32 {
    if refers_above_4g(ctx, pvargSrc) {
        crate::guest::bad_pointer("VariantCopyInd", pvargSrc);
        return E_INVALIDARG;
    }
    // By value it is VariantCopy, of all 24 bytes in a 64-bit program.
    let by_value = rd_var(ctx, pvargSrc).is_some_and(|raw| var_u16(&raw, 0) & 0x4000 == 0);
    if ctx.cpu.long_mode() && by_value {
        return ordinal10(ctx, pvargDest, pvargSrc);
    }
    VariantCopyInd(ctx, pvargDest, pvargSrc)
}

/// VarBstrFromBool (ordinal 116): converts a `VARIANT_BOOL` to an English `"True"`/`"False"`
/// (or `"On"`/`"Off"`, `"Yes"`/`"No"` with internal flags) BSTR.
// provenance: wine-informed dlls/oleaut32/vartype.c VarBstrFromBool
// Wine: dlls/oleaut32/vartype.c VarBstrFromBool, oleaut32.spec 116 VarBstrFromBool
#[win32_derive::dllexport]
pub fn VarBstrFromBool(
    ctx: &mut Context,
    boolIn: u16,
    lcid: u32,
    dwFlags: u32,
    pbstrOut: u32,
) -> u32 {
    if pbstrOut == 0 {
        return E_INVALIDARG;
    }
    if (dwFlags & u32::from(VARIANT_LOCALBOOL)) != 0 && super::variant::is_non_english_lcid(lcid) {
        crate::faked::faked!(
            kind: "flag",
            "oleaut32",
            "VarBstrFromBool: VAR_LOCALBOOL with non-English LCID returns English True/False"
        );
    }
    let is_true = (boolIn as i16) != 0;
    let text = match dwFlags & (u32::from(VARIANT_LOCALBOOL) | VAR_BOOLONOFF | VAR_BOOLYESNO) {
        VAR_BOOLONOFF => {
            if is_true {
                "On"
            } else {
                "Off"
            }
        }
        VAR_BOOLYESNO => {
            if is_true {
                "Yes"
            } else {
                "No"
            }
        }
        _ => {
            if is_true {
                "True"
            } else {
                "False"
            }
        }
    };
    let bstr = alloc_bstr_str(ctx, text);
    if bstr == 0 {
        return E_OUTOFMEMORY;
    }
    if !crate::guest::write_ptr(ctx, pbstrOut, bstr.into()) {
        ordinal6(ctx, bstr);
        crate::guest::bad_pointer("VarBstrFromBool", pbstrOut);
        return E_INVALIDARG;
    }
    S_OK
}

/// VarBstrFromBool by ordinal (116).
// Wine: dlls/oleaut32/oleaut32.spec 116 VarBstrFromBool
#[win32_derive::dllexport]
pub fn ordinal116(ctx: &mut Context, boolIn: u16, lcid: u32, dwFlags: u32, pbstrOut: u32) -> u32 {
    VarBstrFromBool(ctx, boolIn, lcid, dwFlags, pbstrOut)
}

/// VarBstrCat (ordinal 313): concatenates two BSTRs byte-for-byte into a newly allocated BSTR.
// provenance: wine-port dlls/oleaut32/vartype.c VarBstrCat (LGPL-2.1-or-later)
// Wine: dlls/oleaut32/vartype.c VarBstrCat, oleaut32.spec 313 VarBstrCat
#[win32_derive::dllexport]
pub fn VarBstrCat(ctx: &mut Context, pbstrLeft: u32, pbstrRight: u32, pbstrOut: u32) -> u32 {
    if pbstrOut == 0 {
        return E_INVALIDARG;
    }
    let len_left = if pbstrLeft != 0 {
        ordinal149(ctx, pbstrLeft)
    } else {
        0
    };
    let len_right = if pbstrRight != 0 {
        ordinal149(ctx, pbstrRight)
    } else {
        0
    };
    let Some(total) = len_left.checked_add(len_right) else {
        return E_OUTOFMEMORY;
    };
    let out = ordinal150(ctx, 0, total);
    if out == 0 {
        return E_OUTOFMEMORY;
    }
    if len_left > 0 && !crate::guest::copy(&mut ctx.memory, out, pbstrLeft, len_left as usize) {
        ordinal6(ctx, out);
        return E_INVALIDARG;
    }
    if len_right > 0
        && !crate::guest::copy(
            &mut ctx.memory,
            out.wrapping_add(len_left),
            pbstrRight,
            len_right as usize,
        )
    {
        ordinal6(ctx, out);
        return E_INVALIDARG;
    }
    if !crate::guest::write_ptr(ctx, pbstrOut, out.into()) {
        ordinal6(ctx, out);
        crate::guest::bad_pointer("VarBstrCat", pbstrOut);
        return E_INVALIDARG;
    }
    S_OK
}

/// VarBstrCat by ordinal (313).
// Wine: dlls/oleaut32/oleaut32.spec 313 VarBstrCat
#[win32_derive::dllexport]
pub fn ordinal313(ctx: &mut Context, pbstrLeft: u32, pbstrRight: u32, pbstrOut: u32) -> u32 {
    VarBstrCat(ctx, pbstrLeft, pbstrRight, pbstrOut)
}

/// VarBstrCmp (ordinal 314): compares two BSTRs using raw byte order when `lcid == 0`, or
/// `kernel32::CompareStringW` otherwise. Returns `VARCMP_LT`, `VARCMP_EQ`, or `VARCMP_GT`.
// provenance: wine-port dlls/oleaut32/vartype.c VarBstrCmp (LGPL-2.1-or-later)
// Wine: dlls/oleaut32/vartype.c VarBstrCmp, oleaut32.spec 314 VarBstrCmp
#[win32_derive::dllexport]
pub fn VarBstrCmp(
    ctx: &mut Context,
    pbstrLeft: u32,
    pbstrRight: u32,
    lcid: u32,
    dwFlags: u32,
) -> u32 {
    let left_empty = pbstrLeft == 0 || rd16(ctx, pbstrLeft).unwrap_or(0) == 0;
    let right_empty = pbstrRight == 0 || rd16(ctx, pbstrRight).unwrap_or(0) == 0;
    if left_empty {
        if !right_empty {
            return VARCMP_LT;
        }
    } else if right_empty {
        return VARCMP_GT;
    }

    if lcid == 0 {
        let len_l = ordinal149(ctx, pbstrLeft);
        let len_r = ordinal149(ctx, pbstrRight);
        let common = len_l.min(len_r) as usize;
        if common > 0 {
            let lb = crate::guest::user_bytes(&ctx.memory, pbstrLeft, common).unwrap_or(&[]);
            let rb = crate::guest::user_bytes(&ctx.memory, pbstrRight, common).unwrap_or(&[]);
            match lb.cmp(rb) {
                std::cmp::Ordering::Less => return VARCMP_LT,
                std::cmp::Ordering::Greater => return VARCMP_GT,
                std::cmp::Ordering::Equal => {}
            }
        }
        return match len_l.cmp(&len_r) {
            std::cmp::Ordering::Less => VARCMP_LT,
            std::cmp::Ordering::Equal => VARCMP_EQ,
            std::cmp::Ordering::Greater => VARCMP_GT,
        };
    }

    let len_l = ordinal149(ctx, pbstrLeft) >> 1;
    let len_r = ordinal149(ctx, pbstrRight) >> 1;
    if len_l == 0 || len_r == 0 {
        return match len_l.cmp(&len_r) {
            std::cmp::Ordering::Less => VARCMP_LT,
            std::cmp::Ordering::Equal => VARCMP_EQ,
            std::cmp::Ordering::Greater => VARCMP_GT,
        };
    }
    let cmp = crate::kernel32::CompareStringW(
        ctx,
        lcid,
        dwFlags,
        crate::Ptr::new(pbstrLeft),
        len_l as i32,
        crate::Ptr::new(pbstrRight),
        len_r as i32,
    );
    match cmp {
        1 => VARCMP_LT,
        2 => VARCMP_EQ,
        3 => VARCMP_GT,
        _ => E_INVALIDARG,
    }
}

/// VarBstrCmp by ordinal (314).
// Wine: dlls/oleaut32/oleaut32.spec 314 VarBstrCmp
#[win32_derive::dllexport]
pub fn ordinal314(
    ctx: &mut Context,
    pbstrLeft: u32,
    pbstrRight: u32,
    lcid: u32,
    dwFlags: u32,
) -> u32 {
    VarBstrCmp(ctx, pbstrLeft, pbstrRight, lcid, dwFlags)
}

fn format_date_us(date_val: f64) -> Option<String> {
    let ud = udate_from_date(date_val).ok()?;
    let st = ud.st;
    let has_time = st.hour != 0 || st.minute != 0 || st.second != 0;
    let date_part = format!("{}/{}/{}", st.month, st.day, st.year);
    let h12 = match st.hour % 12 {
        0 => 12,
        h => h,
    };
    let ampm = if st.hour < 12 { "AM" } else { "PM" };
    let time_part = format!("{h12}:{:02}:{:02} {ampm}", st.minute, st.second);
    if date_val.abs() < 1.0 {
        Some(time_part)
    } else if !has_time {
        Some(date_part)
    } else {
        Some(format!("{date_part} {time_part}"))
    }
}

fn format_cy(cy: i64) -> String {
    let neg = cy < 0;
    let mag = cy.unsigned_abs();
    let int_part = mag.wrapping_div(10_000);
    let frac = mag.wrapping_rem(10_000);
    let sign = if neg && mag != 0 { "-" } else { "" };
    if frac == 0 {
        format!("{sign}{int_part}")
    } else {
        let mut s = format!("{frac:04}");
        while s.ends_with('0') {
            s.pop();
        }
        format!("{sign}{int_part}.{s}")
    }
}

#[derive(Clone, Copy, Debug)]
struct Dec {
    neg: bool,
    scale: u8,
    mag: u128,
}

const POW10: [u128; 29] = [
    1,
    10,
    100,
    1_000,
    10_000,
    100_000,
    1_000_000,
    10_000_000,
    100_000_000,
    1_000_000_000,
    10_000_000_000,
    100_000_000_000,
    1_000_000_000_000,
    10_000_000_000_000,
    100_000_000_000_000,
    1_000_000_000_000_000,
    10_000_000_000_000_000,
    100_000_000_000_000_000,
    1_000_000_000_000_000_000,
    10_000_000_000_000_000_000,
    100_000_000_000_000_000_000,
    1_000_000_000_000_000_000_000,
    10_000_000_000_000_000_000_000,
    100_000_000_000_000_000_000_000,
    1_000_000_000_000_000_000_000_000,
    10_000_000_000_000_000_000_000_000,
    100_000_000_000_000_000_000_000_000,
    1_000_000_000_000_000_000_000_000_000,
    10_000_000_000_000_000_000_000_000_000,
];

fn dec_from_var_bytes(raw: &[u8; 16]) -> Result<Dec, u32> {
    let scale = raw[2];
    let sign = raw[3];
    if scale > 28 || (sign & !0x80) != 0 {
        return Err(E_INVALIDARG);
    }
    let hi = u128::from(var_u32(raw, 4));
    let lo = u128::from(var_u64(raw, 8));
    let mag = (hi << 64) | lo;
    Ok(Dec {
        neg: (sign & 0x80) != 0 && mag != 0,
        scale,
        mag,
    })
}

fn dec_to_f64(d: Dec) -> f64 {
    let div = POW10.get(usize::from(d.scale)).copied().unwrap_or(1) as f64;
    let val = (d.mag as f64) / div;
    if d.neg { -val } else { val }
}

fn dec_from_f64(f: f64) -> Result<Dec, u32> {
    const DEC_MAX_F64: f64 = 7.922_816_251_426_433_759_354_395_033_5e28;
    const DEC_MAX_U128: u128 = (1u128 << 96) - 1;
    if !f.is_finite() || f.abs() > DEC_MAX_F64 {
        return Err(DISP_E_OVERFLOW);
    }
    if f == 0.0 {
        return Ok(Dec {
            neg: false,
            scale: 0,
            mag: 0,
        });
    }
    let neg = f < 0.0;
    let abs = f.abs();
    // Exact integer fast path for values fitting in 96 bits.
    if abs.fract() == 0.0 && abs <= (DEC_MAX_U128 as f64) {
        let mag = abs as u128;
        if mag <= DEC_MAX_U128 {
            return Ok(Dec { neg, scale: 0, mag });
        }
    }
    // Parse scientific formatting with 15 significant digits.
    let formatted = format!("{abs:.14e}");
    let (mantissa, exp_str) = formatted.split_once('e').ok_or(DISP_E_OVERFLOW)?;
    let exp: i32 = exp_str.parse().map_err(|_| DISP_E_OVERFLOW)?;
    let digits: String = mantissa.chars().filter(|&c| c != '.').collect();
    let trimmed = digits.trim_end_matches('0');
    let frac_digits = trimmed.len().saturating_sub(1) as i32;
    let mut mag: u128 = trimmed.parse().map_err(|_| DISP_E_OVERFLOW)?;
    let mut scale_i = frac_digits.wrapping_sub(exp);
    while scale_i < 0 {
        mag = mag.checked_mul(10).ok_or(DISP_E_OVERFLOW)?;
        scale_i = scale_i.wrapping_add(1);
    }
    while scale_i > 28 {
        mag = mag.wrapping_div(10);
        scale_i = scale_i.wrapping_sub(1);
    }
    if mag > DEC_MAX_U128 {
        return Err(DISP_E_OVERFLOW);
    }
    Ok(Dec {
        neg: neg && mag != 0,
        scale: scale_i as u8,
        mag,
    })
}

fn cmp_dec(a: Dec, b: Dec) -> u32 {
    if a.mag == 0 && b.mag == 0 {
        return VARCMP_EQ;
    }
    if a.neg != b.neg {
        return if a.neg { VARCMP_LT } else { VARCMP_GT };
    }
    let div_a = POW10.get(usize::from(a.scale)).copied().unwrap_or(1);
    let div_b = POW10.get(usize::from(b.scale)).copied().unwrap_or(1);
    let int_a = a.mag.checked_div(div_a).unwrap_or(0);
    let int_b = b.mag.checked_div(div_b).unwrap_or(0);
    let ord = match int_a.cmp(&int_b) {
        std::cmp::Ordering::Equal => {
            let max_scale = a.scale.max(b.scale);
            let rem_a = a.mag.checked_rem(div_a).unwrap_or(0).wrapping_mul(
                POW10
                    .get(usize::from(max_scale.saturating_sub(a.scale)))
                    .copied()
                    .unwrap_or(1),
            );
            let rem_b = b.mag.checked_rem(div_b).unwrap_or(0).wrapping_mul(
                POW10
                    .get(usize::from(max_scale.saturating_sub(b.scale)))
                    .copied()
                    .unwrap_or(1),
            );
            rem_a.cmp(&rem_b)
        }
        other => other,
    };
    let signed_ord = if a.neg { ord.reverse() } else { ord };
    match signed_ord {
        std::cmp::Ordering::Less => VARCMP_LT,
        std::cmp::Ordering::Equal => VARCMP_EQ,
        std::cmp::Ordering::Greater => VARCMP_GT,
    }
}

fn format_dec(d: Dec) -> String {
    let div = POW10.get(usize::from(d.scale)).copied().unwrap_or(1);
    let int_part = d.mag.checked_div(div).unwrap_or(0);
    let frac = d.mag.checked_rem(div).unwrap_or(0);
    let sign = if d.neg && d.mag != 0 { "-" } else { "" };
    if d.scale == 0 || frac == 0 {
        format!("{sign}{int_part}")
    } else {
        let mut s = format!("{frac:0width$}", width = usize::from(d.scale));
        while s.ends_with('0') {
            s.pop();
        }
        format!("{sign}{int_part}.{s}")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CatClass {
    Null,
    Dispatch,
    Scalar,
    Error,
    Variant,
    OtherLow,
    OtherHigh,
}

fn classify_cat_vt(vt: u16) -> CatClass {
    match vt {
        VT_NULL => CatClass::Null,
        VT_DISPATCH => CatClass::Dispatch,
        VT_ERROR => CatClass::Error,
        VT_VARIANT => CatClass::Variant,
        VT_EMPTY | VT_I2 | VT_I4 | VT_R4 | VT_R8 | VT_CY | VT_DATE | VT_BSTR | VT_BOOL
        | VT_DECIMAL | VT_I1 | VT_UI1 | VT_UI2 | VT_UI4 | VT_I8 | VT_UI8 | VT_INT | VT_UINT => {
            CatClass::Scalar
        }
        v if v < VT_VOID => CatClass::OtherLow,
        _ => CatClass::OtherHigh,
    }
}

fn validate_cat_pair(left: CatClass, right: CatClass) -> Result<(), u32> {
    let supported = |c| matches!(c, CatClass::Null | CatClass::Dispatch | CatClass::Scalar);
    if supported(left) && supported(right) {
        return Ok(());
    }
    let hr = match (left, right) {
        (CatClass::Error | CatClass::Variant, _) => DISP_E_TYPEMISMATCH,
        (_, CatClass::Error) if left != CatClass::OtherHigh => DISP_E_TYPEMISMATCH,
        (CatClass::Null | CatClass::Scalar, CatClass::Variant) => DISP_E_TYPEMISMATCH,
        _ => DISP_E_BADVARTYPE,
    };
    Err(hr)
}

/// Convert a variant operand to a BSTR for `VarCat` or `VarCmp`. Returns `(bstr, should_free)`.
fn var_to_bstr(
    ctx: &mut Context,
    raw: &[u8; 16],
    lcid: u32,
    flags: u16,
    allow_typemismatch_null: bool,
) -> Result<(u32, bool), u32> {
    let vt = var_u16(raw, 0) & VT_TYPEMASK;
    if vt == VT_BSTR {
        return Ok((var_u32(raw, 8), false));
    }
    if vt == VT_NULL {
        return if allow_typemismatch_null {
            Ok((0, false))
        } else {
            Err(DISP_E_TYPEMISMATCH)
        };
    }
    if vt == VT_DATE {
        if super::variant::is_non_english_lcid(lcid) {
            crate::faked::faked!(
                kind: "flag",
                "oleaut32",
                "VarCat/VarCmp: VT_DATE formatted as en-US regardless of non-English LCID"
            );
        }
        let d = f64::from_bits(var_u64(raw, 8));
        let Some(s) = format_date_us(d) else {
            return Err(E_INVALIDARG);
        };
        let b = alloc_bstr_str(ctx, &s);
        return if b == 0 {
            Err(E_OUTOFMEMORY)
        } else {
            Ok((b, true))
        };
    }
    if vt == VT_CY {
        let s = format_cy(var_u64(raw, 8) as i64);
        let b = alloc_bstr_str(ctx, &s);
        return if b == 0 {
            Err(E_OUTOFMEMORY)
        } else {
            Ok((b, true))
        };
    }
    if vt == VT_DECIMAL {
        let d = dec_from_var_bytes(raw)?;
        let s = format_dec(d);
        let b = alloc_bstr_str(ctx, &s);
        return if b == 0 {
            Err(E_OUTOFMEMORY)
        } else {
            Ok((b, true))
        };
    }
    if vt == VT_DISPATCH {
        crate::faked::faked!(
            kind: "refused",
            "oleaut32",
            "VarCat/VarCmp: IDispatch default property fetch not implemented"
        );
        return Err(DISP_E_TYPEMISMATCH);
    }

    // Two VARIANTs: 16 bytes each, in a 64-bit program 24, which VariantCopy writes whole.
    let variant: u32 = if ctx.cpu.long_mode() { 24 } else { 16 };
    let Some(tmp) = crate::kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, variant.saturating_mul(2))
    else {
        return Err(E_OUTOFMEMORY);
    };
    let tmp_src = tmp;
    let tmp_dst = tmp.wrapping_add(variant);
    let mut clean_src = *raw;
    let [v0, v1] = vt.to_le_bytes();
    clean_src[0] = v0;
    clean_src[1] = v1;
    crate::guest::fill(&mut ctx.memory, tmp, variant.saturating_mul(2) as usize, 0);
    crate::guest::write_user(&mut ctx.memory, tmp_src, &clean_src);

    let hr = VariantChangeTypeEx(ctx, tmp_dst, tmp_src, lcid, flags, VT_BSTR);
    let out_bstr = rd32(ctx, tmp_dst.wrapping_add(8)).unwrap_or(0);
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, tmp);

    if (hr as i32) >= 0 {
        Ok((out_bstr, true))
    } else if allow_typemismatch_null && hr == DISP_E_TYPEMISMATCH {
        Ok((0, false))
    } else {
        Err(hr)
    }
}

/// VarCat (ordinal 318): concatenates two variants into a `VT_BSTR` (or `VT_NULL` when both
/// operands are `VT_NULL`).
// provenance: wine-port dlls/oleaut32/variant.c VarCat (LGPL-2.1-or-later)
// Wine: dlls/oleaut32/variant.c VarCat, oleaut32.spec 318 VarCat
#[win32_derive::dllexport]
pub fn VarCat(ctx: &mut Context, left: u32, right: u32, out: u32) -> u32 {
    if left == 0 || right == 0 || out == 0 {
        return E_INVALIDARG;
    }
    let (Some(lraw), Some(rraw)) = (rd_var(ctx, left), rd_var(ctx, right)) else {
        return E_INVALIDARG;
    };
    let lclass = classify_cat_vt(var_u16(&lraw, 0));
    let rclass = classify_cat_vt(var_u16(&rraw, 0));

    if lclass == CatClass::Null && rclass == CatClass::Null {
        crate::guest::write_user(&mut ctx.memory, out, &VT_NULL.to_le_bytes());
        return S_OK;
    }

    if let Err(hr) = validate_cat_pair(lclass, rclass) {
        crate::guest::write_user(&mut ctx.memory, out, &VT_EMPTY.to_le_bytes());
        return hr;
    }

    let flags = VARIANT_ALPHABOOL | VARIANT_LOCALBOOL;
    // Wine leaves `out` untouched if operand conversion fails (preserving it when `out` aliases
    // an input variant).
    let (left_bstr, free_left) = match var_to_bstr(ctx, &lraw, 0, flags, true) {
        Ok(v) => v,
        Err(hr) => return hr,
    };
    let (right_bstr, free_right) = match var_to_bstr(ctx, &rraw, 0, flags, true) {
        Ok(v) => v,
        Err(hr) => {
            if free_left {
                ordinal6(ctx, left_bstr);
            }
            return hr;
        }
    };

    let hr = VarBstrCat(ctx, left_bstr, right_bstr, out.wrapping_add(8));
    if free_left {
        ordinal6(ctx, left_bstr);
    }
    if free_right {
        ordinal6(ctx, right_bstr);
    }
    let out_vt = if hr == S_OK { VT_BSTR } else { VT_EMPTY };
    crate::guest::write_user(&mut ctx.memory, out, &out_vt.to_le_bytes());
    hr
}

/// VarCat by ordinal (318).
// Wine: dlls/oleaut32/oleaut32.spec 318 VarCat
#[win32_derive::dllexport]
pub fn ordinal318(ctx: &mut Context, left: u32, right: u32, out: u32) -> u32 {
    VarCat(ctx, left, right, out)
}

fn parse_bstr_f64(ctx: &Context, bstr: u32) -> Result<f64, u32> {
    let s = read_bstr_cstr(ctx, bstr).ok_or(DISP_E_TYPEMISMATCH)?;
    super::numparse_wine::parse_num_f64(&s)
}

fn var_as_f64(ctx: &Context, raw: &[u8; 16]) -> Result<f64, u32> {
    let vt = var_u16(raw, 0) & VT_TYPEMASK;
    let p = var_u64(raw, 8);
    match vt {
        VT_EMPTY => Ok(0.0),
        VT_UI1 => Ok(f64::from(p as u8)),
        VT_I2 => Ok(f64::from(p as u16 as i16)),
        VT_I4 | VT_INT => Ok(f64::from(p as u32 as i32)),
        VT_I8 => Ok((p as i64) as f64),
        VT_R4 => Ok(f64::from(f32::from_bits(p as u32))),
        VT_R8 | VT_DATE => Ok(f64::from_bits(p)),
        VT_CY => Ok(((p as i64) as f64) / 10_000.0),
        VT_BOOL => Ok(if (p as u16 as i16) != 0 { -1.0 } else { 0.0 }),
        VT_DECIMAL => dec_from_var_bytes(raw).map(dec_to_f64),
        VT_BSTR => parse_bstr_f64(ctx, p as u32),
        _ => Err(DISP_E_TYPEMISMATCH),
    }
}

fn var_as_i64(raw: &[u8; 16]) -> Result<i64, u32> {
    let vt = var_u16(raw, 0) & VT_TYPEMASK;
    let p = var_u64(raw, 8);
    match vt {
        VT_EMPTY => Ok(0),
        VT_UI1 => Ok(i64::from(p as u8)),
        VT_I2 => Ok(i64::from(p as u16 as i16)),
        VT_I4 | VT_INT => Ok(i64::from(p as u32 as i32)),
        VT_I8 => Ok(p as i64),
        VT_BOOL => Ok(if (p as u16 as i16) != 0 { -1 } else { 0 }),
        _ => Err(DISP_E_TYPEMISMATCH),
    }
}

fn var_as_cy(raw: &[u8; 16]) -> Result<i64, u32> {
    let vt = var_u16(raw, 0) & VT_TYPEMASK;
    let p = var_u64(raw, 8);
    match vt {
        VT_CY => Ok(p as i64),
        _ => var_as_i64(raw)?.checked_mul(10_000).ok_or(DISP_E_OVERFLOW),
    }
}

fn var_as_dec(ctx: &Context, raw: &[u8; 16]) -> Result<Dec, u32> {
    let vt = var_u16(raw, 0) & VT_TYPEMASK;
    match vt {
        VT_DECIMAL => dec_from_var_bytes(raw),
        VT_CY => {
            let cy = var_u64(raw, 8) as i64;
            Ok(Dec {
                neg: cy < 0,
                scale: 4,
                mag: u128::from(cy.unsigned_abs()),
            })
        }
        VT_EMPTY | VT_UI1 | VT_I2 | VT_I4 | VT_INT | VT_I8 | VT_BOOL => {
            let v = var_as_i64(raw)?;
            Ok(Dec {
                neg: v < 0,
                scale: 0,
                mag: u128::from(v.unsigned_abs()),
            })
        }
        VT_R4 | VT_R8 | VT_DATE | VT_BSTR => dec_from_f64(var_as_f64(ctx, raw)?),
        _ => Err(DISP_E_TYPEMISMATCH),
    }
}

fn cmp_ord<T: PartialOrd>(a: T, b: T) -> u32 {
    if a == b {
        VARCMP_EQ
    } else if a < b {
        VARCMP_LT
    } else {
        VARCMP_GT
    }
}

#[derive(Clone, Copy)]
struct CmpOperand {
    raw: [u8; 16],
    base_vt: u16,
    reserved: bool,
}

impl CmpOperand {
    fn from_guest(ctx: &Context, addr: u32) -> Option<Self> {
        let raw = rd_var(ctx, addr)?;
        let full_vt = var_u16(&raw, 0);
        Some(Self {
            raw,
            base_vt: full_vt & VT_TYPEMASK,
            reserved: (full_vt & VT_RESERVED) != 0,
        })
    }

    fn has_unsupported_flags(&self) -> bool {
        (var_u16(&self.raw, 0) & !VT_TYPEMASK & !VT_RESERVED) != 0
    }
}

fn is_cmp_allowed_base(vt: u16) -> bool {
    matches!(
        vt,
        VT_EMPTY
            | VT_NULL
            | VT_I2
            | VT_I4
            | VT_R4
            | VT_R8
            | VT_CY
            | VT_DATE
            | VT_BSTR
            | VT_ERROR
            | VT_BOOL
            | VT_DECIMAL
            | VT_UI1
            | VT_I8
            | VT_INT
    )
}

enum BstrCmpOutcome {
    Ordered(u32),
    CompareAsNumeric,
    Error(u32),
}

fn bstr_is_empty(ctx: &Context, ptr: u32) -> bool {
    ptr == 0 || rd16(ctx, ptr).unwrap_or(0) == 0
}

fn invert_cmp_order(ord: u32) -> u32 {
    match ord {
        VARCMP_LT => VARCMP_GT,
        VARCMP_GT => VARCMP_LT,
        other => other,
    }
}

/// Compare a `VT_BSTR` operand against a non-`VT_BSTR` operand, returning the ordering from
/// the `bstr_op` perspective (or `CompareAsNumeric` when numeric coercion applies).
// provenance: wine-port dlls/oleaut32/variant.c VarCmp (LGPL-2.1-or-later)
fn cmp_bstr_against_other(
    ctx: &mut Context,
    bstr_op: &CmpOperand,
    other_op: &CmpOperand,
    lcid: u32,
    flags: u32,
) -> BstrCmpOutcome {
    let bstr_ptr = var_u32(&bstr_op.raw, 8);
    if other_op.base_vt == VT_EMPTY {
        return BstrCmpOutcome::Ordered(if bstr_is_empty(ctx, bstr_ptr) {
            VARCMP_EQ
        } else {
            VARCMP_GT
        });
    }
    match (bstr_op.reserved, other_op.reserved) {
        (false, false) => BstrCmpOutcome::Ordered(VARCMP_GT),
        (true, false) => match var_to_bstr(ctx, &other_op.raw, lcid, 0, false) {
            Ok((other_bstr, should_free)) => {
                let ord = VarBstrCmp(ctx, bstr_ptr, other_bstr, lcid, flags);
                if should_free {
                    ordinal6(ctx, other_bstr);
                }
                BstrCmpOutcome::Ordered(ord)
            }
            Err(hr) => BstrCmpOutcome::Error(hr),
        },
        (false, true) => {
            if !bstr_is_empty(ctx, bstr_ptr) && parse_bstr_f64(ctx, bstr_ptr).is_ok() {
                BstrCmpOutcome::CompareAsNumeric
            } else {
                BstrCmpOutcome::Ordered(VARCMP_GT)
            }
        }
        (true, true) => {
            if !bstr_is_empty(ctx, bstr_ptr)
                && let Ok(val) = parse_bstr_f64(ctx, bstr_ptr)
            {
                BstrCmpOutcome::Ordered(if val < 0.0 { VARCMP_LT } else { VARCMP_GT })
            } else {
                BstrCmpOutcome::Ordered(VARCMP_GT)
            }
        }
    }
}

#[derive(Clone, Copy)]
enum NumericDomain {
    Decimal,
    Float32,
    Currency,
    Float64,
    Int64,
}

// provenance: wine-port dlls/oleaut32/variant.c VarCmp (LGPL-2.1-or-later)
fn choose_numeric_domain(l_vt: u16, r_vt: u16) -> NumericDomain {
    let either = |vt| l_vt == vt || r_vt == vt;
    if either(VT_DECIMAL) {
        NumericDomain::Decimal
    } else if either(VT_BSTR) {
        NumericDomain::Float64
    } else if either(VT_R4) {
        NumericDomain::Float32
    } else if either(VT_R8) || either(VT_DATE) {
        NumericDomain::Float64
    } else if either(VT_CY) {
        NumericDomain::Currency
    } else {
        NumericDomain::Int64
    }
}

fn compare_as_f64(ctx: &Context, lraw: &[u8; 16], rraw: &[u8; 16]) -> Result<u32, u32> {
    let lf = var_as_f64(ctx, lraw)?;
    let rf = var_as_f64(ctx, rraw)?;
    Ok(cmp_ord(lf, rf))
}

// provenance: wine-port dlls/oleaut32/variant.c VarCmp (LGPL-2.1-or-later)
fn compare_numeric(
    ctx: &Context,
    lraw: &[u8; 16],
    rraw: &[u8; 16],
    domain: NumericDomain,
) -> Result<u32, u32> {
    match domain {
        NumericDomain::Decimal => match (var_as_dec(ctx, lraw), var_as_dec(ctx, rraw)) {
            (Ok(a), Ok(b)) => Ok(cmp_dec(a, b)),
            (Err(DISP_E_OVERFLOW), _) | (_, Err(DISP_E_OVERFLOW)) => {
                compare_as_f64(ctx, lraw, rraw)
            }
            (Err(hr), _) | (_, Err(hr)) => Err(hr),
        },
        NumericDomain::Float32 => {
            let lf = var_as_f64(ctx, lraw)? as f32;
            let rf = var_as_f64(ctx, rraw)? as f32;
            if lf.is_finite() && rf.is_finite() {
                Ok(cmp_ord(lf, rf))
            } else {
                compare_as_f64(ctx, lraw, rraw)
            }
        }
        NumericDomain::Currency => match (var_as_cy(lraw), var_as_cy(rraw)) {
            (Ok(a), Ok(b)) => Ok(cmp_ord(a, b)),
            (Err(DISP_E_OVERFLOW), _) | (_, Err(DISP_E_OVERFLOW)) => {
                compare_as_f64(ctx, lraw, rraw)
            }
            (Err(hr), _) | (_, Err(hr)) => Err(hr),
        },
        NumericDomain::Float64 => compare_as_f64(ctx, lraw, rraw),
        NumericDomain::Int64 => Ok(cmp_ord(var_as_i64(lraw)?, var_as_i64(rraw)?)),
    }
}

/// VarCmp (ordinal 176): compares two variants according to OLE Automation coercion rules,
/// returning `VARCMP_LT` (0), `VARCMP_EQ` (1), `VARCMP_GT` (2), `VARCMP_NULL` (3), or an error
/// HRESULT (`DISP_E_BADVARTYPE` / `DISP_E_TYPEMISMATCH`).
// provenance: wine-port dlls/oleaut32/variant.c VarCmp (LGPL-2.1-or-later)
// Wine: dlls/oleaut32/variant.c VarCmp, oleaut32.spec 176 VarCmp
#[win32_derive::dllexport]
pub fn VarCmp(ctx: &mut Context, left: u32, right: u32, lcid: u32, flags: u32) -> u32 {
    if left == 0 || right == 0 {
        return E_INVALIDARG;
    }
    let (Some(lhs), Some(rhs)) = (
        CmpOperand::from_guest(ctx, left),
        CmpOperand::from_guest(ctx, right),
    ) else {
        return E_INVALIDARG;
    };

    if lhs.has_unsupported_flags()
        || rhs.has_unsupported_flags()
        || lhs.base_vt > VT_INT
        || rhs.base_vt > VT_I8
    {
        return DISP_E_BADVARTYPE;
    }
    if !is_cmp_allowed_base(lhs.base_vt) || !is_cmp_allowed_base(rhs.base_vt) {
        return DISP_E_TYPEMISMATCH;
    }

    match (lhs.base_vt, rhs.base_vt) {
        (VT_ERROR, VT_ERROR) => return VARCMP_EQ,
        (VT_ERROR, _) | (_, VT_ERROR) => return DISP_E_TYPEMISMATCH,
        (VT_NULL, _) | (_, VT_NULL) => return VARCMP_NULL,
        (VT_BSTR, VT_BSTR) => {
            return VarBstrCmp(ctx, var_u32(&lhs.raw, 8), var_u32(&rhs.raw, 8), lcid, flags);
        }
        (VT_BSTR, _) => match cmp_bstr_against_other(ctx, &lhs, &rhs, lcid, flags) {
            BstrCmpOutcome::Ordered(ord) => return ord,
            BstrCmpOutcome::Error(hr) => return hr,
            BstrCmpOutcome::CompareAsNumeric => {}
        },
        (_, VT_BSTR) => match cmp_bstr_against_other(ctx, &rhs, &lhs, lcid, flags) {
            BstrCmpOutcome::Ordered(ord) => return invert_cmp_order(ord),
            BstrCmpOutcome::Error(hr) => return hr,
            BstrCmpOutcome::CompareAsNumeric => {}
        },
        _ => {}
    }

    let domain = choose_numeric_domain(lhs.base_vt, rhs.base_vt);
    match compare_numeric(ctx, &lhs.raw, &rhs.raw, domain) {
        Ok(ord) => ord,
        Err(hr) => hr,
    }
}

/// VarCmp by ordinal (176).
// Wine: dlls/oleaut32/oleaut32.spec 176 VarCmp
#[win32_derive::dllexport]
pub fn ordinal176(ctx: &mut Context, left: u32, right: u32, lcid: u32, flags: u32) -> u32 {
    VarCmp(ctx, left, right, lcid, flags)
}
