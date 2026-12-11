// provenance-begin: wine-data/fact dlls/gdi32/gdi32.spec (export names, argument counts) (borderline: see plans/PROVENANCE_INVENTORY.md)
//! gdi32 functions only statically linked MFC (printing, mapping modes, clipping) reaches:
//! reported, and failed or succeeded without effect.

use runtime::Context;

#[win32_derive::dllexport]
pub fn CreateRectRgnIndirect(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("gdi32!CreateRectRgnIndirect", 0x0u32, a0)
}

#[win32_derive::dllexport]
pub fn ExcludeClipRect(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("gdi32!ExcludeClipRect", 0x1u32, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport]
pub fn IntersectClipRect(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("gdi32!IntersectClipRect", 0x1u32, a0, a1, a2, a3, a4)
}

// Wine: dlls/gdi32/dc.c SelectClipRgn (not implemented here: unimplemented_call reports it)
#[win32_derive::dllexport]
pub fn SelectClipRgn(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("gdi32!SelectClipRgn", 0x1u32, a0, a1)
}
// provenance-end
