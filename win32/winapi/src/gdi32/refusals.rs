//! Rectangle: rasterize the DC's brush fill and pen outline into the DC's bitmap.
// provenance-default: wine-informed

use runtime::Context;

use crate::gdi32::{self, HDC};

/// Rectangle: fills the interior with the current brush and strokes the border with the current
/// pen under the DC's ROP2 and clip region, updating bounds; an unknown DC returns FALSE.
// Wine: dlls/win32u/painting.c NtGdiRectangle, dlls/win32u/dibdrv/graphics.c dibdrv_Rectangle
#[win32_derive::dllexport]
pub fn Rectangle(
    ctx: &mut Context,
    hdc: HDC,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
) -> bool {
    let (rect, rotated_corners, bmp, pen_handle, pen_color, bk, rop2) = {
        let gdi = gdi32::lock();
        let Some(dc) = gdi.dcs.get(hdc) else {
            return false;
        };
        // Wine: dibdrv/graphics.c dibdrv_Rectangle: under GM_ADVANCED the four corners go to
        // dibdrv_PolyPolygon (lp_to_dp, no RTL correction), whose outline includes its right
        // and bottom edges (add_pen_lines_bounds: each point's pixel).
        let (rect, rotated_corners) = if dc.mapping.graphics_mode == super::mapping::GM_ADVANCED {
            let corners = [(left, top), (right, top), (right, bottom), (left, bottom)]
                .map(|(x, y)| dc.mapping.lp_to_dp(crate::POINT { x, y }));
            let xs = corners.map(|p| p.x);
            let ys = corners.map(|p| p.y);
            let min = |v: [i32; 4]| v.into_iter().min().unwrap_or(0);
            let max = |v: [i32; 4]| v.into_iter().max().unwrap_or(0);
            let rotated =
                (dc.mapping.world.m12 != 0.0 || dc.mapping.world.m21 != 0.0).then_some(corners);
            (
                crate::RECT {
                    left: min(xs),
                    top: min(ys),
                    right: max(xs).saturating_add(1),
                    bottom: max(ys).saturating_add(1),
                },
                rotated,
            )
        } else {
            // Wine: dibdrv/graphics.c get_device_rect (lp_to_dp, then put in order; with
            // rtl_correction, as Rectangle passes, LAYOUT_RTL first moves both x edges one left).
            let shift = i32::from(dc.mapping.layout & gdi32::LAYOUT_RTL != 0);
            let a = dc.mapping.lp_to_dp(crate::POINT {
                x: left.wrapping_sub(shift),
                y: top,
            });
            let b = dc.mapping.lp_to_dp(crate::POINT {
                x: right.wrapping_sub(shift),
                y: bottom,
            });
            (
                crate::RECT {
                    left: a.x.min(b.x),
                    top: a.y.min(b.y),
                    right: a.x.max(b.x),
                    bottom: a.y.max(b.y),
                },
                None,
            )
        };
        (
            rect,
            rotated_corners,
            dc.bitmap().clone(),
            dc.pen.0,
            dc.pen.1.0.as_win32(),
            dc.bk_color,
            dc.rop2(),
        )
    };
    if rect.left == rect.right || rect.top == rect.bottom {
        return true;
    }
    // A wide, dashed, hatched or patterned pen: stroke.rs draws with it.
    let other_pen = super::stroke::has_other_pen(hdc);
    // Wine: dibdrv_Rectangle adds the rectangle to the DC's bounds (add_clipped_bounds).
    super::bounds::add_clipped_bounds(hdc, super::stroke::drawn_box(hdc, rect, other_pen));
    if bmp.pixels == 0 {
        crate::faked::faked!(
            "gdi32",
            "Rectangle into a bitmap without pixels (a screen DC's, a new memory DC's 1x1 default): nothing drawn"
        );
        return true;
    }
    let (is_null_pen, alternate, pen_color) = if pen_handle.is_null() {
        (false, false, pen_color)
    } else if let Some(log) = super::pen::logpen_of(pen_handle) {
        let style = log.style & super::pen::PS_STYLE_MASK;
        let is_null = style == super::pen::PS_NULL;
        let alternate = style == super::pen::PS_ALTERNATE;
        (is_null, alternate, log.color)
    } else {
        (false, false, pen_color)
    };
    let one_pixel = rect.right.wrapping_sub(rect.left) == 1
        && rect.bottom.wrapping_sub(rect.top) == 1
        && !is_null_pen;
    if other_pen || (rotated_corners.is_none() && (alternate || one_pixel)) {
        super::stroke::rectangle(&mut ctx.memory, hdc, rect, rotated_corners);
        return true;
    }
    if let Some([c0, c1, c2, c3]) = rotated_corners {
        // Wine: dibdrv_Rectangle under rotated/sheared GM_ADVANCED draws the 4-sided polygon.
        let edges = [(c0, c1), (c1, c2), (c2, c3), (c3, c0)];
        let y_start = i64::from(rect.top).max(0);
        let y_end = i64::from(rect.bottom).min(i64::from(bmp.height));
        for y in y_start..y_end {
            let mut xs = Vec::with_capacity(4);
            for (a, b) in edges {
                let (ay, by) = (i64::from(a.y), i64::from(b.y));
                if (ay <= y && y < by) || (by <= y && y < ay) {
                    let dy = by.saturating_sub(ay);
                    if dy != 0 {
                        let x = f64::from(a.x)
                            + (y.saturating_sub(ay) as f64) * (f64::from(b.x) - f64::from(a.x))
                                / (dy as f64);
                        if x.is_finite() {
                            xs.push(x.round() as i32);
                        }
                    }
                }
            }
            xs.sort_unstable();
            if let Ok(yi) = i32::try_from(y) {
                for span in xs.chunks_exact(2) {
                    if let (Some(&x0), Some(&x1)) = (span.first(), span.get(1))
                        && x0 < x1
                    {
                        super::fill::fill_rect(
                            &mut ctx.memory,
                            hdc,
                            (x0, yi, x1, yi.saturating_add(1)),
                            rop2,
                        );
                    }
                }
            }
        }
        if is_null_pen || rop2 == super::fill::R2_NOP {
            return true;
        }
        let pixel = if matches!(
            rop2,
            super::fill::R2_BLACK | super::fill::R2_NOT | super::fill::R2_WHITE
        ) {
            Some(0)
        } else {
            super::fill::pixel_color(hdc, &bmp, pen_color, bk, true)
        };
        let Some(pixel) = pixel else {
            crate::faked::faked!(
                "gdi32",
                "Rectangle pen outline into a bitmap of 8 bits or fewer without a colour table: nothing drawn"
            );
            return true;
        };
        let (and, xor) = super::fill::rop2_masks(rop2, pixel);
        let clip = super::draw_clip::DrawClip::of(hdc);
        let mut phase = 0u64;
        for (a, b) in edges {
            super::shapes::stroke_segment(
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
        return true;
    }
    let (x0, y0) = (rect.left, rect.top);
    let (x1, y1) = (rect.right.saturating_sub(1), rect.bottom.saturating_sub(1));
    if is_null_pen {
        // Wine: dlls/win32u/dibdrv/graphics.c dibdrv_Rectangle: with PS_NULL, fill
        // [left, right - 1) x [top, bottom - 1).
        if x0 < x1 && y0 < y1 {
            super::fill::fill_rect(&mut ctx.memory, hdc, (x0, y0, x1, y1), rop2);
        }
        return true;
    }
    let (ix0, iy0) = (x0.saturating_add(1), y0.saturating_add(1));
    if ix0 < x1 && iy0 < y1 {
        super::fill::fill_rect(&mut ctx.memory, hdc, (ix0, iy0, x1, y1), rop2);
    }
    if rop2 == super::fill::R2_NOP {
        return true;
    }
    let pixel = if matches!(
        rop2,
        super::fill::R2_BLACK | super::fill::R2_NOT | super::fill::R2_WHITE
    ) {
        Some(0)
    } else {
        super::fill::pixel_color(hdc, &bmp, pen_color, bk, true)
    };
    let Some(pixel) = pixel else {
        crate::faked::faked!(
            "gdi32",
            "Rectangle pen outline into a bitmap of 8 bits or fewer without a colour table: nothing drawn"
        );
        return true;
    };
    let (and, xor) = super::fill::rop2_masks(rop2, pixel);
    let clip = super::draw_clip::DrawClip::of(hdc);
    // Four disjoint edge rects so corner pixels are written once (exact under R2_XORPEN/R2_NOT).
    let mut edges = Vec::with_capacity(4);
    edges.push((x0, y0, rect.right, iy0));
    if y0 < y1 {
        edges.push((x0, y1, rect.right, rect.bottom));
    }
    if iy0 < y1 {
        edges.push((x0, iy0, ix0, y1));
        if x0 < x1 {
            edges.push((x1, iy0, rect.right, y1));
        }
    }
    for edge in edges {
        for r in clip.rects(edge) {
            super::fill::solid_rect(&mut ctx.memory, &bmp, r, and, xor);
        }
    }
    true
}
