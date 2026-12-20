//! The A glyph functions convert through the DC font's code page (issue 1671). Expected values:
//! Wine 12 (dlls/gdi32/text.c get_chars_by_range and text_mbtowc for GetCharWidth32A,
//! GetCharABCWidthsA/FloatA and GetCharWidthFloatA; GetGlyphOutlineA's MultiByteToWideChar of
//! GdiGetCodePage; GetKerningPairsA's WideCharToMultiByte of it; ExtTextOutA's lpDxW loop): for
//! a RUSSIAN_CHARSET font (code page 1251) the A results of bytes 0xc0..0xff equal the W results
//! of U+0410..U+044F, as Wine's font.c test_font_charset checks for GetGlyphIndicesA.

use super::*;
use crate::test_util::context;

const FACE: u32 = 0x2000;
const MAT2: u32 = 0x2100;
const A_OUT: u32 = 0x4000;
const W_OUT: u32 = 0x6000;
const MAT2_IDENTITY: [u8; 16] = [0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0];

fn russian_dc(ctx: &mut runtime::Context) -> HDC {
    font::use_wine_fonts();
    crate::guest::write_bytes(&mut ctx.memory, FACE, b"Tahoma\0");
    crate::guest::write_bytes(&mut ctx.memory, MAT2, &MAT2_IDENTITY);
    let hdc = CreateCompatibleDC(ctx, HDC::null());
    let f = CreateFontA(ctx, 24, 0, 0, 0, 0, 0, 0, 0, 204, 0, 0, 0, 0, FACE);
    SelectObject(ctx, hdc, f);
    assert_eq!(GetTextCharsetInfo(ctx, hdc, 0, 0), 204);
    hdc
}

fn read(ctx: &runtime::Context, at: u32, n: u32) -> Vec<u8> {
    (0..n).map(|i| ctx.memory.read::<u8>(at + i)).collect()
}

#[test]
fn char_widths_a_use_the_font_code_page() {
    let mut ctx = context();
    let hdc = russian_dc(&mut ctx);
    // (name, A call, W call, bytes per entry)
    type F = fn(&mut runtime::Context, HDC, u32, u32, u32) -> bool;
    let calls: [(&str, F, F, u32); 4] = [
        ("GetCharWidth32A", GetCharWidth32A, GetCharWidth32W, 4),
        (
            "GetCharABCWidthsA",
            GetCharABCWidthsA,
            GetCharABCWidthsW,
            12,
        ),
        (
            "GetCharWidthFloatA",
            GetCharWidthFloatA,
            GetCharWidthFloatW,
            4,
        ),
        (
            "GetCharABCWidthsFloatA",
            GetCharABCWidthsFloatA,
            GetCharABCWidthsFloatW,
            12,
        ),
    ];
    for (name, a, w, size) in calls {
        assert!(a(&mut ctx, hdc, 0xc0, 0xff, A_OUT), "{name}");
        assert!(w(&mut ctx, hdc, 0x410, 0x44f, W_OUT), "{name}W");
        assert_eq!(
            read(&ctx, A_OUT, 64 * size),
            read(&ctx, W_OUT, 64 * size),
            "{name}: 0xc0..0xff aren't U+0410..U+044F"
        );
    }
    // get_chars_by_range: a single-byte code page's range stops at 0xff.
    assert!(!GetCharWidth32A(&mut ctx, hdc, 0xc0, 0x100, A_OUT));
}

#[test]
fn glyph_outline_a_uses_the_font_code_page() {
    let mut ctx = context();
    let hdc = russian_dc(&mut ctx);
    // 1251 0xc6 is U+0416 (Zhe); 1252's would be U+00C6 (AE).
    let a = GetGlyphOutlineA(&mut ctx, hdc, 0xc6, 0, A_OUT, 0, 0, MAT2);
    let w = GetGlyphOutlineW(&mut ctx, hdc, 0x416, 0, W_OUT, 0, 0, MAT2);
    assert_ne!(a, 0xffff_ffff); // GDI_ERROR
    assert_eq!(a, w);
    assert_eq!(read(&ctx, A_OUT, 20), read(&ctx, W_OUT, 20));
}

#[test]
fn kerning_pairs_a_use_the_code_page() {
    let pairs = [
        (0x410u16, 0x411u16, -2i32),
        (0x41, 0x56, -1),
        (0x4e00, 0x41, -3),
    ];
    // 1251: Cyrillic A, Be are 0xc0, 0xc1; U+4E00 has no byte (the default character).
    assert_eq!(
        text::kerning_pairs_a(1251, &pairs),
        [(0xc0, 0xc1, -2), (0x41, 0x56, -1)]
    );
    assert_eq!(text::kerning_pairs_a(1252, &pairs), [(0x41, 0x56, -1)]);
    // CP_SYMBOL: U+F020..U+F0FF are their low bytes; 'A' itself has no byte (no default
    // character there: WideCharToMultiByte fails).
    let symbol = [(0xf041u16, 0xf042u16, -1i32), (0x41, 0x42, -1)];
    assert_eq!(text::kerning_pairs_a(42, &symbol), [(0x41, 0x42, -1)]);
}

#[test]
fn dbcs_dx_folds_lead_and_trail_bytes() {
    // cp932: 0x82 0xa0 is one character (a lead byte and its trail).
    let bytes = [0x41u8, 0x82, 0xa0, 0x42];
    assert_eq!(text::fold_dbcs_dx(932, &bytes, &[1, 2, 3, 4], 1), [1, 5, 4]);
    // ETO_PDY: x and y offsets fold separately.
    assert_eq!(
        text::fold_dbcs_dx(932, &bytes, &[1, 10, 2, 20, 3, 30, 4, 40], 2),
        [1, 10, 5, 50, 4, 40]
    );
    // 1252 has no lead bytes.
    assert_eq!(
        text::fold_dbcs_dx(1252, &bytes, &[1, 2, 3, 4], 1),
        [1, 2, 3, 4]
    );
}
