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

            // AA7: Wine dibdrv_RoundRect with 20x20 corners on [0, 50) x [0, 50) starts
            // top-left rows 0, 1, 2, 3 at x = 7, 5, 4, 3 respectively (matching Wine's
            // ellipse_first_quadrant(20, 20)).
            assert!(RoundRect(&mut ctx, hdc, 0, 0, 50, 50, 20, 20));
            for (y, want_start) in [(0, 7), (1, 5), (2, 4), (3, 3)] {
                assert_eq!(
                    GetPixel(&mut ctx, hdc, want_start - 1, y),
                    0,
                    "row {y} col {} outside corner must stay 0",
                    want_start - 1
                );
                assert_eq!(
                    GetPixel(&mut ctx, hdc, want_start, y),
                    0x0000_00ff,
                    "row {y} must start at col {want_start} (Wine)"
                );
            }
            // Row 1 col 6 bridges to row 0 col 7 without a gap, and mirrored right corner too.
            assert_eq!(GetPixel(&mut ctx, hdc, 6, 1), 0x0000_00ff);
            assert_eq!(GetPixel(&mut ctx, hdc, 43, 1), 0x0000_00ff);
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

            // AA7: 3x3, 4x4, and 5x5 corners each cut off the single corner pixel (matching Wine).
            for (i, corner) in [3i32, 4, 5].into_iter().enumerate() {
                let addr = 0x1_0000 + (i as u32) * 0x1000;
                let hdc_c = dib_dc(&mut ctx, addr, 16, 16);
                SelectObject(&mut ctx, hdc_c, pen);
                SelectObject(&mut ctx, hdc_c, brush);
                assert!(RoundRect(&mut ctx, hdc_c, 1, 1, 12, 12, corner, corner));
                assert_eq!(
                    GetPixel(&mut ctx, hdc_c, 1, 1),
                    0,
                    "{corner}x{corner} corner must cut off (1,1)"
                );
                assert_eq!(
                    GetPixel(&mut ctx, hdc_c, 2, 1),
                    0x0000_00ff,
                    "{corner}x{corner} corner must light (2,1)"
                );
                assert_eq!(
                    GetPixel(&mut ctx, hdc_c, 1, 2),
                    0x0000_00ff,
                    "{corner}x{corner} corner must light (1,2)"
                );
            }

            // Tall/thin corner (ew=3, eh=20): vertical tip must reach y=0 and y=49 so the pen
            // outline encloses the brush fill completely.
            let hdc_tall = dib_dc(&mut ctx, 0x1_c000, 50, 50);
            SelectObject(&mut ctx, hdc_tall, pen);
            SelectObject(&mut ctx, hdc_tall, brush);
            assert!(RoundRect(&mut ctx, hdc_tall, 0, 0, 50, 50, 3, 20));
            assert_eq!(
                GetPixel(&mut ctx, hdc_tall, 25, 0),
                0x0000_00ff,
                "tall-corner RoundRect top outline must sit at y=0"
            );
            assert_eq!(
                GetPixel(&mut ctx, hdc_tall, 25, 49),
                0x0000_00ff,
                "tall-corner RoundRect bottom outline must sit at y=49"
            );

            // Corner width or height <= 2 falls back to a plain Rectangle (corners lit!).
            let hdc_fb = dib_dc(&mut ctx, 0x1_8000, 16, 16);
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
            let mut ctx = crate::test_util::context_of(0x8_0000);
            let hdc = dib_dc(&mut ctx, 0x4000, 64, 32);
            let pen = gdi32::CreatePen(&mut ctx, 0, 1, COLORREF::from_rgb(0xff, 0, 0));
            let old_pen = SelectObject(&mut ctx, hdc, pen);

            // Flat ellipse [2, 62) x [6, 26), ray 1 at (61, 6), ray 2 at (2, 6).
            assert!(Arc(&mut ctx, hdc, 2, 6, 62, 26, 61, 6, 2, 6));
            assert_eq!(GetPixel(&mut ctx, hdc, 31, 6), 0x0000_00ff);
            assert_eq!(GetPixel(&mut ctx, hdc, 60, 14), 0, "outside arc");
            assert_eq!(
                GetPixel(&mut ctx, hdc, 61, 15),
                0,
                "right extreme outside arc"
            );
            for x in 12..=51i32 {
                let any_lit = (6..=11).any(|y| GetPixel(&mut ctx, hdc, x, y) == 0x0000_00ff);
                assert!(any_lit, "gap in flat ellipse arc at x={x}");
            }

            // AA3: Full 20x20 circle matches Wine's exact 52 pixels (4 symmetric reflections of
            // Wine's ellipse_first_quadrant(20, 20) 13 points).
            let hdc_20 = dib_dc(&mut ctx, 0x1_0000, 20, 20);
            SelectObject(&mut ctx, hdc_20, pen);
            assert!(Arc(&mut ctx, hdc_20, 0, 0, 20, 20, 20, 10, 20, 10));
            let q0_wine: [(i32, i32); 13] = [
                (19, 10),
                (19, 11),
                (19, 12),
                (18, 13),
                (18, 14),
                (17, 15),
                (16, 16),
                (15, 17),
                (14, 18),
                (13, 18),
                (12, 19),
                (11, 19),
                (10, 19),
            ];
            let mut expected_20 = std::collections::BTreeSet::new();
            for (x, y) in q0_wine {
                expected_20.insert((x, y));
                expected_20.insert((19 - x, y));
                expected_20.insert((x, 19 - y));
                expected_20.insert((19 - x, 19 - y));
            }
            assert_eq!(expected_20.len(), 52);
            let mut actual_20 = std::collections::BTreeSet::new();
            for y in 0..20i32 {
                for x in 0..20i32 {
                    if GetPixel(&mut ctx, hdc_20, x, y) == 0x0000_00ff {
                        actual_20.insert((x, y));
                    }
                }
            }
            assert_eq!(
                actual_20, expected_20,
                "20x20 Arc must match Wine's exact 52 pixels"
            );

            // AA3: Full 100x100 circle has exact 280 pixels, perfect 4-way symmetry, and no gaps.
            let hdc_100 = dib_dc(&mut ctx, 0x2_0000, 100, 100);
            SelectObject(&mut ctx, hdc_100, pen);
            assert!(Arc(&mut ctx, hdc_100, 0, 0, 100, 100, 100, 50, 100, 50));
            let mut actual_100 = std::collections::BTreeSet::new();
            for y in 0..100i32 {
                for x in 0..100i32 {
                    if GetPixel(&mut ctx, hdc_100, x, y) == 0x0000_00ff {
                        actual_100.insert((x, y));
                    }
                }
            }
            assert_eq!(actual_100.len(), 280, "100x100 circle pixel count");
            for &(x, y) in &actual_100 {
                assert!(actual_100.contains(&(99 - x, y)), "x symmetry at ({x},{y})");
                assert!(actual_100.contains(&(x, 99 - y)), "y symmetry at ({x},{y})");
                let has_neighbor = (-1..=1).any(|dx| {
                    (-1..=1)
                        .any(|dy| (dx != 0 || dy != 0) && actual_100.contains(&(x + dx, y + dy)))
                });
                assert!(has_neighbor, "isolated pixel at ({x},{y})");
            }

            // AA8: Open Arc excludes its final endpoint pixel so two meeting arcs drawn with
            // R2_XORPEN cover the exact 52-pixel circle with zero cancelled/shared pixels.
            let hdc_xor = dib_dc(&mut ctx, 0x4_0000, 20, 20);
            let white_pen =
                gdi32::GetStockObject(&mut ctx, Ok(gdi32::GetStockObjectArg::WHITE_PEN));
            SelectObject(&mut ctx, hdc_xor, white_pen);
            gdi32::SetROP2(&mut ctx, hdc_xor, Ok(gdi32::R2::XORPEN));
            // Top half: (20, 10) -> (0, 10), then bottom half: (0, 10) -> (20, 10).
            assert!(Arc(&mut ctx, hdc_xor, 0, 0, 20, 20, 20, 10, 0, 10));
            // End pixel of top half is NOT drawn yet.
            assert_eq!(
                GetPixel(&mut ctx, hdc_xor, 0, 10),
                0,
                "open arc excludes end"
            );
            assert!(Arc(&mut ctx, hdc_xor, 0, 0, 20, 20, 0, 10, 20, 10));
            let mut xor_20 = std::collections::BTreeSet::new();
            for y in 0..20i32 {
                for x in 0..20i32 {
                    if GetPixel(&mut ctx, hdc_xor, x, y) == 0x00ff_ffff {
                        xor_20.insert((x, y));
                    }
                }
            }
            assert_eq!(
                xor_20, expected_20,
                "two meeting XOR arcs must form the exact 52-pixel circle"
            );

            // AA8: Distinct rays that resolve to the same perimeter pixel draw the full ellipse
            // (not a 1-pixel dot).
            let hdc_same = dib_dc(&mut ctx, 0x5_0000, 20, 20);
            SelectObject(&mut ctx, hdc_same, pen);
            // Both (200, 9) and (100, 5) have different slopes (1/190 vs 5/90) that both
            // resolve to perimeter pixel (19, 8) -> full 52-pixel circle.
            assert!(Arc(&mut ctx, hdc_same, 0, 0, 20, 20, 200, 9, 100, 5));
            let mut same_20 = std::collections::BTreeSet::new();
            for y in 0..20i32 {
                for x in 0..20i32 {
                    if GetPixel(&mut ctx, hdc_same, x, y) == 0x0000_00ff {
                        same_20.insert((x, y));
                    }
                }
            }
            assert_eq!(
                same_20, expected_20,
                "start and end hitting the same pixel must draw the full ellipse"
            );

            // Tall/thin ellipses (w < h): vertical-tip completion must reach y=0 and y=h-1.
            let hdc_thin2 = dib_dc(&mut ctx, 0x5_4000, 8, 12);
            SelectObject(&mut ctx, hdc_thin2, pen);
            assert!(Arc(&mut ctx, hdc_thin2, 0, 0, 2, 10, 2, 5, 2, 5));
            assert_eq!(GetPixel(&mut ctx, hdc_thin2, 0, 0), 0x0000_00ff);
            assert_eq!(GetPixel(&mut ctx, hdc_thin2, 1, 0), 0x0000_00ff);
            assert_eq!(GetPixel(&mut ctx, hdc_thin2, 0, 9), 0x0000_00ff);
            assert_eq!(GetPixel(&mut ctx, hdc_thin2, 1, 9), 0x0000_00ff);

            let hdc_thin3 = dib_dc(&mut ctx, 0x5_8000, 8, 24);
            SelectObject(&mut ctx, hdc_thin3, pen);
            assert!(Arc(&mut ctx, hdc_thin3, 0, 0, 3, 20, 3, 10, 3, 10));
            assert_eq!(GetPixel(&mut ctx, hdc_thin3, 1, 0), 0x0000_00ff);
            assert_eq!(GetPixel(&mut ctx, hdc_thin3, 1, 19), 0x0000_00ff);

            // Four cardinal quarter-arcs (+X -> +Y -> -X -> -Y -> +X) XOR'd together must cover
            // the exact 52-pixel circle with zero overlaps and zero gaps (including exact -Y pole).
            let hdc_q = dib_dc(&mut ctx, 0x5_c000, 20, 20);
            SelectObject(&mut ctx, hdc_q, white_pen);
            gdi32::SetROP2(&mut ctx, hdc_q, Ok(gdi32::R2::XORPEN));
            assert!(Arc(&mut ctx, hdc_q, 0, 0, 20, 20, 20, 10, 10, 0));
            assert!(Arc(&mut ctx, hdc_q, 0, 0, 20, 20, 10, 0, 0, 10));
            assert!(Arc(&mut ctx, hdc_q, 0, 0, 20, 20, 0, 10, 10, 20));
            assert!(Arc(&mut ctx, hdc_q, 0, 0, 20, 20, 10, 20, 20, 10));
            let mut q_20 = std::collections::BTreeSet::new();
            for y in 0..20i32 {
                for x in 0..20i32 {
                    if GetPixel(&mut ctx, hdc_q, x, y) == 0x00ff_ffff {
                        q_20.insert((x, y));
                    }
                }
            }
            assert_eq!(
                q_20, expected_20,
                "four cardinal quarter-arcs XOR'd must form the exact 52-pixel circle"
            );

            SelectObject(&mut ctx, hdc, old_pen);
            DeleteObject(&mut ctx, pen);
        },
    );
}
