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
            // bitmap.c test_bitmap_colors: pattern_bits, a 16x8 monochrome DDB.
            for (i, w) in [
                0x5555u16, 0xaaaa, 0x5555, 0xaaaa, 0x5555, 0xaaaa, 0x5555, 0xaaaa,
            ]
            .into_iter()
            .enumerate()
            {
                ctx.memory.write::<u16>(PAT + i as u32 * 2, w);
            }
            let pattern = gdi32::CreateBitmap(ctx, 16, 8, 1, 1, PAT);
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
                assert!(gdi32::PatBlt(ctx, hdc, 0, 0, 16, 16, PATCOPY));
                assert_eq!(gdi32::GetBitmapBits(ctx, dest, 32, OUT), 32);
                for y in 0..16u32 {
                    let expect = if y % 2 == 0 { 0x5555 } else { 0xaaaa };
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
