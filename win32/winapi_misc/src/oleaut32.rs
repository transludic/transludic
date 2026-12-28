//! OLE automation: BSTRs on the process heap (SysAllocString, SysAllocStringLen,
//! SysAllocStringByteLen, SysStringByteLen, SysFreeString), VariantInit, VariantClear,
//! VariantChangeType without conversions, and GetErrorInfo; SAFEARRAYs in oleaut32/safearray.rs.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

#![allow(non_snake_case)]

use runtime::Context;

mod date;
pub use date::*;
mod date_typelib;
pub use date_typelib::*;
mod errorinfo;
pub use errorinfo::*;
mod numparse_wine;
mod safearray;
pub use safearray::*;
mod variant;
pub use variant::*;
mod variant_ops;
pub use variant_ops::*;

#[cfg(test)]
#[path = "oleaut32/tests_date.rs"]
mod tests_date;
#[cfg(test)]
#[path = "oleaut32/tests_date_typelib.rs"]
mod tests_date_typelib;
#[cfg(test)]
#[path = "oleaut32/tests_doom_rev1.rs"]
mod tests_doom_rev1;

#[cfg(test)]
#[path = "oleaut32/tests_sys_alloc_string_len.rs"]
mod tests_sys_alloc_string_len;

#[cfg(all(test, feature = "x64"))]
#[path = "oleaut32/tests_sys_alloc_string_len_x64.rs"]
mod tests_sys_alloc_string_len_x64;

#[cfg(test)]
#[path = "oleaut32/tests_variant_ops.rs"]
mod tests_variant_ops;

#[cfg(test)]
#[path = "oleaut32/tests_errorinfo.rs"]
mod tests_errorinfo;

#[cfg(test)]
#[path = "oleaut32/tests_variant_change.rs"]
mod tests_variant_change;

#[cfg(test)]
#[path = "oleaut32/tests_variant_r1.rs"]
mod tests_variant_r1;

#[cfg(test)]
#[path = "oleaut32/tests_safearray.rs"]
mod tests_safearray;

#[cfg(test)]
#[path = "oleaut32/tests_safearray_copy.rs"]
mod tests_safearray_copy;

#[cfg(test)]
#[path = "oleaut32/tests_named_exports.rs"]
mod tests_named_exports;

#[cfg(test)]
#[path = "oleaut32/tests_var_i8.rs"]
mod tests_var_i8;

#[cfg(test)]
#[path = "oleaut32/tests_safearray_record.rs"]
mod tests_safearray_record;

#[cfg(test)]
#[path = "oleaut32/tests_w64.rs"]
mod tests_w64;

#[cfg(test)]
#[path = "oleaut32/tests_w64_review1.rs"]
mod tests_w64_review1;

/// SysFreeString (ordinal 6): the BSTR's block (from 4 bytes before the characters, where its
/// length is) back to the process heap, where SysAllocStringLen made it; NULL is nothing. Issue
/// 1121: it was a no-op, so every BSTR leaked.
// provenance: wine-informed dlls/oleaut32/oleaut.c SysFreeString
// Wine: dlls/oleaut32/oleaut.c SysFreeString (NULL: return; else the string's block is freed)
#[win32_derive::dllexport]
pub fn ordinal6(ctx: &mut Context, bstrString: u32) {
    if bstrString == 0 {
        return;
    }
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, bstrString.wrapping_sub(4));
}

/// A BSTR of `len` bytes on the process heap: the length prefix, then the `len` bytes at guest
/// address `src` (zeros for 0), then zeros up to and including the character after the last
/// whole or half one. The block is allocated first, the bytes copied guest to guest; NULL
/// when it can't be allocated or the source isn't all readable (the block freed again).
fn alloc_bstr(ctx: &mut Context, len: u32, src: u32) -> u32 {
    // The prefix, the bytes, a terminating character after the last whole or half one.
    let Some(total) = len.checked_add(7) else {
        return 0;
    };
    let Some(p) = crate::kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, total)
    else {
        return 0;
    };
    let body = p.saturating_add(4);
    let ok = crate::guest::write_bytes(&mut ctx.memory, p, &len.to_le_bytes())
        && if src != 0 {
            crate::guest::copy(&mut ctx.memory, body, src, len as usize)
        } else {
            crate::guest::fill(&mut ctx.memory, body, len as usize, 0)
        }
        && crate::guest::fill(&mut ctx.memory, body.saturating_add(len), 3, 0);
    if !ok {
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, p);
        return 0;
    }
    body
}

/// SysAllocString (ordinal 2): NULL for NULL; otherwise a BSTR of the string up to its
/// terminator (an empty string is a valid empty BSTR, not NULL). A string running past the
/// guest memory is NULL.
// provenance: wine-informed dlls/oleaut32/oleaut.c SysAllocString
// Wine: dlls/oleaut32/oleaut.c SysAllocString (SysAllocStringLen of lstrlenW)
#[win32_derive::dllexport]
pub fn ordinal2(ctx: &mut Context, psz: u32) -> u32 {
    if psz == 0 {
        return 0;
    }
    let mut chars: u32 = 0;
    loop {
        let Some(at) = chars.checked_mul(2).and_then(|off| psz.checked_add(off)) else {
            return 0;
        };
        match crate::guest::bytes(&ctx.memory, at, 2) {
            Some([0, 0]) => break,
            Some(_) => chars = chars.saturating_add(1),
            None => return 0,
        }
    }
    alloc_bstr(ctx, chars.saturating_mul(2), psz)
}

/// SysStringByteLen (ordinal 149): the length prefix (bytes), 0 for NULL.
// provenance: wine-informed dlls/oleaut32/oleaut.c SysStringByteLen
// Wine: dlls/oleaut32/oleaut.c SysStringByteLen
#[win32_derive::dllexport]
pub fn ordinal149(ctx: &mut Context, bstr: u32) -> u32 {
    if bstr == 0 {
        return 0;
    }
    crate::guest::bytes(&ctx.memory, bstr.wrapping_sub(4), 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map_or(0, u32::from_le_bytes)
}

/// SysAllocStringByteLen (ordinal 150): a BSTR of `len` bytes copied from `psz` (no
/// terminator looked for), or zeros for NULL, terminated by a zero byte and a zero character
/// after the last whole one. A length too close to 4 GB (no room for the prefix and
/// terminator, or past 2 GB as on 32-bit Windows) is NULL.
// provenance: wine-informed dlls/oleaut32/oleaut.c SysAllocStringByteLen
// Wine: dlls/oleaut32/oleaut.c SysAllocStringByteLen (len >= UINT_MAX - sizeof(WCHAR) -
// sizeof(DWORD): NULL)
#[win32_derive::dllexport]
pub fn ordinal150(ctx: &mut Context, psz: u32, len: u32) -> u32 {
    // Wine refuses only the overflowing lengths; 32-bit Windows also refuses 0x80000000
    // (oleaut32/tests/vartype.c test_SysAllocStringByteLen), as SysAllocStringLen's bound here.
    if len >= u32::MAX.wrapping_sub(6) || len > 0x7fff_fff0 {
        return 0;
    }
    alloc_bstr(ctx, len, psz)
}

/// Allocate a BSTR containing UTF-16 code units `units` (returns 0 on OOM).
pub(super) fn alloc_bstr_units(ctx: &mut Context, units: &[u16]) -> u32 {
    let mut bytes = Vec::with_capacity(units.len().saturating_mul(2));
    for &u in units {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    let len = u32::try_from(bytes.len()).unwrap_or(0);
    let bstr = ordinal150(ctx, 0, len);
    if bstr != 0 && !bytes.is_empty() {
        crate::guest::write_user(&mut ctx.memory, bstr, &bytes);
    }
    bstr
}

/// Allocate a BSTR containing `s` encoded as UTF-16 (returns 0 on OOM).
pub(super) fn alloc_bstr_str(ctx: &mut Context, s: &str) -> u32 {
    let units: Vec<u16> = s.encode_utf16().collect();
    alloc_bstr_units(ctx, &units)
}

/// Read a guest BSTR (NULL -> empty string) into a Rust `String`; returns `None` if unreadable.
pub(super) fn read_bstr_string(ctx: &Context, bstr: u32) -> Option<String> {
    if bstr == 0 {
        return Some(String::new());
    }
    let byte_len = crate::guest::user_bytes(&ctx.memory, bstr.checked_sub(4)?, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes)?;
    let slice = crate::guest::user_bytes(&ctx.memory, bstr, byte_len as usize)?;
    let units: Vec<u16> = slice
        .chunks_exact(2)
        .filter_map(|c| <[u8; 2]>::try_from(c).ok())
        .map(u16::from_le_bytes)
        .collect();
    Some(String::from_utf16_lossy(&units))
}

/// Read a guest BSTR truncated at the first NUL unit, for numeric and boolean string parsing
/// (Wine `VarParseNumFromStr` / `VarBoolFromStr` walk the `const OLECHAR*` until `'\0'`).
pub(super) fn read_bstr_cstr(ctx: &Context, bstr: u32) -> Option<String> {
    let s = read_bstr_string(ctx, bstr)?;
    Ok::<_, ()>(s.split('\0').next().unwrap_or("").to_string()).ok()
}

/// VariantInit (ordinal 8): VT_EMPTY.
#[win32_derive::dllexport]
pub fn ordinal8(ctx: &mut Context, pvarg: u32) -> u32 {
    ctx.memory.write::<u16>(pvarg, 0);
    0
}

/// VariantClear (ordinal 9): an invalid VARTYPE is DISP_E_BADVARTYPE (the VARIANT untouched).
/// Otherwise, unless by reference, the value is freed: an array (VT_ARRAY) SafeArrayDestroy'd
/// (its HRESULT returned, e.g. DISP_E_ARRAYISLOCKED), a BSTR SysFreeString'd (the process heap,
/// where SysAllocStringLen and DxDiag's properties put them), an interface (VT_UNKNOWN,
/// VT_DISPATCH) Released; then VT_EMPTY. A record isn't cleared (no IRecordInfo calls here),
/// logged through faked!.
// Wine: dlls/oleaut32/variant.c VariantClear (VARIANT_ValidateType; V_ISARRAY: SafeArrayDestroy;
// VT_BSTR: SysFreeString; VT_RECORD: IRecordInfo RecordClear + Release; VT_DISPATCH/VT_UNKNOWN:
// IUnknown_Release; then VT_EMPTY)
#[win32_derive::dllexport]
pub fn ordinal9(ctx: &mut Context, pvarg: u32) -> u32 {
    const DISP_E_BADVARTYPE: u32 = 0x8002_0008;
    const E_INVALIDARG: u32 = 0x8007_0057;
    const VT_BSTR: u16 = 8;
    const VT_DISPATCH: u16 = 9;
    const VT_UNKNOWN: u16 = 13;
    const VT_RECORD: u16 = 36;
    const VT_ARRAY: u16 = 0x2000;
    const VT_BYREF: u16 = 0x4000;
    // Wine dereferences pvarg (and faults on a bad one); here a bad pointer fails, logged.
    let word = |ctx: &Context, at: u32| {
        crate::guest::user_bytes(&ctx.memory, at, 4)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map(u32::from_le_bytes)
    };
    let (Some(head), Some(value)) = (word(ctx, pvarg), word(ctx, pvarg.wrapping_add(8))) else {
        crate::guest::bad_pointer("VariantClear", pvarg);
        return E_INVALIDARG;
    };
    let vt = head as u16;
    if !valid_vartype(vt) {
        return DISP_E_BADVARTYPE;
    }
    let mut hr = 0; // S_OK
    // A 64-bit program's pointer value is 8 bytes: one above 4 GB is nothing of ours to free.
    let foreign = ctx.cpu.long_mode()
        && (vt & VT_ARRAY != 0 || matches!(vt, VT_BSTR | VT_DISPATCH | VT_UNKNOWN))
        && word(ctx, pvarg.wrapping_add(12)).is_some_and(|upper| upper != 0);
    if foreign && vt & VT_BYREF == 0 {
        crate::guest::bad_pointer("VariantClear", value);
    }
    if vt & VT_BYREF == 0 && !foreign {
        if vt & VT_ARRAY != 0 {
            hr = SafeArrayDestroy(ctx, value);
        } else if vt == VT_BSTR {
            ordinal6(ctx, value);
        } else if vt == VT_RECORD {
            crate::faked::faked!(
                "oleaut32",
                "VariantClear: a VT_RECORD's record isn't cleared nor its IRecordInfo released"
            );
        } else if (vt == VT_DISPATCH || vt == VT_UNKNOWN) && value != 0 {
            crate::ole32::guest_method(ctx, value, 2, &[]); // IUnknown::Release
        }
    }
    crate::guest::write_user(&mut ctx.memory, pvarg, &0u16.to_le_bytes());
    hr
}

/// SysAllocStringLen (ordinal 4): a BSTR (its byte length before the characters) on the process
/// heap, the characters copied when given, terminated.
#[win32_derive::dllexport]
pub fn ordinal4(ctx: &mut Context, strIn: u32, ui: u32) -> u32 {
    // Wine: a length over 0x7fffffff bytes (with the header and terminator) is NULL.
    let Some(bytes) = ui.checked_mul(2).filter(|&b| b <= 0x7fff_fff0) else {
        return 0;
    };
    alloc_bstr(ctx, bytes, strIn)
}

/// VariantChangeType (ordinal 12): delegates to VariantChangeTypeEx with LOCALE_USER_DEFAULT.
// provenance: wine-informed dlls/oleaut32/variant.c VariantChangeType
// Wine: dlls/oleaut32/variant.c VariantChangeType
#[win32_derive::dllexport]
pub fn ordinal12(ctx: &mut Context, pvargDest: u32, pvarSrc: u32, wFlags: u16, vt: u16) -> u32 {
    const LOCALE_USER_DEFAULT: u32 = 0x0400;
    VariantChangeTypeEx(ctx, pvargDest, pvarSrc, LOCALE_USER_DEFAULT, wFlags, vt)
}

/// SysReAllocStringLen (ordinal 5): *pbstr becomes a BSTR of `len` characters from `psz`, or
/// keeps its own characters when `psz` is NULL or the string itself. NULL *pbstr is
/// SysAllocStringLen. TRUE, or FALSE for an overflowing length or no memory (*pbstr unchanged).
/// A shorter string stays in place (as Windows' heap reuses the block); a longer one is a new
/// block, the old one freed.
// provenance: wine-informed dlls/oleaut32/oleaut.c SysReAllocStringLen
// Wine: dlls/oleaut32/oleaut.c SysReAllocStringLen (len >= (UINT_MAX - 6) / 2: FALSE; NULL str
// keeps the old data; memmove unless str is the string itself; terminated)
#[win32_derive::dllexport]
pub fn ordinal5(ctx: &mut Context, pbstr: u32, psz: u32, len: u32) -> u32 {
    // (UINT_MAX - sizeof(WCHAR) - sizeof(DWORD)) / sizeof(WCHAR)
    if len >= 0x7fff_fffc {
        return 0;
    }
    let Some(old) = crate::guest::user_bytes(&ctx.memory, pbstr, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes)
    else {
        crate::guest::bad_pointer("SysReAllocStringLen", pbstr);
        return 0;
    };
    let new = if old == 0 {
        ordinal4(ctx, psz, len)
    } else {
        let bytes = len.wrapping_mul(2);
        let old_bytes = ordinal149(ctx, old);
        let own = psz == 0 || psz == old;
        if bytes <= old_bytes {
            // In place: the characters (memmove), the length, the terminator.
            let ok = (own || crate::guest::copy(&mut ctx.memory, old, psz, bytes as usize))
                && crate::guest::write_bytes(
                    &mut ctx.memory,
                    old.wrapping_sub(4),
                    &bytes.to_le_bytes(),
                )
                && crate::guest::fill(&mut ctx.memory, old.saturating_add(bytes), 2, 0);
            if !ok {
                return 0;
            }
            old
        } else {
            let (src, n) = if own { (old, old_bytes) } else { (psz, bytes) };
            let b = alloc_bstr(ctx, bytes, 0);
            if b == 0 || !crate::guest::copy(&mut ctx.memory, b, src, n as usize) {
                if b != 0 {
                    ordinal6(ctx, b);
                }
                return 0;
            }
            ordinal6(ctx, old);
            b
        }
    };
    if new == 0 {
        return 0;
    }
    crate::guest::write_ptr(ctx, pbstr, new.into());
    1
}

/// SysStringLen (ordinal 7): the length prefix in whole characters, 0 for NULL.
// provenance: wine-informed dlls/oleaut32/oleaut.c SysStringLen
// Wine: dlls/oleaut32/oleaut.c SysStringLen (size / sizeof(WCHAR))
#[win32_derive::dllexport]
pub fn ordinal7(ctx: &mut Context, bstr: u32) -> u32 {
    ordinal149(ctx, bstr) >> 1
}

/// SysReAllocString (ordinal 3): replaces `*pbstr` with a new BSTR copied from `psz` (NULL
/// frees `*pbstr` and sets it to NULL). Returns 1 on success, 0 if `pbstr` is NULL/unreadable
/// or allocating a non-NULL `psz` fails. Allocates the new string before freeing the old so
/// aliasing `psz` into `*pbstr` is safe.
// provenance: wine-informed dlls/oleaut32/oleaut.c SysReAllocString
// Wine: dlls/oleaut32/oleaut.c SysReAllocString (NULL pbstr -> 0; frees *pbstr, *pbstr = SysAllocString(str), returns 1)
#[win32_derive::dllexport]
pub fn ordinal3(ctx: &mut Context, pbstr: u32, psz: u32) -> u32 {
    if pbstr == 0 {
        return 0;
    }
    let Some(old) = crate::guest::user_bytes(&ctx.memory, pbstr, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes)
    else {
        crate::guest::bad_pointer("SysReAllocString", pbstr);
        return 0;
    };
    let new = ordinal2(ctx, psz);
    if psz != 0 && new == 0 {
        return 0;
    }
    ordinal6(ctx, old);
    if !crate::guest::write_ptr(ctx, pbstr, new.into()) {
        ordinal6(ctx, new);
        return 0;
    }
    1
}

/// SysAllocString by name (ordinal 2).
// Wine: dlls/oleaut32/oleaut32.spec 2 SysAllocString
#[win32_derive::dllexport]
pub fn SysAllocString(ctx: &mut Context, psz: u32) -> u32 {
    ordinal2(ctx, psz)
}

/// SysReAllocString by name (ordinal 3).
// Wine: dlls/oleaut32/oleaut32.spec 3 SysReAllocString
#[win32_derive::dllexport]
pub fn SysReAllocString(ctx: &mut Context, pbstr: u32, psz: u32) -> u32 {
    ordinal3(ctx, pbstr, psz)
}

/// SysReAllocStringLen by name (ordinal 5).
// Wine: dlls/oleaut32/oleaut32.spec 5 SysReAllocStringLen
#[win32_derive::dllexport]
pub fn SysReAllocStringLen(ctx: &mut Context, pbstr: u32, psz: u32, len: u32) -> u32 {
    ordinal5(ctx, pbstr, psz, len)
}

/// SysFreeString by name (ordinal 6).
// Wine: dlls/oleaut32/oleaut32.spec 6 SysFreeString
#[win32_derive::dllexport]
pub fn SysFreeString(ctx: &mut Context, bstrString: u32) {
    ordinal6(ctx, bstrString);
}

/// SysStringLen by name (ordinal 7).
// Wine: dlls/oleaut32/oleaut32.spec 7 SysStringLen
#[win32_derive::dllexport]
pub fn SysStringLen(ctx: &mut Context, bstr: u32) -> u32 {
    ordinal7(ctx, bstr)
}

/// VariantChangeType by name (ordinal 12).
// Wine: dlls/oleaut32/oleaut32.spec 12 VariantChangeType
#[win32_derive::dllexport]
pub fn VariantChangeType(
    ctx: &mut Context,
    pvargDest: u32,
    pvarSrc: u32,
    wFlags: u16,
    vt: u16,
) -> u32 {
    ordinal12(ctx, pvargDest, pvarSrc, wFlags, vt)
}

/// SysStringByteLen by name (ordinal 149).
// Wine: dlls/oleaut32/oleaut32.spec 149 SysStringByteLen
#[win32_derive::dllexport]
pub fn SysStringByteLen(ctx: &mut Context, bstr: u32) -> u32 {
    ordinal149(ctx, bstr)
}

/// SysAllocStringByteLen by name (ordinal 150).
// Wine: dlls/oleaut32/oleaut32.spec 150 SysAllocStringByteLen
#[win32_derive::dllexport]
pub fn SysAllocStringByteLen(ctx: &mut Context, psz: u32, len: u32) -> u32 {
    ordinal150(ctx, psz, len)
}

/// VarI8FromI1 (ordinal 342): sign-extends an 8-bit signed integer (`VT_I1`) into a 64-bit
/// signed integer (`VT_I8`). Also enables Wine's `has_i8` feature probe in safearray/vartest.
// provenance: wine-informed dlls/oleaut32/vartype.c VarI8FromI1
// Wine: dlls/oleaut32/vartype.c VarI8FromI1, oleaut32.spec 342 VarI8FromI1
#[win32_derive::dllexport]
pub fn VarI8FromI1(ctx: &mut Context, cIn: u32, pi64Out: u32) -> u32 {
    const E_INVALIDARG: u32 = 0x8007_0057;
    if pi64Out == 0 {
        return E_INVALIDARG;
    }
    let val = i64::from(cIn as i8);
    if !crate::guest::write_user(&mut ctx.memory, pi64Out, &val.to_le_bytes()) {
        crate::guest::bad_pointer("VarI8FromI1", pi64Out);
        return E_INVALIDARG;
    }
    0 // S_OK
}

/// VarI8FromI1 by ordinal (342).
// Wine: dlls/oleaut32/oleaut32.spec 342 VarI8FromI1
#[win32_derive::dllexport]
pub fn ordinal342(ctx: &mut Context, cIn: u32, pi64Out: u32) -> u32 {
    VarI8FromI1(ctx, cIn, pi64Out)
}

/// Whether VariantClear and VariantCopy take a VARTYPE: no VT_VECTOR or VT_RESERVED, no
/// VT_ARRAY or VT_BYREF of VT_EMPTY or VT_NULL, and a base type below VT_VOID other than 15, or
/// VT_RECORD or VT_CLSID.
// Wine: dlls/oleaut32/variant.c VARIANT_ValidateType
fn valid_vartype(vt: u16) -> bool {
    const VT_NULL: u16 = 1;
    const VT_VOID: u16 = 24;
    const VT_RECORD: u16 = 36;
    const VT_CLSID: u16 = 72;
    let (extra, base) = (vt & 0xf000, vt & 0x0fff);
    if extra & (0x1000 | 0x8000) != 0 {
        return false;
    }
    if extra & (0x2000 | 0x4000) != 0 && base <= VT_NULL {
        return false;
    }
    (base < VT_VOID || base == VT_RECORD || base == VT_CLSID) && base != 15
}

/// VariantCopy (ordinal 10): DISP_E_BADVARTYPE for an invalid source type (or VT_CLSID); the
/// same VARIANT is S_OK; otherwise the destination is cleared (an invalid destination type,
/// or a clear that fails such as a locked array's, is returned) and gets a shallow copy, then a BSTR is copied into a new string and an
/// interface AddRef'd and an array deep-copied by SafeArrayCopy. By reference, nothing more.
/// Records aren't copied (no IRecordInfo here): refused, logged, the destination left VT_EMPTY.
// provenance: wine-informed dlls/oleaut32/variant.c VariantCopy
// Wine: dlls/oleaut32/variant.c VariantCopy, VariantClear (VARIANT_ValidateType first)
#[win32_derive::dllexport]
pub fn ordinal10(ctx: &mut Context, pvargDest: u32, pvargSrc: u32) -> u32 {
    const DISP_E_BADVARTYPE: u32 = 0x8002_0008;
    const E_OUTOFMEMORY: u32 = 0x8007_000e;
    const E_NOTIMPL: u32 = 0x8000_4001;
    const VT_BSTR: u16 = 8;
    const VT_DISPATCH: u16 = 9;
    const VT_UNKNOWN: u16 = 13;
    const VT_RECORD: u16 = 36;
    const VT_CLSID: u16 = 72;
    const VT_ARRAY: u16 = 0x2000;
    const VT_BYREF: u16 = 0x4000;
    // A VARIANT is 16 bytes, in a 64-bit program 24.
    let wide = ctx.cpu.long_mode();
    let size: usize = if wide { 24 } else { 16 };
    let mut src = [0u8; 24];
    let Some(theirs) = crate::guest::user_bytes(&ctx.memory, pvargSrc, size) else {
        crate::guest::bad_pointer("VariantCopy", pvargSrc);
        return DISP_E_BADVARTYPE;
    };
    src.iter_mut().zip(theirs).for_each(|(d, s)| *d = *s);
    let src = src.get(..size).unwrap_or_default();
    let word = |at: std::ops::Range<usize>| {
        src.get(at)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map_or(0, u32::from_le_bytes)
    };
    let vt = word(0..4) as u16;
    if vt & 0x0fff == VT_CLSID || !valid_vartype(vt) {
        return DISP_E_BADVARTYPE;
    }
    if pvargSrc == pvargDest {
        return 0;
    }
    let Some(dest_vt) = crate::guest::user_bytes(&ctx.memory, pvargDest, size)
        .and_then(|b| b.get(..2))
        .and_then(|b| <[u8; 2]>::try_from(b).ok())
        .map(u16::from_le_bytes)
    else {
        crate::guest::bad_pointer("VariantCopy", pvargDest);
        return DISP_E_BADVARTYPE;
    };
    if !valid_vartype(dest_vt) {
        return DISP_E_BADVARTYPE;
    }
    // Wine: a failed VariantClear (e.g. a locked array's DISP_E_ARRAYISLOCKED) is returned, no copy.
    let hr = ordinal9(ctx, pvargDest);
    if hr != 0 {
        return hr;
    }
    crate::guest::write_user(&mut ctx.memory, pvargDest, src);
    if vt & VT_BYREF != 0 {
        return 0;
    }
    let value = word(8..12);
    // A pointer above 4 GB is copied whole and is nothing of ours to copy or AddRef.
    if wide
        && word(12..16) != 0
        && (vt & VT_ARRAY != 0 || matches!(vt, VT_BSTR | VT_DISPATCH | VT_UNKNOWN))
    {
        if vt == VT_DISPATCH || vt == VT_UNKNOWN {
            return 0;
        }
        crate::guest::bad_pointer("VariantCopy", value);
        crate::guest::write_user(&mut ctx.memory, pvargDest, &0u16.to_le_bytes());
        return 0x8007_0057; // E_INVALIDARG
    }
    match vt {
        VT_BSTR => {
            // A NULL BSTR copies as an empty one (SysAllocStringByteLen(NULL, 0)).
            let n = ordinal149(ctx, value);
            let copy = ordinal150(ctx, value, n);
            crate::guest::write_ptr(ctx, pvargDest.wrapping_add(8), copy.into());
            if copy == 0 {
                return E_OUTOFMEMORY;
            }
            0
        }
        VT_DISPATCH | VT_UNKNOWN => {
            if value != 0 {
                crate::ole32::guest_method(ctx, value, 1, &[]);
            }
            0
        }
        // Wine: variant.c VariantCopy (V_ISARRAY: SafeArrayCopy into V_ARRAY(pvargDest)).
        _ if vt & VT_ARRAY != 0 => SafeArrayCopy(ctx, value, pvargDest.wrapping_add(8)),
        VT_RECORD => {
            crate::faked::faked!(
                kind: "refused",
                "oleaut32",
                "VariantCopy: a record isn't copied (no IRecordInfo::GetSize/RecordCopy): E_NOTIMPL, the destination VT_EMPTY"
            );
            crate::guest::write_user(&mut ctx.memory, pvargDest, &0u16.to_le_bytes());
            E_NOTIMPL
        }
        _ => 0,
    }
}

#[cfg(test)]
#[path = "oleaut32_bstr_tests.rs"]
mod bstr_tests;

#[cfg(test)]
#[path = "oleaut32_retro_tests.rs"]
mod retro_tests;

#[cfg(test)]
mod change_type_tests {
    /// VariantChangeType refuses unimplemented conversions (e.g. VT_DATE -> VT_BSTR) through faked!.
    #[test]
    fn variant_change_type_unsupported_is_faked() {
        let mut ctx = crate::test_util::context();
        ctx.memory.write::<[u32; 4]>(0x2010, [7, 0, 0, 0]); // VT_DATE
        ctx.memory.write::<[u32; 4]>(0x2000, [0; 4]);
        assert_eq!(
            super::ordinal12(&mut ctx, 0x2000, 0x2010, 0, 8),
            0x8002_0005
        );
        assert!(
            crate::faked::snapshot()
                .iter()
                .any(|(_, area, what, _)| *area == "oleaut32"
                    && what.starts_with("VariantChangeTypeEx:"))
        );
    }
}

#[cfg(test)]
mod edge_tests {
    use super::*;

    /// SysAllocStringLen with a length past what a BSTR can hold, or a source running past the
    /// guest memory, is NULL instead of a panic; a good one copies and terminates.
    #[test]
    fn sys_alloc_string_len_edges() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::sys_alloc_string_len_edges"),
            || {
                let mut ctx = crate::test_util::context();
                crate::kernel32::init_state(0, 0..0);
                crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x8000, 0x4000);
                let end = ctx.memory.bytes.len() as u32;
                assert_eq!(ordinal4(&mut ctx, 0x2000, u32::MAX), 0);
                assert_eq!(ordinal4(&mut ctx, 0x2000, 0x4000_0000), 0);
                assert_eq!(ordinal4(&mut ctx, end - 2, 8), 0);
                ctx.memory[0x2000..][..4].copy_from_slice(&[b'h', 0, b'i', 0]);
                let b = ordinal4(&mut ctx, 0x2000, 2);
                assert_ne!(b, 0);
                assert_eq!(ctx.memory.read::<u32>(b - 4), 4);
                assert_eq!(ctx.memory.read::<[u8; 6]>(b), [b'h', 0, b'i', 0, 0, 0]);
                assert_ne!(ordinal4(&mut ctx, 0, 3), 0);
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use crate::test_util::{context, in_own_process};

    /// VariantClear frees a BSTR from SysAllocStringLen (its block back on the heap: the next
    /// allocation of the size reuses it) and leaves VT_EMPTY (Wine: oleaut32/tests/vartest.c
    /// test_VariantClear).
    #[test]
    fn variant_clear_frees_bstr() {
        in_own_process(
            concat!(module_path!(), "::variant_clear_frees_bstr"),
            || {
                let mut ctx = context();
                crate::kernel32::init_state(0, 0..0);
                crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
                let s = super::ordinal4(&mut ctx, 0, 5);
                assert_ne!(s, 0);
                let var = 0x2000;
                ctx.memory.write::<[u32; 4]>(var, [8, 0, s, 0]);
                assert_eq!(super::ordinal9(&mut ctx, var), 0);
                assert_eq!(ctx.memory.read::<u16>(var), 0);
                assert_eq!(super::ordinal4(&mut ctx, 0, 5), s);
            },
        );
    }
}
