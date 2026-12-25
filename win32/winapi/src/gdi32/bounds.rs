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

/// The device rectangle a line through `pts` (device units) with the DC's pen covers, as
/// Wine's add_pen_lines_bounds estimates it for a one-pixel pen: each point's pixel. Pens are all
/// drawn one pixel wide here (object.rs CreatePen), so the wide-pen heuristic doesn't apply.
pub(crate) fn line_bounds(pts: &[POINT]) -> RECT {
    let mut b = RESET_BOUNDS;
    for p in pts {
        let r = RECT {
            left: p.x,
            top: p.y,
            right: p.x.saturating_add(1),
            bottom: p.y.saturating_add(1),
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
            "SetBoundsRect(DCB_ENABLE): only LineTo, Rectangle and SetPixel accumulate bounds (blits, fills and text don't), and pens count as 1 pixel wide"
        );
    }
    if flags & DCB_DISABLE != 0 {
        dc.bounds_enabled = false;
    }
    ret
}
