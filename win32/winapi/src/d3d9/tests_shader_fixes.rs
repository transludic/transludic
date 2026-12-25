//! Shader compiler & FFP fixes: nested loop aL save/restore + defi in loops, def cN metadata for
//! relative addressing, and FFP 1D/RHW texcoord transform guard.

use super::{ffp, ffp_wgsl, glsl, shader, wgsl};

#[test]
fn nested_loop_saves_and_restores_al_and_uses_defi() {
    // ps_3_0 with defi i0, 4, 0, 2, 0 and two nested loop aL, i0
    let tokens: [u32; 29] = [
        0xffff_0300,
        0x0500_0051,
        0xa00f_0000,
        0x0000_0000,
        0x0000_0000,
        0x0000_0000,
        0x3f80_0000,
        0x0500_0051,
        0xa00f_0001,
        0x3d00_0000,
        0x0000_0000,
        0x0000_0000,
        0x0000_0000,
        0x0500_0030,
        0xf00f_0000,
        4,
        0,
        2,
        0,
        0x0200_0001,
        0x800f_0000,
        0xa0e4_0000,
        0x0200_001b,
        0xf0e4_0800,
        0xf0e4_0000,
        0x0200_001b,
        0xf0e4_0800,
        0xf0e4_0000,
        0x0000_001d,
    ];
    let mut full = tokens.to_vec();
    full.extend_from_slice(&[
        0x0000_001d,
        0x0200_0001,
        0x800f_0800,
        0x80e4_0000,
        0x0000_ffff,
    ]);
    let sh = shader::parse(&full).expect("parse nested loop ps_3_0");

    let g = glsl::pixel(&sh, glsl::PsKey::default()).expect("glsl");
    assert!(
        g.glsl.contains("vi_d0.x"),
        "GLSL loop must use defi i0:\n{}",
        g.glsl
    );
    assert!(
        g.glsl.contains("int aL_prev1 = aL;"),
        "outer aL saved:\n{}",
        g.glsl
    );
    assert!(
        g.glsl.contains("int aL_prev2 = aL;"),
        "inner aL saved:\n{}",
        g.glsl
    );
    assert!(
        g.glsl.contains("aL = aL_prev2;"),
        "inner aL restored:\n{}",
        g.glsl
    );
    assert!(
        g.glsl.contains("aL = aL_prev1;"),
        "outer aL restored:\n{}",
        g.glsl
    );
    assert_eq!(g.defs.len(), 2);

    let w = wgsl::pixel(&sh, glsl::PsKey::default()).expect("wgsl");
    assert!(
        w.wgsl.contains("let aL_prev1: i32 = aL;"),
        "wgsl outer aL saved:\n{}",
        w.wgsl
    );
    assert!(
        w.wgsl.contains("let aL_prev2: i32 = aL;"),
        "wgsl inner aL saved:\n{}",
        w.wgsl
    );
    assert!(
        w.wgsl.contains("aL = aL_prev2;"),
        "wgsl inner aL restored:\n{}",
        w.wgsl
    );
    assert!(
        w.wgsl.contains("aL = aL_prev1;"),
        "wgsl outer aL restored:\n{}",
        w.wgsl
    );
    assert_eq!(w.defs.len(), 2);
}

#[test]
fn ffp_1d_and_rhw_texcoord_does_not_inject_y_one() {
    // RHW passes a_tex0 through unchanged without u_texmat or y=1 injection.
    let mut k = ffp::VsKey {
        rhw: true,
        tex_sets: 1,
        ..Default::default()
    };
    k.tex_dims[0] = 1;

    let g = ffp::vertex(&k);
    assert!(
        g.contains("d3d_t0 = a_tex0;"),
        "GLSL FFP RHW 1D texcoord must pass through unchanged:\n{g}"
    );
    assert!(!g.contains("vec4(a_tex0.x, 1.0, 0.0, 0.0)"), "{g}");

    let inp = ffp_wgsl::Inputs {
        present: (1 << ffp::attr::POSITION) | (1 << ffp::attr::TEXCOORD0),
        kinds: [0; 16],
    };
    let (w, _) = ffp_wgsl::vertex(&k, &inp);
    assert!(
        w.contains("o.t0 = a_tex0;"),
        "WGSL FFP RHW 1D texcoord must pass through unchanged:\n{w}"
    );

    // Non-RHW without texture transform zeros W directly without matrix work; with transform
    // enabled (`texmat_mask`), multiplies by u_texmat0 / compute_texture_matrix.
    k.rhw = false;
    let g2 = ffp::vertex(&k);
    assert!(g2.contains("d3d_t0 = vec4(a_tex0.xyz, 0.0);"), "{g2}");
    let (w2, _) = ffp_wgsl::vertex(&k, &inp);
    assert!(w2.contains("o.t0 = vec4f(a_tex0.xyz, 0.0);"), "{w2}");

    k.texmat_mask = 1;
    let g3 = ffp::vertex(&k);
    assert!(g3.contains("d3d_t0 = u_texmat0 * a_tex0;"), "{g3}");
    let (w3, _) = ffp_wgsl::vertex(&k, &inp);
    assert!(w3.contains(") * a_tex0;"), "{w3}");
}
