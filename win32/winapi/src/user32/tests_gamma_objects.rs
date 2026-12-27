// SPDX-License-Identifier: Apache-2.0
//! DirectDraw's gamma ramps (issue 3329) with several surfaces and several objects, and the capability that says
//! there are ramps. Sources: Microsoft's pages, quoted at each test, and deusex-web's
//! tools/wineprobe/ddraw_gamma.wine.txt for the capability and the return values. The display of
//! that run has no gamma table, so no run shows whose ramp the screen has: those expectations are
//! the pages' alone.
//!
//! The ramp is the display's, one for the process: each test has a process of its own.
// provenance: clean learn.microsoft.com IDirectDrawGammaControl::SetGammaRamp, "Gamma controls" (Direct3D 9), DDCAPS

use crate::{
    d3d6, ddraw,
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
const HAL: u32 = 0x4000;
const HEL: u32 = 0x4200;
const HWND: u32 = 1;
const EXCLUSIVE: u32 = 0x10 | 0x1; // DDSCL_EXCLUSIVE | DDSCL_FULLSCREEN
const NORMAL: u32 = 0x8;
const PRIMARY: u32 = 0x200; // DDSCAPS_PRIMARYSURFACE
const OFFSCREEN: u32 = 0x40; // DDSCAPS_OFFSCREENPLAIN
const PRIMARYGAMMA: u32 = 0x2_0000; // DDCAPS2_PRIMARYGAMMA

type Ramp = [u16; 768];

fn setup() -> Context {
    let ctx = context_of(0x100_0000);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0xe0_0000);
    unsafe {
        d3d6::IDirectDraw::VTABLE = 0x7110;
        d3d6::IDirectDraw4::VTABLE = 0x7118;
        d3d6::IDirectDrawGammaControl::VTABLE = 0x7114;
        d3d6::IDirectDrawSurface4::VTABLE = 0x711c;
        ddraw::IDirectDraw::VTABLE = 0x8100;
    }
    crate::user32::create_host_window("t", 640, 480);
    ctx
}

/// Each level darker by `n` 256ths.
fn dim(n: usize) -> Ramp {
    std::array::from_fn(|i| (i % 256 * (256 - n)) as u16)
}

fn put(ctx: &mut Context, ramp: &Ramp) -> u32 {
    for (at, v) in (RAMP..).step_by(2).zip(ramp) {
        ctx.memory.write::<u16>(at, *v);
    }
    RAMP
}

/// How the screen shows full white: the last level of the ramp in force.
fn white(ctx: &mut Context) -> u16 {
    crate::guest::write_bytes(&mut ctx.memory, OUT, b"DISPLAY\0");
    let hdc = CreateDCA(ctx, OUT, 0, 0, 0).to_raw();
    assert!(GetDeviceGammaRamp(ctx, hdc, BACK));
    ctx.memory.read::<u16>(BACK + 2 * 255)
}

/// The IDirectDrawGammaControl of a new surface with `caps` (8 x 8 unless it is the primary one).
fn control(ctx: &mut Context, caps: u32) -> u32 {
    use d3d6::{IDirectDraw4, IDirectDrawSurface4};
    crate::guest::write_bytes(&mut ctx.memory, DESC, &[0; 124]);
    let sized = if caps & PRIMARY == 0 { 0x6 } else { 0 };
    ctx.memory.write::<[u32; 4]>(DESC, [124, 0x1 | sized, 8, 8]);
    ctx.memory.write::<u32>(DESC + 104, caps);
    let dd4 = d3d6::lock().ddraw4;
    assert_eq!(IDirectDraw4::CreateSurface(ctx, dd4, DESC, OUT, 0), 0);
    let surface = ctx.memory.read::<u32>(OUT);
    // IID_IDirectDrawGammaControl {69C11C3E-B46B-11D1-AD7A-00C04FC29B4E} (ddraw.h)
    ctx.memory
        .write::<[u32; 4]>(IID, [0x69c1_1c3e, 0x11d1_b46b, 0xc000_7aad, 0x4e9b_c24f]);
    let hr = IDirectDrawSurface4::QueryInterface(ctx, surface, IID, OUT);
    assert_eq!(hr, 0);
    ctx.memory.read::<u32>(OUT)
}

fn create(ctx: &mut Context) -> u32 {
    assert_eq!(d3d6::DirectDrawCreate(ctx, 0, OUT, 0), 0);
    ctx.memory.read::<u32>(OUT)
}

fn level(ctx: &mut Context, dd: u32, level: u32) {
    let hr = d3d6::IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, level);
    assert_eq!(hr, 0);
}

/// Microsoft, IDirectDrawGammaControl::SetGammaRamp: "Sets the red, green, and blue gamma ramps for the
/// primary surface." A surface that isn't the primary one answers DD_OK (recorded).
#[test]
fn another_surfaces_ramp_is_not_the_screens() {
    in_own_process(
        concat!(module_path!(), "::another_surfaces_ramp_is_not_the_screens"),
        || {
            use d3d6::IDirectDrawGammaControl as Gamma;
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = create(ctx);
            level(ctx, dd, EXCLUSIVE);
            let primary = control(ctx, PRIMARY);
            let other = control(ctx, OFFSCREEN);
            put(ctx, &dim(100));
            assert_eq!(Gamma::SetGammaRamp(ctx, primary, 0, RAMP), 0);
            assert_eq!(white(ctx), 255 * 156, "the primary surface's");
            put(ctx, &dim(3));
            assert_eq!(Gamma::SetGammaRamp(ctx, other, 0, RAMP), 0);
            assert_eq!(white(ctx), 255 * 156, "after the off-screen surface's");
        },
    );
}

/// Microsoft, "Gamma controls": "Whenever your application changes to normal mode, the ramp levels are
/// set aside, taking effect again when the application reinstates full-screen mode"
/// (https://learn.microsoft.com/en-us/windows/win32/direct3d9/gamma-controls).
#[test]
fn a_ramp_set_aside_outlives_another_object() {
    in_own_process(
        concat!(module_path!(), "::a_ramp_set_aside_outlives_another_object"),
        || {
            use d3d6::IDirectDrawGammaControl as Gamma;
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = create(ctx);
            level(ctx, dd, EXCLUSIVE);
            let primary = control(ctx, PRIMARY);
            put(ctx, &dim(100));
            assert_eq!(Gamma::SetGammaRamp(ctx, primary, 0, RAMP), 0);
            level(ctx, dd, NORMAL);
            assert_eq!(white(ctx) >> 8, 255, "normal mode");
            let another = create(ctx);
            assert_ne!(another, dd);
            assert_eq!(d3d6::IDirectDraw::Release(ctx, another), 0);
            level(ctx, dd, EXCLUSIVE);
            assert_eq!(white(ctx), 255 * 156, "full screen again");
        },
    );
}

/// Microsoft, DDCAPS: DDCAPS2_PRIMARYGAMMA "Supports dynamic gamma ramps for the primary surface."
/// Recorded: every version of IDirectDraw has it in both blocks.
#[test]
fn getcaps_says_that_there_are_gamma_ramps() {
    in_own_process(
        concat!(module_path!(), "::getcaps_says_that_there_are_gamma_ramps"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let mut missing = Vec::new();
            let mut look = |ctx: &mut Context, what: &str, get: &dyn Fn(&mut Context) -> u32| {
                for at in [HAL, HEL] {
                    crate::guest::write_bytes(&mut ctx.memory, at, &[0; 380]);
                    ctx.memory.write::<u32>(at, 380);
                }
                assert_eq!(get(ctx), 0, "{what}");
                for (block, at) in [("HAL", HAL), ("HEL", HEL)] {
                    let caps2 = ctx.memory.read::<u32>(at + 8);
                    if caps2 & PRIMARYGAMMA == 0 {
                        missing.push(format!("{what} {block}: dwCaps2 {caps2:#x}"));
                    }
                }
            };
            let dd = create(ctx);
            look(ctx, "d3d6 IDirectDraw", &|ctx| {
                d3d6::IDirectDraw::GetCaps(ctx, dd, HAL, HEL)
            });
            let dd4 = d3d6::lock().ddraw4;
            look(ctx, "d3d6 IDirectDraw4", &|ctx| {
                d3d6::IDirectDraw4::GetCaps(ctx, dd4, HAL, HEL)
            });
            assert_eq!(ddraw::DirectDrawCreate(ctx, 0, OUT, 0) as u32, 0);
            let dd = ctx.memory.read::<u32>(OUT);
            look(ctx, "ddraw IDirectDraw", &|ctx| {
                ddraw::IDirectDraw::GetCaps(ctx, dd, HAL, HEL) as u32
            });
            assert!(missing.is_empty(), "without the bit: {missing:#?}");
        },
    );
}
