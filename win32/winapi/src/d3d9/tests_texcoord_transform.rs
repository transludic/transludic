//! Unit tests for FFP texture coordinate transform matrices (`compute_texture_matrix`)
//! and projected texture sampling (GLSL & WGSL), matching Wine's `d3d9/tests/visual.c`
//! `test_texture_transform_flags`.

use super::{ffp, ffp_wgsl, glsl, shader, wgsl};

const SWAPPED: [f32; 16] = [
    0.0, 0.0, 0.0, 1.0, // row 0
    0.0, 0.0, 1.0, 0.0, // row 1
    0.0, 1.0, 0.0, 0.0, // row 2
    1.0, 0.0, 0.0, 0.0, // row 3
];

fn mul_row_vec(v: [f32; 4], m: &[f32; 16]) -> [f32; 4] {
    let mut o = [0.0f32; 4];
    for (c, oc) in o.iter_mut().enumerate() {
        *oc = v[0] * m[c] + v[1] * m[4 + c] + v[2] * m[8 + c] + v[3] * m[12 + c];
    }
    o
}

#[test]
fn texcoord_transform_disabled_and_invalid_high_bits_keep_w_zero() {
    // GL/WGPU pads 1D vertex attributes to (x, 0, 0, 1).
    let v1 = [0.8, 0.0, 0.0, 1.0];
    let v2 = [0.8, 0.2, 0.0, 1.0];
    let v3 = [0.8, 0.2, 0.4, 1.0];
    let v4 = [0.8, 0.2, 0.4, 0.5];

    for flags in [0u32, 1, 0xffff_feff, 0xffff_fe03] {
        let m1 = ffp::compute_texture_matrix(&SWAPPED, flags, 1);
        assert_eq!(
            mul_row_vec(v1, &m1),
            [0.8, 0.0, 0.0, 0.0],
            "flags={flags:#x}"
        );
        let m2 = ffp::compute_texture_matrix(&SWAPPED, flags, 2);
        assert_eq!(
            mul_row_vec(v2, &m2),
            [0.8, 0.2, 0.0, 0.0],
            "flags={flags:#x}"
        );
        let m3 = ffp::compute_texture_matrix(&SWAPPED, flags, 3);
        assert_eq!(
            mul_row_vec(v3, &m3),
            [0.8, 0.2, 0.4, 0.0],
            "flags={flags:#x}"
        );
        let m4 = ffp::compute_texture_matrix(&SWAPPED, flags, 4);
        assert_eq!(
            mul_row_vec(v4, &m4),
            [0.8, 0.2, 0.4, 0.5],
            "flags={flags:#x}"
        );
    }
}

#[test]
fn texcoord_transform_disabled_projected_copies_last_component_to_w() {
    let v1 = [0.8, 0.0, 0.0, 1.0];
    let v2 = [0.8, 0.2, 0.0, 1.0];
    let v3 = [0.8, 0.2, 0.4, 1.0];
    let v4 = [0.8, 0.2, 0.4, 0.5];

    for flags in [0x100u32, 0x101, 0xffff_ffff, 0xffff_ff03] {
        assert_eq!(
            mul_row_vec(v1, &ffp::compute_texture_matrix(&SWAPPED, flags, 1)),
            [0.8, 0.0, 0.0, 0.8],
            "1D flags={flags:#x}"
        );
        assert_eq!(
            mul_row_vec(v2, &ffp::compute_texture_matrix(&SWAPPED, flags, 2)),
            [0.8, 0.2, 0.0, 0.2],
            "2D flags={flags:#x}"
        );
        assert_eq!(
            mul_row_vec(v3, &ffp::compute_texture_matrix(&SWAPPED, flags, 3)),
            [0.8, 0.2, 0.4, 0.4],
            "3D flags={flags:#x}"
        );
        assert_eq!(
            mul_row_vec(v4, &ffp::compute_texture_matrix(&SWAPPED, flags, 4)),
            [0.8, 0.2, 0.4, 0.5],
            "4D flags={flags:#x}"
        );
    }
}

#[test]
fn texcoord_transform_count2_to_count4_pads_first_unused_with_one_and_zeros_tail() {
    let v1 = [0.8, 0.0, 0.0, 1.0];
    let v2 = [0.8, 0.2, 0.0, 1.0];
    let v3 = [0.1, 0.3, 0.6, 1.0];
    let v4 = [0.8, 0.2, 0.4, 0.5];

    // 1D: effective attrib is [0.8, 1.0, 0.0, 0.0], swapped => [0.0, 0.0, 1.0, 0.8].
    assert_eq!(
        mul_row_vec(v1, &ffp::compute_texture_matrix(&SWAPPED, 2, 1)),
        [0.0, 0.0, 0.0, 0.0]
    );
    assert_eq!(
        mul_row_vec(v1, &ffp::compute_texture_matrix(&SWAPPED, 3, 1)),
        [0.0, 0.0, 1.0, 0.0]
    );
    assert_eq!(
        mul_row_vec(v1, &ffp::compute_texture_matrix(&SWAPPED, 4, 1)),
        [0.0, 0.0, 1.0, 0.8]
    );
    assert_eq!(
        mul_row_vec(v1, &ffp::compute_texture_matrix(&SWAPPED, 0x103, 1)),
        [0.0, 0.0, 1.0, 1.0]
    );

    // 2D: effective attrib is [0.8, 0.2, 1.0, 0.0], swapped => [0.0, 1.0, 0.2, 0.8].
    assert_eq!(
        mul_row_vec(v2, &ffp::compute_texture_matrix(&SWAPPED, 2, 2)),
        [0.0, 1.0, 0.0, 0.0]
    );
    assert_eq!(
        mul_row_vec(v2, &ffp::compute_texture_matrix(&SWAPPED, 0x102, 2)),
        [0.0, 1.0, 0.0, 1.0]
    );
    assert_eq!(
        mul_row_vec(v2, &ffp::compute_texture_matrix(&SWAPPED, 0x103, 2)),
        [0.0, 1.0, 0.2, 0.2]
    );

    // 3D (e.g. normal): effective attrib [0.1, 0.3, 0.6, 1.0], swapped => [1.0, 0.6, 0.3, 0.1].
    assert_eq!(
        mul_row_vec(v3, &ffp::compute_texture_matrix(&SWAPPED, 3, 3)),
        [1.0, 0.6, 0.3, 0.0]
    );
    assert_eq!(
        mul_row_vec(v3, &ffp::compute_texture_matrix(&SWAPPED, 0x102, 3)),
        [1.0, 0.6, 0.0, 0.6]
    );

    // 4D: swapped => [0.5, 0.4, 0.2, 0.8].
    assert_eq!(
        mul_row_vec(v4, &ffp::compute_texture_matrix(&SWAPPED, 0x104, 4)),
        [0.5, 0.4, 0.2, 0.8]
    );
}

#[test]
fn projected_sampling_divides_by_w_with_zero_guard_in_glsl_and_wgsl() {
    let mut pk = ffp::PsKey {
        count: 1,
        ..Default::default()
    };
    pk.stages[0] = ffp::Stage {
        cop: ffp::top::SELECTARG1,
        carg: [0, ffp::ta::TEXTURE, 0],
        aop: ffp::top::SELECTARG1,
        aarg: [0, ffp::ta::TEXTURE, 0],
        projected: 1,
        ..Default::default()
    };
    let g = ffp::fragment(&pk);
    assert!(g.contains(".w != 0.0 ?"), "FFP GLSL projected guard:\n{g}");
    let w = ffp_wgsl::fragment(&pk);
    assert!(w.contains(".w != 0.0)"), "FFP WGSL projected guard:\n{w}");

    // ps_1_1 `tex t0; mov r0, t0; end` with projected stage 0.
    let ps1 = [
        0xffff_0101u32,
        0x0000_0042,
        0xb00f_0000,
        0x0000_0001,
        0x800f_0000,
        0xb0e4_0000,
        0x0000_ffff,
    ];
    let sh = shader::parse(&ps1).unwrap();
    let pkey = glsl::PsKey {
        projected: 1,
        ..Default::default()
    };
    let pg = glsl::pixel(&sh, pkey).unwrap().glsl;
    assert!(
        pg.contains(".w != 0.0 ?"),
        "PS1 GLSL projected guard:\n{pg}"
    );
    let pw = wgsl::pixel(&sh, pkey).unwrap().wgsl;
    assert!(pw.contains(".w != 0.0)"), "PS1 WGSL projected guard:\n{pw}");
}
