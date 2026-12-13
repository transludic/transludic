//! A symbol face whose only cmaps are (3,0) and (1,0) (Wingdings, Symbol: no Unicode table)
//! still draws its glyphs: Wine selects the MS symbol charmap and looks a character up at
//! U+F000 + the byte, then at the byte itself (dlls/win32u/freetype.c get_glyph_index_symbol,
//! freetype_get_glyph_index). Issue 1671 item 5.

use super::*;
use crate::test_util::context;

const FACE: u32 = 0x2000;
const TEXT: u32 = 0x3000;
const IDX: u32 = 0x3100;
const MAT2: u32 = 0x3200;
const BITS_A: u32 = 0x4000;
const BITS_B: u32 = 0x8000;
const GM: u32 = 0x3300;
const GGI_MARK_NONEXISTING_GLYPHS: u32 = 1;
const GGO_BITMAP: u32 = 1;

fn symbol_dc(ctx: &mut runtime::Context, face: &[u8]) -> HDC {
    font::use_wine_fonts();
    crate::guest::write_bytes(&mut ctx.memory, FACE, face);
    let hdc = CreateCompatibleDC(ctx, HDC::null());
    let f = CreateFontA(ctx, 32, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, FACE); // SYMBOL_CHARSET
    SelectObject(ctx, hdc, f);
    hdc
}

#[test]
fn symbol_faces_map_their_characters() {
    let mut ctx = context();
    // Wine's wingding.ttf is a subset: 'G' and 'l' are among its characters (U+F047, U+F06C).
    for (face, c) in [
        (&b"Wingdings\0"[..], [0x47u16, 0x6c, 0xf047]),
        (b"Symbol\0", [0x41, 0x42, 0xf041]),
    ] {
        let hdc = symbol_dc(&mut ctx, face);
        for (i, c) in c.into_iter().enumerate() {
            ctx.memory.write::<u16>(TEXT + 2 * i as u32, c);
        }
        assert_eq!(
            GetGlyphIndicesW(&mut ctx, hdc, TEXT, 3, IDX, GGI_MARK_NONEXISTING_GLYPHS),
            3
        );
        let idx: Vec<u16> = (0..3)
            .map(|i| ctx.memory.read::<u16>(IDX + 2 * i))
            .collect();
        let name = String::from_utf8_lossy(face);
        assert!(!idx.contains(&0xffff), "{name}: missing glyphs {idx:x?}");
        assert_ne!(idx[0], idx[1], "{name}: two characters are one glyph");
        assert_eq!(idx[0], idx[2], "{name}: a byte and U+F000 + it differ");
    }
}

#[test]
fn symbol_glyph_bitmaps_differ() {
    let mut ctx = context();
    let hdc = symbol_dc(&mut ctx, b"Wingdings\0");
    let mat2 = [0u8, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0];
    crate::guest::write_bytes(&mut ctx.memory, MAT2, &mat2);
    let a = GetGlyphOutlineW(&mut ctx, hdc, 0x47, GGO_BITMAP, GM, 0x4000, BITS_A, MAT2);
    let b = GetGlyphOutlineW(&mut ctx, hdc, 0x6c, GGO_BITMAP, GM, 0x4000, BITS_B, MAT2);
    assert!(a != 0xffff_ffff && b != 0xffff_ffff && a > 0 && b > 0);
    let bits =
        |at: u32, n: u32| -> Vec<u8> { (0..n).map(|i| ctx.memory.read::<u8>(at + i)).collect() };
    assert_ne!(
        bits(BITS_A, a),
        bits(BITS_B, b),
        "'G' and 'l' draw the same glyph (.notdef?)"
    );
}
