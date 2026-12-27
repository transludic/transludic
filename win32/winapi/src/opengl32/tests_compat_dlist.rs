use super::*;

struct CompatGuard;
impl Drop for CompatGuard {
    fn drop(&mut self) {
        crate::gl::make_current(false);
        list::reset();
    }
}

#[test]
fn compat_front_supports_display_lists_and_begin_end_errors() {
    let _serial = crate::gl::exports::TEST_SERIAL
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    crate::gl::exports::fresh();
    crate::gl::make_current(true);
    list::reset();
    let _guard = CompatGuard;

    assert!(crate::gl::active());

    // 1. Display list lifecycle (glGenLists / glNewList / glEndList / glCallList / glDeleteLists).
    let base = glGenLists(ctx, 2);
    assert_ne!(base, 0);
    assert_eq!(glIsList(ctx, base), 1);
    assert_eq!(glGetError(ctx), 0);

    // Compile a color change and clear color inside GL_COMPILE: must NOT execute immediately.
    glClearColor(ctx, 0.0, 0.0, 0.0, 1.0);
    glNewList(ctx, base, 0x1300); // GL_COMPILE
    glClearColor(ctx, 0.25, 0.5, 0.75, 1.0);
    glColorMask(ctx, 1, 0, 1, 0);
    glEndList(ctx);
    assert_eq!(glGetError(ctx), 0);

    let out = 0x2000u32;
    glGetFloatv(ctx, 0x0C22, out); // GL_COLOR_CLEAR_VALUE
    assert_eq!(ctx.memory.read::<f32>(out), 0.0);

    // Execute the list: state updates now.
    glCallList(ctx, base);
    assert_eq!(glGetError(ctx), 0);
    glGetFloatv(ctx, 0x0C22, out);
    assert_eq!(ctx.memory.read::<f32>(out), 0.25);
    assert_eq!(ctx.memory.read::<f32>(out + 4), 0.5);
    assert_eq!(ctx.memory.read::<f32>(out + 8), 0.75);

    // 2. Illegal commands inside glBegin/glEnd raise GL_INVALID_OPERATION on compat.
    glBegin(ctx, 4); // GL_TRIANGLES
    glClear(ctx, 0x4000);
    glEnd(ctx);
    assert_eq!(glGetError(ctx), list::GL_INVALID_OPERATION);
    assert_eq!(glGetError(ctx), 0);

    // 3. Illegal glDrawArrays / glRectf inside glBegin/glEnd inside a display list.
    glNewList(ctx, base + 1, 0x1300);
    glBegin(ctx, 0); // GL_POINTS
    glDrawArrays(ctx, 0, 0, 1);
    glEnd(ctx);
    glEndList(ctx);
    assert_eq!(glGetError(ctx), 0);
    glCallList(ctx, base + 1);
    assert_eq!(glGetError(ctx), list::GL_INVALID_OPERATION);

    // 4. Separate glBegin / glVertex / glEnd across display lists works on compat.
    let a = glGenLists(ctx, 2);
    glNewList(ctx, a, 0x1300);
    glBegin(ctx, 0);
    glEndList(ctx);
    glNewList(ctx, a + 1, 0x1300);
    glVertex2f(ctx, 0.0, 0.0);
    glEnd(ctx);
    glEndList(ctx);
    glCallList(ctx, a);
    glCallList(ctx, a + 1);
    assert_eq!(glGetError(ctx), 0);

    glDeleteLists(ctx, base, 2);
    glDeleteLists(ctx, a, 2);
    assert_eq!(glIsList(ctx, base), 0);
}

#[test]
fn k9_dlist_copies_texture_pixels_unpack_state_border_and_program_at_compile_time() {
    let _serial = crate::gl::exports::TEST_SERIAL
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context_with(0x10_0000);
    let ctx = &mut ctx;
    crate::gl::exports::fresh();
    crate::gl::make_current(true);
    list::reset();
    let _guard = CompatGuard;

    const GL_TEXTURE_2D: u32 = 0x0DE1;
    const GL_RGBA: u32 = 0x1908;
    const GL_UNSIGNED_BYTE: u32 = 0x1401;
    const GL_TEXTURE_BORDER_COLOR: u32 = 0x1004;
    const GL_UNPACK_ROW_LENGTH: u32 = 0x0CF2;
    const GL_UNPACK_SKIP_ROWS: u32 = 0x0CF3;
    const GL_UNPACK_SKIP_PIXELS: u32 = 0x0CF4;
    const GL_VERTEX_PROGRAM_ARB: u32 = 0x8620;
    const GL_PROGRAM_FORMAT_ASCII_ARB: u32 = 0x8875;

    // 2x2 guest pixel buffer where pixel (1,1) is pure GREEN [0, 255, 0, 255], others RED.
    let pix = 0x4000u32;
    let red = [255u8, 0, 0, 255];
    let green = [0u8, 255, 0, 255];
    let blue = [0u8, 0, 255, 255];
    for (i, c) in [red, red, red, green].iter().enumerate() {
        for (k, &b) in c.iter().enumerate() {
            ctx.memory.write::<u8>(pix + (i * 4 + k) as u32, b);
        }
    }
    let border_f = 0x5000u32;
    for (i, &v) in [0.1f32, 0.2, 0.3, 0.4].iter().enumerate() {
        ctx.memory.write::<f32>(border_f + 4 * i as u32, v);
    }
    let prog_ptr = 0x6000u32;
    let prog_src = b"!!ARBvp1.0\nMOV result.position, vertex.position;\nEND\n";
    for (i, &b) in prog_src.iter().enumerate() {
        ctx.memory.write::<u8>(prog_ptr + i as u32, b);
    }

    glBindTexture(ctx, GL_TEXTURE_2D, 1);
    glTexParameteri(ctx, GL_TEXTURE_2D, 0x2801, 0x2600); // MIN = NEAREST
    glTexParameteri(ctx, GL_TEXTURE_2D, 0x2800, 0x2600); // MAG = NEAREST

    // Set unpack state to pick pixel (1, 1) (GREEN) out of the 2x2 buffer.
    glPixelStorei(ctx, GL_UNPACK_ROW_LENGTH, 2);
    glPixelStorei(ctx, GL_UNPACK_SKIP_PIXELS, 1);
    glPixelStorei(ctx, GL_UNPACK_SKIP_ROWS, 1);

    let list_id = glGenLists(ctx, 1);
    glNewList(ctx, list_id, 0x1300); // GL_COMPILE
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
        pix,
    );
    glTexParameterfv(ctx, GL_TEXTURE_2D, GL_TEXTURE_BORDER_COLOR, border_f);
    crate::opengl32_ext::glBindProgramARB(ctx, GL_VERTEX_PROGRAM_ARB, 1);
    crate::opengl32_ext::glProgramStringARB(
        ctx,
        GL_VERTEX_PROGRAM_ARB,
        GL_PROGRAM_FORMAT_ASCII_ARB,
        prog_src.len() as u32,
        prog_ptr,
    );
    glEndList(ctx);

    // Now clobber ALL guest buffers AND reset unpack state before executing the list!
    for i in 0..16u32 {
        ctx.memory.write::<u8>(pix + i, blue[(i % 4) as usize]);
    }
    for i in 0..4u32 {
        ctx.memory.write::<f32>(border_f + 4 * i, 0.99);
    }
    for i in 0..prog_src.len() as u32 {
        ctx.memory.write::<u8>(prog_ptr + i, b'X');
    }
    glPixelStorei(ctx, GL_UNPACK_ROW_LENGTH, 0);
    glPixelStorei(ctx, GL_UNPACK_SKIP_PIXELS, 0);
    glPixelStorei(ctx, GL_UNPACK_SKIP_ROWS, 0);

    // Execute the compiled list.
    glCallList(ctx, list_id);
    assert_eq!(glGetError(ctx), 0);

    // Border color must be the compile-time [0.1, 0.2, 0.3, 0.4], not clobbered [0.99; 4].
    let got_border = crate::gl::with(|f| f.texture(0, 1).map(|t| t.border_color)).flatten();
    assert_eq!(got_border, Some([0.1, 0.2, 0.3, 0.4]));

    // ARB program compiled from the snapshotted source (error position == -1).
    let prog_err = crate::gl::with(|f| f.prog_error.0);
    assert_eq!(prog_err, Some(-1));

    // Draw textured quad on real GPU to verify GREEN (compile-time unpacked pixel) was uploaded!
    #[cfg(not(target_family = "wasm"))]
    if crate::webgpu::native::available() {
        glViewport(ctx, 0, 0, 16, 16);
        glClearColor(ctx, 0.0, 0.0, 0.0, 1.0);
        glClear(ctx, 0x4000);
        glEnable(ctx, GL_TEXTURE_2D);
        glTexEnvi(ctx, 0x2300, 0x2200, 0x1E01); // REPLACE
        glBegin(ctx, 7); // QUADS
        glTexCoord2f(ctx, 0.0, 0.0);
        glVertex2f(ctx, -1.0, -1.0);
        glTexCoord2f(ctx, 1.0, 0.0);
        glVertex2f(ctx, 1.0, -1.0);
        glTexCoord2f(ctx, 1.0, 1.0);
        glVertex2f(ctx, 1.0, 1.0);
        glTexCoord2f(ctx, 0.0, 1.0);
        glVertex2f(ctx, -1.0, 1.0);
        glEnd(ctx);

        let out = 0x7000u32;
        glReadPixels(ctx, 8, 8, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, out);
        let px = [
            ctx.memory.read::<u8>(out),
            ctx.memory.read::<u8>(out + 1),
            ctx.memory.read::<u8>(out + 2),
            ctx.memory.read::<u8>(out + 3),
        ];
        assert_eq!(
            px,
            [0, 255, 0, 255],
            "TexImage2D in display list must snapshot unpacked compile-time pixel"
        );

        // Now test glTexSubImage2D in a display list: overwrite pixel with [0, 0, 255, 255],
        // clobber buffer to RED, call list, draw again -> must be BLUE.
        for (k, &b) in blue.iter().enumerate() {
            ctx.memory.write::<u8>(pix + k as u32, b);
        }
        let sub_list = glGenLists(ctx, 1);
        glNewList(ctx, sub_list, 0x1300);
        glTexSubImage2D(
            ctx,
            GL_TEXTURE_2D,
            0,
            0,
            0,
            1,
            1,
            GL_RGBA,
            GL_UNSIGNED_BYTE,
            pix,
        );
        glEndList(ctx);
        for (k, &b) in red.iter().enumerate() {
            ctx.memory.write::<u8>(pix + k as u32, b);
        }
        glCallList(ctx, sub_list);
        glBegin(ctx, 7);
        glTexCoord2f(ctx, 0.0, 0.0);
        glVertex2f(ctx, -1.0, -1.0);
        glTexCoord2f(ctx, 1.0, 0.0);
        glVertex2f(ctx, 1.0, -1.0);
        glTexCoord2f(ctx, 1.0, 1.0);
        glVertex2f(ctx, 1.0, 1.0);
        glTexCoord2f(ctx, 0.0, 1.0);
        glVertex2f(ctx, -1.0, 1.0);
        glEnd(ctx);
        glReadPixels(ctx, 8, 8, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, out);
        let px2 = [
            ctx.memory.read::<u8>(out),
            ctx.memory.read::<u8>(out + 1),
            ctx.memory.read::<u8>(out + 2),
            ctx.memory.read::<u8>(out + 3),
        ];
        assert_eq!(
            px2,
            [0, 0, 255, 255],
            "TexSubImage2D in display list must snapshot compile-time pixel"
        );
    }
}

#[test]
fn k10_dlist_draw_arrays_reads_disabled_current_color_at_call_list_and_validates() {
    let _serial = crate::gl::exports::TEST_SERIAL
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context_with(0x10_0000);
    let ctx = &mut ctx;
    crate::gl::exports::fresh();
    crate::gl::make_current(true);
    list::reset();
    let _guard = CompatGuard;

    // 1. Validation errors are deferred until glCallList in GL_COMPILE mode.
    let bad = glGenLists(ctx, 2);
    glNewList(ctx, bad, 0x1300);
    glDrawArrays(ctx, 99, 0, 3); // invalid mode -> GL_INVALID_ENUM at call time
    glEndList(ctx);
    assert_eq!(glGetError(ctx), 0);
    glCallList(ctx, bad);
    assert_eq!(glGetError(ctx), list::GL_INVALID_ENUM);

    glNewList(ctx, bad + 1, 0x1300);
    glDrawArrays(ctx, 4, 0, -2); // negative count -> GL_INVALID_VALUE at call time
    glEndList(ctx);
    assert_eq!(glGetError(ctx), 0);
    glCallList(ctx, bad + 1);
    assert_eq!(glGetError(ctx), list::GL_INVALID_VALUE);

    #[cfg(not(target_family = "wasm"))]
    {
        if !crate::webgpu::native::available() {
            return;
        }

        // 2. Fullscreen quad in vertex array, GL_COLOR_ARRAY DISABLED.
        let vptr = 0x4000u32;
        let cptr = 0x4100u32;
        let quad: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, 1.0, 1.0, -1.0, 1.0];
        for (i, &v) in quad.iter().enumerate() {
            ctx.memory.write::<f32>(vptr + 4 * i as u32, v);
        }
        // Blue color array for the second test.
        for i in 0..4u32 {
            ctx.memory.write::<f32>(cptr + 16 * i, 0.0);
            ctx.memory.write::<f32>(cptr + 16 * i + 4, 0.0);
            ctx.memory.write::<f32>(cptr + 16 * i + 8, 1.0);
            ctx.memory.write::<f32>(cptr + 16 * i + 12, 1.0);
        }

        glViewport(ctx, 0, 0, 16, 16);
        glEnableClientState(ctx, 0x8074); // VERTEX_ARRAY
        glVertexPointer(ctx, 2, 0x1406, 0, vptr);
        glDisableClientState(ctx, 0x8076); // COLOR_ARRAY disabled!

        // Compile while current color is RED.
        glColor4f(ctx, 1.0, 0.0, 0.0, 1.0);
        let dl_nocolor = glGenLists(ctx, 2);
        glNewList(ctx, dl_nocolor, 0x1300);
        glDrawArrays(ctx, 7, 0, 4); // QUADS
        glEndList(ctx);

        // Compile second list with COLOR_ARRAY ENABLED (BLUE).
        glEnableClientState(ctx, 0x8076);
        glColorPointer(ctx, 4, 0x1406, 0, cptr);
        glNewList(ctx, dl_nocolor + 1, 0x1300);
        glDrawArrays(ctx, 7, 0, 4);
        glEndList(ctx);

        // Clobber BOTH guest arrays and set current color to GREEN!
        for i in 0..8u32 {
            ctx.memory.write::<f32>(vptr + 4 * i, 0.0);
        }
        for i in 0..16u32 {
            ctx.memory.write::<f32>(cptr + 4 * i, 1.0);
        }
        glDisableClientState(ctx, 0x8074);
        glDisableClientState(ctx, 0x8076);
        glColor4f(ctx, 0.0, 1.0, 0.0, 1.0);

        // Calling dl_nocolor MUST draw GREEN (current color at CallList, NOT RED from NewList!).
        glClearColor(ctx, 0.0, 0.0, 0.0, 1.0);
        glClear(ctx, 0x4000);
        glCallList(ctx, dl_nocolor);
        let out = 0x7000u32;
        glReadPixels(ctx, 8, 8, 1, 1, 0x1908, 0x1401, out);
        let px_green = [
            ctx.memory.read::<u8>(out),
            ctx.memory.read::<u8>(out + 1),
            ctx.memory.read::<u8>(out + 2),
            ctx.memory.read::<u8>(out + 3),
        ];
        assert_eq!(
            px_green,
            [0, 255, 0, 255],
            "disabled color array must read current color at glCallList, not glNewList"
        );

        // Calling dl_nocolor + 1 MUST draw BLUE (enabled color array snapshotted at NewList!).
        glClear(ctx, 0x4000);
        glCallList(ctx, dl_nocolor + 1);
        glReadPixels(ctx, 8, 8, 1, 1, 0x1908, 0x1401, out);
        let px_blue = [
            ctx.memory.read::<u8>(out),
            ctx.memory.read::<u8>(out + 1),
            ctx.memory.read::<u8>(out + 2),
            ctx.memory.read::<u8>(out + 3),
        ];
        assert_eq!(
            px_blue,
            [0, 0, 255, 255],
            "enabled color array must snapshot values at glNewList"
        );
    }
}

#[test]
fn k11_k12_k25_ext_dlist_table_reset_and_single_copytex_save() {
    let _serial = crate::gl::exports::TEST_SERIAL
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context_with(0x10_0000);
    let ctx = &mut ctx;
    crate::gl::exports::fresh();
    crate::gl::make_current(true);
    list::reset();
    let _guard = CompatGuard;

    let vbuf = 0x4000u32;
    for (i, &v) in [0.25f32, 0.5, 0.75, 1.0].iter().enumerate() {
        ctx.memory.write::<f32>(vbuf + 4 * i as u32, v);
    }

    // 1. Compiled opengl32_ext functions: NOT executed during GL_COMPILE, executed at CallList.
    let dl = glGenLists(ctx, 3);
    glNewList(ctx, dl, 0x1300);
    crate::opengl32_ext::glActiveTexture(ctx, 0x84C2); // unit 2
    crate::opengl32_ext::glBlendColor(ctx, 0.2, 0.4, 0.6, 0.8);
    crate::opengl32_ext::glBlendEquation(ctx, 0x800A); // FUNC_SUBTRACT
    crate::opengl32_ext::glBlendFuncSeparate(ctx, 0x0302, 0x0303, 1, 0);
    crate::opengl32_ext::glActiveStencilFaceEXT(ctx, 0x0405); // BACK
    crate::opengl32_ext::glProgramEnvParameter4fvARB(ctx, 0x8620, 3, vbuf);
    crate::opengl32_ext::glMultiTexCoord2fv(ctx, 0x84C1, vbuf);
    crate::opengl32_ext::glVertexAttrib4fvARB(ctx, 5, vbuf);
    glEndList(ctx);

    // Mutate pointer buffer after glEndList: compiled commands must still see [0.25, 0.5, 0.75, 1.0].
    for i in 0..4u32 {
        ctx.memory.write::<f32>(vbuf + 4 * i, 9.0);
    }

    // None of those should have taken effect during GL_COMPILE.
    crate::gl::with(|f| {
        assert_eq!(f.st.active, 0);
        assert_eq!(f.st.blend_color, [0.0; 4]);
        assert_eq!(f.st.blend_eq, [0x8006, 0x8006]);
        assert_eq!(f.st.stencil_face, 0);
        assert_eq!(f.st.vp_env[3], [0.0; 4]);
        assert_eq!(f.st.units[1].texcoord, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(f.st.attribs[5], [0.0, 0.0, 0.0, 1.0]);
    });

    glCallList(ctx, dl);
    assert_eq!(glGetError(ctx), 0);
    crate::gl::with(|f| {
        assert_eq!(f.st.active, 2);
        assert_eq!(f.st.blend_color, [0.2, 0.4, 0.6, 0.8]);
        assert_eq!(f.st.blend_eq, [0x800A, 0x800A]);
        assert_eq!(f.st.blend_src, [0x0302, 1]);
        assert_eq!(f.st.blend_dst, [0x0303, 0]);
        assert_eq!(f.st.stencil_face, 1);
        assert_eq!(f.st.vp_env[3], [0.25, 0.5, 0.75, 1.0]);
        assert_eq!(f.st.units[1].texcoord, [0.25, 0.5, 0.0, 1.0]);
        assert_eq!(f.st.attribs[5], [0.25, 0.5, 0.75, 1.0]);
    });

    // 2. Never-stored ext calls execute IMMEDIATELY even inside GL_COMPILE and add 0 list ops.
    let immediate_dl = dl + 1;
    let out_buf = 0x5000u32;
    glNewList(ctx, immediate_dl, 0x1300);
    crate::opengl32_ext::glGenBuffers(ctx, 1, out_buf);
    let buf_id = ctx.memory.read::<u32>(out_buf);
    crate::opengl32_ext::glBindBuffer(ctx, 0x8892, buf_id);
    crate::opengl32_ext::glClientActiveTexture(ctx, 0x84C3);
    crate::opengl32_ext::glEnableVertexAttribArrayARB(ctx, 2);
    glEndList(ctx);
    assert_ne!(buf_id, 0);
    assert_eq!(list::len(immediate_dl), Some(0));
    crate::gl::with(|f| {
        assert_eq!(f.st.array_buffer, buf_id);
        assert_eq!(f.st.client_active, 3);
        assert!(f.st.generic[2].enabled);
    });

    // 3. Begin/End rules on ext functions: glBlendColor is illegal inside Begin/End, while
    //    glMultiTexCoord* and glVertexAttrib4fARB are allowed inside Begin/End.
    glBegin(ctx, 0);
    crate::opengl32_ext::glMultiTexCoord2f(ctx, 0x84C0, 0.5, 0.5);
    crate::opengl32_ext::glVertexAttrib4fARB(ctx, 1, 1.0, 2.0, 3.0, 4.0);
    glEnd(ctx);
    assert_eq!(glGetError(ctx), 0);

    glBegin(ctx, 0);
    crate::opengl32_ext::glBlendColor(ctx, 1.0, 1.0, 1.0, 1.0);
    glEnd(ctx);
    assert_eq!(glGetError(ctx), list::GL_INVALID_OPERATION);

    // 4. K25: glCopyTexImage2D / glCopyTexSubImage2D record ONCE (not twice) in COMPILE_AND_EXECUTE.
    let copy_dl = dl + 2;
    glNewList(ctx, copy_dl, 0x1301); // GL_COMPILE_AND_EXECUTE
    compat::glCopyTexImage2D(ctx, 0x0DE1, 0, 0x1908, 0, 0, 4, 4, 0);
    compat::glCopyTexSubImage2D(ctx, 0x0DE1, 0, 0, 0, 0, 0, 2, 2);
    glEndList(ctx);
    assert_eq!(
        list::len(copy_dl),
        Some(2),
        "CopyTexImage2D and CopyTexSubImage2D must each save exactly once"
    );

    // 5. K12: deleting the last compat context clears display lists.
    assert_eq!(glIsList(ctx, dl), 1);
    assert!(crate::gl::delete_context());
    assert_eq!(glIsList(ctx, dl), 0);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn y9_compat_display_lists_shared_across_threads_and_cleared_on_last_delete() {
    let _serial = crate::gl::exports::TEST_SERIAL
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context_with(0x10_0000);
    let ctx = &mut ctx;
    crate::gl::exports::fresh();
    crate::gl::make_current(true);
    list::reset();
    let _guard = CompatGuard;

    // Create and compile a display list on a separate loading thread (Y9).
    let list_id = std::thread::spawn(|| {
        let mut wctx = crate::test_util::context();
        crate::gl::make_current(true);
        let id = glGenLists(&mut wctx, 1);
        assert_ne!(id, 0);
        glNewList(&mut wctx, id, 0x1300); // GL_COMPILE
        glColor4f(&mut wctx, 0.125, 0.25, 0.5, 1.0);
        glEndList(&mut wctx);
        crate::gl::make_current(false);
        id
    })
    .join()
    .expect("loading thread");

    // Drawing thread sees and executes the list created by the loading thread.
    assert_eq!(glIsList(ctx, list_id), 1);
    glColor4f(ctx, 1.0, 0.0, 0.0, 1.0);
    glCallList(ctx, list_id);
    assert_eq!(glGetError(ctx), 0);
    crate::gl::with(|f| {
        assert_eq!(f.st.color, [0.125, 0.25, 0.5, 1.0]);
    });

    // Deleting the last compat context from ANOTHER thread (where gl::active() is false)
    // still clears the process-wide compat display lists.
    let deleted = std::thread::spawn(crate::gl::delete_context)
        .join()
        .expect("delete thread");
    assert!(deleted);
    assert_eq!(glIsList(ctx, list_id), 0);
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn dd1_concurrent_new_list_and_begin_do_not_block_other_thread_draw_or_upload() {
    use std::sync::{Arc, Barrier};

    let _serial = crate::gl::exports::TEST_SERIAL
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context_with(0x10_0000);
    let ctx = &mut ctx;
    crate::gl::exports::fresh();
    crate::gl::make_current(true);
    list::reset();
    let _guard = CompatGuard;

    const GL_TEXTURE_2D: u32 = 0x0DE1;
    const GL_RGBA: u32 = 0x1908;
    const GL_UNSIGNED_BYTE: u32 = 0x1401;
    const GL_FLOAT: u32 = 0x1406;
    const GL_VERTEX_ARRAY: u32 = 0x8074;
    const GL_TEXTURE_COORD_ARRAY: u32 = 0x8078;

    glViewport(ctx, 0, 0, 16, 16);
    glClearColor(ctx, 0.0, 0.0, 0.0, 1.0);
    glClear(ctx, 0x4000);

    let b_list_open = Arc::new(Barrier::new(2));
    let b_list_done = Arc::new(Barrier::new(2));
    let b_begin_open = Arc::new(Barrier::new(2));
    let b_begin_done = Arc::new(Barrier::new(2));

    let b1 = Arc::clone(&b_list_open);
    let b2 = Arc::clone(&b_list_done);
    let b3 = Arc::clone(&b_begin_open);
    let b4 = Arc::clone(&b_begin_done);

    let loader = std::thread::spawn(move || {
        let mut wctx = crate::test_util::context();
        crate::gl::make_current(true);

        // Phase 1: hold an open glNewList(GL_COMPILE) while the drawing thread renders.
        let id = glGenLists(&mut wctx, 1);
        assert_ne!(id, 0);
        glNewList(&mut wctx, id, 0x1300); // GL_COMPILE
        glColor4f(&mut wctx, 0.0, 0.0, 1.0, 1.0);
        b1.wait();
        b2.wait();
        glEndList(&mut wctx);
        assert_eq!(list::len(id), Some(1));

        // Phase 2: hold an open glBegin while the drawing thread binds/uploads a texture and draws.
        glBegin(&mut wctx, 4); // GL_TRIANGLES
        b3.wait();
        b4.wait();
        glEnd(&mut wctx);

        crate::gl::make_current(false);
        id
    });

    // Phase 1: loader thread has glNewList open; drawing thread's quad must render, not record.
    b_list_open.wait();
    let draws_before = crate::gl::with(|f| f.draws).unwrap_or(0);
    glColor4f(ctx, 0.0, 1.0, 0.0, 1.0);
    glBegin(ctx, 7); // GL_QUADS
    glVertex2f(ctx, -1.0, -1.0);
    glVertex2f(ctx, 1.0, -1.0);
    glVertex2f(ctx, 1.0, 1.0);
    glVertex2f(ctx, -1.0, 1.0);
    glEnd(ctx);
    assert_eq!(glGetError(ctx), 0);
    assert!(
        crate::gl::with(|f| f.draws).unwrap_or(0) > draws_before,
        "draw must execute while another thread has glNewList open"
    );
    if crate::webgpu::native::available() {
        let out = 0x7000u32;
        glReadPixels(ctx, 8, 8, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, out);
        let px = [
            ctx.memory.read::<u8>(out),
            ctx.memory.read::<u8>(out + 1),
            ctx.memory.read::<u8>(out + 2),
            ctx.memory.read::<u8>(out + 3),
        ];
        assert_eq!(
            px,
            [0, 255, 0, 255],
            "green draw must appear while another thread is inside glNewList"
        );
    }
    b_list_done.wait();

    // Phase 2: loader thread has glBegin open; drawing thread binds/uploads a red texture and
    // draws via glDrawArrays without getting GL_INVALID_OPERATION.
    b_begin_open.wait();
    let tex_addr = 0x6000u32;
    for (i, b) in [255u8, 0, 0, 255].iter().enumerate() {
        ctx.memory.write::<u8>(tex_addr + i as u32, *b);
    }
    glBindTexture(ctx, GL_TEXTURE_2D, 42);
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
        tex_addr,
    );
    glEnable(ctx, GL_TEXTURE_2D);
    glTexEnvi(ctx, 0x2300, 0x2200, 0x1E01); // GL_REPLACE

    let pos_addr = 0x6100u32;
    let tc_addr = 0x6200u32;
    let verts: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
    let tcs: [f32; 8] = [0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0];
    for (i, &v) in verts.iter().enumerate() {
        ctx.memory.write::<f32>(pos_addr + 4 * i as u32, v);
    }
    for (i, &t) in tcs.iter().enumerate() {
        ctx.memory.write::<f32>(tc_addr + 4 * i as u32, t);
    }
    glEnableClientState(ctx, GL_VERTEX_ARRAY);
    glEnableClientState(ctx, GL_TEXTURE_COORD_ARRAY);
    glVertexPointer(ctx, 2, GL_FLOAT, 0, pos_addr);
    glTexCoordPointer(ctx, 2, GL_FLOAT, 0, tc_addr);
    glDrawArrays(ctx, 5, 0, 4); // GL_TRIANGLE_STRIP
    glDisableClientState(ctx, GL_TEXTURE_COORD_ARRAY);
    glDisableClientState(ctx, GL_VERTEX_ARRAY);
    glDisable(ctx, GL_TEXTURE_2D);
    assert_eq!(glGetError(ctx), 0);

    if crate::webgpu::native::available() {
        let out = 0x7000u32;
        glReadPixels(ctx, 8, 8, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, out);
        let px = [
            ctx.memory.read::<u8>(out),
            ctx.memory.read::<u8>(out + 1),
            ctx.memory.read::<u8>(out + 2),
            ctx.memory.read::<u8>(out + 3),
        ];
        assert_eq!(
            px,
            [255, 0, 0, 255],
            "textured draw must appear while another thread is inside glBegin"
        );
    }
    b_begin_done.wait();

    let list_id = loader.join().expect("loader thread");
    assert_eq!(glIsList(ctx, list_id), 1);

    // Phase 3: a thread exiting with an open glNewList must not poison other threads.
    std::thread::spawn(|| {
        let mut wctx = crate::test_util::context();
        crate::gl::make_current(true);
        let orphan = glGenLists(&mut wctx, 1);
        glNewList(&mut wctx, orphan, 0x1300);
        // Intentionally exit without calling glEndList.
    })
    .join()
    .expect("abandoned list thread");

    // Drawing thread can still execute the finished list and draw immediately.
    let draws_before_3 = crate::gl::with(|f| f.draws).unwrap_or(0);
    glCallList(ctx, list_id); // sets current color to blue
    glBegin(ctx, 7); // GL_QUADS
    glVertex2f(ctx, -1.0, -1.0);
    glVertex2f(ctx, 1.0, -1.0);
    glVertex2f(ctx, 1.0, 1.0);
    glVertex2f(ctx, -1.0, 1.0);
    glEnd(ctx);
    assert_eq!(glGetError(ctx), 0);
    assert!(crate::gl::with(|f| f.draws).unwrap_or(0) > draws_before_3);
    if crate::webgpu::native::available() {
        let out = 0x7000u32;
        glReadPixels(ctx, 8, 8, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, out);
        let px = [
            ctx.memory.read::<u8>(out),
            ctx.memory.read::<u8>(out + 1),
            ctx.memory.read::<u8>(out + 2),
            ctx.memory.read::<u8>(out + 3),
        ];
        assert_eq!(
            px,
            [0, 0, 255, 255],
            "abandoned open list on another thread must not swallow draws"
        );
    }
}

/// The last context goes while another thread makes the next one: that one keeps the display list
/// it makes, and is current in its thread.
#[test]
fn a_context_made_while_the_last_one_goes_keeps_its_lists() {
    use crate::test_util::{
        THREADS_LIMIT, Watchdog, context, guest_thread, in_own_process_with_env,
    };
    use std::sync::mpsc;
    let test = concat!(
        module_path!(),
        "::a_context_made_while_the_last_one_goes_keeps_its_lists"
    );
    in_own_process_with_env(test, &[("THESEUS_THREADS", "parallel")], || {
        assert!(crate::gil::parallel());
        crate::kernel32::init_state(0, 0..0);
        crate::gil::first_thread();
        let _watchdog = Watchdog::new("wglDeleteContext and a wglCreateContext");
        let mut ctx = context();
        crate::gl::exports::fresh();
        crate::gl::make_current_on(true, 1);
        let old = glGenLists(&mut ctx, 1);
        assert_eq!(glIsList(&mut ctx, old), 1);
        crate::gl::make_current_on(false, 1);

        let (started, second) = mpsc::channel();
        let (deleted, first_deleted) = mpsc::channel();
        *crate::gl::TEST_LAST_CONTEXT_DELETED.lock().unwrap() = Some(Box::new(move || {
            let (made, second_made) = mpsc::channel();
            let thread = guest_thread(move || {
                let mut ctx = context();
                ctx.thread_id = 2;
                crate::gl::create(64, 64);
                crate::gl::make_current_on(true, 2);
                let list = glGenLists(&mut ctx, 1);
                assert_eq!(glIsList(&mut ctx, list), 1);
                let _ = made.send(());
                first_deleted.recv_timeout(THREADS_LIMIT).unwrap();
                assert_eq!(
                    glIsList(&mut ctx, list),
                    1,
                    "the new context's list is gone"
                );
            });
            // Time for the second thread, which has to wait for this one.
            let _ = second_made.recv_timeout(std::time::Duration::from_secs(1));
            started.send(thread).unwrap();
        }));
        assert!(crate::gl::delete_context());
        deleted.send(()).unwrap();
        let thread = second.recv_timeout(THREADS_LIMIT).unwrap();
        assert!(thread.join().is_ok());
        assert!(crate::gl::live());
    });
}
