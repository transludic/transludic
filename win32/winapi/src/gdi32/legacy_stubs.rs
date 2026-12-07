//! gdi32 functions only statically linked MFC (printing, mapping modes, clipping) reaches:
//! reported, and failed or succeeded without effect.

use runtime::Context;

#[win32_derive::dllexport]
pub fn CreateRectRgnIndirect(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("gdi32!CreateRectRgnIndirect", 0x0u32, a0)
}

#[win32_derive::dllexport]
pub fn DPtoLP(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("gdi32!DPtoLP", 0x1u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn EndDoc(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("gdi32!EndDoc", 0x0u32, a0)
}

#[win32_derive::dllexport]
pub fn EndPage(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("gdi32!EndPage", 0x0u32, a0)
}

#[win32_derive::dllexport]
pub fn Escape(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("gdi32!Escape", 0x0u32, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport]
pub fn ExcludeClipRect(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("gdi32!ExcludeClipRect", 0x1u32, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport]
pub fn GetBkColor(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("gdi32!GetBkColor", 0xffffffu32, a0)
}

#[win32_derive::dllexport]
pub fn GetCharWidthA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("gdi32!GetCharWidthA", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn GetClipBox(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("gdi32!GetClipBox", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn IntersectClipRect(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("gdi32!IntersectClipRect", 0x1u32, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport]
pub fn OffsetViewportOrgEx(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("gdi32!OffsetViewportOrgEx", 0x1u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn PtVisible(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("gdi32!PtVisible", 0x1u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn RectVisible(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("gdi32!RectVisible", 0x1u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn RestoreDC(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("gdi32!RestoreDC", 0x1u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn SaveDC(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("gdi32!SaveDC", 0x1u32, a0)
}

#[win32_derive::dllexport]
pub fn ScaleViewportExtEx(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
) -> u32 {
    crate::unimplemented_call!("gdi32!ScaleViewportExtEx", 0x1u32, a0, a1, a2, a3, a4, a5)
}

#[win32_derive::dllexport]
pub fn ScaleWindowExtEx(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
) -> u32 {
    crate::unimplemented_call!("gdi32!ScaleWindowExtEx", 0x1u32, a0, a1, a2, a3, a4, a5)
}

#[win32_derive::dllexport]
pub fn SelectClipRgn(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("gdi32!SelectClipRgn", 0x1u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn SetMapMode(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("gdi32!SetMapMode", 0x1u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn SetRectRgn(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("gdi32!SetRectRgn", 0x1u32, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport]
pub fn SetViewportExtEx(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("gdi32!SetViewportExtEx", 0x1u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn SetViewportOrgEx(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("gdi32!SetViewportOrgEx", 0x1u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn SetWindowExtEx(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("gdi32!SetWindowExtEx", 0x1u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn StartDocA(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("gdi32!StartDocA", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn StartPage(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("gdi32!StartPage", 0x0u32, a0)
}

#[win32_derive::dllexport]
pub fn StretchDIBits(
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
) -> u32 {
    crate::unimplemented_call!(
        "gdi32!StretchDIBits",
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
        a12
    )
}
