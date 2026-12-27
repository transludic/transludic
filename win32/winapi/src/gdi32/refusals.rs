//! Rectangle: rasterize the DC's brush fill and pen outline into the DC's bitmap.
// provenance-default: wine-informed

use runtime::Context;

use crate::gdi32::{self, HDC};

/// Rectangle: fills the interior with the current brush and strokes the border with the current
/// pen under the DC's ROP2 and clip region, updating bounds; an unknown DC returns FALSE.
// Wine: dlls/win32u/painting.c NtGdiRectangle, dlls/win32u/dibdrv/graphics.c dibdrv_Rectangle
#[win32_derive::dllexport(nolock)]
pub fn Rectangle(
    ctx: &mut Context,
    hdc: HDC,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
) -> bool {
    let ((rect, corners, bmp, pen_handle, pen_color, bk, rop2, mapping), pin) = {
        let mut gdi = gdi32::lock();
        let Some(dc) = gdi.dcs.get(hdc) else {
            return false;
        };
        // In GM_ADVANCED the four corners are mapped one by one and joined as they come, the right
        // and bottom ones with the others: Microsoft's SetGraphicsMode ("required if applications want
        // to draw rectangles that are lower-right inclusive") and a run of Wine 12.0-rc1
        // (testdata/pen_pictures.wine.txt "rectangles in GM_ADVANCED").
        let (rect, corners) = if dc.mapping.graphics_mode == super::mapping::GM_ADVANCED {
            let corners = [(left, top), (right, top), (right, bottom), (left, bottom)]
                .map(|(x, y)| dc.mapping.lp_to_dp(crate::POINT { x, y }));
            let xs = corners.map(|p| p.x);
            let ys = corners.map(|p| p.y);
            let min = |v: [i32; 4]| v.into_iter().min().unwrap_or(0);
            let max = |v: [i32; 4]| v.into_iter().max().unwrap_or(0);
            (
                crate::RECT {
                    left: min(xs),
                    top: min(ys),
                    right: max(xs).saturating_add(1),
                    bottom: max(ys).saturating_add(1),
                },
                Some(corners),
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
        let read = (
            rect,
            corners,
            dc.bitmap().clone(),
            dc.pen.0,
            dc.pen.1.0.as_win32(),
            dc.bk_color,
            dc.rop2(),
            dc.mapping,
        );
        // (H55: the pixels stay until the outline, below, is drawn.)
        let pin = gdi.pin_pixels(&[read.2.pixels]);
        (read, pin)
    };
    if rect.left == rect.right || rect.top == rect.bottom {
        return true;
    }
    let log = (!pen_handle.is_null())
        .then(|| super::pen::logpen_of(pen_handle))
        .flatten();
    // A wide, dashed, hatched or patterned pen: stroke.rs draws with it, and it marks more.
    let other_pen = log
        .as_ref()
        .filter(|log| !super::stroke::is_plain(log, &mapping));
    let marked = match other_pen {
        Some(log) => gdi32::lock().dcs.get(hdc).map_or(rect, |dc| {
            super::stroke::pen_box(dc, log, rect, corners.is_some())
        }),
        None => rect,
    };
    // Wine: dibdrv_Rectangle adds the rectangle to the DC's bounds (add_clipped_bounds).
    super::bounds::add_clipped_bounds(hdc, marked);
    if bmp.pixels == 0 {
        crate::faked::faked!(
            "gdi32",
            "Rectangle into a bitmap without pixels (a screen DC's, a new memory DC's 1x1 default): nothing drawn"
        );
        return true;
    }
    let style = log
        .as_ref()
        .map(|log| log.style & super::pen::PS_STYLE_MASK);
    let is_null_pen = style == Some(super::pen::PS_NULL);
    let alternate = style == Some(super::pen::PS_ALTERNATE);
    let pen_color = log.as_ref().map_or(pen_color, |log| log.color);
    let across = rect.right.wrapping_sub(rect.left);
    let down = rect.bottom.wrapping_sub(rect.top);
    if let Some(corners) = &corners {
        // Turned or sheared, or flat: a flat one's outline runs there and back, and a point has
        // none.
        let turned = mapping.world.m12 != 0.0 || mapping.world.m21 != 0.0;
        if other_pen.is_some() || turned || alternate || across == 1 || down == 1 {
            super::stroke::rectangle_corners(&mut ctx.memory, hdc, corners);
            pin.release(ctx);
            return true;
        }
    } else if other_pen.is_some() || alternate || across == 1 && down == 1 && !is_null_pen {
        super::stroke::rectangle(&mut ctx.memory, hdc, rect);
        pin.release(ctx);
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
        pin.release(ctx);
        return true;
    }
    let (ix0, iy0) = (x0.saturating_add(1), y0.saturating_add(1));
    // GM_ADVANCED's polygon is filled under its left and top edges as well (recorded).
    let inside = if corners.is_some() {
        (x0, y0, x1, y1)
    } else {
        (ix0, iy0, x1, y1)
    };
    if inside.0 < x1 && inside.1 < y1 {
        super::fill::fill_rect(&mut ctx.memory, hdc, inside, rop2);
    }
    if rop2 == super::fill::R2_NOP {
        pin.release(ctx);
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
        pin.release(ctx);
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
    pin.release(ctx);
    true
}
