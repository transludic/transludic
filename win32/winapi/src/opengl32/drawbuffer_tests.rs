//! glDrawBuffer/glReadBuffer on the GL 1.x front (issue 1339): a double-buffered window has a
//! front and a back colour buffer; draws and clears go to the draw buffer, reads (glReadPixels,
//! glCopyTexImage2D) come from the read buffer, and SwapBuffers puts the back buffer on the
//! front. Expected values come from the GL 1.1 spec (4.2.1, 4.3.2, 6.1.12 and tables 6.19 and
//! 6.21), Mesa main/buffers.c (the error codes) and piglit gl-1.0/swapbuffers-behavior.c,
//! never from this implementation's output. Each drawing test runs in a process of its own,
//! on a real GLES 3 context (EGL surfaceless; skipped without one).

use super::front::{GL, Gl};
use super::render::Renderer;
use super::*;

const SCRATCH: u32 = 0x4000;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_PIXEL_MODE_BIT: u32 = 0x20;
const GL_RGBA: u32 = 0x1908;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_TEXTURE_2D: u32 = 0x0de1;
const GL_NONE: u32 = 0;
const GL_FRONT_LEFT: u32 = 0x0400;
const GL_FRONT_RIGHT: u32 = 0x0401;
const GL_BACK_LEFT: u32 = 0x0402;
const GL_BACK_RIGHT: u32 = 0x0403;
const GL_FRONT: u32 = 0x0404;
const GL_BACK: u32 = 0x0405;
const GL_LEFT: u32 = 0x0406;
const GL_RIGHT: u32 = 0x0407;
const GL_AUX0: u32 = 0x0409;
const GL_COLOR_ATTACHMENT0: u32 = 0x8ce0;
const GL_COLOR_ATTACHMENT9: u32 = 0x8ce9;
const GL_DRAW_BUFFER: u32 = 0x0c01;
const GL_READ_BUFFER: u32 = 0x0c02;
const GL_INVALID_ENUM: u32 = 0x0500;
const GL_INVALID_OPERATION: u32 = 0x0502;
const GL_COMPILE: u32 = 0x1300;

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

/// The test's GL front on a 64x64 window, or None without EGL.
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
    Some(crate::test_util::context_with(0x10_0000))
}

/// The pixel at (x, y) of the read buffer, through glReadPixels.
fn read(ctx: &mut Context, x: i32, y: i32) -> [u8; 4] {
    ctx.memory.write::<[u8; 4]>(SCRATCH, [1, 2, 3, 4]);
    glReadPixels(ctx, x, y, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, SCRATCH);
    ctx.memory.read::<[u8; 4]>(SCRATCH)
}

fn clear_to(ctx: &mut Context, c: [u8; 4]) {
    let f = |v: u8| f32::from(v) / 255.;
    glClearColor(ctx, f(c[0]), f(c[1]), f(c[2]), f(c[3]));
    glClear(ctx, GL_COLOR_BUFFER_BIT);
}

fn get(ctx: &mut Context, pname: u32) -> i32 {
    ctx.memory.write::<i32>(SCRATCH + 0x100, -1);
    glGetIntegerv(ctx, pname, SCRATCH + 0x100);
    ctx.memory.read::<i32>(SCRATCH + 0x100)
}

/// Mesa main/buffers.c draw_buffer/read_buffer on a double-buffered, non-stereo window
/// (supported_buffer_bitmask: FRONT_LEFT and BACK_LEFT): an enum that names no colour buffer
/// is GL_INVALID_ENUM; one naming only buffers the window lacks (the right ones, the aux
/// buffers, a colour attachment) GL_INVALID_OPERATION; neither changes the state. Both start
/// as GL_BACK (GL 1.1 table 6.19/6.21: BACK for a double-buffered window).
#[test]
fn enums_and_errors() {
    crate::test_util::in_own_process(concat!(module_path!(), "::enums_and_errors"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        assert_eq!(get(ctx, GL_DRAW_BUFFER), GL_BACK as i32);
        assert_eq!(get(ctx, GL_READ_BUFFER), GL_BACK as i32);
        for (b, e) in [
            (0x1234, GL_INVALID_ENUM),
            (GL_FRONT_RIGHT, GL_INVALID_OPERATION),
            (GL_BACK_RIGHT, GL_INVALID_OPERATION),
            (GL_RIGHT, GL_INVALID_OPERATION),
            (GL_AUX0, GL_INVALID_OPERATION),
            (GL_COLOR_ATTACHMENT0, GL_INVALID_OPERATION),
            (GL_COLOR_ATTACHMENT9, GL_INVALID_OPERATION),
        ] {
            glDrawBuffer(ctx, b);
            assert_eq!(glGetError(ctx), e, "glDrawBuffer({b:#x})");
            glReadBuffer(ctx, b);
            assert_eq!(glGetError(ctx), e, "glReadBuffer({b:#x})");
        }
        assert_eq!(get(ctx, GL_DRAW_BUFFER), GL_BACK as i32);
        assert_eq!(get(ctx, GL_READ_BUFFER), GL_BACK as i32);
        // Valid ones are kept as given (glGet returns the enum, not the buffer it picks).
        for b in [
            GL_NONE,
            GL_FRONT_LEFT,
            GL_BACK_LEFT,
            GL_LEFT,
            GL_FRONT,
            GL_BACK,
        ] {
            glDrawBuffer(ctx, b);
            glReadBuffer(ctx, b);
            assert_eq!(glGetError(ctx), 0, "{b:#x}");
            assert_eq!(get(ctx, GL_DRAW_BUFFER), b as i32);
            assert_eq!(get(ctx, GL_READ_BUFFER), b as i32);
        }
    });
}

/// piglit gl-1.0/swapbuffers-behavior: the back cleared green and the front red, SwapBuffers
/// puts green on the front (and, as a copy, leaves the back green); after the front is
/// cleared blue the back still reads green. Before the fix both buffers were one, and the
/// front read red after the swap.
#[test]
fn front_and_back_are_separate() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::front_and_back_are_separate"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            glDrawBuffer(ctx, GL_BACK);
            clear_to(ctx, GREEN);
            glDrawBuffer(ctx, GL_FRONT);
            clear_to(ctx, RED);
            glFlush(ctx);
            glDrawBuffer(ctx, GL_BACK);
            glReadBuffer(ctx, GL_FRONT);
            assert_eq!(read(ctx, 10, 10), RED);
            glReadBuffer(ctx, GL_BACK);
            assert_eq!(read(ctx, 10, 10), GREEN);
            super::front::swap_buffers(ctx);
            glReadBuffer(ctx, GL_FRONT);
            assert_eq!(read(ctx, 0, 0), GREEN);
            assert_eq!(read(ctx, 63, 63), GREEN);
            glReadBuffer(ctx, GL_BACK);
            assert_eq!(read(ctx, 32, 32), GREEN);
            glDrawBuffer(ctx, GL_FRONT);
            clear_to(ctx, BLUE);
            glReadBuffer(ctx, GL_FRONT);
            assert_eq!(read(ctx, 32, 32), BLUE);
            glReadBuffer(ctx, GL_BACK);
            assert_eq!(read(ctx, 32, 32), GREEN);
            assert_eq!(glGetError(ctx), 0);
        },
    );
}

/// GL_NONE as the draw buffer: colour writes go nowhere (GL 1.1 4.2.1); as the read buffer,
/// glReadPixels of a colour format is GL_INVALID_OPERATION and writes nothing (Mesa
/// main/readpix.c "no readbuffer"), and so is glCopyTexImage2D (main/teximage.c
/// copytexture_error_check "missing readbuffer").
#[test]
fn none() {
    crate::test_util::in_own_process(concat!(module_path!(), "::none"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        clear_to(ctx, GREEN);
        glDrawBuffer(ctx, GL_NONE);
        clear_to(ctx, RED);
        glDrawBuffer(ctx, GL_BACK);
        assert_eq!(read(ctx, 5, 5), GREEN);
        glReadBuffer(ctx, GL_NONE);
        assert_eq!(read(ctx, 5, 5), [1, 2, 3, 4]);
        assert_eq!(glGetError(ctx), GL_INVALID_OPERATION);
        glCopyTexImage2D(ctx, GL_TEXTURE_2D, 0, GL_RGBA, 0, 0, 4, 4, 0);
        assert_eq!(glGetError(ctx), GL_INVALID_OPERATION);
    });
}

/// GL 1.1 table 6.19/6.21 and 6.1.12: glPushAttrib(GL_COLOR_BUFFER_BIT) saves the draw buffer,
/// GL_PIXEL_MODE_BIT the read buffer. GL 1.1 5.4: both are compiled into display lists.
#[test]
fn attrib_stack_and_lists() {
    crate::test_util::in_own_process(concat!(module_path!(), "::attrib_stack_and_lists"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        glPushAttrib(ctx, GL_COLOR_BUFFER_BIT | GL_PIXEL_MODE_BIT);
        glDrawBuffer(ctx, GL_FRONT);
        glReadBuffer(ctx, GL_FRONT);
        glPopAttrib(ctx);
        assert_eq!(get(ctx, GL_DRAW_BUFFER), GL_BACK as i32);
        assert_eq!(get(ctx, GL_READ_BUFFER), GL_BACK as i32);
        glPushAttrib(ctx, GL_PIXEL_MODE_BIT);
        glDrawBuffer(ctx, GL_FRONT);
        glPopAttrib(ctx);
        assert_eq!(get(ctx, GL_DRAW_BUFFER), GL_FRONT as i32);
        glDrawBuffer(ctx, GL_BACK);
        glNewList(ctx, 1, GL_COMPILE);
        glDrawBuffer(ctx, GL_FRONT);
        glEndList(ctx);
        assert_eq!(get(ctx, GL_DRAW_BUFFER), GL_BACK as i32);
        glCallList(ctx, 1);
        assert_eq!(get(ctx, GL_DRAW_BUFFER), GL_FRONT as i32);
        // The restored draw buffer is the one drawn into.
        glDrawBuffer(ctx, GL_BACK);
        clear_to(ctx, GREEN);
        glPushAttrib(ctx, GL_COLOR_BUFFER_BIT);
        glDrawBuffer(ctx, GL_FRONT);
        glPopAttrib(ctx);
        clear_to(ctx, BLUE);
        glReadBuffer(ctx, GL_BACK);
        assert_eq!(read(ctx, 1, 1), BLUE);
        assert_eq!(glGetError(ctx), 0);
    });
}
