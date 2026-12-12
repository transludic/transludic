//! Logical brushes, UnrealizeObject and GetNearestColor. Checks from Wine's
//! dlls/gdi32/tests/brush.c (test_solid_brush, test_hatch_brush, test_pattern_brush) and
//! gdiobj.c (UnrealizeObject(NULL)); GetNearestColor's expected values are Wine's
//! dlls/win32u/dibdrv (make_rgb_colorref, rgb_to_pixel_* then pixel_to_colorref_*) on them.

use runtime::Context;

use crate::{Ptr, gdi32};

const BUF: u32 = 0x3f_0000;
const OUT: u32 = 0x3e_0000;
const CLR_INVALID: u32 = 0xffff_ffff;
const BS_SOLID: u32 = 0;
const BS_NULL: u32 = 1;
const BS_HATCHED: u32 = 2;
const BS_PATTERN: u32 = 3;
const BS_INDEXED: u32 = 4;
const BS_PATTERN8X8: u32 = 7;
const BS_DIBPATTERN8X8: u32 = 8;
const BS_MONOPATTERN: u32 = 9;
const HS_API_MAX: u32 = 12;
const HS_DIAGCROSS: u32 = 5;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

fn rgb(r: u8, g: u8, b: u8) -> gdi32::COLORREF {
    gdi32::COLORREF::from_rgb(r, g, b)
}

/// GetObjectW's LOGBRUSH of `h`: (returned size, lbStyle, lbColor, lbHatch).
fn logbrush(ctx: &mut Context, h: gdi32::HGDIOBJ) -> (u32, u32, u32, u32) {
    assert!(crate::guest::write_bytes(&mut ctx.memory, OUT, &[0x55; 12]));
    let n = gdi32::GetObjectW(ctx, h, 12, OUT);
    let w = |i: u32| ctx.memory.read::<u32>(OUT + i);
    (n, w(0), w(4), w(8))
}

/// CreateBrushIndirect of LOGBRUSH { style, color, hatch }.
fn indirect(ctx: &mut Context, style: u32, color: u32, hatch: u32) -> gdi32::HGDIOBJ {
    let mut lb = Vec::new();
    for v in [style, color, hatch] {
        lb.extend_from_slice(&v.to_le_bytes());
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, BUF, &lb));
    gdi32::CreateBrushIndirect(ctx, BUF)
}

#[test]
fn solid_brush_described() {
    crate::test_util::in_own_process(concat!(module_path!(), "::solid_brush_described"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        // brush.c test_solid_brush: a solid brush and the stock ones are BS_SOLID in their
        // colour; a deleted brush describes nothing.
        let brush = gdi32::CreateSolidBrush(ctx, rgb(0, 0, 255));
        assert_eq!(logbrush(ctx, brush), (12, BS_SOLID, 0x00ff_0000, 0));
        let stock = gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::LTGRAY_BRUSH));
        assert_eq!(logbrush(ctx, stock).2, 0x00c0_c0c0);
        assert!(gdi32::DeleteObject(ctx, brush));
        assert_eq!(gdi32::GetObjectW(ctx, brush, 12, OUT), 0);
        // A NULL buffer: the whole LOGBRUSH's size (BRUSH_GetObject).
        let brush = gdi32::CreateSolidBrush(ctx, rgb(1, 2, 3));
        assert_eq!(gdi32::GetObjectW(ctx, brush, 0, 0), 12);
    });
}

#[test]
fn hatch_brush_styles() {
    crate::test_util::in_own_process(concat!(module_path!(), "::hatch_brush_styles"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        // brush.c test_hatch_brush (83-116).
        for i in 0..20 {
            crate::kernel32::set_last_error(0xdead_beef);
            let brush = gdi32::CreateHatchBrush(ctx, i, rgb(12, 34, 56));
            if i < HS_API_MAX {
                assert!(!brush.is_null(), "brush.c:95 style {i}");
                let (n, style, color, hatch) = logbrush(ctx, brush);
                assert_eq!(n, 12, "brush.c:97");
                assert_eq!(color, 0x0038_220c, "brush.c:98");
                if i <= HS_DIAGCROSS {
                    assert_eq!((style, hatch), (BS_HATCHED, i), "brush.c:101-102");
                } else {
                    assert_eq!((style, hatch), (BS_SOLID, 0), "brush.c:106-107");
                }
                assert!(gdi32::DeleteObject(ctx, brush));
            } else {
                assert!(brush.is_null(), "brush.c:113 style {i}");
                assert_eq!(crate::kernel32::last_error(), 0xdead_beef, "brush.c:114");
            }
        }
    });
}

#[test]
fn brush_indirect_styles() {
    crate::test_util::in_own_process(concat!(module_path!(), "::brush_indirect_styles"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        // Wine: dlls/gdi32/objects.c CreateBrushIndirect's cases.
        let null = indirect(ctx, BS_NULL, 0x1234, 0);
        let stock = gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::NULL_BRUSH));
        assert_eq!(null, stock, "BS_NULL: the stock NULL_BRUSH");
        assert_eq!(logbrush(ctx, null), (12, BS_NULL, 0, 0));
        let solid = indirect(ctx, BS_SOLID, 0x0012_3456, 99);
        assert_eq!(logbrush(ctx, solid), (12, BS_SOLID, 0x0012_3456, 0));
        let hatched = indirect(ctx, BS_HATCHED, 0x0001_0203, 3);
        assert_eq!(logbrush(ctx, hatched), (12, BS_HATCHED, 0x0001_0203, 3));
        assert!(indirect(ctx, BS_HATCHED, 0, HS_API_MAX).is_null());
        // brush.c test_pattern_brush (148-160): BS_PATTERN8X8 is BS_PATTERN, colour 0, the
        // bitmap handle kept.
        let bitmap = gdi32::CreateCompatibleBitmap(ctx, gdi32::HDC::null(), 8, 8);
        assert!(!bitmap.is_null());
        let pattern = indirect(ctx, BS_PATTERN8X8, 0x12345, bitmap.to_raw());
        assert!(!pattern.is_null(), "brush.c:152");
        assert_eq!(
            logbrush(ctx, pattern),
            (12, BS_PATTERN, 0, bitmap.to_raw()),
            "brush.c:155-158"
        );
        // A pattern of something that isn't a bitmap: NULL (store_brush_pattern's copy_bitmap).
        assert!(indirect(ctx, BS_PATTERN, 0, solid.to_raw()).is_null());
        // brush.c 261-277: BS_DIBPATTERN8X8, BS_MONOPATTERN and BS_INDEXED are refused.
        for style in [BS_DIBPATTERN8X8, BS_MONOPATTERN, BS_INDEXED, 99] {
            assert!(indirect(ctx, style, 0, BUF).is_null(), "style {style}");
        }
        // An unreadable LOGBRUSH: NULL.
        assert!(gdi32::CreateBrushIndirect(ctx, 0xffff_fff0).is_null());
    });
}

#[test]
fn unrealize_object() {
    crate::test_util::in_own_process(concat!(module_path!(), "::unrealize_object"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        // gdiobj.c:102-106: NULL is FALSE, the last error left alone.
        crate::kernel32::set_last_error(0);
        assert!(!gdi32::UnrealizeObject(ctx, gdi32::HGDIOBJ::null()));
        assert_eq!(crate::kernel32::last_error(), 0);
        // NtGdiUnrealizeObject: TRUE for a GDI object, FALSE for an unknown handle.
        let brush = gdi32::CreateSolidBrush(ctx, rgb(1, 2, 3));
        assert!(gdi32::UnrealizeObject(ctx, brush));
        assert!(gdi32::DeleteObject(ctx, brush));
        assert!(!gdi32::UnrealizeObject(ctx, brush));
    });
}

/// A memory DC with a `w` x 1 DIB section of `bpp` bits selected, its BITMAPINFOHEADER
/// followed by `table` (colour table or BI_BITFIELDS masks).
fn dib_dc(ctx: &mut Context, bpp: u16, compression: u32, table: &[u32]) -> gdi32::HDC {
    let mut bi = Vec::new();
    for v in [40u32, 4, 1] {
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
    dc
}

#[test]
fn nearest_color_every_depth() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::nearest_color_every_depth"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let near =
                |ctx: &mut Context, dc, c: u32| gdi32::GetNearestColor(ctx, dc, gdi32::COLORREF(c));
            // NtGdiGetNearestColor: an unknown DC is CLR_INVALID.
            assert_eq!(near(ctx, gdi32::HDC::from_raw(0x1234), 0), CLR_INVALID);

            // A new memory DC's 1x1 monochrome bitmap: black or white, whichever is nearer.
            let mono = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            assert_eq!(near(ctx, mono, 0x0080_8080), 0x00ff_ffff);
            assert_eq!(near(ctx, mono, 0x007f_7f7f), 0);

            // 32 bits: the colour itself; the top byte of a plain colour is dropped.
            let dc = dib_dc(ctx, 32, 0, &[]);
            assert_eq!(near(ctx, dc, 0x0012_3456), 0x0012_3456);
            assert_eq!(near(ctx, dc, 0x0212_3456), 0x0012_3456, "PALETTERGB");
            // PALETTEINDEX: the default palette's entry 13 (red); past its 20 entries entry 0.
            assert_eq!(near(ctx, dc, 0x0100_000d), 0x0000_00ff);
            assert_eq!(near(ctx, dc, 0x0100_012c), 0);
            // DIBINDEX without a colour table: black.
            assert_eq!(near(ctx, dc, 0x10ff_0001), 0);

            // 16 bits 5-5-5: each channel's top 5 bits, widened (put_field / pixel_to_colorref_555).
            let dc = dib_dc(ctx, 16, 0, &[]);
            assert_eq!(near(ctx, dc, 0x00ff_0708), 0x00ff_0008);
            assert_eq!(near(ctx, dc, 0x0084_4221), 0x0084_4221);
            // 5-6-5 BI_BITFIELDS: green keeps 6 bits (0x07 -> 0x04).
            let dc = dib_dc(ctx, 16, 3, &[0xf800, 0x07e0, 0x001f]);
            assert_eq!(near(ctx, dc, 0x00ff_0708), 0x00ff_0408);

            // 8 bits, two entries: the nearer one; DIBINDEX picks an entry, black past the table.
            // The table is 256 entries, those past biClrUsed black (bitmapinfo_from_user_bitmapinfo
            // pads to 1 << biBitCount), so black itself is an exact match.
            let dc = dib_dc(ctx, 8, 0, &[0x0030_2010, 0x00f0_e0d0]);
            assert_eq!(near(ctx, dc, 0x0000_0000), 0);
            assert_eq!(near(ctx, dc, 0x0012_2232), 0x0010_2030);
            assert_eq!(near(ctx, dc, 0x00ff_ffff), 0x00d0_e0f0);
            assert_eq!(near(ctx, dc, 0x10ff_0001), 0x00d0_e0f0);
            assert_eq!(near(ctx, dc, 0x10ff_0005), 0);
        },
    );
}
