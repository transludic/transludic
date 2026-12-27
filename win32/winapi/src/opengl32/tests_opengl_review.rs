//! Focused unit tests for OpenGL review blockers and nits.

use super::*;

struct CompatGuard;
impl Drop for CompatGuard {
    fn drop(&mut self) {
        crate::gl::make_current(false);
        list::reset();
    }
}

#[test]
fn get_tex_level_parameterfv_validates_level_and_checked_shr() {
    let _g = crate::gl::exports::TEST_SERIAL
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context_with(0x10_0000);
    crate::gl::exports::fresh();
    crate::gl::make_current(true);
    list::reset();
    let _guard = CompatGuard;

    const GL_TEXTURE_2D: u32 = 0x0DE1;
    const GL_RGBA: u32 = 0x1908;
    const GL_UNSIGNED_BYTE: u32 = 0x1401;
    const GL_TEXTURE_WIDTH: u32 = 0x1000;
    const GL_TEXTURE_HEIGHT: u32 = 0x1001;
    const PIXELS: u32 = 0x4000;
    const OUT: u32 = 0x8000;

    glTexImage2D(
        &mut ctx,
        GL_TEXTURE_2D,
        0,
        GL_RGBA as i32,
        16,
        8,
        0,
        GL_RGBA,
        GL_UNSIGNED_BYTE,
        PIXELS,
    );
    assert_eq!(glGetError(&mut ctx), 0);

    // Valid level 0 writes width/height as f32.
    glGetTexLevelParameterfv(&mut ctx, GL_TEXTURE_2D, 0, GL_TEXTURE_WIDTH, OUT);
    assert_eq!(glGetError(&mut ctx), 0);
    assert_eq!(ctx.memory.read::<f32>(OUT), 16.0);

    glGetTexLevelParameterfv(&mut ctx, GL_TEXTURE_2D, 0, GL_TEXTURE_HEIGHT, OUT);
    assert_eq!(glGetError(&mut ctx), 0);
    assert_eq!(ctx.memory.read::<f32>(OUT), 8.0);

    // Negative and out-of-range levels set GL_INVALID_VALUE and leave output untouched.
    for bad in [-1i32, -100, 32, 64, i32::MIN, i32::MAX] {
        ctx.memory.write::<f32>(OUT, -123.5);
        glGetTexLevelParameterfv(&mut ctx, GL_TEXTURE_2D, bad, GL_TEXTURE_WIDTH, OUT);
        assert_eq!(
            glGetError(&mut ctx),
            list::GL_INVALID_VALUE,
            "bad level {bad}"
        );
        assert_eq!(ctx.memory.read::<f32>(OUT), -123.5, "bad level {bad}");
    }

    // Direct call to level_parameter with shift >= 32 must not panic.
    let w = crate::gl::with(|f| f.level_parameter(GL_TEXTURE_2D, 64, GL_TEXTURE_WIDTH));
    assert_eq!(w, Some(1));
}

#[test]
fn no_current_context_call_registers_faked_divergence() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::no_current_context_call_registers_faked_divergence"
        ),
        || {
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x10000);
            let mut ctx = crate::test_util::context_with(0x40000);

            let h = contexts::create();
            assert_ne!(h, 0);
            assert!(contexts::make_current(h));
            assert!(contexts::release());

            // Calling a GL command with no context current reports the divergence via faked!.
            glEnable(&mut ctx, 0x0DE1);
            let snap = crate::faked::snapshot();
            assert!(
                snap.iter().any(|(_k, area, what, n)| {
                    *area == "opengl32"
                        && what.starts_with("GL call with no context current")
                        && *n > 0
                }),
                "expected no-current-context divergence in faked snapshot"
            );
            contexts::delete(h);
        },
    );
}

#[test]
fn draw_pixels_resize_forgets_old_bind_group_and_handles_inverted_depth_range() {
    let _g = crate::gl::exports::TEST_SERIAL
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context_with(0x10_0000);
    crate::gl::exports::fresh();
    crate::gl::make_current(true);
    list::reset();
    let _guard = CompatGuard;

    const BUF: u32 = 0x4000;
    const GL_RGBA: u32 = 0x1908;
    const GL_UNSIGNED_BYTE: u32 = 0x1401;

    glDepthRange(&mut ctx, 1.0, 0.0);
    glRasterPos3f(&mut ctx, 0.0, 0.0, 0.5);
    assert_eq!(
        crate::gl::with(|f| f.st.raster_pos[2]),
        Some(0.25),
        "inverted depth range maps z=0.5 to 0.25"
    );

    let bg0 = crate::gl::with(|f| f.bind_group_count()).unwrap_or(0);
    glDrawPixels(&mut ctx, 2, 2, GL_RGBA, GL_UNSIGNED_BYTE, BUF);
    assert_eq!(glGetError(&mut ctx), 0);
    let bg1 = crate::gl::with(|f| f.bind_group_count()).unwrap_or(0);
    assert_eq!(bg1, bg0 + 1);

    // Viewport depth range is [0, 1] so gl_pos maps rz directly even when near > far.
    let vp = crate::gl::with(|f| f.cur_viewport()).flatten();
    assert_eq!(
        vp.map(|v| (f32::from_bits(v[4]), f32::from_bits(v[5]))),
        Some((0.0, 1.0))
    );

    // Resizing pixels_tex must forget the old view's bind group instead of leaking it.
    glDrawPixels(&mut ctx, 4, 4, GL_RGBA, GL_UNSIGNED_BYTE, BUF);
    assert_eq!(glGetError(&mut ctx), 0);
    assert_eq!(crate::gl::with(|f| f.bind_group_count()).unwrap_or(0), bg1);

    glDrawPixels(&mut ctx, 6, 6, GL_RGBA, GL_UNSIGNED_BYTE, BUF);
    assert_eq!(glGetError(&mut ctx), 0);
    assert_eq!(crate::gl::with(|f| f.bind_group_count()).unwrap_or(0), bg1);
}

#[test]
fn snapshot_draw_caps_huge_guest_counts() {
    let _g = crate::gl::exports::TEST_SERIAL
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context_with(0x10_0000);
    crate::gl::exports::fresh();
    crate::gl::make_current(true);
    list::reset();
    let _guard = CompatGuard;

    const HUGE: u32 = (1 << 22) + 1;
    const GL_UNSIGNED_BYTE: u32 = 0x1401;
    const GL_UNSIGNED_SHORT: u32 = 0x1403;

    glEnableClientState(&mut ctx, 0x8074); // GL_VERTEX_ARRAY
    glVertexPointer(&mut ctx, 2, 0x1406, 0, 0x4000);

    assert!(
        crate::gl::exports::snapshot_list_arrays(&ctx, 4, 0, HUGE)
            .unwrap()
            .is_empty()
    );
    assert!(
        crate::gl::exports::snapshot_list_arrays(&ctx, 4, 0, i32::MAX as u32)
            .unwrap()
            .is_empty()
    );
    assert!(
        crate::gl::exports::snapshot_list_elements(&ctx, 4, HUGE, GL_UNSIGNED_BYTE, 0x4000)
            .unwrap()
            .is_empty()
    );
    assert!(
        crate::gl::exports::snapshot_list_elements(
            &ctx,
            4,
            i32::MAX as u32,
            GL_UNSIGNED_SHORT,
            0x4000
        )
        .unwrap()
        .is_empty()
    );
}

#[test]
fn compat_single_error_flag_first_error_wins() {
    let _g = crate::gl::exports::TEST_SERIAL
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context_with(0x10_0000);
    crate::gl::exports::fresh();
    crate::gl::make_current(true);
    list::reset();
    let _guard = CompatGuard;

    // K16: OpenGL 1.5 spec 2.5 / Mesa single error flag — first error wins and clears on read.
    list::error(list::GL_INVALID_OPERATION);
    crate::gl::with(|f| f.set_error(list::GL_INVALID_VALUE));
    assert_eq!(glGetError(&mut ctx), list::GL_INVALID_OPERATION);
    assert_eq!(glGetError(&mut ctx), 0);

    // Reverse order: gl::Front error set first, list::error second -> first error still wins.
    crate::gl::with(|f| f.set_error(list::GL_INVALID_VALUE));
    list::error(list::GL_INVALID_OPERATION);
    assert_eq!(glGetError(&mut ctx), list::GL_INVALID_VALUE);
    assert_eq!(glGetError(&mut ctx), 0);
}

#[test]
fn ffp_fragment_swizzles_texs_for_crossbar() {
    let mut pk = crate::gl::ffp::PsKey::default();
    pk.units[0] = crate::gl::ffp::Unit {
        target: 1,
        mode: crate::gl::ffp::ENV_REPLACE,
        has_rgb: true,
        has_alpha: true,
        base: 3, // LUMINANCE
        ..Default::default()
    };
    pk.units[1] = crate::gl::ffp::Unit {
        target: 1,
        mode: crate::gl::ffp::ENV_COMBINE,
        has_rgb: true,
        has_alpha: true,
        base: 5, // INTENSITY
        rgb: (crate::gl::ffp::C_REPLACE, [(4, 0), (0, 0), (0, 0)], 0),
        alpha: (crate::gl::ffp::C_REPLACE, [(4 + 1, 2), (0, 0), (0, 0)], 0),
        ..Default::default()
    };
    let wgsl = crate::gl::ffp::fragment(&pk);

    let s0 = wgsl.find("let tex0 = vec4f(raw0.rrr, 1.0);");
    let s1 = wgsl.find("let tex1 = vec4f(raw1.r);");
    let a0 = wgsl.find("prev = saturate(");
    assert!(
        s0.is_some() && s1.is_some() && a0.is_some(),
        "missing crossbar swizzle in WGSL:\n{wgsl}"
    );
    assert!(s0 < a0 && s1 < a0, "swizzle must precede unit application");
    #[cfg(not(target_family = "wasm"))]
    {
        crate::gl::arb::tests::validate(&wgsl).unwrap_or_else(|e| panic!("{e}\n{wgsl}"));
    }
}

#[test]
fn multidraw_sets_compat_error_on_negative_counts() {
    let _g = crate::gl::exports::TEST_SERIAL
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context_with(0x40000);
    crate::gl::exports::fresh();
    crate::gl::make_current(true);
    list::reset();
    let _guard = CompatGuard;

    crate::gl::exports::glMultiDrawArrays(&mut ctx, 4, 0, 0, (-1i32) as u32);
    assert_eq!(glGetError(&mut ctx), list::GL_INVALID_VALUE);

    crate::gl::exports::glMultiDrawElements(&mut ctx, 4, 0, 0x1405, 0, (-1i32) as u32);
    assert_eq!(glGetError(&mut ctx), list::GL_INVALID_VALUE);

    // Negative element count inside the counts array sets GL_INVALID_VALUE on compat.
    ctx.memory.write::<i32>(0x4000, 0);
    ctx.memory.write::<i32>(0x4010, -5);
    crate::gl::exports::glMultiDrawArrays(&mut ctx, 4, 0x4000, 0x4010, 1);
    assert_eq!(glGetError(&mut ctx), list::GL_INVALID_VALUE);

    ctx.memory.write::<i32>(0x4000, -3);
    ctx.memory.write::<u32>(0x4010, 0x5000);
    crate::gl::exports::glMultiDrawElements(&mut ctx, 4, 0x4000, 0x1405, 0x4010, 1);
    assert_eq!(glGetError(&mut ctx), list::GL_INVALID_VALUE);
}

#[test]
fn k15_k21_k22_k28_k29_k31_compat_validation_and_faked_sites() {
    let _g = crate::gl::exports::TEST_SERIAL
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context_with(0x10_0000);
    crate::gl::exports::fresh();
    crate::gl::make_current(true);
    list::reset();
    let _guard = CompatGuard;

    const OUT: u32 = 0x4000;
    const GL_TEXTURE_2D: u32 = 0x0DE1;

    // K15: GL 1.5 glGetTexParameterfv/iv enums accepted on compat with spec defaults.
    let gl15_defaults: &[(u32, f32)] = &[
        (0x813A, -1000.0),       // GL_TEXTURE_MIN_LOD
        (0x813B, 1000.0),        // GL_TEXTURE_MAX_LOD
        (0x813C, 0.0),           // GL_TEXTURE_BASE_LEVEL
        (0x8191, 0.0),           // GL_GENERATE_MIPMAP
        (0x8501, 0.0),           // GL_TEXTURE_LOD_BIAS
        (0x884B, 0x1909 as f32), // GL_DEPTH_TEXTURE_MODE (GL_LUMINANCE)
        (0x884C, 0.0),           // GL_TEXTURE_COMPARE_MODE (GL_NONE)
        (0x884D, 0x0203 as f32), // GL_TEXTURE_COMPARE_FUNC (GL_LEQUAL)
    ];
    for &(pname, expected) in gl15_defaults {
        compat::glGetTexParameterfv(&mut ctx, GL_TEXTURE_2D, pname, OUT);
        assert_eq!(
            glGetError(&mut ctx),
            0,
            "compat GetTexParameterfv {pname:#x}"
        );
        assert_eq!(ctx.memory.read::<f32>(OUT), expected, "pname {pname:#x}");
        glGetTexParameteriv(&mut ctx, GL_TEXTURE_2D, pname, OUT);
        assert_eq!(
            glGetError(&mut ctx),
            0,
            "compat GetTexParameteriv {pname:#x}"
        );
        assert_eq!(
            ctx.memory.read::<i32>(OUT),
            expected as i32,
            "iv pname {pname:#x}"
        );
    }
    // Setting and reading back GL_TEXTURE_LOD_BIAS & GL_TEXTURE_BASE_LEVEL works.
    glTexParameterf(&mut ctx, GL_TEXTURE_2D, 0x8501, 1.5);
    glTexParameteri(&mut ctx, GL_TEXTURE_2D, 0x813C, 2);
    compat::glGetTexParameterfv(&mut ctx, GL_TEXTURE_2D, 0x8501, OUT);
    assert_eq!(ctx.memory.read::<f32>(OUT), 1.5);
    glGetTexParameteriv(&mut ctx, GL_TEXTURE_2D, 0x813C, OUT);
    assert_eq!(ctx.memory.read::<i32>(OUT), 2);

    // On GL 1.x front (compat inactive), GL 1.5 enums still return GL_INVALID_ENUM.
    crate::gl::make_current(false);
    compat::glGetTexParameterfv(&mut ctx, GL_TEXTURE_2D, 0x813A, OUT);
    assert_eq!(list::take_error(), list::GL_INVALID_ENUM);
    glGetTexParameteriv(&mut ctx, GL_TEXTURE_2D, 0x884C, OUT);
    assert_eq!(list::take_error(), list::GL_INVALID_ENUM);
    crate::gl::make_current(true);

    // K21: negative count raises GL_INVALID_VALUE without overflowing/panicking.
    let neg = (-1i32) as u32;
    crate::gl::exports::glDeleteTextures(&mut ctx, neg, OUT);
    assert_eq!(glGetError(&mut ctx), list::GL_INVALID_VALUE);
    assert_eq!(
        crate::gl::exports::glAreTexturesResident(&mut ctx, neg, OUT, OUT),
        0
    );
    assert_eq!(glGetError(&mut ctx), list::GL_INVALID_VALUE);
    crate::gl::exports::glDeleteBuffersARB(&mut ctx, neg, OUT);
    assert_eq!(glGetError(&mut ctx), list::GL_INVALID_VALUE);
    crate::gl::exports::glDeleteProgramsARB(&mut ctx, neg, OUT);
    assert_eq!(glGetError(&mut ctx), list::GL_INVALID_VALUE);

    // K22: non-GL_FILL glPolygonMode registers faked!.
    glPolygonMode(&mut ctx, 0x0408, 0x1B01); // GL_LINE
    assert!(
        crate::faked::snapshot().iter().any(|(_, area, what, n)| {
            *area == "gl" && what.contains("glPolygonMode") && *n > 0
        })
    );

    // K29: glGetPointerv for index/edge/selection/feedback on compat registers faked!.
    for pname in [0x8091u32, 0x8093, 0x0DF0, 0x0DF3] {
        compat::glGetPointerv(&mut ctx, pname, OUT);
        assert_eq!(glGetError(&mut ctx), 0);
        assert_eq!(ctx.memory.read::<u32>(OUT), 0);
    }
    assert!(crate::faked::snapshot().iter().any(|(_, area, what, n)| {
        *area == "opengl32" && what.contains("glGetPointerv index/edge-flag") && *n > 0
    }));

    // K31: GL_FOG_COORD_SRC accepts GL_FRAGMENT_DEPTH (0x8452) and GL_FOG_COORD (0x8451) only.
    glFogi(&mut ctx, 0x8450, 0x8452);
    assert_eq!(glGetError(&mut ctx), 0);
    glFogi(&mut ctx, 0x8450, 0x8451);
    assert_eq!(glGetError(&mut ctx), 0);
    glFogi(&mut ctx, 0x8450, 0x1234);
    assert_eq!(glGetError(&mut ctx), list::GL_INVALID_ENUM);

    // Y2 (replaces K28 on compat): two compat contexts on two threads succeed on
    // wglMakeCurrent and wglDeleteContext, logging `faked!` when both threads hold it at once.
    crate::gl::create(64, 64);
    ctx.thread_id = 1;
    assert!(wglMakeCurrent(&mut ctx, 1, HGLRC));
    ctx.thread_id = 2;
    assert!(
        wglMakeCurrent(&mut ctx, 1, HGLRC),
        "second compat context on another thread must succeed"
    );
    assert!(crate::faked::snapshot().iter().any(|(_, area, what, n)| {
        *area == "gl" && what.contains("current on multiple threads") && *n > 0
    }));
    assert!(
        wglDeleteContext(&mut ctx, HGLRC),
        "wglDeleteContext of second compat context on another thread must succeed"
    );
    ctx.thread_id = 1;
    assert!(wglMakeCurrent(&mut ctx, 0, 0));
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn gl1_context_owner_released_on_thread_exit_and_terminate() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::gl1_context_owner_released_on_thread_exit_and_terminate"
        ),
        || {
            use crate::Ptr;
            use crate::kernel32::{
                CloseHandle, CreateEventA, SetEvent, TerminateThread, WaitForSingleObject,
                init_state, lock,
            };
            use std::sync::atomic::{AtomicU32, Ordering};

            let mut ctx = crate::test_util::context();
            init_state(0x40_0000, 0..0);
            let main_tid = ctx.thread_id;

            // 1. Thread exits normally without calling wglMakeCurrent(NULL, NULL) (Y3).
            let ev_held = CreateEventA(&mut ctx, Ptr::new(0), true, false, Ptr::new(0));
            let ev_go = CreateEventA(&mut ctx, Ptr::new(0), true, false, Ptr::new(0));
            static H1: AtomicU32 = AtomicU32::new(0);
            let (t1, _) = lock().create_thread(&mut ctx, "gl1-exit".into(), false, move |ctx| {
                let h = contexts::create();
                assert!(contexts::make_current_on(h, ctx.thread_id));
                H1.store(h, Ordering::Release);
                SetEvent(ctx, ev_held);
                WaitForSingleObject(ctx, ev_go, 5000);
                // Intentionally return WITHOUT releasing the context!
            });
            assert_eq!(WaitForSingleObject(&mut ctx, ev_held, 5000), 0);
            let h1 = H1.load(Ordering::Acquire);
            assert_ne!(h1, 0);
            assert!(
                contexts::owner_conflict(h1, main_tid),
                "context held by live worker must report owner conflict"
            );
            assert!(!wglMakeCurrent(&mut ctx, 1, h1));
            assert_eq!(crate::kernel32::last_error(), 170); // ERROR_BUSY
            SetEvent(&mut ctx, ev_go);
            assert_eq!(WaitForSingleObject(&mut ctx, t1, 5000), 0);
            assert!(
                !contexts::owner_conflict(h1, main_tid),
                "exiting thread must release GL 1.x context ownership (Y3)"
            );
            CloseHandle(&mut ctx, t1);
            CloseHandle(&mut ctx, ev_held);
            CloseHandle(&mut ctx, ev_go);

            // 2. Thread terminated via TerminateThread while holding a GL 1.x context (Y3).
            let ev_held2 = CreateEventA(&mut ctx, Ptr::new(0), true, false, Ptr::new(0));
            let ev_forever = CreateEventA(&mut ctx, Ptr::new(0), true, false, Ptr::new(0));
            static H2: AtomicU32 = AtomicU32::new(0);
            let (t2, _) = lock().create_thread(&mut ctx, "gl1-term".into(), false, move |ctx| {
                let h = contexts::create();
                assert!(contexts::make_current_on(h, ctx.thread_id));
                H2.store(h, Ordering::Release);
                SetEvent(ctx, ev_held2);
                WaitForSingleObject(ctx, ev_forever, 60_000);
            });
            assert_eq!(WaitForSingleObject(&mut ctx, ev_held2, 5000), 0);
            let h2 = H2.load(Ordering::Acquire);
            assert_ne!(h2, 0);
            assert!(contexts::owner_conflict(h2, main_tid));
            assert!(TerminateThread(&mut ctx, t2, 1));
            assert!(
                !contexts::owner_conflict(h2, main_tid),
                "TerminateThread must release GL 1.x context ownership (Y3)"
            );
            CloseHandle(&mut ctx, t2);
            CloseHandle(&mut ctx, ev_held2);
            CloseHandle(&mut ctx, ev_forever);
        },
    );
}
