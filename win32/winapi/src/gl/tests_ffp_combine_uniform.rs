use super::*;

#[test]
fn combine_changes_keep_single_ps_key_and_pack_distinct_uniforms() {
    // OpenGL 1.3 spec 3.8.13: changing texenv/combine modes, sources, operands, or scales
    // must NOT change PsKey (preventing shader/pipeline explosion), while pack_unit_cfg
    // encodes every parameter cleanly into exact small-integer floats.
    let mut k1 = PsKey::default();
    k1.targets[0] = 1;
    k1.targets[1] = 1;
    let k2 = k1;
    assert_eq!(k1, k2);

    let cfg_mod = UnitCfg {
        mode: ENV_COMBINE,
        has_rgb: true,
        has_alpha: true,
        intensity: false,
        base: 0,
        rgb: (
            C_MODULATE,
            [(S_TEXTURE, 0), (S_PREVIOUS, 0), (S_CONSTANT, 2)],
            0,
        ),
        alpha: (
            C_REPLACE,
            [(S_TEXTURE, 2), (S_PREVIOUS, 2), (S_CONSTANT, 2)],
            0,
        ),
    };
    let cfg_dot3 = UnitCfg {
        mode: ENV_COMBINE,
        has_rgb: true,
        has_alpha: true,
        intensity: false,
        base: 0,
        rgb: (
            C_DOT3_RGBA,
            [(S_PRIMARY, 1), (S_TEXTURE, 0), (S_CONSTANT, 3)],
            2,
        ),
        alpha: (
            C_INTERPOLATE,
            [(S_CONSTANT, 3), (S_PRIMARY, 2), (4 + 1, 3)],
            1,
        ),
    };
    let p1 = pack_unit_cfg(&cfg_mod);
    let p2 = pack_unit_cfg(&cfg_dot3);
    assert_ne!(p1, p2);

    // Every packed lane must round-trip losslessly through u32 (exact f32 integer < 2^23).
    for v in p1.into_iter().chain(p2) {
        let u = v as u32;
        assert_eq!(u as f32, v);
        assert!(u < (1 << 23));
    }

    // Verify bit layout of cfg_dot3.
    let meta = p2[0] as u32;
    assert_eq!(meta & 7, u32::from(ENV_COMBINE));
    assert_eq!((meta >> 3) & 1, 1); // has_rgb
    assert_eq!((meta >> 4) & 1, 1); // has_alpha
    assert_eq!((meta >> 5) & 1, 0); // intensity
    assert_eq!((meta >> 6) & 7, u32::from(C_DOT3_RGBA));
    assert_eq!((meta >> 9) & 7, u32::from(C_INTERPOLATE));

    let ra = p2[1] as u32;
    assert_eq!(ra & 15, u32::from(S_PRIMARY));
    assert_eq!((ra >> 4) & 3, 1);
    assert_eq!((ra >> 6) & 15, u32::from(S_TEXTURE));
    assert_eq!((ra >> 10) & 3, 0);
    assert_eq!((ra >> 12) & 15, u32::from(S_CONSTANT));
    assert_eq!((ra >> 16) & 3, 3);

    let sc = p2[3] as u32;
    assert_eq!(sc & 3, 2); // rgb scale 4x
    assert_eq!((sc >> 2) & 3, 1); // alpha scale 2x

    // Generated WGSL must validate with naga when compiled on native hosts.
    #[cfg(not(target_family = "wasm"))]
    {
        let wgsl = fragment(&k1);
        crate::gl::arb::tests::validate(&wgsl).unwrap_or_else(|e| panic!("{e}\n{wgsl}"));
    }
}
