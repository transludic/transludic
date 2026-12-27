//! Tests for fixed-function fog on the compatibility front (A4-14).

use super::*;

#[test]
fn fog_state_errors_queries_and_wgsl_validate() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context();
    fresh();

    const GL_FOG: u32 = 0x0B60;
    const GL_FOG_DENSITY: u32 = 0x0B62;
    const GL_FOG_START: u32 = 0x0B63;
    const GL_FOG_END: u32 = 0x0B64;
    const GL_FOG_MODE: u32 = 0x0B65;
    const GL_FOG_COLOR: u32 = 0x0B66;
    const GL_LINEAR: u32 = 0x2601;
    const GL_EXP: u32 = 0x0800;
    const GL_EXP2: u32 = 0x0801;

    // Defaults (GL 1.1 spec table 6.8).
    assert_eq!(glIsEnabled(&mut ctx, GL_FOG), 0);
    assert_eq!(
        with(|f| get(f, GL_FOG_MODE)).flatten(),
        Some(vec![GL_EXP as f32])
    );
    assert_eq!(with(|f| get(f, GL_FOG_DENSITY)).flatten(), Some(vec![1.0]));
    assert_eq!(with(|f| get(f, GL_FOG_START)).flatten(), Some(vec![0.0]));
    assert_eq!(with(|f| get(f, GL_FOG_END)).flatten(), Some(vec![1.0]));

    glEnable(&mut ctx, GL_FOG);
    assert_eq!(glIsEnabled(&mut ctx, GL_FOG), 1);

    fog_values(GL_FOG_MODE, &[GL_LINEAR as f32]);
    fog_values(GL_FOG_START, &[2.0]);
    fog_values(GL_FOG_END, &[10.0]);
    fog_values(GL_FOG_DENSITY, &[0.5]);
    fog_values(GL_FOG_COLOR, &[-0.2, 0.5, 1.5, 0.25]);
    assert_eq!(glGetError(&mut ctx), 0);

    assert_eq!(
        with(|f| get(f, GL_FOG_MODE)).flatten(),
        Some(vec![GL_LINEAR as f32])
    );
    assert_eq!(with(|f| get(f, GL_FOG_START)).flatten(), Some(vec![2.0]));
    assert_eq!(with(|f| get(f, GL_FOG_END)).flatten(), Some(vec![10.0]));
    assert_eq!(with(|f| get(f, GL_FOG_DENSITY)).flatten(), Some(vec![0.5]));
    assert_eq!(
        with(|f| get(f, GL_FOG_COLOR)).flatten(),
        Some(vec![0.0, 0.5, 1.0, 0.25])
    );

    // GL_EXP2 accepted; bad mode -> GL_INVALID_ENUM; negative density -> GL_INVALID_VALUE.
    fog_values(GL_FOG_MODE, &[GL_EXP2 as f32]);
    assert_eq!(glGetError(&mut ctx), 0);
    fog_values(GL_FOG_MODE, &[0x1234 as f32]);
    assert_eq!(glGetError(&mut ctx), 0x0500);
    fog_values(GL_FOG_DENSITY, &[-0.1]);
    assert_eq!(glGetError(&mut ctx), 0x0501);
    assert_eq!(with(|f| get(f, GL_FOG_DENSITY)).flatten(), Some(vec![0.5]));

    // Generated VS and FS validate under naga: fog code only when fog is enabled.
    #[cfg(not(target_family = "wasm"))]
    {
        let vs_off = crate::gl::ffp::vertex(&crate::gl::ffp::VsKey::default());
        let fs_off = crate::gl::ffp::fragment(&crate::gl::ffp::PsKey::default());
        crate::gl::arb::tests::validate(&vs_off).unwrap_or_else(|e| panic!("{e}\n{vs_off}"));
        crate::gl::arb::tests::validate(&fs_off).unwrap_or_else(|e| panic!("{e}\n{fs_off}"));
        assert!(vs_off.contains("o.fog = 0.0;"));
        assert!(!fs_off.contains("vin.fog"));

        let vs_on = crate::gl::ffp::vertex(&crate::gl::ffp::VsKey {
            fog: true,
            ..Default::default()
        });
        let fs_on = crate::gl::ffp::fragment(&crate::gl::ffp::PsKey {
            fog: 1,
            ..Default::default()
        });
        crate::gl::arb::tests::validate(&vs_on).unwrap_or_else(|e| panic!("{e}\n{vs_on}"));
        crate::gl::arb::tests::validate(&fs_on).unwrap_or_else(|e| panic!("{e}\n{fs_on}"));
        assert!(vs_on.contains("o.fog = eye.z;"));
        assert!(fs_on.contains("abs(vin.fog)"));
    }
}
