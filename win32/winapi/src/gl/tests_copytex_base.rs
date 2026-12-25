//! Tests for glCopyTexImage2D base-format swizzle and legacy 1..=4 validation (A4-04).

use super::super::ffp;
use super::*;

#[test]
fn copyteximage_rejects_1_to_4_and_swizzles_base_format() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context();
    fresh();

    // GL 1.1 spec 3.8.2: internalformat 1..=4 is GL_INVALID_ENUM for glCopyTexImage2D.
    for fmt in 1..=4u32 {
        glCopyTexImage2D(&mut ctx, e::TEXTURE_2D, 0, fmt, 0, 0, 4, 4, 0);
        assert_eq!(glGetError(&mut ctx), 0x0500, "internalformat {fmt}");
    }

    // pack_unit_cfg encodes base format code in bits 12..14 and WGSL validates.
    let p_int = ffp::pack_unit_cfg(&ffp::UnitCfg {
        mode: ffp::ENV_REPLACE,
        has_rgb: true,
        has_alpha: true,
        intensity: true,
        base: 5,
        ..Default::default()
    });
    assert_eq!(((p_int[0] as u32) >> 12) & 7, 5);
    #[cfg(not(target_family = "wasm"))]
    {
        let mut pk = ffp::PsKey::default();
        pk.targets[0] = 1;
        let fs = ffp::fragment(&pk);
        crate::gl::arb::tests::validate(&fs).unwrap_or_else(|e| panic!("{e}\n{fs}"));
        assert!(fs.contains("if (base == 5u)"));
    }
}
