//! A DC's clip box and visibility tests, its saved states, and Escape. DCs here have no clip
//! region: what is visible is the bitmap's area (Wine: dlls/win32u/clipping.c with no clip or
//! meta region, the DC's vis_rect). The strict import gate flagged them (Hitman: Blood Money's
//! encvag.dll, MFC code).
// provenance-default: wine-informed dlls/win32u/clipping.c, dlls/win32u/dc.c, dlls/gdi32/dc.c

use runtime::Context;

use crate::{
    Ptr, RECT,
    gdi32::{self, HDC},
};

/// The visible area of `hdc`'s bitmap (device units), None for an unknown DC.
fn vis_rect(hdc: HDC) -> Option<RECT> {
    let gdi = gdi32::lock();
    let b = &gdi.dcs.get(hdc)?.bitmap.1;
    Some(RECT {
        left: 0,
        top: 0,
        right: i32::try_from(b.width).unwrap_or(i32::MAX),
        bottom: i32::try_from(b.height).unwrap_or(i32::MAX),
    })
}

/// Wine: dlls/win32u/clipping.c NtGdiGetAppClipBox: with no clip region, the DC's visible
/// rectangle and SIMPLEREGION (ERROR when it is empty, or for an unknown DC). (The mapping mode
/// isn't applied: device units.)
#[win32_derive::dllexport]
pub fn GetClipBox(ctx: &mut Context, hdc: HDC, lprect: Ptr<RECT>) -> i32 {
    let Some(r) = vis_rect(hdc) else {
        return gdi32::RGN_ERROR;
    };
    if lprect.write(&mut ctx.memory, r).is_none() {
        crate::guest::bad_pointer("GetClipBox", lprect.addr);
        return gdi32::RGN_ERROR;
    }
    if r.left >= r.right || r.top >= r.bottom {
        gdi32::RGN_ERROR
    } else {
        gdi32::SIMPLEREGION
    }
}

/// Wine: dlls/win32u/clipping.c NtGdiPtVisible: whether the point is in the visible area.
#[win32_derive::dllexport]
pub fn PtVisible(_ctx: &mut Context, hdc: HDC, x: i32, y: i32) -> bool {
    vis_rect(hdc).is_some_and(|r| r.left <= x && x < r.right && r.top <= y && y < r.bottom)
}

/// Wine: dlls/win32u/clipping.c NtGdiRectVisible: whether the rectangle (put in order) overlaps
/// the visible area.
#[win32_derive::dllexport]
pub fn RectVisible(ctx: &mut Context, hdc: HDC, lprect: Ptr<RECT>) -> bool {
    let (Some(v), Some(r)) = (vis_rect(hdc), lprect.read(&ctx.memory)) else {
        return false;
    };
    let (l, rt) = (r.left.min(r.right), r.left.max(r.right));
    let (t, b) = (r.top.min(r.bottom), r.top.max(r.bottom));
    l < v.right && v.left < rt && t < v.bottom && v.top < b
}

/// SaveDC levels by DC (Wine: dc->attr->save_level).
static SAVE_LEVELS: std::sync::Mutex<Vec<(HDC, i32)>> = std::sync::Mutex::new(Vec::new());

fn levels() -> std::sync::MutexGuard<'static, Vec<(HDC, i32)>> {
    SAVE_LEVELS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Wine: dlls/win32u/dc.c NtGdiSaveDC: the new save level (0 for an unknown DC). The state
/// itself isn't kept (faked: RestoreDC doesn't bring the DC's objects or attributes back).
#[win32_derive::dllexport]
pub fn SaveDC(_ctx: &mut Context, hdc: HDC) -> i32 {
    if gdi32::lock().dcs.get(hdc).is_none() {
        return 0;
    }
    crate::faked::faked!(
        "gdi32",
        "SaveDC/RestoreDC: the levels are counted, the DC's state isn't saved or restored"
    );
    let mut l = levels();
    match l.iter_mut().find(|(h, _)| *h == hdc) {
        Some((_, n)) => {
            *n = n.saturating_add(1);
            *n
        }
        None => {
            l.push((hdc, 1));
            1
        }
    }
}

/// Wine: dlls/win32u/dc.c NtGdiRestoreDC: FALSE for an unknown DC, a level of 0 or one past
/// the saved ones (a negative level counts back from the latest); else the level becomes the
/// one before it. (The state isn't restored: SaveDC.)
#[win32_derive::dllexport]
pub fn RestoreDC(_ctx: &mut Context, hdc: HDC, level: i32) -> bool {
    if gdi32::lock().dcs.get(hdc).is_none() {
        return false;
    }
    let mut l = levels();
    let saved = l.iter().find(|(h, _)| *h == hdc).map_or(0, |&(_, n)| n);
    if level == 0 || level.unsigned_abs() > saved.unsigned_abs() {
        return false;
    }
    let to = if level < 0 {
        saved.saturating_add(level)
    } else {
        level.saturating_sub(1)
    };
    l.retain(|(h, _)| *h != hdc);
    if to > 0 {
        l.push((hdc, to));
    }
    true
}

/// Wine: dlls/gdi32/dc.c Escape -> ExtEscape: the display driver supports no escape here, so 0
/// (faked: QUERYESCSUPPORT and the printer escapes are all "not supported").
#[win32_derive::dllexport]
pub fn Escape(
    _ctx: &mut Context,
    _hdc: HDC,
    _code: i32,
    _cjIn: i32,
    _pvIn: u32,
    _pvOut: u32,
) -> i32 {
    crate::faked::faked!("gdi32", "Escape: no escape is supported (0)");
    0
}
