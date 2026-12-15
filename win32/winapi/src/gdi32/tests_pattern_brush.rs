//! Pattern brushes filling (PatBlt) and CreateBrushIndirect's DIB pattern styles. The checks
//! are Wine's dlls/gdi32/tests: brush.c test_palette_brush (DIB_PAL_COLORS patterns resolved
//! through the DC's palette at fill time, lines 376-401), test_pattern_brush (CreateBrushIndirect
//! BS_DIBPATTERNPT, 201-211; a brush outliving its bitmap still paints it, 278-328, on DIB
//! sections here) and bitmap.c test_bitmap_colors (a monochrome DDB pattern into a monochrome
//! DDB is copied as it is, whatever the DC's colours: line 1653).
// provenance: wine-data dlls/gdi32/tests/brush.c, dlls/gdi32/tests/bitmap.c (ported checks: attribution only)

use runtime::Context;

use crate::gdi32::{self, COLORREF, HDC, HGDIOBJ};

const BI: u32 = 0x3f_0000;
const BITS_OUT: u32 = 0x3f_1000;
const PAL: u32 = 0x3f_2000;
const PAT: u32 = 0x3f_4000;
const OUT: u32 = 0x3f_6000;
const PATCOPY: u32 = 0x00f0_0021;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// A bottom-up 32-bit BI_RGB DIB section, w x h: its handle and bits' address.
fn dib32(ctx: &mut Context, w: i32, h: i32) -> (HGDIOBJ, u32) {
    ctx.memory.write::<[u32; 3]>(BI, [40, w as u32, h as u32]);
    ctx.memory.write::<[u16; 2]>(BI + 12, [1, 32]);
    ctx.memory.write::<[u32; 6]>(BI + 16, [0; 6]);
    let bmp = gdi32::CreateDIBSection(
        ctx,
        HDC::null(),
        crate::Ptr::new(BI),
        0,
        crate::Ptr::new(BITS_OUT),
        0,
        0,
    );
    assert!(!bmp.is_null());
    (bmp, ctx.memory.read::<u32>(BITS_OUT))
}

/// A LOGPALETTE of 256 grey entries (red `red_step` * i, green and blue 2 * i) at PAL.
fn palette(ctx: &mut Context, red_step: u32) -> HGDIOBJ {
    ctx.memory.write::<[u16; 2]>(PAL, [0x300, 256]);
    for i in 0..256u32 {
        let e = [(i * red_step) as u8, (i * 2) as u8, (i * 2) as u8, 0];
        ctx.memory.write::<[u8; 4]>(PAL + 4 + i * 4, e);
    }
    gdi32::CreatePalette(ctx, PAL)
}

#[test]
fn dib_pal_colors_pattern_follows_the_dc_palette() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::dib_pal_colors_pattern_follows_the_dc_palette"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let (dib, bits) = dib32(ctx, 16, 16);
            // brush.c test_palette_brush: an 8-bit 16x16 DIB_PAL_COLORS pattern, indices 255 - i,
            // pixel i = i (biClrUsed 0).
            ctx.memory.write::<[u32; 3]>(PAT, [40, 16, 16]);
            ctx.memory.write::<[u16; 2]>(PAT + 12, [1, 8]);
            ctx.memory.write::<[u32; 6]>(PAT + 16, [0; 6]);
            for i in 0..256u32 {
                ctx.memory.write::<u16>(PAT + 40 + i * 2, (255 - i) as u16);
                ctx.memory.write::<u8>(PAT + 40 + 512 + i, i as u8);
            }
            let brush = gdi32::CreateDIBPatternBrushPt(ctx, PAT, 1);
            assert!(!brush.is_null());
            assert!(!gdi32::SelectObject(ctx, hdc, dib).is_null());
            for red_step in [2u32, 3] {
                let pal = palette(ctx, red_step);
                assert!(!gdi32::SelectPalette(ctx, hdc, pal, false).is_null());
                assert!(!gdi32::SelectObject(ctx, hdc, brush).is_null());
                for i in 0..256u32 {
                    ctx.memory.write::<u32>(bits + i * 4, 0xaaaa_aaaa);
                }
                assert!(gdi32::PatBlt(ctx, hdc, 0, 0, 16, 16, PATCOPY));
                for i in 0..256u32 {
                    let e = 255 - i;
                    let expect = u32::from((e * red_step) as u8) << 16
                        | u32::from((e * 2) as u8) << 8
                        | u32::from((e * 2) as u8);
                    assert_eq!(
                        ctx.memory.read::<u32>(bits + i * 4),
                        expect,
                        "red step {red_step}, pixel {i}"
                    );
                }
            }
        },
    );
}

/// A 16x8 monochrome DDB (CreateBitmap), rows 0xaaaa, 0x5555, ...: the top-left pixel is a 1.
fn mono_pattern(ctx: &mut Context) -> gdi32::HBITMAP {
    for i in 0..8u32 {
        let w: u16 = if i % 2 == 0 { 0xaaaa } else { 0x5555 };
        ctx.memory.write::<u16>(PAT + i * 2, w);
    }
    let pattern = gdi32::CreateBitmap(ctx, 16, 8, 1, 1, PAT);
    assert!(!pattern.is_null());
    pattern
}

/// CreatePatternBrush (MS docs; Wine dibdrv/objects.c select_pattern_brush, "monochrome DDB
/// pattern uses DC colors"): a monochrome bitmap's pattern draws its 0 bits in the DC's text
/// colour and its 1 bits in its background colour.
#[test]
fn mono_ddb_pattern_into_colour_uses_text_and_bk() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::mono_ddb_pattern_into_colour_uses_text_and_bk"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let (dib, bits) = dib32(ctx, 16, 16);
            gdi32::SelectObject(ctx, hdc, dib);
            let pattern = mono_pattern(ctx);
            let brush = gdi32::CreatePatternBrush(ctx, pattern);
            assert!(!brush.is_null());
            gdi32::SelectObject(ctx, hdc, brush);
            // (text, bk) as COLORREFs, and the BGRX pixels they are.
            for (fg, bg, fg_px, bg_px) in [
                (0x0000ff, 0x00ff00, 0x00ff_0000u32, 0x0000_ff00u32),
                (0x00ff00, 0x0000ff, 0x0000_ff00, 0x00ff_0000),
                (0x000000, 0xffffff, 0x0000_0000, 0x00ff_ffff),
            ] {
                gdi32::SetTextColor(ctx, hdc, fg);
                gdi32::SetBkColor(ctx, hdc, bg);
                assert!(gdi32::PatBlt(ctx, hdc, 0, 0, 16, 16, PATCOPY));
                for y in 0..16u32 {
                    for x in 0..16u32 {
                        // Row y's word: 0xaaaa (even rows; bit 1 at even x) or 0x5555.
                        let one = (x + y) % 2 == 0;
                        let at = bits + ((15 - y) * 16 + x) * 4;
                        assert_eq!(
                            ctx.memory.read::<u32>(at),
                            if one { bg_px } else { fg_px },
                            "({x}, {y}), fg {fg:x} bg {bg:x}"
                        );
                    }
                }
            }
        },
    );
}

/// A 32-bit BI_BITFIELDS pattern is read through its masks (here red 0xff, green 0xff00, blue
/// 0xff0000: the reverse of BI_RGB's B, G, R, X), into a BI_RGB DIB section and into one of the
/// pattern's own format. Wine: dibdrv/primitives.c pixel_to_colorref_masks, convert_to_8888.
#[test]
fn bitfields_32_pattern_uses_its_masks() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::bitfields_32_pattern_uses_its_masks"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            const MASKS: [u32; 3] = [0xff, 0xff00, 0xff_0000];
            // The packed DIB: 8x8, top-down; pixel x is red, green, blue, then white repeated
            // (in the pattern's own layout: 0xRR at the red mask's byte).
            let colours = [0x0000_00ffu32, 0x0000_ff00, 0x00ff_0000, 0x00ff_ffff];
            ctx.memory.write::<[u32; 3]>(PAT, [40, 8, (-8i32) as u32]);
            ctx.memory.write::<[u16; 2]>(PAT + 12, [1, 32]);
            ctx.memory.write::<[u32; 6]>(PAT + 16, [3, 0, 0, 0, 0, 0]);
            ctx.memory.write::<[u32; 3]>(PAT + 40, MASKS);
            for i in 0..64u32 {
                ctx.memory
                    .write::<u32>(PAT + 52 + i * 4, colours[(i % 4) as usize]);
            }
            let brush = gdi32::CreateDIBPatternBrushPt(ctx, PAT, 0);
            assert!(!brush.is_null());
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            gdi32::SelectObject(ctx, hdc, brush);
            // Into BI_RGB (B, G, R, X): red, green, blue, white.
            let (dib, bits) = dib32(ctx, 8, 8);
            gdi32::SelectObject(ctx, hdc, dib);
            assert!(gdi32::PatBlt(ctx, hdc, 0, 0, 8, 8, PATCOPY));
            let bgrx = [0x00ff_0000u32, 0x0000_ff00, 0x0000_00ff, 0x00ff_ffff];
            for i in 0..64u32 {
                assert_eq!(
                    ctx.memory.read::<u32>(bits + i * 4),
                    bgrx[(i % 4) as usize],
                    "BI_RGB pixel {i}"
                );
            }
            assert_eq!(gdi32::GetPixel(ctx, hdc, 0, 0), 0x0000ff);
            assert_eq!(gdi32::GetPixel(ctx, hdc, 2, 0), 0xff0000);
            // Into a BI_BITFIELDS DIB section of the same masks: the pattern's own pixels.
            ctx.memory.write::<[u32; 3]>(BI, [40, 8, 8]);
            ctx.memory.write::<[u16; 2]>(BI + 12, [1, 32]);
            ctx.memory.write::<[u32; 6]>(BI + 16, [3, 0, 0, 0, 0, 0]);
            ctx.memory.write::<[u32; 3]>(BI + 40, MASKS);
            let same = gdi32::CreateDIBSection(
                ctx,
                HDC::null(),
                crate::Ptr::new(BI),
                0,
                crate::Ptr::new(BITS_OUT),
                0,
                0,
            );
            assert!(!same.is_null());
            let bits = ctx.memory.read::<u32>(BITS_OUT);
            gdi32::SelectObject(ctx, hdc, same);
            assert!(gdi32::PatBlt(ctx, hdc, 0, 0, 8, 8, PATCOPY));
            for i in 0..64u32 {
                assert_eq!(
                    ctx.memory.read::<u32>(bits + i * 4),
                    colours[(i % 4) as usize],
                    "BI_BITFIELDS pixel {i}"
                );
            }
            assert_eq!(gdi32::GetPixel(ctx, hdc, 0, 0), 0x0000ff);
            assert_eq!(gdi32::GetPixel(ctx, hdc, 2, 0), 0xff0000);
        },
    );
}

#[test]
fn mono_ddb_pattern_into_mono_ddb_is_copied() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::mono_ddb_pattern_into_mono_ddb_is_copied"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let dest = gdi32::CreateBitmap(ctx, 16, 16, 1, 1, 0);
            gdi32::SelectObject(ctx, hdc, dest);
            // bitmap.c test_bitmap_colors: pattern_bits, a 16x8 monochrome DDB; here its rows
            // start with 0xaaaa, so pixel (0, 0) is a 1 (white), the pixel a dither would turn
            // black (Bayer threshold 0).
            let pattern = mono_pattern(ctx);
            let brush = gdi32::CreatePatternBrush(ctx, pattern);
            assert!(!brush.is_null());
            gdi32::SelectObject(ctx, hdc, brush);
            // test_mono_bitmap's text and background colours: the bits never depend on them.
            for (fg, bg) in [
                (0x000000, 0xffffff),
                (0xffffff, 0x000000),
                (0x504030, 0x807060),
                (0x0100_0001, 0x0100_0002),
            ] {
                gdi32::SetTextColor(ctx, hdc, fg);
                gdi32::SetBkColor(ctx, hdc, bg);
                for y in 0..16u32 {
                    ctx.memory.write::<u16>(OUT + y * 2, 0x0ff0);
                }
                assert_eq!(gdi32::SetBitmapBits(ctx, dest, 32, OUT), 32);
                assert!(gdi32::PatBlt(ctx, hdc, 0, 0, 16, 16, PATCOPY));
                assert_eq!(gdi32::GetBitmapBits(ctx, dest, 32, OUT), 32);
                for y in 0..16u32 {
                    let expect = if y % 2 == 0 { 0xaaaa } else { 0x5555 };
                    assert_eq!(
                        ctx.memory.read::<u16>(OUT + y * 2),
                        expect,
                        "row {y}, fg {fg:x}"
                    );
                }
            }
        },
    );
}

#[test]
fn pattern_outlives_its_bitmap() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::pattern_outlives_its_bitmap"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let (bitmap, _) = dib32(ctx, 16, 16);
            let (bitmap2, _) = dib32(ctx, 16, 16);
            gdi32::SelectObject(ctx, hdc, bitmap);
            let solid = gdi32::CreateSolidBrush(ctx, COLORREF(0xff5511));
            gdi32::SelectObject(ctx, hdc, solid);
            assert!(gdi32::PatBlt(ctx, hdc, 0, 0, 16, 16, PATCOPY));
            assert_eq!(gdi32::GetPixel(ctx, hdc, 10, 10), 0xff5511);
            let brush = gdi32::CreatePatternBrush(ctx, bitmap);
            assert!(!brush.is_null());
            gdi32::SelectObject(ctx, hdc, bitmap2);
            assert!(gdi32::DeleteObject(ctx, bitmap));
            let other = gdi32::CreateSolidBrush(ctx, COLORREF(0xabcdef));
            gdi32::SelectObject(ctx, hdc, other);
            assert!(gdi32::PatBlt(ctx, hdc, 0, 0, 16, 16, PATCOPY));
            assert_eq!(gdi32::GetPixel(ctx, hdc, 10, 10), 0xabcdef);
            // brush.c 324-328: the brush made from the deleted bitmap paints its content.
            gdi32::SelectObject(ctx, hdc, brush);
            assert!(gdi32::PatBlt(ctx, hdc, 0, 0, 16, 16, PATCOPY));
            assert_eq!(gdi32::GetPixel(ctx, hdc, 10, 10), 0xff5511);
        },
    );
}

#[test]
fn brush_indirect_dib_pattern_pt() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::brush_indirect_dib_pattern_pt"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            // brush.c test_pattern_brush 201-211: an 8x8 1-bit DIB, BS_DIBPATTERNPT with
            // DIB_PAL_COLORS: BS_DIBPATTERN, colour 0, lbHatch the DIB.
            ctx.memory.write::<[u32; 3]>(PAT, [40, 8, 8]);
            ctx.memory.write::<[u16; 2]>(PAT + 12, [1, 1]);
            ctx.memory.write::<[u32; 6]>(PAT + 16, [0; 6]);
            ctx.memory.write::<[u32; 3]>(PAL, [6, 1, PAT]); // BS_DIBPATTERNPT, DIB_PAL_COLORS
            let brush = gdi32::CreateBrushIndirect(ctx, PAL);
            assert!(!brush.is_null());
            let lb = gdi32::logbrush_of(brush).unwrap();
            assert_eq!((lb.style, lb.color, lb.hatch), (5, 0, PAT));
        },
    );
}
