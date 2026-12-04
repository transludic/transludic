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
