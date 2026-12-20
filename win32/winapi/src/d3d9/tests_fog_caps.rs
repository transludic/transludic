// SPDX-License-Identifier: Apache-2.0
// provenance-default: wine-informed (Wine 12.0-rc1 cites below; plans/PROVENANCE.md in deusex-web)

//! Table fog's caps and the WebGPU backend's report of where its table fog differs (issues 2053,
//! 2111). GL's table fog goes by w (1 / rhw for XYZRHW) under a perspective projection, which
//! d3d9 visual.c test_fog expects from Windows, so its RasterCaps carry WFOG as Wine's do
//! (dlls/wined3d/directx.c:2459). WebGPU's goes by the fragment's window z, so it leaves WFOG out
//! and reports each draw whose pixel stage applies table fog (1..=3) under a perspective
//! projection ("faked"). Under an orthogonal projection the window z equals GL's fog coordinate
//! only for fixed-function vertices with w = 1 and z in 0..1, so a depth bias with a depth
//! attachment, a viewport depth range, a vertex shader (oPos.w unknown on the CPU) and XYZRHW
//! vertices without a depth test are a soft "differs". A ps_3_0 (no fixed-function fog) and an
//! unknown FOGTABLEMODE report nothing.

use super::backend::rs;
use super::wgpu::{FogVs, TableFogDiff, frag_fog, note_table_fog, table_fog_differs};
use super::*;
use crate::test_util::{context, in_own_process};

/// D3DPRASTERCAPS_ZFOG.
const ZFOG: u32 = 0x0020_0000;

/// A perspective projection (_34 1, _44 0): glsl::fog_coord picks w.
const PERSPECTIVE: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, -0.1, 0.0,
];

/// A fixed-function draw of untransformed vertices (or XYZRHW ones with a depth test).
const FFP: FogVs = FogVs {
    shader: false,
    rhw_flat_z: false,
};

/// Fog on with FOGTABLEMODE `table`, `proj` as the projection, a depth attachment and a 0..1
/// viewport depth range.
fn fog_state(table: u32, proj: [f32; 16]) -> State {
    let mut st = State::default();
    st.depth_stencil = 0x2000;
    *st.render_states = vec![0; 256];
    st.render_states[rs::FOGENABLE] = 1;
    st.render_states[rs::FOGTABLEMODE] = table;
    st.transforms.insert(3, proj);
    st.viewport = [0, 0, 640, 480, 0f32.to_bits(), 1f32.to_bits()];
    st
}

/// Binds a pixel shader of version `ver` (0x0300: ps_3_0) and returns its handle.
fn bind_ps(st: &mut State, ver: u32) -> u32 {
    let blob = [0xffff_0000 | ver, 0x0000_ffff]
        .iter()
        .flat_map(|w| w.to_le_bytes())
        .collect();
    st.objects.insert(
        0x1000,
        Object {
            kind: Some(Kind::PixelShader),
            blob,
            ..Default::default()
        },
    );
    st.pixel_shader = 0x1000;
    0x1000
}

/// RasterCaps WFOG and ZFOG on GL, ZFOG only on WebGPU (raster_caps); the device reports its
/// backend's. With THESEUS_D3D9_BACKEND=webgpu the GL-only check is skipped, not failed.
#[test]
fn raster_caps_wfog_on_gl_only() {
    assert_eq!(
        raster_caps(false) & (RASTERCAPS_WFOG | ZFOG),
        RASTERCAPS_WFOG | ZFOG
    );
    assert_eq!(raster_caps(true) & (RASTERCAPS_WFOG | ZFOG), ZFOG);
    let mut ctx = context();
    let at = 0x2000;
    device_caps(&mut ctx, at);
    let caps = ctx.memory.read::<u32>(at + 9 * 4);
    assert_eq!(caps, raster_caps(backend::webgpu()));
    if backend::webgpu() {
        eprintln!("skipped: the device's WFOG is GL's (THESEUS_D3D9_BACKEND=webgpu)");
        return;
    }
    assert_ne!(caps & RASTERCAPS_WFOG, 0);
}

/// d3d6's D3DPRIMCAPS RasterCaps (d3d6::prim_raster_caps): WFOG set on GL (0x31_63b1, Wine's
/// directx.c:2459-2460), clear on WebGPU.
#[test]
fn d3d6_raster_caps_wfog_on_gl_only() {
    assert_eq!(crate::d3d6::prim_raster_caps(false), 0x31_63b1);
    assert_eq!(crate::d3d6::prim_raster_caps(true), 0x21_63b1);
}

/// A ps_3_0 applies no fixed-function fog (frag_fog 0, as GL's PS key), so its draws with table
/// fog under a perspective projection report nothing; a ps_2_0 in the same state does. Crysis
/// draws with ps_3_0 throughout.
#[test]
fn ps_3_0_table_fog_logs_nothing() {
    let mut st = fog_state(3, PERSPECTIVE);
    let ps = bind_ps(&mut st, 0x0300);
    let fog = frag_fog(&st, Some(ps), false);
    assert_eq!(fog, 0);
    assert_eq!(table_fog_differs(&st, fog, FFP), None);
    let ps = bind_ps(&mut st, 0x0200);
    let fog = frag_fog(&st, Some(ps), false);
    assert_eq!(fog, 1);
    assert_eq!(
        table_fog_differs(&st, fog, FFP),
        Some(TableFogDiff::Perspective)
    );
}

/// Only a known table formula (1..=3) is reported: an unknown FOGTABLEMODE and vertex fog alone
/// aren't. Under an orthogonal projection a fixed-function draw's window z is the vertex z GL
/// fogs by, unless DEPTHBIAS, SLOPESCALEDEPTHBIAS or the viewport's depth range moves it (a soft
/// "differs").
#[test]
fn table_fog_report_needs_a_formula_and_its_projection() {
    for (table, want) in [(1, 2), (2, 3), (3, 1)] {
        let st = fog_state(table, PERSPECTIVE);
        let fog = frag_fog(&st, None, false);
        assert_eq!(fog, want);
        assert_eq!(
            table_fog_differs(&st, fog, FFP),
            Some(TableFogDiff::Perspective)
        );
    }
    let st = fog_state(7, PERSPECTIVE);
    let fog = frag_fog(&st, None, true);
    assert_eq!(fog, 0, "an unknown FOGTABLEMODE: no formula");
    assert_eq!(table_fog_differs(&st, fog, FFP), None);
    let st = fog_state(0, PERSPECTIVE);
    let fog = frag_fog(&st, None, true);
    assert_eq!(fog, 4, "vertex fog");
    assert_eq!(table_fog_differs(&st, fog, FFP), None);

    let mut st = fog_state(3, IDENTITY);
    let fog = frag_fog(&st, None, false);
    assert_eq!(table_fog_differs(&st, fog, FFP), None, "orthogonal");
    st.render_states[rs::DEPTHBIAS] = (-0.001f32).to_bits();
    assert_eq!(
        table_fog_differs(&st, fog, FFP),
        Some(TableFogDiff::OrthoShifted)
    );
    st.render_states[rs::DEPTHBIAS] = 0;
    st.render_states[rs::SLOPESCALEDEPTHBIAS] = 2f32.to_bits();
    assert_eq!(
        table_fog_differs(&st, fog, FFP),
        Some(TableFogDiff::OrthoShifted)
    );
    st.render_states[rs::SLOPESCALEDEPTHBIAS] = 0;
    st.viewport[4] = 0.5f32.to_bits();
    assert_eq!(
        table_fog_differs(&st, fog, FFP),
        Some(TableFogDiff::OrthoShifted)
    );
}

/// A pre-3.0 vertex shader under an orthogonal or the default IDENTITY projection may do its own
/// perspective (oPos.w != 1): GL fogs it by oPos.z (VsKey fog_src 1), WebGPU by the window z
/// oPos.z / oPos.w, and w is unknown on the CPU, so such a draw is a soft "differs". Under a
/// perspective projection it is the "faked" w case; behind a ps_3_0 there is no table fog.
#[test]
fn vertex_shader_table_fog_under_identity_differs() {
    let vs = FogVs {
        shader: true,
        rhw_flat_z: false,
    };
    let mut st = fog_state(3, IDENTITY);
    let fog = frag_fog(&st, None, true);
    assert!(
        (1..=3).contains(&fog),
        "table fog behind a vertex shader: {fog}"
    );
    assert_eq!(table_fog_differs(&st, fog, FFP), None, "no shader");
    assert_eq!(
        table_fog_differs(&st, fog, vs),
        Some(TableFogDiff::VertexShaderW)
    );
    st.transforms.insert(3, PERSPECTIVE);
    assert_eq!(
        table_fog_differs(&st, fog, vs),
        Some(TableFogDiff::Perspective)
    );
    let ps = bind_ps(&mut st, 0x0300);
    let fog = frag_fog(&st, Some(ps), true);
    assert_eq!(table_fog_differs(&st, fog, vs), None, "ps_3_0");
}

/// XYZRHW vertices without a depth test (rhw_flat_z): both backends clamp z into 0..w, GL fogs
/// by the vertex's own z (ffp.rs a_pos.z), WebGPU by the clamped window z, so a z past 1 fogs
/// differently: a soft "differs" under an orthogonal projection.
#[test]
fn rhw_flat_z_table_fog_differs() {
    let flat = FogVs {
        shader: false,
        rhw_flat_z: true,
    };
    let st = fog_state(1, IDENTITY);
    let fog = frag_fog(&st, None, false);
    assert_eq!(table_fog_differs(&st, fog, FFP), None, "depth test on");
    assert_eq!(
        table_fog_differs(&st, fog, flat),
        Some(TableFogDiff::RhwFlatZ)
    );
}

/// DEPTHBIAS and SLOPESCALEDEPTHBIAS move the window z only with a depth attachment (the
/// pipeline's depthBias is in its depth-stencil state); the viewport's depth range moves it
/// regardless.
#[test]
fn depth_bias_shifts_table_fog_only_with_a_depth_attachment() {
    let mut st = fog_state(3, IDENTITY);
    st.render_states[rs::DEPTHBIAS] = (-0.001f32).to_bits();
    st.render_states[rs::SLOPESCALEDEPTHBIAS] = 2f32.to_bits();
    let fog = frag_fog(&st, None, false);
    assert_eq!(
        table_fog_differs(&st, fog, FFP),
        Some(TableFogDiff::OrthoShifted)
    );
    st.depth_stencil = 0;
    assert_eq!(
        table_fog_differs(&st, fog, FFP),
        None,
        "no depth attachment"
    );
    st.viewport[4] = 0.5f32.to_bits();
    assert_eq!(
        table_fog_differs(&st, fog, FFP),
        Some(TableFogDiff::OrthoShifted)
    );
}

/// The perspective report is a "faked" site (the program sees it in readback and the caps),
/// naming the window z and the WFOG left out; the orthogonal one a soft "differs". Fog sites
/// are process-global counters, hence a process of its own.
#[test]
fn table_fog_reports_faked_and_differs() {
    in_own_process(
        concat!(module_path!(), "::table_fog_reports_faked_and_differs"),
        || {
            let count = |kind: &str| {
                crate::faked::snapshot()
                    .iter()
                    .filter(|(k, area, what, _)| {
                        *k == kind && *area == "d3d9" && what.contains("table fog")
                    })
                    .map(|e| (e.2, e.3))
                    .collect::<Vec<_>>()
            };
            let mut st = fog_state(3, PERSPECTIVE);
            let ps = bind_ps(&mut st, 0x0300);
            note_table_fog(&st, frag_fog(&st, Some(ps), false), FFP);
            st.pixel_shader = 0;
            st.render_states[rs::FOGTABLEMODE] = 7;
            note_table_fog(&st, frag_fog(&st, None, false), FFP);
            assert!(count("faked").is_empty() && count("differs").is_empty());

            st.render_states[rs::FOGTABLEMODE] = 3;
            note_table_fog(&st, frag_fog(&st, None, false), FFP);
            let faked = count("faked");
            assert_eq!(faked.len(), 1);
            assert!(faked[0].0.contains("window z") && faked[0].0.contains("WFOG"));
            assert_eq!(faked[0].1, 1);
            assert!(count("differs").is_empty());

            st.transforms.insert(3, IDENTITY);
            note_table_fog(&st, frag_fog(&st, None, false), FFP);
            assert!(count("differs").is_empty());
            st.render_states[rs::DEPTHBIAS] = (-0.001f32).to_bits();
            note_table_fog(&st, frag_fog(&st, None, false), FFP);
            let differs = count("differs");
            assert_eq!(differs.len(), 1);
            assert!(differs[0].0.contains("DEPTHBIAS"));
            assert_eq!(count("faked")[0].1, 1);
        },
    );
}
