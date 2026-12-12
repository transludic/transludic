//! The core profile made current again after the GL 1.x front drew on the GLES context they
//! share (issue 1327, the reverse of switch_tests.rs's issue 0874), on a real GLES 3 context
//! (EGL surfaceless; skipped without one). Expected values come from the GL specifications:
//! each context has its own state, which another context's commands leave alone (GL 3.3 core
//! 2.1, GL 1.1 spec 2.1; Wine wgl.c wglMakeCurrent switches contexts, never their state; Mesa
//! main/context.c _mesa_make_current binds the new context's whole state), so after the switch
//! the core's values are the ones it set; never from this implementation's output. Each test
//! runs in a process of its own.

use super::front::GL;
use super::switch_tests::{GREEN, RED, core_draws, draw_textured, memory_dc, setup, tex_image};
use super::*;
use glow::HasContext;

const SCRATCH: u32 = 0x4000;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_TRIANGLES: u32 = 4;
const GL_TEXTURE_2D: u32 = 0x0de1;
const GL_RGBA: u32 = 0x1908;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_NEAREST: i32 = 0x2600;
const WGL_CONTEXT_MAJOR_VERSION_ARB: u32 = 0x2091;
const WGL_CONTEXT_MINOR_VERSION_ARB: u32 = 0x2092;
const WGL_CONTEXT_PROFILE_MASK_ARB: u32 = 0x9126;
const WGL_CONTEXT_CORE_PROFILE_BIT_ARB: u32 = 1;

const BLUE: [u8; 4] = [0, 0, 255, 255];
const GL_FRONT: u32 = 0x0404;
const GL_BACK: u32 = 0x0405;
const GL_CW: u32 = 0x0900;
const GL_LESS: u32 = 0x0201;
const GL_GREATER: u32 = 0x0204;
const GL_REPLACE: u32 = 0x1e01;
const GL_INCR: u32 = 0x1e02;
const GL_DECR: u32 = 0x1e03;
const GL_ONE: u32 = 1;
const GL_ZERO: u32 = 0;
const GL_SRC_ALPHA: u32 = 0x0302;
const GL_ONE_MINUS_SRC_ALPHA: u32 = 0x0303;
const GL_FUNC_SUBTRACT: u32 = 0x800a;
const GL_FUNC_REVERSE_SUBTRACT: u32 = 0x800b;
const GL_CULL_FACE: u32 = 0x0b44;
const GL_TEXTURE0: u32 = 0x84c0;
const GL_ACTIVE_TEXTURE: u32 = 0x84e0;
const GL_TEXTURE_BINDING_2D: u32 = 0x8069;
const GL_SAMPLER_BINDING: u32 = 0x8919;
const GL_UNPACK_ALIGNMENT: u32 = 0x0cf5;
const GL_ALIASED_LINE_WIDTH_RANGE: u32 = 0x846e;

/// A GL 3.3 core-profile context (opengl32_core's one handle).
fn core_context(ctx: &mut Context, hdc: u32) -> u32 {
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
    core
}

/// GL 1.x context A made current, with a green texture drawn into the window.
fn gl1_context(ctx: &mut Context, hdc: u32) -> u32 {
    let a = wglCreateContext(ctx, hdc);
    assert!(wglMakeCurrent(ctx, hdc, a));
    glBindTexture(ctx, GL_TEXTURE_2D, 1);
    glTexParameteri(ctx, GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    glTexParameteri(ctx, GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    tex_image(ctx, GREEN);
    assert_eq!(draw_textured(ctx), GREEN);
    a
}

/// The core profile's glReadPixels of its read framebuffer's pixel (0, 0).
fn core_pixel(ctx: &mut Context) -> [u8; 4] {
    glReadPixels(ctx, 0, 0, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, SCRATCH);
    ctx.memory.read::<[u8; 4]>(SCRATCH)
}

/// The GLES texture and sampler bound on unit 0 (the active unit is put back as it was).
fn unit0_bindings() -> (i32, i32) {
    gles(|gl| unsafe {
        let active = gl.get_parameter_i32(GL_ACTIVE_TEXTURE) as u32;
        gl.active_texture(GL_TEXTURE0);
        let b = (
            gl.get_parameter_i32(GL_TEXTURE_BINDING_2D),
            gl.get_parameter_i32(GL_SAMPLER_BINDING),
        );
        gl.active_texture(active);
        b
    })
}

/// Run `f` on the shared GLES context.
fn gles<R>(f: impl FnOnce(&glow::Context) -> R) -> R {
    GL.with_borrow(|g| f(&g.as_ref().unwrap().r.gl))
}

/// The core profile draws into its framebuffer and sets a blue clear colour; GL 1.x context A
/// is made current and draws (its own program, vertex array, window framebuffer, unit-0
/// texture and black clear colour); the core is made current again, clears and draws without
/// binding anything: both land in the core's framebuffer, with its clear colour, program and
/// vertex array. Before the fix the core's cached bindings said its framebuffer, program and
/// vertex array were still bound, so the clear went to the window in black and the draw used
/// A's program and vertex array.
#[test]
fn core_after_gl1() {
    crate::test_util::in_own_process(concat!(module_path!(), "::core_after_gl1"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        let hdc = memory_dc(ctx);
        let a = gl1_context(ctx, hdc);
        let core = core_context(ctx, hdc);
        assert!(wglMakeCurrent(ctx, hdc, core));
        core_draws(ctx);
        glClearColor(ctx, 0., 0., 1., 1.);

        assert!(wglMakeCurrent(ctx, hdc, a));
        assert_eq!(draw_textured(ctx), GREEN);

        assert!(wglMakeCurrent(ctx, hdc, core));
        glClear(ctx, GL_COLOR_BUFFER_BIT);
        assert_eq!(
            core_pixel(ctx),
            BLUE,
            "the core's clear, in its framebuffer"
        );
        glDrawArrays(ctx, GL_TRIANGLES, 0, 3);
        assert_eq!(core_pixel(ctx), RED, "the core's draw, with its program");
        // A's window is as A left it.
        assert!(wglMakeCurrent(ctx, hdc, a));
        let mut px = [0u8; 4];
        GL.with_borrow_mut(|g| {
            let g = g.as_mut().unwrap();
            g.flush();
            g.r.read_rect(32, 32, 1, 1, &mut px)
        });
        assert_eq!(px, GREEN);
    });
}

/// The core profile sets state GL 1.x context A also has, each to a value other than A's:
/// colour and depth masks, a capability, per-face stencil functions, operations and write
/// masks, depth function and range, cull and front faces, polygon offset, line width, blend
/// functions, equations and colour, clear colour, depth and stencil, and a sampler on unit 0.
/// A is made current and draws, which sets A's own values on the shared GLES context; the core
/// is made current again: the GLES context has the core's values back, and its clear writes
/// green under its colour mask, leaving red. Before the fix they were A's.
#[test]
fn core_after_gl1_state() {
    crate::test_util::in_own_process(concat!(module_path!(), "::core_after_gl1_state"), || {
        use crate::opengl32_core as core_gl;
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        let hdc = memory_dc(ctx);
        let a = gl1_context(ctx, hdc);
        let core = core_context(ctx, hdc);
        assert!(wglMakeCurrent(ctx, hdc, core));
        core_draws(ctx);
        glColorMask(ctx, 0, 1, 1, 1);
        glClearColor(ctx, 0., 1., 0., 1.);
        glEnable(ctx, GL_CULL_FACE);
        core_gl::glStencilFuncSeparate(ctx, GL_FRONT, GL_LESS, 3, 0xf);
        core_gl::glStencilFuncSeparate(ctx, GL_BACK, GL_GREATER, 4, 0x7);
        core_gl::glStencilOpSeparate(ctx, GL_FRONT, GL_INCR, GL_DECR, GL_REPLACE);
        core_gl::glStencilMaskSeparate(ctx, GL_BACK, 0x3);
        glPolygonOffset(ctx, 1., 2.);
        glClearStencil(ctx, 5);
        glClearDepth(ctx, 0.5);
        glDepthFunc(ctx, GL_GREATER);
        glDepthMask(ctx, 0);
        glDepthRange(ctx, 0.25, 0.75);
        glCullFace(ctx, GL_FRONT);
        glFrontFace(ctx, GL_CW);
        let mut range = [0f32; 2];
        gles(|gl| unsafe { gl.get_parameter_f32_slice(GL_ALIASED_LINE_WIDTH_RANGE, &mut range) });
        // A line width A doesn't have (1), where the GLES context offers one.
        let width = (range[1] >= 2.).then_some(2f32);
        if let Some(w) = width {
            glLineWidth(ctx, w);
        }
        core_gl::glBlendFuncSeparate(ctx, GL_SRC_ALPHA, GL_ONE_MINUS_SRC_ALPHA, GL_ONE, GL_ZERO);
        core_gl::glBlendEquationSeparate(ctx, GL_FUNC_SUBTRACT, GL_FUNC_REVERSE_SUBTRACT);
        core_gl::glBlendColor(ctx, 0.25, 0.5, 0.75, 1.);
        core_gl::glGenSamplers(ctx, 1, SCRATCH);
        let sampler = ctx.memory.read::<u32>(SCRATCH);
        core_gl::glBindSampler(ctx, 0, sampler);
        // The backend names of the core's unit-0 texture and sampler (opaque handles; the
        // check below is that the switch gives them back).
        let (tex_be, sampler_be) = unit0_bindings();
        assert_ne!(tex_be, 0);
        assert_ne!(sampler_be, 0);

        assert!(wglMakeCurrent(ctx, hdc, a));
        assert_eq!(draw_textured(ctx), GREEN);
        // A's draw set its own texture and no sampler on unit 0.
        let (tex_a, sampler_a) = unit0_bindings();
        assert_ne!(tex_a, tex_be);
        assert_eq!(sampler_a, 0);

        assert!(wglMakeCurrent(ctx, hdc, core));
        gles(|gl| unsafe {
            let int = |p: u32| gl.get_parameter_i32(p);
            let float = |p: u32| gl.get_parameter_f32(p);
            assert!(gl.is_enabled(glow::CULL_FACE));
            assert_eq!(int(glow::STENCIL_FUNC), GL_LESS as i32);
            assert_eq!(int(glow::STENCIL_REF), 3);
            assert_eq!(int(glow::STENCIL_VALUE_MASK), 0xf);
            assert_eq!(int(glow::STENCIL_BACK_FUNC), GL_GREATER as i32);
            assert_eq!(int(glow::STENCIL_BACK_REF), 4);
            assert_eq!(int(glow::STENCIL_BACK_VALUE_MASK), 0x7);
            assert_eq!(int(glow::STENCIL_FAIL), GL_INCR as i32);
            assert_eq!(int(glow::STENCIL_PASS_DEPTH_FAIL), GL_DECR as i32);
            assert_eq!(int(glow::STENCIL_PASS_DEPTH_PASS), GL_REPLACE as i32);
            assert_eq!(int(glow::STENCIL_BACK_FAIL), 0x1e00, "KEEP");
            // All ones: as an integer, -1 or clamped to the largest one (GL 3.3 core 6.1.2;
            // Mesa main/get.c clamps unsigned values above INT_MAX).
            assert!(matches!(int(glow::STENCIL_WRITEMASK), -1 | i32::MAX));
            assert_eq!(int(glow::STENCIL_BACK_WRITEMASK), 0x3);
            assert_eq!(int(glow::STENCIL_CLEAR_VALUE), 5);
            assert_eq!(float(glow::DEPTH_CLEAR_VALUE), 0.5);
            assert_eq!(int(glow::DEPTH_FUNC), GL_GREATER as i32);
            assert_eq!(int(glow::DEPTH_WRITEMASK), 0);
            let mut v = [0f32; 4];
            gl.get_parameter_f32_slice(glow::DEPTH_RANGE, &mut v[..2]);
            assert_eq!(v[..2], [0.25, 0.75]);
            assert_eq!(int(glow::CULL_FACE_MODE), GL_FRONT as i32);
            assert_eq!(int(glow::FRONT_FACE), GL_CW as i32);
            assert_eq!(float(glow::POLYGON_OFFSET_FACTOR), 1.);
            assert_eq!(float(glow::POLYGON_OFFSET_UNITS), 2.);
            if let Some(w) = width {
                assert_eq!(float(glow::LINE_WIDTH), w);
            }
            assert_eq!(int(glow::BLEND_SRC_RGB), GL_SRC_ALPHA as i32);
            assert_eq!(int(glow::BLEND_DST_RGB), GL_ONE_MINUS_SRC_ALPHA as i32);
            assert_eq!(int(glow::BLEND_SRC_ALPHA), GL_ONE as i32);
            assert_eq!(int(glow::BLEND_DST_ALPHA), GL_ZERO as i32);
            assert_eq!(int(glow::BLEND_EQUATION_RGB), GL_FUNC_SUBTRACT as i32);
            assert_eq!(
                int(glow::BLEND_EQUATION_ALPHA),
                GL_FUNC_REVERSE_SUBTRACT as i32
            );
            gl.get_parameter_f32_slice(glow::BLEND_COLOR, &mut v);
            assert_eq!(v, [0.25, 0.5, 0.75, 1.]);
            // The core uploads rows packed (state.rs Core::new): A's upload set A's alignment.
            assert_eq!(int(GL_UNPACK_ALIGNMENT), 1);
        });
        assert_eq!(
            unit0_bindings(),
            (tex_be, sampler_be),
            "the core's unit-0 texture, sampler"
        );
        glClear(ctx, GL_COLOR_BUFFER_BIT);
        assert_eq!(
            core_pixel(ctx),
            [255, 255, 0, 255],
            "green cleared, red masked"
        );
    });
}
