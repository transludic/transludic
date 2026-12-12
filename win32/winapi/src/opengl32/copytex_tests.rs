//! glCopyTexImage2D and glCopyTexSubImage2D on the GL 1.x front (issue 0875) on a real GLES 3
//! context (EGL surfaceless; skipped without one). Expected values come from the GL 1.1
//! specification (3.8.2, cited at each check) and piglit's tests of the same commands
//! (tests/spec/gl-1.1: copyteximage, copytexsubimage), never from this implementation's output.
//! Each test runs in a process of its own.

use super::front::{GL, Gl};
use super::render::Renderer;
use super::*;

const SCRATCH: u32 = 0x4000;
const GL_NO_ERROR: u32 = 0;
const GL_INVALID_ENUM: u32 = 0x0500;
const GL_INVALID_VALUE: u32 = 0x0501;
const GL_INVALID_OPERATION: u32 = 0x0502;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_QUADS: u32 = 7;
const GL_COMPILE: u32 = 0x1300;
const GL_TEXTURE_1D: u32 = 0x0de0;
const GL_TEXTURE_2D: u32 = 0x0de1;
const GL_RGBA: u32 = 0x1908;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_NEAREST: i32 = 0x2600;
const GL_TEXTURE_WIDTH: u32 = 0x1000;
const GL_TEXTURE_HEIGHT: u32 = 0x1001;

/// The test's GL front on a 64x64 framebuffer, or None without EGL.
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

fn clear(ctx: &mut Context, c: [f32; 4]) {
    glClearColor(ctx, c[0], c[1], c[2], c[3]);
    glClear(ctx, GL_COLOR_BUFFER_BIT);
}

/// Texture 1 bound, with nearest filtering.
fn bind(ctx: &mut Context) {
    glBindTexture(ctx, GL_TEXTURE_2D, 1);
    glTexParameteri(ctx, GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    glTexParameteri(ctx, GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
}

/// The texel at texture coordinates (0.5, 0.5) of texture 1: a full-viewport quad in white
/// (GL_MODULATE, the initial environment: the texel itself), after clearing to black, read at
/// the center.
fn texel(ctx: &mut Context) -> [u8; 4] {
    glEnable(ctx, GL_TEXTURE_2D);
    clear(ctx, [0., 0., 0., 0.]);
    glColor4f(ctx, 1., 1., 1., 1.);
    glBegin(ctx, GL_QUADS);
    for (x, y) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
        glTexCoord2f(ctx, 0.5, 0.5);
        glVertex2f(ctx, x, y);
    }
    glEnd(ctx);
    let mut px = [0u8; 4];
    GL.with_borrow_mut(|g| {
        let g = g.as_mut().unwrap();
        g.flush();
        g.r.read_rect(32, 32, 1, 1, &mut px)
    });
    glDisable(ctx, GL_TEXTURE_2D);
    px
}

fn level_size(ctx: &mut Context) -> (i32, i32) {
    glGetTexLevelParameteriv(ctx, GL_TEXTURE_2D, 0, GL_TEXTURE_WIDTH, SCRATCH);
    let w = ctx.memory.read::<i32>(SCRATCH);
    glGetTexLevelParameteriv(ctx, GL_TEXTURE_2D, 0, GL_TEXTURE_HEIGHT, SCRATCH);
    (w, ctx.memory.read::<i32>(SCRATCH))
}

/// 3.8.2: glCopyTexImage2D defines the image from the framebuffer's rectangle, as
/// glTexImage2D with the rectangle's pixels would (the level is width x height);
/// glCopyTexSubImage2D replaces a subregion with it. A display list runs the copy when called,
/// from the framebuffer as it is then (5.4: the command is compiled, not its result).
#[test]
fn copies_from_the_framebuffer() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::copies_from_the_framebuffer"),
        || {
            let Some(mut ctx) = setup() else {
                return;
            };
            let ctx = &mut ctx;
            bind(ctx);
            clear(ctx, [1., 0., 0., 1.]);
            glCopyTexImage2D(ctx, GL_TEXTURE_2D, 0, GL_RGBA, 8, 8, 4, 4, 0);
            assert_eq!(glGetError(ctx), GL_NO_ERROR);
            assert_eq!(level_size(ctx), (4, 4));
            assert_eq!(texel(ctx), [255, 0, 0, 255]);

            clear(ctx, [0., 1., 0., 1.]);
            glCopyTexSubImage2D(ctx, GL_TEXTURE_2D, 0, 0, 0, 8, 8, 4, 4);
            assert_eq!(glGetError(ctx), GL_NO_ERROR);
            assert_eq!(texel(ctx), [0, 255, 0, 255]);

            glNewList(ctx, 1, GL_COMPILE);
            glCopyTexSubImage2D(ctx, GL_TEXTURE_2D, 0, 0, 0, 8, 8, 4, 4);
            glEndList(ctx);
            clear(ctx, [0., 0., 1., 1.]);
            glCallList(ctx, 1);
            assert_eq!(glGetError(ctx), GL_NO_ERROR);
            assert_eq!(texel(ctx), [0, 0, 255, 255]);
        },
    );
}

/// 3.8.2 (and 3.8.1's rules for the image they define): a target other than GL_TEXTURE_2D is
/// GL_INVALID_ENUM; a negative size, a border other than 0 or 1, or a subregion outside the
/// image GL_INVALID_VALUE; glCopyTexSubImage2D of an image never defined GL_INVALID_OPERATION.
/// Each leaves the texture as it was.
#[test]
fn copy_errors() {
    crate::test_util::in_own_process(concat!(module_path!(), "::copy_errors"), || {
        let Some(mut ctx) = setup() else {
            return;
        };
        let ctx = &mut ctx;
        bind(ctx);
        glCopyTexSubImage2D(ctx, GL_TEXTURE_2D, 0, 0, 0, 0, 0, 1, 1);
        assert_eq!(glGetError(ctx), GL_INVALID_OPERATION);

        clear(ctx, [1., 0., 0., 1.]);
        glCopyTexImage2D(ctx, GL_TEXTURE_2D, 0, GL_RGBA, 0, 0, 4, 4, 0);
        assert_eq!(glGetError(ctx), GL_NO_ERROR);
        clear(ctx, [0., 1., 0., 1.]);
        glCopyTexImage2D(ctx, GL_TEXTURE_1D, 0, GL_RGBA, 0, 0, 4, 4, 0);
        assert_eq!(glGetError(ctx), GL_INVALID_ENUM);
        glCopyTexImage2D(ctx, GL_TEXTURE_2D, 0, GL_RGBA, 0, 0, (-1i32) as u32, 4, 0);
        assert_eq!(glGetError(ctx), GL_INVALID_VALUE);
        glCopyTexImage2D(ctx, GL_TEXTURE_2D, 0, GL_RGBA, 0, 0, 4, 4, 2);
        assert_eq!(glGetError(ctx), GL_INVALID_VALUE);
        glCopyTexSubImage2D(ctx, GL_TEXTURE_2D, 0, 2, 0, 0, 0, 4, 4);
        assert_eq!(glGetError(ctx), GL_INVALID_VALUE);
        glCopyTexSubImage2D(ctx, GL_TEXTURE_1D, 0, 0, 0, 0, 0, 1, 1);
        assert_eq!(glGetError(ctx), GL_INVALID_ENUM);
        // GL 1.1 spec 3.8.2: "internalformat may not be specified as 1, 2, 3, or 4" (piglit
        // texturing/copyteximage.c; Mesa main/teximage.c copytexture_error_check).
        for format in 1..=4 {
            glCopyTexImage2D(ctx, GL_TEXTURE_2D, 0, format, 0, 0, 4, 4, 0);
            assert_eq!(glGetError(ctx), GL_INVALID_ENUM, "internalformat {format}");
        }
        assert_eq!(level_size(ctx), (4, 4));
        assert_eq!(texel(ctx), [255, 0, 0, 255]);
    });
}
