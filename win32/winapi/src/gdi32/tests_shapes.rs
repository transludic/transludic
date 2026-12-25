// SPDX-License-Identifier: Apache-2.0
//! Tests for OffsetRgn, PaintRgn, Polyline, PolyPolyline, RoundRect, Arc, and ExtEscape.

use runtime::Context;

use crate::{
    Ptr, RECT,
    gdi32::{
        self, Arc, Bitmap, COLORREF, CreateRectRgn, CreateSolidBrush, DeleteObject, ExtEscape,
        GetPixel, GetRgnBox, HDC, NULLREGION, OffsetRgn, PaintRgn, PolyPolyline, Polyline,
        RGN_ERROR, RoundRect, SIMPLEREGION, SelectObject,
    },
};

fn dib_dc(ctx: &mut Context, at: u32, w: u32, h: u32) -> HDC {
    let bytes = vec![0u8; (w * h * 4) as usize];
    crate::guest::write_bytes(&mut ctx.memory, at, &bytes);
    let mut bmp = Bitmap::new_simple(w, h, at);
    bmp.bgrx = true;
    bmp.dib = true;
    gdi32::lock().new_memory_dc(bmp)
}

#[test]
fn offset_rgn_and_paint_rgn() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::offset_rgn_and_paint_rgn"),
        || {
            let mut ctx = crate::test_util::context();
            let rc_addr = 0x2000u32;

            // Invalid handle -> RGN_ERROR.
            assert_eq!(OffsetRgn(&mut ctx, gdi32::HGDIOBJ::null(), 5, 5), RGN_ERROR);

            // Empty region stays NULLREGION.
            let empty = CreateRectRgn(&mut ctx, 0, 0, 0, 0);
            assert_eq!(OffsetRgn(&mut ctx, empty, 10, 20), NULLREGION);

            // Non-empty region shifts cleanly; wrapping 32-bit addition matches Wine's
            // REGION_OffsetRegion.
            let rgn = CreateRectRgn(&mut ctx, 1, 2, 4, 5);
            assert_eq!(OffsetRgn(&mut ctx, rgn, 3, 4), SIMPLEREGION);
            assert_eq!(GetRgnBox(&mut ctx, rgn, Ptr::new(rc_addr)), SIMPLEREGION);
            let box_rc = Ptr::<RECT>::new(rc_addr).read(&ctx.memory).unwrap();
            assert_eq!(
                box_rc,
                RECT {
                    left: 4,
                    top: 6,
                    right: 7,
                    bottom: 9
                }
            );
            let wrap_rgn = CreateRectRgn(&mut ctx, 10, 20, 30, 40);
            assert_eq!(OffsetRgn(&mut ctx, wrap_rgn, i32::MAX, 0), SIMPLEREGION);
            assert_eq!(
                GetRgnBox(&mut ctx, wrap_rgn, Ptr::new(rc_addr)),
                SIMPLEREGION
            );
            assert_eq!(
                Ptr::<RECT>::new(rc_addr).read(&ctx.memory).unwrap(),
                RECT {
                    left: 10i32.wrapping_add(i32::MAX),
                    top: 20,
                    right: 30i32.wrapping_add(i32::MAX),
                    bottom: 40,
                }
            );
            DeleteObject(&mut ctx, wrap_rgn);

            // PaintRgn fills region pixels with the selected brush.
            let hdc = dib_dc(&mut ctx, 0x3000, 12, 12);
            let brush = CreateSolidBrush(&mut ctx, COLORREF::from_rgb(0x10, 0x20, 0x30));
            let old = SelectObject(&mut ctx, hdc, brush);
            assert!(PaintRgn(&mut ctx, hdc, rgn));
            assert_eq!(GetPixel(&mut ctx, hdc, 4, 6), 0x0030_2010);
            assert_eq!(GetPixel(&mut ctx, hdc, 6, 8), 0x0030_2010);
            assert_eq!(GetPixel(&mut ctx, hdc, 3, 6), 0);
            assert_eq!(GetPixel(&mut ctx, hdc, 7, 6), 0);
            assert!(!PaintRgn(&mut ctx, HDC::null(), rgn));
            assert!(!PaintRgn(&mut ctx, hdc, gdi32::HGDIOBJ::null()));

            SelectObject(&mut ctx, hdc, old);
            DeleteObject(&mut ctx, brush);
            DeleteObject(&mut ctx, rgn);
            DeleteObject(&mut ctx, empty);
        },
    );
}

#[test]
fn polyline_polypolyline_roundrect_arc_and_extescape() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::polyline_polypolyline_roundrect_arc_and_extescape"
        ),
        || {
            let mut ctx = crate::test_util::context();
            let hdc = dib_dc(&mut ctx, 0x4000, 16, 16);
            let pen = gdi32::CreatePen(&mut ctx, 0, 1, COLORREF::from_rgb(0xff, 0, 0));
            let old_pen = SelectObject(&mut ctx, hdc, pen);
            let brush = CreateSolidBrush(&mut ctx, COLORREF::from_rgb(0, 0xff, 0));
            let old_brush = SelectObject(&mut ctx, hdc, brush);

            // Polyline draws horizontal line (1,1)->(6,1), excluding endpoint (6,1).
            let pts_addr = 0x2000u32;
            let pts: [i32; 4] = [1, 1, 6, 1];
            let pt_bytes: Vec<u8> = pts.iter().flat_map(|v| v.to_le_bytes()).collect();
            crate::guest::write_bytes(&mut ctx.memory, pts_addr, &pt_bytes);
            assert!(Polyline(&mut ctx, hdc, pts_addr, 2));
            assert_eq!(GetPixel(&mut ctx, hdc, 1, 1), 0x0000_00ff);
            assert_eq!(GetPixel(&mut ctx, hdc, 5, 1), 0x0000_00ff);
            assert_eq!(GetPixel(&mut ctx, hdc, 6, 1), 0);
            assert!(!Polyline(&mut ctx, hdc, pts_addr, 1));
            assert!(!Polyline(&mut ctx, HDC::null(), pts_addr, 2));

            // PolyPolyline draws two disconnected segments.
            let multi_pts: [i32; 8] = [1, 3, 5, 3, 1, 5, 5, 5];
            let multi_bytes: Vec<u8> = multi_pts.iter().flat_map(|v| v.to_le_bytes()).collect();
            crate::guest::write_bytes(&mut ctx.memory, pts_addr, &multi_bytes);
            let counts_addr = 0x2100u32;
            let counts: [u32; 2] = [2, 2];
            let count_bytes: Vec<u8> = counts.iter().flat_map(|v| v.to_le_bytes()).collect();
            crate::guest::write_bytes(&mut ctx.memory, counts_addr, &count_bytes);
            assert!(PolyPolyline(&mut ctx, hdc, pts_addr, counts_addr, 2));
            assert_eq!(GetPixel(&mut ctx, hdc, 2, 3), 0x0000_00ff);
            assert_eq!(GetPixel(&mut ctx, hdc, 2, 5), 0x0000_00ff);
            assert_eq!(GetPixel(&mut ctx, hdc, 2, 4), 0);

            // RoundRect fills interior green and strokes border red while rounding corners.
            let hdc_rr = dib_dc(&mut ctx, 0x5000, 16, 16);
            SelectObject(&mut ctx, hdc_rr, pen);
            SelectObject(&mut ctx, hdc_rr, brush);
            assert!(RoundRect(&mut ctx, hdc_rr, 1, 1, 15, 15, 6, 6));
            assert_eq!(GetPixel(&mut ctx, hdc_rr, 8, 8), 0x0000_ff00); // interior green
            assert_eq!(GetPixel(&mut ctx, hdc_rr, 8, 1), 0x0000_00ff); // top edge red
            assert_eq!(GetPixel(&mut ctx, hdc_rr, 1, 1), 0); // rounded corner left clear
            assert!(!RoundRect(&mut ctx, HDC::null(), 1, 1, 15, 15, 6, 6));

            // Arc draws top half of circle (from right to left, CCW).
            let hdc_arc = dib_dc(&mut ctx, 0x6000, 16, 16);
            SelectObject(&mut ctx, hdc_arc, pen);
            assert!(Arc(&mut ctx, hdc_arc, 2, 2, 14, 14, 14, 8, 2, 8));
            assert_eq!(GetPixel(&mut ctx, hdc_arc, 8, 2), 0x0000_00ff); // top midpoint lit
            assert_eq!(GetPixel(&mut ctx, hdc_arc, 8, 13), 0); // bottom half not lit
            assert!(!Arc(&mut ctx, HDC::null(), 2, 2, 14, 14, 14, 8, 2, 8));

            // ExtEscape returns 0 cleanly for valid and invalid DCs.
            assert_eq!(ExtEscape(&mut ctx, hdc, 8, 0, 0, 0, 0), 0);
            assert_eq!(ExtEscape(&mut ctx, HDC::null(), 8, 0, 0, 0, 0), 0);

            SelectObject(&mut ctx, hdc, old_pen);
            SelectObject(&mut ctx, hdc, old_brush);
            DeleteObject(&mut ctx, pen);
            DeleteObject(&mut ctx, brush);
        },
    );
}

#[test]
fn polyline_clips_far_offscreen_segment_preserving_ps_alternate_parity() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::polyline_clips_far_offscreen_segment_preserving_ps_alternate_parity"
        ),
        || {
            let mut ctx = crate::test_util::context();
            let hdc = dib_dc(&mut ctx, 0x4000, 16, 16);
            // PS_COSMETIC (0) | PS_ALTERNATE (8) with red color.
            let lb_addr = 0x2200u32;
            let mut lb = Vec::with_capacity(12);
            lb.extend_from_slice(&0u32.to_le_bytes()); // BS_SOLID
            lb.extend_from_slice(&COLORREF::from_rgb(0xff, 0, 0).as_win32().to_le_bytes());
            lb.extend_from_slice(&0u32.to_le_bytes());
            crate::guest::write_bytes(&mut ctx.memory, lb_addr, &lb);
            let pen = gdi32::ExtCreatePen(&mut ctx, 8, 1, lb_addr, 0, 0);
            assert!(!pen.is_null());
            let old_pen = SelectObject(&mut ctx, hdc, pen);

            // Segment starting far off-screen at x = -100_000 (even) to x = 10 on y = 5:
            // step = x - (-100_000) = x + 100_000, so even x in 0..10 are lit and odd x stay 0.
            let pts_addr = 0x2000u32;
            let pts: [i32; 4] = [-100_000, 5, 10, 5];
            let pt_bytes: Vec<u8> = pts.iter().flat_map(|v| v.to_le_bytes()).collect();
            crate::guest::write_bytes(&mut ctx.memory, pts_addr, &pt_bytes);
            assert!(Polyline(&mut ctx, hdc, pts_addr, 2));
            for x in 0..10 {
                let expected = if x & 1 == 0 { 0x0000_00ff } else { 0 };
                assert_eq!(GetPixel(&mut ctx, hdc, x, 5), expected, "x={x}");
            }
            assert_eq!(GetPixel(&mut ctx, hdc, 10, 5), 0);

            // Odd start x = -100_001 shifts PS_ALTERNATE parity: odd x in 0..10 are lit on y = 7.
            let pts_odd: [i32; 4] = [-100_001, 7, 10, 7];
            let odd_bytes: Vec<u8> = pts_odd.iter().flat_map(|v| v.to_le_bytes()).collect();
            crate::guest::write_bytes(&mut ctx.memory, pts_addr, &odd_bytes);
            assert!(Polyline(&mut ctx, hdc, pts_addr, 2));
            for x in 0..10 {
                let expected = if x & 1 == 1 { 0x0000_00ff } else { 0 };
                assert_eq!(GetPixel(&mut ctx, hdc, x, 7), expected, "odd start x={x}");
            }

            SelectObject(&mut ctx, hdc, old_pen);
            DeleteObject(&mut ctx, pen);
        },
    );
}

#[test]
fn polyline_carries_ps_alternate_phase_across_corners() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::polyline_carries_ps_alternate_phase_across_corners"
        ),
        || {
            let mut ctx = crate::test_util::context();
            let hdc = dib_dc(&mut ctx, 0x4000, 16, 16);
            let lb_addr = 0x2200u32;
            let mut lb = Vec::with_capacity(12);
            lb.extend_from_slice(&0u32.to_le_bytes()); // BS_SOLID
            lb.extend_from_slice(&COLORREF::from_rgb(0xff, 0, 0).as_win32().to_le_bytes());
            lb.extend_from_slice(&0u32.to_le_bytes());
            crate::guest::write_bytes(&mut ctx.memory, lb_addr, &lb);
            let pen = gdi32::ExtCreatePen(&mut ctx, 8, 1, lb_addr, 0, 0); // PS_ALTERNATE
            assert!(!pen.is_null());
            let old_pen = SelectObject(&mut ctx, hdc, pen);

            // 3-point L-shape: (0,0)->(3,0) has 3 steps (0 lit, 1 off, 2 lit), so the second
            // segment starting at (3,0) starts at phase=3 (odd): (3,0) is off, (3,1) is lit,
            // (3,2) is off. Without phase carry, (3,0) would be lit right next to (2,0).
            let pts_addr = 0x2000u32;
            let pts: [i32; 6] = [0, 0, 3, 0, 3, 3];
            let pt_bytes: Vec<u8> = pts.iter().flat_map(|v| v.to_le_bytes()).collect();
            crate::guest::write_bytes(&mut ctx.memory, pts_addr, &pt_bytes);
            assert!(Polyline(&mut ctx, hdc, pts_addr, 3));
            assert_eq!(GetPixel(&mut ctx, hdc, 0, 0), 0x0000_00ff);
            assert_eq!(GetPixel(&mut ctx, hdc, 1, 0), 0);
            assert_eq!(GetPixel(&mut ctx, hdc, 2, 0), 0x0000_00ff);
            assert_eq!(GetPixel(&mut ctx, hdc, 3, 0), 0, "corner pixel must be off");
            assert_eq!(GetPixel(&mut ctx, hdc, 3, 1), 0x0000_00ff);
            assert_eq!(GetPixel(&mut ctx, hdc, 3, 2), 0);

            SelectObject(&mut ctx, hdc, old_pen);
            DeleteObject(&mut ctx, pen);
        },
    );
}

#[test]
fn round_rect_corner_continuity_and_small_corner_fallback() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::round_rect_corner_continuity_and_small_corner_fallback"
        ),
        || {
            let mut ctx = crate::test_util::context_of(0x4_0000);
            let hdc = dib_dc(&mut ctx, 0x4000, 64, 64);
            let pen = gdi32::CreatePen(&mut ctx, 0, 1, COLORREF::from_rgb(0xff, 0, 0));
            let brush = CreateSolidBrush(&mut ctx, COLORREF::from_rgb(0, 0xff, 0));
            let old_pen = SelectObject(&mut ctx, hdc, pen);
            let old_brush = SelectObject(&mut ctx, hdc, brush);

            // 20x20 rounded corners on [0, 50) x [0, 50): row 0 starts at x=6, row 1 starts at
            // x=4, so column 5 on row 1 MUST be a pen pixel (no corner gap).
            assert!(RoundRect(&mut ctx, hdc, 0, 0, 50, 50, 20, 20));
            assert_eq!(GetPixel(&mut ctx, hdc, 6, 0), 0x0000_00ff, "row 0 start");
            assert_eq!(GetPixel(&mut ctx, hdc, 4, 1), 0x0000_00ff, "row 1 start");
            assert_eq!(
                GetPixel(&mut ctx, hdc, 5, 1),
                0x0000_00ff,
                "row 1 col 5 bridges to row 0 col 6 without a gap"
            );
            assert_eq!(
                GetPixel(&mut ctx, hdc, 44, 1),
                0x0000_00ff,
                "right corner mirror col 44 bridges without a gap"
            );
            // Every row 0..=24 must have its left outline 8-connected to the row below.
            for y in 0..24i32 {
                let mut left_pen = |row: i32| -> Vec<i32> {
                    (0..25)
                        .filter(|&x| GetPixel(&mut ctx, hdc, x, row) == 0x0000_00ff)
                        .collect()
                };
                let cur = left_pen(y);
                let nxt = left_pen(y + 1);
                assert!(!cur.is_empty() && !nxt.is_empty(), "empty outline at y={y}");
                let connected = cur
                    .iter()
                    .any(|&x0| nxt.iter().any(|&x1| (x0 - x1).abs() <= 1));
                assert!(
                    connected,
                    "gap in corner outline between y={y} and {}",
                    y + 1
                );
            }

            // Corner width or height <= 2 falls back to a plain Rectangle (corners lit!).
            let hdc_fb = dib_dc(&mut ctx, 0x1_0000, 16, 16);
            SelectObject(&mut ctx, hdc_fb, pen);
            SelectObject(&mut ctx, hdc_fb, brush);
            assert!(RoundRect(&mut ctx, hdc_fb, 1, 1, 10, 10, 2, 8));
            assert_eq!(
                GetPixel(&mut ctx, hdc_fb, 1, 1),
                0x0000_00ff,
                "ew <= 2 must draw a plain rectangle including (1,1)"
            );
            assert_eq!(GetPixel(&mut ctx, hdc_fb, 9, 9), 0x0000_00ff);

            SelectObject(&mut ctx, hdc, old_pen);
            SelectObject(&mut ctx, hdc, old_brush);
            DeleteObject(&mut ctx, pen);
            DeleteObject(&mut ctx, brush);
        },
    );
}

#[test]
fn arc_non_circular_ellipse_and_full_turn_xor() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::arc_non_circular_ellipse_and_full_turn_xor"
        ),
        || {
            let mut ctx = crate::test_util::context_of(0x4_0000);
            let hdc = dib_dc(&mut ctx, 0x4000, 64, 32);
            let pen = gdi32::CreatePen(&mut ctx, 0, 1, COLORREF::from_rgb(0xff, 0, 0));
            let old_pen = SelectObject(&mut ctx, hdc, pen);

            // Flat ellipse [2, 62) x [6, 26) -> rx=29.5, ry=9.5, center=(31.5, 15.5).
            // Ray 1 at (61, 6) has dx=29.5, dy=9.5 -> parametric angle atan2(1, 1) = pi/4,
            // so start point is near (31.5 + 29.5*0.707, 15.5 - 9.5*0.707) = (52, 9).
            // Ray 2 at (2, 6) has dx=-29.5, dy=9.5 -> parametric angle 3*pi/4, end near (11, 9).
            assert!(Arc(&mut ctx, hdc, 2, 6, 62, 26, 61, 6, 2, 6));
            // Top of the ellipse (x=31..32, y=6) must be lit.
            assert_eq!(GetPixel(&mut ctx, hdc, 31, 6), 0x0000_00ff);
            // Right extremity (x=61, y=15) is outside [pi/4, 3*pi/4] so must stay unlit!
            // (With the old non-parametric atan2 bug, start angle was ~18 deg, lighting near x=60.)
            assert_eq!(GetPixel(&mut ctx, hdc, 60, 14), 0, "outside parametric arc");
            assert_eq!(
                GetPixel(&mut ctx, hdc, 61, 15),
                0,
                "right extreme outside arc"
            );
            // Check continuity: every column x in 12..=51 has at least one lit pixel in y=6..=11.
            for x in 12..=51i32 {
                let any_lit = (6..=11).any(|y| GetPixel(&mut ctx, hdc, x, y) == 0x0000_00ff);
                assert!(any_lit, "gap in flat ellipse arc at x={x}");
            }

            // Full-turn XOR arc: start pixel must NOT be double-drawn (no hole!).
            let hdc_xor = dib_dc(&mut ctx, 0x1_0000, 32, 32);
            let white_pen =
                gdi32::GetStockObject(&mut ctx, Ok(gdi32::GetStockObjectArg::WHITE_PEN));
            SelectObject(&mut ctx, hdc_xor, white_pen);
            gdi32::SetROP2(&mut ctx, hdc_xor, Ok(gdi32::R2::XORPEN));
            // Circle [4, 29) x [4, 29), center (16, 16), radius 12; start == end == (28, 16).
            assert!(Arc(&mut ctx, hdc_xor, 4, 4, 29, 29, 28, 16, 28, 16));
            assert_eq!(
                GetPixel(&mut ctx, hdc_xor, 28, 16),
                0x00ff_ffff,
                "full-turn XOR start pixel must be drawn once, not cancelled out"
            );
            assert_eq!(GetPixel(&mut ctx, hdc_xor, 16, 4), 0x00ff_ffff);
            assert_eq!(GetPixel(&mut ctx, hdc_xor, 4, 16), 0x00ff_ffff);
            assert_eq!(GetPixel(&mut ctx, hdc_xor, 16, 28), 0x00ff_ffff);

            SelectObject(&mut ctx, hdc, old_pen);
            DeleteObject(&mut ctx, pen);
        },
    );
}
