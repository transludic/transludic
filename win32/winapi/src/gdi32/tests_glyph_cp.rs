//! GetGlyphIndicesA converts through the DC font's code page (issue 1651). Expected values: Wine
//! 12's gdi32 tests (third_party/wine/wine-12.0-rc1/dlls/gdi32/tests/font.c test_font_charset,
//! 2663-2698, and get_glyph_indices, 2480-2570): for a RUSSIAN_CHARSET font, GetGlyphIndicesA of
//! the bytes 0x80..0xff gives the same indices as GetGlyphIndicesW of those bytes converted with
//! MultiByteToWideChar(1251), and differs from an ANSI_CHARSET font's.
// Ported from Wine's dlls/gdi32/tests/font.c (test expectations).

use super::*;
use crate::Ptr;
use crate::test_util::context;

const FACE: u32 = 0x2000;
const ANSI: u32 = 0x3000;
const WIDE: u32 = 0x3100;
const IDX_A: u32 = 0x3400;
const IDX_W: u32 = 0x3600;

/// (A indices, W indices) of the 128 high bytes for a Tahoma font of `charset`, `code_page`.
fn indices(ctx: &mut runtime::Context, charset: u32, code_page: u32) -> (Vec<u16>, Vec<u16>) {
    let hdc = CreateCompatibleDC(ctx, HDC::null());
    let f = CreateFontA(ctx, 10, 0, 0, 0, 0, 0, 0, 0, charset, 0, 0, 0, 0, FACE);
    SelectObject(ctx, hdc, f);
    assert_eq!(GetTextCharsetInfo(ctx, hdc, 0, 0), charset);
    for i in 0..128u32 {
        ctx.memory.write::<u8>(ANSI + i, (i + 128) as u8);
    }
    let n = crate::kernel32::MultiByteToWideChar(
        ctx,
        code_page,
        0,
        Ptr::new(ANSI),
        128,
        Ptr::new(WIDE),
        128,
    );
    assert_eq!(n, 128);
    assert_eq!(GetGlyphIndicesA(ctx, hdc, ANSI, 128, IDX_A, 0), 128);
    assert_eq!(GetGlyphIndicesW(ctx, hdc, WIDE, 128, IDX_W, 0), 128);
    let read = |ctx: &runtime::Context, at: u32| -> Vec<u16> {
        (0..128u32)
            .map(|i| ctx.memory.read::<u16>(at + 2 * i))
            .collect()
    };
    (read(ctx, IDX_A), read(ctx, IDX_W))
}

#[test]
fn glyph_indices_a_use_the_font_code_page() {
    let mut ctx = context();
    font::use_wine_fonts();
    crate::guest::write_bytes(&mut ctx.memory, FACE, b"Tahoma\0");
    let (ansi_a, ansi_w) = indices(&mut ctx, 0, 1252); // ANSI_CHARSET
    assert_eq!(ansi_a, ansi_w, "0: indices don't match");
    let (rus_a, rus_w) = indices(&mut ctx, 204, 1251); // RUSSIAN_CHARSET
    assert_eq!(rus_a, rus_w, "1: indices don't match");
    assert_ne!(ansi_w, rus_w, "0 vs 1: indices shouldn't match");
}

/// The SYMBOL_CHARSET case (font.c:2698, i = 2): Arial asked for with SYMBOL_CHARSET realizes a
/// symbol face, and the A indices of 0x80..0xff through CP_SYMBOL match the W indices of
/// MultiByteToWideChar(CP_SYMBOL) of them (issue 1696).
#[test]
fn glyph_indices_a_symbol_charset() {
    let mut ctx = context();
    font::use_wine_fonts();
    crate::guest::write_bytes(&mut ctx.memory, FACE, b"Arial\0");
    let (sym_a, sym_w) = indices(&mut ctx, 2, 42); // SYMBOL_CHARSET, CP_SYMBOL
    assert_eq!(sym_a, sym_w, "2: indices don't match");
}
