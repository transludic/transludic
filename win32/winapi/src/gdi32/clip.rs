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

/// The visible area of `hdc` (device units), None for an unknown DC: a memory DC's bitmap; a
/// window DC's client area (GetClientRect's); a display DC's (GetDC(NULL), CreateDC("DISPLAY"))
/// screen. (Wine: the DC's vis_rect, set by the window or the device.)
fn vis_rect(hdc: HDC) -> Option<RECT> {
    let (hwnd, display, w, h) = {
        let gdi = gdi32::lock();
        let dc = gdi.dcs.get(hdc)?;
        let b = &dc.bitmap.1;
        (dc.hwnd, dc.display, b.width, b.height)
    };
    let full = |w: u32, h: u32| RECT {
        left: 0,
        top: 0,
        right: i32::try_from(w).unwrap_or(i32::MAX),
        bottom: i32::try_from(h).unwrap_or(i32::MAX),
    };
    if display || hwnd == crate::user32::DESKTOP_HWND {
        let (sw, sh) = crate::user32::screen();
        return Some(full(sw, sh));
    }
    if hwnd != 0 {
        // GetClientRect's rectangle: the host window's follows its host size (a DirectDraw
        // display-mode change), not the window table's.
        return Some(crate::user32::client_rect_of(
            crate::user32::HWND::from_raw(hwnd),
        ));
    }
    Some(full(w, h))
}

/// Wine: dlls/win32u/clipping.c NtGdiGetAppClipBox: with no clip region, the DC's visible
/// rectangle and SIMPLEREGION. When it is empty: a window DC's visible region gives NULLREGION
/// (NtGdiGetRgnBox), another DC's empty vis_rect ERROR; ERROR for an unknown DC. (The mapping
/// mode isn't applied: device units.)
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
        let window_dc = gdi32::lock()
            .dcs
            .get(hdc)
            .is_some_and(|dc| dc.hwnd != 0 && !dc.display);
        if window_dc {
            gdi32::NULLREGION
        } else {
            gdi32::RGN_ERROR
        }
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
    // (Put in order; an empty rectangle is never visible: Wine's intersect_rect.)
    let (l, rt) = (r.left.min(r.right), r.left.max(r.right));
    let (t, b) = (r.top.min(r.bottom), r.top.max(r.bottom));
    l < rt && t < b && l < v.right && v.left < rt && t < v.bottom && v.top < b
}

/// SaveDC levels by DC (Wine: dc->attr->save_level).
static SAVE_LEVELS: std::sync::Mutex<Vec<(HDC, i32)>> = std::sync::Mutex::new(Vec::new());

fn levels() -> std::sync::MutexGuard<'static, Vec<(HDC, i32)>> {
    SAVE_LEVELS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A deleted or released DC's save level goes with it.
pub(crate) fn forget_dc_levels(hdc: HDC) {
    levels().retain(|(h, _)| *h != hdc);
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

/// Escape: no escape is supported here, 0 (faked). Wine (dlls/gdi32/dc.c Escape) answers
/// QUERYESCSUPPORT for the printer escapes and fills GETPHYSPAGESIZE, GETPRINTINGOFFSET and
/// GETSCALINGFACTOR from GetDeviceCaps before ExtEscape: none of that is done.
#[win32_derive::dllexport]
pub fn Escape(
    _ctx: &mut Context,
    _hdc: HDC,
    _code: i32,
    _cjIn: i32,
    _pvIn: u32,
    _pvOut: u32,
) -> i32 {
    crate::faked::faked!(
        "gdi32",
        "Escape: no escape is supported (0), not even Wine's QUERYESCSUPPORT and page-size answers"
    );
    0
}
