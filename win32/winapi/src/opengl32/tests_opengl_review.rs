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
fn get_error_returns_list_error_without_clearing_gl_error() {
    let _g = crate::gl::exports::TEST_SERIAL
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context_with(0x10_0000);
    crate::gl::exports::fresh();
    crate::gl::make_current(true);
    list::reset();
    let _guard = CompatGuard;

    list::error(list::GL_INVALID_OPERATION);
    crate::gl::with(|f| f.set_error(list::GL_INVALID_VALUE));

    // First glGetError drains list's error and leaves gl's error intact for the next call.
    assert_eq!(glGetError(&mut ctx), list::GL_INVALID_OPERATION);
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
fn multidraw_routes_errors_to_list_when_compat_inactive() {
    let _g = crate::gl::exports::TEST_SERIAL
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context_with(0x40000);
    crate::gl::make_current(false);
    list::reset();

    crate::gl::exports::glMultiDrawArrays(&mut ctx, 4, 0, 0, (-1i32) as u32);
    assert_eq!(list::take_error(), list::GL_INVALID_VALUE);

    crate::gl::exports::glMultiDrawElements(&mut ctx, 4, 0, 0x1405, 0, (-1i32) as u32);
    assert_eq!(list::take_error(), list::GL_INVALID_VALUE);

    // Negative element count inside the counts array also sets list error.
    ctx.memory.write::<i32>(0x4000, 0);
    ctx.memory.write::<i32>(0x4010, -5);
    crate::gl::exports::glMultiDrawArrays(&mut ctx, 4, 0x4000, 0x4010, 1);
    assert_eq!(list::take_error(), list::GL_INVALID_VALUE);

    ctx.memory.write::<i32>(0x4000, -3);
    ctx.memory.write::<u32>(0x4010, 0x5000);
    crate::gl::exports::glMultiDrawElements(&mut ctx, 4, 0x4000, 0x1405, 0x4010, 1);
    assert_eq!(list::take_error(), list::GL_INVALID_VALUE);
}
