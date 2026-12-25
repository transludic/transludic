//! Unit tests for FFP vertex blending (`D3DRS_VERTEXBLEND` 1..=3 weights, including
//! `D3DDECLTYPE_D3DCOLOR` BGRA swizzle) in both GLSL (`ffp.rs`) and WGSL (`ffp_wgsl.rs`).

use super::{ffp, ffp_wgsl};

#[test]
fn ffp_vertex_blend_glsl_and_wgsl_generate_weighted_world_view_sums() {
    let mut k = ffp::VsKey {
        vertex_blends: 3,
        normal: true,
        texgen: [1 << 4, 0, 0, 0, 0, 0, 0, 0],
        ..Default::default()
    };
    let g = ffp::vertex(&k);
    assert!(g.contains("in vec4 a_blendweight;"), "{g}");
    assert!(g.contains("uniform mat4 u_wv_blend[3];"), "{g}");
    assert!(
        g.contains("bw[3] = 1.0 - bw[0] - bw[1] - bw[2];"),
        "GLSL 3-weight residual:\n{g}"
    );
    assert!(
        g.contains("ec_pos += bw[3] * (u_wv_blend[2] * pos4);"),
        "{g}"
    );
    assert!(
        g.contains("normal += bw[3] * (mat3(u_wv_blend[2]) * a_normal);"),
        "{g}"
    );

    let inp = ffp_wgsl::Inputs {
        present: (1 << ffp::attr::POSITION)
            | (1 << ffp::attr::BLENDWEIGHT)
            | (1 << ffp::attr::NORMAL),
        kinds: [0; 16],
    };
    let (w, sz) = ffp_wgsl::vertex(&k, &inp);
    assert_eq!(sz, ffp_wgsl::vs::BLEND_SIZE);
    assert!(
        w.contains("bw[3] = 1.0 - bw[0] - bw[1] - bw[2];"),
        "WGSL 3-weight residual:\n{w}"
    );
    assert!(w.contains("ec_pos += bw[3] * ("), "{w}");

    // D3DCOLOR blend weights (bit 4 in color_bgra) swizzle BGRA -> RGBA (.zyxw).
    k.color_bgra = 4;
    k.vertex_blends = 1;
    let g_bgra = ffp::vertex(&k);
    assert!(g_bgra.contains("vec4 bw = a_blendweight.zyxw;"), "{g_bgra}");
    assert!(g_bgra.contains("bw[1] = 1.0 - bw[0];"), "{g_bgra}");
    let (w_bgra, _) = ffp_wgsl::vertex(&k, &inp);
    assert!(w_bgra.contains("var bw = a_blendweight.zyxw;"), "{w_bgra}");
    assert!(w_bgra.contains("bw[1] = 1.0 - bw[0];"), "{w_bgra}");

    // Unblended path stays minimal.
    k.vertex_blends = 0;
    let (_, sz0) = ffp_wgsl::vertex(&k, &inp);
    assert_eq!(sz0, ffp_wgsl::vs::UNLIT_SIZE);
}
