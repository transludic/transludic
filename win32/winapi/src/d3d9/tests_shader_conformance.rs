// Wine: dlls/d3d9/tests/visual.c (texdepth_test, ps_const_clamping_test, texbem_test,
// test_position_index)
use super::glsl::{self, PsKey, VsKey};
use super::shader::{asm::*, op, parse, reg, usage};
use super::wgsl;

/// ps_1_1..ps_1_4 clamp constant reads (both uniform and inline `def`) to [-1.0, 1.0];
/// ps_2_0+ leaves constants unclamped.
#[test]
fn ps_1_x_clamps_constants_and_ps_2_0_does_not() {
    let ps14 = [
        ps(1, 4),
        ins(op::MOV),
        dst(reg::TEMP, 0, 0xf),
        src(reg::CONST, 0, "xyzw", 0),
        END,
    ];
    let sh14 = parse(&ps14).unwrap();
    let g14 = glsl::pixel(&sh14, PsKey::default()).unwrap().glsl;
    assert!(g14.contains("clamp(pc[0], -1.0, 1.0)"), "{g14}");
    let w14 = wgsl::pixel(&sh14, PsKey::default()).unwrap().wgsl;
    assert!(
        w14.contains("clamp(D[cb + 0u], vec4f(-1.0), vec4f(1.0))"),
        "{w14}"
    );

    let ps20 = [
        ps(2, 0),
        ins(op::MOV) | (2 << 24),
        dst(reg::COLOROUT, 0, 0xf),
        src(reg::CONST, 0, "xyzw", 0),
        END,
    ];
    let sh20 = parse(&ps20).unwrap();
    let g20 = glsl::pixel(&sh20, PsKey::default()).unwrap().glsl;
    assert!(g20.contains("oC0 = (pc[0]);"), "{g20}");
    assert!(!g20.contains("clamp(pc[0]"), "{g20}");
    let w20 = wgsl::pixel(&sh20, PsKey::default()).unwrap().wgsl;
    assert!(w20.contains("oC0 = (D[cb + 0u]);"), "{w20}");
    assert!(!w20.contains("clamp(D[cb + 0u]"), "{w20}");
}

/// Projected `texbem` divides only the static texture coordinate by `.w`, not the bump
/// displacement (Wine: dlls/wined3d/glsl_shader.c shader_glsl_texbem).
#[test]
fn texbem_projected_divides_base_coord_only() {
    let ps11_bem = [
        ps(1, 1),
        ins(op::TEX),
        dst(reg::TEXTURE, 0, 0xf),
        ins(op::TEXBEM),
        dst(reg::TEXTURE, 1, 0xf),
        src(reg::TEXTURE, 0, "xyzw", 0),
        ins(op::MOV),
        dst(reg::TEMP, 0, 0xf),
        src(reg::TEXTURE, 1, "xyzw", 0),
        END,
    ];
    let sh = parse(&ps11_bem).unwrap();
    let key_proj = PsKey {
        projected: 1 << 1,
        ..Default::default()
    };
    let gp = glsl::pixel(&sh, key_proj).unwrap().glsl;
    assert!(
        gp.contains("((d3d_t1).w != 0.0 ? (d3d_t1).xyz / (d3d_t1).w : vec3(0.0)) + vec3(mat2(u_bumpenv[1].xy, u_bumpenv[1].zw)"),
        "{gp}"
    );
    let wp = wgsl::pixel(&sh, key_proj).unwrap().wgsl;
    assert!(
        wp.contains("select(vec3f(0.0), (d3d_t1).xyz / (d3d_t1).w, (d3d_t1).w != 0.0) + vec3f(mat2x2f(D[kb + 1u].xy, D[kb + 1u].zw)"),
        "{wp}"
    );

    let g0 = glsl::pixel(&sh, PsKey::default()).unwrap().glsl;
    assert!(!g0.contains("/ (d3d_t1).w"), "{g0}");
}

/// SM3 extra output/input semantics (such as `dcl_position1`) link through `d3d_g0..2` in GLSL
/// just as in WGSL (Wine: dlls/d3d9/tests/visual.c test_position_index).
#[test]
fn sm3_extra_semantic_links_in_glsl() {
    let vs3 = [
        vs(3, 0),
        ins(op::DCL) | (2 << 24),
        dcl(usage::POSITION as u32, 0),
        dst(reg::INPUT, 0, 0xf),
        ins(op::DCL) | (2 << 24),
        dcl(usage::POSITION as u32, 1),
        dst(reg::INPUT, 1, 0xf),
        ins(op::DCL) | (2 << 24),
        dcl(usage::POSITION as u32, 0),
        dst(reg::TEXCRDOUT, 0, 0xf),
        ins(op::DCL) | (2 << 24),
        dcl(usage::POSITION as u32, 1),
        dst(reg::TEXCRDOUT, 1, 0xf),
        ins(op::MOV) | (2 << 24),
        dst(reg::TEXCRDOUT, 0, 0xf),
        src(reg::INPUT, 0, "xyzw", 0),
        ins(op::MOV) | (2 << 24),
        dst(reg::TEXCRDOUT, 1, 0xf),
        src(reg::INPUT, 1, "xyzw", 0),
        END,
    ];
    let ps3 = [
        ps(3, 0),
        ins(op::DCL) | (2 << 24),
        dcl(usage::POSITION as u32, 1),
        dst(reg::INPUT, 0, 0xf),
        ins(op::MOV) | (2 << 24),
        dst(reg::COLOROUT, 0, 0xf),
        src(reg::INPUT, 0, "xyzw", 0),
        END,
    ];
    let vsh = parse(&vs3).unwrap();
    let psh = parse(&ps3).unwrap();
    let links = wgsl::sm3_links(&vsh);
    assert_ne!(links[0], 0);
    assert_eq!(links[1], 0);

    let vg = glsl::vertex(&vsh, VsKey::default()).unwrap().glsl;
    assert!(vg.contains("out vec4 d3d_g0;"), "{vg}");
    assert!(vg.contains("d3d_g0 = oT1;"), "{vg}");

    let pg = glsl::pixel(
        &psh,
        PsKey {
            links,
            ..Default::default()
        },
    )
    .unwrap()
    .glsl;
    assert!(pg.contains("in vec4 d3d_g0;"), "{pg}");
    assert!(pg.contains("v0 = d3d_g0;"), "{pg}");
}
