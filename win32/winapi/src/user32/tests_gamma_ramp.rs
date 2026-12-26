//! Gamma ramps (issue 3329): GDI's, Direct3D 8's and 9's and DirectDraw's. Which ramps are taken,
//! whose is in force (read back with GetDeviceGammaRamp, which answers what the screen has), and
//! the shown pixels, on SDL's dummy display. What is expected comes from Microsoft's pages, cited
//! at each test, and from Wine's dlls/gdi32/tests/dc.c test_gamma.
//!
//! The ramp is the display's, one for the process: each test has a process of its own.

use crate::{
    d3d6, d3d8, d3d9, ddraw,
    gdi32::{
        CreateCompatibleDC, CreateDCA, CreateMetaFileA, GetDeviceGammaRamp, HDC, SetDeviceGammaRamp,
    },
    kernel32,
    test_util::{context_of, in_own_process},
};
use runtime::Context;

const OUT: u32 = 0x2000;
const PP: u32 = 0x2010;
const IID: u32 = 0x2080;
const DESC: u32 = 0x2100;
/// The ramp a call takes, and the one it gives back.
const RAMP: u32 = 0x3000;
const BACK: u32 = 0x3800;
const HWND: u32 = 1;
const OK: u32 = 0;

fn setup() -> Context {
    setup_with(|| ())
}

/// `before_host`: what to change once the tests' environment is set (context_of: headless) and
/// before the host reads it.
fn setup_with(before_host: impl FnOnce()) -> Context {
    let ctx = context_of(0x100_0000);
    before_host();
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0xe0_0000);
    unsafe {
        d3d9::IDirect3D9::VTABLE = 0x7200;
        d3d9::IDirect3DDevice9::VTABLE = 0x7204;
        d3d9::IDirect3DSurface9::VTABLE = 0x7208;
        d3d9::IDirect3DSwapChain9::VTABLE = 0x720c;
        d3d8::IDirect3D8::VTABLE = 0x7100;
        d3d8::IDirect3DDevice8::VTABLE = 0x7104;
        d3d8::IDirect3DSwapChain8::VTABLE = 0x7108;
        d3d8::IDirect3DSurface8::VTABLE = 0x710c;
        d3d6::IDirectDraw::VTABLE = 0x7110;
        d3d6::IDirectDraw4::VTABLE = 0x7118;
        d3d6::IDirectDrawGammaControl::VTABLE = 0x7114;
        let ret = crate::test_util::RET;
        d3d9::IDirect3DVertexDeclaration9::VTABLE = ret;
        d3d9::IDirect3DStateBlock9::VTABLE = ret;
    }
    ctx
}

type Ramp = [u16; 768];

/// The same curve for the three channels.
fn grey(f: impl Fn(u32) -> u32) -> Ramp {
    std::array::from_fn(|i| f(i as u32 % 256) as u16)
}

/// Half as bright, or `n` 256ths darker.
fn dim(n: u32) -> Ramp {
    grey(|i| i * (256 - n))
}

/// The identity's levels: each entry's high byte is its index.
fn is_identity(ramp: &Ramp) -> bool {
    (0..768).all(|i| ramp[i] >> 8 == i as u16 % 256)
}

fn put(ctx: &mut Context, ramp: &Ramp) -> u32 {
    for (at, v) in (RAMP..).step_by(2).zip(ramp) {
        ctx.memory.write::<u16>(at, *v);
    }
    RAMP
}

fn back(ctx: &Context) -> Ramp {
    std::array::from_fn(|i| ctx.memory.read::<u16>(BACK + 2 * i as u32))
}

fn screen_dc(ctx: &mut Context) -> u32 {
    crate::guest::write_bytes(&mut ctx.memory, OUT, b"DISPLAY\0");
    let hdc = CreateDCA(ctx, OUT, 0, 0, 0);
    assert!(!hdc.is_null());
    hdc.to_raw()
}

/// The ramp the screen has.
fn on_screen(ctx: &mut Context, hdc: u32) -> Ramp {
    assert!(GetDeviceGammaRamp(ctx, hdc, BACK));
    back(ctx)
}

/// Wine: dlls/gdi32/tests/dc.c test_gamma, its ramps in its order with its answers; and after a
/// refused one (Microsoft: "prevent ramps that would result in nearly all pixels approaching a
/// single value"), the ramp before it stays.
#[test]
fn windows_takes_these_ramps_from_gdi() {
    in_own_process(
        concat!(module_path!(), "::windows_takes_these_ramps_from_gdi"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hdc = screen_dc(ctx);
            let old = on_screen(ctx, hdc);
            assert!(is_identity(&old));
            put(ctx, &old);
            assert!(SetDeviceGammaRamp(ctx, hdc, RAMP), "the old ramp");
            assert_eq!(on_screen(ctx, hdc), old);

            let mut no_red = old;
            no_red[..256].fill(0);
            let mut stairs = grey(|i| i * 256);
            for i in (0..768).step_by(2) {
                stairs[i + 1] = stairs[i];
            }
            let cases = [
                ("one channel all zeroes", no_red, false),
                ("levels in the low byte", grey(|i| i), false),
                ("i * 256", grey(|i| i * 256), true),
                (
                    "bright",
                    grey(|i| match i {
                        0 => 0,
                        1 => 0x7fff,
                        _ => 0xffff,
                    }),
                    false,
                ),
                ("i * 512, wrapping", grey(|i| i * 512), true),
                ("stairs", stairs, true),
                // Microsoft's page: a black or a white screen.
                ("black", [0; 768], false),
                ("white", [0xffff; 768], false),
                // Common brightness curves of the time.
                ("half", dim(128), true),
                (
                    "gamma 1.7",
                    grey(|i| ((i as f32 / 255.0).powf(1.0 / 1.7) * 65535.0) as u32),
                    true,
                ),
            ];
            let mut screen = old;
            for (what, ramp, taken) in cases {
                put(ctx, &ramp);
                assert_eq!(SetDeviceGammaRamp(ctx, hdc, RAMP), taken, "{what}");
                if taken {
                    screen = ramp;
                }
                assert_eq!(on_screen(ctx, hdc), screen, "{what}");
            }
        },
    );
}

/// Only a DC of the display has a ramp. Wine: dlls/gdi32/tests/dc.c test_device_caps: a DC that
/// isn't one is FALSE, ERROR_INVALID_PARAMETER.
#[test]
fn only_a_display_dc_has_a_ramp() {
    in_own_process(
        concat!(module_path!(), "::only_a_display_dc_has_a_ramp"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            put(ctx, &dim(64));
            let memory = CreateCompatibleDC(ctx, HDC::null()).to_raw();
            let metafile = CreateMetaFileA(ctx, 0).to_raw();
            for (what, hdc) in [
                ("no DC", 0xdead_beef),
                ("NULL", 0),
                ("memory", memory),
                ("metafile", metafile),
            ] {
                kernel32::set_last_error(0);
                assert!(!GetDeviceGammaRamp(ctx, hdc, BACK), "{what}");
                assert_eq!(kernel32::GetLastError(ctx), 87, "{what}");
                kernel32::set_last_error(0);
                assert!(!SetDeviceGammaRamp(ctx, hdc, RAMP), "{what}");
                assert_eq!(kernel32::GetLastError(ctx), 87, "{what}");
            }
            let hdc = screen_dc(ctx);
            for bad in [0, 0xffff_fff0, 0x100_0000 - 1000] {
                assert!(!GetDeviceGammaRamp(ctx, hdc, bad), "{bad:#x}");
                assert!(!SetDeviceGammaRamp(ctx, hdc, bad), "{bad:#x}");
            }
            assert!(is_identity(&on_screen(ctx, hdc)));
            // GetDeviceCaps(COLORMGMTCAPS) says so: CM_GAMMA_RAMP.
            let caps = crate::gdi32::GetDeviceCapsArg::try_from(121);
            assert_eq!(
                crate::gdi32::GetDeviceCaps(ctx, HDC::from_raw(hdc), caps),
                2
            );
        },
    );
}

/// "The gamma ramp is also reset on most display events (connecting/disconnecting a monitor,
/// resolution changes, etc.)" (SetDeviceGammaRamp).
#[test]
fn a_mode_change_resets_the_screens_ramp() {
    in_own_process(
        concat!(module_path!(), "::a_mode_change_resets_the_screens_ramp"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hdc = screen_dc(ctx);
            put(ctx, &dim(64));
            assert!(SetDeviceGammaRamp(ctx, hdc, RAMP));
            let mode = crate::user32::display_mode();
            assert!(!crate::user32::set_mode(Some(mode)));
            assert_eq!(on_screen(ctx, hdc), dim(64), "the same mode again");
            assert!(crate::user32::set_mode(Some((800, 600, 32))));
            assert!(is_identity(&on_screen(ctx, hdc)));
        },
    );
}

/// D3DPRESENT_PARAMETERS: 640x480 X8R8G8B8, one back buffer, DISCARD.
fn params9(ctx: &mut Context, windowed: u32) {
    let mut pp = [0u32; 14];
    (pp[0], pp[1], pp[2], pp[3], pp[6], pp[7], pp[8]) = (640, 480, 22, 1, 1, HWND, windowed);
    ctx.memory.write(PP, pp);
}

/// Microsoft's gamma controls page (https://learn.microsoft.com/en-us/windows/win32/direct3d9/gamma-controls):
/// "the levels you set in the arrays are only used when your application is in full-screen,
/// exclusive mode. Whenever your application changes to normal mode, the ramp levels are set
/// aside, taking effect again when the application reinstates full-screen mode"; the default
/// ramp is the identity; "You can even set the entries to all zeroes".
#[test]
fn a_direct3d9_ramp_is_in_force_while_full_screen() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_direct3d9_ramp_is_in_force_while_full_screen"
        ),
        || {
            use d3d9::{IDirect3D9, IDirect3DDevice9 as Dev};
            let mut ctx = setup();
            let ctx = &mut ctx;
            crate::user32::create_host_window("t", 640, 480);
            let hdc = screen_dc(ctx);
            let d3d = d3d9::Direct3DCreate9(ctx, 32);
            params9(ctx, 0);
            assert_eq!(
                IDirect3D9::CreateDevice(ctx, d3d, 0, 1, HWND, 0x40, PP, OUT),
                OK
            );
            let dev = ctx.memory.read::<u32>(OUT);
            Dev::GetGammaRamp(ctx, dev, 0, BACK);
            assert!(is_identity(&back(ctx)), "the default");

            put(ctx, &dim(100));
            Dev::SetGammaRamp(ctx, dev, 0, 0, RAMP);
            Dev::GetGammaRamp(ctx, dev, 0, BACK);
            assert_eq!(back(ctx), dim(100));
            assert_eq!(on_screen(ctx, hdc), dim(100));

            params9(ctx, 1);
            assert_eq!(Dev::Reset(ctx, dev, PP), OK);
            assert!(is_identity(&on_screen(ctx, hdc)), "set aside in a window");
            Dev::GetGammaRamp(ctx, dev, 0, BACK);
            assert_eq!(back(ctx), dim(100), "still the device's");
            put(ctx, &[0; 768]);
            Dev::SetGammaRamp(ctx, dev, 0, 1, RAMP); // D3DSGR_CALIBRATE: no calibrator, as it is
            assert!(is_identity(&on_screen(ctx, hdc)), "one set in a window");

            params9(ctx, 0);
            assert_eq!(Dev::Reset(ctx, dev, PP), OK);
            assert_eq!(on_screen(ctx, hdc), [0; 768], "full-screen again");

            // What can't be used: nothing changes, and no value to say so.
            put(ctx, &dim(3));
            Dev::SetGammaRamp(ctx, dev, 0, 0, 0);
            Dev::SetGammaRamp(ctx, dev, 0, 0, 0x100_0000 - 1000);
            Dev::SetGammaRamp(ctx, dev, 1, 0, RAMP);
            Dev::GetGammaRamp(ctx, dev, 0, 0);
            assert_eq!(on_screen(ctx, hdc), [0; 768]);

            // GDI's, set over it, is the screen's; the device's next one again.
            put(ctx, &dim(64));
            assert!(SetDeviceGammaRamp(ctx, hdc, RAMP));
            assert_eq!(on_screen(ctx, hdc), dim(64));
            put(ctx, &dim(10));
            Dev::SetGammaRamp(ctx, dev, 0, 0, RAMP);
            assert_eq!(on_screen(ctx, hdc), dim(10));

            // The device gone, its ramp goes with it.
            assert_eq!(Dev::Release(ctx, dev), 0);
            assert_eq!(on_screen(ctx, hdc), dim(64));
        },
    );
}

/// Direct3D 8's, the same ("In DirectX 8, SetGammaRamp will set the gamma ramp only on a
/// full-screen mode application": IDirect3DDevice9::SetGammaRamp's page).
#[test]
fn a_direct3d8_ramp_is_in_force_while_full_screen() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_direct3d8_ramp_is_in_force_while_full_screen"
        ),
        || {
            use d3d8::{IDirect3D8, IDirect3DDevice8 as Dev};
            let mut ctx = setup();
            let ctx = &mut ctx;
            crate::user32::create_host_window("t", 640, 480);
            let hdc = screen_dc(ctx);
            let d3d = d3d8::Direct3DCreate8(ctx, 220);
            let params = |ctx: &mut Context, windowed: u32| {
                let pp = [640, 480, 22, 1, 0, 1, HWND, windowed, 0, 0, 0, 0, 0];
                ctx.memory.write::<[u32; 13]>(PP, pp);
            };
            params(ctx, 0);
            assert_eq!(
                IDirect3D8::CreateDevice(ctx, d3d, 0, 1, HWND, 0x40, PP, OUT),
                OK
            );
            let dev = ctx.memory.read::<u32>(OUT);
            Dev::GetGammaRamp(ctx, dev, BACK);
            assert!(is_identity(&back(ctx)), "the default");
            put(ctx, &dim(100));
            Dev::SetGammaRamp(ctx, dev, 0, RAMP);
            Dev::GetGammaRamp(ctx, dev, BACK);
            assert_eq!(back(ctx), dim(100));
            assert_eq!(on_screen(ctx, hdc), dim(100));
            params(ctx, 1);
            assert_eq!(Dev::Reset(ctx, dev, PP), OK);
            assert!(is_identity(&on_screen(ctx, hdc)));
            assert_eq!(Dev::Release(ctx, dev), 0);
        },
    );
}

const EXCLUSIVE: u32 = 0x10 | 0x1; // DDSCL_EXCLUSIVE | DDSCL_FULLSCREEN
const NORMAL: u32 = 0x8;

/// IDirectDrawGammaControl of `surface`, from its QueryInterface.
fn gamma_iid(ctx: &mut Context) -> u32 {
    // IID_IDirectDrawGammaControl {69C11C3E-B46B-11D1-AD7A-00C04FC29B4E} (ddraw.h)
    ctx.memory
        .write::<[u32; 4]>(IID, [0x69c1_1c3e, 0x11d1_b46b, 0xc000_7aad, 0x4e9b_c24f]);
    IID
}

/// DDSURFACEDESC of a primary (`caps` DDSCAPS_PRIMARYSURFACE) or an offscreen 8x8 surface.
fn surface_desc(ctx: &mut Context, caps: u32) -> u32 {
    crate::guest::write_bytes(&mut ctx.memory, DESC, &[0; 108]);
    ctx.memory.write::<u32>(DESC, 108);
    ctx.memory.write::<u32>(DESC + 104, caps);
    if caps & 0x200 != 0 {
        ctx.memory.write::<u32>(DESC + 4, 0x1); // DDSD_CAPS
    } else {
        ctx.memory.write::<[u32; 3]>(DESC + 4, [0x7, 8, 8]); // and HEIGHT | WIDTH
    }
    DESC
}

/// A DirectDraw object with a primary's gamma control: (object, control).
fn ddraw_gamma(ctx: &mut Context) -> (u32, u32) {
    unsafe {
        ddraw::IDirectDraw::VTABLE = 0x8100;
        ddraw::IDirectDrawSurface::VTABLE = 0x8110;
        ddraw::IDirectDrawGammaControl::VTABLE = 0x8124;
    }
    assert_eq!(ddraw::DirectDrawCreate(ctx, 0, OUT, 0) as u32, OK);
    let dd = ctx.memory.read::<u32>(OUT);
    assert_eq!(
        ddraw::IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, EXCLUSIVE) as u32,
        OK
    );
    let desc = surface_desc(ctx, 0x200);
    assert_eq!(
        ddraw::IDirectDraw::CreateSurface(ctx, dd, desc, OUT, 0) as u32,
        OK
    );
    let primary = ctx.memory.read::<u32>(OUT);
    let iid = gamma_iid(ctx);
    assert_eq!(
        ddraw::IDirectDrawSurface::QueryInterface(ctx, primary, iid, OUT) as u32,
        OK
    );
    (dd, ctx.memory.read::<u32>(OUT))
}

/// DirectDraw's: "Sets the red, green, and blue gamma ramps for the primary surface"
/// (https://learn.microsoft.com/en-us/windows/win32/api/ddraw/nf-ddraw-idirectdrawgammacontrol-setgammaramp),
/// DDERR_INVALIDPARAMS among its errors; in force in exclusive mode, as Direct3D's.
#[test]
fn a_directdraw_ramp_is_in_force_while_exclusive() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_directdraw_ramp_is_in_force_while_exclusive"
        ),
        || {
            use ddraw::{IDirectDraw, IDirectDrawGammaControl as Gamma};
            const INVALIDPARAMS: u32 = 0x8007_0057;
            let mut ctx = setup();
            let ctx = &mut ctx;
            crate::user32::create_host_window("t", 640, 480);
            let hdc = screen_dc(ctx);
            let (dd, gamma) = ddraw_gamma(ctx);
            assert_eq!(Gamma::GetGammaRamp(ctx, gamma, 0, BACK) as u32, OK);
            assert!(is_identity(&back(ctx)), "the default");

            put(ctx, &dim(100));
            assert_eq!(Gamma::SetGammaRamp(ctx, gamma, 0, RAMP) as u32, OK);
            assert_eq!(Gamma::GetGammaRamp(ctx, gamma, 0, BACK) as u32, OK);
            assert_eq!(back(ctx), dim(100));
            assert_eq!(on_screen(ctx, hdc), dim(100));

            for bad in [0, 0x100_0000 - 1000] {
                assert_eq!(
                    Gamma::SetGammaRamp(ctx, gamma, 0, bad) as u32,
                    INVALIDPARAMS
                );
                assert_eq!(
                    Gamma::GetGammaRamp(ctx, gamma, 0, bad) as u32,
                    INVALIDPARAMS
                );
            }
            // Another surface isn't the screen.
            let desc = surface_desc(ctx, 0x40); // DDSCAPS_OFFSCREENPLAIN
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, desc, OUT, 0) as u32, OK);
            let offscreen = ctx.memory.read::<u32>(OUT);
            put(ctx, &dim(3));
            assert_eq!(Gamma::SetGammaRamp(ctx, offscreen, 0, RAMP) as u32, OK);
            assert_eq!(on_screen(ctx, hdc), dim(100));

            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, NORMAL) as u32,
                OK
            );
            assert!(is_identity(&on_screen(ctx, hdc)), "set aside");
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, EXCLUSIVE) as u32,
                OK
            );
            assert_eq!(on_screen(ctx, hdc), dim(100), "exclusive again");
        },
    );
}

/// The d3d6 module's DirectDraw, the same.
#[test]
fn a_d3d6_directdraw_ramp_is_in_force_while_exclusive() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_d3d6_directdraw_ramp_is_in_force_while_exclusive"
        ),
        || {
            use d3d6::{IDirectDraw, IDirectDrawGammaControl as Gamma};
            let mut ctx = setup();
            let ctx = &mut ctx;
            crate::user32::create_host_window("t", 640, 480);
            let hdc = screen_dc(ctx);
            assert_eq!(d3d6::DirectDrawCreate(ctx, 0, OUT, 0), OK);
            let dd = ctx.memory.read::<u32>(OUT);
            let gamma = Gamma::new(ctx);
            Gamma::GetGammaRamp(ctx, gamma, 0, BACK);
            assert!(is_identity(&back(ctx)), "the default");
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, EXCLUSIVE),
                OK
            );
            put(ctx, &dim(100));
            assert_eq!(Gamma::SetGammaRamp(ctx, gamma, 0, RAMP), OK);
            assert_eq!(Gamma::GetGammaRamp(ctx, gamma, 0, BACK), OK);
            assert_eq!(back(ctx), dim(100));
            assert_eq!(on_screen(ctx, hdc), dim(100));
            for bad in [0, 0x100_0000 - 1000] {
                assert_eq!(Gamma::SetGammaRamp(ctx, gamma, 0, bad), 0x8007_0057);
                assert_eq!(Gamma::GetGammaRamp(ctx, gamma, 0, bad), 0x8007_0057);
            }
            assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, NORMAL), OK);
            assert!(is_identity(&on_screen(ctx, hdc)), "set aside");
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, EXCLUSIVE),
                OK
            );
            assert_eq!(on_screen(ctx, hdc), dim(100), "exclusive again");
        },
    );
}

/// The shown pixels, on SDL's dummy display: a ramp changes them, at once and in the frames
/// after it; the identity shows a frame as it was drawn; what the program drew never changes
/// ("the contents of the surface are unaffected": the gamma controls page).
#[test]
fn a_ramp_changes_what_is_shown_and_the_identity_does_not() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_ramp_changes_what_is_shown_and_the_identity_does_not"
        ),
        || {
            // A window this time, on SDL's dummy driver.
            let mut ctx = setup_with(|| unsafe {
                envvar::set_var("THESEUS_HEADLESS", "");
                std::env::set_var("SDL_RENDER_DRIVER", "software");
            });
            let ctx = &mut ctx;
            crate::user32::create_host_window("t", 2, 2);
            let hdc = screen_dc(ctx);
            // Rows bottom up, as shown top down: the second line first.
            let (top, bottom) = (
                [0, 0, 0, 255, 255, 255, 255, 255],
                [10, 20, 30, 255, 200, 100, 50, 255],
            );
            let frame = [bottom, top].concat();
            let drawn = [top, bottom].concat();
            let shown = || {
                let (_, _, px) = host::host().shown_pixels().expect("a window with a frame");
                px
            };
            crate::user32::present_rgba_bottom_up(ctx, &frame, 2, 2);
            assert_eq!(shown(), drawn, "no ramp");

            // Half as bright: level i shows as i * 128 >> 8.
            let half: Vec<u8> = drawn
                .chunks(4)
                .flat_map(|p| [p[0] / 2, p[1] / 2, p[2] / 2, 255])
                .collect();
            put(ctx, &dim(128));
            assert!(SetDeviceGammaRamp(ctx, hdc, RAMP));
            assert_eq!(shown(), half, "GDI's ramp, on the frame already shown");
            crate::user32::present_rgba_bottom_up(ctx, &frame, 2, 2);
            assert_eq!(shown(), half, "and on the next");

            put(ctx, &grey(|i| i * 257));
            assert!(SetDeviceGammaRamp(ctx, hdc, RAMP));
            assert_eq!(shown(), drawn, "the identity");

            // A full-screen DirectDraw program (its window the size of the screen now) fading out,
            // then leaving full screen.
            let (dd, gamma) = ddraw_gamma(ctx);
            crate::user32::present_rgba_bottom_up(ctx, &frame, 2, 2);
            put(ctx, &[0; 768]);
            assert_eq!(
                ddraw::IDirectDrawGammaControl::SetGammaRamp(ctx, gamma, 0, RAMP) as u32,
                OK
            );
            assert!(shown().chunks(4).all(|p| p == [0, 0, 0, 255]), "black");
            assert_eq!(
                ddraw::IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, NORMAL) as u32,
                OK
            );
            assert!(shown().chunks(4).any(|p| p != [0, 0, 0, 255]), "set aside");
        },
    );
}
