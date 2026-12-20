//! GetFontLanguageInfo (Microsoft's d3dx9_27 imports it). The flags follow Wine's
//! dlls/gdi32/text.c GetFontLanguageInfo, read off the font's code-page bits (fsCsb[0]: FS_ARABIC
//! 0x40 gives GCP_GLYPHSHAPE, the CJK bits GCP_DBCS, FS_HEBREW/FS_ARABIC with TA_RTLREADING
//! GCP_REORDER) and GCP_USEKERNING when the font has kerning pairs; a DC that isn't one is
//! GCP_ERROR (0x8000), as Microsoft documents. The font facts are from Wine 12.0-rc1's
//! fonts/tahoma.ttf itself: OS/2 ulCodePageRange1 0x20000057 (Latin 1 and 2, Cyrillic, Turkish,
//! Arabic, Mac Roman) and no 'kern' table (its kerning is GPOS only, which GetKerningPairs
//! doesn't read).

use super::*;
use crate::test_util::context;

const FACE: u32 = 0x2000;
const SIG: u32 = 0x3000;
const GCP_REORDER: u32 = 0x0002;
const GCP_GLYPHSHAPE: u32 = 0x0010;
const GCP_ERROR: u32 = 0x8000;

#[test]
fn font_language_info_of_tahoma() {
    let mut ctx = context();
    font::use_wine_fonts();
    assert_eq!(
        GetFontLanguageInfo(&mut ctx, HDC::from_raw(0xdead)),
        GCP_ERROR
    );

    crate::guest::write_bytes(&mut ctx.memory, FACE, b"Tahoma\0");
    let hdc = CreateCompatibleDC(&mut ctx, HDC::null());
    let f = CreateFontA(&mut ctx, -16, 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, 0, 0, FACE);
    SelectObject(&mut ctx, hdc, f);
    GetTextCharsetInfo(&mut ctx, hdc, SIG, 0);
    assert_eq!(
        ctx.memory.read::<u32>(SIG + 16),
        0x2000_0057,
        "Tahoma's fsCsb[0]"
    );
    assert_eq!(GetKerningPairsW(&mut ctx, hdc, 0, 0), 0, "no 'kern' table");

    // Arabic shaping; no DBCS, no kerning; no reordering reading left to right.
    assert_eq!(GetFontLanguageInfo(&mut ctx, hdc), GCP_GLYPHSHAPE);
    SetTextAlign(&mut ctx, hdc, 0x0100); // TA_RTLREADING
    assert_eq!(
        GetFontLanguageInfo(&mut ctx, hdc),
        GCP_GLYPHSHAPE | GCP_REORDER
    );
}
