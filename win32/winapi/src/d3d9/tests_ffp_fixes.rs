// SPDX-License-Identifier: Apache-2.0

use super::ffp::{PsKey, Stage, VsKey, ta, top};
use super::ffp_wgsl::{self, Inputs};
use super::glbackend::normal_matrix;
use super::glsl::{self, FragCommon};
use super::wgsl;

// Wine: dlls/wined3d/utils.c compute_normal_matrix, dlls/d3d9/tests/visual.c (non-affine matrix)
#[test]
fn normal_matrix_non_affine_vs_legacy() {
    #[rustfmt::skip]
    let non_affine = [
        1.0,  0.0,  0.0,  0.0,
        0.0,  1.0,  0.0,  0.0,
        0.0,  0.0,  1.0, -1.0,
        10.0, 10.0, 10.0, 0.0,
    ];
    let nm = normal_matrix(&non_affine, false);
    // Column 2 (indices 6..9) is zero because row 2 of M^-1 has zero in the Z column.
    assert!(
        nm[6].abs() < 1e-6 && nm[7].abs() < 1e-6 && nm[8].abs() < 1e-6,
        "{nm:?}"
    );
    // Legacy 3x3 mode ignores row/column 3, so the upper 3x3 identity stays identity.
    let legacy = normal_matrix(&non_affine, true);
    assert!((legacy[8] - 1.0).abs() < 1e-6, "{legacy:?}");
}

// Wine: dlls/wined3d/utils.c compute_normal_matrix (singular fallback)
#[test]
fn normal_matrix_singular_falls_back() {
    #[rustfmt::skip]
    let singular = [
        1.0, 0.0, 1.0, 0.0,
        0.0, 1.0, 0.0, 0.0,
        1.0, 0.0, 1.0, 0.0,
        0.0, 0.0, 0.5, 1.0,
    ];
    let nm = normal_matrix(&singular, false);
    assert!((nm[0] - 1.0).abs() < 1e-6 && (nm[2] - 1.0).abs() < 1e-6 && (nm[8] - 1.0).abs() < 1e-6);
}

// Wine: dlls/wined3d/glsl_shader.c shader_glsl_generate_ffp_vertex_shader (WINED3DTSS_TCI_SPHEREMAP)
#[test]
fn ffp_spheremap_uses_left_handed_z() {
    let mut k = VsKey {
        normal: true,
        ..Default::default()
    };
    k.texgen[0] = 4 << 4;
    let gl = super::ffp::vertex(&k);
    assert!(gl.contains("r.z - 1.0"), "{gl}");
    assert!(!gl.contains("r.z + 1.0"), "{gl}");

    let (wg, _) = ffp_wgsl::vertex(&k, &Inputs::default());
    wgsl::tests::validate(&wg);
    assert!(wg.contains("r.z - 1.0"), "{wg}");
    assert!(!wg.contains("r.z + 1.0"), "{wg}");
}

// Wine: dlls/wined3d/glsl_shader.c shader_glsl_generate_ffp_fragment_shader (BUMPENVMAP skips alpha)
#[test]
fn ffp_bumpenvmap_skips_alpha_op() {
    let mut k = PsKey {
        count: 2,
        ..Default::default()
    };
    k.stages[0] = Stage {
        cop: top::BUMPENVMAP,
        carg: [0, ta::TEXTURE, ta::CURRENT],
        aop: top::ADD,
        aarg: [0, ta::DIFFUSE, ta::CONSTANT],
        ..Default::default()
    };
    k.stages[1] = Stage {
        cop: top::SELECTARG1,
        carg: [0, ta::TEXTURE, ta::CURRENT],
        aop: top::SELECTARG1,
        aarg: [0, ta::CURRENT, ta::CURRENT],
        ..Default::default()
    };
    let gl = super::ffp::fragment(&k);
    assert!(!gl.contains("u_tssconst[0]"), "{gl}");

    let wg = ffp_wgsl::fragment(&k);
    wgsl::tests::validate(&wg);
    assert!(!wg.contains("D[pb + 4u]"), "{wg}");
}

// Wine: dlls/d3d9/tests/visual.c fog_special_test
#[test]
fn table_fog_equal_start_end_branches() {
    let mut gl = String::new();
    glsl::frag_epilogue(
        &mut gl,
        FragCommon {
            fog: 1,
            ..Default::default()
        },
        "ret",
    );
    assert!(gl.contains("u_fogparam.x == u_fogparam.y"), "{gl}");

    let mut k = PsKey {
        count: 1,
        common: FragCommon {
            fog: 1,
            ..Default::default()
        },
        ..Default::default()
    };
    k.stages[0] = Stage {
        cop: top::SELECTARG1,
        carg: [0, ta::DIFFUSE, 0],
        aop: top::SELECTARG1,
        aarg: [0, ta::DIFFUSE, 0],
        ..Default::default()
    };
    let wg = ffp_wgsl::fragment(&k);
    wgsl::tests::validate(&wg);
    assert!(wg.contains("D[pb + 2u].x == D[pb + 2u].y"), "{wg}");
}
