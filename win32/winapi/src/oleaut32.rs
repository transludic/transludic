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

/// VariantClear (ordinal 9): VT_EMPTY. What it held isn't released: the only BSTRs handed out
/// in one are DxDiag's few properties (dxdiagn.rs), which leak, as nothing else here frees.
#[win32_derive::dllexport]
pub fn ordinal9(ctx: &mut Context, pvarg: u32) -> u32 {
    ctx.memory.write::<u16>(pvarg, 0);
    0 // S_OK
}

/// SysAllocStringLen (ordinal 4): a BSTR (its byte length before the characters) on the process
/// heap, the characters copied when given, terminated.
#[win32_derive::dllexport]
pub fn ordinal4(ctx: &mut Context, strIn: u32, ui: u32) -> u32 {
    let bytes = ui.saturating_mul(2);
    let p = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, bytes + 6);
    if p == 0 {
        return 0;
    }
    ctx.memory.write::<u32>(p, bytes);
    if strIn != 0 {
        ctx.memory
            .bytes
            .copy_within(strIn as usize..(strIn + bytes) as usize, p as usize + 4);
    } else {
        ctx.memory[p + 4..][..bytes as usize].fill(0);
    }
    ctx.memory.write::<u16>(p + 4 + bytes, 0);
    p + 4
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
