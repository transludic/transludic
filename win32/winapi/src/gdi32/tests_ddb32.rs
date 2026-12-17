//! 32-bit device bitmaps keep Windows' B, G, R, X layout, the X byte included. The checks are
//! Wine's dlls/gdi32/tests/bitmap.c test_32bit_ddb (lines 4044-4120): StretchBlt of a
//! CreateBitmap 32-bit DDB into a 32-bit DIB copies 0x40201008 whole (4080); GdiAlphaBlend
//! reads the X byte as source alpha (4093, 4098); a 32-bit DIB pattern PatBlt into the DDB and
//! BitBlt out keeps the pattern's X byte (4109), a 24-bit pattern's is 0 (4119).
// provenance: wine-data dlls/gdi32/tests/bitmap.c test_32bit_ddb (ported checks: attribution only)

use runtime::Context;

use crate::gdi32::{self, HDC};

const BI: u32 = 0x3f_0000;
const BITS_OUT: u32 = 0x3f_1000;
const SRC: u32 = 0x3f_2000;
const SRCCOPY: u32 = 0x00cc_0020;
const PATCOPY: u32 = 0x00f0_0021;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// The test's 1x1 top-down BI_RGB header of `bpp` bits at BI, with `color` after it (the
/// pattern brush's one pixel).
fn header(ctx: &mut Context, bpp: u16, color: u32) {
    ctx.memory.write::<[u32; 3]>(BI, [40, 1, (-1i32) as u32]);
    ctx.memory.write::<[u16; 2]>(BI + 12, [1, bpp]);
    ctx.memory.write::<[u32; 6]>(BI + 16, [0; 6]);
    ctx.memory.write::<u32>(BI + 40, color);
}

#[test]
fn ddb32_keeps_its_x_byte() {
    crate::test_util::in_own_process(concat!(module_path!(), "::ddb32_keeps_its_x_byte"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let color_src = 0x4020_1008u32;
        ctx.memory.write::<u32>(SRC, color_src);
        let hdc_src = gdi32::CreateCompatibleDC(ctx, HDC::null());
        let bmp_src = gdi32::CreateBitmap(ctx, 1, 1, 1, 32, SRC);
        assert!(!bmp_src.is_null());
        gdi32::SelectObject(ctx, hdc_src, bmp_src);

        let hdc_dst = gdi32::CreateCompatibleDC(ctx, HDC::null());
        header(ctx, 32, 0);
        let bmp_dst = gdi32::CreateDIBSection(
            ctx,
            hdc_dst,
            crate::Ptr::new(BI),
            0,
            crate::Ptr::new(BITS_OUT),
            0,
            0,
        );
        assert!(!bmp_dst.is_null());
        let bits = ctx.memory.read::<u32>(BITS_OUT);
        gdi32::SelectObject(ctx, hdc_dst, bmp_dst);

        assert!(gdi32::StretchBlt(
            ctx, hdc_dst, 0, 0, 1, 1, hdc_src, 0, 0, 1, 1, SRCCOPY
        ));
        assert_eq!(ctx.memory.read::<u32>(bits), color_src, "bitmap.c:4080");

        // GdiAlphaBlend: constant alpha 128, then per-pixel (the X byte, 0x40) as well.
        for (format, want, line) in [(0u8, 0x6050_4844u32, 4093), (1, 0x9080_7874, 4098)] {
            ctx.memory.write::<u32>(bits, 0x8080_8080);
            let ftn = u32::from_le_bytes([0, 0, 128, format]);
            assert!(crate::msimg32::AlphaBlend(
                ctx, hdc_dst, 0, 0, 1, 1, hdc_src, 0, 0, 1, 1, ftn
            ));
            assert_eq!(ctx.memory.read::<u32>(bits), want, "bitmap.c:{line}");
        }

        for (bpp, want, line) in [(32u16, 0x2030_4050u32, 4109), (24, 0x0030_4050, 4119)] {
            header(ctx, bpp, 0x2030_4050);
            let brush = gdi32::CreateDIBPatternBrushPt(ctx, BI, 0);
            assert!(!brush.is_null());
            gdi32::SelectObject(ctx, hdc_src, brush);
            assert!(gdi32::PatBlt(ctx, hdc_src, 0, 0, 1, 1, PATCOPY));
            assert!(gdi32::BitBlt(
                ctx, hdc_dst, 0, 0, 1, 1, hdc_src, 0, 0, SRCCOPY
            ));
            assert_eq!(ctx.memory.read::<u32>(bits), want, "bitmap.c:{line}");
            let black = gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::BLACK_BRUSH));
            gdi32::SelectObject(ctx, hdc_src, black);
            gdi32::DeleteObject(ctx, brush);
        }
    });
}
