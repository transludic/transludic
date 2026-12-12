// SPDX-License-Identifier: Apache-2.0
//! GetROP2, Get/SetPolyFillMode, Get/SetBrushOrgEx and GetCurrentPositionEx. Expected values
//! are Wine's: dlls/gdi32/tests/brush.c test_brush_org, metafile.c's EMR_HEADER default-state
//! checks, and dlls/gdi32/dc.c (bad modes and unknown DCs).
use runtime::Context;

use crate::{
    POINT, Ptr,
    gdi32::{
        self, ALTERNATE, CreateDCA, GetBrushOrgEx, GetCurrentPositionEx, GetPolyFillMode, GetROP2,
        HDC, MoveToEx, R2, SetBrushOrgEx, SetPolyFillMode, SetROP2, WINDING,
    },
};

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;
const PT: u32 = 0x2400;

fn display(ctx: &mut Context) -> HDC {
    crate::guest::write_bytes(&mut ctx.memory, 0x2300, b"DISPLAY\0");
    let hdc = CreateDCA(ctx, 0x2300, 0, 0, 0);
    assert!(!hdc.is_null());
    hdc
}

fn pt(ctx: &Context) -> (i32, i32) {
    let p = Ptr::<POINT>::new(PT).read(&ctx.memory).unwrap();
    (p.x, p.y)
}

fn set_pt(ctx: &mut Context, x: i32, y: i32) {
    Ptr::<POINT>::new(PT)
        .write(&mut ctx.memory, POINT { x, y })
        .unwrap();
}

/// metafile.c EMR_HEADER: a new DC is R2_COPYPEN and ALTERNATE; dc.c GetROP2/SetROP2.
#[test]
fn rop2_and_poly_fill_mode() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    let hdc = display(ctx);
    let mem = gdi32::CreateCompatibleDC(ctx, HDC::null());
    for dc in [hdc, mem] {
        assert_eq!(GetROP2(ctx, dc), R2::COPYPEN as i32);
        assert_eq!(GetPolyFillMode(ctx, dc), ALTERNATE);
    }
    assert_eq!(SetROP2(ctx, mem, Ok(R2::NOT)), R2::COPYPEN as i32);
    assert_eq!(GetROP2(ctx, mem), R2::NOT as i32);
    assert_eq!(GetROP2(ctx, hdc), R2::COPYPEN as i32);

    assert_eq!(SetPolyFillMode(ctx, mem, WINDING), ALTERNATE);
    assert_eq!(GetPolyFillMode(ctx, mem), WINDING);
    assert_eq!(SetPolyFillMode(ctx, mem, ALTERNATE), WINDING);
    // dc.c SetPolyFillMode: mode <= 0 or > POLYFILL_LAST is 0, ERROR_INVALID_PARAMETER.
    for bad in [0, 3, -1] {
        crate::kernel32::set_last_error(0xdeadbeef);
        assert_eq!(SetPolyFillMode(ctx, mem, bad), 0);
        assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_INVALID_PARAMETER);
    }
    assert_eq!(GetPolyFillMode(ctx, mem), ALTERNATE);

    // get_dc_attr: an unknown DC is 0 with ERROR_INVALID_HANDLE.
    let bad = HDC::from_raw(0xdeadbeef);
    crate::kernel32::set_last_error(0xdeadbeef);
    assert_eq!(GetROP2(ctx, bad), 0);
    assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_INVALID_HANDLE);
    crate::kernel32::set_last_error(0xdeadbeef);
    assert_eq!(GetPolyFillMode(ctx, bad), 0);
    assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_INVALID_HANDLE);
    crate::kernel32::set_last_error(0xdeadbeef);
    assert_eq!(SetPolyFillMode(ctx, bad, WINDING), 0);
    assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_INVALID_HANDLE);
}

/// brush.c test_brush_org (FixBrushOrgEx aside).
#[test]
fn brush_org() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    let hdc = display(ctx);
    let old = 0x2500;
    assert!(SetBrushOrgEx(ctx, hdc, 0, 0, Ptr::new(old)));
    assert!(SetBrushOrgEx(ctx, hdc, 1, 1, Ptr::new(PT)));
    assert_eq!(pt(ctx), (0, 0));
    assert!(SetBrushOrgEx(ctx, hdc, 0x10000, -1, Ptr::new(PT)));
    assert_eq!(pt(ctx), (1, 1));
    let o = Ptr::<POINT>::new(old).read(&ctx.memory).unwrap();
    assert!(SetBrushOrgEx(ctx, hdc, o.x, o.y, Ptr::new(PT)));
    assert_eq!(pt(ctx), (0x10000, -1));
    set_pt(ctx, 7, 7);
    assert!(GetBrushOrgEx(ctx, hdc, Ptr::new(PT)));
    assert_eq!(pt(ctx), (0, 0));
    // A null old-origin pointer is allowed (dc.c SetBrushOrgEx: `if (oldorg)`).
    assert!(SetBrushOrgEx(ctx, hdc, 3, 4, Ptr::new(0)));
    assert!(GetBrushOrgEx(ctx, hdc, Ptr::new(PT)));
    assert_eq!(pt(ctx), (3, 4));

    let bad = HDC::from_raw(0xdeadbeef);
    set_pt(ctx, 9, 9);
    crate::kernel32::set_last_error(0xdeadbeef);
    assert!(!SetBrushOrgEx(ctx, bad, 1, 2, Ptr::new(PT)));
    assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_INVALID_HANDLE);
    assert!(!GetBrushOrgEx(ctx, bad, Ptr::new(PT)));
    assert_eq!(pt(ctx), (9, 9));
}

/// dc.c GetCurrentPositionEx: the position MoveToEx (and LineTo) left; a new DC's is 0,0.
#[test]
fn current_position() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    let mem = gdi32::CreateCompatibleDC(ctx, HDC::null());
    set_pt(ctx, 5, 5);
    assert!(GetCurrentPositionEx(ctx, mem, Ptr::new(PT)));
    assert_eq!(pt(ctx), (0, 0));
    assert!(MoveToEx(ctx, mem, 10, -20, Ptr::new(0)));
    assert!(GetCurrentPositionEx(ctx, mem, Ptr::new(PT)));
    assert_eq!(pt(ctx), (10, -20));

    let bad = HDC::from_raw(0xdeadbeef);
    crate::kernel32::set_last_error(0xdeadbeef);
    assert!(!GetCurrentPositionEx(ctx, bad, Ptr::new(PT)));
    assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_INVALID_HANDLE);
    assert_eq!(pt(ctx), (10, -20));
}
