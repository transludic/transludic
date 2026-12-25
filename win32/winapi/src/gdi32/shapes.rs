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
/// Advances `phase` by the segment's major-axis step count so `PS_ALTERNATE` carries across
/// consecutive segments of a polyline or arc.
pub(super) fn stroke_segment(
    mem: &mut runtime::Memory,
    bmp: &Bitmap,
    clip: &super::draw_clip::DrawClip,
    from: POINT,
    to: POINT,
    and: u32,
    xor: u32,
    alternate: bool,
    phase: &mut u64,
) {
    let start_phase = *phase;
    let dx = i128::from(to.x)
        .saturating_sub(i128::from(from.x))
        .saturating_abs();
    let dy = i128::from(to.y)
        .saturating_sub(i128::from(from.y))
        .saturating_abs();
    let major = dx.max(dy);
    super::dc::for_each_line_point_stepped(
        from,
        to,
        i64::from(bmp.width),
        i64::from(bmp.height),
        |x, y, step| {
            let idx = start_phase.wrapping_add(step as u64);
            if (!alternate || (idx & 1) == 0)
                && let (Ok(px), Ok(py)) = (i32::try_from(x), i32::try_from(y))
            {
                plot_px(mem, bmp, clip, px, py, and, xor);
            }
        },
    );
    *phase = start_phase.wrapping_add(major as u64);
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
        let mut phase = 0u64;
        for pair in poly.windows(2) {
            if let (Some(&a), Some(&b)) = (pair.first(), pair.get(1)) {
                stroke_segment(
                    &mut ctx.memory,
                    &bmp,
                    &clip,
                    a,
                    b,
                    and,
                    xor,
                    alternate,
                    &mut phase,
                );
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

#[allow(clippy::too_many_arguments)]
fn stroke_hspan(
    mem: &mut runtime::Memory,
    bmp: &Bitmap,
    clip: &super::draw_clip::DrawClip,
    yi: i32,
    x0: i64,
    x1: i64,
    and: u32,
    xor: u32,
) {
    let cx0 = x0.max(0).min(i64::from(bmp.width));
    let cx1 = x1.max(0).min(i64::from(bmp.width));
    if let (Ok(sx0), Ok(sx1)) = (i32::try_from(cx0), i32::try_from(cx1))
        && sx0 < sx1
    {
        for r in clip.rects((sx0, yi, sx1, yi.saturating_add(1))) {
            super::fill::solid_rect(mem, bmp, r, and, xor);
        }
    }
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
    let (rect, mapping, bmp, pen_handle, pen_color, bk, rop2) = {
        let gdi = gdi32::lock();
        let Some(dc) = gdi.dcs.get(hdc) else {
            return false;
        };
        let rect = device_rect(dc, left, top, right, bottom);
        (
            rect,
            dc.mapping,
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
    // Wine: dibdrv_RoundRect maps the corner extents through lp_to_dp and falls back to
    // dibdrv_Rectangle when either device extent is <= 2.
    let w = i64::from(rect.right).saturating_sub(i64::from(rect.left));
    let h = i64::from(rect.bottom).saturating_sub(i64::from(rect.top));
    let p0 = mapping.lp_to_dp(POINT { x: 0, y: 0 });
    let p1 = mapping.lp_to_dp(POINT {
        x: width,
        y: height,
    });
    let ew = i64::from(p1.x)
        .saturating_sub(i64::from(p0.x))
        .saturating_abs()
        .min(w);
    let eh = i64::from(p1.y)
        .saturating_sub(i64::from(p0.y))
        .saturating_abs()
        .min(h);
    if ew <= 2 || eh <= 2 {
        return super::Rectangle(ctx, hdc, left, top, right, bottom);
    }
    if mapping.graphics_mode == super::mapping::GM_ADVANCED
        && (mapping.world.m12 != 0.0 || mapping.world.m21 != 0.0)
    {
        crate::faked::faked!(
            "gdi32",
            "RoundRect under rotated or sheared GM_ADVANCED world transform: drawn axis-aligned"
        );
    }
    super::bounds::add_clipped_bounds(hdc, rect);
    if bmp.pixels == 0 {
        crate::faked::faked!(
            "gdi32",
            "RoundRect into a bitmap without pixels (a screen DC's, a new memory DC's 1x1 default): nothing drawn"
        );
        return true;
    }
    let rx = ew >> 1;
    let ry = eh >> 1;

    let is_null_pen = !pen_handle.is_null()
        && super::pen::logpen_of(pen_handle)
            .is_some_and(|l| (l.style & super::pen::PS_STYLE_MASK) == super::pen::PS_NULL);
    let stroke = resolve_pen_stroke(hdc, &bmp, pen_handle, pen_color, bk, rop2);
    if let Some((_, _, true)) = stroke {
        crate::faked::faked!(
            "gdi32",
            "RoundRect with PS_ALTERNATE pen: drawn as solid outline"
        );
    }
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
    let row_inset = |y: i64| -> i64 {
        let raw: i64 = if y < y_min.saturating_add(ry) {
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
        raw.max(0).min(rx)
    };

    for y in y_start..y_end {
        let inset = row_inset(y);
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
        if on_cap {
            if let Some((and, xor, _)) = stroke {
                stroke_hspan(
                    &mut ctx.memory,
                    &bmp,
                    &clip,
                    yi,
                    xl,
                    xr.saturating_add(1),
                    and,
                    xor,
                );
            }
            continue;
        }
        // Bridge horizontally to the adjacent outer row's start so curved corner outlines have
        // no pixel gaps, keeping left outline, interior fill, and right outline disjoint.
        let outer_inset = row_inset(y.saturating_sub(1)).max(row_inset(y.saturating_add(1)));
        let left_end = x_min.saturating_add(outer_inset).saturating_sub(1).max(xl);
        let right_start = x_max.saturating_sub(outer_inset).saturating_add(1).min(xr);
        if left_end >= right_start {
            if let Some((and, xor, _)) = stroke {
                stroke_hspan(
                    &mut ctx.memory,
                    &bmp,
                    &clip,
                    yi,
                    xl,
                    xr.saturating_add(1),
                    and,
                    xor,
                );
            }
        } else {
            if let (Ok(fx0), Ok(fx1)) = (
                i32::try_from(left_end.saturating_add(1)),
                i32::try_from(right_start),
            ) && fx0 < fx1
            {
                super::fill::fill_rect(&mut ctx.memory, hdc, (fx0, yi, fx1, yi_next), rop2);
            }
            if let Some((and, xor, _)) = stroke {
                stroke_hspan(
                    &mut ctx.memory,
                    &bmp,
                    &clip,
                    yi,
                    xl,
                    left_end.saturating_add(1),
                    and,
                    xor,
                );
                stroke_hspan(
                    &mut ctx.memory,
                    &bmp,
                    &clip,
                    yi,
                    right_start,
                    xr.saturating_add(1),
                    and,
                    xor,
                );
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
    let (rect, mapping, p1, p2, bmp, pen_handle, pen_color, bk, rop2, arc_dir) = {
        let gdi = gdi32::lock();
        let Some(dc) = gdi.dcs.get(hdc) else {
            return false;
        };
        let rect = device_rect(dc, left, top, right, bottom);
        let p1 = dc.mapping.lp_to_dp(POINT { x: x1, y: y1 });
        let p2 = dc.mapping.lp_to_dp(POINT { x: x2, y: y2 });
        (
            rect,
            dc.mapping,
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
    if mapping.graphics_mode == super::mapping::GM_ADVANCED
        && (mapping.world.m12 != 0.0 || mapping.world.m21 != 0.0)
    {
        crate::faked::faked!(
            "gdi32",
            "Arc under rotated or sheared GM_ADVANCED world transform: drawn axis-aligned"
        );
    }
    super::bounds::add_clipped_bounds(hdc, rect);
    if bmp.pixels == 0 {
        crate::faked::faked!(
            "gdi32",
            "Arc into a bitmap without pixels (a screen DC's, a new memory DC's 1x1 default): nothing drawn"
        );
        return true;
    }
    let Some((and, xor, alternate)) =
        resolve_pen_stroke(hdc, &bmp, pen_handle, pen_color, bk, rop2)
    else {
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

    if rx == 0.0 && ry == 0.0 {
        plot_px(&mut ctx.memory, &bmp, &clip, rect.left, rect.top, and, xor);
        return true;
    }

    // Parametric angle on the ellipse (cx + rx*cos(t), cy - ry*sin(t)): atan2(dy/ry, dx/rx).
    let angle = |p: POINT| -> f64 {
        let dx = f64::from(p.x) - cx;
        let dy = cy - f64::from(p.y);
        let nx = if rx > 0.0 { dx / rx } else { dx };
        let ny = if ry > 0.0 { dy / ry } else { dy };
        ny.atan2(nx)
    };
    let two_pi = std::f64::consts::TAU;
    let a1 = angle(p1);
    let a2 = angle(p2);
    let mut sweep = if arc_dir == super::AD_CLOCKWISE {
        (a1 - a2).rem_euclid(two_pi)
    } else {
        (a2 - a1).rem_euclid(two_pi)
    };
    let is_full_turn = sweep == 0.0;
    if is_full_turn {
        sweep = two_pi;
    }

    // Chord sagitta stays < 0.1 px at any radius while stroke_segment eliminates pixel gaps.
    let steps = (rx.max(ry).sqrt() * 8.0 * (sweep / two_pi))
        .ceil()
        .clamp(32.0, 4096.0) as u32;
    let mut pts: Vec<POINT> = Vec::with_capacity((steps as usize).saturating_add(1));
    for i in 0..=steps {
        let pt = if is_full_turn && i == steps {
            match pts.first().copied() {
                Some(first) => first,
                None => continue,
            }
        } else {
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
            POINT {
                x: px as i32,
                y: py as i32,
            }
        };
        if pts.last().is_none_or(|p| p.x != pt.x || p.y != pt.y) {
            pts.push(pt);
        }
    }

    if pts.len() == 1 {
        if let Some(&p) = pts.first() {
            plot_px(&mut ctx.memory, &bmp, &clip, p.x, p.y, and, xor);
        }
        return true;
    }

    let mut phase = 0u64;
    for pair in pts.windows(2) {
        if let (Some(&a), Some(&b)) = (pair.first(), pair.get(1)) {
            stroke_segment(
                &mut ctx.memory,
                &bmp,
                &clip,
                a,
                b,
                and,
                xor,
                alternate,
                &mut phase,
            );
        }
    }
    // For a full turn, the closing segment already ends at pts[0] (excluded by stroke_segment),
    // so pts[0] is plotted once (XOR/NOT safe). For an open arc, plot the final endpoint pixel.
    if !is_full_turn
        && let (Some(&first), Some(&last)) = (pts.first(), pts.last())
        && (last.x != first.x || last.y != first.y)
        && (!alternate || (phase & 1) == 0)
    {
        plot_px(&mut ctx.memory, &bmp, &clip, last.x, last.y, and, xor);
    }
    true
}
