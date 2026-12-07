//! OLE automation: SysFreeString (ordinal 6) on strings nothing allocates.

#![allow(non_snake_case)]

use runtime::Context;

// --- unimplemented (generated: Warcraft II Remastered's imports) ---
// Each reports the call and returns its failure value, or succeeds silently where doing
// nothing is right.

#[win32_derive::dllexport]
pub fn ordinal6(_ctx: &mut Context, _a0: u32) -> u32 {
    0x0
}

/// VariantInit (ordinal 8): VT_EMPTY.
#[win32_derive::dllexport]
pub fn ordinal8(ctx: &mut Context, pvarg: u32) -> u32 {
    ctx.memory.write::<u16>(pvarg, 0);
    0
}

/// VariantClear (ordinal 9): VT_EMPTY. What it held isn't released: no BSTR or interface is
/// ever handed out in one here.
#[win32_derive::dllexport]
pub fn ordinal9(ctx: &mut Context, pvarg: u32) -> u32 {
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
    let p = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, bytes.saturating_add(6));
    if p == 0 {
        return 0;
    }
    ctx.memory.write::<u32>(p, bytes);
    let mut body = src.unwrap_or_else(|| vec![0; bytes as usize]);
    body.extend_from_slice(&[0, 0]);
    if !crate::guest::write_bytes(&mut ctx.memory, p.saturating_add(4), &body) {
        return 0;
    }
    p.saturating_add(4)
}

/// VariantChangeType (ordinal 12): no conversions (DISP_E_TYPEMISMATCH). id Tech 4's WMI query
/// for the video memory fails before needing one.
#[win32_derive::dllexport]
pub fn ordinal12(
    _ctx: &mut Context,
    _pvargDest: u32,
    _pvarSrc: u32,
    _wFlags: u16,
    _vt: u16,
) -> u32 {
    0x8002_0005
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
