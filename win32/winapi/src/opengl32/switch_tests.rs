//! The GL 1.x front sharing its GLES context with the core profile (issue 0874) and following
//! a window resize that changes the draw scale (issue 0876), on a real GLES 3 context (EGL
//! surfaceless; skipped without one). Expected values come from the GL specifications (cited
//! at each check): each context has its own state, which another context's commands leave
//! alone (GL 1.1 spec 2.1 and WGL: wglMakeCurrent), and a window's resize leaves the viewport
//! and scissor box as the program set them (Mesa main/context.c _mesa_make_current sets them
//! only the first time a context is made current); never from this implementation's output.
//! Each test runs in a process of its own.

use super::front::{GL, Gl};
use super::render::Renderer;
use super::*;
use glow::HasContext;

const SCRATCH: u32 = 0x4000;
const SOURCE: u32 = 0x5000;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_QUADS: u32 = 7;
const GL_TRIANGLES: u32 = 4;
const GL_TEXTURE_2D: u32 = 0x0de1;
const GL_TEXTURE0: u32 = 0x84c0;
const GL_RGBA: u32 = 0x1908;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_FLOAT: u32 = 0x1406;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_NEAREST: i32 = 0x2600;
const GL_SCISSOR_TEST: u32 = 0x0c11;
const GL_SCISSOR_BOX: u32 = 0x0c10;
const GL_VIEWPORT: u32 = 0x0ba2;
const GL_FRAMEBUFFER: u32 = 0x8d40;
const GL_COLOR_ATTACHMENT0: u32 = 0x8ce0;
const GL_ARRAY_BUFFER: u32 = 0x8892;
const GL_STATIC_DRAW: u32 = 0x88e4;
const GL_VERTEX_SHADER: u32 = 0x8b31;
const GL_FRAGMENT_SHADER: u32 = 0x8b30;
const WGL_CONTEXT_MAJOR_VERSION_ARB: u32 = 0x2091;
const WGL_CONTEXT_MINOR_VERSION_ARB: u32 = 0x2092;
const WGL_CONTEXT_PROFILE_MASK_ARB: u32 = 0x9126;
const WGL_CONTEXT_CORE_PROFILE_BIT_ARB: u32 = 1;

pub(super) const GREEN: [u8; 4] = [0, 255, 0, 255];
pub(super) const RED: [u8; 4] = [255, 0, 0, 255];

/// The test's GL front on a 64x64 window, its guest memory and process heap (a memory DC
/// allocates its pixels there), or None without EGL.
pub(super) fn setup() -> Option<Context> {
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

/// A memory DC with a pixel format, for wglCreateContext/wglMakeCurrent.
pub(super) fn memory_dc(ctx: &mut Context) -> u32 {
    let dc = crate::gdi32::CreateCompatibleDC(ctx, crate::gdi32::HDC::null()).to_raw();
    assert!(wglSetPixelFormat(ctx, dc, 1, 0));
    dc
}

/// The 1x1 RGBA image `px` into the bound texture (from guest memory at SCRATCH).
pub(super) fn tex_image(ctx: &mut Context, px: [u8; 4]) {
    ctx.memory.write::<[u8; 4]>(SCRATCH, px);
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
}

/// GL 1.x: clear to black and draw a full-viewport quad textured with the bound texture (in
/// white under GL_MODULATE, the initial environment: the texel itself); the pixel at the
/// window's center.
pub(super) fn draw_textured(ctx: &mut Context) -> [u8; 4] {
    glClearColor(ctx, 0., 0., 0., 0.);
    glClear(ctx, GL_COLOR_BUFFER_BIT);
    glEnable(ctx, GL_TEXTURE_2D);
    glColor4f(ctx, 1., 1., 1., 1.);
    glBegin(ctx, GL_QUADS);
    for (x, y) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
        glTexCoord2f(ctx, 0.5, 0.5);
        glVertex2f(ctx, x, y);
    }
    glEnd(ctx);
    glDisable(ctx, GL_TEXTURE_2D);
    let mut px = [0u8; 4];
    GL.with_borrow_mut(|g| {
        let g = g.as_mut().unwrap();
        g.flush();
        g.r.read_rect(32, 32, 1, 1, &mut px)
    });
    px
}

/// A NUL-terminated string at `at`, and a pointer to it at `at + 0x400`.
fn source(ctx: &mut Context, at: u32, s: &str) -> u32 {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(at + i as u32, b);
    }
    ctx.memory.write::<u32>(at + 0x400, at);
    at + 0x400
}

fn core_shader(ctx: &mut Context, kind: u32, at: u32, src: &str) -> u32 {
    let strings = source(ctx, at, src);
    let s = crate::opengl32_core::glCreateShader(ctx, kind);
    crate::opengl32_core::glShaderSource(ctx, s, 1, strings, 0);
    crate::opengl32_core::glCompileShader(ctx, s);
    s
}

/// The core profile: draw a red triangle covering its framebuffer `fb` (a 1x1 texture), with
/// its own program, vertex array and buffer, texture on unit 0 and a 1x1 viewport: every GLES
/// binding the GL 1.x front's draws rely on is changed.
pub(super) fn core_draws(ctx: &mut Context) {
    use crate::opengl32_core as core;
    glGenTextures(ctx, 1, SCRATCH);
    let tex = ctx.memory.read::<u32>(SCRATCH);
    core::glActiveTexture(ctx, GL_TEXTURE0);
    glBindTexture(ctx, GL_TEXTURE_2D, tex);
    tex_image(ctx, RED);
    core::glGenFramebuffers(ctx, 1, SCRATCH);
    let fb = ctx.memory.read::<u32>(SCRATCH);
    core::glBindFramebuffer(ctx, GL_FRAMEBUFFER, fb);
    core::glFramebufferTexture2D(
        ctx,
        GL_FRAMEBUFFER,
        GL_COLOR_ATTACHMENT0,
        GL_TEXTURE_2D,
        tex,
        0,
    );
    glViewport(ctx, 0, 0, 1, 1);
    let vs = core_shader(
        ctx,
        GL_VERTEX_SHADER,
        SOURCE,
        "#version 330 core\nlayout(location = 0) in vec2 p;\n\
         void main() { gl_Position = vec4(p, 0.0, 1.0); }\n",
    );
    let fs = core_shader(
        ctx,
        GL_FRAGMENT_SHADER,
        SOURCE + 0x800,
        "#version 330 core\nout vec4 o;\nvoid main() { o = vec4(1.0, 0.0, 0.0, 1.0); }\n",
    );
    let prog = core::glCreateProgram(ctx);
    core::glAttachShader(ctx, prog, vs);
    core::glAttachShader(ctx, prog, fs);
    core::glLinkProgram(ctx, prog);
    core::glUseProgram(ctx, prog);
    core::glGenVertexArrays(ctx, 1, SCRATCH);
    let vao = ctx.memory.read::<u32>(SCRATCH);
    core::glBindVertexArray(ctx, vao);
    core::glGenBuffers(ctx, 1, SCRATCH);
    let vbo = ctx.memory.read::<u32>(SCRATCH);
    core::glBindBuffer(ctx, GL_ARRAY_BUFFER, vbo);
    for (i, v) in [-1f32, -1., 3., -1., -1., 3.].into_iter().enumerate() {
        ctx.memory.write::<f32>(SCRATCH + 4 * i as u32, v);
    }
    core::glBufferData(ctx, GL_ARRAY_BUFFER, 24, SCRATCH, GL_STATIC_DRAW);
    core::glVertexAttribPointer(ctx, 0, 2, GL_FLOAT, false, 8, 0);
    core::glEnableVertexAttribArray(ctx, 0);
    glDrawArrays(ctx, GL_TRIANGLES, 0, 3);
    // The core draw went to its framebuffer: its texture is red (sanity check of the setup).
    let mut px = [0u8; 4];
    GL.with_borrow(|g| unsafe {
        g.as_ref().unwrap().r.gl.read_pixels(
            0,
            0,
            1,
            1,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelPackData::Slice(Some(&mut px)),
        )
    });
    assert_eq!(px, RED);
}

/// GL 1.x context A draws, the core profile draws, A is made current again and draws: A's
/// draw lands in the window with A's texture and viewport (each context's state is its own,
/// GL 1.1 spec 2.1; Wine wgl.c wglMakeCurrent switches contexts, never their state). Before
/// the fix A's quad drew with the core's program and vertex array into the core's
/// framebuffer at a 1x1 viewport, and the cached texture bind was skipped.
#[test]
fn gl1_after_core() {
    crate::test_util::in_own_process(concat!(module_path!(), "::gl1_after_core"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        let hdc = memory_dc(ctx);
        let a = wglCreateContext(ctx, hdc);
        assert!(wglMakeCurrent(ctx, hdc, a));
        glBindTexture(ctx, GL_TEXTURE_2D, 1);
        glTexParameteri(ctx, GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
        glTexParameteri(ctx, GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
        tex_image(ctx, GREEN);
        assert_eq!(draw_textured(ctx), GREEN);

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
        assert!(wglMakeCurrent(ctx, hdc, core));
        core_draws(ctx);

        assert!(wglMakeCurrent(ctx, hdc, a));
        assert_eq!(draw_textured(ctx), GREEN);
        // Through wglMakeCurrent(NULL) in between: the same.
        assert!(wglMakeCurrent(ctx, hdc, core));
        core_draws(ctx);
        assert!(wglMakeCurrent(ctx, 0, 0));
        assert!(wglMakeCurrent(ctx, hdc, a));
        assert_eq!(draw_textured(ctx), GREEN);
    });
}

const GL_RASTERIZER_DISCARD: u32 = 0x8c89;
const GL_SAMPLE_ALPHA_TO_COVERAGE: u32 = 0x809e;
const GL_SAMPLE_COVERAGE: u32 = 0x80a0;

/// The core profile enables rasterizer discard (and the two sample-coverage capabilities),
/// then GL 1.x context A is made current again and draws: A's quad lands in the window, since
/// those capabilities are the core context's state, not A's (GL 1.1 spec 2.1; Mesa starts
/// RasterDiscard and the sample-coverage enables FALSE in every context). Before the
/// fix the shared GLES context kept discarding and A's clear and quad drew nothing.
#[test]
fn gl1_after_core_discard() {
    crate::test_util::in_own_process(concat!(module_path!(), "::gl1_after_core_discard"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        let hdc = memory_dc(ctx);
        let a = wglCreateContext(ctx, hdc);
        assert!(wglMakeCurrent(ctx, hdc, a));
        glBindTexture(ctx, GL_TEXTURE_2D, 1);
        glTexParameteri(ctx, GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
        glTexParameteri(ctx, GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
        tex_image(ctx, GREEN);
        assert_eq!(draw_textured(ctx), GREEN);
        // The window black again, so the quad after the switch is what makes it green.
        glClear(ctx, GL_COLOR_BUFFER_BIT);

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
        assert!(wglMakeCurrent(ctx, hdc, core));
        for cap in [
            GL_RASTERIZER_DISCARD,
            GL_SAMPLE_ALPHA_TO_COVERAGE,
            GL_SAMPLE_COVERAGE,
        ] {
            glEnable(ctx, cap);
        }

        assert!(wglMakeCurrent(ctx, hdc, a));
        let mut px = [0u8; 4];
        GL.with_borrow_mut(|g| {
            let g = g.as_mut().unwrap();
            g.flush();
            g.r.read_rect(32, 32, 1, 1, &mut px)
        });
        assert_eq!(px, [0, 0, 0, 0], "A's clear before the switch");
        assert_eq!(draw_textured(ctx), GREEN);
        // A never enabled them: the GLES context A draws through has them off too.
        GL.with_borrow(|g| unsafe {
            let gl = &g.as_ref().unwrap().r.gl;
            assert!(!gl.is_enabled(glow::RASTERIZER_DISCARD));
            assert!(!gl.is_enabled(glow::SAMPLE_ALPHA_TO_COVERAGE));
            assert!(!gl.is_enabled(glow::SAMPLE_COVERAGE));
        });
    });
}

fn gles_box(pname: u32) -> [i32; 4] {
    let mut v = [0i32; 4];
    GL.with_borrow(|g| unsafe {
        g.as_ref()
            .unwrap()
            .r
            .gl
            .get_parameter_i32_slice(pname, &mut v)
    });
    v
}

fn ints(ctx: &mut Context, pname: u32) -> [i32; 4] {
    glGetIntegerv(ctx, pname, SCRATCH);
    std::array::from_fn(|i| ctx.memory.read::<i32>(SCRATCH + 4 * i as u32))
}

/// A 64x64 window drawn at 3x (THESEUS_GL_SCALE=192x192, the page's ?res=native) resized to
/// 192x192, drawn at 1x: the viewport the program set and the scissor box it never set stay as
/// they were in its pixels (GL 1.1 spec 2.10.1 and 4.1.2: they change only when the program
/// sets them; Mesa sets them to the window's size only on the first make-current), and the
/// GLES ones follow the new scale. Before the fix they stayed 3x too large.
#[test]
fn resize_rescales_viewport_and_scissor() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::resize_rescales_viewport_and_scissor"),
        || {
            // SAFETY: this test's own process, before anything reads the environment.
            unsafe { envvar::set_var("THESEUS_GL_SCALE", "192x192") };
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            assert_eq!(GL.with_borrow(|g| g.as_ref().unwrap().r.scale()), 3);
            glViewport(ctx, 8, 8, 32, 32);
            glEnable(ctx, GL_SCISSOR_TEST);
            assert_eq!(gles_box(GL_VIEWPORT), [24, 24, 96, 96]);
            assert_eq!(gles_box(GL_SCISSOR_BOX), [0, 0, 192, 192]);

            super::front::resize(192, 192);
            assert_eq!(GL.with_borrow(|g| g.as_ref().unwrap().r.scale()), 1);
            assert_eq!(ints(ctx, GL_VIEWPORT), [8, 8, 32, 32]);
            assert_eq!(ints(ctx, GL_SCISSOR_BOX), [0, 0, 64, 64]);
            assert_eq!(gles_box(GL_VIEWPORT), [8, 8, 32, 32]);
            assert_eq!(gles_box(GL_SCISSOR_BOX), [0, 0, 64, 64]);
        },
    );
}
