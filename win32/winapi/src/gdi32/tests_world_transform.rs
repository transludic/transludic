//! The world transform (mapping.rs): checks ported from Wine's dlls/gdi32/tests/mapping.c
//! test_world_transform (its GM_ADVANCED half: lines 135-271) and test_modify_world_transform
//! (lines 386-430), expected values from those checks (in terms of GetDeviceCaps as there), plus
//! CreateICA (dlls/gdi32/dc.c: CreateDCA).

use runtime::Context;

use crate::gdi32::{GetDeviceCapsArg as C, HDC, *};

const OUT: u32 = 0x2000;

/// mapping.c rough_match: within 0.5%.
fn rough(got: i32, expected: i32) -> bool {
    muldiv(got - expected, 1000, expected).abs() <= 5
}

fn ext(ctx: &mut Context, f: fn(&mut Context, HDC, u32) -> bool, hdc: HDC) -> (i32, i32) {
    assert!(f(ctx, hdc, OUT));
    let [x, y] = ctx.memory.read::<[i32; 2]>(OUT);
    (x, y)
}

/// mapping.c expect_LPtoDP's point (1000, 1000) through LPtoDP.
fn lp_to_dp(ctx: &mut Context, hdc: HDC) -> (i32, i32) {
    ctx.memory.write::<[i32; 2]>(OUT + 0x10, [1000, 1000]);
    assert!(LPtoDP(ctx, hdc, OUT + 0x10, 1));
    let [x, y] = ctx.memory.read::<[i32; 2]>(OUT + 0x10);
    (x, y)
}

/// mapping.c expect_world_transform: eM11 and eM22 as given, the rest 0.
fn expect_world(ctx: &mut Context, hdc: HDC, m11: f32, m22: f32) {
    ctx.memory.write::<[u32; 6]>(OUT + 0x20, [0xcccc_cccc; 6]);
    assert!(GetWorldTransform(ctx, hdc, OUT + 0x20));
    assert_eq!(
        ctx.memory.read::<[f32; 6]>(OUT + 0x20),
        [m11, 0.0, 0.0, m22, 0.0, 0.0]
    );
}

fn set_xform(ctx: &mut Context, xf: [f32; 6]) -> u32 {
    ctx.memory.write::<[f32; 6]>(OUT + 0x40, xf);
    OUT + 0x40
}

#[test]
fn world_transform_advanced() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    let hdc = CreateCompatibleDC(ctx, HDC::null());
    let (res_x, res_y) = (device_caps(C::HORZRES), device_caps(C::VERTRES));

    // GM_COMPATIBLE (the default) refuses SetWorldTransform (mapping.c:94).
    assert_eq!(GetGraphicsMode(ctx, hdc), GM_COMPATIBLE);
    let xf = set_xform(ctx, [20.0, 0.0, 0.0, 20.0, 0.0, 0.0]);
    assert!(!SetWorldTransform(ctx, hdc, xf));
    expect_world(ctx, hdc, 1.0, 1.0);

    assert_eq!(SetGraphicsMode(ctx, hdc, GM_ADVANCED), GM_COMPATIBLE);
    assert_eq!(ext(ctx, GetViewportExtEx, hdc), (1, 1));
    assert_eq!(ext(ctx, GetWindowExtEx, hdc), (1, 1));
    expect_world(ctx, hdc, 1.0, 1.0);
    assert_eq!(lp_to_dp(ctx, hdc), (1000, 1000));

    // eM11 * eM22 == eM12 * eM21: refused.
    let xf = set_xform(ctx, [1.0, 2.0, 1.0, 2.0, 0.0, 0.0]);
    assert!(!SetWorldTransform(ctx, hdc, xf));

    let xf = set_xform(ctx, [20.0, 0.0, 0.0, 20.0, 0.0, 0.0]);
    assert!(SetWorldTransform(ctx, hdc, xf));
    assert_eq!(ext(ctx, GetViewportExtEx, hdc), (1, 1));
    assert_eq!(ext(ctx, GetWindowExtEx, hdc), (1, 1));
    expect_world(ctx, hdc, 20.0, 20.0);
    assert_eq!(lp_to_dp(ctx, hdc), (20000, 20000));

    assert_eq!(SetMapMode(ctx, hdc, MM_LOMETRIC), MM_TEXT);
    assert_eq!(ext(ctx, GetViewportExtEx, hdc), (res_x, -res_y));
    let (wx, wy) = ext(ctx, GetWindowExtEx, hdc);
    expect_world(ctx, hdc, 20.0, 20.0);
    let (x, y) = lp_to_dp(ctx, hdc);
    assert!(rough(x, muldiv(20000, res_x, wx)), "{x}");
    assert!(rough(y, -muldiv(20000, res_y, wy)), "{y}");

    assert_eq!(SetMapMode(ctx, hdc, MM_TEXT), MM_LOMETRIC);
    assert_eq!(ext(ctx, GetViewportExtEx, hdc), (1, 1));
    assert_eq!(ext(ctx, GetWindowExtEx, hdc), (1, 1));
    expect_world(ctx, hdc, 20.0, 20.0);
    assert_eq!(lp_to_dp(ctx, hdc), (20000, 20000));

    ctx.memory.write::<[u32; 2]>(OUT, [0xdeadbeef; 2]);
    assert!(SetViewportExtEx(ctx, hdc, -1, -1, OUT));
    assert_eq!(ctx.memory.read::<[i32; 2]>(OUT), [1, 1]);
    assert_eq!(ext(ctx, GetViewportExtEx, hdc), (1, 1));
    expect_world(ctx, hdc, 20.0, 20.0);
    assert_eq!(lp_to_dp(ctx, hdc), (20000, 20000));

    assert_eq!(SetMapMode(ctx, hdc, MM_ANISOTROPIC), MM_TEXT);
    assert_eq!(ext(ctx, GetViewportExtEx, hdc), (1, 1));
    expect_world(ctx, hdc, 20.0, 20.0);
    assert_eq!(lp_to_dp(ctx, hdc), (20000, 20000));
    ctx.memory.write::<[u32; 2]>(OUT, [0xdeadbeef; 2]);
    assert!(SetViewportExtEx(ctx, hdc, -1, -1, OUT));
    assert_eq!(ctx.memory.read::<[i32; 2]>(OUT), [1, 1]);
    assert_eq!(ext(ctx, GetViewportExtEx, hdc), (-1, -1));
    assert_eq!(ext(ctx, GetWindowExtEx, hdc), (1, 1));
    expect_world(ctx, hdc, 20.0, 20.0);
    assert_eq!(lp_to_dp(ctx, hdc), (-20000, -20000));

    // Back to GM_COMPATIBLE: allowed, and the world transform stays (mapping.c:264).
    assert_ne!(SetGraphicsMode(ctx, hdc, GM_COMPATIBLE), 0);
    assert_eq!(GetGraphicsMode(ctx, hdc), GM_COMPATIBLE);
    assert_eq!(ext(ctx, GetViewportExtEx, hdc), (-1, -1));
    expect_world(ctx, hdc, 20.0, 20.0);
    assert_eq!(lp_to_dp(ctx, hdc), (-20000, -20000));

    // An unknown mode, and an unknown DC (dlls/win32u/dc.c set_graphics_mode, get_dc_attr).
    assert_eq!(SetGraphicsMode(ctx, hdc, 3), 0);
    assert_eq!(SetGraphicsMode(ctx, hdc, 0), 0);
    assert_eq!(GetGraphicsMode(ctx, hdc), GM_COMPATIBLE);
    let bad = HDC::from_raw(0x7777);
    assert_eq!(GetGraphicsMode(ctx, bad), 0);
    assert!(!GetWorldTransform(ctx, bad, OUT + 0x20));
    assert!(!ModifyWorldTransform(ctx, bad, 0, 1));
    assert!(DeleteDC(ctx, hdc));
}

#[test]
fn modify_world_transform() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    let hdc = CreateCompatibleDC(ctx, HDC::null());
    assert_ne!(SetGraphicsMode(ctx, hdc, GM_ADVANCED), 0);
    assert!(ModifyWorldTransform(ctx, hdc, 0, 1)); // MWT_IDENTITY
    assert!(!ModifyWorldTransform(ctx, hdc, 0, 2)); // MWT_LEFTMULTIPLY
    assert!(!ModifyWorldTransform(ctx, hdc, 0, 3)); // MWT_RIGHTMULTIPLY

    let want = [2.0f32, 0.0, 0.0, 1.0, 0.0, 0.0];
    let xf = set_xform(ctx, want);
    assert!(ModifyWorldTransform(ctx, hdc, xf, 4)); // MWT_SET
    ctx.memory.write::<[u32; 6]>(OUT + 0x20, [0xcccc_cccc; 6]);
    assert!(GetWorldTransform(ctx, hdc, OUT + 0x20));
    assert_eq!(ctx.memory.read::<[f32; 6]>(OUT + 0x20), want);

    let xf = set_xform(ctx, [1.0, 1.0, 1.0, 1.0, 0.0, 0.0]);
    assert!(!ModifyWorldTransform(ctx, hdc, xf, 4));
    assert!(DeleteDC(ctx, hdc));
}

/// MWT_LEFTMULTIPLY puts the given transform first, MWT_RIGHTMULTIPLY after (Microsoft's
/// ModifyWorldTransform docs; Wine: combine_transform(world, xform, world) / (world, world,
/// xform)), in either graphics mode; DPtoLP inverts the whole transform.
#[test]
fn multiply_order_and_inverse() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    let hdc = CreateCompatibleDC(ctx, HDC::null());
    // Scale by 2, then (right) translate by (5, 7): (1000, 1000) -> (2005, 2007).
    let scale = set_xform(ctx, [2.0, 0.0, 0.0, 2.0, 0.0, 0.0]);
    assert!(ModifyWorldTransform(ctx, hdc, scale, 3));
    let shift = set_xform(ctx, [1.0, 0.0, 0.0, 1.0, 5.0, 7.0]);
    assert!(ModifyWorldTransform(ctx, hdc, shift, 3));
    assert_eq!(lp_to_dp(ctx, hdc), (2005, 2007));
    ctx.memory.write::<[i32; 2]>(OUT + 0x10, [2005, 2007]);
    assert!(DPtoLP(ctx, hdc, OUT + 0x10, 1));
    assert_eq!(ctx.memory.read::<[i32; 2]>(OUT + 0x10), [1000, 1000]);
    // Translate first (left), then the existing transform: (1000 + 5) * 2 + 5, ...
    assert!(ModifyWorldTransform(ctx, hdc, shift, 2));
    assert_eq!(lp_to_dp(ctx, hdc), (2015, 2021));
    // A singular transform (all zero after MWT_RIGHTMULTIPLY by 0): DPtoLP fails.
    let zero = set_xform(ctx, [0.0; 6]);
    assert!(ModifyWorldTransform(ctx, hdc, zero, 3));
    assert!(!DPtoLP(ctx, hdc, OUT + 0x10, 1));
    assert!(!ModifyWorldTransform(ctx, hdc, shift, 5), "unknown mode");
    assert!(DeleteDC(ctx, hdc));
}

#[test]
fn create_ic_is_create_dc() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        OUT,
        b"DISPLAY\0"
    ));
    let ic = CreateICA(ctx, OUT, 0, 0, 0);
    assert!(!ic.is_null());
    assert_eq!(GetGraphicsMode(ctx, ic), GM_COMPATIBLE);
    assert!(DeleteDC(ctx, ic));
}
