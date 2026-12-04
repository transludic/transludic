//! VERSION: no version resources.

#![allow(non_snake_case)]

use runtime::Context;

// --- unimplemented (generated: Warcraft II Remastered's imports) ---
// Each reports the call and returns its failure value, or succeeds silently where doing
// nothing is right.

#[win32_derive::dllexport]
pub fn GetFileVersionInfoA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("version!GetFileVersionInfoA", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn GetFileVersionInfoSizeA(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("version!GetFileVersionInfoSizeA", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn VerQueryValueA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("version!VerQueryValueA", 0x0u32, a0, a1, a2, a3)
}
