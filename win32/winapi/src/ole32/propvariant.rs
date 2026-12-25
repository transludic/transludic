//! PROPVARIANT helpers: `PropVariantClear`, `PropVariantCopy`, and `FreePropVariantArray`.
// provenance-default: wine-informed (dlls/combase/combase.c PropVariantClear, PropVariantCopy, FreePropVariantArray; own structure)

#![allow(non_snake_case)]

use runtime::Context;

use super::{CoTaskMemAlloc, CoTaskMemFree, guest_method};

const S_OK: u32 = 0;
const E_NOTIMPL: u32 = 0x8000_4001;
const E_OUTOFMEMORY: u32 = 0x8007_000e;
const E_INVALIDARG: u32 = 0x8007_0057;
const DISP_E_BADVARTYPE: u32 = 0x8002_0008;
const STG_E_INVALIDPARAMETER: u32 = 0x8003_0057;

const VT_BSTR: u16 = 8;
const VT_DISPATCH: u16 = 9;
const VT_VARIANT: u16 = 12;
const VT_UNKNOWN: u16 = 13;
const VT_LPSTR: u16 = 30;
const VT_LPWSTR: u16 = 31;
const VT_FILETIME: u16 = 64;
const VT_BLOB: u16 = 65;
const VT_STREAM: u16 = 66;
const VT_STORAGE: u16 = 67;
const VT_STREAMED_OBJECT: u16 = 68;
const VT_STORED_OBJECT: u16 = 69;
const VT_BLOB_OBJECT: u16 = 70;
const VT_CF: u16 = 71;
const VT_CLSID: u16 = 72;
const VT_VECTOR: u16 = 0x1000;
const VT_ARRAY: u16 = 0x2000;

/// Whether `vt` is accepted by Wine's `propvar_validatetype`.
// Wine: dlls/combase/combase.c propvar_validatetype
fn valid_propvar_type(vt: u16) -> bool {
    let extra = vt & 0xf000;
    let base = vt & 0x0fff;
    match extra {
        0 => matches!(base, 0..=11 | 13..=14 | 16..=23 | 30 | 31 | 64..=72),
        VT_VECTOR => matches!(base, 2..=8 | 10..=12 | 16..=21 | 30 | 31 | 64 | 71 | 72),
        VT_ARRAY => matches!(base, 2..=14 | 16..=19 | 22 | 23),
        _ => false,
    }
}

fn rd32(ctx: &Context, at: u32) -> Option<u32> {
    crate::guest::user_bytes(&ctx.memory, at, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes)
}

fn free_bstr(ctx: &mut Context, bstr: u32) {
    if bstr != 0 {
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, bstr.wrapping_sub(4));
    }
}

/// Allocates a BSTR on the process heap by copying UTF-16 units from `src` up to the first NUL,
/// matching `SysAllocString` (and Wine's `PropVariantCopy` for `VT_BSTR`, which truncates at an
/// embedded NUL as tested by `ole32/tests/propvariant.c`).
fn dup_bstr_nul(ctx: &mut Context, src: u32) -> Option<u32> {
    if src == 0 {
        return Some(0);
    }
    let mut chars: u32 = 0;
    loop {
        let at = chars.checked_mul(2).and_then(|o| src.checked_add(o))?;
        match crate::guest::bytes(&ctx.memory, at, 2) {
            Some([0, 0]) => break,
            Some(_) => chars = chars.saturating_add(1),
            None => return None,
        }
    }
    let byte_len = chars.checked_mul(2)?;
    let total = byte_len.checked_add(7)?;
    let p = crate::kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, total)?;
    let body = p.wrapping_add(4);
    let ok = crate::guest::write_bytes(&mut ctx.memory, p, &byte_len.to_le_bytes())
        && crate::guest::copy(&mut ctx.memory, body, src, byte_len as usize)
        && crate::guest::fill(&mut ctx.memory, body.wrapping_add(byte_len), 3, 0);
    if !ok {
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, p);
        return None;
    }
    Some(body)
}

fn dup_cstr(ctx: &mut Context, src: u32) -> Option<u32> {
    if src == 0 {
        return Some(0);
    }
    let mut len: u32 = 0;
    loop {
        let at = src.checked_add(len)?;
        match crate::guest::bytes(&ctx.memory, at, 1) {
            Some([0]) => break,
            Some(_) => len = len.saturating_add(1),
            None => return None,
        }
    }
    let total = len.checked_add(1)?;
    let dst = CoTaskMemAlloc(ctx, total);
    if dst == 0 {
        return None;
    }
    if !crate::guest::copy(&mut ctx.memory, dst, src, total as usize) {
        CoTaskMemFree(ctx, dst);
        return None;
    }
    Some(dst)
}

fn dup_wstr(ctx: &mut Context, src: u32) -> Option<u32> {
    if src == 0 {
        return Some(0);
    }
    let mut chars: u32 = 0;
    loop {
        let at = chars.checked_mul(2).and_then(|o| src.checked_add(o))?;
        match crate::guest::bytes(&ctx.memory, at, 2) {
            Some([0, 0]) => break,
            Some(_) => chars = chars.saturating_add(1),
            None => return None,
        }
    }
    let total = chars.checked_add(1)?.checked_mul(2)?;
    let dst = CoTaskMemAlloc(ctx, total);
    if dst == 0 {
        return None;
    }
    if !crate::guest::copy(&mut ctx.memory, dst, src, total as usize) {
        CoTaskMemFree(ctx, dst);
        return None;
    }
    Some(dst)
}

/// Calls an `oleaut32` export (`SafeArrayCopy` / `SafeArrayDestroy`) through the registered
/// guest export table so `winapi_core` does not depend on `winapi_misc`.
fn call_oleaut32(ctx: &mut Context, name: &str, args: &[u32]) -> Option<u32> {
    let addr = crate::hooks::lookup_export("oleaut32", name)?;
    let f = ctx.try_indirect32(addr)?;
    Some(ctx.call_guest(f, args))
}

fn free_clipdata_payload(ctx: &mut Context, clip_addr: u32) {
    if let Some(data) = rd32(ctx, clip_addr.wrapping_add(8)) {
        CoTaskMemFree(ctx, data);
    } else {
        crate::guest::bad_pointer("PropVariantClear(VT_CF)", clip_addr);
    }
}

fn copy_clipdata_fields(ctx: &mut Context, dst_clip: u32, src_clip: u32) -> bool {
    let Some(cb_size) = rd32(ctx, src_clip) else {
        return false;
    };
    let Some(fmt) = rd32(ctx, src_clip.wrapping_add(4)) else {
        return false;
    };
    let Some(src_data) = rd32(ctx, src_clip.wrapping_add(8)) else {
        return false;
    };
    let data_len = cb_size.saturating_sub(4);
    let dst_data = if src_data != 0 {
        let p = CoTaskMemAlloc(ctx, data_len);
        if p == 0 {
            return false;
        }
        if data_len > 0 && !crate::guest::copy(&mut ctx.memory, p, src_data, data_len as usize) {
            CoTaskMemFree(ctx, p);
            return false;
        }
        p
    } else {
        0
    };
    crate::guest::write_user(&mut ctx.memory, dst_clip, &cb_size.to_le_bytes())
        && crate::guest::write_user(
            &mut ctx.memory,
            dst_clip.wrapping_add(4),
            &fmt.to_le_bytes(),
        )
        && crate::guest::write_user(
            &mut ctx.memory,
            dst_clip.wrapping_add(8),
            &dst_data.to_le_bytes(),
        )
}

fn vector_elem_size(base: u16) -> Option<u32> {
    match base {
        16 | 17 => Some(1),                           // VT_I1, VT_UI1
        2 | 11 | 18 => Some(2),                       // VT_I2, VT_BOOL, VT_UI2
        3 | 4 | 8 | 10 | 19 | 30 | 31 => Some(4),     // I4, R4, BSTR, ERROR, UI4, LPSTR, LPWSTR
        5 | 6 | 7 | 20 | 21 | VT_FILETIME => Some(8), // R8, CY, DATE, I8, UI8, FILETIME
        VT_CF => Some(12),                            // CLIPDATA
        VT_VARIANT | VT_CLSID => Some(16),            // PROPVARIANT, CLSID
        _ => None,
    }
}

/// PropVariantClear: validates the VARTYPE (STG_E_INVALIDPARAMETER for invalid types), frees
/// owned payloads (strings, CLSIDs, blobs, BSTRs, CLIPDATA, interfaces via `IUnknown::Release`,
/// `VT_VECTOR` arrays and their elements, and `VT_ARRAY` SAFEARRAYs), and zeroes the 16-byte
/// PROPVARIANT to `VT_EMPTY`.
// provenance: wine-informed dlls/combase/combase.c PropVariantClear
// Wine: dlls/combase/combase.c PropVariantClear
#[win32_derive::dllexport]
pub fn PropVariantClear(ctx: &mut Context, pvar: u32) -> u32 {
    if pvar == 0 {
        return S_OK;
    }
    if pvar < crate::guest::NULL_PAGE_END || crate::guest::bytes(&ctx.memory, pvar, 16).is_none() {
        crate::guest::bad_pointer("PropVariantClear", pvar);
        return STG_E_INVALIDPARAMETER;
    }
    let vt = ctx.memory.read::<u16>(pvar);
    if !valid_propvar_type(vt) {
        log::warn!("PropVariantClear: type {vt:#x} isn't valid");
        crate::guest::write_user(&mut ctx.memory, pvar, &[0; 16]);
        return STG_E_INVALIDPARAMETER;
    }

    let mut hr = S_OK;
    match vt {
        // Scalars hold no owned memory.
        0..=7 | 10 | 11 | 14 | 16..=23 | VT_FILETIME => {}
        VT_DISPATCH | VT_UNKNOWN | VT_STREAM | VT_STORAGE | VT_STREAMED_OBJECT
        | VT_STORED_OBJECT => {
            let p = ctx.memory.read::<u32>(pvar.wrapping_add(8));
            if p != 0 {
                guest_method(ctx, p, 2, &[]);
            }
        }
        VT_LPSTR | VT_LPWSTR | VT_CLSID => {
            let p = ctx.memory.read::<u32>(pvar.wrapping_add(8));
            CoTaskMemFree(ctx, p);
        }
        VT_BLOB | VT_BLOB_OBJECT => {
            let p = ctx.memory.read::<u32>(pvar.wrapping_add(12));
            CoTaskMemFree(ctx, p);
        }
        VT_BSTR => {
            let p = ctx.memory.read::<u32>(pvar.wrapping_add(8));
            free_bstr(ctx, p);
        }
        VT_CF => {
            let clip = ctx.memory.read::<u32>(pvar.wrapping_add(8));
            if clip != 0 {
                free_clipdata_payload(ctx, clip);
                CoTaskMemFree(ctx, clip);
            }
        }
        _ if vt & VT_VECTOR != 0 => {
            let count = ctx.memory.read::<u32>(pvar.wrapping_add(8));
            let elems = ctx.memory.read::<u32>(pvar.wrapping_add(12));
            let base = vt & !VT_VECTOR;
            if elems != 0 {
                match base {
                    VT_VARIANT => {
                        for i in 0..count {
                            PropVariantClear(ctx, elems.wrapping_add(i.wrapping_mul(16)));
                        }
                    }
                    VT_CF => {
                        for i in 0..count {
                            free_clipdata_payload(ctx, elems.wrapping_add(i.wrapping_mul(12)));
                        }
                    }
                    VT_BSTR => {
                        for i in 0..count {
                            if let Some(b) = rd32(ctx, elems.wrapping_add(i.wrapping_mul(4))) {
                                free_bstr(ctx, b);
                            }
                        }
                    }
                    VT_LPSTR | VT_LPWSTR => {
                        for i in 0..count {
                            if let Some(p) = rd32(ctx, elems.wrapping_add(i.wrapping_mul(4))) {
                                CoTaskMemFree(ctx, p);
                            }
                        }
                    }
                    _ => {}
                }
                CoTaskMemFree(ctx, elems);
            }
        }
        _ if vt & VT_ARRAY != 0 => {
            let psa = ctx.memory.read::<u32>(pvar.wrapping_add(8));
            if psa != 0 {
                if let Some(r) = call_oleaut32(ctx, "SafeArrayDestroy", &[psa]) {
                    hr = r;
                } else {
                    crate::faked::faked!(
                        "ole32",
                        "PropVariantClear: SafeArrayDestroy not loaded (VT_ARRAY not freed)"
                    );
                }
            }
        }
        _ => {
            hr = STG_E_INVALIDPARAMETER;
        }
    }
    crate::guest::write_user(&mut ctx.memory, pvar, &[0; 16]);
    hr
}

/// FreePropVariantArray: clears `cVariants` PROPVARIANTs in `rgvars`.
// provenance: wine-informed dlls/combase/combase.c FreePropVariantArray
// Wine: dlls/combase/combase.c FreePropVariantArray
#[win32_derive::dllexport]
pub fn FreePropVariantArray(ctx: &mut Context, cVariants: u32, rgvars: u32) -> u32 {
    if rgvars == 0 {
        return E_INVALIDARG;
    }
    let mut hr = S_OK;
    for i in 0..cVariants {
        let r = PropVariantClear(ctx, rgvars.wrapping_add(i.wrapping_mul(16)));
        if hr == S_OK && r != S_OK {
            hr = r;
        }
    }
    hr
}

/// PropVariantCopy: validates `pvarSrc`'s VARTYPE (`DISP_E_BADVARTYPE` leaving `pvarDest`
/// untouched), then deep-copies strings, BSTRs, CLSIDs, blobs, CLIPDATA, vectors, arrays,
/// and AddRefs interface pointers into `pvarDest`.
// provenance: wine-informed dlls/combase/combase.c PropVariantCopy
// Wine: dlls/combase/combase.c PropVariantCopy
#[win32_derive::dllexport]
pub fn PropVariantCopy(ctx: &mut Context, pvarDest: u32, pvarSrc: u32) -> u32 {
    if pvarDest == 0 || pvarSrc == 0 {
        return E_INVALIDARG;
    }
    let Some(src) = crate::guest::user_bytes(&ctx.memory, pvarSrc, 16)
        .and_then(|b| <[u8; 16]>::try_from(b).ok())
    else {
        crate::guest::bad_pointer("PropVariantCopy", pvarSrc);
        return E_INVALIDARG;
    };
    if crate::guest::user_bytes(&ctx.memory, pvarDest, 16).is_none() {
        crate::guest::bad_pointer("PropVariantCopy", pvarDest);
        return E_INVALIDARG;
    }
    let vt = src
        .get(0..2)
        .and_then(|b| <[u8; 2]>::try_from(b).ok())
        .map_or(0, u16::from_le_bytes);
    if !valid_propvar_type(vt) {
        return DISP_E_BADVARTYPE;
    }
    let w = |off: usize| {
        src.get(off..off.saturating_add(4))
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map_or(0, u32::from_le_bytes)
    };

    // Shallow copy first, matching Wine's `*pvarDest = *pvarSrc`.
    crate::guest::write_user(&mut ctx.memory, pvarDest, &src);

    match vt {
        0..=7 | 10 | 11 | 14 | 16..=23 | VT_FILETIME => S_OK,
        VT_DISPATCH | VT_UNKNOWN | VT_STREAM | VT_STORAGE | VT_STREAMED_OBJECT
        | VT_STORED_OBJECT => {
            let p = w(8);
            if p != 0 {
                guest_method(ctx, p, 1, &[]);
            }
            S_OK
        }
        VT_CLSID => {
            let p = w(8);
            if p != 0 {
                let copy = CoTaskMemAlloc(ctx, 16);
                if copy == 0 || !crate::guest::copy(&mut ctx.memory, copy, p, 16) {
                    CoTaskMemFree(ctx, copy);
                    return E_OUTOFMEMORY;
                }
                crate::guest::write_user(
                    &mut ctx.memory,
                    pvarDest.wrapping_add(8),
                    &copy.to_le_bytes(),
                );
            }
            S_OK
        }
        VT_LPSTR => {
            let p = w(8);
            let Some(copy) = dup_cstr(ctx, p) else {
                return E_OUTOFMEMORY;
            };
            crate::guest::write_user(
                &mut ctx.memory,
                pvarDest.wrapping_add(8),
                &copy.to_le_bytes(),
            );
            S_OK
        }
        VT_LPWSTR => {
            let p = w(8);
            let Some(copy) = dup_wstr(ctx, p) else {
                return E_OUTOFMEMORY;
            };
            crate::guest::write_user(
                &mut ctx.memory,
                pvarDest.wrapping_add(8),
                &copy.to_le_bytes(),
            );
            S_OK
        }
        VT_BLOB | VT_BLOB_OBJECT => {
            let len = w(8);
            let p = w(12);
            if p != 0 {
                let copy = CoTaskMemAlloc(ctx, len);
                if copy == 0
                    || (len > 0 && !crate::guest::copy(&mut ctx.memory, copy, p, len as usize))
                {
                    CoTaskMemFree(ctx, copy);
                    return E_OUTOFMEMORY;
                }
                crate::guest::write_user(
                    &mut ctx.memory,
                    pvarDest.wrapping_add(12),
                    &copy.to_le_bytes(),
                );
            }
            S_OK
        }
        VT_BSTR => {
            let p = w(8);
            let Some(copy) = dup_bstr_nul(ctx, p) else {
                return E_OUTOFMEMORY;
            };
            crate::guest::write_user(
                &mut ctx.memory,
                pvarDest.wrapping_add(8),
                &copy.to_le_bytes(),
            );
            S_OK
        }
        VT_CF => {
            let src_clip = w(8);
            if src_clip != 0 {
                let dst_clip = CoTaskMemAlloc(ctx, 12);
                if dst_clip == 0 || !copy_clipdata_fields(ctx, dst_clip, src_clip) {
                    CoTaskMemFree(ctx, dst_clip);
                    return E_OUTOFMEMORY;
                }
                crate::guest::write_user(
                    &mut ctx.memory,
                    pvarDest.wrapping_add(8),
                    &dst_clip.to_le_bytes(),
                );
            }
            S_OK
        }
        _ if vt & VT_VECTOR != 0 => {
            let base = vt & !VT_VECTOR;
            let Some(elem_size) = vector_elem_size(base) else {
                return E_INVALIDARG;
            };
            let count = w(8);
            let src_elems = w(12);
            if count == 0 {
                crate::guest::write_user(
                    &mut ctx.memory,
                    pvarDest.wrapping_add(12),
                    &0u32.to_le_bytes(),
                );
                return S_OK;
            }
            let Some(total_bytes) = count.checked_mul(elem_size) else {
                return E_OUTOFMEMORY;
            };
            let dst_elems = CoTaskMemAlloc(ctx, total_bytes);
            if dst_elems == 0 {
                return E_OUTOFMEMORY;
            }
            crate::guest::write_user(
                &mut ctx.memory,
                pvarDest.wrapping_add(12),
                &dst_elems.to_le_bytes(),
            );
            match base {
                VT_VARIANT => {
                    for i in 0..count {
                        let off = i.wrapping_mul(16);
                        PropVariantCopy(
                            ctx,
                            dst_elems.wrapping_add(off),
                            src_elems.wrapping_add(off),
                        );
                    }
                }
                VT_CF => {
                    for i in 0..count {
                        let off = i.wrapping_mul(12);
                        copy_clipdata_fields(
                            ctx,
                            dst_elems.wrapping_add(off),
                            src_elems.wrapping_add(off),
                        );
                    }
                }
                VT_BSTR => {
                    for i in 0..count {
                        let off = i.wrapping_mul(4);
                        let b = rd32(ctx, src_elems.wrapping_add(off)).unwrap_or(0);
                        let copy = dup_bstr_nul(ctx, b).unwrap_or(0);
                        crate::guest::write_user(
                            &mut ctx.memory,
                            dst_elems.wrapping_add(off),
                            &copy.to_le_bytes(),
                        );
                    }
                }
                VT_LPSTR => {
                    for i in 0..count {
                        let off = i.wrapping_mul(4);
                        let p = rd32(ctx, src_elems.wrapping_add(off)).unwrap_or(0);
                        let copy = dup_cstr(ctx, p).unwrap_or(0);
                        crate::guest::write_user(
                            &mut ctx.memory,
                            dst_elems.wrapping_add(off),
                            &copy.to_le_bytes(),
                        );
                    }
                }
                VT_LPWSTR => {
                    for i in 0..count {
                        let off = i.wrapping_mul(4);
                        let p = rd32(ctx, src_elems.wrapping_add(off)).unwrap_or(0);
                        let copy = dup_wstr(ctx, p).unwrap_or(0);
                        crate::guest::write_user(
                            &mut ctx.memory,
                            dst_elems.wrapping_add(off),
                            &copy.to_le_bytes(),
                        );
                    }
                }
                _ => {
                    if !crate::guest::copy(
                        &mut ctx.memory,
                        dst_elems,
                        src_elems,
                        total_bytes as usize,
                    ) {
                        CoTaskMemFree(ctx, dst_elems);
                        return E_INVALIDARG;
                    }
                }
            }
            S_OK
        }
        _ if vt & VT_ARRAY != 0 => {
            crate::guest::write_user(&mut ctx.memory, pvarDest.wrapping_add(8), &[0u8; 8]);
            let psa = w(8);
            if psa == 0 {
                return S_OK;
            }
            if let Some(hr) = call_oleaut32(ctx, "SafeArrayCopy", &[psa, pvarDest.wrapping_add(8)])
            {
                hr
            } else {
                crate::faked::faked!(
                    kind: "refused",
                    "ole32",
                    "PropVariantCopy: SafeArrayCopy not loaded (VT_ARRAY not copied)"
                );
                E_NOTIMPL
            }
        }
        _ => DISP_E_BADVARTYPE,
    }
}
