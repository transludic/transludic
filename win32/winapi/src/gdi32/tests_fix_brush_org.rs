// provenance: clean
//! Unit tests for gdi32!FixBrushOrgEx (A5-17).

use crate::gdi32::{CreateCompatibleDC, DeleteDC, FixBrushOrgEx, GetBrushOrgEx, HDC};

#[test]
fn fix_brush_org_ex_is_noop_returning_false() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    let hdc = CreateCompatibleDC(ctx, HDC::null());
    assert!(!hdc.is_null());

    let pt = 0x2000u32;
    ctx.memory.write::<[i32; 2]>(pt, [10, 20]);
    assert!(!FixBrushOrgEx(ctx, hdc, 2, 3, pt));
    assert_eq!(ctx.memory.read::<[i32; 2]>(pt), [10, 20]);

    assert!(GetBrushOrgEx(ctx, hdc, crate::Ptr::new(pt)));
    assert_eq!(ctx.memory.read::<[i32; 2]>(pt), [0, 0]);

    // Also returns false with NULL DC or NULL point.
    assert!(!FixBrushOrgEx(ctx, HDC::null(), 5, 6, 0));
    assert!(DeleteDC(ctx, hdc));
}
