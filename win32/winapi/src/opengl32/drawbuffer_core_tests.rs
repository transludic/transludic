//! The GL 1.x front's separate front buffer (issue 1339) next to the page's Present and the
//! core profile, on a real GLES 3 context (EGL surfaceless; skipped without one). Expected
//! values come from the GL specifications: each context has its own draw and read buffers
//! (GL 1.1 spec 2.1, 4.2.1, 4.3.2; a core context's framebuffer 0 starts with GL_BACK for both,
//! GL 3.3 core 4.2.1 and 4.3.1), and showing a frame changes neither (WGL SwapBuffers); never
//! from this implementation's output. Each test runs in a process of its own.

use super::front::{Gl, GL};
use super::render::Renderer;
use super::*;
use glow::HasContext;

const SCRATCH: u32 = 0x4000;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_RGBA: u32 = 0x1908;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_NONE: u32 = 0;
const GL_FRONT: u32 = 0x0404;
const GL_BACK: u32 = 0x0405;
const GL_TEXTURE_2D: u32 = 0x0de1;
const GL_FRAMEBUFFER: u32 = 0x8d40;
const GL_COLOR_ATTACHMENT0: u32 = 0x8ce0;
const WGL_CONTEXT_MAJOR_VERSION_ARB: u32 = 0x2091;
const WGL_CONTEXT_MINOR_VERSION_ARB: u32 = 0x2092;
const WGL_CONTEXT_PROFILE_MASK_ARB: u32 = 0x9126;
const WGL_CONTEXT_CORE_PROFILE_BIT_ARB: u32 = 1;

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];

/// The test's GL front on a 64x64 window, with a process heap (a memory DC allocates its
/// pixels there), or None without EGL.
fn setup() -> Option<Context> {
    crate::kernel32::init_state(0, 0..0);
    let glc = match super::egl::create() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("no EGL context, skipped: {e}");
            return None;
        }
    };
    let r = Renderer::new(glc, 64, 64).ok()?;
    GL.with_borrow_mut(|g| *g = Some(Gl::new(r)));
    let ctx = crate::test_util::context_with(0x10_0000);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x2_0000, 0xc_0000);
    Some(ctx)
}

/// A memory DC with a pixel format, a GL 1.x context and a core-profile one on it.
fn contexts(ctx: &mut Context) -> (u32, u32, u32) {
    let hdc = crate::gdi32::CreateCompatibleDC(ctx, crate::gdi32::HDC::null()).to_raw();
    assert!(wglSetPixelFormat(ctx, hdc, 1, 0));
    let gl1 = wglCreateContext(ctx, hdc);
    let attribs = 0x6000;
    for (i, v) in [
        WGL_CONTEXT_MAJOR_VERSION_ARB,
        3,
        WGL_CONTEXT_MINOR_VERSION_ARB,
        3,
        WGL_CONTEXT_PROFILE_MASK_ARB,
        WGL_CONTEXT_CORE_PROFILE_BIT_ARB,
        0,
    ]
    .into_iter()
    .enumerate()
    {
        ctx.memory.write::<u32>(attribs + 4 * i as u32, v);
    }
    let core = crate::opengl32_core::wglCreateContextAttribsARB(ctx, hdc, 0, attribs);
    assert_eq!(core, crate::opengl32_core::HGLRC_CORE);
    (hdc, gl1, core)
}

fn clear(ctx: &mut Context, c: [f32; 4]) {
    glClearColor(ctx, c[0], c[1], c[2], c[3]);
    glClear(ctx, GL_COLOR_BUFFER_BIT);
}

/// The pixel at (0, 0) of the current context's read buffer, through glReadPixels.
fn read(ctx: &mut Context) -> [u8; 4] {
    ctx.memory.write::<[u8; 4]>(SCRATCH, [1, 2, 3, 4]);
    glReadPixels(ctx, 0, 0, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, SCRATCH);
    ctx.memory.read::<[u8; 4]>(SCRATCH)
}

/// A frame is shown the way the page's Present op does it (web/webgl.ts case 48 ends with the
/// shown framebuffer bound for drawing), after the program has used GL_FRONT once: the next
/// clear still goes to the program's draw buffer, the back one (showing a frame changes no
/// context state). Before the fix it went to the front buffer, and SwapBuffers then copied
/// the stale back buffer over it: the screen froze.
#[test]
fn present_keeps_draw_buffer() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::present_keeps_draw_buffer"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            glDrawBuffer(ctx, GL_FRONT);
            clear(ctx, [1., 0., 0., 1.]);
            glDrawBuffer(ctx, GL_BACK);
            GL.with_borrow(|g| {
                let r = &g.as_ref().expect("GL front").r;
                r.present_with(|fb, _, _| unsafe {
                    r.gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(fb))
                });
            });
            clear(ctx, [0., 1., 0., 1.]);
            glReadBuffer(ctx, GL_BACK);
            assert_eq!(
                read(ctx),
                GREEN,
                "the clear after a present, in the back buffer"
            );
            glReadBuffer(ctx, GL_FRONT);
            assert_eq!(read(ctx), RED, "the front buffer, untouched by that clear");
        },
    );
}

/// The GL 1.x context reads GL_FRONT, then the core profile clears and reads its framebuffer
/// 0: it reads its own back buffer (its read buffer is GL_BACK, GL 3.3 core 4.3.1), not the
/// other context's front. Before the fix it read the front buffer (red).
#[test]
fn core_reads_its_back_buffer() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::core_reads_its_back_buffer"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            let (hdc, gl1, core) = contexts(ctx);
            assert!(wglMakeCurrent(ctx, hdc, gl1));
            glDrawBuffer(ctx, GL_FRONT);
            clear(ctx, [1., 0., 0., 1.]);
            glDrawBuffer(ctx, GL_BACK);
            glReadBuffer(ctx, GL_FRONT);
            assert_eq!(read(ctx), RED);

            assert!(wglMakeCurrent(ctx, hdc, core));
            clear(ctx, [0., 1., 0., 1.]);
            assert_eq!(
                read(ctx),
                GREEN,
                "the core profile's glReadPixels of framebuffer 0"
            );
        },
    );
}

/// The GL 1.x context sets glDrawBuffer(GL_NONE), then the core profile clears its
/// framebuffer 0: the clear writes colour (its draw buffer is GL_BACK, GL 3.3 core 4.2.1;
/// the other context's GL_NONE is that context's state, GL 1.1 spec 2.1). Before the fix
/// the shared GLES framebuffer kept draw buffer NONE and the core drew no colour.
#[test]
fn core_draws_after_gl1_draw_none() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::core_draws_after_gl1_draw_none"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            let (hdc, gl1, core) = contexts(ctx);
            assert!(wglMakeCurrent(ctx, hdc, gl1));
            clear(ctx, [1., 0., 0., 1.]);
            glDrawBuffer(ctx, GL_NONE);

            assert!(wglMakeCurrent(ctx, hdc, core));
            clear(ctx, [0., 1., 0., 1.]);
            assert_eq!(
                read(ctx),
                GREEN,
                "the core profile's clear of framebuffer 0"
            );
        },
    );
}

/// The core profile binds a framebuffer of its own, wglMakeCurrent(NULL), then the core
/// context is made current again and clears: the clear lands in its framebuffer, which is
/// still bound (the bindings are the context's state, kept across wglMakeCurrent; Wine wgl.c
/// wglMakeCurrent switches contexts, never their state). Before the fix the second
/// make-current bound the shared back framebuffer for drawing behind the core's back, and the
/// clear went there.
#[test]
fn core_keeps_its_framebuffer_across_make_current_null() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::core_keeps_its_framebuffer_across_make_current_null"
        ),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            let (hdc, _gl1, core) = contexts(ctx);
            assert!(wglMakeCurrent(ctx, hdc, core));
            use crate::opengl32_core as c;
            glGenTextures(ctx, 1, SCRATCH);
            let tex = ctx.memory.read::<u32>(SCRATCH);
            glBindTexture(ctx, GL_TEXTURE_2D, tex);
            ctx.memory.write::<[u8; 4]>(SCRATCH, RED);
            glTexImage2D(
                ctx,
                GL_TEXTURE_2D,
                0,
                GL_RGBA as i32,
                1,
                1,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                SCRATCH,
            );
            c::glGenFramebuffers(ctx, 1, SCRATCH);
            let fb = ctx.memory.read::<u32>(SCRATCH);
            c::glBindFramebuffer(ctx, GL_FRAMEBUFFER, fb);
            c::glFramebufferTexture2D(
                ctx,
                GL_FRAMEBUFFER,
                GL_COLOR_ATTACHMENT0,
                GL_TEXTURE_2D,
                tex,
                0,
            );
            assert_eq!(read(ctx), RED, "the core's framebuffer (setup)");

            assert!(wglMakeCurrent(ctx, 0, 0));
            assert!(wglMakeCurrent(ctx, hdc, core));
            clear(ctx, [0., 1., 0., 1.]);
            assert_eq!(read(ctx), GREEN, "the clear, in the core's own framebuffer");
        },
    );
}
