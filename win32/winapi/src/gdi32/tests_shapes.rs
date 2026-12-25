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

            // Non-empty region shifts cleanly; overflow fails without mutating.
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
            assert_eq!(OffsetRgn(&mut ctx, rgn, i32::MAX, 0), RGN_ERROR);
            assert_eq!(GetRgnBox(&mut ctx, rgn, Ptr::new(rc_addr)), SIMPLEREGION);
            assert_eq!(Ptr::<RECT>::new(rc_addr).read(&ctx.memory).unwrap(), box_rc);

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
