//! What a Present counts when the page's canvas shows the frame (the browser's path, taken
//! natively with user32 PAGE_IN_TEST; issue 2558). The contract (MS docs
//! IDirect3DDevice9::Present: the back buffer's contents are presented): a Present that showed a
//! frame counts one frame, once (FRAMES: THESEUS_INPUT frames:N, the idle detector); one that
//! had nothing to show (no device, no back buffer) counts none (issue 2557). Before 2485 the
//! browser's frames counted nothing; before 2557 the WebGPU present counted a frame it never
//! sent. Each test runs in a process of its own (FRAMES and the backend choice are
//! process-wide) and compares FRAMES before and after.

use super::*;
use crate::test_util::{context, in_own_process};
use crate::user32::script::FRAMES;
use std::sync::atomic::Ordering;

const A: u32 = 0x2000;
const OUT: u32 = 0x5000;
/// No surface of the device's: nothing to present.
const NOT_A_SURFACE: u32 = 0x00de_ad00;

fn frames() -> u64 {
    FRAMES.load(Ordering::Relaxed)
}

/// The browser's present paths, on `backend` ("webgpu" or "gl"), before anything reads the
/// environment.
fn page(backend: &str) -> Context {
    // SAFETY: this test's own process, before anything reads the environment.
    unsafe { envvar::set_var("THESEUS_D3D9_BACKEND", backend) };
    crate::user32::PAGE_IN_TEST.store(true, Ordering::Relaxed);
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
    assert_eq!(super::backend::webgpu(), backend == "webgpu");
    ctx
}

/// A 16x16 windowed X8R8G8B8 device on a window that isn't the host's, or None without EGL
/// (the GL backend's context, and the native WebGPU player's).
fn device(ctx: &mut Context) -> Option<u32> {
    if let Err(e) = crate::opengl32::egl::create() {
        eprintln!("no EGL context, skipped: {e}");
        return None;
    }
    let d3d = Direct3DCreate9(ctx, 32);
    let mut pp = [0u32; 14];
    (pp[0], pp[1], pp[2], pp[3], pp[6], pp[8]) = (16, 16, D3DFMT_X8R8G8B8, 1, 1, 1);
    ctx.memory.write(A, pp);
    assert_eq!(
        IDirect3D9::CreateDevice(ctx, d3d, 0, 1, 0x1001c, 0x40, A, OUT),
        S_OK
    );
    Some(ctx.memory.read::<u32>(OUT))
}

/// The backend's present of `surface` as the device's Present makes it, then its show: the
/// frames that counted.
fn present_surface(ctx: &mut Context, surface: u32) -> u64 {
    let before = frames();
    let frame = {
        let mut st = lock();
        super::backend::present(ctx, &mut st, surface)
    };
    super::backend::show(ctx, frame);
    frames() - before
}

/// The WebGPU backend's show (wgpu/mod.rs): a frame the page showed counts once, nothing to
/// show counts nothing. Needs no GPU.
#[test]
fn webgpu_show_counts_a_shown_frame() {
    in_own_process(
        concat!(module_path!(), "::webgpu_show_counts_a_shown_frame"),
        || {
            let mut ctx = page("webgpu");
            let before = frames();
            super::backend::show(&mut ctx, backend::Frame::Shown);
            assert_eq!(frames(), before + 1, "a shown frame");
            super::backend::show(&mut ctx, backend::Frame::None);
            assert_eq!(frames(), before + 1, "nothing to show");
        },
    );
}

/// WebGPU, in the page: a device's Present counts its frame once.
#[test]
fn webgpu_present_counts_once() {
    in_own_process(
        concat!(module_path!(), "::webgpu_present_counts_once"),
        || {
            let mut ctx = page("webgpu");
            let Some(dev) = device(&mut ctx) else { return };
            let before = frames();
            assert_eq!(IDirect3DDevice9::Present(&mut ctx, dev, 0, 0, 0, 0), S_OK);
            assert_eq!(frames(), before + 1, "one Present");
            assert_eq!(IDirect3DDevice9::Present(&mut ctx, dev, 0, 0, 0, 0), S_OK);
            assert_eq!(frames(), before + 2, "two Presents");
        },
    );
}

/// WebGPU, in the page: with no GPU (no device made) or no back buffer to show, nothing went
/// to the page and no frame counts (issue 2557: both counted one).
#[test]
fn webgpu_present_of_nothing_counts_nothing() {
    in_own_process(
        concat!(module_path!(), "::webgpu_present_of_nothing_counts_nothing"),
        || {
            let mut ctx = page("webgpu");
            assert_eq!(present_surface(&mut ctx, 0), 0, "no GPU");
            let Some(_dev) = device(&mut ctx) else { return };
            assert_eq!(
                present_surface(&mut ctx, NOT_A_SURFACE),
                0,
                "no back buffer"
            );
            // The device's own back buffer does count: the check above isn't vacuous.
            let bb = lock().backbuffer;
            assert_eq!(present_surface(&mut ctx, bb), 1, "the back buffer");
        },
    );
}

/// GL (WebGL in the page): a device's Present counts its frame once.
#[test]
fn gl_present_counts_once() {
    in_own_process(concat!(module_path!(), "::gl_present_counts_once"), || {
        let mut ctx = page("gl");
        let Some(dev) = device(&mut ctx) else { return };
        let before = frames();
        assert_eq!(IDirect3DDevice9::Present(&mut ctx, dev, 0, 0, 0, 0), S_OK);
        assert_eq!(frames(), before + 1, "one Present");
        assert_eq!(IDirect3DDevice9::Present(&mut ctx, dev, 0, 0, 0, 0), S_OK);
        assert_eq!(frames(), before + 2, "two Presents");
    });
}

/// GL (WebGL in the page): with no context (no device made) or no back buffer to show, no
/// frame counts.
#[test]
fn gl_present_of_nothing_counts_nothing() {
    in_own_process(
        concat!(module_path!(), "::gl_present_of_nothing_counts_nothing"),
        || {
            let mut ctx = page("gl");
            assert_eq!(present_surface(&mut ctx, 0), 0, "no context");
            let Some(_dev) = device(&mut ctx) else { return };
            assert_eq!(
                present_surface(&mut ctx, NOT_A_SURFACE),
                0,
                "no back buffer"
            );
            let bb = lock().backbuffer;
            assert_eq!(present_surface(&mut ctx, bb), 1, "the back buffer");
        },
    );
}
