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
pub fn CreateFontA(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
    a6: u32,
    a7: u32,
    a8: u32,
    a9: u32,
    a10: u32,
    a11: u32,
    a12: u32,
    a13: u32,
) -> u32 {
    crate::unimplemented_call!(
        "gdi32!CreateFontA",
        0x0u32,
        a0,
        a1,
        a2,
        a3,
        a4,
        a5,
        a6,
        a7,
        a8,
        a9,
        a10,
        a11,
        a12,
        a13
    )
}

#[win32_derive::dllexport]
pub fn CreateFontIndirectA(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("gdi32!CreateFontIndirectA", 0x0u32, a0)
}

#[win32_derive::dllexport]
pub fn CreateFontIndirectW(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("gdi32!CreateFontIndirectW", 0x0u32, a0)
}

#[win32_derive::dllexport]
pub fn CreatePalette(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("gdi32!CreatePalette", 0x0u32, a0)
}

#[win32_derive::dllexport]
pub fn CreateRectRgn(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("gdi32!CreateRectRgn", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn ExtTextOutW(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
    a6: u32,
    a7: u32,
) -> u32 {
    crate::unimplemented_call!("gdi32!ExtTextOutW", 0x0u32, a0, a1, a2, a3, a4, a5, a6, a7)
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
pub fn GetPaletteEntries(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("gdi32!GetPaletteEntries", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn GetRegionData(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("gdi32!GetRegionData", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn GetTextExtentExPointA(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
    a6: u32,
) -> u32 {
    crate::unimplemented_call!(
        "gdi32!GetTextExtentExPointA",
        0x0u32,
        a0,
        a1,
        a2,
        a3,
        a4,
        a5,
        a6
    )
}

#[win32_derive::dllexport]
pub fn GetTextMetricsA(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("gdi32!GetTextMetricsA", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn GetTextMetricsW(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("gdi32!GetTextMetricsW", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn RealizePalette(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("gdi32!RealizePalette", 0x0u32, a0)
}

#[win32_derive::dllexport]
pub fn RectInRegion(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("gdi32!RectInRegion", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn Rectangle(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("gdi32!Rectangle", 0x0u32, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport]
pub fn SelectPalette(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("gdi32!SelectPalette", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn SetPaletteEntries(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("gdi32!SetPaletteEntries", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn SetTextAlign(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("gdi32!SetTextAlign", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn TextOutA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("gdi32!TextOutA", 0x0u32, a0, a1, a2, a3, a4)
}
