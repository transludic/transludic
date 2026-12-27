// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// SetMetaRgn follows Wine's dlls/win32u/clipping.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/win32u/clipping.c:
//   Copyright 1993 Alexandre Julliard
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! A DC's clip region (Wine: dc->hClipRgn, device units): SelectClipRgn, ExtSelectClipRgn,
//! IntersectClipRect, ExcludeClipRect, OffsetClipRgn, GetClipRgn, with SaveDC/RestoreDC
//! keeping it. GetClipBox, PtVisible and RectVisible (clip.rs) see it, and drawing clips to it
//! through draw_clip.rs (the writers that don't yet log faked!). The Longest Journey's MFC (CDC)
//! reaches these.
// provenance-default: wine-informed dlls/win32u/clipping.c, dlls/gdi32/dc.c, dlls/gdi32/objects.c

use std::sync::{Mutex, MutexGuard, PoisonError};

use runtime::Context;

use crate::{
    POINT, Ptr, RECT,
    gdi32::{self, HDC, HGDIOBJ, Object},
    region::{Region, RgnOp},
};

/// ExtSelectClipRgn's modes (wingdi.h RGN_AND..RGN_COPY).
const RGN_AND: i32 = 1;
const RGN_DIFF: i32 = 4;
const RGN_COPY: i32 = 5;

/// One DC's clip and meta regions and the ones SaveDC kept (index n: the regions when level
/// n + 1 was saved).
struct ClipState {
    hdc: HDC,
    clip: Option<Region>,
    meta: Option<Region>,
    saved: Vec<(Option<Region>, Option<Region>)>,
}

static CLIPS: Mutex<Vec<ClipState>> = Mutex::new(Vec::new());

fn clips() -> MutexGuard<'static, Vec<ClipState>> {
    CLIPS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `hdc`'s raw clip region (`dc->hClipRgn`, device units), without the meta region.
fn raw_clip(hdc: HDC) -> Option<Region> {
    clips()
        .iter()
        .find(|c| c.hdc == hdc)
        .and_then(|c| c.clip.clone())
}

/// `hdc`'s meta region (`dc->hMetaRgn`, device units).
fn raw_meta(hdc: HDC) -> Option<Region> {
    clips()
        .iter()
        .find(|c| c.hdc == hdc)
        .and_then(|c| c.meta.clone())
}

/// `hdc`'s effective API clip region (`hClipRgn` intersected with `hMetaRgn`, device units),
/// None when neither is set (clipped to its surface only).
pub(crate) fn dc_clip(hdc: HDC) -> Option<Region> {
    let all = clips();
    let state = all.iter().find(|c| c.hdc == hdc)?;
    match (&state.clip, &state.meta) {
        (Some(c), Some(m)) => Some(c.combine(m, RgnOp::And)),
        (Some(c), None) => Some(c.clone()),
        (None, Some(m)) => Some(m.clone()),
        (None, None) => None,
    }
}

fn set_clip(hdc: HDC, clip: Option<Region>) {
    let mut all = clips();
    match all.iter_mut().find(|c| c.hdc == hdc) {
        Some(c) => c.clip = clip,
        None if clip.is_some() => all.push(ClipState {
            hdc,
            clip,
            meta: None,
            saved: Vec::new(),
        }),
        None => {}
    }
}

/// Updates `hdc`'s clip region and returns `(effective_region_type, has_meta)` where the
/// effective region is `clip & meta` when a meta region is set.
fn set_clip_and_type(hdc: HDC, clip: Option<Region>) -> (i32, bool) {
    let mut all = clips();
    match all.iter_mut().find(|c| c.hdc == hdc) {
        Some(c) => {
            c.clip = clip;
            let has_meta = c.meta.is_some();
            let kind = match (&c.clip, &c.meta) {
                (Some(cl), Some(m)) => gdi32::region_type(&cl.combine(m, RgnOp::And)),
                (Some(cl), None) => gdi32::region_type(cl),
                (None, Some(m)) => gdi32::region_type(m),
                (None, None) => gdi32::SIMPLEREGION,
            };
            (kind, has_meta)
        }
        None => {
            let kind = clip
                .as_ref()
                .map_or(gdi32::SIMPLEREGION, gdi32::region_type);
            if clip.is_some() {
                all.push(ClipState {
                    hdc,
                    clip,
                    meta: None,
                    saved: Vec::new(),
                });
            }
            (kind, false)
        }
    }
}

/// SaveDC: the clip and meta regions are kept with the new level.
pub(crate) fn save_clip(hdc: HDC) {
    let mut all = clips();
    match all.iter_mut().find(|c| c.hdc == hdc) {
        Some(c) => {
            let cur = (c.clip.clone(), c.meta.clone());
            c.saved.push(cur);
        }
        None => all.push(ClipState {
            hdc,
            clip: None,
            meta: None,
            saved: vec![(None, None)],
        }),
    }
}

/// RestoreDC back to `level` (0: none left): the clip and meta regions saved with level
/// `level` + 1 come back. Wine: dlls/win32u/dc.c NtGdiRestoreDC (restore_dc_state's hClipRgn,
/// hMetaRgn).
pub(crate) fn restore_clip(hdc: HDC, level: usize) {
    let mut all = clips();
    if let Some(c) = all.iter_mut().find(|c| c.hdc == hdc) {
        if let Some((clip, meta)) = c.saved.get(level).cloned() {
            c.clip = clip;
            c.meta = meta;
        }
        c.saved.truncate(level);
    }
}

/// A deleted or released DC's clip region goes with it.
pub(crate) fn forget_dc_clip(hdc: HDC) {
    clips().retain(|c| c.hdc != hdc);
}

/// The region a DC without a clip region starts from: its surface (Wine:
/// create_default_clip_region, the device rectangle).
fn default_clip(hdc: HDC) -> Region {
    gdi32::vis_rect(hdc).map_or_else(Region::empty, Region::from_rect_ordered)
}

fn region_of(h: HGDIOBJ) -> Option<Region> {
    match gdi32::lock().objects.get(h) {
        Some(Object::Region(r)) => Some(r.clone()),
        _ => None,
    }
}

fn rgn_op(mode: i32) -> Option<RgnOp> {
    Some(match mode {
        RGN_AND => RgnOp::And,
        2 => RgnOp::Or,
        3 => RgnOp::Xor,
        RGN_DIFF => RgnOp::Diff,
        _ => return None,
    })
}

/// SelectObject of a region (Wine: dlls/gdi32/objects.c SelectObject ->
/// NtGdiExtSelectClipRgn(RGN_COPY)): it becomes the clip region; its type. (Called with the
/// GDI state locked, so it only touches the clip table.) Under LAYOUT_RTL (`rtl_width`, the
/// DC's visible width) the region is mirrored first, as ExtSelectClipRgn does.
pub(crate) fn select_region(hdc: HDC, r: &Region, rtl_width: Option<i32>) -> HGDIOBJ {
    let clip = match rtl_width {
        Some(w) => r.mirror(w),
        None => r.clone(),
    };
    let (kind, _) = set_clip_and_type(hdc, Some(clip));
    HGDIOBJ::from_raw(kind as u32)
}

/// Wine: dlls/win32u/clipping.c NtGdiExtSelectClipRgn: ERROR for an unknown DC. A NULL
/// region with RGN_COPY removes the clip region (SIMPLEREGION); with another mode ERROR. Else
/// RGN_COPY copies the region, other modes combine it with the clip region (the DC's surface
/// when there is none); the result's type, or ERROR for a handle that isn't a region or an
/// unknown mode, which leave the clip region as it was (the default one if there was none).
/// Under LAYOUT_RTL the region is mirrored in the visible width first.
#[win32_derive::dllexport(nolock)]
pub fn ExtSelectClipRgn(_ctx: &mut Context, hdc: HDC, hrgn: HGDIOBJ, mode: i32) -> i32 {
    if gdi32::lock().dcs.get(hdc).is_none() {
        return gdi32::RGN_ERROR;
    }
    // Wine: dlls/gdi32/dc.c ExtSelectClipRgn: a WMF DC records it (METADC_ExtSelectClipRgn);
    // a region handle that isn't one is ERROR there too.
    let rgn = (!hrgn.is_null()).then(|| region_of(hrgn));
    if super::metafile::meta_kind(hdc) == Some(super::metafile::MetaKind::Wmf)
        && matches!(rgn, Some(None))
        && mode == RGN_COPY
    {
        return gdi32::RGN_ERROR;
    }
    if let Some(r) = super::metafile::record_select_clip(
        hdc,
        rgn.as_ref().and_then(Option::as_ref),
        mode,
        RGN_COPY,
    ) {
        return r;
    }
    if hrgn.is_null() {
        if mode != RGN_COPY {
            return gdi32::RGN_ERROR;
        }
        return set_clip_and_type(hdc, None).0;
    }
    // create_default_clip_region runs before NtGdiCombineRgn can fail, so a DC without a
    // clip region has the default one afterwards even when the call is ERROR (issue 1432).
    let current = raw_clip(hdc).unwrap_or_else(|| {
        let d = default_clip(hdc);
        set_clip(hdc, Some(d.clone()));
        d
    });
    let Some(mut rgn) = region_of(hrgn) else {
        return gdi32::RGN_ERROR;
    };
    if let Some(w) = rtl_width(hdc) {
        rgn = rgn.mirror(w);
    }
    let clip = if mode == RGN_COPY {
        rgn
    } else {
        let Some(op) = rgn_op(mode) else {
            return gdi32::RGN_ERROR;
        };
        current.combine(&rgn, op)
    };
    set_clip_and_type(hdc, Some(clip)).0
}

/// Wine: dlls/gdi32/dc.c SelectClipRgn: ExtSelectClipRgn with RGN_COPY.
#[win32_derive::dllexport(nolock)]
pub fn SelectClipRgn(ctx: &mut Context, hdc: HDC, hrgn: HGDIOBJ) -> i32 {
    ExtSelectClipRgn(ctx, hdc, hrgn, RGN_COPY)
}

/// The visible width a LAYOUT_RTL DC mirrors in; None for a left-to-right or unknown DC.
pub(crate) fn rtl_width(hdc: HDC) -> Option<i32> {
    let state = gdi32::lock();
    let m = &state.dcs.get(hdc)?.mapping;
    (m.layout & gdi32::LAYOUT_RTL != 0).then_some(m.vis_width)
}

/// Wine: dlls/win32u/clipping.c get_clip_rect: the logical rectangle in device units, as a
/// region (NtGdiCreateRectRgn puts it in order); under LAYOUT_RTL the mirrored edges move one
/// right (left = right + 1, right = left + 1). None for an unknown DC.
fn clip_rect(hdc: HDC, left: i32, top: i32, right: i32, bottom: i32) -> Option<Region> {
    let state = gdi32::lock();
    let m = &state.dcs.get(hdc)?.mapping;
    let a = m.lp_to_dp(POINT { x: left, y: top });
    let b = m.lp_to_dp(POINT {
        x: right,
        y: bottom,
    });
    let (l, r) = if m.layout & gdi32::LAYOUT_RTL != 0 {
        (b.x.wrapping_add(1), a.x.wrapping_add(1))
    } else {
        (a.x, b.x)
    };
    Some(Region::from_rect_ordered(RECT {
        left: l,
        top: a.y,
        right: r,
        bottom: b.y,
    }))
}

/// Wine: dlls/win32u/clipping.c NtGdiIntersectClipRect: ERROR for an unknown DC; the
/// rectangle (logical units) becomes the clip region when there is none (SIMPLEREGION), else
/// is intersected with it; the result's type.
#[win32_derive::dllexport(nolock)]
pub fn IntersectClipRect(
    _ctx: &mut Context,
    hdc: HDC,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
) -> i32 {
    // Wine: dlls/gdi32/dc.c IntersectClipRect: a WMF DC records it (METADC_IntersectClipRect).
    if let Some(r) = super::metafile::record_clip(
        hdc,
        "IntersectClipRect",
        (
            super::metafile::META_INTERSECTCLIPRECT,
            &[bottom as u16, right as u16, top as u16, left as u16],
        ),
    ) {
        return r;
    }
    let Some(rect) = clip_rect(hdc, left, top, right, bottom) else {
        return gdi32::RGN_ERROR;
    };
    let (clip, had_clip) = match raw_clip(hdc) {
        None => (rect, false),
        Some(c) => (c.combine(&rect, RgnOp::And), true),
    };
    let (kind, has_meta) = set_clip_and_type(hdc, Some(clip));
    if !had_clip && !has_meta {
        gdi32::SIMPLEREGION
    } else {
        kind
    }
}

/// Wine: dlls/win32u/clipping.c NtGdiExcludeClipRect: ERROR for an unknown DC; the rectangle
/// (logical units) taken out of the clip region (the DC's surface when there is none); the
/// result's type.
#[win32_derive::dllexport(nolock)]
pub fn ExcludeClipRect(
    _ctx: &mut Context,
    hdc: HDC,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
) -> i32 {
    // Wine: dlls/gdi32/dc.c ExcludeClipRect: a WMF DC records it (METADC_ExcludeClipRect).
    if let Some(r) = super::metafile::record_clip(
        hdc,
        "ExcludeClipRect",
        (
            super::metafile::META_EXCLUDECLIPRECT,
            &[bottom as u16, right as u16, top as u16, left as u16],
        ),
    ) {
        return r;
    }
    let Some(rect) = clip_rect(hdc, left, top, right, bottom) else {
        return gdi32::RGN_ERROR;
    };
    let clip = raw_clip(hdc)
        .unwrap_or_else(|| default_clip(hdc))
        .combine(&rect, RgnOp::Diff);
    set_clip_and_type(hdc, Some(clip)).0
}

/// Wine: dlls/win32u/clipping.c NtGdiOffsetClipRgn: ERROR for an unknown DC, NULLREGION when
/// there is no clip region; else it moves by (x, y) logical units scaled to device ones
/// (viewport / window extents), x negated under LAYOUT_RTL; its type.
#[win32_derive::dllexport(nolock)]
pub fn OffsetClipRgn(_ctx: &mut Context, hdc: HDC, x: i32, y: i32) -> i32 {
    // Wine: dlls/gdi32/dc.c OffsetClipRgn: a WMF DC records it (METADC_OffsetClipRgn).
    if let Some(r) = super::metafile::record_clip(
        hdc,
        "OffsetClipRgn",
        (super::metafile::META_OFFSETCLIPRGN, &[y as u16, x as u16]),
    ) {
        return r;
    }
    let (vx, vy, wx, wy, rtl) = {
        let state = gdi32::lock();
        let Some(dc) = state.dcs.get(hdc) else {
            return gdi32::RGN_ERROR;
        };
        let m = &dc.mapping;
        let rtl = m.layout & gdi32::LAYOUT_RTL != 0;
        (m.vport_ext.0, m.vport_ext.1, m.wnd_ext.0, m.wnd_ext.1, rtl)
    };
    let Some(clip) = raw_clip(hdc) else {
        return gdi32::NULLREGION;
    };
    let mut dx = gdi32::muldiv(x, vx, wx);
    if rtl {
        dx = dx.wrapping_neg();
    }
    let clip = clip.offset(dx, gdi32::muldiv(y, vy, wy));
    set_clip_and_type(hdc, Some(clip)).0
}

/// Copies `rgn` into destination handle `hrgn`, returning 1 on success or -1 if `hrgn` is not
/// a region handle.
fn write_rgn(hrgn: HGDIOBJ, rgn: Region) -> i32 {
    match gdi32::lock().objects.get_mut(hrgn) {
        Some(Object::Region(r)) => {
            *r = rgn;
            1
        }
        _ => -1,
    }
}

/// Wine: dlls/gdi32/dc.c GetClipRgn -> dlls/win32u/clipping.c NtGdiGetRandomRgn(1): -1 for an
/// unknown DC or a handle that isn't a region, 0 when the DC has no clip region, else 1 with
/// the clip region copied into `hrgn` (device units; mirrored back under LAYOUT_RTL: gdi32
/// passes NTGDI_RGN_MIRROR_RTL).
#[win32_derive::dllexport(nolock)]
pub fn GetClipRgn(_ctx: &mut Context, hdc: HDC, hrgn: HGDIOBJ) -> i32 {
    if gdi32::lock().dcs.get(hdc).is_none() {
        return -1;
    }
    let Some(mut clip) = raw_clip(hdc) else {
        return 0;
    };
    if let Some(w) = rtl_width(hdc) {
        clip = clip.mirror(w);
    }
    write_rgn(hrgn, clip)
}

/// Wine: dlls/gdi32/dc.c GetMetaRgn -> dlls/win32u/clipping.c NtGdiGetRandomRgn(2) with RTL
/// mirroring.
#[win32_derive::dllexport]
pub fn GetMetaRgn(_ctx: &mut Context, hdc: HDC, hrgn: HGDIOBJ) -> i32 {
    if gdi32::lock().dcs.get(hdc).is_none() {
        return -1;
    }
    let Some(mut meta) = raw_meta(hdc) else {
        return 0;
    };
    if let Some(w) = rtl_width(hdc) {
        meta = meta.mirror(w);
    }
    write_rgn(hrgn, meta)
}

/// Wine: dlls/win32u/clipping.c NtGdiGetRandomRgn: retrieves CLIPRGN (1), METARGN (2), APIRGN
/// (3), or SYSRGN (4, in screen coordinates for window DCs). Returns 1 if copied, 0 if no
/// region is set, or -1 for an unknown DC, invalid code, or non-region `hrgn`.
#[win32_derive::dllexport]
pub fn GetRandomRgn(_ctx: &mut Context, hdc: HDC, hrgn: HGDIOBJ, iNum: i32) -> i32 {
    let dc_info = {
        let state = gdi32::lock();
        let Some(dc) = state.dcs.get(hdc) else {
            return -1;
        };
        (dc.hwnd, dc.display)
    };
    let rgn = match iNum {
        1 => raw_clip(hdc),
        2 => raw_meta(hdc),
        3 => dc_clip(hdc),
        4 => {
            let Some(mut v) = gdi32::vis_rect(hdc) else {
                return 0;
            };
            if v.left >= v.right || v.top >= v.bottom {
                return 0;
            }
            let (hwnd, display) = dc_info;
            if hwnd != 0 && !display {
                let (ox, oy) = crate::user32::client_offset(hwnd).unwrap_or((0, 0));
                v = RECT {
                    left: v.left.wrapping_add(ox),
                    top: v.top.wrapping_add(oy),
                    right: v.right.wrapping_add(ox),
                    bottom: v.bottom.wrapping_add(oy),
                };
            }
            Some(Region::from_rect_ordered(v))
        }
        _ => return -1,
    };
    let Some(rgn) = rgn else {
        return 0;
    };
    write_rgn(hrgn, rgn)
}

/// Wine: dlls/win32u/clipping.c NtGdiSetMetaRgn: intersects the current clip region into the
/// meta region (or moves it there when no meta region is set), clears the clip region, and
/// returns the new meta region's type (ERROR when neither clip nor meta region is set, or for an
/// invalid DC: NtGdiGetRgnBox(dc->hMetaRgn, &dummy)).
// provenance: wine-port dlls/win32u/clipping.c NtGdiSetMetaRgn (LGPL-2.1-or-later)
#[win32_derive::dllexport]
pub fn SetMetaRgn(_ctx: &mut Context, hdc: HDC) -> i32 {
    if gdi32::lock().dcs.get(hdc).is_none() {
        return gdi32::RGN_ERROR;
    }
    let meta_type = {
        let mut all = clips();
        if let Some(state) = all.iter_mut().find(|c| c.hdc == hdc) {
            if let Some(clip) = state.clip.take() {
                state.meta = Some(match state.meta.take() {
                    Some(meta) => meta.combine(&clip, RgnOp::And),
                    None => clip,
                });
            }
            state.meta.as_ref().map(gdi32::region_type)
        } else {
            None
        }
    };
    meta_type.unwrap_or(gdi32::RGN_ERROR)
}

/// Wine: dlls/gdi32/objects.c CreateRectRgnIndirect: CreateRectRgn of the RECT. A RECT it
/// can't read: NULL (Windows faults).
#[win32_derive::dllexport(nolock)]
pub fn CreateRectRgnIndirect(ctx: &mut Context, lprect: Ptr<RECT>) -> HGDIOBJ {
    let Some(r) = lprect.read(&ctx.memory) else {
        crate::guest::bad_pointer("CreateRectRgnIndirect", lprect.addr);
        return HGDIOBJ::null();
    };
    gdi32::CreateRectRgn(ctx, r.left, r.top, r.right, r.bottom)
}
