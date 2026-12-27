//! Ellipse and Polygon (CryScriptSystem.dll's imports): nothing is drawn (faked), as
//! refusals.rs Rectangle; the DC and the arguments are checked as Wine does.
// provenance-default: wine-informed

use runtime::Context;

use crate::gdi32::{self, HDC};

fn known_dc(hdc: HDC) -> bool {
    gdi32::lock().dcs.get(hdc).is_some()
}

/// Wine: dlls/win32u/painting.c NtGdiEllipse -> dibdrv/graphics.c dibdrv_Ellipse (the pen's
/// outline and the brush's fill of the ellipse in the rect): an unknown DC is FALSE, anything
/// else TRUE. Nothing is drawn here (faked), and no bounds are added (bounds.rs's faked line).
#[win32_derive::dllexport(nolock)]
pub fn Ellipse(_ctx: &mut Context, hdc: HDC, left: i32, top: i32, right: i32, bottom: i32) -> bool {
    if !known_dc(hdc) {
        return false;
    }
    crate::faked::faked!(
        "gdi32",
        "Ellipse: nothing drawn (neither the pen's outline nor the brush's fill)"
    );
    true
}

/// Wine: dlls/gdi32/dc.c Polygon -> NtGdiPolyPolyDraw(NtGdiPolyPolygon) -> dibdrv/graphics.c
/// dibdrv_PolyPolygon: an unknown DC is FALSE, and so is a polygon of fewer than 2 points;
/// otherwise TRUE. Nothing is drawn here (faked); points that can't be read are FALSE (Wine
/// faults).
#[win32_derive::dllexport(nolock)]
pub fn Polygon(ctx: &mut Context, hdc: HDC, points: u32, count: i32) -> bool {
    if !known_dc(hdc) || count < 2 {
        return false;
    }
    let len = (count as u32).saturating_mul(8) as usize;
    if crate::guest::user_bytes(&ctx.memory, points, len).is_none() {
        crate::guest::bad_pointer("Polygon", points);
        return false;
    }
    crate::faked::faked!(
        "gdi32",
        "Polygon: nothing drawn (neither the pen's outline nor the brush's fill)"
    );
    true
}
