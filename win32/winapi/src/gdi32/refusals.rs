//! gdi32 functions refused here, each logged with faked! and exercised by a test (the strict
//! import gate: tools/import_gate.py STRICT), with Wine's behaviour cited for what isn't done.
// provenance-default: wine-informed

use runtime::Context;

use crate::gdi32::{self, HDC};

/// Wine: dlls/win32u/painting.c NtGdiRectangle (the pen's outline, the brush's fill). Neither is
/// drawn here (faked); an unknown DC is FALSE. Strict import gate
/// (StarCraft's storm.dll): it was unimplemented.
#[win32_derive::dllexport(nolock)]
pub fn Rectangle(
    _ctx: &mut Context,
    hdc: HDC,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
) -> bool {
    let rect = {
        let gdi = gdi32::lock();
        let Some(dc) = gdi.dcs.get(hdc) else {
            return false;
        };
        // Wine: dibdrv/graphics.c dibdrv_Rectangle: under GM_ADVANCED the four corners go to
        // dibdrv_PolyPolygon (lp_to_dp, no RTL correction), whose outline includes its right
        // and bottom edges (add_pen_lines_bounds: each point's pixel).
        if dc.mapping.graphics_mode == super::mapping::GM_ADVANCED {
            let corners = [(left, top), (right, top), (right, bottom), (left, bottom)]
                .map(|(x, y)| dc.mapping.lp_to_dp(crate::POINT { x, y }));
            let xs = corners.map(|p| p.x);
            let ys = corners.map(|p| p.y);
            let min = |v: [i32; 4]| v.into_iter().min().unwrap_or(0);
            let max = |v: [i32; 4]| v.into_iter().max().unwrap_or(0);
            crate::RECT {
                left: min(xs),
                top: min(ys),
                right: max(xs).saturating_add(1),
                bottom: max(ys).saturating_add(1),
            }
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
            crate::RECT {
                left: a.x.min(b.x),
                top: a.y.min(b.y),
                right: a.x.max(b.x),
                bottom: a.y.max(b.y),
            }
        }
    };
    // Wine: dibdrv_Rectangle adds the rectangle to the DC's bounds (add_clipped_bounds),
    // though nothing is drawn here.
    super::bounds::add_clipped_bounds(hdc, rect);
    crate::faked::faked!(
        "gdi32",
        "Rectangle: nothing drawn (neither the pen's outline nor the brush's fill)"
    );
    true
}
