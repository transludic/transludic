//! Tests for user clip planes (glClipPlane / GL_CLIP_PLANE0..5) on gl1 and compat (A4-06).

use super::front::{GL, Gl};
use super::render::Renderer;
use super::*;

#[test]
fn compat_clip_planes_transform_query_enable_and_wgsl() {
    let _g = crate::gl::exports::TEST_SERIAL
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context_with(0x10_0000);
    crate::gl::exports::fresh();
    crate::gl::make_current(true);
    struct Off;
    impl Drop for Off {
        fn drop(&mut self) {
            crate::gl::make_current(false);
        }
    }
    let _off = Off;

    const GL_MAX_CLIP_PLANES: u32 = 0x0D32;
    const GL_CLIP_PLANE0: u32 = 0x3000;
    const GL_CLIP_PLANE5: u32 = 0x3005;
    const BUF: u32 = 0x4000;

    glGetIntegerv(&mut ctx, GL_MAX_CLIP_PLANES, BUF);
    assert_eq!(ctx.memory.read::<i32>(BUF), 6);

    // Enable/disable planes 0 and 5.
    assert_eq!(glIsEnabled(&mut ctx, GL_CLIP_PLANE0), 0);
    glEnable(&mut ctx, GL_CLIP_PLANE0);
    glEnable(&mut ctx, GL_CLIP_PLANE5);
    assert_eq!(glIsEnabled(&mut ctx, GL_CLIP_PLANE0), 1);
    assert_eq!(glIsEnabled(&mut ctx, GL_CLIP_PLANE5), 1);

    // Specify plane with a translation in modelview: (1, 0, 0, 0) translated by (+2, 0, 0)
    // means eye-space plane is x - 2 >= 0, i.e. (1, 0, 0, -2).
    glMatrixMode(&mut ctx, 0x1700);
    glLoadIdentity(&mut ctx);
    glTranslatef(&mut ctx, 2.0, 0.0, 0.0);
    for (i, v) in [1.0f64, 0.0, 0.0, 0.0].iter().enumerate() {
        ctx.memory.write::<f64>(BUF + (i as u32) * 8, *v);
    }
    glClipPlane(&mut ctx, GL_CLIP_PLANE5, BUF);
    assert_eq!(glGetError(&mut ctx), 0);

    let out = BUF + 32;
    glGetClipPlane(&mut ctx, GL_CLIP_PLANE5, out);
    let got: [f64; 4] = std::array::from_fn(|i| ctx.memory.read::<f64>(out + (i as u32) * 8));
    assert!((got[0] - 1.0).abs() < 1e-5, "{got:?}");
    assert!(got[1].abs() < 1e-5, "{got:?}");
    assert!(got[2].abs() < 1e-5, "{got:?}");
    assert!((got[3] - (-2.0)).abs() < 1e-5, "{got:?}");

    // Out-of-range plane sets GL_INVALID_ENUM.
    glClipPlane(&mut ctx, GL_CLIP_PLANE0 + 6, BUF);
    assert_eq!(glGetError(&mut ctx), 0x0500);

    // Generated WGSL validates under naga: clip varying and test only when clip is enabled,
    // and secondary color c1 is never repurposed for eye position (K7).
    #[cfg(not(target_family = "wasm"))]
    {
        let vs_plain = crate::gl::ffp::vertex(&crate::gl::ffp::VsKey::default());
        let fs_plain = crate::gl::ffp::fragment(&crate::gl::ffp::PsKey::default());
        assert!(!fs_plain.contains("discard"));
        assert!(!vs_plain.contains("o.eye"));
        assert!(!fs_plain.contains("vin.eye"));

        let vs = crate::gl::ffp::vertex(&crate::gl::ffp::VsKey {
            clip: true,
            ..Default::default()
        });
        let fs = crate::gl::ffp::fragment(&crate::gl::ffp::PsKey {
            clip: true,
            ..Default::default()
        });
        crate::gl::arb::tests::validate(&vs).unwrap_or_else(|e| panic!("{e}\n{vs}"));
        crate::gl::arb::tests::validate(&fs).unwrap_or_else(|e| panic!("{e}\n{fs}"));
        assert!(vs.contains("@location(14) eye: vec4f"));
        assert!(vs.contains("o.c1 = vec4f(0.0);"));
        assert!(vs.contains("o.eye = eye;"));
        assert!(fs.contains("dot(vin.eye, D[pb +"));
    }
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn gl1_clip_plane_discards_negative_halfspace() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::gl1_clip_plane_discards_negative_halfspace"
        ),
        || {
            let Ok(glc) = super::egl::create() else {
                return;
            };
            let Ok(r) = Renderer::new(glc, 32, 32) else {
                return;
            };
            GL.with_borrow_mut(|g| *g = Some(Gl::new(r)));
            let mut ctx = crate::test_util::context_with(0x10_0000);
            const BUF: u32 = 0x4000;

            glClearColor(&mut ctx, 0.0, 0.0, 0.0, 1.0);
            glClear(&mut ctx, 0x4000);
            glMatrixMode(&mut ctx, 0x1701);
            glLoadIdentity(&mut ctx);
            glMatrixMode(&mut ctx, 0x1700);
            glLoadIdentity(&mut ctx);

            // Clip plane 0: x >= 0 (keeps right half x >= 0, clips left half x < 0).
            for (i, v) in [1.0f64, 0.0, 0.0, 0.0].iter().enumerate() {
                ctx.memory.write::<f64>(BUF + (i as u32) * 8, *v);
            }
            glClipPlane(&mut ctx, 0x3000, BUF);
            glEnable(&mut ctx, 0x3000);

            glColor4f(&mut ctx, 1.0, 0.0, 0.0, 1.0);
            glBegin(&mut ctx, 7); // GL_QUADS
            glVertex2f(&mut ctx, -1.0, -1.0);
            glVertex2f(&mut ctx, 1.0, -1.0);
            glVertex2f(&mut ctx, 1.0, 1.0);
            glVertex2f(&mut ctx, -1.0, 1.0);
            glEnd(&mut ctx);

            let read = |x: i32, y: i32| -> [u8; 4] {
                let mut px = [0u8; 4];
                GL.with_borrow_mut(|g| {
                    let g = g.as_mut().unwrap();
                    g.flush();
                    g.r.read_rect(x, y, 1, 1, &mut px);
                });
                px
            };
            assert_eq!(read(4, 16)[0], 0, "left half must be clipped");
            assert_eq!(read(24, 16)[0], 255, "right half must be drawn");
        },
    );
}
