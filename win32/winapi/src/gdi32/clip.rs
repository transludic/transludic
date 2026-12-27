//! A DC's clip box and visibility tests, its saved states, and Escape. DCs here have no clip
//! region: what is visible is the bitmap's area (Wine: dlls/win32u/clipping.c with no clip or
//! meta region, the DC's vis_rect). The strict import gate flagged them (Hitman: Blood Money's
//! encvag.dll, MFC code).
// provenance-default: wine-informed dlls/win32u/clipping.c, dlls/win32u/dc.c, dlls/gdi32/dc.c

use runtime::Context;

use crate::{
    POINT, Ptr, RECT,
    gdi32::{self, HDC},
};

/// The visible area of `hdc` (device units), None for an unknown DC: a memory DC's bitmap; a
/// window DC's client area (GetClientRect's); a display DC's (GetDC(NULL), CreateDC("DISPLAY"))
/// screen. (Wine: the DC's vis_rect, set by the window or the device.)
pub(crate) fn vis_rect(hdc: HDC) -> Option<RECT> {
    vis_rect_of(hdc, true)
}

/// The DC's whole visible rectangle, before user32's DCE cuts it (BeginPaint's update box, a
/// GetDCEx region): what a right-to-left layout mirrors across. Wine: dlls/win32u/dce.c
/// update_visible_region sets the DC's vis_rect to the whole client (window) rectangle
/// (set_visible_region's win_rect); the update area only cuts the visible region, and
/// dlls/win32u/dc.c construct_window_to_viewport mirrors across vis_rect.
pub(crate) fn mirror_width(hdc: HDC) -> i32 {
    vis_rect_of(hdc, false).map_or(0, |r| r.right.wrapping_sub(r.left))
}

fn vis_rect_of(hdc: HDC, dce_cut: bool) -> Option<RECT> {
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
        // gdi32::lock() was dropped above so acquiring user32::lock() (rank 35)
        // never nests under gdi32::STATE (rank 36).
        // GetClientRect's rectangle: the host window's follows its host size (a DirectDraw
        // display-mode change), not the window table's.
        let client = crate::user32::client_rect_of(crate::user32::HWND::from_raw(hwnd));
        // Cut by user32's DCE (BeginPaint's update box, a GetDCEx region, CS_PARENTDC).
        if !dce_cut {
            return Some(client);
        }
        return Some(crate::user32::dce::vis_rect(hdc, client).unwrap_or(client));
    }
    Some(full(w, h))
}

/// Wine: dlls/gdi32/dc.c GetDCOrgEx: the top-left of the DC's vis_rect on the screen. A memory
/// or display DC's is (0, 0); a window DC's is its client area's screen position (vis_rect
/// above is the client area's, GetWindowDC's too: no window-rect origin). FALSE for an unknown DC (get_dc_attr: ERROR_INVALID_HANDLE),
/// a WMF DC (its handle isn't NTGDI_OBJ_DC, so get_dc_attr refuses it the same way; an EMF DC is
/// one) or a NULL point.
#[win32_derive::dllexport(nolock)]
pub fn GetDCOrgEx(ctx: &mut Context, hdc: HDC, lpPoint: u32) -> bool {
    // (Wine checks the point first: a NULL one is FALSE with no last error.)
    if lpPoint == 0 {
        return false;
    }
    if super::metafile::meta_kind(hdc) == Some(super::metafile::MetaKind::Wmf) {
        crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    }
    let Some(hwnd) = gdi32::lock()
        .dcs
        .get(hdc)
        .map(|dc| if dc.display { 0 } else { dc.hwnd })
    else {
        crate::kernel32::set_last_error(6);
        return false;
    };
    let (x, y) = if hwnd == 0 {
        (0, 0)
    } else {
        crate::user32::client_offset(hwnd).unwrap_or((0, 0))
    };
    let ptr = Ptr::<POINT>::new(lpPoint);
    if ptr.write(&mut ctx.memory, POINT { x, y }).is_none() {
        crate::guest::bad_pointer("GetDCOrgEx", lpPoint);
        return false;
    }
    true
}

/// Logical point `p` of `hdc` in device units (None for an unknown DC).
fn to_device(hdc: HDC, p: POINT) -> Option<POINT> {
    Some(gdi32::lock().dcs.get(hdc)?.mapping.lp_to_dp(p))
}

/// Wine: dlls/win32u/clipping.c NtGdiGetAppClipBox: ERROR for an unknown DC. With a clip
/// region (clip_region.rs) its bounding box and type; without one the DC's visible rectangle
/// and SIMPLEREGION (ERROR when it is empty, but NULLREGION for a window DC: its visible
/// region's NtGdiGetRgnBox). Either way NULLREGION when that box misses the visible rectangle.
/// The box is returned in logical units (dp_to_lp).
#[win32_derive::dllexport(nolock)]
pub fn GetClipBox(ctx: &mut Context, hdc: HDC, lprect: Ptr<RECT>) -> i32 {
    // A WMF DC isn't a device context to win32u (NtGdiGetAppClipBox: get_dc_ptr fails): ERROR,
    // the rectangle untouched.
    if super::metafile::meta_kind(hdc) == Some(super::metafile::MetaKind::Wmf) {
        return gdi32::RGN_ERROR;
    }
    let Some(v) = vis_rect(hdc) else {
        return gdi32::RGN_ERROR;
    };
    let (mut r, mut kind) = match gdi32::dc_clip(hdc) {
        Some(clip) => (clip.bounds(), gdi32::region_type(&clip)),
        None if v.left >= v.right || v.top >= v.bottom => {
            let window_dc = gdi32::lock()
                .dcs
                .get(hdc)
                .is_some_and(|dc| dc.hwnd != 0 && !dc.display);
            let kind = if window_dc {
                gdi32::NULLREGION
            } else {
                gdi32::RGN_ERROR
            };
            (v, kind)
        }
        None => (v, gdi32::SIMPLEREGION),
    };
    // get_dc_device_rect: the device rectangle (here the visible one) when it isn't empty;
    // intersect_rect with it whatever the result so far, ERROR included (issue 1432).
    if v.left < v.right && v.top < v.bottom {
        let i = RECT {
            left: r.left.max(v.left),
            top: r.top.max(v.top),
            right: r.right.min(v.right),
            bottom: r.bottom.min(v.bottom),
        };
        // (Wine keeps the crossed rectangle intersect_rect leaves when they miss.)
        if i.left >= i.right || i.top >= i.bottom {
            kind = gdi32::NULLREGION;
        }
        r = i;
    }
    let mapping = gdi32::lock().dcs.get(hdc).map(|dc| dc.mapping.clone());
    if let Some(m) = mapping {
        // Wine: NtGdiGetAppClipBox: under LAYOUT_RTL the edges swap, one left (left = right - 1,
        // right = left - 1), so the mirrored mapping puts them back in order.
        if m.layout & gdi32::LAYOUT_RTL != 0 {
            (r.left, r.right) = (r.right.wrapping_sub(1), r.left.wrapping_sub(1));
        }
        let a = m.dp_to_lp(POINT {
            x: r.left,
            y: r.top,
        });
        let b = m.dp_to_lp(POINT {
            x: r.right,
            y: r.bottom,
        });
        if let (Some(a), Some(b)) = (a, b) {
            r = RECT {
                left: a.x,
                top: a.y,
                right: b.x,
                bottom: b.y,
            };
        }
    }
    if lprect.write(&mut ctx.memory, r).is_none() {
        crate::guest::bad_pointer("GetClipBox", lprect.addr);
        return gdi32::RGN_ERROR;
    }
    kind
}

/// Wine: dlls/win32u/clipping.c NtGdiPtVisible: the point (logical units) in the visible area
/// and, with a clip region, in it.
#[win32_derive::dllexport(nolock)]
pub fn PtVisible(_ctx: &mut Context, hdc: HDC, x: i32, y: i32) -> bool {
    let Some(p) = to_device(hdc, POINT { x, y }) else {
        return false;
    };
    let in_vis = vis_rect(hdc)
        .is_some_and(|r| r.left <= p.x && p.x < r.right && r.top <= p.y && p.y < r.bottom);
    in_vis && gdi32::dc_clip(hdc).is_none_or(|c| c.contains(p.x, p.y))
}

/// Wine: dlls/win32u/clipping.c NtGdiRectVisible: whether the rectangle (logical units, put
/// in order) overlaps the visible area and, with a clip region, the region (RectInRegion).
#[win32_derive::dllexport(nolock)]
pub fn RectVisible(ctx: &mut Context, hdc: HDC, lprect: Ptr<RECT>) -> bool {
    let (Some(v), Some(r)) = (vis_rect(hdc), lprect.read(&ctx.memory)) else {
        return false;
    };
    let (Some(a), Some(b)) = (
        to_device(
            hdc,
            POINT {
                x: r.left,
                y: r.top,
            },
        ),
        to_device(
            hdc,
            POINT {
                x: r.right,
                y: r.bottom,
            },
        ),
    ) else {
        return false;
    };
    // (Put in order; an empty rectangle is never visible: Wine's intersect_rect.)
    let (l, rt) = (a.x.min(b.x), a.x.max(b.x));
    let (t, bt) = (a.y.min(b.y), a.y.max(b.y));
    let in_vis = l < rt && t < bt && l < v.right && v.left < rt && t < v.bottom && v.top < bt;
    in_vis
        && gdi32::dc_clip(hdc).is_none_or(|c| {
            !c.combine(
                &crate::region::Region::from_rect_ordered(RECT {
                    left: l,
                    top: t,
                    right: rt,
                    bottom: bt,
                }),
                crate::region::RgnOp::And,
            )
            .rects
            .is_empty()
        })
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
    gdi32::forget_dc_clip(hdc);
}

/// Wine: dlls/win32u/dc.c NtGdiSaveDC: the new save level (0 for an unknown DC). The DC's
/// objects, attributes (DC::save_state) and clip region are kept; its palette and path aren't
/// (faked).
#[win32_derive::dllexport(nolock)]
pub fn SaveDC(_ctx: &mut Context, hdc: HDC) -> i32 {
    // Wine: dlls/gdi32/dc.c SaveDC: a WMF DC records META_SAVEDC and answers TRUE (metadc.c
    // METADC_SaveDC); an EMF DC records EMR_SAVEDC, then saves (emfdc.c EMFDC_SaveDC).
    use super::metafile as mf;
    if let Some(r) = mf::record_setter(hdc, (mf::META_SAVEDC, &[]), (mf::EMR_SAVEDC, &[])) {
        return r as i32;
    }
    match gdi32::lock().dcs.get_mut(hdc) {
        Some(dc) => dc.save_state(),
        None => {
            crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
            return 0;
        }
    }
    crate::faked::faked!(
        "gdi32",
        "SaveDC/RestoreDC: the DC's palette and path aren't saved or restored"
    );
    gdi32::save_clip(hdc);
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
/// one before it, and the state saved with that level comes back (DC::restore_state, the clip
/// region).
#[win32_derive::dllexport(nolock)]
pub fn RestoreDC(_ctx: &mut Context, hdc: HDC, level: i32) -> bool {
    use super::metafile as mf;
    // Wine: dlls/gdi32/dc.c RestoreDC: a WMF DC records META_RESTOREDC and answers TRUE (metadc.c
    // METADC_RestoreDC).
    let kind = mf::meta_kind(hdc);
    if matches!(kind, Some(mf::MetaKind::Wmf)) {
        return mf::record_setter(hdc, (mf::META_RESTOREDC, &[level as u16]), (0, &[])).is_some();
    }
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
    drop(l);
    // Wine: dlls/gdi32/emfdc.c EMFDC_RestoreDC: an EMF DC records EMR_RESTOREDC, the level
    // relative to the current one (a negative level as it is).
    if matches!(kind, Some(mf::MetaKind::Emf)) {
        let rel = if level < 0 {
            level
        } else {
            level.saturating_sub(saved).saturating_sub(1)
        };
        // (Recorded after the levels' lock is let go: record_setter takes gdi32's.)
        mf::record_setter(hdc, (0, &[]), (mf::EMR_RESTOREDC, &[rel as u32]));
    }
    let to = usize::try_from(to).unwrap_or(0);
    {
        let mut guard = gdi32::lock();
        let state = &mut *guard;
        let objects = &state.objects;
        if let Some(dc) = state.dcs.get_mut(hdc) {
            // A null handle is the DC's default (stock) object; others must still exist.
            dc.restore_state(to, |h| h.is_null() || objects.get(h).is_some());
        }
    }
    gdi32::restore_clip(hdc, to);
    true
}

/// Escape: no escape is supported here, 0 (faked). Wine (dlls/gdi32/dc.c Escape) answers
/// QUERYESCSUPPORT for the printer escapes and fills GETPHYSPAGESIZE, GETPRINTINGOFFSET and
/// GETSCALINGFACTOR from GetDeviceCaps before ExtEscape: none of that is done.
#[win32_derive::dllexport(nolock)]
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

/// ExtEscape: validates the DC and returns 0 (no driver escapes supported, faked).
// Wine: dlls/gdi32/dc.c ExtEscape -> dlls/win32u/dc.c NtGdiExtEscape
#[win32_derive::dllexport]
pub fn ExtEscape(
    _ctx: &mut Context,
    hdc: HDC,
    iEscape: i32,
    _cjInput: i32,
    _lpInData: u32,
    _cjOutput: i32,
    _lpOutData: u32,
) -> i32 {
    const QUERYESCSUPPORT: i32 = 8;
    if gdi32::lock().dcs.get(hdc).is_none() {
        return 0;
    }
    if iEscape != QUERYESCSUPPORT {
        crate::faked::faked!("gdi32", "ExtEscape: no driver escape is supported (0)");
    }
    0
}
