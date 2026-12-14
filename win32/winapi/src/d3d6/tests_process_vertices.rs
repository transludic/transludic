//! ProcessVertices' transform (issue 1677): Wine's dlls/ddraw/tests/ddraw4.c test_process_vertices
//! 812-1000, its expected vertices (Windows' results; compare_vec4 within 4096 ulps).
//! The math tests take clip_space/transform alone; `exports_ddraw4_912` runs the whole
//! ddraw4.c sequence through the exports (SetViewport2, SetCurrentViewport, SetTransform,
//! MultiplyTransform, SetViewport and ProcessVertices).
// Ported from Wine's dlls/ddraw/tests/ddraw4.c test_process_vertices (expected values).

use super::process_vertices::{clip_space, mul, transform};
use super::*;
use crate::test_util::{context, in_own_process};

const SRC: [[f32; 3]; 3] = [[-1.0, -1.0, -1.0], [0.0, 0.0, 0.0], [1.0, 1.0, 1.0]];

#[rustfmt::skip]
const PROJECTION: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0,
    0.0, 1.0, 0.0, 0.0,
    0.0, 0.0, 1.0, 0.0,
    6.0, 7.0, 8.0, 1.0,
];

fn vp2(rect: [u32; 4], clip: [f32; 4], z: [f32; 2]) -> Viewport {
    let [x, y, w, h] = rect;
    Viewport {
        x,
        y,
        w,
        h,
        clip,
        raw_z: z,
        version: 2,
        set: true,
        ..Default::default()
    }
}

fn check(proj: &[f32; 16], v: &Viewport, want: [[f32; 4]; 3]) {
    let (clip, rect) = clip_space(Some(v), [0.0; 4]);
    let m = mul(&mul(&d3d9::IDENTITY, &d3d9::IDENTITY), &mul(proj, &clip));
    for (p, w) in SRC.iter().zip(want) {
        let got = transform(&m, rect, *p);
        for (g, e) in got.iter().zip(w) {
            assert!(
                (g - e).abs() <= e.abs().max(1.0) * 1e-4,
                "{p:?}: got {got:?}, want {w:?}"
            );
        }
    }
}

#[test]
fn viewport2_identity() {
    // 880-923.
    let v = vp2([10, 20, 100, 200], [2.0, 3.0, 4.0, 5.0], [-2.0, 3.0]);
    check(
        &d3d9::IDENTITY,
        &v,
        [
            [-65.0, 180.0, 0.2, 1.0],
            [-40.0, 140.0, 0.4, 1.0],
            [-15.0, 100.0, 0.6, 1.0],
        ],
    );
}

#[test]
fn viewport2_projection() {
    // 925-941: MultiplyTransform(PROJECTION) onto the identity.
    let v = vp2([10, 20, 100, 200], [2.0, 3.0, 4.0, 5.0], [-2.0, 3.0]);
    check(
        &PROJECTION,
        &v,
        [
            [85.0, -100.0, 1.8, 1.0],
            [110.0, -140.0, 2.0, 1.0],
            [135.0, -180.0, 2.2, 1.0],
        ],
    );
}

#[test]
fn viewport2_inverted_z_range() {
    // 943-972: dvMinZ 3, dvMaxZ -2 is kept as given (not clamped to 0..1).
    let v = vp2([30, 40, 90, 80], [4.0, 6.0, 2.0, 4.0], [3.0, -2.0]);
    check(
        &PROJECTION,
        &v,
        [
            [75.0, 40.0, -0.8, 1.0],
            [120.0, 20.0, -1.0, 1.0],
            [165.0, 0.0, -1.2, 1.0],
        ],
    );
}

#[test]
fn viewport1_scale() {
    // 974-1003: a D3DVIEWPORT scales x and y, leaves z.
    let v = Viewport {
        x: 30,
        y: 40,
        w: 90,
        h: 80,
        scale: [7.0, 2.0],
        raw_z: [-2.0, 3.0],
        version: 1,
        set: true,
        ..Default::default()
    };
    check(
        &PROJECTION,
        &v,
        [
            [110.0, 68.0, 7.0, 1.0],
            [117.0, 66.0, 8.0, 1.0],
            [124.0, 64.0, 9.0, 1.0],
        ],
    );
}

const SRC_VB: u32 = 0x3000;
const DST_VB: u32 = 0x3010;
const VIEWPORT: u32 = 0x3020;
const SRC_DATA: u32 = 0x4000;
const DST_DATA: u32 = 0x4100;
const ARG: u32 = 0x4200;

fn vb(fvf: u32, stride: u32, data: u32) -> Vb {
    Vb {
        refs: 1,
        fvf,
        count: 3,
        stride,
        data,
        ..Default::default()
    }
}

/// ProcessVertices(TRANSFORM, 0, 3, src) into the XYZRHW buffer, checked against `want`.
fn process_and_check(ctx: &mut Context, step: &str, want: [[f32; 4]; 3]) {
    assert_eq!(
        IDirect3DVertexBuffer::ProcessVertices(ctx, DST_VB, 1, 0, 3, SRC_VB, 0, 0, 0),
        DD_OK,
        "{step}"
    );
    for (i, w) in want.iter().enumerate() {
        let got: [f32; 4] = ctx.memory.read(DST_DATA + 16 * i as u32);
        for (g, e) in got.iter().zip(w) {
            assert!(
                (g - e).abs() <= e.abs().max(1.0) * 1e-4,
                "{step}: vertex {i}: got {got:?}, want {w:?}"
            );
        }
    }
}

fn write_viewport(ctx: &mut Context, rect: [u32; 4], f: [f32; 6]) {
    let [x, y, w, h] = rect;
    let mut d = [44, x, y, w, h, 0, 0, 0, 0, 0, 0];
    for (slot, v) in d.iter_mut().skip(5).zip(f) {
        *slot = v.to_bits();
    }
    ctx.memory.write(ARG, d);
}

/// ddraw4.c 812-1003 through the exports: the inverted z range (3, -2) and D3DVIEWPORT's
/// scale need the viewport's values as given, not the 0..1 clamp the renderer uses.
#[test]
fn exports_ddraw4_912() {
    in_own_process(concat!(module_path!(), "::exports_ddraw4_912"), || {
        let mut ctx = context();
        lock().vbs.insert(SRC_VB, vb(D3DFVF_XYZ_TEST, 12, SRC_DATA));
        lock()
            .vbs
            .insert(DST_VB, vb(D3DFVF_XYZRHW_TEST, 16, DST_DATA));
        lock().viewports.entry(VIEWPORT).or_default().refs = 1;
        ctx.memory.write(SRC_DATA, SRC);

        write_viewport(
            &mut ctx,
            [10, 20, 100, 200],
            [2.0, 3.0, 4.0, 5.0, -2.0, 3.0],
        );
        assert_eq!(
            IDirect3DViewport3::SetViewport2(&mut ctx, VIEWPORT, ARG),
            DD_OK
        );
        assert_eq!(
            IDirect3DDevice3::SetCurrentViewport(&mut ctx, 0, VIEWPORT),
            DD_OK
        );
        ctx.memory.write(ARG, d3d9::IDENTITY);
        for state in 1..=3 {
            assert_eq!(
                IDirect3DDevice3::SetTransform(&mut ctx, 0, state, ARG),
                DD_OK
            );
        }
        process_and_check(
            &mut ctx,
            "identity",
            [
                [-65.0, 180.0, 0.2, 1.0],
                [-40.0, 140.0, 0.4, 1.0],
                [-15.0, 100.0, 0.6, 1.0],
            ],
        );

        ctx.memory.write(ARG, PROJECTION);
        assert_eq!(
            IDirect3DDevice3::MultiplyTransform(&mut ctx, 0, 3, ARG),
            DD_OK
        );
        process_and_check(
            &mut ctx,
            "projection",
            [
                [85.0, -100.0, 1.8, 1.0],
                [110.0, -140.0, 2.0, 1.0],
                [135.0, -180.0, 2.2, 1.0],
            ],
        );

        write_viewport(&mut ctx, [30, 40, 90, 80], [4.0, 6.0, 2.0, 4.0, 3.0, -2.0]);
        assert_eq!(
            IDirect3DViewport3::SetViewport2(&mut ctx, VIEWPORT, ARG),
            DD_OK
        );
        process_and_check(
            &mut ctx,
            "inverted z",
            [
                [75.0, 40.0, -0.8, 1.0],
                [120.0, 20.0, -1.0, 1.0],
                [165.0, 0.0, -1.2, 1.0],
            ],
        );

        // D3DVIEWPORT: dvScaleX 7, dvScaleY 2, dvMaxX 6, dvMaxY 10, dvMinZ -2, dvMaxZ 3.
        write_viewport(&mut ctx, [30, 40, 90, 80], [7.0, 2.0, 6.0, 10.0, -2.0, 3.0]);
        assert_eq!(
            IDirect3DViewport3::SetViewport(&mut ctx, VIEWPORT, ARG),
            DD_OK
        );
        process_and_check(
            &mut ctx,
            "D3DVIEWPORT",
            [
                [110.0, 68.0, 7.0, 1.0],
                [117.0, 66.0, 8.0, 1.0],
                [124.0, 64.0, 9.0, 1.0],
            ],
        );
    });
}

const D3DFVF_XYZ_TEST: u32 = 0x2;
const D3DFVF_XYZRHW_TEST: u32 = 0x4;

/// Wine: d3d_vertex_buffer7_ProcessVertices: no D3DVOP_TRANSFORM is DDERR_INVALIDPARAMS. A
/// source that isn't plain XYZ is refused here (faked: "ProcessVertices: only an XYZ source
/// into an XYZ or XYZRHW destination is processed"), as is a range past either buffer.
#[test]
fn refusals() {
    in_own_process(concat!(module_path!(), "::refusals"), || {
        let mut ctx = context();
        lock().vbs.insert(SRC_VB, vb(D3DFVF_XYZ_TEST, 12, SRC_DATA));
        lock()
            .vbs
            .insert(DST_VB, vb(D3DFVF_XYZRHW_TEST, 16, DST_DATA));
        let pv = |ctx: &mut Context, op, dst_idx, count, src| {
            IDirect3DVertexBuffer::ProcessVertices(ctx, DST_VB, op, dst_idx, count, src, 0, 0, 0)
        };
        assert_eq!(pv(&mut ctx, 0, 0, 3, SRC_VB), DDERR_INVALIDPARAMS);
        assert_eq!(pv(&mut ctx, 1, 1, 3, SRC_VB), DDERR_INVALIDPARAMS);
        assert_eq!(pv(&mut ctx, 1, 0, 3, DST_VB), DDERR_INVALIDPARAMS);
        assert_eq!(pv(&mut ctx, 1, 0, 3, SRC_VB), DD_OK);
    });
}
