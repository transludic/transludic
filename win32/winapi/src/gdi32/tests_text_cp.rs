//! The "A" text functions convert through the DC font's code page, and GetTextMetrics reports
//! the charset the font realized with (issues 1658, 1659). Expected values: Wine 12's gdi32
//! (dlls/gdi32/text.c text_mbtowc: ExtTextOutA, TextOutA, GetTextExtentExPointA,
//! GetCharacterPlacementA convert with GdiGetCodePage; DrawTextExA in dlls/user32/text.c too,
//! while TabbedTextOutA and GetTabbedTextExtentA use CP_ACP) and its tests (font.c
//! test_font_charset 2663-2698: a RUSSIAN_CHARSET Tahoma's A and W results match for the bytes
//! converted with code page 1251; test_GetTextMetrics: tmCharSet is the realized charset).
// Ported from Wine's dlls/gdi32/tests/font.c (test expectations).

use super::*;
use crate::Ptr;
use crate::test_util::context;

const FACE: u32 = 0x2000;
const ANSI: u32 = 0x2100;
const WIDE: u32 = 0x2200;
const OUT_A: u32 = 0x2400;
const OUT_W: u32 = 0x2600;
const GCP: u32 = 0x2800;
const RECT: u32 = 0x2900;
const PIXELS: u32 = 0x9000;
const W: u32 = 128;
const H: u32 = 20;

/// Cyrillic capitals in code page 1251 (Ж Щ Ы Ю Я б ф): Latin-1 letters in 1252.
const BYTES: &[u8] = &[0xc6, 0xd9, 0xdb, 0xde, 0xdf, 0xe1, 0xf4];
const RUSSIAN_CHARSET: u32 = 204;

/// A 32bpp memory DC with Tahoma of `charset` selected.
fn dc(ctx: &mut runtime::Context, charset: u32) -> HDC {
    font::use_wine_fonts();
    let bmp = Bitmap {
        width: W,
        height: H,
        is_bottom_up: false,
        bit_count: 32,
        palette: Box::new([]),
        pixels: PIXELS,
        bgrx: true,
        masks: crate::bitmap_format::MASKS_555,
        bitfields: false,
        dib: true,
        foreign_bits: false,
        pitch: None,
    };
    let hdc = crate::gdi32::lock().new_memory_dc(bmp);
    crate::guest::write_bytes(&mut ctx.memory, FACE, b"Tahoma\0");
    let f = CreateFontA(ctx, 14, 0, 0, 0, 0, 0, 0, 0, charset, 0, 0, 0, 0, FACE);
    SelectObject(ctx, hdc, f);
    hdc
}

fn clear(ctx: &mut runtime::Context) {
    crate::guest::bytes_mut(&mut ctx.memory, PIXELS, (W * H * 4) as usize)
        .unwrap()
        .fill(0xff);
}

fn pixels(ctx: &runtime::Context) -> Vec<u8> {
    crate::guest::bytes(&ctx.memory, PIXELS, (W * H * 4) as usize)
        .unwrap()
        .to_vec()
}

/// BYTES at ANSI and, at WIDE, the same converted with `code_page`.
fn put_text(ctx: &mut runtime::Context, code_page: u32) {
    crate::guest::write_bytes(&mut ctx.memory, ANSI, BYTES);
    let n = crate::kernel32::MultiByteToWideChar(
        ctx,
        code_page,
        0,
        Ptr::new(ANSI),
        BYTES.len() as i32,
        Ptr::new(WIDE),
        BYTES.len() as i32,
    );
    assert_eq!(n as usize, BYTES.len());
}

fn ints(ctx: &runtime::Context, at: u32, n: usize) -> Vec<i32> {
    (0..n as u32)
        .map(|i| ctx.memory.read::<i32>(at + 4 * i))
        .collect()
}

const N: i32 = BYTES.len() as i32;

/// GetTextMetricsA/W and GetOutlineTextMetricsA report the realized charset: RUSSIAN_CHARSET
/// for a Tahoma that asks for it (its fsCsb covers Cyrillic), as GetTextCharset does.
#[test]
fn text_metrics_report_the_realized_charset() {
    let mut ctx = context();
    for (charset, want) in [(0u32, 0u8), (RUSSIAN_CHARSET, 204)] {
        let hdc = dc(&mut ctx, charset);
        assert_eq!(GetTextCharset(&mut ctx, hdc), charset);
        assert!(GetTextMetricsA(&mut ctx, hdc, OUT_A));
        assert_eq!(
            ctx.memory.read::<u8>(OUT_A + 52),
            want,
            "TEXTMETRICA {charset}"
        );
        assert!(GetTextMetricsW(&mut ctx, hdc, OUT_W));
        assert_eq!(
            ctx.memory.read::<u8>(OUT_W + 56),
            want,
            "TEXTMETRICW {charset}"
        );
        let size = GetOutlineTextMetricsA(&mut ctx, hdc, 0, 0);
        assert!(size > 0);
        let otm = 0xa000;
        assert_eq!(GetOutlineTextMetricsA(&mut ctx, hdc, size, otm), size);
        assert_eq!(
            ctx.memory.read::<u8>(otm + 4 + 52),
            want,
            "OUTLINETEXTMETRICA {charset}"
        );
    }
}

/// The A functions of a RUSSIAN_CHARSET font give what the W ones give for the text converted
/// with 1251, not with 1252.
#[test]
fn a_text_functions_use_the_font_code_page() {
    let mut ctx = context();
    let hdc = dc(&mut ctx, RUSSIAN_CHARSET);

    // GetTextExtentExPointA: the extents of each prefix.
    let extents = |ctx: &mut runtime::Context, cp: u32| -> (Vec<i32>, Vec<i32>) {
        put_text(ctx, cp);
        assert!(GetTextExtentExPointA(
            ctx, hdc, ANSI, N, -1, 0, OUT_A, 0xb000
        ));
        assert!(GetTextExtentExPointW(
            ctx, hdc, WIDE, N, -1, 0, OUT_W, 0xb000
        ));
        (ints(ctx, OUT_A, BYTES.len()), ints(ctx, OUT_W, BYTES.len()))
    };
    let (a, w1251) = extents(&mut ctx, 1251);
    assert_eq!(a, w1251, "GetTextExtentExPointA");
    let (_, w1252) = extents(&mut ctx, 1252);
    assert_ne!(w1251, w1252, "the test needs 1251 and 1252 to differ");

    // GetCharacterPlacementA: the glyphs and advances.
    put_text(&mut ctx, 1251);
    let gcp = |ctx: &mut runtime::Context, wide: bool| -> (Vec<i32>, Vec<u16>) {
        ctx.memory.write::<u32>(GCP, 36);
        for i in 1..9 {
            ctx.memory.write::<u32>(GCP + 4 * i, 0);
        }
        ctx.memory.write::<u32>(GCP + 12, OUT_A); // lpDx
        ctx.memory.write::<u32>(GCP + 24, OUT_W); // lpGlyphs
        ctx.memory.write::<u32>(GCP + 28, N as u32); // nGlyphs
        let r = if wide {
            GetCharacterPlacementW(ctx, hdc, WIDE, N, 0, GCP, 0)
        } else {
            GetCharacterPlacementA(ctx, hdc, ANSI, N, 0, GCP, 0)
        };
        assert_ne!(r, 0);
        let glyphs = (0..N as u32)
            .map(|i| ctx.memory.read::<u16>(OUT_W + 2 * i))
            .collect();
        (ints(ctx, OUT_A, BYTES.len()), glyphs)
    };
    let a = gcp(&mut ctx, false);
    let w = gcp(&mut ctx, true);
    assert_eq!(a, w, "GetCharacterPlacementA");

    // ExtTextOutA and TextOutA draw what ExtTextOutW draws.
    clear(&mut ctx);
    assert!(ExtTextOutW(&mut ctx, hdc, 2, 2, 0, 0, WIDE, N as u32, 0));
    let want = pixels(&ctx);
    clear(&mut ctx);
    assert!(ExtTextOutA(&mut ctx, hdc, 2, 2, 0, 0, ANSI, N as u32, 0));
    assert!(pixels(&ctx) == want, "ExtTextOutA");
    clear(&mut ctx);
    assert!(TextOutA(&mut ctx, hdc, 2, 2, ANSI, N));
    assert!(pixels(&ctx) == want, "TextOutA");

    // user32 DrawTextA (Wine DrawTextExA: GdiGetCodePage) draws what DrawTextW draws.
    let draw = |ctx: &mut runtime::Context, wide: bool| -> Vec<u8> {
        clear(ctx);
        for (i, v) in [0i32, 0, W as i32, H as i32].iter().enumerate() {
            ctx.memory.write::<i32>(RECT + 4 * i as u32, *v);
        }
        let r = if wide {
            crate::user32::DrawTextW(ctx, hdc, WIDE, N, RECT, 0)
        } else {
            crate::user32::DrawTextA(ctx, hdc, ANSI, N, RECT, 0)
        };
        assert!(r > 0);
        pixels(ctx)
    };
    let want = draw(&mut ctx, true);
    assert!(draw(&mut ctx, false) == want, "DrawTextA");
}
