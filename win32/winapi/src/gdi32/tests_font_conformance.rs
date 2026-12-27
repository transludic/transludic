//! Font conformance tests: GetGlyphOutline bitmap-font rejection, OpenType VDMX vertical
//! metrics lookup, and Marlett TEXTMETRICA family / last-char metrics
//! (Wine: dlls/gdi32/tests/font.c).

use crate::{gdi32, kernel32};

const BUF: u32 = 0x2_0000;
const GM: u32 = BUF + 0x200;
const MAT: u32 = BUF + 0x400;

fn setup() -> runtime::Context {
    let mut ctx = crate::test_util::context_of(0x10_0000);
    kernel32::init_state(0, 0..0);
    // Identity MAT2: {1.0, 0.0, 0.0, 1.0} in 16.16 fixed (fract, value).
    let mat = [
        0u16, 1, 0, 0, // eM11 = 1.0, eM12 = 0.0
        0, 0, 0, 1, // eM21 = 0.0, eM22 = 1.0
    ];
    let mut bytes = Vec::new();
    for u in mat {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, MAT, &bytes));
    ctx
}

#[test]
fn get_glyph_outline_rejects_bitmap_font() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::get_glyph_outline_rejects_bitmap_font"),
        || {
            gdi32::font::use_wine_fonts();
            let mut ctx = setup();
            let hdc = gdi32::CreateCompatibleDC(&mut ctx, gdi32::HDC::null());
            // Default stock font on a DC is System (a bitmap font).
            kernel32::set_last_error(0xdead_beef);
            let ret = gdi32::GetGlyphOutlineA(&mut ctx, hdc, b'A' as u32, 0, GM, 0, 0, MAT);
            assert_eq!(ret, 0xffff_ffff);
            assert_eq!(kernel32::last_error(), 1003); // ERROR_CAN_NOT_COMPLETE

            // Switching to an outline font (Tahoma) succeeds.
            assert!(crate::guest::write_bytes(&mut ctx.memory, BUF, b"Tahoma\0"));
            let hfont =
                gdi32::CreateFontA(&mut ctx, -16, 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, 0, 0, BUF);
            assert!(!hfont.is_null());
            gdi32::SelectObject(&mut ctx, hdc, hfont);
            let ret = gdi32::GetGlyphOutlineA(&mut ctx, hdc, b'A' as u32, 0, GM, 0, 0, MAT);
            assert_ne!(ret, 0xffff_ffff);
        },
    );
}

#[test]
fn marlett_text_metrics_family_and_last_char() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::marlett_text_metrics_family_and_last_char"
        ),
        || {
            let mut ctx = setup();
            let hdc = gdi32::CreateCompatibleDC(&mut ctx, gdi32::HDC::null());
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                BUF,
                b"Marlett\0"
            ));
            let hfont =
                gdi32::CreateFontA(&mut ctx, -16, 0, 0, 0, 400, 0, 0, 2, 0, 0, 0, 0, 0, BUF);
            assert!(!hfont.is_null());
            gdi32::SelectObject(&mut ctx, hdc, hfont);
            assert!(gdi32::GetTextMetricsA(&mut ctx, hdc, GM));
            // TEXTMETRICA offsets: tmFirstChar = 44, tmLastChar = 45, tmPitchAndFamily = 51.
            let tm_first = ctx.memory.read::<u8>(GM + 44);
            let tm_last = ctx.memory.read::<u8>(GM + 45);
            let tm_pf = ctx.memory.read::<u8>(GM + 51);
            assert_eq!(tm_first, 0x1e);
            assert_eq!(tm_last, 0x79);
            assert_eq!(tm_pf & 0xf0, 0x00); // FF_DONTCARE
        },
    );
}

fn build_vdmx(version: u16, b_charset: u8, entries: &[(u16, i16, i16)]) -> Vec<u8> {
    let mut out = Vec::new();
    // Header: version, numRecs = 1, numRatios = 1.
    out.extend_from_slice(&version.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    out.extend_from_slice(&1u16.to_be_bytes());
    // Ratios[0]: bCharSet, xRatio=1, yStartRatio=1, yEndRatio=1.
    out.extend_from_slice(&[b_charset, 1, 1, 1]);
    // Group offset = 6 + 4 + 2 = 12.
    out.extend_from_slice(&12u16.to_be_bytes());
    // VDMX_group: recs, startsz, endsz.
    out.extend_from_slice(&(entries.len() as u16).to_be_bytes());
    let startsz = entries.first().map_or(0, |e| e.0 as u8);
    let endsz = entries.last().map_or(0, |e| e.0 as u8);
    out.push(startsz);
    out.push(endsz);
    for &(pel, y_max, y_min) in entries {
        out.extend_from_slice(&pel.to_be_bytes());
        out.extend_from_slice(&(y_max as u16).to_be_bytes());
        out.extend_from_slice(&(y_min as u16).to_be_bytes());
    }
    out
}

#[test]
fn vdmx_table_lookup_positive_negative_and_charset_zero() {
    let entries = [(10, 10, -2), (11, 11, -2), (12, 13, -3), (13, 13, -3)];

    // bCharSet == 0 must be ignored (Wine: font.c test_height_selection_vdmx charset_0).
    let vdmx0 = build_vdmx(0, 0, &entries);
    assert_eq!(gdi32::font::load_vdmx(&vdmx0, 14), None);
    assert_eq!(gdi32::font::load_vdmx(&vdmx0, -12), None);

    // bCharSet == 1 matches both version 0 and version 1.
    for ver in [0u16, 1u16] {
        let vdmx1 = build_vdmx(ver, 1, &entries);
        // Positive heights: exact match and fallback to previous entry when span > height.
        assert_eq!(gdi32::font::load_vdmx(&vdmx1, 13), Some((11, 11, -2)));
        assert_eq!(gdi32::font::load_vdmx(&vdmx1, 14), Some((11, 11, -2)));
        assert_eq!(gdi32::font::load_vdmx(&vdmx1, 15), Some((11, 11, -2)));
        assert_eq!(gdi32::font::load_vdmx(&vdmx1, 16), Some((12, 13, -3)));
        // Below smallest span or above largest span -> None.
        assert_eq!(gdi32::font::load_vdmx(&vdmx1, 11), None);
        assert_eq!(gdi32::font::load_vdmx(&vdmx1, 20), None);
        // Negative heights match exact yPelHeight within [startsz, endsz].
        assert_eq!(gdi32::font::load_vdmx(&vdmx1, -12), Some((12, 13, -3)));
        assert_eq!(gdi32::font::load_vdmx(&vdmx1, -13), Some((13, 13, -3)));
        assert_eq!(gdi32::font::load_vdmx(&vdmx1, -9), None);
        assert_eq!(gdi32::font::load_vdmx(&vdmx1, -14), None);
        assert_eq!(gdi32::font::load_vdmx(&vdmx1, 0), None);
    }

    // Truncated/corrupt tables fail cleanly without panicking.
    assert_eq!(gdi32::font::load_vdmx(&[], 14), None);
    assert_eq!(gdi32::font::load_vdmx(&[0, 0, 0, 1, 0, 1], 14), None);
}
