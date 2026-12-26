// provenance: clean
//! Unit tests for PS_ALTERNATE cosmetic pen drawing in LineTo (A5-06).

use crate::{
    Ptr,
    gdi32::{
        COLORREF, CreateBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, ExtCreatePen, GetPixel,
        HDC, LineTo, MoveToEx, SelectObject, SetBkMode, SetPixel,
    },
};

#[test]
fn ps_alternate_draws_every_other_pixel_on_mono_and_32bpp() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::ps_alternate_draws_every_other_pixel_on_mono_and_32bpp"
        ),
        || {
            let mut ctx = crate::test_util::context_of(4 << 20);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
            crate::kernel32::mappings().set_limit(4 << 20);
            let ctx = &mut ctx;

            // LOGBRUSH: BS_SOLID (0), white (0x00ffffff), hatch 0.
            let lb = 0x2000u32;
            ctx.memory.write::<[u32; 3]>(lb, [0, 0x00ff_ffff, 0]);
            let pen = ExtCreatePen(ctx, 8, 1, lb, 0, 0); // PS_COSMETIC | PS_ALTERNATE
            assert!(!pen.is_null());

            // 1bpp monochrome bitmap (matches Wine pen.c test_ps_alternate cases).
            let hdc = CreateCompatibleDC(ctx, HDC::null());
            let bmp1 = CreateBitmap(ctx, 8, 1, 1, 1, 0);
            assert!(!bmp1.is_null());
            assert!(!SelectObject(ctx, hdc, bmp1).is_null());
            assert!(!SelectObject(ctx, hdc, pen).is_null());
            assert_ne!(SetBkMode(ctx, hdc, 1), 0); // TRANSPARENT

            let cases: &[(i32, i32, &str)] = &[
                (0, 1, "10000000"),
                (0, 2, "10000000"),
                (0, 3, "10100000"),
                (0, 4, "10100000"),
                (1, 4, "01010000"),
                (1, 5, "01010000"),
                (4, 8, "00001010"),
            ];
            for &(x0, x1, expected) in cases {
                for x in 0..8 {
                    SetPixel(ctx, hdc, x, 0, COLORREF::from_rgb(0, 0, 0));
                }
                assert!(MoveToEx(ctx, hdc, x0, 0, Ptr::new(0)));
                assert!(LineTo(ctx, hdc, x1, 0));
                let got: String = (0..8)
                    .map(|x| {
                        if GetPixel(ctx, hdc, x, 0) != 0 {
                            '1'
                        } else {
                            '0'
                        }
                    })
                    .collect();
                assert_eq!(got, expected, "1bpp line {x0}..{x1}");
            }

            // 32bpp bitmap path (simple bitmap) also draws alternating pixels.
            let bmp32 = CreateBitmap(ctx, 8, 1, 1, 32, 0);
            assert!(!SelectObject(ctx, hdc, bmp32).is_null());
            assert!(MoveToEx(ctx, hdc, 1, 0, Ptr::new(0)));
            assert!(LineTo(ctx, hdc, 6, 0));
            let got32: String = (0..8)
                .map(|x| {
                    if GetPixel(ctx, hdc, x, 0) != 0 {
                        '1'
                    } else {
                        '0'
                    }
                })
                .collect();
            assert_eq!(got32, "01010100");

            assert!(DeleteDC(ctx, hdc));
            assert!(DeleteObject(ctx, bmp1));
            assert!(DeleteObject(ctx, bmp32));
            assert!(DeleteObject(ctx, pen));
        },
    );
}
