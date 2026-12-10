//! OLE automation: BSTRs (SysAllocStringLen, SysFreeString) on the process heap, VariantInit,
//! VariantClear, and VariantChangeType without conversions.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

#![allow(non_snake_case)]

use runtime::Context;

// --- unimplemented (generated: Warcraft II Remastered's imports) ---
// Each reports the call and returns its failure value, or succeeds silently where doing
// nothing is right.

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
    // The source must be readable before anything is allocated.
    let src = if strIn != 0 {
        match crate::guest::bytes(&ctx.memory, strIn, bytes as usize) {
            Some(b) => Some(b.to_vec()),
            None => return 0,
        }
    } else {
        None
    };
    // A heap that can't give the block: NULL, as Wine's (issue 1120: alloc panicked).
    let Some(p) = crate::kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, bytes.saturating_add(6))
    else {
        return 0;
    };
    ctx.memory.write::<u32>(p, bytes);
    let mut body = src.unwrap_or_else(|| vec![0; bytes as usize]);
    body.extend_from_slice(&[0, 0]);
    if !crate::guest::write_bytes(&mut ctx.memory, p.saturating_add(4), &body) {
        return 0;
    }
    p.saturating_add(4)
}

/// VariantChangeType (ordinal 12): no conversions (DISP_E_TYPEMISMATCH), registered through
/// faked! (Wine converts). id Tech 4's WMI query for the video memory fails before needing one.
// provenance: wine-informed dlls/oleaut32/variant.c VariantChangeType
// Wine: dlls/oleaut32/variant.c VariantChangeType (VariantChangeTypeEx; converts)
#[win32_derive::dllexport]
pub fn ordinal12(_ctx: &mut Context, _pvargDest: u32, _pvarSrc: u32, _wFlags: u16, vt: u16) -> u32 {
    log::warn!("VariantChangeType(vt {vt}) refused");
    crate::faked::faked!(
        "oleaut32",
        "VariantChangeType refused (DISP_E_TYPEMISMATCH): no conversions"
    );
    0x8002_0005
}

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
                    && what.starts_with("VariantChangeType refused"))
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
