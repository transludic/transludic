//! OLE automation: BSTRs on the process heap (SysAllocString, SysAllocStringLen,
//! SysAllocStringByteLen, SysStringByteLen, SysFreeString), VariantInit, VariantClear,
//! VariantChangeType without conversions, and GetErrorInfo.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

#![allow(non_snake_case)]

use runtime::Context;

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

/// GetErrorInfo (ordinal 200, ole32's): a reserved value other than 0 or a NULL out pointer is
/// E_INVALIDARG; otherwise the thread's error object, which nothing sets here (SetErrorInfo
/// isn't exported), so *ppErrInfo = NULL and S_FALSE.
// provenance: wine-informed dlls/combase/errorinfo.c GetErrorInfo
// Wine: dlls/combase/errorinfo.c GetErrorInfo (no error info: NULL, S_FALSE)
#[win32_derive::dllexport]
pub fn ordinal200(ctx: &mut Context, dwReserved: u32, pperrinfo: u32) -> u32 {
    const E_INVALIDARG: u32 = 0x8007_0057;
    if dwReserved != 0 || pperrinfo == 0 {
        return E_INVALIDARG;
    }
    if !crate::guest::write_bytes(&mut ctx.memory, pperrinfo, &0u32.to_le_bytes()) {
        return E_INVALIDARG;
    }
    1 // S_FALSE
}

/// VariantInit (ordinal 8): VT_EMPTY.
#[win32_derive::dllexport]
pub fn ordinal8(ctx: &mut Context, pvarg: u32) -> u32 {
    ctx.memory.write::<u16>(pvarg, 0);
    0
}

/// VariantClear (ordinal 9): a BSTR is freed (SysFreeString: the process heap, where
/// SysAllocStringLen and DxDiag's properties put them), then VT_EMPTY. Interfaces, arrays and
/// records aren't released (none is handed out in a VARIANT here), logged.
// Wine: dlls/oleaut32/variant.c VariantClear
#[win32_derive::dllexport]
pub fn ordinal9(ctx: &mut Context, pvarg: u32) -> u32 {
    const VT_BSTR: u16 = 8;
    const VT_BYREF: u16 = 0x4000;
    let vt = ctx.memory.read::<u16>(pvarg);
    if vt == VT_BSTR {
        let bstr = ctx.memory.read::<u32>(pvarg.wrapping_add(8));
        if bstr != 0 {
            crate::kernel32::lock()
                .process_heap
                .free(&mut ctx.memory, bstr.wrapping_sub(4));
        }
    } else if vt & VT_BYREF == 0 && vt > VT_BSTR {
        crate::faked::faked!(
            "oleaut32",
            "VariantClear: an interface, array or record isn't released"
        );
    }
    ctx.memory.write::<u16>(pvarg, 0);
    0 // S_OK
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

/// VariantChangeType (ordinal 12): no conversions (DISP_E_TYPEMISMATCH), refused through
/// faked! (Wine's dlls/oleaut32/variant.c VariantChangeTypeEx converts between the VARIANT
/// types). id Tech 4's WMI query for the video memory fails before needing one.
// Wine: dlls/oleaut32/variant.c VariantChangeType
#[win32_derive::dllexport]
pub fn ordinal12(
    _ctx: &mut Context,
    _pvargDest: u32,
    _pvarSrc: u32,
    _wFlags: u16,
    _vt: u16,
) -> u32 {
    crate::faked::faked!(
        kind: "refused",
        "oleaut32",
        "VariantChangeType: no conversions (DISP_E_TYPEMISMATCH)"
    );
    0x8002_0005
}

#[cfg(test)]
#[path = "oleaut32_bstr_tests.rs"]
mod bstr_tests;

#[cfg(test)]
#[path = "oleaut32_retro_tests.rs"]
mod retro_tests;

#[cfg(test)]
mod change_type_tests {
    /// VariantChangeType is refused (DISP_E_TYPEMISMATCH) and the refusal is a faked site.
    #[test]
    fn variant_change_type_refused_as_faked() {
        let mut ctx = crate::test_util::context();
        assert_eq!(
            super::ordinal12(&mut ctx, 0x2000, 0x2010, 0, 8),
            0x8002_0005
        );
        assert!(
            crate::faked::snapshot()
                .iter()
                .any(|(_, area, what, _)| *area == "oleaut32"
                    && what.starts_with("VariantChangeType: no conversions"))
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
