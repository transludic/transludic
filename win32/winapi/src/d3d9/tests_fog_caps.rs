// SPDX-License-Identifier: Apache-2.0
// provenance-default: wine-informed (Wine 12.0-rc1 cites below; plans/PROVENANCE.md in deusex-web)

//! Table fog's caps and the WebGPU backend's report of where its table fog differs (issues 2053,
//! 2111). GL's table fog goes by w (1 / rhw for XYZRHW) under a perspective projection, which
//! d3d9 visual.c test_fog expects from Windows, so its RasterCaps carry WFOG as Wine's do
//! (dlls/wined3d/directx.c:2459). WebGPU's goes by the fragment's window z, so it leaves WFOG out
//! and reports each draw whose pixel stage applies table fog (1..=3) under a perspective
//! projection; a ps_3_0 (no fixed-function fog), an unknown FOGTABLEMODE and an orthogonal
//! projection without a depth bias or depth range (window z = vertex z) report nothing.

use super::backend::rs;
use super::wgpu::{TableFogDiff, frag_fog, note_table_fog, table_fog_differs};
use super::*;
use crate::test_util::{context, in_own_process};

/// D3DPRASTERCAPS_ZFOG.
const ZFOG: u32 = 0x0020_0000;

/// A perspective projection (_34 1, _44 0): glsl::fog_coord picks w.
const PERSPECTIVE: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, -0.1, 0.0,
];

/// Fog on with FOGTABLEMODE `table`, `proj` as the projection and a 0..1 viewport depth range.
fn fog_state(table: u32, proj: [f32; 16]) -> State {
    let mut st = State::default();
    st.render_states = vec![0; 256];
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

/// A ps_3_0 applies no fixed-function fog (frag_fog 0, as GL's PS key), so its draws with table
/// fog under a perspective projection report nothing; a ps_2_0 in the same state does. Crysis
/// draws with ps_3_0 throughout.
#[test]
fn ps_3_0_table_fog_logs_nothing() {
    let mut st = fog_state(3, PERSPECTIVE);
    let ps = bind_ps(&mut st, 0x0300);
    let fog = frag_fog(&st, Some(ps), false);
    assert_eq!(fog, 0);
    assert_eq!(table_fog_differs(&st, fog), None);
    let ps = bind_ps(&mut st, 0x0200);
    let fog = frag_fog(&st, Some(ps), false);
    assert_eq!(fog, 1);
    assert_eq!(table_fog_differs(&st, fog), Some(TableFogDiff::Perspective));
}

/// Only a known table formula (1..=3) is reported: an unknown FOGTABLEMODE and vertex fog alone
/// aren't. Under an orthogonal projection the window z is the vertex z GL fogs by, unless
/// DEPTHBIAS, SLOPESCALEDEPTHBIAS or the viewport's depth range moves it (a soft "differs").
#[test]
fn table_fog_report_needs_a_formula_and_its_projection() {
    for (table, want) in [(1, 2), (2, 3), (3, 1)] {
        let st = fog_state(table, PERSPECTIVE);
        let fog = frag_fog(&st, None, false);
        assert_eq!(fog, want);
        assert_eq!(table_fog_differs(&st, fog), Some(TableFogDiff::Perspective));
    }
    let st = fog_state(7, PERSPECTIVE);
    let fog = frag_fog(&st, None, true);
    assert_eq!(fog, 0, "an unknown FOGTABLEMODE: no formula");
    assert_eq!(table_fog_differs(&st, fog), None);
    let st = fog_state(0, PERSPECTIVE);
    let fog = frag_fog(&st, None, true);
    assert_eq!(fog, 4, "vertex fog");
    assert_eq!(table_fog_differs(&st, fog), None);

    let mut st = fog_state(3, IDENTITY);
    let fog = frag_fog(&st, None, false);
    assert_eq!(table_fog_differs(&st, fog), None, "orthogonal");
    st.render_states[rs::DEPTHBIAS] = (-0.001f32).to_bits();
    assert_eq!(
        table_fog_differs(&st, fog),
        Some(TableFogDiff::OrthoShifted)
    );
    st.render_states[rs::DEPTHBIAS] = 0;
    st.render_states[rs::SLOPESCALEDEPTHBIAS] = 2f32.to_bits();
    assert_eq!(
        table_fog_differs(&st, fog),
        Some(TableFogDiff::OrthoShifted)
    );
    st.render_states[rs::SLOPESCALEDEPTHBIAS] = 0;
    st.viewport[4] = 0.5f32.to_bits();
    assert_eq!(
        table_fog_differs(&st, fog),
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
            note_table_fog(&st, frag_fog(&st, Some(ps), false));
            st.pixel_shader = 0;
            st.render_states[rs::FOGTABLEMODE] = 7;
            note_table_fog(&st, frag_fog(&st, None, false));
            assert!(count("faked").is_empty() && count("differs").is_empty());

            st.render_states[rs::FOGTABLEMODE] = 3;
            note_table_fog(&st, frag_fog(&st, None, false));
            let faked = count("faked");
            assert_eq!(faked.len(), 1);
            assert!(faked[0].0.contains("window z") && faked[0].0.contains("WFOG"));
            assert_eq!(faked[0].1, 1);
            assert!(count("differs").is_empty());

            st.transforms.insert(3, IDENTITY);
            note_table_fog(&st, frag_fog(&st, None, false));
            assert!(count("differs").is_empty());
            st.render_states[rs::DEPTHBIAS] = (-0.001f32).to_bits();
            note_table_fog(&st, frag_fog(&st, None, false));
            let differs = count("differs");
            assert_eq!(differs.len(), 1);
            assert!(differs[0].0.contains("DEPTHBIAS"));
            assert_eq!(count("faked")[0].1, 1);
        },
    );
}
