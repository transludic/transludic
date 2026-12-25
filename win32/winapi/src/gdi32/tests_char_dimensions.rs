// provenance: clean
//! Unit tests for gdi32!GdiGetCharDimensions (A5-16).

use crate::gdi32::{
    CreateCompatibleDC, DeleteDC, GdiGetCharDimensions, GetStockObject, GetStockObjectArg,
    GetTextExtentPointW, GetTextMetricsW, HDC, SelectObject, SetTextCharacterExtra,
};

#[test]
fn gdi_get_char_dimensions_matches_alphabet_extent_and_metrics() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;

    // Invalid DC returns 0 and leaves outputs untouched.
    ctx.memory.write::<i32>(0x2000, -1);
    assert_eq!(GdiGetCharDimensions(ctx, HDC::null(), 0, 0x2000), 0);
    assert_eq!(ctx.memory.read::<i32>(0x2000), -1);
    assert_eq!(
        GdiGetCharDimensions(ctx, HDC::from_raw(0xdead), 0x2100, 0x2000),
        0
    );

    let hdc = CreateCompatibleDC(ctx, HDC::null());
    assert!(!hdc.is_null());

    // Measure the 52-letter Latin alphabet via GetTextExtentPointW for comparison.
    let alpha = "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
    let str_addr = 0x2200u32;
    for (i, u) in alpha.encode_utf16().enumerate() {
        ctx.memory.write::<u16>(str_addr + (i as u32) * 2, u);
    }
    let sz_addr = 0x2300u32;
    assert!(GetTextExtentPointW(ctx, hdc, str_addr, 52, sz_addr));
    let expected_cx = ctx.memory.read::<i32>(sz_addr);
    let expected_cy = ctx.memory.read::<i32>(sz_addr + 4);
    let expected_avg = (expected_cx / 26 + 1) / 2;

    let tm_ref = 0x2400u32;
    assert!(GetTextMetricsW(ctx, hdc, tm_ref));

    // Call with both lptm and height.
    let tm_out = 0x2500u32;
    let h_out = 0x2600u32;
    let avg = GdiGetCharDimensions(ctx, hdc, tm_out, h_out);
    assert_eq!(avg, expected_avg);
    assert!(avg > 0);
    assert_eq!(ctx.memory.read::<i32>(h_out), expected_cy);
    // tmHeight (first DWORD of TEXTMETRICW) matches GetTextMetricsW.
    assert_eq!(
        ctx.memory.read::<i32>(tm_out),
        ctx.memory.read::<i32>(tm_ref)
    );

    // Call with NULL lptm and NULL height.
    assert_eq!(GdiGetCharDimensions(ctx, hdc, 0, 0), expected_avg);

    assert!(DeleteDC(ctx, hdc));
}

#[test]
fn gdi_get_char_dimensions_fixed_pitch_uses_ave_char_width_ignoring_extra() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;

    let hdc = CreateCompatibleDC(ctx, HDC::null());
    assert!(!hdc.is_null());

    // Select a fixed-pitch stock font (ANSI_FIXED_FONT) and set non-zero character extra.
    let fixed = GetStockObject(ctx, Ok(GetStockObjectArg::ANSI_FIXED_FONT));
    assert!(!fixed.is_null());
    let old = SelectObject(ctx, hdc, fixed);
    assert!(!old.is_null());
    assert_ne!(SetTextCharacterExtra(ctx, hdc, 10), 0x8000_0000u32 as i32);

    let tm_out = 0x2500u32;
    let h_out = 0x2600u32;
    let avg = GdiGetCharDimensions(ctx, hdc, tm_out, h_out);
    // TEXTMETRICW offsets: tmHeight = 0, tmAveCharWidth = 20, tmPitchAndFamily = 54.
    let tm_height = ctx.memory.read::<i32>(tm_out);
    let tm_ave_width = ctx.memory.read::<i32>(tm_out + 20);
    let tm_pitch_and_family = ctx.memory.read::<u8>(tm_out + 54);
    assert_eq!(tm_pitch_and_family & 0x01, 0, "expected fixed-pitch font");
    assert!(tm_ave_width > 0);
    // Fixed-pitch fonts return tmAveCharWidth directly without adding char_extra.
    assert_eq!(avg, tm_ave_width);
    assert_eq!(ctx.memory.read::<i32>(h_out), tm_height);

    SelectObject(ctx, hdc, old);
    assert!(DeleteDC(ctx, hdc));
}
