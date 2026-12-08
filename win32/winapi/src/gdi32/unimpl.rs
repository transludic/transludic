//! Functions winapi doesn't implement (generated from Wine's .spec argument lists for
//! Warcraft II Remastered's imports): each reports the call and returns its failure
//! value, or succeeds silently where doing nothing is right.

#![allow(non_snake_case)]

use runtime::Context;

#[win32_derive::dllexport]
pub fn CombineRgn(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("gdi32!CombineRgn", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn CreateDCW(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("gdi32!CreateDCW", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn CreateRectRgn(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("gdi32!CreateRectRgn", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn GdiFlush(_ctx: &mut Context) -> u32 {
    0x1
}

#[win32_derive::dllexport]
pub fn GetCharABCWidthsA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("gdi32!GetCharABCWidthsA", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn GetCurrentObject(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("gdi32!GetCurrentObject", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn GetDIBits(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
    a6: u32,
) -> u32 {
    crate::unimplemented_call!("gdi32!GetDIBits", 0x0u32, a0, a1, a2, a3, a4, a5, a6)
}

#[win32_derive::dllexport]
pub fn GetICMProfileW(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("gdi32!GetICMProfileW", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn GetRegionData(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("gdi32!GetRegionData", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn RectInRegion(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("gdi32!RectInRegion", 0x0u32, a0, a1)
}

// Wine: dlls/win32u/painting.c NtGdiRectangle (not implemented here: unimplemented_call logs it)
#[win32_derive::dllexport]
pub fn Rectangle(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("gdi32!Rectangle", 0x0u32, a0, a1, a2, a3, a4)
}
