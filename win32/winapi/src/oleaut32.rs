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
