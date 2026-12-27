// provenance: clean
//! Unit tests for gdi32!GetColorSpace (A5-18).

use crate::gdi32::{CreateCompatibleDC, DeleteDC, GetColorSpace, HDC};

#[test]
fn get_color_space_returns_null_for_valid_and_invalid_dc() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    assert_eq!(GetColorSpace(ctx, HDC::null()), 0);
    let hdc = CreateCompatibleDC(ctx, HDC::null());
    assert!(!hdc.is_null());
    assert_eq!(GetColorSpace(ctx, hdc), 0);
    assert!(DeleteDC(ctx, hdc));
}
