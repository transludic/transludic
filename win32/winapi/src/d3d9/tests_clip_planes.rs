//! Unit tests for GLSL user clip planes (`SetClipPlane`, `D3DRS_CLIPPLANEENABLE`) across
//! fixed-function and programmable shaders, plus WGSL parity checks.

use super::{ffp, ffp_wgsl, glsl, shader, wgsl};

#[test]
fn glsl_clip_vec4s_matches_wgsl() {
    for mask in 0..=0x3fu8 {
        assert_eq!(
            glsl::clip_vec4s(mask) as usize,
            wgsl::clip_vec4s(mask),
            "mask={mask:#x}"
        );
    }
    assert_eq!(glsl::clip_vec4s(0), 0);
    assert_eq!(glsl::clip_vec4s(0x01), 1);
    assert_eq!(glsl::clip_vec4s(0x0f), 1);
    assert_eq!(glsl::clip_vec4s(0x10), 2);
    assert_eq!(glsl::clip_vec4s(0x3f), 2);
}

#[test]
fn ffp_clip_planes_glsl_and_wgsl_parity() {
    // Planes 0 and 4 enabled -> 2 clip distance vec4s (d3d_cd0, d3d_cd1).
    let mask = (1u8 << 0) | (1u8 << 4);
    let vs_key = ffp::VsKey {
        clip: mask,
        ..Default::default()
    };
    let g_vs = ffp::vertex(&vs_key);
    assert!(g_vs.contains("uniform vec4 u_clip_planes[6];"), "{g_vs}");
    assert!(g_vs.contains("out vec4 d3d_cd0;"), "{g_vs}");
    assert!(g_vs.contains("out vec4 d3d_cd1;"), "{g_vs}");
    assert!(
        g_vs.contains("d3d_cd0 = vec4(dot(u_clip_planes[0], ec_pos), 1.0, 1.0, 1.0);"),
        "{g_vs}"
    );
    assert!(
        g_vs.contains("d3d_cd1 = vec4(dot(u_clip_planes[4], ec_pos), 1.0, 1.0, 1.0);"),
        "{g_vs}"
    );
    // Clip distance must be computed BEFORE homogeneous divide `ec_pos /= ec_pos.w`.
    let cd_pos = g_vs.find("d3d_cd0 =").unwrap();
    let div_pos = g_vs.find("ec_pos /= ec_pos.w;").unwrap();
    assert!(cd_pos < div_pos, "clip distance after divide:\n{g_vs}");

    let ps_key = ffp::PsKey {
        clip: glsl::clip_vec4s(mask),
        ..Default::default()
    };
    let g_ps = ffp::fragment(&ps_key);
    assert!(g_ps.contains("in vec4 d3d_cd0;"), "{g_ps}");
    assert!(g_ps.contains("in vec4 d3d_cd1;"), "{g_ps}");
    assert!(
        g_ps.contains("if (any(lessThan(d3d_cd0, vec4(0.0)))) discard;"),
        "{g_ps}"
    );
    assert!(
        g_ps.contains("if (any(lessThan(d3d_cd1, vec4(0.0)))) discard;"),
        "{g_ps}"
    );

    // WGSL parity check.
    let inp = ffp_wgsl::Inputs {
        present: 1 << ffp::attr::POSITION,
        kinds: [0; 16],
    };
    let (w_vs, sz) = ffp_wgsl::vertex(&vs_key, &inp);
    assert_eq!(sz, ffp_wgsl::vs::CLIP_SIZE);
    assert!(w_vs.contains("o.cd0 = vec4f(dot("), "{w_vs}");
    assert!(w_vs.contains("o.cd1 = vec4f(dot("), "{w_vs}");
    let w_ps = ffp_wgsl::fragment(&ps_key);
    assert!(w_ps.contains("if (any(vin.cd0 < vec4f(0.0))) { discard; }"));
    assert!(w_ps.contains("if (any(vin.cd1 < vec4f(0.0))) { discard; }"));

    // Pretransformed (XYZRHW) vertices initialize clip distances to 1.0 (unclipped).
    let rhw_key = ffp::VsKey {
        rhw: true,
        clip: 0x1,
        ..Default::default()
    };
    let g_rhw = ffp::vertex(&rhw_key);
    assert!(g_rhw.contains("d3d_cd0 = vec4(1.0);"), "{g_rhw}");
}

#[test]
fn shader_vs_and_ps_clip_planes_glsl() {
    // Wine: dlls/d3d9/tests/visual.c clip_planes_test vs_2_0 shader.
    let vs2 = [
        0xfffe_0200u32,
        0x0200_001f,
        0x8000_0000,
        0x900f_0000, // dcl_position v0
        0x0200_001f,
        0x8000_000a,
        0x900f_0001, // dcl_color0 v1
        0x0200_0001,
        0xc00f_0000,
        0x90e4_0000, // mov oPos, v0
        0x0200_0001,
        0xd00f_0000,
        0x90e4_0001, // mov oD0, v1
        0x0000_ffff,
    ];
    let sh = shader::parse(&vs2).unwrap();
    let t = glsl::vertex(
        &sh,
        glsl::VsKey {
            clip: 0x05,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(t.glsl.contains("uniform vec4 u_clip_planes[6];"));
    assert!(t.glsl.contains("out vec4 d3d_cd0;"));
    assert!(!t.glsl.contains("d3d_cd1"));
    assert!(
        t.glsl.contains(
            "d3d_cd0 = vec4(dot(u_clip_planes[0], oPos), 1.0, dot(u_clip_planes[2], oPos), 1.0);"
        ),
        "{}",
        t.glsl
    );

    // vs_3_0 also evaluates clip distances against oPos before d3d_fixup.
    let vs3 = [
        0xfffe_0300u32,
        0x0200_001f,
        0x8000_0000,
        0x900f_0000, // dcl_position v0
        0x0200_001f,
        0x8000_0000,
        0xe00f_0000, // dcl_position o0
        0x0200_0001,
        0xe00f_0000,
        0x90e4_0000, // mov o0, v0
        0x0000_ffff,
    ];
    let sh3 = shader::parse(&vs3).unwrap();
    let t3 = glsl::vertex(
        &sh3,
        glsl::VsKey {
            clip: 0x20,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(t3.glsl.contains("out vec4 d3d_cd1;"));
    let opos_pos = t3.glsl.find("oPos = oT0;").unwrap();
    let cd1_pos = t3.glsl.find("d3d_cd1 =").unwrap();
    let fix_pos = t3.glsl.find("gl_Position = d3d_fixup(oPos);").unwrap();
    assert!(opos_pos < cd1_pos && cd1_pos < fix_pos, "{}", t3.glsl);

    // ps_2_0 discards negative interpolated clip distances.
    let ps2 = [
        0xffff_0200u32,
        0x0200_001f,
        0x8000_0000,
        0x900f_0000, // dcl v0
        0x0200_0001,
        0x800f_0800,
        0x90e4_0000, // mov oC0, v0
        0x0000_ffff,
    ];
    let psh = shader::parse(&ps2).unwrap();
    let pt = glsl::pixel(
        &psh,
        glsl::PsKey {
            clip: 1,
            ..Default::default()
        },
    )
    .unwrap();
    assert!(pt.glsl.contains("in vec4 d3d_cd0;"));
    assert!(
        pt.glsl
            .contains("if (any(lessThan(d3d_cd0, vec4(0.0)))) discard;")
    );
}
