// SPDX-License-Identifier: Apache-2.0

//! Compatibility-front `glPushAttrib` / `glPopAttrib` and `glPushClientAttrib` /
//! `glPopClientAttrib` tests (GL 1.5 spec 6.1.15, table 6.4; Mesa `main/attrib.c`).

use super::*;
use crate::gl::attrib::*;
use crate::opengl32::{glClipPlane, glFogf, glFogfv, glFogi, glPixelZoom, glRasterPos2f};

struct CompatGuard;
impl Drop for CompatGuard {
    fn drop(&mut self) {
        crate::gl::make_current(false);
        crate::opengl32::list::reset();
    }
}

fn setup() -> (std::sync::MutexGuard<'static, ()>, CompatGuard, Context) {
    let g = crate::gl::exports::TEST_SERIAL
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    fresh();
    crate::gl::make_current(true);
    crate::opengl32::list::reset();
    (g, CompatGuard, crate::test_util::context())
}

fn read_i32(ctx: &mut Context, pname: u32) -> i32 {
    glGetIntegerv(ctx, pname, 0x100);
    ctx.memory.read::<i32>(0x100)
}

#[test]
fn push_pop_all_server_attrib_groups() {
    let (_g, _compat, mut c) = setup();

    // Establish distinctive initial state across every group maintained in GlState.
    glColor4f(&mut c, 0.25, 0.5, 0.75, 1.0);
    glNormal3f(&mut c, 0.0, 1.0, 0.0);
    glMultiTexCoord4fARB(&mut c, 0x84C1, 0.1, 0.2, 0.3, 0.4);
    glVertexAttrib4fARB(&mut c, 3, 1.0, 2.0, 3.0, 4.0);
    glRasterPos2f(&mut c, 0.5, -0.5);
    glPixelZoom(&mut c, 2.0, -3.0);

    glEnable(&mut c, 0x0B10); // POINT_SMOOTH
    glEnable(&mut c, 0x0B20); // LINE_SMOOTH
    glEnable(&mut c, 0x0B44); // CULL_FACE
    glCullFace(&mut c, 0x0404); // FRONT
    glFrontFace(&mut c, 0x0900); // CW
    glEnable(&mut c, 0x8037); // POLYGON_OFFSET_FILL
    glPolygonOffset(&mut c, 1.5, 2.5);
    glShadeModel(&mut c, 0x1D00); // FLAT
    glEnable(&mut c, 0x0B50); // LIGHTING

    glEnable(&mut c, 0x0B60); // FOG
    glFogi(&mut c, 0x0B65, 0x2601); // LINEAR
    glFogf(&mut c, 0x0B62, 0.25);
    glFogf(&mut c, 0x0B63, 2.0);
    glFogf(&mut c, 0x0B64, 10.0);
    for (i, v) in [0.1f32, 0.2, 0.3, 0.4].iter().enumerate() {
        c.memory.write::<f32>(0x200 + 4 * i as u32, *v);
    }
    glFogfv(&mut c, 0x0B66, 0x200);

    glEnable(&mut c, 0x0B71); // DEPTH_TEST
    glDepthFunc(&mut c, 0x0203); // LEQUAL
    glDepthMask(&mut c, 0);
    glClearDepth(&mut c, 0.5);

    glEnable(&mut c, 0x0B90); // STENCIL_TEST
    glStencilFunc(&mut c, 0x0202, 7, 0x0F);
    glClearStencil(&mut c, 9);

    glViewport(&mut c, 4, 8, 32, 24);
    glDepthRange(&mut c, 0.1, 0.9);
    glEnable(&mut c, 0x0C11); // SCISSOR_TEST
    glScissor(&mut c, 2, 3, 16, 12);

    glMatrixMode(&mut c, 0x1701); // PROJECTION
    glEnable(&mut c, 0x3000); // CLIP_PLANE0
    for (i, v) in [1.0f64, 0.0, 0.0, 0.25].iter().enumerate() {
        c.memory.write::<f64>(0x300 + 8 * i as u32, *v);
    }
    glClipPlane(&mut c, 0x3000, 0x300);

    glEnable(&mut c, 0x0BC0); // ALPHA_TEST
    glAlphaFunc(&mut c, 0x0204, 0.5);
    glEnable(&mut c, 0x0BE2); // BLEND
    glBlendFunc(&mut c, 0x0302, 0x0303);
    glBlendColorEXT(&mut c, 0.2, 0.4, 0.6, 0.8);
    glColorMask(&mut c, 1, 0, 1, 0);
    glClearColor(&mut c, 0.3, 0.6, 0.9, 1.0);

    crate::opengl32::list::set_base(42);

    glActiveTextureARB(&mut c, 0x84C1); // TEXTURE1
    glEnable(&mut c, e::TEXTURE_2D);
    glBindTexture(&mut c, e::TEXTURE_2D, 7);
    glTexEnvi(&mut c, 0x2300, 0x2200, 0x1E01); // REPLACE
    glEnable(&mut c, 0x0C60); // TEXTURE_GEN_S

    // Matrices MUST NOT be saved/restored by glPushAttrib (GL 1.5 spec table 6.4).
    glMatrixMode(&mut c, 0x1700);
    glLoadIdentity(&mut c);
    glMatrixMode(&mut c, 0x1701); // back to PROJECTION before push

    crate::opengl32::glPushAttrib(&mut c, 0xFFFF_FFFF);
    assert_eq!(read_i32(&mut c, 0x0BB0), 1);

    // Mutate every group + matrix.
    glColor4f(&mut c, 0.9, 0.8, 0.7, 0.6);
    glNormal3f(&mut c, 1.0, 0.0, 0.0);
    glMultiTexCoord4fARB(&mut c, 0x84C1, 9.0, 8.0, 7.0, 6.0);
    glVertexAttrib4fARB(&mut c, 3, 0.0, 0.0, 0.0, 0.0);
    glPixelZoom(&mut c, 1.0, 1.0);
    glDisable(&mut c, 0x0B10);
    glDisable(&mut c, 0x0B20);
    glDisable(&mut c, 0x0B44);
    glCullFace(&mut c, 0x0405);
    glFrontFace(&mut c, 0x0901);
    glDisable(&mut c, 0x8037);
    glPolygonOffset(&mut c, 0.0, 0.0);
    glShadeModel(&mut c, 0x1D01);
    glDisable(&mut c, 0x0B50);
    glDisable(&mut c, 0x0B60);
    glFogi(&mut c, 0x0B65, 0x0800);
    glFogf(&mut c, 0x0B62, 5.0);
    glDisable(&mut c, 0x0B71);
    glDepthFunc(&mut c, 0x0201);
    glDepthMask(&mut c, 1);
    glClearDepth(&mut c, 1.0);
    glDisable(&mut c, 0x0B90);
    glStencilFunc(&mut c, 0x0207, 0, !0);
    glClearStencil(&mut c, 0);
    glViewport(&mut c, 0, 0, 64, 64);
    glDepthRange(&mut c, 0.0, 1.0);
    glDisable(&mut c, 0x0C11);
    glScissor(&mut c, 0, 0, 64, 64);
    glMatrixMode(&mut c, 0x1700);
    glTranslatef(&mut c, 5.0, 6.0, 7.0); // matrix mutation must survive PopAttrib
    glDisable(&mut c, 0x3000);
    for (i, v) in [0.0f64; 4].iter().enumerate() {
        c.memory.write::<f64>(0x300 + 8 * i as u32, *v);
    }
    glClipPlane(&mut c, 0x3000, 0x300);
    glDisable(&mut c, 0x0BC0);
    glAlphaFunc(&mut c, 0x0207, 0.0);
    glDisable(&mut c, 0x0BE2);
    glBlendFunc(&mut c, 1, 0);
    glColorMask(&mut c, 1, 1, 1, 1);
    glClearColor(&mut c, 0.0, 0.0, 0.0, 0.0);
    crate::opengl32::list::set_base(999);
    glDisable(&mut c, e::TEXTURE_2D);
    glBindTexture(&mut c, e::TEXTURE_2D, 0);
    glTexEnvi(&mut c, 0x2300, 0x2200, 0x2100);
    glDisable(&mut c, 0x0C60);
    glActiveTextureARB(&mut c, 0x84C0);

    crate::opengl32::glPopAttrib(&mut c);
    assert_eq!(read_i32(&mut c, 0x0BB0), 0);
    assert_eq!(glGetError(&mut c), 0);

    with(|f| {
        let st = &f.st;
        assert_eq!(st.color, [0.25, 0.5, 0.75, 1.0]);
        assert_eq!(st.normal, [0.0, 1.0, 0.0]);
        assert_eq!(st.units[1].texcoord, [0.1, 0.2, 0.3, 0.4]);
        assert_eq!(st.attribs[3], [1.0, 2.0, 3.0, 4.0]);
        assert_eq!(st.pixel_zoom, [2.0, -3.0]);
        assert!(st.other_caps.contains(&0x0B10));
        assert!(st.other_caps.contains(&0x0B20));
        assert!(st.cull);
        assert_eq!(st.cull_face, 0x0404);
        assert_eq!(st.front_face, 0x0900);
        assert!(st.offset_fill);
        assert_eq!(st.offset, [1.5, 2.5]);
        assert_eq!(st.shade_model, 0x1D00);
        assert!(st.other_caps.contains(&0x0B50));
        assert!(st.fog);
        assert_eq!(st.fog_mode, 0x2601);
        assert_eq!(st.fog_density, 0.25);
        assert_eq!(st.fog_start, 2.0);
        assert_eq!(st.fog_end, 10.0);
        assert_eq!(st.fog_color, [0.1, 0.2, 0.3, 0.4]);
        assert!(st.depth_test);
        assert_eq!(st.depth_func, 0x0203);
        assert!(!st.depth_mask);
        assert_eq!(st.clear_depth, 0.5);
        assert!(st.stencil_test);
        assert_eq!(st.stencil[0].func, 0x0202);
        assert_eq!(st.stencil[0].reference, 7);
        assert_eq!(st.clear_stencil, 9);
        assert_eq!(st.viewport, [4, 8, 32, 24]);
        assert_eq!(st.depth_range, [0.1, 0.9]);
        assert!(st.scissor_test);
        assert_eq!(st.scissor, [2, 3, 16, 12]);
        assert_eq!(st.matrix_mode, 0x1701);
        assert_eq!(st.clip_mask, 1);
        assert_eq!(st.clip_planes[0], [1.0, 0.0, 0.0, 0.25]);
        assert!(st.alpha_test);
        assert_eq!(st.alpha_func, 0x0204);
        assert_eq!(st.alpha_ref, 0.5);
        assert!(st.blend);
        assert_eq!(st.blend_src, [0x0302, 0x0302]);
        assert_eq!(st.blend_dst, [0x0303, 0x0303]);
        assert_eq!(st.blend_color, [0.2, 0.4, 0.6, 0.8]);
        assert_eq!(st.color_mask, [true, false, true, false]);
        assert_eq!(st.clear_color, [0.3, 0.6, 0.9, 1.0]);
        assert_eq!(st.active, 1);
        assert!(st.units[1].enabled[0]);
        assert_eq!(st.units[1].bound[0], 7);
        assert_eq!(st.units[1].env.mode, 0x1E01);
        assert!(st.units[1].texgen[0].enabled);
        // Modelview translation must NOT have been reverted by glPopAttrib.
        assert_eq!(st.mv()[12], 5.0);
        assert_eq!(st.mv()[13], 6.0);
        assert_eq!(st.mv()[14], 7.0);
    });
    assert_eq!(crate::opengl32::list::base(), 42);
}

#[test]
fn push_pop_selective_mask_preserves_unmasked_state() {
    let (_g, _compat, mut c) = setup();

    glEnable(&mut c, 0x0B60); // FOG
    glFogf(&mut c, 0x0B62, 0.5);
    glViewport(&mut c, 0, 0, 64, 64);
    glEnable(&mut c, 0x0C11); // SCISSOR_TEST
    glScissor(&mut c, 1, 2, 3, 4);

    // Push ONLY FOG and SCISSOR.
    crate::opengl32::glPushAttrib(&mut c, GL_FOG_BIT | GL_SCISSOR_BIT);
    glDisable(&mut c, 0x0B60);
    glFogf(&mut c, 0x0B62, 9.0);
    glDisable(&mut c, 0x0C11);
    glScissor(&mut c, 10, 20, 30, 40);
    glViewport(&mut c, 5, 6, 7, 8); // unmasked!
    glEnable(&mut c, 0x0BE2); // BLEND, unmasked!

    crate::opengl32::glPopAttrib(&mut c);
    with(|f| {
        assert!(f.st.fog);
        assert_eq!(f.st.fog_density, 0.5);
        assert!(f.st.scissor_test);
        assert_eq!(f.st.scissor, [1, 2, 3, 4]);
        // Unmasked groups keep their new values.
        assert_eq!(f.st.viewport, [5, 6, 7, 8]);
        assert!(f.st.blend);
    });
}

#[test]
fn attrib_stack_limits_and_client_attrib() {
    let (_g, _compat, mut c) = setup();

    // GL 1.5 spec table 6.29 minimum stack depth is 16 for both stacks.
    let max_srv = read_i32(&mut c, 0x0D35);
    let max_cli = read_i32(&mut c, 0x0D3B);
    assert!(max_srv >= 16);
    assert!(max_cli >= 16);

    // Underflow on empty stack -> GL_STACK_UNDERFLOW (0x0504).
    crate::opengl32::glPopAttrib(&mut c);
    assert_eq!(glGetError(&mut c), 0x0504);

    // Push up to limit succeeds; one more -> GL_STACK_OVERFLOW (0x0503).
    for _ in 0..max_srv {
        crate::opengl32::glPushAttrib(&mut c, GL_ENABLE_BIT);
    }
    assert_eq!(glGetError(&mut c), 0);
    assert_eq!(read_i32(&mut c, 0x0BB0), max_srv);
    crate::opengl32::glPushAttrib(&mut c, GL_ENABLE_BIT);
    assert_eq!(glGetError(&mut c), 0x0503);
    assert_eq!(read_i32(&mut c, 0x0BB0), max_srv);
    for _ in 0..max_srv {
        crate::opengl32::glPopAttrib(&mut c);
    }
    assert_eq!(read_i32(&mut c, 0x0BB0), 0);
    assert_eq!(glGetError(&mut c), 0);

    // Client attrib stack: pixel store vs vertex array selective save/restore.
    glPixelStorei(&mut c, 0x0CF5, 1); // UNPACK_ALIGNMENT
    glPixelStorei(&mut c, 0x0D05, 2); // PACK_ALIGNMENT
    glClientActiveTextureARB(&mut c, 0x84C2);
    glEnableClientState(&mut c, 0x8074); // VERTEX_ARRAY
    glBindBufferARB(&mut c, 0x8892, 5);

    crate::opengl32::glPushClientAttrib(&mut c, GL_CLIENT_PIXEL_STORE_BIT);
    assert_eq!(read_i32(&mut c, 0x0BB1), 1);
    glPixelStorei(&mut c, 0x0CF5, 8);
    glPixelStorei(&mut c, 0x0D05, 8);
    glDisableClientState(&mut c, 0x8074); // unmasked!

    crate::opengl32::glPopClientAttrib(&mut c);
    assert_eq!(read_i32(&mut c, 0x0BB1), 0);
    with(|f| {
        assert_eq!(f.st.unpack[0], 1);
        assert_eq!(f.st.pack_alignment, 2);
        // Vertex array was NOT in mask, so disable sticks.
        assert!(!f.st.vertex.enabled);
    });

    // Now test GL_CLIENT_VERTEX_ARRAY_BIT.
    glEnableClientState(&mut c, 0x8074);
    crate::opengl32::glPushClientAttrib(&mut c, GL_CLIENT_VERTEX_ARRAY_BIT);
    glDisableClientState(&mut c, 0x8074);
    glClientActiveTextureARB(&mut c, 0x84C0);
    glBindBufferARB(&mut c, 0x8892, 0);
    crate::opengl32::glPopClientAttrib(&mut c);
    with(|f| {
        assert!(f.st.vertex.enabled);
        assert_eq!(f.st.client_active, 2);
        assert_eq!(f.st.array_buffer, 5);
    });

    // Client underflow & overflow.
    crate::opengl32::glPopClientAttrib(&mut c);
    assert_eq!(glGetError(&mut c), 0x0504);
    for _ in 0..max_cli {
        crate::opengl32::glPushClientAttrib(&mut c, GL_CLIENT_VERTEX_ARRAY_BIT);
    }
    assert_eq!(glGetError(&mut c), 0);
    crate::opengl32::glPushClientAttrib(&mut c, GL_CLIENT_VERTEX_ARRAY_BIT);
    assert_eq!(glGetError(&mut c), 0x0503);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn push_pop_attrib_restores_rendered_pixel() {
    let (_g, _compat, mut c) = setup();
    if !crate::webgpu::native::available() {
        eprintln!("push_pop_attrib_restores_rendered_pixel: skipped (no native WebGPU)");
        return;
    }

    glViewport(&mut c, 0, 0, 64, 64);
    glClearColor(&mut c, 0.0, 0.0, 0.0, 1.0);
    glClear(&mut c, 0x4000);

    // Pushed state: green color, all color channels writable, fog disabled.
    glColor4f(&mut c, 0.0, 1.0, 0.0, 1.0);
    glColorMask(&mut c, 1, 1, 1, 1);
    glDisable(&mut c, 0x0B60);

    crate::opengl32::glPushAttrib(
        &mut c,
        GL_CURRENT_BIT | GL_COLOR_BUFFER_BIT | GL_FOG_BIT | GL_ENABLE_BIT,
    );
    // Clobber color to red, mask off green, enable dense blue fog.
    glColor4f(&mut c, 1.0, 0.0, 0.0, 1.0);
    glColorMask(&mut c, 1, 0, 1, 1);
    glEnable(&mut c, 0x0B60);
    glFogf(&mut c, 0x0B62, 100.0);
    for (i, v) in [0.0f32, 0.0, 1.0, 1.0].iter().enumerate() {
        c.memory.write::<f32>(0x400 + 4 * i as u32, *v);
    }
    glFogfv(&mut c, 0x0B66, 0x400);

    crate::opengl32::glPopAttrib(&mut c);

    // Draw fullscreen quad; if PopAttrib restored state, pixel is pure green (0, 255, 0, 255).
    glBegin(&mut c, e::QUADS);
    glVertex3f(&mut c, -1.0, -1.0, 0.0);
    glVertex3f(&mut c, 1.0, -1.0, 0.0);
    glVertex3f(&mut c, 1.0, 1.0, 0.0);
    glVertex3f(&mut c, -1.0, 1.0, 0.0);
    glEnd(&mut c);

    glReadPixels(&mut c, 32, 32, 1, 1, e::RGBA, e::UNSIGNED_BYTE, 0x500);
    let px = [
        c.memory.read::<u8>(0x500),
        c.memory.read::<u8>(0x501),
        c.memory.read::<u8>(0x502),
        c.memory.read::<u8>(0x503),
    ];
    assert_eq!(
        px,
        [0, 255, 0, 255],
        "PopAttrib must restore color/mask/fog"
    );
}

#[test]
fn push_pop_texture_bit_restores_bound_texture_parameters_and_y8_validates() {
    let (_g, _compat, mut c) = setup();

    const GL_TEXTURE_BORDER_COLOR: u32 = 0x1004;
    const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
    const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
    const GL_TEXTURE_WRAP_S: u32 = 0x2802;
    const GL_TEXTURE_WRAP_T: u32 = 0x2803;
    const GL_TEXTURE_WRAP_R: u32 = 0x8072;
    const GL_TEXTURE_PRIORITY: u32 = 0x8066;
    const GL_TEXTURE_MIN_LOD: u32 = 0x813A;
    const GL_TEXTURE_MAX_LOD: u32 = 0x813B;
    const GL_TEXTURE_BASE_LEVEL: u32 = 0x813C;
    const GL_TEXTURE_MAX_LEVEL: u32 = 0x813D;
    const GL_GENERATE_MIPMAP: u32 = 0x8191;
    const GL_TEXTURE_LOD_BIAS: u32 = 0x8501;
    const GL_DEPTH_TEXTURE_MODE: u32 = 0x884B;
    const GL_TEXTURE_COMPARE_MODE: u32 = 0x884C;
    const GL_TEXTURE_COMPARE_FUNC: u32 = 0x884D;
    const GL_NEAREST: u32 = 0x2600;
    const GL_LINEAR: u32 = 0x2601;
    const GL_CLAMP_TO_EDGE: u32 = 0x812F;
    const GL_REPEAT: u32 = 0x2901;

    // Set distinctive parameters on named 2D texture 7 (unit 0) and default 3D texture 0 (unit 1).
    glActiveTextureARB(&mut c, 0x84C0);
    glBindTexture(&mut c, e::TEXTURE_2D, 7);
    glTexParameteri(&mut c, e::TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_LINEAR);
    glTexParameteri(&mut c, e::TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_LINEAR);
    glTexParameteri(&mut c, e::TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_REPEAT);
    glTexParameteri(&mut c, e::TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_REPEAT);
    glTexParameterf(&mut c, e::TEXTURE_2D, GL_TEXTURE_PRIORITY, 0.75);
    glTexParameteri(&mut c, e::TEXTURE_2D, GL_TEXTURE_BASE_LEVEL, 1);
    glTexParameteri(&mut c, e::TEXTURE_2D, GL_TEXTURE_MAX_LEVEL, 5);
    glTexParameterf(&mut c, e::TEXTURE_2D, GL_TEXTURE_MIN_LOD, -2.0);
    glTexParameterf(&mut c, e::TEXTURE_2D, GL_TEXTURE_MAX_LOD, 4.0);
    glTexParameterf(&mut c, e::TEXTURE_2D, GL_TEXTURE_LOD_BIAS, 0.5);
    glTexParameteri(&mut c, e::TEXTURE_2D, GL_GENERATE_MIPMAP, 1);
    glTexParameteri(&mut c, e::TEXTURE_2D, GL_DEPTH_TEXTURE_MODE, 0x8049); // INTENSITY
    glTexParameteri(&mut c, e::TEXTURE_2D, GL_TEXTURE_COMPARE_MODE, 0x884E);
    glTexParameteri(&mut c, e::TEXTURE_2D, GL_TEXTURE_COMPARE_FUNC, 0x0201); // LESS
    for (i, v) in [0.2f32, 0.4, 0.6, 0.8].iter().enumerate() {
        c.memory.write::<f32>(0x400 + 4 * i as u32, *v);
    }
    glTexParameterfv(&mut c, e::TEXTURE_2D, GL_TEXTURE_BORDER_COLOR, 0x400);

    glActiveTextureARB(&mut c, 0x84C1);
    glBindTexture(&mut c, e::TEXTURE_3D, 0);
    glTexParameteri(&mut c, e::TEXTURE_3D, GL_TEXTURE_WRAP_R, GL_CLAMP_TO_EDGE);
    assert_eq!(glGetError(&mut c), 0);

    // Y8: non-default unrendered params logged faked!, and unknown pname gives GL_INVALID_ENUM.
    // DD4: GL_TEXTURE_MAX_LEVEL is applied to sampler lodMax and must not log faked!.
    let snap = crate::faked::snapshot();
    assert!(snap.iter().any(|(_, area, what, n)| {
        *area == "gl" && what.contains("GL_GENERATE_MIPMAP") && *n > 0
    }));
    assert!(
        !snap
            .iter()
            .any(|(_, area, what, _)| { *area == "gl" && what.contains("GL_TEXTURE_MAX_LEVEL") })
    );
    glTexParameteri(&mut c, e::TEXTURE_2D, 0x9999, 1);
    assert_eq!(glGetError(&mut c), 0x0500); // GL_INVALID_ENUM

    // Push GL_TEXTURE_BIT, mutate bound textures' parameters (HUD-style), then pop (Y4).
    crate::opengl32::glPushAttrib(&mut c, GL_TEXTURE_BIT);
    glActiveTextureARB(&mut c, 0x84C0);
    glTexParameteri(&mut c, e::TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    glTexParameteri(&mut c, e::TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    glTexParameteri(&mut c, e::TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
    glTexParameteri(&mut c, e::TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
    glTexParameterf(&mut c, e::TEXTURE_2D, GL_TEXTURE_PRIORITY, 0.1);
    glTexParameteri(&mut c, e::TEXTURE_2D, GL_TEXTURE_BASE_LEVEL, 0);
    glTexParameteri(&mut c, e::TEXTURE_2D, GL_TEXTURE_MAX_LEVEL, 9);
    glTexParameterf(&mut c, e::TEXTURE_2D, GL_TEXTURE_MIN_LOD, 0.0);
    glTexParameterf(&mut c, e::TEXTURE_2D, GL_TEXTURE_MAX_LOD, 1.0);
    glTexParameterf(&mut c, e::TEXTURE_2D, GL_TEXTURE_LOD_BIAS, 2.0);
    glTexParameteri(&mut c, e::TEXTURE_2D, GL_GENERATE_MIPMAP, 0);
    glTexParameteri(&mut c, e::TEXTURE_2D, GL_DEPTH_TEXTURE_MODE, 0x1909);
    glTexParameteri(&mut c, e::TEXTURE_2D, GL_TEXTURE_COMPARE_MODE, 0);
    glTexParameteri(&mut c, e::TEXTURE_2D, GL_TEXTURE_COMPARE_FUNC, 0x0203);
    for (i, v) in [1.0f32, 0.0, 0.0, 1.0].iter().enumerate() {
        c.memory.write::<f32>(0x400 + 4 * i as u32, *v);
    }
    glTexParameterfv(&mut c, e::TEXTURE_2D, GL_TEXTURE_BORDER_COLOR, 0x400);
    glActiveTextureARB(&mut c, 0x84C1);
    glTexParameteri(&mut c, e::TEXTURE_3D, GL_TEXTURE_WRAP_R, GL_REPEAT);

    crate::opengl32::glPopAttrib(&mut c);

    // Every saved parameter on both textures must be restored.
    with(|f| {
        let t2 = f.texture(0, 7).expect("texture 7");
        let p2 = t2.params();
        assert_eq!(p2.min, GL_LINEAR);
        assert_eq!(p2.mag, GL_LINEAR);
        assert_eq!(p2.wrap[0], GL_REPEAT);
        assert_eq!(p2.wrap[1], GL_REPEAT);
        assert_eq!(p2.priority, 0.75);
        assert_eq!(p2.base_level, 1);
        assert_eq!(p2.max_level, 5);
        assert_eq!(p2.min_lod, -2.0);
        assert_eq!(p2.max_lod, 4.0);
        assert_eq!(p2.lod_bias, 0.5);
        assert!(p2.generate_mipmap);
        assert_eq!(p2.depth_texture_mode, 0x8049);
        assert_eq!(p2.compare_mode, 0x884E);
        assert_eq!(p2.compare_func, 0x0201);
        assert_eq!(p2.border_color, [0.2, 0.4, 0.6, 0.8]);

        let t3 = f.texture(2, 0).expect("default 3D texture");
        assert_eq!(t3.params().wrap[2], GL_CLAMP_TO_EDGE);
    });
    assert_eq!(glGetError(&mut c), 0);
}
