//! What wglSwapBuffers counts when the page's canvas shows the frame (the browser's path, taken
//! natively with user32 PAGE_IN_TEST; issue 2558), on both of its paths (pixelformat.rs
//! wglSwapBuffers): opengl32's GL front (front.rs) and the compatibility front end (gl/,
//! when gl::active()). The contract (MS docs SwapBuffers: the back buffer's contents are
//! shown): a swap that showed a frame counts one frame, once (FRAMES: THESEUS_INPUT frames:N,
//! the idle detector); one with no current context or front end to show counts none (issue
//! 2557). Before 2485 opengl32's browser frames counted nothing, and before 2556 the compat
//! front end's never did. Each test runs in a process of its own (FRAMES is process-wide) and
//! compares FRAMES before and after.

use super::front::{GL, Gl};
use super::render::Renderer;
use crate::test_util::in_own_process;
use crate::user32::script::FRAMES;
use runtime::Context;
use std::sync::atomic::Ordering;

fn frames() -> u64 {
    FRAMES.load(Ordering::Relaxed)
}

/// The browser's present paths, and a context with no GL current.
fn page() -> Context {
    crate::user32::PAGE_IN_TEST.store(true, Ordering::Relaxed);
    crate::kernel32::init_state(0, 0..0);
    crate::test_util::context_with(0x10_0000)
}

/// opengl32's front on a 64x64 window, current on this thread; false without EGL.
fn current_gl() -> bool {
    let glc = match super::egl::create() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("no EGL context, skipped: {e}");
            return false;
        }
    };
    let Ok(r) = Renderer::new(glc, 64, 64) else {
        eprintln!("no renderer, skipped");
        return false;
    };
    GL.with_borrow_mut(|g| *g = Some(Gl::new(r)));
    true
}

/// opengl32's front, in the page: each swap counts its frame once.
#[test]
fn gl_front_swap_counts_once() {
    in_own_process(
        concat!(module_path!(), "::gl_front_swap_counts_once"),
        || {
            let mut ctx = page();
            if !current_gl() {
                return;
            }
            let before = frames();
            super::front::swap_buffers(&mut ctx);
            assert_eq!(frames(), before + 1, "one swap");
            super::front::swap_buffers(&mut ctx);
            assert_eq!(frames(), before + 2, "two swaps");
        },
    );
}

/// opengl32's front, in the page, with no context current: nothing was shown, and no frame
/// counts (issue 2557: it counted one). Needs no GPU.
#[test]
fn gl_front_swap_without_context_counts_nothing() {
    in_own_process(
        concat!(
            module_path!(),
            "::gl_front_swap_without_context_counts_nothing"
        ),
        || {
            let mut ctx = page();
            let before = frames();
            super::front::swap_buffers(&mut ctx);
            assert_eq!(frames(), before, "no context");
        },
    );
}

/// The compatibility front end, in the page: each swap counts its frame once (issue 2556: it
/// counted none). Its commands go to the page; natively without a player they go nowhere, so
/// this needs no GPU.
#[test]
fn compat_swap_counts_once() {
    in_own_process(concat!(module_path!(), "::compat_swap_counts_once"), || {
        let mut ctx = page();
        crate::gl::create(64, 64);
        let before = frames();
        crate::gl::exports::swap_buffers(&mut ctx);
        assert_eq!(frames(), before + 1, "one swap");
        crate::gl::exports::swap_buffers(&mut ctx);
        assert_eq!(frames(), before + 2, "two swaps");
    });
}

/// The compatibility front end, in the page, with no front end made: nothing was shown, and no
/// frame counts.
#[test]
fn compat_swap_without_front_counts_nothing() {
    in_own_process(
        concat!(module_path!(), "::compat_swap_without_front_counts_nothing"),
        || {
            let mut ctx = page();
            let before = frames();
            crate::gl::exports::swap_buffers(&mut ctx);
            assert_eq!(frames(), before, "no front end");
        },
    );
}
