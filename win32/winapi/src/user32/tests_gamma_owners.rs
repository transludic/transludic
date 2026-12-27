// SPDX-License-Identifier: Apache-2.0
//! Whose gamma ramp the screen has with several DirectDraw objects of the d3d6 module, and what an
//! IDirectDrawGammaControl answers for a surface that isn't the primary one (issue 3329).
//!
//! Sources: Microsoft's IDirectDrawGammaControl pages ("for the primary surface") and "Gamma controls"
//! (a ramp is set aside in normal mode and back in full-screen mode); the return values, and that
//! nothing is written for another surface, are a run of Wine 12.0-rc1 (every kind of surface: Set
//! and Get DD_OK, both DDERR_INVALIDPARAMS for NULL).
// provenance: clean learn.microsoft.com IDirectDrawGammaControl, "Gamma controls" (Direct3D 9)

use crate::{
    d3d6::{
        self, IDirectDraw, IDirectDraw4, IDirectDrawGammaControl as Gamma, IDirectDrawSurface4,
    },
    gdi32::{CreateDCA, GetDeviceGammaRamp},
    kernel32,
    test_util::{context_of, in_own_process},
};
use runtime::Context;

const OUT: u32 = 0x2000;
const IID: u32 = 0x2080;
const DESC: u32 = 0x2100;
const RAMP: u32 = 0x3000;
const BACK: u32 = 0x3800;
const HWND: u32 = 1;
const EXCLUSIVE: u32 = 0x10 | 0x1; // DDSCL_EXCLUSIVE | DDSCL_FULLSCREEN
const NORMAL: u32 = 0x8;
const PRIMARY: u32 = 0x200; // DDSCAPS_PRIMARYSURFACE
const OFFSCREEN: u32 = 0x40; // DDSCAPS_OFFSCREENPLAIN
const TEXTURE: u32 = 0x1000; // DDSCAPS_TEXTURE
const INVALIDPARAMS: u32 = 0x8007_0057;

fn setup() -> Context {
    let ctx = context_of(0x100_0000);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0xe0_0000);
    unsafe {
        IDirectDraw::VTABLE = 0x7110;
        IDirectDraw4::VTABLE = 0x7118;
        Gamma::VTABLE = 0x7114;
        IDirectDrawSurface4::VTABLE = 0x711c;
    }
    crate::user32::create_host_window("t", 640, 480);
    ctx
}

/// A ramp whose last level, full white, is `white`.
fn put(ctx: &mut Context, white: u16) {
    for i in 0..768u32 {
        let level = (i % 256) * u32::from(white) / 255;
        ctx.memory.write::<u16>(RAMP + i * 2, level as u16);
    }
}

/// How the screen shows full white.
fn white(ctx: &mut Context) -> u16 {
    crate::guest::write_bytes(&mut ctx.memory, OUT, b"DISPLAY\0");
    let hdc = CreateDCA(ctx, OUT, 0, 0, 0).to_raw();
    assert!(GetDeviceGammaRamp(ctx, hdc, BACK));
    ctx.memory.read::<u16>(BACK + 2 * 255)
}

fn create(ctx: &mut Context) -> u32 {
    assert_eq!(d3d6::DirectDrawCreate(ctx, 0, OUT, 0), 0);
    ctx.memory.read::<u32>(OUT)
}

fn level(ctx: &mut Context, dd: u32, level: u32) {
    assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, level), 0);
}

/// The gamma control of a new surface of `dd` (an IDirectDraw), 8 x 8 unless it is the primary one.
fn control(ctx: &mut Context, dd: u32, caps: u32) -> u32 {
    crate::guest::write_bytes(&mut ctx.memory, DESC, &[0; 108]);
    let sized = if caps & PRIMARY == 0 { 0x6 } else { 0 };
    ctx.memory.write::<[u32; 4]>(DESC, [108, 0x1 | sized, 8, 8]);
    ctx.memory.write::<u32>(DESC + 104, caps);
    assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), 0);
    let surface = ctx.memory.read::<u32>(OUT);
    // IID_IDirectDrawGammaControl {69C11C3E-B46B-11D1-AD7A-00C04FC29B4E} (ddraw.h)
    ctx.memory
        .write::<[u32; 4]>(IID, [0x69c1_1c3e, 0x11d1_b46b, 0xc000_7aad, 0x4e9b_c24f]);
    let hr = IDirectDrawSurface4::QueryInterface(ctx, surface, IID, OUT);
    assert_eq!(hr, 0);
    ctx.memory.read::<u32>(OUT)
}

#[test]
fn a_surface_that_is_not_the_primary_one_has_no_ramp() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_surface_that_is_not_the_primary_one_has_no_ramp"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = create(ctx);
            level(ctx, dd, EXCLUSIVE);
            put(ctx, 0x4000);
            for caps in [OFFSCREEN, TEXTURE] {
                let other = control(ctx, dd, caps);
                assert_eq!(Gamma::SetGammaRamp(ctx, other, 0, RAMP), 0, "{caps:#x}");
                assert_eq!(white(ctx), 0xffff, "{caps:#x}: the screen's stays");
                crate::guest::write_bytes(&mut ctx.memory, BACK, &[0x11; 1536]);
                assert_eq!(Gamma::GetGammaRamp(ctx, other, 0, BACK), 0, "{caps:#x}");
                let got = ctx.memory.read::<u16>(BACK + 2 * 255);
                assert_eq!(got, 0x1111, "{caps:#x}: nothing written");
                assert_eq!(Gamma::SetGammaRamp(ctx, other, 0, 0), INVALIDPARAMS);
                assert_eq!(Gamma::GetGammaRamp(ctx, other, 0, 0), INVALIDPARAMS);
            }
        },
    );
}

/// Each object's ramp comes back with its own full-screen mode, and goes with the object.
#[test]
fn every_object_has_its_own_ramp() {
    in_own_process(
        concat!(module_path!(), "::every_object_has_its_own_ramp"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (first, second) = (create(ctx), create(ctx));
            assert_ne!(first, second);
            for (dd, shade) in [(first, 0x4000), (second, 0x9000)] {
                level(ctx, dd, EXCLUSIVE);
                let primary = control(ctx, dd, PRIMARY);
                assert_eq!(white(ctx), 0xffff, "before its own");
                put(ctx, shade);
                assert_eq!(Gamma::SetGammaRamp(ctx, primary, 0, RAMP), 0);
                assert_eq!(white(ctx), shade);
                level(ctx, dd, NORMAL);
                assert_eq!(white(ctx), 0xffff, "set aside");
            }
            level(ctx, first, EXCLUSIVE);
            assert_eq!(white(ctx), 0x4000);
            level(ctx, first, NORMAL);
            level(ctx, second, EXCLUSIVE);
            assert_eq!(white(ctx), 0x9000);
            // Destroyed in full-screen mode: its ramp leaves the screen, the other's stays kept.
            assert_eq!(IDirectDraw::Release(ctx, second), 0);
            assert_eq!(white(ctx), 0xffff);
            level(ctx, first, EXCLUSIVE);
            assert_eq!(white(ctx), 0x4000);
        },
    );
}
