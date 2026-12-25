// SPDX-License-Identifier: Apache-2.0
//! GDI vector shape primitives: Polyline, PolyPolyline, RoundRect, and Arc.
// provenance-default: wine-informed dlls/win32u/painting.c NtGdiPolyPolyDraw, NtGdiRoundRect, NtGdiArcInternal; dlls/win32u/dibdrv/graphics.c dibdrv_PolyPolyline, dibdrv_RoundRect, dibdrv_Arc

use runtime::Context;

use crate::{
    POINT, RECT,
    gdi32::{self, Bitmap, HDC},
};

const ERROR_INVALID_PARAMETER: u32 = 87;

fn read_point(mem: &runtime::Memory, addr: u32) -> Option<POINT> {
    let b = crate::guest::bytes(mem, addr, 8)?;
    let x = i32::from_le_bytes(b.get(0..4)?.try_into().ok()?);
    let y = i32::from_le_bytes(b.get(4..8)?.try_into().ok()?);
    Some(POINT { x, y })
}

fn read_u32(mem: &runtime::Memory, addr: u32) -> Option<u32> {
    let b = crate::guest::bytes(mem, addr, 4)?;
    <[u8; 4]>::try_from(b).ok().map(u32::from_le_bytes)
}

/// Resolves the DC's pen color, null/alternate flags, and ROP2 AND/XOR masks for stroking.
/// Returns `None` when nothing should be stroked (PS_NULL, R2_NOP, or unmappable palette).
fn resolve_pen_stroke(
    hdc: HDC,
    bmp: &Bitmap,
    pen_handle: gdi32::HPEN,
    pen_color: u32,
    bk: u32,
    rop2: u32,
) -> Option<(u32, u32, bool)> {
    let (is_null, alternate, color) = if pen_handle.is_null() {
        (false, false, pen_color)
    } else if let Some(log) = super::pen::logpen_of(pen_handle) {
        let style = log.style & super::pen::PS_STYLE_MASK;
        let is_null = style == super::pen::PS_NULL;
        let alternate = style == super::pen::PS_ALTERNATE;
        if !is_null
            && !alternate
            && (log.width > 1 || (style != super::pen::PS_SOLID && style != 6))
        {
            crate::faked::faked!(
                "gdi32",
                "vector shape with wide or styled pen: drawn as 1-pixel solid outline"
            );
        }
        (is_null, alternate, log.color)
    } else {
        (false, false, pen_color)
    };
    if is_null || rop2 == super::fill::R2_NOP {
        return None;
    }
    let pixel = if matches!(
        rop2,
        super::fill::R2_BLACK | super::fill::R2_NOT | super::fill::R2_WHITE
    ) {
        Some(0)
    } else {
        super::fill::pixel_color(hdc, bmp, color, bk, true)
    };
    let Some(pixel) = pixel else {
        crate::faked::faked!(
            "gdi32",
            "vector shape pen outline into a bitmap of 8 bits or fewer without a colour table: nothing drawn"
        );
        return None;
    };
    let (and, xor) = super::fill::rop2_masks(rop2, pixel);
    Some((and, xor, alternate))
}

fn plot_px(
    mem: &mut runtime::Memory,
    bmp: &Bitmap,
    clip: &super::draw_clip::DrawClip,
    x: i32,
    y: i32,
    and: u32,
    xor: u32,
) {
    if x < 0 || y < 0 {
        return;
    }
    let (Ok(ux), Ok(uy)) = (u32::try_from(x), u32::try_from(y)) else {
        return;
    };
    if ux >= bmp.width || uy >= bmp.height || !clip.contains(x, y) {
        return;
    }
    super::fill::solid_rect(
        mem,
        bmp,
        (x, y, x.saturating_add(1), y.saturating_add(1)),
        and,
        xor,
    );
}

/// Bresenham segment from `from` to `to` (excluding `to`, matching GDI's last-pixel rule).
/// Clipped to the bitmap before stepping so huge guest coordinates stay O(bitmap perimeter).
fn stroke_segment(
    mem: &mut runtime::Memory,
    bmp: &Bitmap,
    clip: &super::draw_clip::DrawClip,
    from: POINT,
    to: POINT,
    and: u32,
    xor: u32,
    alternate: bool,
) {
    let mut x0 = i64::from(from.x);
    let mut y0 = i64::from(from.y);
    let x1 = i64::from(to.x);
    let y1 = i64::from(to.y);
    let dx = (x1.saturating_sub(x0)).abs();
    let dy = (y1.saturating_sub(y0)).abs();
    let sx: i64 = if x0 < x1 { 1 } else { -1 };
    let sy: i64 = if y0 < y1 { 1 } else { -1 };
    let mut err = dx.saturating_sub(dy);
    let max_steps = dx.max(dy).min(
        i64::from(bmp.width)
            .saturating_add(i64::from(bmp.height))
            .saturating_mul(4)
            .max(1024),
    );
    let bw = i64::from(bmp.width);
    let bh = i64::from(bmp.height);
    // Reject segments whose bounding box is completely outside the bitmap.
    if x0.max(x1) < 0 || x0.min(x1) >= bw || y0.max(y1) < 0 || y0.min(y1) >= bh {
        return;
    }
    for step in 0..max_steps {
        if x0 == x1 && y0 == y1 {
            break;
        }
        if (!alternate || (step & 1) == 0)
            && x0 >= 0
            && x0 < bw
            && y0 >= 0
            && y0 < bh
            && let (Ok(px), Ok(py)) = (i32::try_from(x0), i32::try_from(y0))
        {
            plot_px(mem, bmp, clip, px, py, and, xor);
        }
        let e2 = err.saturating_mul(2);
        if e2 > dy.saturating_neg() {
            err = err.saturating_sub(dy);
            x0 = x0.saturating_add(sx);
        }
        if e2 < dx {
            err = err.saturating_add(dx);
            y0 = y0.saturating_add(sy);
        }
    }
}

fn device_rect(dc: &gdi32::DC, left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    let shift = i32::from(dc.mapping.layout & gdi32::LAYOUT_RTL != 0);
    let a = dc.mapping.lp_to_dp(POINT {
        x: left.wrapping_sub(shift),
        y: top,
    });
    let b = dc.mapping.lp_to_dp(POINT {
        x: right.wrapping_sub(shift),
        y: bottom,
    });
    RECT {
        left: a.x.min(b.x),
        top: a.y.min(b.y),
        right: a.x.max(b.x),
        bottom: a.y.max(b.y),
    }
}

fn draw_polylines(ctx: &mut Context, hdc: HDC, polylines: &[Vec<POINT>]) -> bool {
    let pen_handle = gdi32::lock().dcs.get(hdc).map(|dc| dc.pen.0);
    let pen_log = pen_handle.and_then(super::pen::logpen_of);
    let (bmp, pen_handle, pen_color, bk, rop2, mapping, inflate, bounds_on) = {
        let gdi = gdi32::lock();
        let Some(dc) = gdi.dcs.get(hdc) else {
            return false;
        };
        let inflate = super::bounds::pen_bounds_inflate(dc, pen_log.as_ref());
        (
            dc.bitmap().clone(),
            dc.pen.0,
            dc.pen.1.0.as_win32(),
            dc.bk_color,
            dc.rop2(),
            dc.mapping,
            inflate,
            dc.bounds_enabled,
        )
    };

    let mapped: Vec<Vec<POINT>> = polylines
        .iter()
        .map(|poly| poly.iter().map(|&p| mapping.lp_to_dp(p)).collect())
        .collect();

    if bounds_on {
        for poly in &mapped {
            let b = super::bounds::line_bounds(poly, inflate);
            super::bounds::add_clipped_bounds(hdc, b);
        }
    }
    if bmp.pixels == 0 {
        crate::faked::faked!(
            "gdi32",
            "Polyline/PolyPolyline into a bitmap without pixels (a screen DC's, a new memory DC's 1x1 default): nothing drawn"
        );
        return true;
    }
    let Some((and, xor, alternate)) =
        resolve_pen_stroke(hdc, &bmp, pen_handle, pen_color, bk, rop2)
    else {
        return true;
    };
    let clip = super::draw_clip::DrawClip::of(hdc);
    for poly in &mapped {
        for pair in poly.windows(2) {
            if let (Some(&a), Some(&b)) = (pair.first(), pair.get(1)) {
                stroke_segment(&mut ctx.memory, &bmp, &clip, a, b, and, xor, alternate);
            }
        }
    }
    true
}

/// Polyline: connects consecutive points with the current pen without modifying the current
/// position, accumulating wide-pen bounds.
// Wine: dlls/gdi32/painting.c Polyline -> dlls/win32u/painting.c NtGdiPolyPolyDraw
#[win32_derive::dllexport]
pub fn Polyline(ctx: &mut Context, hdc: HDC, apt: u32, cpt: i32) -> bool {
    if cpt < 2 || apt == 0 || gdi32::lock().dcs.get(hdc).is_none() {
        return false;
    }
    let count = cpt as u32;
    let Some(byte_len) = usize::try_from(count).ok().and_then(|n| n.checked_mul(8)) else {
        return false;
    };
    if crate::guest::bytes(&ctx.memory, apt, byte_len).is_none() {
        crate::guest::bad_pointer("Polyline", apt);
        return false;
    }
    let mut pts = Vec::with_capacity(count as usize);
    for i in 0..count {
        let Some(addr) = i.checked_mul(8).and_then(|off| apt.checked_add(off)) else {
            return false;
        };
        let Some(p) = read_point(&ctx.memory, addr) else {
            return false;
        };
        pts.push(p);
    }
    draw_polylines(ctx, hdc, &[pts])
}

/// PolyPolyline: draws multiple disconnected polylines from `apt` with counts in `asz`.
// Wine: dlls/gdi32/painting.c PolyPolyline -> dlls/win32u/painting.c NtGdiPolyPolyDraw
#[win32_derive::dllexport]
pub fn PolyPolyline(ctx: &mut Context, hdc: HDC, apt: u32, asz: u32, csz: u32) -> bool {
    if csz == 0 || apt == 0 || asz == 0 || gdi32::lock().dcs.get(hdc).is_none() {
        return false;
    }
    let Some(counts_bytes) = usize::try_from(csz).ok().and_then(|n| n.checked_mul(4)) else {
        return false;
    };
    if crate::guest::bytes(&ctx.memory, asz, counts_bytes).is_none() {
        crate::guest::bad_pointer("PolyPolyline", asz);
        return false;
    }
    let mut counts = Vec::with_capacity(csz as usize);
    let mut total: u32 = 0;
    for i in 0..csz {
        let Some(addr) = i.checked_mul(4).and_then(|off| asz.checked_add(off)) else {
            return false;
        };
        let Some(c) = read_u32(&ctx.memory, addr) else {
            return false;
        };
        if c < 2 {
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        }
        let Some(next) = total.checked_add(c) else {
            return false;
        };
        total = next;
        counts.push(c);
    }
    let Some(pts_bytes) = usize::try_from(total).ok().and_then(|n| n.checked_mul(8)) else {
        return false;
    };
    if crate::guest::bytes(&ctx.memory, apt, pts_bytes).is_none() {
        crate::guest::bad_pointer("PolyPolyline", apt);
        return false;
    }
    let mut polylines = Vec::with_capacity(counts.len());
    let mut idx: u32 = 0;
    for c in counts {
        let mut poly = Vec::with_capacity(c as usize);
        for _ in 0..c {
            let Some(addr) = idx.checked_mul(8).and_then(|off| apt.checked_add(off)) else {
                return false;
            };
            let Some(p) = read_point(&ctx.memory, addr) else {
                return false;
            };
            poly.push(p);
            idx = idx.saturating_add(1);
        }
        polylines.push(poly);
    }
    draw_polylines(ctx, hdc, &polylines)
}

/// RoundRect: fills and outlines a rectangle with elliptical corners `(width, height)` using the
/// DC's current brush and pen under ROP2 and clip region, updating bounds.
// Wine: dlls/win32u/painting.c NtGdiRoundRect -> dlls/win32u/dibdrv/graphics.c dibdrv_RoundRect
#[win32_derive::dllexport]
pub fn RoundRect(
    ctx: &mut Context,
    hdc: HDC,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    width: i32,
    height: i32,
) -> bool {
    let (rect, bmp, pen_handle, pen_color, bk, rop2) = {
        let gdi = gdi32::lock();
        let Some(dc) = gdi.dcs.get(hdc) else {
            return false;
        };
        let rect = device_rect(dc, left, top, right, bottom);
        (
            rect,
            dc.bitmap().clone(),
            dc.pen.0,
            dc.pen.1.0.as_win32(),
            dc.bk_color,
            dc.rop2(),
        )
    };
    if rect.left >= rect.right || rect.top >= rect.bottom {
        return true;
    }
    super::bounds::add_clipped_bounds(hdc, rect);
    if bmp.pixels == 0 {
        crate::faked::faked!(
            "gdi32",
            "RoundRect into a bitmap without pixels (a screen DC's, a new memory DC's 1x1 default): nothing drawn"
        );
        return true;
    }
    let w = i64::from(rect.right).saturating_sub(i64::from(rect.left));
    let h = i64::from(rect.bottom).saturating_sub(i64::from(rect.top));
    let rx = (i64::from(width.unsigned_abs()) >> 1).min(w >> 1);
    let ry = (i64::from(height.unsigned_abs()) >> 1).min(h >> 1);
    if rx <= 0 || ry <= 0 {
        return super::Rectangle(ctx, hdc, left, top, right, bottom);
    }

    let is_null_pen = !pen_handle.is_null()
        && super::pen::logpen_of(pen_handle)
            .is_some_and(|l| (l.style & super::pen::PS_STYLE_MASK) == super::pen::PS_NULL);
    let stroke = resolve_pen_stroke(hdc, &bmp, pen_handle, pen_color, bk, rop2);
    let clip = super::draw_clip::DrawClip::of(hdc);

    let y_start = i64::from(rect.top).max(0);
    let y_end = i64::from(rect.bottom).min(i64::from(bmp.height));
    let (x_min, x_max) = (
        i64::from(rect.left),
        i64::from(rect.right).saturating_sub(1),
    );
    let (y_min, y_max) = (
        i64::from(rect.top),
        i64::from(rect.bottom).saturating_sub(1),
    );
    let rx_f = rx as f64;
    let ry_f = ry as f64;

    for y in y_start..y_end {
        let inset: i64 = if y < y_min.saturating_add(ry) {
            let dy = (y_min.saturating_add(ry).saturating_sub(y)) as f64 - 0.5;
            let norm = (dy / ry_f).min(1.0);
            let dx = rx_f * (1.0 - norm * norm).max(0.0).sqrt();
            (rx_f - dx).floor() as i64
        } else if y > y_max.saturating_sub(ry) {
            let dy = (y.saturating_sub(y_max.saturating_sub(ry))) as f64 - 0.5;
            let norm = (dy / ry_f).min(1.0);
            let dx = rx_f * (1.0 - norm * norm).max(0.0).sqrt();
            (rx_f - dx).floor() as i64
        } else {
            0
        };
        let inset = inset.max(0).min(rx);
        let xl = x_min.saturating_add(inset);
        let xr = x_max.saturating_sub(inset);
        if xl > xr {
            continue;
        }
        let Ok(yi) = i32::try_from(y) else { continue };
        let yi_next = yi.saturating_add(1);
        if is_null_pen {
            if let (Ok(fx0), Ok(fx1)) = (i32::try_from(xl), i32::try_from(xr))
                && fx0 < fx1
                && y < y_max
            {
                super::fill::fill_rect(&mut ctx.memory, hdc, (fx0, yi, fx1, yi_next), rop2);
            }
            continue;
        }
        let on_cap = y == y_min || y == y_max;
        if !on_cap {
            if let (Ok(fx0), Ok(fx1)) = (i32::try_from(xl.saturating_add(1)), i32::try_from(xr))
                && fx0 < fx1
            {
                super::fill::fill_rect(&mut ctx.memory, hdc, (fx0, yi, fx1, yi_next), rop2);
            }
        }
        if let Some((and, xor, _)) = stroke {
            if on_cap {
                let cx0 = xl.max(0).min(i64::from(bmp.width));
                let cx1 = xr.saturating_add(1).max(0).min(i64::from(bmp.width));
                if let (Ok(sx0), Ok(sx1)) = (i32::try_from(cx0), i32::try_from(cx1))
                    && sx0 < sx1
                {
                    for r in clip.rects((sx0, yi, sx1, yi_next)) {
                        super::fill::solid_rect(&mut ctx.memory, &bmp, r, and, xor);
                    }
                }
            } else {
                if let Ok(xli) = i32::try_from(xl) {
                    plot_px(&mut ctx.memory, &bmp, &clip, xli, yi, and, xor);
                }
                if xr != xl
                    && let Ok(xri) = i32::try_from(xr)
                {
                    plot_px(&mut ctx.memory, &bmp, &clip, xri, yi, and, xor);
                }
            }
        }
    }
    true
}

/// Arc: draws an elliptical arc bounded by `(left, top, right, bottom)` between the radial rays
/// through `(x1, y1)` and `(x2, y2)` in the DC's arc direction (`AD_COUNTERCLOCKWISE` or
/// `AD_CLOCKWISE`), updating bounds.
// Wine: dlls/win32u/painting.c NtGdiArcInternal -> dlls/win32u/dibdrv/graphics.c dibdrv_Arc
#[win32_derive::dllexport]
pub fn Arc(
    ctx: &mut Context,
    hdc: HDC,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
) -> bool {
    let (rect, p1, p2, bmp, pen_handle, pen_color, bk, rop2, arc_dir) = {
        let gdi = gdi32::lock();
        let Some(dc) = gdi.dcs.get(hdc) else {
            return false;
        };
        let rect = device_rect(dc, left, top, right, bottom);
        let p1 = dc.mapping.lp_to_dp(POINT { x: x1, y: y1 });
        let p2 = dc.mapping.lp_to_dp(POINT { x: x2, y: y2 });
        (
            rect,
            p1,
            p2,
            dc.bitmap().clone(),
            dc.pen.0,
            dc.pen.1.0.as_win32(),
            dc.bk_color,
            dc.rop2(),
            dc.arc_direction,
        )
    };
    if rect.left >= rect.right || rect.top >= rect.bottom {
        return true;
    }
    super::bounds::add_clipped_bounds(hdc, rect);
    if bmp.pixels == 0 {
        crate::faked::faked!(
            "gdi32",
            "Arc into a bitmap without pixels (a screen DC's, a new memory DC's 1x1 default): nothing drawn"
        );
        return true;
    }
    let Some((and, xor, _)) = resolve_pen_stroke(hdc, &bmp, pen_handle, pen_color, bk, rop2) else {
        return true;
    };
    let clip = super::draw_clip::DrawClip::of(hdc);

    // Ellipse center and semi-axes in device space (right/bottom are exclusive).
    let w = (f64::from(rect.right) - f64::from(rect.left) - 1.0).max(0.0);
    let h = (f64::from(rect.bottom) - f64::from(rect.top) - 1.0).max(0.0);
    let rx = w * 0.5;
    let ry = h * 0.5;
    let cx = f64::from(rect.left) + rx;
    let cy = f64::from(rect.top) + ry;

    // Mathematical CCW angle in screen space (y grows downward, so negate dy).
    let angle = |p: POINT| -> f64 { (cy - f64::from(p.y)).atan2(f64::from(p.x) - cx) };
    let two_pi = std::f64::consts::TAU;
    let a1 = angle(p1);
    let a2 = angle(p2);
    let mut sweep = if arc_dir == super::AD_CLOCKWISE {
        (a1 - a2).rem_euclid(two_pi)
    } else {
        (a2 - a1).rem_euclid(two_pi)
    };
    if sweep == 0.0 {
        sweep = two_pi;
    }

    let max_perim = f64::from(bmp.width.saturating_add(bmp.height).saturating_mul(4)).max(64.0);
    let steps = ((rx + ry) * 4.0).min(max_perim).max(16.0) as u32;
    let mut last: Option<(i32, i32)> = None;
    for i in 0..=steps {
        let t = f64::from(i) / f64::from(steps);
        let theta = if arc_dir == super::AD_CLOCKWISE {
            a1 - sweep * t
        } else {
            a1 + sweep * t
        };
        let px = (cx + rx * theta.cos()).round();
        let py = (cy - ry * theta.sin()).round();
        if !px.is_finite() || !py.is_finite() {
            continue;
        }
        let (xi, yi) = (px as i32, py as i32);
        if last == Some((xi, yi)) {
            continue;
        }
        last = Some((xi, yi));
        plot_px(&mut ctx.memory, &bmp, &clip, xi, yi, and, xor);
    }
    true
}
