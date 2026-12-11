//! GetPixel on every DIB depth (Wine: dlls/win32u/dibdrv/graphics.c dibdrv_GetPixel and
//! dibdrv/primitives.c's pixel_to_colorref_* per format; expected values are those functions'
//! results on the pixels written): a palette index's color (black past the color table), 16-bit
//! mask fields widened to 8 bits, 24/32-bit B, G, R bytes; bottom-up rows; CLR_INVALID outside
//! the bitmap or for an unknown DC.

use runtime::Context;

use crate::{Ptr, gdi32};

const BUF: u32 = 0x3f_0000;
const CLR_INVALID: u32 = 0xffff_ffff;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// A memory DC with a `w` x `h` DIB section (negative `h`: top-down) of `bpp` bits selected,
/// its BITMAPINFOHEADER followed by `table` (color table or BI_BITFIELDS masks); its bits.
fn dib(
    ctx: &mut Context,
    w: i32,
    h: i32,
    bpp: u16,
    compression: u32,
    table: &[u32],
) -> (gdi32::HDC, u32) {
    let mut bi = Vec::new();
    for v in [40u32, w as u32, h as u32] {
        bi.extend_from_slice(&v.to_le_bytes());
    }
    bi.extend_from_slice(&1u16.to_le_bytes());
    bi.extend_from_slice(&bpp.to_le_bytes());
    let used = if compression == 3 {
        0
    } else {
        table.len() as u32
    };
    for v in [compression, 0, 0, 0, used, 0] {
        bi.extend_from_slice(&v.to_le_bytes());
    }
    for v in table {
        bi.extend_from_slice(&v.to_le_bytes());
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, BUF, &bi));
    let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
    let bmp = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BUF), 0, Ptr::new(BUF + 0x800), 0, 0);
    assert!(!bmp.is_null());
    gdi32::SelectObject(ctx, dc, bmp);
    let bits = ctx.memory.read::<u32>(BUF + 0x800);
    assert_ne!(bits, 0);
    (dc, bits)
}

#[test]
fn get_pixel_every_depth() {
    crate::test_util::in_own_process(concat!(module_path!(), "::get_pixel_every_depth"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;

        // 8 bits, top-down, two color table entries (RGBQUAD B, G, R, 0).
        let (dc, bits) = dib(ctx, 4, -2, 8, 0, &[0x0030_2010, 0x0003_0201]);
        assert!(crate::guest::write_bytes(
            &mut ctx.memory,
            bits,
            &[0, 1, 5, 0, 0, 0, 1, 0]
        ));
        assert_eq!(gdi32::GetPixel(ctx, dc, 0, 0), 0x0010_2030);
        assert_eq!(gdi32::GetPixel(ctx, dc, 1, 0), 0x0001_0203);
        assert_eq!(
            gdi32::GetPixel(ctx, dc, 2, 0),
            0,
            "index past the color table: black"
        );
        assert_eq!(gdi32::GetPixel(ctx, dc, 2, 1), 0x0001_0203, "row 1");
        assert_eq!(gdi32::GetPixel(ctx, dc, 4, 0), CLR_INVALID);
        assert_eq!(gdi32::GetPixel(ctx, dc, 0, 2), CLR_INVALID);
        assert_eq!(gdi32::GetPixel(ctx, dc, -1, 0), CLR_INVALID);

        // 16 bits, BI_BITFIELDS 5-6-5, bottom-up: memory row 0 is the bottom one.
        let (dc, bits) = dib(ctx, 2, 2, 16, 3, &[0xf800, 0x07e0, 0x001f]);
        let rows: [u16; 4] = [0x001f, 0x07e0, 0xf800, 0x0000];
        ctx.memory.write(bits, rows);
        assert_eq!(gdi32::GetPixel(ctx, dc, 0, 0), 0x0000_00ff, "top-left: red");
        assert_eq!(
            gdi32::GetPixel(ctx, dc, 1, 1),
            0x0000_ff00,
            "bottom-right: green"
        );
        assert_eq!(
            gdi32::GetPixel(ctx, dc, 0, 1),
            0x00ff_0000,
            "bottom-left: blue"
        );
        assert_eq!(gdi32::GetPixel(ctx, dc, 1, 0), 0);

        // 16 bits, BI_RGB: 5-5-5; 0x4210 is 0x10 in each field, widened to 0x84.
        let (dc, bits) = dib(ctx, 1, -1, 16, 0, &[]);
        ctx.memory.write(bits, 0x4210u16);
        assert_eq!(gdi32::GetPixel(ctx, dc, 0, 0), 0x0084_8484);

        // 24 bits: B, G, R bytes.
        let (dc, bits) = dib(ctx, 2, -1, 24, 0, &[]);
        assert!(crate::guest::write_bytes(
            &mut ctx.memory,
            bits,
            &[0x11, 0x22, 0x33, 0x44, 0x55, 0x66]
        ));
        assert_eq!(gdi32::GetPixel(ctx, dc, 0, 0), 0x0011_2233);
        assert_eq!(gdi32::GetPixel(ctx, dc, 1, 0), 0x0044_5566);

        // 32 bits: B, G, R, X (X ignored).
        let (dc, bits) = dib(ctx, 1, -1, 32, 0, &[]);
        assert!(crate::guest::write_bytes(
            &mut ctx.memory,
            bits,
            &[0x11, 0x22, 0x33, 0x44]
        ));
        assert_eq!(gdi32::GetPixel(ctx, dc, 0, 0), 0x0011_2233);

        // 4 bits: the high nibble is the left pixel.
        let (dc, bits) = dib(ctx, 2, -1, 4, 0, &[0, 0x00ff_ffff, 0x0000_00ff]);
        assert!(crate::guest::write_bytes(&mut ctx.memory, bits, &[0x21]));
        assert_eq!(gdi32::GetPixel(ctx, dc, 0, 0), 0x00ff_0000, "index 2: blue");
        assert_eq!(gdi32::GetPixel(ctx, dc, 1, 0), 0x00ff_ffff);

        // 1 bit: the high bit is the left pixel.
        let (dc, bits) = dib(ctx, 8, -1, 1, 0, &[0, 0x00ff_ffff]);
        assert!(crate::guest::write_bytes(&mut ctx.memory, bits, &[0x40]));
        assert_eq!(gdi32::GetPixel(ctx, dc, 0, 0), 0);
        assert_eq!(gdi32::GetPixel(ctx, dc, 1, 0), 0x00ff_ffff);

        assert_eq!(
            gdi32::GetPixel(ctx, gdi32::HDC::from_raw(0x7777), 0, 0),
            CLR_INVALID
        );
    });
}
