//! The retro review's compat-front bugs (issues 0867, 0868, 0872, 0873 and the review's
//! follow-ups), each against Mesa or the GL spec.

use super::*;

/// Retro-review issue 0873: the scalar glTexEnv forms on GL_TEXTURE_ENV_COLOR take (param, 0,
/// 0, 0) as Mesa's _mesa_TexEnvf/i (they panicked indexing a one-element slice); glAlphaFunc
/// outside GL_NEVER..GL_ALWAYS is GL_INVALID_ENUM (Mesa _mesa_AlphaFunc) and a mip level past
/// the last is GL_INVALID_VALUE (Mesa _mesa_legal_texture_level), not a subtraction or shift
/// overflow.
#[cfg(test)]
mod retro_0873_tests {
    use super::*;

    use crate::gl::exports::TEST_SERIAL as SERIAL;

    #[test]
    fn scalar_env_color_alpha_func_and_levels() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut ctx = crate::test_util::context();
        let ctx = &mut ctx;
        fresh();
        with(|f| f.error = 0);
        glTexEnvf(ctx, 0x2300, 0x2201, 0.5);
        assert_eq!(
            with(|f| f.st.units[f.st.active].env.color),
            Some([0.5, 0., 0., 0.])
        );
        glTexEnvi(ctx, 0x2300, 0x2201, 1);
        assert_eq!(
            with(|f| f.st.units[f.st.active].env.color),
            Some([1., 0., 0., 0.])
        );
        assert_eq!(glGetError(ctx), 0);

        let before = with(|f| f.st.alpha_func);
        glAlphaFunc(ctx, 0, 0.5);
        assert_eq!(glGetError(ctx), 0x0500);
        assert_eq!(with(|f| f.st.alpha_func), before);
        glAlphaFunc(ctx, 0x0204, 0.5); // GL_GREATER
        assert_eq!(glGetError(ctx), 0);

        glBindTexture(ctx, 0x0de1, 3);
        glTexImage2D(ctx, 0x0de1, 40, 0x1908, 1, 1, 0, 0x1908, 0x1401, 0);
        assert_eq!(glGetError(ctx), 0x0501);
        glTexImage2D(
            ctx,
            0x0de1,
            crate::gl::MAX_LEVEL + 1,
            0x1908,
            1,
            1,
            0,
            0x1908,
            0x1401,
            0,
        );
        assert_eq!(glGetError(ctx), 0x0501);
        glGetTexLevelParameteriv(ctx, 0x0de1, 40, 0x1000, 0x4000);
        assert_eq!(glGetError(ctx), 0x0501);
    }
}

/// Retro-review issues 0868 and 0872: glGen* never hands out a name the program bound itself
/// (Mesa _mesa_HashFindFreeKeyBlock), and every wglCreateContext is a new context sharing
/// nothing, at the same size too (its state and objects went only on a size change).
#[cfg(test)]
mod retro_0868_0872_tests {
    use super::*;

    use crate::gl::exports::TEST_SERIAL as SERIAL;

    #[test]
    fn gen_skips_bound_names_and_create_resets() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut ctx = crate::test_util::context();
        let ctx = &mut ctx;
        fresh();
        glBindTexture(ctx, 0x0de1, 1);
        glBindBufferARB(ctx, 0x8892, 2);
        glBindProgramARB(ctx, e::VERTEX_PROGRAM, 3);
        let at = 0x4000;
        glGenTextures(ctx, 3, at);
        let names: Vec<u32> = (0..3).map(|i| ctx.memory.read::<u32>(at + 4 * i)).collect();
        for n in &names {
            assert!(![0, 1, 2, 3].contains(n), "{names:?}");
        }
        glGenTextures(ctx, (-1i32) as u32, at);
        assert_eq!(glGetError(ctx), 0x0501);

        // Deleted and made again at the same size: a new context all the same.
        glEnable(ctx, 0x0bc0); // GL_ALPHA_TEST
        crate::gl::delete_context();
        crate::gl::create(64, 64);
        assert_eq!(
            with(|f| (f.st.alpha_test, f.textures.len())),
            Some((false, 0))
        );
        // A second live context shares the first's (one front end), so nothing goes.
        glBindTexture(ctx, 0x0de1, 4);
        crate::gl::create(64, 64);
        assert_eq!(with(|f| f.textures.contains_key(&4)), Some(true));
        glGenTextures(ctx, 1, at);
        assert_eq!(ctx.memory.read::<u32>(at), 1);
    }
}

/// Retro-review issue 0867: client arrays past guest memory are reported, not sliced raw (a
/// bad pointer panicked the host): glDrawElements draws nothing, a vertex array reads zeros.
#[cfg(test)]
mod retro_0867_tests {
    use super::*;

    use crate::gl::exports::TEST_SERIAL as SERIAL;

    #[test]
    fn client_arrays_past_guest_memory() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut ctx = crate::test_util::context();
        let ctx = &mut ctx;
        fresh();
        let bad = 0xffff_ff00;
        glVertexPointer(ctx, 3, 0x1406, 0, bad);
        glEnableClientState(ctx, 0x8074); // GL_VERTEX_ARRAY
        glDrawArrays(ctx, 0x0004, 0, 3);
        glDrawElements(ctx, 0x0004, 3, 0x1403, bad); // GL_UNSIGNED_SHORT
        glDisableClientState(ctx, 0x8074);
    }
}

/// Review of the retro fixes: a buffer range past the buffer (or past 2^32) is
/// GL_INVALID_VALUE (Mesa buffer_object_subdata_range_good); a negative count or first is
/// GL_INVALID_VALUE (Mesa _mesa_validate_DrawArrays/DrawElements); glGenTextures into an array
/// past guest memory stops there instead of building n names on the host.
#[cfg(test)]
mod retro_review_tests {
    use super::*;
    use crate::gl::exports::TEST_SERIAL as SERIAL;

    #[test]
    fn ranges_counts_and_gen_arrays() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut ctx = crate::test_util::context();
        let ctx = &mut ctx;
        fresh();
        let src = 0x4000;
        glBindBufferARB(ctx, 0x8892, 5); // GL_ARRAY_BUFFER
        glBufferDataARB(ctx, 0x8892, 16, 0, 0x88e4); // GL_STATIC_DRAW
        assert_eq!(glGetError(ctx), 0);
        glBufferSubDataARB(ctx, 0x8892, 8, 16, src);
        assert_eq!(glGetError(ctx), 0x0501);
        glBufferSubDataARB(ctx, 0x8892, 0xffff_fff0, 0x20, src);
        assert_eq!(glGetError(ctx), 0x0501);
        glBufferSubDataARB(ctx, 0x8892, 8, 8, src);
        assert_eq!(glGetError(ctx), 0);
        glGetBufferSubDataARB(ctx, 0x8892, 12, 8, src);
        assert_eq!(glGetError(ctx), 0x0501);

        glDrawArrays(ctx, 0x0004, 0, (-3i32) as u32);
        assert_eq!(glGetError(ctx), 0x0501);
        glDrawArrays(ctx, 0x0004, (-1i32) as u32, 3);
        assert_eq!(glGetError(ctx), 0x0501);
        glDrawElements(ctx, 0x0004, (-3i32) as u32, 0x1401, src);
        assert_eq!(glGetError(ctx), 0x0501);

        // 0x7fffffff names into the last 8 bytes of guest memory: two written, then it stops.
        let end = ctx.memory.bytes.len() as u32;
        glGenTextures(ctx, 0x7fff_ffff, end - 8);
        assert_eq!(glGetError(ctx), 0);
        assert_ne!(ctx.memory.read::<u32>(end - 4), 0);
    }
}

/// The second review of the 0872 fix: a second live context at another size keeps the live
/// one's objects; wglDeleteContext validates the compat handle (Wine: dlls/opengl32/wgl.c
/// wglDeleteContext, ERROR_INVALID_HANDLE) and releases a deleted current context;
/// SDL_GL_DeleteContext deletes; a refused core version counts no context, and a core version
/// with the compat front no longer panics.
#[cfg(test)]
mod retro_context_tests {
    use super::*;

    use crate::gl::exports::TEST_SERIAL as SERIAL;

    const HGLRC: u32 = 0x6c_0001;

    #[test]
    fn second_live_context_at_another_size_keeps_objects() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut ctx = crate::test_util::context();
        let ctx = &mut ctx;
        fresh();
        glBindTexture(ctx, 0x0de1, 4);
        glEnable(ctx, 0x0bc0); // GL_ALPHA_TEST
        crate::gl::create(32, 32);
        assert_eq!(
            with(|f| (f.textures.contains_key(&4), f.st.alpha_test, f.size())),
            Some((true, true, (32, 32)))
        );
    }

    #[test]
    fn compat_delete_validates_and_releases() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut ctx = crate::test_util::context();
        let ctx = &mut ctx;
        fresh();
        crate::gl::make_current(true);
        assert!(crate::gl::active());
        assert!(crate::opengl32::wglDeleteContext(ctx, HGLRC));
        assert!(
            !crate::gl::active(),
            "the deleted current context is released"
        );
        // A second delete: the handle isn't a context any more.
        crate::kernel32::set_last_error(0);
        assert!(!crate::opengl32::wglDeleteContext(ctx, HGLRC));
        assert_eq!(crate::kernel32::last_error(), 6); // ERROR_INVALID_HANDLE
        crate::kernel32::set_last_error(0);
        assert!(!crate::opengl32::wglMakeCurrent(ctx, 0x1234, HGLRC));
        assert_eq!(crate::kernel32::last_error(), 6);
        assert!(!crate::gl::active());
    }

    #[test]
    fn sdl_delete_context_deletes() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut ctx = crate::test_util::context();
        fresh();
        assert!(crate::gl::live());
        crate::sdl2::SDL_GL_DeleteContext(&mut ctx, HGLRC);
        assert!(!crate::gl::live());
    }

    /// Indices spanning 0..=0xffffffff are 1 << 32 vertices: skipped (the u32 count wrapped
    /// to 0 and divided by it).
    #[test]
    fn indices_spanning_every_u32_are_skipped() {
        let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut ctx = crate::test_util::context();
        let ctx = &mut ctx;
        fresh();
        glVertexPointer(ctx, 3, 0x1406, 0, 0x2000);
        glEnableClientState(ctx, 0x8074); // GL_VERTEX_ARRAY
        let ix = 0x3000;
        ctx.memory.write::<u32>(ix, 0);
        ctx.memory.write::<u32>(ix + 4, u32::MAX);
        let draws = with(|f| f.draws);
        glDrawElements(ctx, 0x0000, 2, 0x1405, ix); // GL_POINTS, GL_UNSIGNED_INT
        // A count past the cap is skipped before anything is sized by it.
        glDrawArrays(ctx, 0x0002, 0, 1 << 30); // GL_LINE_LOOP
        glDisableClientState(ctx, 0x8074);
        assert_eq!(with(|f| f.draws), draws);
    }

    #[test]
    fn core_versions_with_the_compat_front() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::core_versions_with_the_compat_front"),
            || {
                // SAFETY: the child process runs this one test, on one thread.
                unsafe { envvar::set_var("THESEUS_GL", "compat") };
                let mut ctx = crate::test_util::context();
                crate::user32::create_host_window("t", 64, 64);
                // Past 4.6: refused before any context is made.
                assert_eq!(
                    crate::opengl32_core::create_context(&mut ctx, None, 5, 0),
                    0
                );
                assert!(!crate::gl::live());
                // 3.3 on the compat front: its context (it panicked on the GL 1.x renderer).
                assert_eq!(
                    crate::opengl32_core::create_context(&mut ctx, None, 3, 3),
                    HGLRC
                );
                assert!(crate::gl::live());
            },
        );
    }
}
