// SPDX-License-Identifier: Apache-2.0
//! SetBoundsRect/GetBoundsRect, LineTo's bounds, GetRgnBox and SetPixelV. Expected values are
//! Wine's: dlls/gdi32/tests/dc.c test_boundsrect (the MM_TEXT, non-RTL part) and
//! test_dc_values' GetRgnBox(NULLREGION).
use runtime::Context;

use crate::{
    Ptr, RECT,
    gdi32::{
        self, COLORREF, CreateCompatibleBitmap, CreateCompatibleDC, DCB_ACCUMULATE, DCB_DISABLE,
        DCB_ENABLE, DCB_RESET, DCB_SET, GetBoundsRect, GetRgnBox, HDC, LineTo, MoveToEx,
        NULLREGION, SIMPLEREGION, SelectObject, SetBoundsRect,
    },
};

const R: u32 = 0x2400;

fn rect(ctx: &Context) -> (i32, i32, i32, i32) {
    let r = Ptr::<RECT>::new(R).read(&ctx.memory).unwrap();
    (r.left, r.top, r.right, r.bottom)
}

fn set(ctx: &mut Context, left: i32, top: i32, right: i32, bottom: i32) -> Ptr<RECT> {
    let p = Ptr::<RECT>::new(R);
    p.write(
        &mut ctx.memory,
        RECT {
            left,
            top,
            right,
            bottom,
        },
    )
    .unwrap();
    p
}

fn get(ctx: &mut Context, hdc: HDC) -> (u32, (i32, i32, i32, i32)) {
    let ret = GetBoundsRect(ctx, hdc, Ptr::new(R), 0);
    (ret, rect(ctx))
}

/// A context whose kernel32 heap can hold a bitmap's pixels (as tests_clip_region's setup).
fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

#[test]
fn bounds_rect_set_and_get() {
    crate::test_util::in_own_process(concat!(module_path!(), "::bounds_rect_set_and_get"), || {
        bounds_rect_body(&mut setup())
    });
}

fn bounds_rect_body(ctx: &mut Context) {
    let hdc = CreateCompatibleDC(ctx, HDC::null());
    let bmp = CreateCompatibleBitmap(ctx, hdc, 200, 200);
    assert!(!bmp.is_null(), "CreateCompatibleBitmap");
    assert!(!SelectObject(ctx, hdc, bmp).is_null(), "SelectObject");
    assert_eq!(GetBoundsRect(ctx, hdc, Ptr::new(0), 0), 0);
    assert_eq!(GetBoundsRect(ctx, hdc, Ptr::new(0), !0), 0);
    let r = set(ctx, 10, 20, 40, 50);
    assert_ne!(SetBoundsRect(ctx, hdc, r, DCB_SET) & DCB_RESET, 0);
    assert_eq!(GetBoundsRect(ctx, hdc, Ptr::new(0), DCB_RESET), 0);
    assert_eq!(get(ctx, hdc), (DCB_RESET, (0, 0, 0, 0)));
    assert_eq!(GetBoundsRect(ctx, HDC::null(), Ptr::new(0), !0), 0);
    assert_eq!(SetBoundsRect(ctx, HDC::null(), Ptr::new(0), !0), 0);
    let r = set(ctx, 10, 20, 40, 50);
    assert_eq!(SetBoundsRect(ctx, hdc, r, DCB_SET), DCB_RESET | DCB_DISABLE);
    assert_eq!(get(ctx, hdc), (DCB_SET, (10, 20, 40, 50)));
    let r = set(ctx, 10, 20, 40, 50);
    assert_eq!(SetBoundsRect(ctx, hdc, r, DCB_SET), DCB_SET | DCB_DISABLE);

    // LineTo adds each end point's pixel while enabled, and nothing while disabled.
    SetBoundsRect(ctx, hdc, Ptr::new(0), DCB_RESET | DCB_ENABLE);
    MoveToEx(ctx, hdc, 10, 10, Ptr::new(0));
    LineTo(ctx, hdc, 20, 20);
    assert_eq!(get(ctx, hdc), (DCB_SET, (10, 10, 21, 21)));
    let r = set(ctx, 8, 8, 23, 23);
    SetBoundsRect(ctx, hdc, r, DCB_ACCUMULATE);
    assert_eq!(get(ctx, hdc), (DCB_SET, (8, 8, 23, 23)));
    LineTo(ctx, hdc, 30, 25);
    assert_eq!(get(ctx, hdc), (DCB_SET, (8, 8, 31, 26)));
    SetBoundsRect(ctx, hdc, Ptr::new(0), DCB_DISABLE);
    LineTo(ctx, hdc, 40, 40);
    assert_eq!(get(ctx, hdc), (DCB_SET, (8, 8, 31, 26)));
    // Kept past the bitmap; GetBoundsRect cuts them to it.
    SetBoundsRect(ctx, hdc, Ptr::new(0), DCB_ENABLE);
    LineTo(ctx, hdc, 300, 30);
    assert_eq!(get(ctx, hdc), (DCB_SET, (8, 8, 200, 41)));
    LineTo(ctx, hdc, -300, -300);
    assert_eq!(get(ctx, hdc), (DCB_SET, (0, 0, 200, 41)));
    assert_eq!(GetBoundsRect(ctx, hdc, Ptr::new(R), DCB_RESET), DCB_SET);
    assert_eq!(get(ctx, hdc), (DCB_RESET, (0, 0, 0, 0)));
    assert_eq!(
        SetBoundsRect(ctx, hdc, Ptr::new(0), DCB_ENABLE | DCB_DISABLE),
        0
    );
    let faked = crate::faked::snapshot();
    assert!(
        faked
            .iter()
            .any(|(_, _, w, _)| w.starts_with("SetBoundsRect(DCB_ENABLE)")),
        "the partial accumulation isn't logged"
    );

    // The empty answer goes through dp_to_lp too (Wine dc.c NtGdiGetBoundsRect): with the
    // viewport origin at (20, 30) it is (-20,-30)-(-20,-30).
    gdi32::SetViewportOrgEx(ctx, hdc, 20, 30, 0);
    assert_eq!(get(ctx, hdc), (DCB_RESET, (-20, -30, -20, -30)));
    gdi32::SetViewportOrgEx(ctx, hdc, 0, 0, 0);

    // A display DC clips to its visible rectangle (the screen), not to its 1x1 bitmap.
    crate::guest::write_bytes(&mut ctx.memory, 0x2300, b"DISPLAY\0");
    let screen = gdi32::CreateDCA(ctx, 0x2300, 0, 0, 0);
    let vis = super::clip::vis_rect(screen).unwrap();
    let r = set(ctx, 10, 20, 40, 50);
    SetBoundsRect(ctx, screen, r, DCB_SET);
    assert_eq!(
        get(ctx, screen),
        (DCB_SET, (10, 20, 40.min(vis.right), 50.min(vis.bottom)))
    );
    assert!(vis.right > 10 && vis.bottom > 20, "{vis:?}");
}

#[test]
fn rgn_box_and_set_pixel_v() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    let empty = gdi32::CreateRectRgn(ctx, 0, 0, 0, 0);
    assert_eq!(GetRgnBox(ctx, empty, Ptr::new(R)), NULLREGION);
    assert_eq!(rect(ctx), (0, 0, 0, 0));
    let r = gdi32::CreateRectRgn(ctx, 30, 40, 10, 20);
    assert_eq!(GetRgnBox(ctx, r, Ptr::new(R)), SIMPLEREGION);
    assert_eq!(rect(ctx), (10, 20, 30, 40));
    let hdc = CreateCompatibleDC(ctx, HDC::null());
    assert_eq!(GetRgnBox(ctx, gdi32::HGDIOBJ::null(), Ptr::new(R)), 0);
    assert!(gdi32::SetPixelV(
        ctx,
        hdc,
        0,
        0,
        COLORREF::from_rgb(1, 2, 3)
    ));
    assert!(!gdi32::SetPixelV(
        ctx,
        HDC::null(),
        0,
        0,
        COLORREF::from_rgb(1, 2, 3)
    ));
}
