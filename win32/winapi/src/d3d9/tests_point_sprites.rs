//! Unit tests for point sprites (`D3DRS_POINTSPRITEENABLE`), point scale attenuation
//! (`D3DRS_POINTSCALEENABLE` / `POINTSCALE_A/B/C`), and point size clamping (`POINTSIZE`,
//! `POINTSIZE_MIN`, `POINTSIZE_MAX`, `oPts`, SM3 `PSIZE`) in FFP and shader GLSL.

use super::{ffp, glsl, shader};

#[test]
fn ffp_vs_applies_point_scale_only_when_drawing_points() {
    let k_tri = ffp::VsKey::default();
    let g_tri = ffp::vertex(&k_tri);
    assert!(!g_tri.contains("u_pointscale"), "{g_tri}");
    assert!(!g_tri.contains("u_pointsize"), "{g_tri}");
    assert!(!g_tri.contains("gl_PointSize"), "{g_tri}");

    let k_const = ffp::VsKey {
        draws_points: true,
        ..Default::default()
    };
    let g_const = ffp::vertex(&k_const);
    assert!(g_const.contains("uniform vec4 u_pointscale;"), "{g_const}");
    assert!(
        g_const.contains("min(max(d3d_ps, u_pointsize.y), u_pointsize.z)"),
        "{g_const}"
    );
    assert!(g_const.contains("u_pointsize.x"), "{g_const}");
    assert!(g_const.contains("if (gl_PointSize <= 0.0)"), "{g_const}");

    let k_psize = ffp::VsKey {
        point_size: true,
        draws_points: true,
        ..Default::default()
    };
    let g_psize = ffp::vertex(&k_psize);
    assert!(g_psize.contains("a_psize"), "{g_psize}");
    assert!(
        g_psize.contains("u_pointscale.x + u_pointscale.y * length(ec_pos.xyz)"),
        "{g_psize}"
    );

    let k_rhw = ffp::VsKey {
        rhw: true,
        draws_points: true,
        ..Default::default()
    };
    let g_rhw = ffp::vertex(&k_rhw);
    assert!(
        g_rhw.contains("gl_PointSize = min(max(u_pointsize.x, u_pointsize.y), u_pointsize.z);"),
        "{g_rhw}"
    );
}

#[test]
fn shader_vs_clamps_opts_sm3_psize_and_default_pointsize_only_for_points() {
    let pt_key = glsl::VsKey {
        draws_points: true,
        ..Default::default()
    };
    // vs_1_1 without oPts write: triangles emit no point-size math; points clamp u_pointsize.x.
    let vs1_no_pts = [
        0xfffe_0101u32,
        0x0000_001f,
        0x8000_0000,
        0x900f_0000,
        0x0000_0001,
        0xc00f_0000,
        0x90e4_0000,
        0x0000_ffff,
    ];
    let g1_tri = glsl::vertex(&shader::parse(&vs1_no_pts).unwrap(), glsl::VsKey::default())
        .unwrap()
        .glsl;
    assert!(!g1_tri.contains("u_pointsize"), "{g1_tri}");
    assert!(!g1_tri.contains("gl_PointSize"), "{g1_tri}");
    let g1 = glsl::vertex(&shader::parse(&vs1_no_pts).unwrap(), pt_key)
        .unwrap()
        .glsl;
    assert!(
        g1.contains("gl_PointSize = min(max(u_pointsize.x, u_pointsize.y), u_pointsize.z);"),
        "{g1}"
    );

    // vs_1_1 with `mov oPts, v1.x`: clamps oPts.x to [y, z] when drawing points.
    let vs1_pts = [
        0xfffe_0101u32,
        0x0000_001f,
        0x8000_0000,
        0x900f_0000,
        0x0000_001f,
        0x8000_0004,
        0x900f_0001,
        0x0000_0001,
        0xc00f_0000,
        0x90e4_0000,
        0x0000_0001,
        0xc00f_0002,
        0x9000_0001,
        0x0000_ffff,
    ];
    let g1p = glsl::vertex(&shader::parse(&vs1_pts).unwrap(), pt_key)
        .unwrap()
        .glsl;
    assert!(
        g1p.contains("gl_PointSize = min(max(oPts.x, u_pointsize.y), u_pointsize.z);"),
        "{g1p}"
    );

    // vs_3_0 with `dcl_psize o1; mov o1, v1.x`: clamps oT1.x to [y, z] when drawing points.
    let vs3_pts = [
        0xfffe_0300u32,
        0x0200_001f,
        0x8000_0000,
        0x900f_0000,
        0x0200_001f,
        0x8000_0004,
        0x9001_0001,
        0x0200_001f,
        0x8000_0000,
        0xe00f_0000,
        0x0200_001f,
        0x8000_0004,
        0xe00f_0001,
        0x0200_0001,
        0xe00f_0000,
        0x90e4_0000,
        0x0200_0001,
        0xe00f_0001,
        0x9000_0001,
        0x0000_ffff,
    ];
    let g3p = glsl::vertex(&shader::parse(&vs3_pts).unwrap(), pt_key)
        .unwrap()
        .glsl;
    assert!(
        g3p.contains("gl_PointSize = min(max(oT1.x, u_pointsize.y), u_pointsize.z);"),
        "{g3p}"
    );
}

#[test]
fn point_sprite_replaces_texcoords_in_ffp_ps1_ps2_and_ps3() {
    let mut pk = ffp::PsKey {
        count: 1,
        point_sprite: true,
        ..Default::default()
    };
    pk.stages[0] = ffp::Stage {
        cop: ffp::top::SELECTARG1,
        carg: [0, ffp::ta::TEXTURE, 0],
        aop: ffp::top::SELECTARG1,
        aarg: [0, ffp::ta::TEXTURE, 0],
        ..Default::default()
    };
    let fg = ffp::fragment(&pk);
    assert!(
        fg.contains("vec4(gl_PointCoord.x, 1.0 - gl_PointCoord.y, 0.0, 0.0)"),
        "{fg}"
    );

    let ps_key = glsl::PsKey {
        point_sprite: true,
        ..Default::default()
    };
    // ps_1_1: tex t0; mov r0, t0
    let ps1 = [
        0xffff_0101u32,
        0x0000_0042,
        0xb00f_0000,
        0x0000_0001,
        0x800f_0000,
        0xb0e4_0000,
        0x0000_ffff,
    ];
    let g1 = glsl::pixel(&shader::parse(&ps1).unwrap(), ps_key)
        .unwrap()
        .glsl;
    assert!(
        g1.contains("gl_PointCoord.x, 1.0 - gl_PointCoord.y"),
        "{g1}"
    );

    // ps_2_0: dcl t0; dcl_2d s0; texld r0, t0, s0; mov oC0, r0
    let ps2 = [
        0xffff_0200u32,
        0x0200_001f,
        0x8000_0000,
        0xb00f_0000,
        0x0200_001f,
        0x9000_0000,
        0xa00f_0800,
        0x0300_0042,
        0x800f_0000,
        0xb0e4_0000,
        0xa0e4_0800,
        0x0200_0001,
        0x800f_0800,
        0x80e4_0000,
        0x0000_ffff,
    ];
    let g2 = glsl::pixel(&shader::parse(&ps2).unwrap(), ps_key)
        .unwrap()
        .glsl;
    assert!(
        g2.contains("gl_PointCoord.x, 1.0 - gl_PointCoord.y"),
        "{g2}"
    );

    // ps_3_0: dcl_texcoord0 v0; dcl_2d s0; texld oC0, v0, s0
    let ps3 = [
        0xffff_0300u32,
        0x0200_001f,
        0x8000_0005,
        0x900f_0000,
        0x0200_001f,
        0x9000_0000,
        0xa00f_0800,
        0x0300_0042,
        0x800f_0800,
        0x90e4_0000,
        0xa0e4_0800,
        0x0000_ffff,
    ];
    let g3 = glsl::pixel(&shader::parse(&ps3).unwrap(), ps_key)
        .unwrap()
        .glsl;
    assert!(
        g3.contains("v0 = vec4(gl_PointCoord.x, 1.0 - gl_PointCoord.y, 0.0, 0.0);"),
        "{g3}"
    );
}
