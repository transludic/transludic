// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// pen_device_width, pen_bounds_inflate, and line_bounds follow Wine's DIB driver; the rest is
// this project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/win32u/dibdrv/graphics.c, dlls/win32u/dibdrv/objects.c:
//   Copyright 2011 Huw Davies
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! A DC's bounding rectangle (SetBoundsRect, GetBoundsRect): the device-unit area drawing has
//! touched while accumulation is enabled. Wine keeps it in the DC (dc->bounds,
//! dc->bounds_enabled) and its DIB driver adds each primitive's extent (add_clipped_bounds);
//! here LineTo adds its pen's (add_line_bounds).
// provenance-default: wine-informed dlls/win32u/dc.c NtGdiGetBoundsRect, NtGdiSetBoundsRect, dlls/win32u/ntgdi_private.h reset_bounds, add_bounds_rect, dlls/win32u/dibdrv/graphics.c add_pen_lines_bounds, dlls/win32u/dibdrv/dc.c add_clipped_bounds

use runtime::Context;

use crate::{
    POINT, Ptr, RECT,
    gdi32::{self, DC, HDC},
};

pub const DCB_RESET: u32 = 0x1;
pub const DCB_ACCUMULATE: u32 = 0x2;
pub const DCB_SET: u32 = DCB_RESET | DCB_ACCUMULATE;
pub const DCB_ENABLE: u32 = 0x4;
pub const DCB_DISABLE: u32 = 0x8;

/// Wine: ntgdi_private.h reset_bounds (an empty rectangle any other one extends).
pub(crate) const RESET_BOUNDS: RECT = RECT {
    left: i32::MAX,
    top: i32::MAX,
    right: i32::MIN,
    bottom: i32::MIN,
};

fn is_empty(r: &RECT) -> bool {
    r.left >= r.right || r.top >= r.bottom
}

/// Wine: ntgdi_private.h add_bounds_rect (an empty rectangle adds nothing).
fn add_bounds_rect(bounds: &mut RECT, r: &RECT) {
    if is_empty(r) {
        return;
    }
    bounds.left = bounds.left.min(r.left);
    bounds.top = bounds.top.min(r.top);
    bounds.right = bounds.right.max(r.right);
    bounds.bottom = bounds.bottom.max(r.bottom);
}

const PS_GEOMETRIC: u32 = 0x0001_0000;
const PS_ENDCAP_SQUARE: u32 = 0x0000_0100;
const PS_ENDCAP_MASK: u32 = 0x0000_0f00;
const PS_JOIN_MITER: u32 = 0x0000_2000;
const PS_JOIN_MASK: u32 = 0x0000_f000;

/// Device-unit width of a pen (Wine: dlls/win32u/dibdrv/objects.c get_pen_device_width).
// provenance: wine-port dlls/win32u/dibdrv/objects.c get_pen_device_width (LGPL-2.1-or-later)
fn pen_device_width(dc: &DC, logical_width: u32) -> i32 {
    if logical_width == 0 {
        return 1;
    }
    let w = i32::try_from(logical_width).unwrap_or(i32::MAX);
    let p0 = dc.mapping.lp_to_dp(POINT { x: 0, y: 0 });
    let p1 = dc.mapping.lp_to_dp(POINT { x: w, y: 0 });
    let dx = f64::from(p1.x) - f64::from(p0.x);
    let dy = f64::from(p1.y) - f64::from(p0.y);
    let len = dx.hypot(dy).floor();
    if !len.is_finite() || len >= f64::from(i32::MAX) {
        i32::MAX
    } else {
        (len as i32).max(1)
    }
}

/// Wide-pen bounds inflation heuristic in device units (Wine: dlls/win32u/dibdrv/graphics.c
/// add_pen_lines_bounds, dlls/win32u/dibdrv/objects.c dibdrv_SelectPen).
// provenance: wine-port dlls/win32u/dibdrv/graphics.c add_pen_lines_bounds (LGPL-2.1-or-later)
pub(crate) fn pen_bounds_inflate(dc: &DC, pen: Option<&super::pen::PenLog>) -> i32 {
    let Some(log) = pen else {
        return 0;
    };
    let is_geometric = log.style & PS_GEOMETRIC != 0;
    // Cosmetic extended pens are always 1-pixel wide (Wine: dibdrv_SelectPen).
    let raw_width = if log.ext && !is_geometric {
        0
    } else {
        log.width
    };
    let dev_width = pen_device_width(dc, raw_width);
    if !is_geometric && dev_width <= 1 {
        return 0;
    }
    let join = log.style & PS_JOIN_MASK;
    let endcap = log.style & PS_ENDCAP_MASK;
    let mut inflate = i64::from(dev_width).saturating_add(2);
    if join == PS_JOIN_MITER {
        inflate = inflate.saturating_mul(5);
        if endcap == PS_ENDCAP_SQUARE {
            inflate = inflate.saturating_mul(3).saturating_add(1) >> 1;
        }
    } else if endcap == PS_ENDCAP_SQUARE {
        inflate = inflate.saturating_sub(inflate >> 2);
    } else {
        inflate = inflate.saturating_add(1) >> 1;
    }
    i32::try_from(inflate).unwrap_or(i32::MAX).max(0)
}

/// The device rectangle a line through `pts` (device units) with the DC's pen covers, using
/// Wine's add_pen_lines_bounds wide-pen heuristic when the pen is geometric or wider than 1px.
// provenance: wine-port dlls/win32u/dibdrv/graphics.c add_pen_lines_bounds (LGPL-2.1-or-later)
pub(crate) fn line_bounds(pts: &[POINT], inflate: i32) -> RECT {
    let mut b = RESET_BOUNDS;
    for p in pts {
        let r = RECT {
            left: p.x.saturating_sub(inflate),
            top: p.y.saturating_sub(inflate),
            right: p.x.saturating_add(inflate).saturating_add(1),
            bottom: p.y.saturating_add(inflate).saturating_add(1),
        };
        add_bounds_rect(&mut b, &r);
    }
    b
}

/// Wine: dibdrv/dc.c add_clipped_bounds: while accumulation is on, `rect` (device units), cut
/// to the DC's clip region when it has one, joins the DC's bounds.
pub(crate) fn add_clipped_bounds(hdc: HDC, rect: RECT) {
    let enabled = gdi32::lock()
        .dcs
        .get(hdc)
        .is_some_and(|dc| dc.bounds_enabled);
    if !enabled {
        return;
    }
    let rc = match super::draw_clip::DrawClip::of(hdc).extents() {
        Some(c) => RECT {
            left: rect.left.max(c.left),
            top: rect.top.max(c.top),
            right: rect.right.min(c.right),
            bottom: rect.bottom.min(c.bottom),
        },
        None => rect,
    };
    if let Some(dc) = gdi32::lock().dcs.get_mut(hdc) {
        add_bounds_rect(&mut dc.bounds, &rc);
    }
}

fn dp_to_lp(dc: &DC, r: RECT) -> RECT {
    let map = |p: POINT| dc.mapping.dp_to_lp(p).unwrap_or(p);
    let a = map(POINT {
        x: r.left,
        y: r.top,
    });
    let b = map(POINT {
        x: r.right,
        y: r.bottom,
    });
    RECT {
        left: a.x,
        top: a.y,
        right: b.x,
        bottom: b.y,
    }
}

fn lp_to_dp(dc: &DC, r: RECT) -> RECT {
    let a = dc.mapping.lp_to_dp(POINT {
        x: r.left,
        y: r.top,
    });
    let b = dc.mapping.lp_to_dp(POINT {
        x: r.right,
        y: r.bottom,
    });
    RECT {
        left: a.x,
        top: a.y,
        right: b.x,
        bottom: b.y,
    }
}

/// Wine: dlls/win32u/dc.c NtGdiGetBoundsRect: 0 for an unknown DC or a NULL `lprect`; else
/// the bounds, cut to the visible rectangle (the bitmap) and in logical units, with DCB_SET, or
/// an empty rectangle with DCB_RESET when nothing is accumulated. DCB_RESET in `flags` empties
/// them afterwards. (The DIB driver has no bounds of its own: Wine's null driver answers
/// DCB_RESET.)
#[win32_derive::dllexport(nolock)]
pub fn GetBoundsRect(ctx: &mut Context, hdc: HDC, lprect: Ptr<RECT>, flags: u32) -> u32 {
    // A WMF DC isn't a device context to win32u (NtGdiGetBoundsRect: get_dc_ptr fails): 0.
    if super::metafile::meta_kind(hdc) == Some(super::metafile::MetaKind::Wmf) {
        return 0;
    }
    // The visible rectangle (the bitmap, or a window DC's window), read before the gdi lock
    // (vis_rect takes it).
    let Some(vis) = super::clip::vis_rect(hdc) else {
        return 0;
    };
    let mut gdi = gdi32::lock();
    let Some(dc) = gdi.dcs.get_mut(hdc) else {
        return 0;
    };
    let mut ret = 0;
    if lprect.addr != 0 {
        let device = if is_empty(&dc.bounds) {
            ret = DCB_RESET;
            RECT::default()
        } else {
            let b = dc.bounds;
            ret = DCB_SET;
            RECT {
                left: b.left.max(0),
                top: b.top.max(0),
                right: b.right.min(vis.right.saturating_sub(vis.left)),
                bottom: b.bottom.min(vis.bottom.saturating_sub(vis.top)),
            }
        };
        // Wine dc.c: dp_to_lp applies to the empty answer too.
        let rect = dp_to_lp(dc, device);
        if lprect.write(&mut ctx.memory, rect).is_none() {
            crate::guest::bad_pointer("GetBoundsRect", lprect.addr);
        }
    }
    if flags & DCB_RESET != 0 {
        dc.bounds = RESET_BOUNDS;
    }
    ret
}

/// Wine: dlls/win32u/dc.c NtGdiSetBoundsRect: 0 for an unknown DC or both DCB_ENABLE and
/// DCB_DISABLE; else the state before the call (DCB_ENABLE or DCB_DISABLE, with DCB_SET when
/// bounds were accumulated, DCB_RESET when not). DCB_RESET empties the bounds, DCB_ACCUMULATE
/// adds `lprc` (logical units), DCB_ENABLE/DCB_DISABLE turn accumulation on or off.
#[win32_derive::dllexport(nolock)]
pub fn SetBoundsRect(ctx: &mut Context, hdc: HDC, lprc: Ptr<RECT>, flags: u32) -> u32 {
    // A WMF DC isn't a device context to win32u (NtGdiSetBoundsRect: get_dc_ptr fails): 0.
    if super::metafile::meta_kind(hdc) == Some(super::metafile::MetaKind::Wmf) {
        return 0;
    }
    if flags & DCB_ENABLE != 0 && flags & DCB_DISABLE != 0 {
        return 0;
    }
    let rect = if lprc.addr != 0 && flags & DCB_ACCUMULATE != 0 {
        let r = lprc.read(&ctx.memory);
        if r.is_none() {
            crate::guest::bad_pointer("SetBoundsRect", lprc.addr);
        }
        r
    } else {
        None
    };
    let mut gdi = gdi32::lock();
    let Some(dc) = gdi.dcs.get_mut(hdc) else {
        return 0;
    };
    let ret = (if dc.bounds_enabled {
        DCB_ENABLE
    } else {
        DCB_DISABLE
    }) | (if is_empty(&dc.bounds) {
        DCB_RESET
    } else {
        DCB_SET
    });
    if flags & DCB_RESET != 0 {
        dc.bounds = RESET_BOUNDS;
    }
    if let Some(r) = rect {
        let rc = lp_to_dp(dc, r);
        add_bounds_rect(&mut dc.bounds, &rc);
    }
    if flags & DCB_ENABLE != 0 {
        dc.bounds_enabled = true;
        crate::faked::faked!(
            "gdi32",
            "SetBoundsRect(DCB_ENABLE): only LineTo, Polyline, PolyPolyline, Rectangle, RoundRect, Arc and SetPixel accumulate bounds (blits, fills and text don't)"
        );
    }
    if flags & DCB_DISABLE != 0 {
        dc.bounds_enabled = false;
    }
    ret
}
