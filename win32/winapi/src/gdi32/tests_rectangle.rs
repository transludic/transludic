// SPDX-License-Identifier: Apache-2.0
//! Rectangle rasterization: 1-bpp monochrome DIB section color-table cases (inverted, normal,
//! SetDIBColorTable-flipped, strange colors), 32-bpp brush+pen, NULL_PEN, NULL_BRUSH, R2_XORPEN
//! corner single-touch, clip region, empty/inverted coordinates, and pixel-less DC guard.
// Wine: dlls/gdi32/tests/bitmap.c (lines 1335..1460)

use runtime::Context;

use crate::{Ptr, gdi32};

const BI: u32 = 0x3f_0000;
const BITS_OUT: u32 = 0x3f_1000;
const COLORS: u32 = 0x3f_2000;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

fn make_mono_dib(
    ctx: &mut Context,
    dc: gdi32::HDC,
    c0: [u8; 3],
    c1: [u8; 3],
) -> (gdi32::HBITMAP, u32) {
    let mut bi = Vec::new();
    bi.extend_from_slice(&40u32.to_le_bytes());
    bi.extend_from_slice(&10i32.to_le_bytes());
    bi.extend_from_slice(&10i32.to_le_bytes());
    bi.extend_from_slice(&1u16.to_le_bytes());
    bi.extend_from_slice(&1u16.to_le_bytes());
    bi.extend_from_slice(&[0; 24]);
    // RGBQUADs: B, G, R, 0
    bi.extend_from_slice(&[c0[2], c0[1], c0[0], 0, c1[2], c1[1], c1[0], 0]);
    assert!(crate::guest::write_bytes(&mut ctx.memory, BI, &bi));
    let hbm = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
    assert!(!hbm.is_null());
    (hbm, ctx.memory.read::<u32>(BITS_OUT))
}

#[test]
fn rectangle_mono_dib_sections_match_wine() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::rectangle_mono_dib_sections_match_wine"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let memdc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());

            // 1. Inverted mono DIB: color[0]=white, color[1]=black -> border=1 (0xff), interior=0.
            let (hbm, bits) = make_mono_dib(ctx, memdc, [0xff, 0xff, 0xff], [0, 0, 0]);
            let old = gdi32::SelectObject(ctx, memdc, hbm);
            assert!(gdi32::Rectangle(ctx, memdc, 0, 0, 10, 10));
            assert_eq!(ctx.memory.read::<u8>(bits), 0xff);
            assert_eq!(ctx.memory.read::<u8>(bits + 4), 0x80);
            gdi32::SelectObject(ctx, memdc, old);
            gdi32::DeleteObject(ctx, hbm);

            // 2. Normal mono DIB: color[0]=black, color[1]=white -> border=0 (0x00), interior=1.
            let (hbm, bits) = make_mono_dib(ctx, memdc, [0, 0, 0], [0xff, 0xff, 0xff]);
            let old = gdi32::SelectObject(ctx, memdc, hbm);
            assert!(gdi32::Rectangle(ctx, memdc, 0, 0, 10, 10));
            assert_eq!(ctx.memory.read::<u8>(bits), 0x00);
            assert_eq!(ctx.memory.read::<u8>(bits + 4), 0x7f);

            // 3. Flip its color table via SetDIBColorTable to inverted.
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                COLORS,
                &[0xff, 0xff, 0xff, 0, 0, 0, 0, 0],
            ));
            assert_eq!(gdi32::SetDIBColorTable(ctx, memdc, 0, 2, COLORS), 2);
            assert!(gdi32::Rectangle(ctx, memdc, 0, 0, 10, 10));
            assert_eq!(ctx.memory.read::<u8>(bits), 0xff);
            assert_eq!(ctx.memory.read::<u8>(bits + 4), 0x80);
            gdi32::SelectObject(ctx, memdc, old);
            gdi32::DeleteObject(ctx, hbm);

            // 4. Strange colors: color[0]=(0xff,0,0), color[1]=(0xfe,0,0) (bitmap.c:1456).
            let (hbm, bits) = make_mono_dib(ctx, memdc, [0xff, 0, 0], [0xfe, 0, 0]);
            let old = gdi32::SelectObject(ctx, memdc, hbm);
            assert!(gdi32::Rectangle(ctx, memdc, 0, 0, 10, 10));
            assert_eq!(ctx.memory.read::<u8>(bits), 0xff);
            assert_eq!(ctx.memory.read::<u8>(bits + 4), 0x80);
            gdi32::SelectObject(ctx, memdc, old);
            gdi32::DeleteObject(ctx, hbm);

            gdi32::DeleteDC(ctx, memdc);
        },
    );
}

#[test]
fn rectangle_32bpp_pen_brush_rop2_and_clip() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::rectangle_32bpp_pen_brush_rop2_and_clip"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            let mut bi = Vec::new();
            bi.extend_from_slice(&40u32.to_le_bytes());
            bi.extend_from_slice(&8i32.to_le_bytes());
            bi.extend_from_slice(&(-8i32).to_le_bytes());
            bi.extend_from_slice(&1u16.to_le_bytes());
            bi.extend_from_slice(&32u16.to_le_bytes());
            bi.extend_from_slice(&[0; 24]);
            assert!(crate::guest::write_bytes(&mut ctx.memory, BI, &bi));
            let dib = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
            assert!(!dib.is_null());
            gdi32::SelectObject(ctx, dc, dib);

            // Solid red pen + solid green brush on [1, 6) x [1, 6) (and inverted coords).
            let red_pen = gdi32::CreatePen(ctx, 0, 1, gdi32::COLORREF::from_rgb(0xff, 0, 0));
            let green_brush = gdi32::CreateSolidBrush(ctx, gdi32::COLORREF::from_rgb(0, 0xff, 0));
            gdi32::SelectObject(ctx, dc, red_pen);
            gdi32::SelectObject(ctx, dc, green_brush);
            assert!(gdi32::Rectangle(ctx, dc, 6, 6, 1, 1));
            assert_eq!(gdi32::GetPixel(ctx, dc, 0, 0), 0);
            assert_eq!(gdi32::GetPixel(ctx, dc, 1, 1), 0x0000_00ff); // red border
            assert_eq!(gdi32::GetPixel(ctx, dc, 5, 5), 0x0000_00ff); // red border
            assert_eq!(gdi32::GetPixel(ctx, dc, 3, 3), 0x0000_ff00); // green interior
            assert_eq!(gdi32::GetPixel(ctx, dc, 6, 6), 0); // exclusive right/bottom

            // NULL_PEN fills [left, right - 1) x [top, bottom - 1) without stroking edges.
            let null_pen = gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::NULL_PEN));
            let blue_brush = gdi32::CreateSolidBrush(ctx, gdi32::COLORREF::from_rgb(0, 0, 0xff));
            gdi32::SelectObject(ctx, dc, null_pen);
            gdi32::SelectObject(ctx, dc, blue_brush);
            assert!(gdi32::Rectangle(ctx, dc, 0, 0, 4, 4));
            assert_eq!(gdi32::GetPixel(ctx, dc, 0, 0), 0x00ff_0000);
            assert_eq!(gdi32::GetPixel(ctx, dc, 2, 2), 0x00ff_0000);
            assert_eq!(gdi32::GetPixel(ctx, dc, 3, 3), 0x0000_ff00); // right-1 / bottom-1 excluded

            // R2_XORPEN with NULL_BRUSH touches each corner pixel exactly once.
            let null_brush = gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::NULL_BRUSH));
            let white_pen = gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::WHITE_PEN));
            gdi32::SelectObject(ctx, dc, null_brush);
            gdi32::SelectObject(ctx, dc, white_pen);
            gdi32::SetROP2(ctx, dc, Ok(gdi32::R2::XORPEN));
            let before_corner = gdi32::GetPixel(ctx, dc, 0, 0);
            let before_interior = gdi32::GetPixel(ctx, dc, 1, 1);
            assert!(gdi32::Rectangle(ctx, dc, 0, 0, 3, 3));
            assert_eq!(gdi32::GetPixel(ctx, dc, 0, 0), before_corner ^ 0x00ff_ffff);
            assert_eq!(gdi32::GetPixel(ctx, dc, 1, 1), before_interior);

            // Empty rectangle draws nothing.
            gdi32::SetROP2(ctx, dc, Ok(gdi32::R2::COPYPEN));
            let before = gdi32::GetPixel(ctx, dc, 4, 4);
            assert!(gdi32::Rectangle(ctx, dc, 4, 4, 4, 7));
            assert_eq!(gdi32::GetPixel(ctx, dc, 4, 4), before);

            // Clip region restricts rasterization.
            let rgn = gdi32::CreateRectRgn(ctx, 5, 5, 8, 8);
            gdi32::SelectClipRgn(ctx, dc, rgn);
            gdi32::SelectObject(ctx, dc, red_pen);
            gdi32::SelectObject(ctx, dc, blue_brush);
            let kept = gdi32::GetPixel(ctx, dc, 2, 2);
            assert!(gdi32::Rectangle(ctx, dc, 0, 0, 8, 8));
            assert_eq!(gdi32::GetPixel(ctx, dc, 2, 2), kept);
            assert_eq!(gdi32::GetPixel(ctx, dc, 6, 6), 0x00ff_0000);
            assert_eq!(gdi32::GetPixel(ctx, dc, 7, 7), 0x0000_00ff);

            gdi32::DeleteObject(ctx, rgn);
            gdi32::DeleteObject(ctx, red_pen);
            gdi32::DeleteObject(ctx, green_brush);
            gdi32::DeleteObject(ctx, blue_brush);
            gdi32::DeleteObject(ctx, dib);
            gdi32::DeleteDC(ctx, dc);
        },
    );
}

#[test]
fn rectangle_under_rotated_gm_advanced_draws_polygon_not_bbox() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::rectangle_under_rotated_gm_advanced_draws_polygon_not_bbox"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            let mut bi = Vec::new();
            bi.extend_from_slice(&40u32.to_le_bytes());
            bi.extend_from_slice(&32i32.to_le_bytes());
            bi.extend_from_slice(&(-32i32).to_le_bytes());
            bi.extend_from_slice(&1u16.to_le_bytes());
            bi.extend_from_slice(&32u16.to_le_bytes());
            bi.extend_from_slice(&[0; 24]);
            assert!(crate::guest::write_bytes(&mut ctx.memory, BI, &bi));
            let dib = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
            assert!(!dib.is_null());
            gdi32::SelectObject(ctx, dc, dib);

            // GM_ADVANCED with 45-degree rotation centered at (16, 16):
            // square [-8, 8] x [-8, 8] rotates to a diamond with vertices at
            // (16, 5), (27, 16), (16, 27), (5, 16). The bounding-box corner (6, 6) lies
            // outside the diamond and must remain 0!
            assert_ne!(gdi32::SetGraphicsMode(ctx, dc, 2), 0); // GM_ADVANCED
            let c = std::f32::consts::FRAC_1_SQRT_2;
            let xform: [f32; 6] = [c, c, -c, c, 16.0, 16.0];
            let xf_bytes: Vec<u8> = xform.iter().flat_map(|f| f.to_le_bytes()).collect();
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                COLORS,
                &xf_bytes
            ));
            assert!(gdi32::SetWorldTransform(ctx, dc, COLORS));

            let green = gdi32::CreateSolidBrush(ctx, gdi32::COLORREF::from_rgb(0, 0xff, 0));
            let red_pen = gdi32::CreatePen(ctx, 0, 1, gdi32::COLORREF::from_rgb(0xff, 0, 0));
            gdi32::SelectObject(ctx, dc, green);
            gdi32::SelectObject(ctx, dc, red_pen);
            assert!(gdi32::Rectangle(ctx, dc, -8, -8, 8, 8));

            // Reset to identity world transform so GetPixel queries device coordinates directly.
            assert!(gdi32::ModifyWorldTransform(ctx, dc, 0, 1)); // MWT_IDENTITY
            assert_eq!(
                gdi32::GetPixel(ctx, dc, 16, 16),
                0x0000_ff00,
                "diamond center filled green"
            );
            assert_eq!(
                gdi32::GetPixel(ctx, dc, 6, 6),
                0,
                "bounding-box corner outside rotated diamond must stay untouched"
            );
            assert_eq!(
                gdi32::GetPixel(ctx, dc, 26, 6),
                0,
                "top-right bounding-box corner must stay untouched"
            );

            gdi32::DeleteObject(ctx, red_pen);
            gdi32::DeleteObject(ctx, green);
            gdi32::DeleteObject(ctx, dib);
            gdi32::DeleteDC(ctx, dc);
        },
    );
}
