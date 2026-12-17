//! Where fog comes from (Wine's d3d9 visual.c test_fog, whose expectations are Windows'):
//! - an XYZRHW draw ignores a still-bound vertex shader (vs_mode RHW after vs_fog was set);
//! - a vs_1_1 that writes no oFog gives its specular alpha (`mov oD1, c0.w`: 1 - 0.04);
//! - fixed-function vertex fog reads the eye z before the divide by w (view _44 = 2).

use super::backend::Element;
use super::glbackend::vertex_shader_in_use;
use super::shader::{parse, usage};
use super::{Kind, Object, State, ffp, ffp_wgsl, glsl, wgsl};

// visual.c test_fog vs_no_fog_code and vs_fog_code.
const VS_NO_FOG: [u32; 16] = [
    0xfffe0101, 0x00000051, 0xa00f0000, 0x3e4ccccd, 0x00000000, 0x00000000, 0x3d23d70a, 0x0000001f,
    0x80000000, 0x900f0000, 0x0000001f, 0x8000000a, 0x900f0001, 0x00000001, 0xc00f0000, 0x90e40000,
];
const VS_NO_FOG_TAIL: [u32; 7] = [
    0x00000001, 0xd00f0000, 0x90e40001, 0x00000001, 0xd00f0001, 0xa0ff0000, 0x0000ffff,
];
const VS_FOG_TAIL: [u32; 10] = [
    0x00000001, 0xd00f0000, 0x90e40001, 0x00000001, 0xd00f0001, 0xa0ff0000, 0x00000001, 0xc00f0001,
    0xa0000000, 0x0000ffff,
];

fn code(tail: &[u32]) -> Vec<u32> {
    VS_NO_FOG.iter().chain(tail).copied().collect()
}

fn elem(usage: u8) -> Element {
    Element {
        stream: 0,
        offset: 0,
        ty: 3,
        usage,
        index: 0,
    }
}

#[test]
fn pretransformed_draws_ignore_the_vertex_shader() {
    let mut st = State::default();
    let blob: Vec<u8> = code(&VS_FOG_TAIL)
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    st.objects.insert(
        0x1000,
        Object {
            kind: Some(Kind::VertexShader),
            blob,
            ..Default::default()
        },
    );
    st.vertex_shader = 0x1000;
    assert_eq!(
        vertex_shader_in_use(&st, &[elem(usage::POSITION)]),
        Some(0x1000)
    );
    assert_eq!(vertex_shader_in_use(&st, &[elem(usage::POSITIONT)]), None);
}

#[test]
fn shaders_without_ofog_fog_by_the_specular_alpha() {
    let no_fog = parse(&code(&VS_NO_FOG_TAIL)).unwrap();
    let fog = parse(&code(&VS_FOG_TAIL)).unwrap();
    let g = glsl::vertex(&no_fog, Default::default()).unwrap().glsl;
    assert!(g.contains("d3d_fog = d3d_c1.w;"), "{g}");
    let g = glsl::vertex(&fog, Default::default()).unwrap().glsl;
    assert!(g.contains("d3d_fog = oFog.x;"), "{g}");
    let w = wgsl::vertex(&no_fog, Default::default()).unwrap().wgsl;
    assert!(w.contains("o.fog = o.c1.w;"), "{w}");
    let w = wgsl::vertex(&fog, Default::default()).unwrap().wgsl;
    assert!(w.contains("o.fog = oFog.x;"), "{w}");
}

#[test]
fn vertex_fog_reads_the_undivided_eye_z() {
    let k = ffp::VsKey {
        diffuse: true,
        fog: 2,
        ..Default::default()
    };
    let g = ffp::vertex(&k);
    let ez = g.find("float d3d_ez = ec_pos.z;").expect(&g);
    let div = g.find("ec_pos /= ec_pos.w;").expect(&g);
    assert!(ez < div, "{g}");
    assert!(g.contains("exp(-u_fogparam.z * abs(d3d_ez))"), "{g}");
    let (w, _) = ffp_wgsl::vertex(&k, &ffp_wgsl::Inputs::default());
    assert!(
        w.contains("let d3d_ez = ec_pos.z;\n    ec_pos = ec_pos / ec_pos.w;"),
        "{w}"
    );
}

/// visual.c test_fog: table fog's coordinate is w (1 / rhw for XYZRHW) under a perspective
/// projection (_44 = 1.01) and the vertex's z under an orthogonal one, read from the vertex
/// stage, not the window depth (which carries D3DRS_DEPTHBIAS).
#[test]
fn table_fog_reads_the_vertex_fog_coordinate() {
    let mut proj = super::IDENTITY;
    assert_eq!(glsl::fog_coord(&proj), 1);
    proj[15] = 1.01;
    assert_eq!(glsl::fog_coord(&proj), 2);
    let mut out = String::new();
    let f = glsl::FragCommon {
        fog: 1,
        ..Default::default()
    };
    glsl::frag_epilogue(&mut out, f, "c");
    assert!(
        out.contains("(u_fogparam.y - d3d_fog) * u_fogparam.w"),
        "{out}"
    );
    assert!(!out.contains("gl_FragCoord.z"), "{out}");
    for (rhw, coord, text) in [
        (true, 1, "d3d_fog = a_pos.z;"),
        (true, 2, "d3d_fog = clip.w;"),
        (false, 1, "d3d_fog = d3d_clip.z;"),
        (false, 2, "d3d_fog = d3d_clip.w;"),
    ] {
        let k = ffp::VsKey {
            rhw,
            diffuse: true,
            fog: 5,
            fog_coord: coord,
            ..Default::default()
        };
        let g = ffp::vertex(&k);
        assert!(g.contains(text), "rhw {rhw} coord {coord}: {g}");
    }
    let sh = parse(&code(&VS_NO_FOG_TAIL)).unwrap();
    for (src, text) in [(1, "d3d_fog = oPos.z;"), (2, "d3d_fog = oPos.w;")] {
        let key = glsl::VsKey {
            fog_src: src,
            ..Default::default()
        };
        let g = glsl::vertex(&sh, key).unwrap().glsl;
        assert!(g.contains(text), "{g}");
    }
}
