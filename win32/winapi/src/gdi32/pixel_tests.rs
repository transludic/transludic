//! GetPixel on DIB sections. Expected values from Wine 12's source: dlls/win32u/painting.c
//! NtGdiGetPixel (no DC: CLR_INVALID) and dlls/win32u/dibdrv/graphics.c dibdrv_GetPixel (the
//! point through lp_to_dp; outside the DIB: CLR_INVALID; else pixel_to_colorref), with
//! dibdrv/primitives.c pixel_to_colorref_888 (32 bpp: R, G, B from bytes 2, 1, 0, the fourth
//! byte dropped) and pixel_to_colorref_masks/get_field (16 bpp 5-5-5: each field's top bits
//! repeated below, 0x1f -> 0xff, 0x10 -> 0x84). Wine's tests/bitmap.c _test_color checks
//! GetPixel only after SetPixel, which doesn't draw here, so the bits are written directly.

use super::*;
use crate::{Ptr, gdi32};

const BI: u32 = 0x3f_0000;
const BITS_OUT: u32 = 0x3f_1000;
const CLR_INVALID: u32 = 0xffff_ffff;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// A width x height DIB section of `bpp` bits (BI_RGB) selected into a new DC.
fn dib(ctx: &mut Context, width: i32, height: i32, bpp: u16) -> (HDC, u32) {
    let mut bi = Vec::new();
    bi.extend_from_slice(&40u32.to_le_bytes());
    bi.extend_from_slice(&width.to_le_bytes());
    bi.extend_from_slice(&height.to_le_bytes());
    bi.extend_from_slice(&1u16.to_le_bytes());
    bi.extend_from_slice(&bpp.to_le_bytes());
    bi.extend_from_slice(&[0; 24]);
    assert!(crate::guest::write_bytes(&mut ctx.memory, BI, &bi));
    let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
    let bmp = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
    assert!(!bmp.is_null());
    gdi32::SelectObject(ctx, dc, bmp);
    (dc, ctx.memory.read::<u32>(BITS_OUT))
}

#[test]
fn get_pixel_as_wine() {
    crate::test_util::in_own_process(concat!(module_path!(), "::get_pixel_as_wine"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        // 8x8 bottom-up 32 bpp: the top row is stored last.
        let (dc, bits) = dib(ctx, 8, 8, 32);
        // Pixel i is i: its blue byte, so its COLORREF is i << 16.
        for i in 0..64u32 {
            ctx.memory.write::<u32>(bits + 4 * i, i);
        }
        ctx.memory.write::<u32>(bits + 4 * (7 * 8 + 1), 0xaabb_ccdd);
        assert_eq!(GetPixel(ctx, dc, 1, 0), 0x00dd_ccbb);
        assert_eq!(GetPixel(ctx, dc, 0, 0), 56 << 16);
        assert_eq!(GetPixel(ctx, dc, 7, 7), 7 << 16);
        assert_eq!(GetPixel(ctx, dc, 3, 6), (8 + 3) << 16);
        for (x, y) in [(-1, 0), (0, -1), (8, 0), (0, 8), (i32::MIN, i32::MAX)] {
            assert_eq!(GetPixel(ctx, dc, x, y), CLR_INVALID, "({x}, {y})");
        }
        // Through the viewport origin: logical (0, 0) is device (2, 3).
        assert!(gdi32::SetViewportOrgEx(ctx, dc, 2, 3, 0));
        assert_eq!(GetPixel(ctx, dc, 0, 0), (4 * 8 + 2) << 16);
        assert_eq!(GetPixel(ctx, dc, 6, 0), CLR_INVALID);
        assert_eq!(GetPixel(ctx, HDC::null(), 0, 0), CLR_INVALID);
        assert_eq!(GetPixel(ctx, HDC::from_raw(0xdead), 0, 0), CLR_INVALID);
        // A screen DC: refused (faked; Wine would read the screen).
        let screen = gdi32::CreateCompatibleDC(ctx, HDC::null());
        gdi32::lock().dcs.get_mut(screen).unwrap().display = true;
        assert_eq!(GetPixel(ctx, screen, 0, 0), CLR_INVALID);

        // 4x2 top-down 16 bpp, 5-5-5.
        let (dc, bits) = dib(ctx, 4, -2, 16);
        for (i, p) in [0x7fffu16, 0x001f, 0x0010, 0x7c00].iter().enumerate() {
            ctx.memory.write::<u16>(bits + 2 * i as u32, *p);
        }
        assert_eq!(GetPixel(ctx, dc, 0, 0), 0x00ff_ffff);
        assert_eq!(GetPixel(ctx, dc, 1, 0), 0x00ff_0000);
        assert_eq!(GetPixel(ctx, dc, 2, 0), 0x0084_0000);
        assert_eq!(GetPixel(ctx, dc, 3, 0), 0x0000_00ff);
        assert_eq!(GetPixel(ctx, dc, 0, 1), 0);
        assert_eq!(GetPixel(ctx, dc, 0, 2), CLR_INVALID);
    });
}
