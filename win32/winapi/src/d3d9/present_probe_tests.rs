//! A scripted wait for a pixel (THESEUS_INPUT until:) on the WebGPU backend, the browser's
//! Direct3D 9 path where an adapter exists (issue 2204): the device's Present reads the wanted
//! pixel of the frame it shows. Natively, on the native WebGPU player (EGL surfaceless; skipped
//! without one), and with no host window, so the window's copy of the frame (user32 window.rs
//! probe_pixel) doesn't feed the wait: only the present does.
//!
//! The frame is drawn with Clear rectangles (MS docs IDirect3DDevice9::Clear: D3DRECTs in the
//! render target's pixels from its top left; the color a D3DCOLOR, 0xAARRGGBB); `until:` takes
//! the window's pixel from its top left and 0xRRGGBB.

use super::*;
use crate::test_util::{context, in_own_process};
use crate::user32::script;

const A: u32 = 0x2000;
const OUT: u32 = 0x5000;
const RECT: u32 = 0x5100;

fn setup() -> Context {
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    unsafe {
        IDirect3D9::VTABLE = 0x7200;
        IDirect3DDevice9::VTABLE = 0x7204;
        IDirect3DSurface9::VTABLE = 0x7208;
        IDirect3DSwapChain9::VTABLE = 0x720c;
        let ret = crate::test_util::RET;
        IDirect3DVertexDeclaration9::VTABLE = ret;
        IDirect3DStateBlock9::VTABLE = ret;
    }
    ctx
}

/// A 16x16 windowed X8R8G8B8 device on a window that isn't the host's.
fn device(ctx: &mut Context) -> u32 {
    let d3d = Direct3DCreate9(ctx, 32);
    let mut pp = [0u32; 14];
    (pp[0], pp[1], pp[2], pp[3], pp[6], pp[8]) = (16, 16, D3DFMT_X8R8G8B8, 1, 1, 1);
    ctx.memory.write(A, pp);
    assert_eq!(
        IDirect3D9::CreateDevice(ctx, d3d, 0, 1, 0x1001c, 0x40, A, OUT),
        S_OK
    );
    ctx.memory.read::<u32>(OUT)
}

/// Clear `rect` (x1, y1, x2, y2; None: the whole target) to `argb`.
fn clear(ctx: &mut Context, dev: u32, rect: Option<[i32; 4]>, argb: u32) {
    let (n, at) = match rect {
        Some(r) => {
            ctx.memory.write(RECT, r);
            (1, RECT)
        }
        None => (0, 0),
    };
    assert_eq!(
        IDirect3DDevice9::Clear(ctx, dev, n, at, 1, argb, 1.0, 0),
        S_OK
    );
}

/// Wait for `step`: one present later, whether it's still waiting.
fn waits_after_present(ctx: &mut Context, dev: u32, step: &str) -> bool {
    script::push(step);
    script::due_events();
    assert!(script::pixel_wanted().is_some(), "{step}: not waiting");
    assert_eq!(IDirect3DDevice9::Present(ctx, dev, 0, 0, 0, 0), S_OK);
    script::due_events();
    let waiting = script::pixel_wanted().is_some();
    if waiting {
        // Nothing else in this test's script: drop the step by ending it.
        script::pixel_seen(
            step.rsplit(',')
                .next()
                .and_then(|c| u32::from_str_radix(c, 16).ok())
                .unwrap(),
        );
        script::due_events();
        assert!(script::pixel_wanted().is_none());
    }
    waiting
}

#[test]
fn webgpu_present_ends_until() {
    in_own_process(
        concat!(module_path!(), "::webgpu_present_ends_until"),
        || {
            // SAFETY: this test's own process, before anything reads the environment.
            unsafe { envvar::set_var("THESEUS_D3D9_BACKEND", "webgpu") };
            if let Err(e) = crate::opengl32::egl::create() {
                eprintln!("no EGL context, skipped: {e}");
                return;
            }
            let mut ctx = setup();
            assert!(super::backend::webgpu());
            let ctx = &mut ctx;
            let dev = device(ctx);
            // Blue; the top half red; the pixel (5, 1) green; (12, 3) gray 0x405060.
            clear(ctx, dev, None, 0xff00_00ff);
            clear(ctx, dev, Some([0, 0, 16, 8]), 0xffff_0000);
            clear(ctx, dev, Some([5, 1, 6, 2]), 0xff00_ff00);
            clear(ctx, dev, Some([12, 3, 13, 4]), 0xff40_5060);
            assert!(
                !waits_after_present(ctx, dev, "until:5,1,00ff00"),
                "(5, 1) green"
            );
            assert!(
                !waits_after_present(ctx, dev, "until:0,0,ff0000"),
                "top left red"
            );
            assert!(
                !waits_after_present(ctx, dev, "until:12,3,405060"),
                "(12, 3) gray"
            );
            assert!(
                !waits_after_present(ctx, dev, "until:15,15,0000ff"),
                "bottom right blue"
            );
            assert!(
                !waits_after_present(ctx, dev, "until:3,8,0000ff"),
                "row 8 blue"
            );
            assert!(
                waits_after_present(ctx, dev, "until:3,8,ff0000"),
                "row 8 isn't red"
            );
            assert!(
                waits_after_present(ctx, dev, "until:6,1,00ff00"),
                "(6, 1) isn't green"
            );
            assert!(
                waits_after_present(ctx, dev, "until:16,0,ff0000"),
                "outside the frame"
            );
        },
    );
}
