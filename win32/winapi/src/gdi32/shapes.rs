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

/// Integer first-quadrant ellipse lattice points inside `[0, w - 1] x [0, h - 1]` using Alois
/// Zingl's 2012 public rasterizing-curves algorithm (`plotEllipseRect`), walking from
/// `(w - 1, h / 2)` monotonically down to `x = w / 2` and up to `y = h - 1`.
/// Returns `None` if dimensions are too large or host memory cannot be reserved.
fn zingl_ellipse_quadrant(w: i64, h: i64) -> Option<Vec<(i64, i64)>> {
    const MAX_PERIM_SUM: i64 = 2_000_000;
    if w <= 0 || h <= 0 {
        return Some(Vec::new());
    }
    let bound = w.saturating_add(h);
    if bound > MAX_PERIM_SUM {
        return None;
    }
    let cap = usize::try_from((bound >> 1).saturating_add(2)).ok()?;
    let mut out = Vec::new();
    out.try_reserve(cap).ok()?;

    let a = i128::from(w.saturating_sub(1));
    let b = i128::from(h.saturating_sub(1));
    let odd_b = b & 1;
    let step_x = 8i128.saturating_mul(b).saturating_mul(b);
    let step_y = 8i128.saturating_mul(a).saturating_mul(a);
    let mut dx = 4i128
        .saturating_mul(b)
        .saturating_mul(b)
        .saturating_mul(1i128.saturating_sub(a));
    let mut dy = 4i128
        .saturating_mul(a)
        .saturating_mul(a)
        .saturating_mul(1i128.saturating_add(odd_b));
    let mut err = dx
        .saturating_add(dy)
        .saturating_add(a.saturating_mul(a).saturating_mul(odd_b));

    let mut x = w.saturating_sub(1);
    let mut y = h >> 1;
    let stop_x = w >> 1;
    while x >= stop_x {
        out.push((x, y));
        let e2 = err.saturating_mul(2);
        if e2 >= dx {
            x = x.saturating_sub(1);
            dx = dx.saturating_add(step_x);
            err = err.saturating_add(dx);
        }
        if e2 <= dy {
            y = y.saturating_add(1);
            dy = dy.saturating_add(step_y);
            err = err.saturating_add(dy);
        }
    }
    // Tall/thin ellipses (w < h) reach stop_x before y reaches h - 1; complete the vertical tip.
    let end_y = h.saturating_sub(1);
    let last_y = out.last().map_or(y.saturating_sub(1), |&(_, ly)| ly);
    for ty in last_y.saturating_add(1)..=end_y {
        out.push((stop_x, ty));
    }
    Some(out)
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
    let (rect, mapping, bmp, pen_handle, pen_color, bk, rop2, arc_dir) = {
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
            dc.arc_direction,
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
    let Some(quad) = zingl_ellipse_quadrant(ew, eh) else {
        return false;
    };
    if quad.is_empty() {
        return true;
    }

    let is_null_pen = !pen_handle.is_null()
        && super::pen::logpen_of(pen_handle)
            .is_some_and(|l| (l.style & super::pen::PS_STYLE_MASK) == super::pen::PS_NULL);
    let stroke = resolve_pen_stroke(hdc, &bmp, pen_handle, pen_color, bk, rop2);
    let clip = super::draw_clip::DrawClip::of(hdc);

    // Precompute exact per-row horizontal inset for the top/bottom corner rows from the
    // integer ellipse quadrant so interior brush fills stay strictly inside the rounded corners.
    let half_h = usize::try_from(eh >> 1).unwrap_or(0);
    let mut row_insets = Vec::new();
    if row_insets.try_reserve_exact(half_h).is_err() {
        return false;
    }
    row_insets.resize(half_h, ew >> 1);
    for &(qx, qy) in &quad {
        let dy = eh.saturating_sub(1).saturating_sub(qy);
        if let Ok(idx) = usize::try_from(dy)
            && let Some(slot) = row_insets.get_mut(idx)
        {
            let inset = ew.saturating_sub(1).saturating_sub(qx);
            if inset < *slot {
                *slot = inset;
            }
        }
    }

    // Paint the interior first so the closed pen outline overlaps it (matching Wine
    // dibdrv_RoundRect).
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
    for y in y_start..y_end {
        let dy_top = y.saturating_sub(y_min);
        let dy_bot = y_max.saturating_sub(y);
        let inset = if dy_top < i64::try_from(half_h).unwrap_or(0) {
            usize::try_from(dy_top)
                .ok()
                .and_then(|i| row_insets.get(i).copied())
                .unwrap_or(0)
        } else if dy_bot < i64::try_from(half_h).unwrap_or(0) {
            usize::try_from(dy_bot)
                .ok()
                .and_then(|i| row_insets.get(i).copied())
                .unwrap_or(0)
        } else {
            0
        };
        let xl = x_min.saturating_add(inset);
        let xr = x_max.saturating_sub(inset);
        let Ok(yi) = i32::try_from(y) else { continue };
        let yi_next = yi.saturating_add(1);
        if is_null_pen {
            if let (Ok(fx0), Ok(fx1)) = (i32::try_from(xl), i32::try_from(xr))
                && fx0 < fx1
                && y < y_max
            {
                super::fill::fill_rect(&mut ctx.memory, hdc, (fx0, yi, fx1, yi_next), rop2);
            }
        } else if let (Ok(fx0), Ok(fx1)) = (i32::try_from(xl), i32::try_from(xr.saturating_add(1)))
            && fx0 < fx1
        {
            super::fill::fill_rect(&mut ctx.memory, hdc, (fx0, yi, fx1, yi_next), rop2);
        }
    }

    let Some((and, xor, alternate)) = stroke else {
        return true;
    };

    // Build the closed outline polygon by reflecting the first-quadrant corner horizontally and
    // vertically around the rectangle's axes of symmetry (skipping shared odd midpoints).
    let mut ring: Vec<POINT> = Vec::new();
    let ring_cap = quad.len().saturating_mul(4);
    if ring.try_reserve(ring_cap).is_err() {
        return false;
    }
    for &(qx, qy) in &quad {
        let px = i64::from(rect.right).saturating_sub(ew).saturating_add(qx);
        let py = if arc_dir == super::AD_CLOCKWISE {
            i64::from(rect.bottom).saturating_sub(eh).saturating_add(qy)
        } else {
            i64::from(rect.top)
                .saturating_add(eh)
                .saturating_sub(1)
                .saturating_sub(qy)
        };
        ring.push(POINT {
            x: i32::try_from(px).unwrap_or(i32::MAX),
            y: i32::try_from(py).unwrap_or(i32::MAX),
        });
    }
    let x_sum = i64::from(rect.left)
        .saturating_add(i64::from(rect.right))
        .saturating_sub(1);
    let skip_x = usize::from((ew & 1) != 0 && ew == w);
    let first_half_end = ring.len().saturating_sub(skip_x);
    for i in (0..first_half_end).rev() {
        if let Some(&p) = ring.get(i) {
            let mx = x_sum.saturating_sub(i64::from(p.x));
            ring.push(POINT {
                x: i32::try_from(mx).unwrap_or(i32::MAX),
                y: p.y,
            });
        }
    }
    let y_sum = i64::from(rect.top)
        .saturating_add(i64::from(rect.bottom))
        .saturating_sub(1);
    let skip_y = usize::from((eh & 1) != 0 && eh == h);
    let vert_half_end = ring.len().saturating_sub(skip_y);
    for i in (0..vert_half_end).rev() {
        if let Some(&p) = ring.get(i) {
            let my = y_sum.saturating_sub(i64::from(p.y));
            ring.push(POINT {
                x: p.x,
                y: i32::try_from(my).unwrap_or(i32::MAX),
            });
        }
    }
    // Deduplicate any consecutive coincident points so stroke_segment never double-plots.
    let mut clean: Vec<POINT> = Vec::new();
    if clean.try_reserve(ring.len()).is_err() {
        return false;
    }
    for pt in ring {
        if clean.last().is_none_or(|p| p.x != pt.x || p.y != pt.y) {
            clean.push(pt);
        }
    }
    if clean.len() > 1
        && let (Some(&first), Some(&last)) = (clean.first(), clean.last())
        && first.x == last.x
        && first.y == last.y
    {
        clean.pop();
    }
    if clean.len() == 1 {
        if let Some(&p) = clean.first() {
            plot_px(&mut ctx.memory, &bmp, &clip, p.x, p.y, and, xor);
        }
        return true;
    }
    let mut phase = 0u64;
    for pair in clean.windows(2) {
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
    if let (Some(&last), Some(&first)) = (clean.last(), clean.first()) {
        stroke_segment(
            &mut ctx.memory,
            &bmp,
            &clip,
            last,
            first,
            and,
            xor,
            alternate,
            &mut phase,
        );
    }
    true
}

/// Maps a radial direction `(dx, dy)` (with positive `dy` in the travel direction of Q0) to an
/// index in `0..4 * rel.len()` around the symmetric integer ellipse perimeter.
fn ellipse_ray_index(rel: &[(i64, i64)], dx: i64, dy: i64) -> usize {
    let n = rel.len();
    let (dx128, dy128) = (i128::from(dx), i128::from(dy));
    if dy128 >= 0 {
        if dx128 >= 0 {
            for (k, &(rx, ry)) in rel.iter().enumerate() {
                if i128::from(rx).saturating_mul(dy128) <= i128::from(ry).saturating_mul(dx128) {
                    return k;
                }
            }
            return n;
        }
        let neg_dx = dx128.saturating_neg();
        for (k, &(rx, ry)) in rel.iter().enumerate() {
            if i128::from(rx).saturating_mul(dy128) < i128::from(ry).saturating_mul(neg_dx) {
                return n.saturating_mul(2).saturating_sub(k);
            }
        }
        return n;
    }
    let neg_dy = dy128.saturating_neg();
    if dx128 >= 0 {
        for (k, &(rx, ry)) in rel.iter().enumerate() {
            if i128::from(rx).saturating_mul(neg_dy) < i128::from(ry).saturating_mul(dx128) {
                return n.saturating_mul(4).saturating_sub(k);
            }
        }
        return n.saturating_mul(3);
    }
    let neg_dx = dx128.saturating_neg();
    for (k, &(rx, ry)) in rel.iter().enumerate() {
        if i128::from(rx).saturating_mul(neg_dy) <= i128::from(ry).saturating_mul(neg_dx) {
            return n.saturating_mul(2).saturating_add(k);
        }
    }
    n.saturating_mul(3)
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

    let w = i64::from(rect.right).saturating_sub(i64::from(rect.left));
    let h = i64::from(rect.bottom).saturating_sub(i64::from(rect.top));
    if w == 1 && h == 1 {
        plot_px(&mut ctx.memory, &bmp, &clip, rect.left, rect.top, and, xor);
        return true;
    }
    let Some(quad) = zingl_ellipse_quadrant(w, h) else {
        return false;
    };
    let n = quad.len();
    if n == 0 {
        return true;
    }
    let half_w = w >> 1;
    let half_h = h >> 1;
    let mut rel: Vec<(i64, i64)> = Vec::new();
    if rel.try_reserve_exact(n).is_err() {
        return false;
    }
    for &(qx, qy) in &quad {
        rel.push((qx.saturating_sub(half_w), qy.saturating_sub(half_h)));
    }

    let total = n.saturating_mul(4);
    let left_i64 = i64::from(rect.left);
    let top_i64 = i64::from(rect.top);
    let right_m1 = i64::from(rect.right).saturating_sub(1);
    let bottom_m1 = i64::from(rect.bottom).saturating_sub(1);
    let clockwise = arc_dir == super::AD_CLOCKWISE;

    let perim_pt = |idx: usize| -> POINT {
        let wrapped = idx.checked_rem(total).unwrap_or(0);
        let q = wrapped.checked_div(n).unwrap_or(0);
        let k = wrapped.checked_rem(n).unwrap_or(0);
        let rev_k = n.saturating_sub(1).saturating_sub(k);
        let (rx, ry) = match q {
            0 | 2 => rel.get(k).copied().unwrap_or((0, 0)),
            _ => rel.get(rev_k).copied().unwrap_or((0, 0)),
        };
        let (px, py) = match (clockwise, q) {
            (true, 0) => (
                left_i64.saturating_add(half_w).saturating_add(rx),
                top_i64.saturating_add(half_h).saturating_add(ry),
            ),
            (true, 1) => (
                right_m1.saturating_sub(half_w).saturating_sub(rx),
                top_i64.saturating_add(half_h).saturating_add(ry),
            ),
            (true, 2) => (
                right_m1.saturating_sub(half_w).saturating_sub(rx),
                bottom_m1.saturating_sub(half_h).saturating_sub(ry),
            ),
            (true, _) => (
                left_i64.saturating_add(half_w).saturating_add(rx),
                bottom_m1.saturating_sub(half_h).saturating_sub(ry),
            ),
            (false, 0) => (
                left_i64.saturating_add(half_w).saturating_add(rx),
                bottom_m1.saturating_sub(half_h).saturating_sub(ry),
            ),
            (false, 1) => (
                right_m1.saturating_sub(half_w).saturating_sub(rx),
                bottom_m1.saturating_sub(half_h).saturating_sub(ry),
            ),
            (false, 2) => (
                right_m1.saturating_sub(half_w).saturating_sub(rx),
                top_i64.saturating_add(half_h).saturating_add(ry),
            ),
            (false, _) => (
                left_i64.saturating_add(half_w).saturating_add(rx),
                top_i64.saturating_add(half_h).saturating_add(ry),
            ),
        };
        POINT {
            x: i32::try_from(px).unwrap_or(i32::MAX),
            y: i32::try_from(py).unwrap_or(i32::MAX),
        }
    };

    let cx = left_i64.saturating_add(half_w);
    let cy = top_i64.saturating_add(half_h);
    let s_dx = i64::from(p1.x).saturating_sub(cx);
    let e_dx = i64::from(p2.x).saturating_sub(cx);
    let mut s_dy = i64::from(p1.y).saturating_sub(cy);
    let mut e_dy = i64::from(p2.y).saturating_sub(cy);
    if !clockwise {
        s_dy = s_dy.saturating_neg();
        e_dy = e_dy.saturating_neg();
    }

    let start_idx = ellipse_ray_index(&rel, s_dx, s_dy)
        .checked_rem(total)
        .unwrap_or(0);
    let end_idx = ellipse_ray_index(&rel, e_dx, e_dy)
        .checked_rem(total)
        .unwrap_or(0);
    let start_px = perim_pt(start_idx);
    let end_px = perim_pt(end_idx);

    // Wine: when start and end resolve to the same perimeter point (even from different rays),
    // draw the full ellipse rather than a single dot.
    let is_full_turn = start_idx == end_idx || (start_px.x == end_px.x && start_px.y == end_px.y);
    let span_end = if is_full_turn {
        start_idx.saturating_add(total)
    } else if end_idx < start_idx {
        end_idx.saturating_add(total)
    } else {
        end_idx
    };

    let mut pts: Vec<POINT> = Vec::new();
    let count_est = span_end.saturating_sub(start_idx).saturating_add(2);
    if pts.try_reserve(count_est).is_err() {
        return false;
    }
    let last_i = if is_full_turn {
        span_end
    } else {
        span_end.saturating_add(1)
    };
    for i in start_idx..last_i {
        let pt = perim_pt(i);
        if pts.last().is_none_or(|p| p.x != pt.x || p.y != pt.y) {
            pts.push(pt);
        }
    }
    if is_full_turn
        && pts.len() > 1
        && let (Some(&first), Some(&last)) = (pts.first(), pts.last())
        && first.x == last.x
        && first.y == last.y
    {
        pts.pop();
    }

    if pts.len() < 2 {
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
    // Full turn closes back to pts[0] (excluded by stroke_segment, so every pixel is plotted
    // exactly once — XOR/NOT safe). Open arcs stop before the final endpoint pixel, matching Wine.
    if is_full_turn && let (Some(&last), Some(&first)) = (pts.last(), pts.first()) {
        stroke_segment(
            &mut ctx.memory,
            &bmp,
            &clip,
            last,
            first,
            and,
            xor,
            alternate,
            &mut phase,
        );
    }
    true
}
