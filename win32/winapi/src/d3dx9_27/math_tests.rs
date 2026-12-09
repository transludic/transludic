// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance: wine-data dlls/d3dx9_36/tests/math.c (LGPL-2.1-or-later)
// Wine's D3DX math test vectors (most of the expected values), in this project's tests. See NOTICE
// and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/d3dx9_36/tests/math.c:
//   Copyright 2008 David Adam
//   Copyright 2008 Luis Busquets
//   Copyright 2008 Philip Nilsson
//   Copyright 2008 Henri Verbeet
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.

//! The math exports against Wine's conformance checks (dlls/d3dx9_36/tests/math.c
//! D3DXMatrixTest, D3DXPlaneTest, D3DXQuaternionTest, D3DXVector2Test, D3DXVector3Test,
//! test_D3DXVec_Array, test_D3DXFloat_Array; tests/mesh.c D3DXComputeBoundingBoxTest,
//! D3DXComputeBoundingSphereTest, D3DXGetFVFVertexSizeTest), with Wine's ulps tolerances.

use super::*;
use crate::test_util::context;
use runtime::Context;

const OUT: u32 = 0x2000;
const A: u32 = 0x2100;
const B: u32 = 0x2200;
const C: u32 = 0x2300;
const D: u32 = 0x2400;
const E: u32 = 0x2500;
const D3DX_PI: f32 = std::f32::consts::PI; // d3dx9math.h: 3.141592654f, the same f32

// provenance: wine-data dlls/d3dx9_36/tests/math.c compare_float (line 35) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Wine's compare_float: the floats' distance in ulps (sign-magnitude to two's complement).
fn ulps(f: f32, g: f32) -> u32 {
    let key = |x: f32| {
        let i = x.to_bits() as i32;
        if i < 0 { i32::MIN.wrapping_sub(i) } else { i }
    };
    key(f).wrapping_sub(key(g)).unsigned_abs()
}

#[track_caller]
fn expect<const N: usize>(expected: [f32; N], got: [f32; N], max: u32) {
    let ok = expected
        .iter()
        .zip(got.iter())
        .all(|(e, g)| ulps(*e, *g) <= max);
    assert!(ok, "expected {expected:?}, got {got:?} (max {max} ulps)");
}

fn rows(m: [f32; 16]) -> [[f32; 4]; 4] {
    let mut out = [[0.0; 4]; 4];
    for (row, chunk) in out.iter_mut().zip(m.chunks_exact(4)) {
        for (o, x) in row.iter_mut().zip(chunk) {
            *o = *x;
        }
    }
    out
}

fn flat(m: [[f32; 4]; 4]) -> [f32; 16] {
    let mut out = [0.0; 16];
    for (o, x) in out.iter_mut().zip(m.iter().flatten()) {
        *o = *x;
    }
    out
}

fn put_m(ctx: &mut Context, addr: u32, m: [f32; 16]) {
    ctx.memory.write(addr, m);
}

fn got_m(ctx: &Context) -> [f32; 16] {
    ctx.memory.read(OUT)
}

fn got3(ctx: &Context) -> [f32; 3] {
    ctx.memory.read(OUT)
}

fn got4(ctx: &Context) -> [f32; 4] {
    ctx.memory.read(OUT)
}

// provenance: wine-data dlls/d3dx9_36/tests/math.c D3DXMatrixTest (line 372) mat (LGPL-2.1-or-later)
/// D3DXMatrixTest's `mat` (with m[3][3] as given).
fn wine_mat(m33: f32) -> [f32; 16] {
    [
        10.0, 5.0, 7.0, 8.0, 11.0, 20.0, 16.0, 33.0, 19.0, -21.0, 30.0, 43.0, 2.0, 3.0, -4.0, m33,
    ]
}

// provenance: wine-data dlls/d3dx9_36/tests/math.c D3DXMatrixTest (lines 372-1430) (LGPL-2.1-or-later)
#[test]
fn matrix_rotations() {
    let mut ctx = context();
    let angle = D3DX_PI / 3.0;
    let s = 3.0f32.sqrt() / 2.0;
    assert_eq!(D3DXMatrixRotationX(&mut ctx, OUT, angle), OUT);
    expect(
        [
            1.0, 0.0, 0.0, 0.0, 0.0, 0.5, s, 0.0, 0.0, -s, 0.5, 0.0, 0.0, 0.0, 0.0, 1.0,
        ],
        got_m(&ctx),
        1,
    );
    D3DXMatrixRotationY(&mut ctx, OUT, angle);
    expect(
        [
            0.5, 0.0, -s, 0.0, 0.0, 1.0, 0.0, 0.0, s, 0.0, 0.5, 0.0, 0.0, 0.0, 0.0, 1.0,
        ],
        got_m(&ctx),
        1,
    );
    D3DXMatrixRotationZ(&mut ctx, OUT, angle);
    expect(
        [
            0.5, s, 0.0, 0.0, -s, 0.5, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ],
        got_m(&ctx),
        1,
    );
    ctx.memory.write(A, [1.0f32, -3.0, 7.0]);
    D3DXMatrixRotationAxis(&mut ctx, OUT, A, angle);
    expect(
        [
            0.508_474_53,
            0.763_804_6,
            0.397_562_77,
            0.0,
            -0.814_652_1,
            0.576_271_2,
            -0.065_219_2,
            0.0,
            -0.278_918_68,
            -0.290_713,
            0.915_254_2,
            0.0,
            0.0,
            0.0,
            0.0,
            1.0,
        ],
        got_m(&ctx),
        32,
    );
    ctx.memory.write(A, [1.0f32, -4.0, 7.0, -11.0]);
    D3DXMatrixRotationQuaternion(&mut ctx, OUT, A);
    expect(
        [
            -129.0, -162.0, -74.0, 0.0, 146.0, -99.0, -78.0, 0.0, 102.0, -34.0, -33.0, 0.0, 0.0,
            0.0, 0.0, 1.0,
        ],
        got_m(&ctx),
        0,
    );
}

// provenance: wine-data dlls/d3dx9_36/tests/math.c D3DXMatrixTest (lines 372-1430) (LGPL-2.1-or-later)
#[test]
fn matrix_projections() {
    let mut ctx = context();
    assert_eq!(D3DXMatrixTranslation(&mut ctx, OUT, 0.69, 0.53, 4.11), OUT);
    expect(
        [
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.69, 0.53, 4.11, 1.0,
        ],
        got_m(&ctx),
        0,
    );
    D3DXMatrixOrthoLH(&mut ctx, OUT, 2.5, 7.4, -3.2, -9.8);
    expect(
        [
            0.8,
            0.0,
            0.0,
            0.0,
            0.0,
            0.270_270_27,
            0.0,
            0.0,
            0.0,
            0.0,
            -0.151_515_15,
            0.0,
            0.0,
            0.0,
            -0.484_848_48,
            1.0,
        ],
        got_m(&ctx),
        16,
    );
    D3DXMatrixOrthoOffCenterLH(&mut ctx, OUT, 0.2, 0.75, -2.4, 8.7, 9.3, -12.6);
    expect(
        [
            3.636_363_6,
            0.0,
            0.0,
            0.0,
            0.0,
            0.180_180_18,
            0.0,
            0.0,
            0.0,
            0.0,
            -0.045_662_1,
            0.0,
            -1.727_272_7,
            -0.567_567_57,
            0.424_657_53,
            1.0,
        ],
        got_m(&ctx),
        32,
    );
    D3DXMatrixPerspectiveFovLH(&mut ctx, OUT, 0.2, 0.75, -2.4, 8.7);
    expect(
        [
            13.288_858,
            0.0,
            0.0,
            0.0,
            0.0,
            9.966_644,
            0.0,
            0.0,
            0.0,
            0.0,
            0.783_783_8,
            1.0,
            0.0,
            0.0,
            1.881_081_1,
            0.0,
        ],
        got_m(&ctx),
        4,
    );
    ctx.memory.write(A, [8.0f32, -5.0, 5.75]);
    ctx.memory.write(B, [-2.0f32, 13.0, -9.0]);
    ctx.memory.write(C, [1.0f32, -3.0, 7.0]);
    assert_eq!(D3DXMatrixLookAtRH(&mut ctx, OUT, A, B, C), OUT);
    expect(
        [
            0.822_465_2,
            -0.409_489_4,
            0.394_803_08,
            0.0,
            0.555_856_9,
            0.431_285_74,
            -0.710_645_5,
            0.0,
            0.120_728_85,
            0.803_934_75,
            0.582_334_5,
            0.0,
            -4.494_633_7,
            0.809_719,
            -10.060_076,
            1.0,
        ],
        got_m(&ctx),
        32,
    );
}

// provenance: wine-data dlls/d3dx9_36/tests/math.c D3DXPlaneTest (lines 1431-1533) (LGPL-2.1-or-later)
#[test]
fn planes() {
    let mut ctx = context();
    ctx.memory.write(A, [11.0f32, 13.0, 15.0]);
    ctx.memory.write(B, [17.0f32, 31.0, 24.0]);
    assert_eq!(D3DXPlaneFromPointNormal(&mut ctx, OUT, A, B), OUT);
    expect([17.0, 31.0, 24.0, -950.0], got4(&ctx), 0);
    // The normal as the output (in place).
    ctx.memory.write(OUT, [17.0f32, 31.0, 24.0]);
    D3DXPlaneFromPointNormal(&mut ctx, OUT, A, OUT);
    expect([17.0, 31.0, 24.0, -950.0], got4(&ctx), 0);
    ctx.memory.write(OUT, [11.0f32, 13.0, 15.0]);
    D3DXPlaneFromPointNormal(&mut ctx, OUT, OUT, B);
    expect([17.0, 31.0, 24.0, -1826.0], got4(&ctx), 0);

    ctx.memory.write(A, [1.0f32, 2.0, 3.0]);
    ctx.memory.write(B, [1.0f32, -6.0, -5.0]);
    ctx.memory.write(C, [83.0f32, 74.0, 65.0]);
    D3DXPlaneFromPoints(&mut ctx, OUT, A, B, C);
    expect(
        [0.085_914, -0.704_492, 0.704_492, -0.790_406],
        got4(&ctx),
        64,
    );

    let plane = [-3.0f32, -1.0, 4.0, 7.0];
    ctx.memory.write(D, plane);
    ctx.memory.write(A, [9.0f32, 6.0, 3.0]);
    ctx.memory.write(B, [2.0f32, 5.0, 8.0]);
    assert_eq!(D3DXPlaneIntersectLine(&mut ctx, OUT, D, A, B), OUT);
    expect([20.0 / 3.0, 17.0 / 3.0, 14.0 / 3.0], got3(&ctx), 1);
    // A parallel line: NULL.
    ctx.memory.write(A, [11.0f32, 13.0, 15.0]);
    ctx.memory.write(B, [17.0f32, 31.0, 24.0]);
    assert_eq!(D3DXPlaneIntersectLine(&mut ctx, OUT, D, A, B), 0);

    let r = 26.0f32.sqrt();
    D3DXPlaneNormalize(&mut ctx, OUT, D);
    expect([-3.0 / r, -1.0 / r, 4.0 / r, 7.0 / r], got4(&ctx), 2);
    ctx.memory.write(E, [0.0f32; 4]);
    D3DXPlaneNormalize(&mut ctx, OUT, E);
    expect([0.0; 4], got4(&ctx), 0);

    put_m(&mut ctx, A, wine_mat(-40.0));
    D3DXPlaneTransform(&mut ctx, OUT, D, A);
    expect([49.0, -98.0, 55.0, -165.0], got4(&ctx), 0);
}

// provenance: wine-data dlls/d3dx9_36/tests/math.c D3DXQuaternionTest (lines 1534-1922) (LGPL-2.1-or-later)
#[test]
fn quaternions() {
    let mut ctx = context();
    let q = [1.0f32, 2.0, 4.0, 10.0];
    let r = [-3.0f32, 4.0, -5.0, 7.0];
    let t = [-1111.0f32, 111.0, -11.0, 1.0];
    ctx.memory.write(A, q);
    ctx.memory.write(B, r);
    ctx.memory.write(C, t);
    assert_eq!(D3DXQuaternionMultiply(&mut ctx, OUT, A, B), OUT);
    expect([3.0, 61.0, -32.0, 85.0], got4(&ctx), 0);
    D3DXQuaternionNormalize(&mut ctx, OUT, A);
    expect(
        [1.0 / 11.0, 2.0 / 11.0, 4.0 / 11.0, 10.0 / 11.0],
        got4(&ctx),
        1,
    );

    D3DXQuaternionSlerp(&mut ctx, OUT, A, B, 0.3);
    expect([-0.2, 2.6, 1.3, 9.1], got4(&ctx), 4);
    D3DXQuaternionSlerp(&mut ctx, OUT, A, C, 0.3);
    expect([334.0, -31.9, 6.1, 6.7], got4(&ctx), 2);
    ctx.memory.write(D, [0.1f32, 0.2, 0.3, 0.4]);
    ctx.memory.write(E, [0.5f32, 0.6, 0.7, 0.8]);
    D3DXQuaternionSlerp(&mut ctx, OUT, D, E, 0.3);
    expect([0.239_485, 0.346_58, 0.453_676, 0.560_772], got4(&ctx), 32);

    // QuaternionRotationMatrix: (m00, m11, m22, expected, ulps), m33 = 48.
    for (d, want, max) in [
        (
            [10.0f32, 20.0, 30.0],
            [2.368_682f32, 0.768_221, -0.384_111, 3.905_125],
            16,
        ),
        (
            [-10.0, -60.0, 40.0],
            [1.233_905, -0.237_29, 5.267_827, -0.284_747],
            64,
        ),
        (
            [-10.0, 60.0, -80.0],
            [0.651_031, 6.144_103, -0.203_447, 0.488_273],
            8,
        ),
        (
            [-10.0, 10.0, -0.9],
            [1.709_495, 2.339_872, -0.534_217, 1.282_122],
            8,
        ),
        (
            [-10.0, 10.0, -0.51],
            [1.724_923, 2.318_944, -0.539_039, 1.293_692],
            8,
        ),
        (
            [-10.0, 10.0, -0.49],
            [1.725_726, 2.317_865, -0.539_289, 1.294_294],
            8,
        ),
        (
            [-10.0, 10.0, -0.01],
            [1.745_328, 2.291_833, -0.545_415, 1.308_996],
            4,
        ),
        (
            [-10.0, 10.0, 0.0],
            [1.745_743, 2.291_288, -0.545_545, 1.309_307],
            8,
        ),
        (
            [-10.0, 10.0, 0.01],
            [18.408_188, 5.970_223, -2.985_111, 0.502_494],
            4,
        ),
        (
            [-10.0, 10.0, 0.5],
            [15.105_186, 4.898_98, -2.449_49, 0.612_372],
            8,
        ),
        (
            [-10.0, 10.0, 0.70],
            [14.188_852, 4.601_79, -2.300_895, 0.651_92],
            4,
        ),
        (
            [-10.0, 10.0, 0.99],
            [13.114_303, 4.253_287, -2.126_644, 0.705_337],
            4,
        ),
        (
            [-10.0, 10.0, 2.0],
            [10.680_98, 3.464_102, -1.732_051, 0.866_025],
            8,
        ),
    ] {
        let mut m = rows(wine_mat(48.0));
        for (i, x) in d.iter().enumerate() {
            if let Some(v) = m.get_mut(i).and_then(|r| r.get_mut(i)) {
                *v = *x;
            }
        }
        put_m(&mut ctx, D, flat(m));
        assert_eq!(D3DXQuaternionRotationMatrix(&mut ctx, OUT, D), OUT);
        expect(want, got4(&ctx), max);
    }

    // ToAxisAngle: q/22, |w| > 1, the null quaternion, NULL outputs.
    ctx.memory
        .write(A, [1.0f32 / 22.0, 2.0 / 22.0, 4.0 / 22.0, 10.0 / 22.0]);
    D3DXQuaternionToAxisAngle(&mut ctx, A, OUT, E);
    expect([1.0 / 22.0, 2.0 / 22.0, 4.0 / 22.0], got3(&ctx), 0);
    expect([2.197_869], [ctx.memory.read::<f32>(E)], 1);
    ctx.memory.write(A, q);
    D3DXQuaternionToAxisAngle(&mut ctx, A, OUT, E);
    expect([1.0, 2.0, 4.0], got3(&ctx), 0);
    ctx.memory.write(A, [0.0f32; 4]);
    D3DXQuaternionToAxisAngle(&mut ctx, A, OUT, E);
    expect([0.0; 3], got3(&ctx), 0);
    expect([D3DX_PI], [ctx.memory.read::<f32>(E)], 0);
    ctx.memory.write(E, 0.0f32);
    D3DXQuaternionToAxisAngle(&mut ctx, A, OUT, 0);
    D3DXQuaternionToAxisAngle(&mut ctx, A, 0, E);
    expect([0.0; 3], got3(&ctx), 0);
    expect([D3DX_PI], [ctx.memory.read::<f32>(E)], 0);
}

// provenance: wine-data dlls/d3dx9_36/tests/math.c D3DXVector3Test (lines 2095-~2400) (LGPL-2.1-or-later)
/// D3DXVector3Test's view and world matrices and viewport.
fn project_fixture(ctx: &mut Context) -> (u32, u32, u32, u32) {
    let (vp, proj, view, world) = (0x3000, 0x3100, 0x3200, 0x3300);
    ctx.memory.write(vp, [10u32, 5, 800, 680]);
    ctx.memory.write(vp + 16, [0.2f32, 0.9]);
    put_m(ctx, view, wine_mat(-40.0));
    put_m(
        ctx,
        world,
        [
            21.0, 2.0, 3.0, 4.0, 5.0, 23.0, 7.0, 8.0, -8.0, -7.0, 25.0, -5.0, -4.0, -3.0, -2.0,
            27.0,
        ],
    );
    D3DXMatrixPerspectiveFovLH(ctx, proj, D3DX_PI / 4.0, 20.0 / 17.0, 1.0, 1000.0);
    (vp, proj, view, world)
}

// provenance: wine-data dlls/d3dx9_36/tests/math.c D3DXVector2Test/D3DXVector3Test (lines 1923-2400) (LGPL-2.1-or-later)
#[test]
fn vectors() {
    let mut ctx = context();
    ctx.memory.write(A, [3.0f32, 4.0]);
    assert_eq!(D3DXVec2Normalize(&mut ctx, OUT, A), OUT);
    expect([0.6, 0.8], ctx.memory.read::<[f32; 2]>(OUT), 0);
    ctx.memory.write(A, [0.0f32, 0.0]);
    D3DXVec2Normalize(&mut ctx, OUT, A);
    expect([0.0, 0.0], ctx.memory.read::<[f32; 2]>(OUT), 0);

    let (u, v, w, x) = (A, B, C, D);
    ctx.memory.write(u, [9.0f32, 6.0, 2.0]);
    ctx.memory.write(v, [2.0f32, -3.0, -4.0]);
    ctx.memory.write(w, [3.0f32, -5.0, 7.0]);
    ctx.memory.write(x, [4.0f32, 1.0, 11.0]);
    D3DXVec3CatmullRom(&mut ctx, OUT, u, v, w, x, -6.5);
    expect([1458.0, 22.1875, 4141.375], got3(&ctx), 0);
    D3DXVec3Hermite(&mut ctx, OUT, u, v, w, x, -6.5);
    expect([-6045.75, -6650.0, 1358.875], got3(&ctx), 0);

    put_m(
        &mut ctx,
        E,
        [
            1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 13.0, 14.0, 15.0, 16.0,
        ],
    );
    D3DXVec3TransformCoord(&mut ctx, OUT, u, E);
    expect([70.0 / 124.0, 88.0 / 124.0, 106.0 / 124.0], got3(&ctx), 1);
    D3DXVec3TransformNormal(&mut ctx, OUT, u, E);
    expect([57.0, 74.0, 91.0], got3(&ctx), 0);
    // In place.
    ctx.memory.write(OUT, [9.0f32, 6.0, 2.0]);
    D3DXVec3TransformNormal(&mut ctx, OUT, OUT, E);
    expect([57.0, 74.0, 91.0], got3(&ctx), 0);
}

// provenance: wine-data dlls/d3dx9_36/tests/math.c D3DXVector3Test (lines 2095-~2400) (LGPL-2.1-or-later)
#[test]
fn project_unproject() {
    let mut ctx = context();
    let (vp, proj, view, world) = project_fixture(&mut ctx);
    let u = A;
    let mat = 0x3400;
    ctx.memory.write(u, [9.0f32, 6.0, 2.0]);

    let want = [1135.721_9, 147.086_91, 0.153_412];
    assert_eq!(
        D3DXVec3Project(&mut ctx, OUT, u, vp, proj, view, world),
        OUT
    );
    expect(want, got3(&ctx), 32);
    D3DXMatrixMultiply(&mut ctx, mat, world, view);
    D3DXVec3Project(&mut ctx, OUT, u, vp, proj, mat, 0);
    expect(want, got3(&ctx), 32);
    D3DXMatrixMultiply(&mut ctx, mat, view, proj);
    D3DXVec3Project(&mut ctx, OUT, u, vp, 0, mat, world);
    expect(want, got3(&ctx), 32);
    D3DXMatrixMultiply(&mut ctx, mat, world, view);
    D3DXVec3Project(&mut ctx, OUT, u, vp, proj, 0, mat);
    expect(want, got3(&ctx), 32);
    D3DXVec3Project(&mut ctx, OUT, u, vp, 0, 0, 0);
    expect([4010.0, -1695.0, 1.6], got3(&ctx), 2);
    D3DXVec3Project(&mut ctx, OUT, u, 0, proj, view, world);
    expect([1.814_305, 0.582_097, -0.066_555], got3(&ctx), 64);

    let want = [-2.913_411, 1.593_215, 0.380_724];
    assert_eq!(
        D3DXVec3Unproject(&mut ctx, OUT, u, vp, proj, view, world),
        OUT
    );
    expect(want, got3(&ctx), 16);
    D3DXMatrixMultiply(&mut ctx, mat, world, view);
    D3DXVec3Unproject(&mut ctx, OUT, u, vp, proj, mat, 0);
    expect(want, got3(&ctx), 16);
    D3DXMatrixMultiply(&mut ctx, mat, view, proj);
    D3DXVec3Unproject(&mut ctx, OUT, u, vp, 0, mat, world);
    expect(want, got3(&ctx), 32);
    D3DXMatrixMultiply(&mut ctx, mat, world, view);
    D3DXVec3Unproject(&mut ctx, OUT, u, vp, proj, 0, mat);
    expect(want, got3(&ctx), 16);
    D3DXVec3Unproject(&mut ctx, OUT, u, vp, 0, 0, 0);
    expect([-1.0025, 0.997_059, 2.571_429], got3(&ctx), 4);
    D3DXVec3Unproject(&mut ctx, OUT, u, 0, proj, view, world);
    expect([-11.018_396, 3.218_991, 1.380_329], got3(&ctx), 8);
}

// provenance: wine-data dlls/d3dx9_36/tests/math.c test_D3DXVec_Array (lines 3105-3255) (LGPL-2.1-or-later)
/// test_D3DXVec_Array's D3DXVec3TransformCoordArray: 5 D3DXVECTOR4-strided inputs into the
/// 2nd..6th of 7 outputs; the 1st and 7th stay zero.
#[test]
#[allow(clippy::excessive_precision)]
fn transform_coord_array() {
    let mut ctx = context();
    let (inp, out) = (0x3000u32, 0x3200u32);
    for i in 0..5u32 {
        let a = i as f32;
        let b = (5 - i) as f32;
        ctx.memory.write(inp + 16 * i, [a, b, a, b]);
    }
    ctx.memory.write(out, [0.0f32; 28]);
    put_m(
        &mut ctx,
        E,
        [
            1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 13.0, 14.0, 15.0, 16.0,
        ],
    );
    assert_eq!(
        D3DXVec3TransformCoordArray(&mut ctx, out + 16, 16, inp, 16, E, 5),
        out + 16
    );
    let want: [[f32; 4]; 7] = [
        [0.0; 4],
        [6.78571403e-01, 7.85714269e-01, 8.92857075e-01, 0.0],
        [6.71874940e-01, 7.81249940e-01, 8.90624940e-01, 0.0],
        [6.66666627e-01, 7.77777731e-01, 8.88888836e-01, 0.0],
        [6.62499964e-01, 7.74999976e-01, 8.87499928e-01, 0.0],
        [6.59090877e-01, 7.72727251e-01, 8.86363566e-01, 0.0],
        [0.0; 4],
    ];
    let got: [[f32; 4]; 7] = ctx.memory.read(out);
    for (w, g) in want.iter().zip(got.iter()) {
        expect(*w, *g, 1);
    }
}

// provenance: wine-data dlls/d3dx9_36/tests/math.c test_D3DXFloat_Array (lines 3256-~3330) (LGPL-2.1-or-later)
/// test_D3DXFloat_Array: each input's half is Wine's half_ver1 or half_ver2 (native's two
/// rounding behaviours); n = 0 writes nothing and returns pout.
#[test]
fn float32_to_16() {
    let mut ctx = context();
    ctx.memory.write::<u16>(OUT, 0x1234);
    assert_eq!(D3DXFloat32To16Array(&mut ctx, OUT, A, 0), OUT);
    assert_eq!(ctx.memory.read::<u16>(OUT), 0x1234);
    for (single, v1, v2) in [
        (0x479c4000u32, 0x7c00u16, 0x7ce2u16),
        (0x477fdf00, 0x7bff, 0x7bff),
        (0x477fe000, 0x7bff, 0x7bff),
        (0x477ff000, 0x7bff, 0x7c00),
        (0x477ff100, 0x7c00, 0x7c00),
        (0x477ffe00, 0x7c00, 0x7c00),
        (0x477fff00, 0x7c00, 0x7c00),
        (0x47800000, 0x7c00, 0x7c00),
        (0xc79c4000, 0xfc00, 0xfce2),
        (0xc77fdf00, 0xfbff, 0xfbff),
        (0xc77fe000, 0xfbff, 0xfbff),
        (0xc77ff000, 0xfbff, 0xfc00),
        (0xc77ff100, 0xfc00, 0xfc00),
        (0xc77ffe00, 0xfc00, 0xfc00),
        (0xc77fff00, 0xfc00, 0xfc00),
        (0xc7800000, 0xfc00, 0xfc00),
        (0x7f800000, 0x7c00, 0x7fff),
        (0xff800000, 0xffff, 0xffff),
        (0x7fc00000, 0x7fff, 0xffff),
        (0xffc00000, 0xffff, 0xffff),
        (0x00000000, 0x0000, 0x0000),
        (0x80000000, 0x8000, 0x8000),
        (0x330007ff, 0x0000, 0x0000),
        (0xb30007ff, 0x8000, 0x8000),
        (0x33000800, 0x0001, 0x0000),
        (0xb3000800, 0x8001, 0x8000),
        (0x33c00000, 0x0002, 0x0001),
    ] {
        ctx.memory.write::<u32>(A, single);
        assert_eq!(D3DXFloat32To16Array(&mut ctx, OUT, A, 1), OUT);
        let half = ctx.memory.read::<u16>(OUT);
        assert!(half == v1 || half == v2, "{single:#x}: {half:#x}");
    }
    // Several at once.
    ctx.memory.write(A, [1.0f32, -2.0, 0.5]);
    D3DXFloat32To16Array(&mut ctx, OUT, A, 3);
    assert_eq!(ctx.memory.read::<[u16; 3]>(OUT), [0x3c00, 0xc000, 0x3800]);
}

// provenance: wine-data dlls/d3dx9_36/tests/mesh.c D3DXGetFVFVertexSizeTest (lines 1007-~1090) (LGPL-2.1-or-later)
#[test]
fn fvf_vertex_size() {
    let mut ctx = context();
    let size1 = |i: u32| 3u32 << (i * 2 + 16);
    let size3 = |i: u32| 1u32 << (i * 2 + 16);
    let size4 = |i: u32| 2u32 << (i * 2 + 16);
    let tex = |n: u32| n << 8;
    let (xyz, xyzb3, xyzb5, normal, diffuse, specular) = (0x2, 0xa, 0xe, 0x10, 0x40, 0x80);
    for (fvf, want) in [
        (xyz, 12),
        (xyzb3, 24),
        (xyzb5, 32),
        (xyz | normal, 24),
        (xyz | diffuse, 16),
        (xyz | tex(1) | size1(0), 16),
        (xyz | tex(2) | size1(0) | size1(1), 20),
        (xyz | tex(1), 20),
        (xyz | tex(2), 28),
        (xyz | tex(6), 60),
        (xyz | tex(8), 76),
        (xyz | tex(1) | size3(0), 24),
        (xyz | tex(4) | size3(0) | size3(1) | size3(2) | size3(3), 60),
        (xyz | tex(1) | size4(0), 28),
        (xyz | tex(2) | size4(0) | size4(1), 44),
        (xyz | tex(3) | size4(0) | size4(1) | size4(2), 60),
        (
            xyzb5 | normal | diffuse | specular | tex(8) | (0..8).fold(0, |a, i| a | size4(i)),
            180,
        ),
    ] {
        assert_eq!(D3DXGetFVFVertexSize(&mut ctx, fvf), want, "{fvf:#x}");
    }
}

// provenance: wine-data dlls/d3dx9_36/tests/mesh.c D3DXComputeBoundingBoxTest/D3DXComputeBoundingSphereTest (lines 472-~600) (LGPL-2.1-or-later)
#[test]
fn bounding_box_and_sphere() {
    let mut ctx = context();
    let verts = 0x3000u32;
    let (min, max) = (B, C);
    let ones: [[f32; 3]; 5] = [
        [1.0, 1.0, 1.0],
        [1.0, 1.0, 1.0],
        [1.0, 1.0, 1.0],
        [1.0, 1.0, 1.0],
        [9.0, 9.0, 9.0],
    ];
    ctx.memory.write(verts, ones);
    assert_eq!(
        D3DXComputeBoundingBox(&mut ctx, verts + 36, 2, 12, min, max),
        S_OK
    );
    assert_eq!(ctx.memory.read::<[f32; 3]>(min), [1.0; 3]);
    assert_eq!(ctx.memory.read::<[f32; 3]>(max), [9.0; 3]);
    assert_eq!(
        D3DXComputeBoundingSphere(&mut ctx, verts + 36, 2, 12, min, max),
        S_OK
    );
    expect([5.0, 5.0, 5.0], ctx.memory.read::<[f32; 3]>(min), 1);
    expect([6.928_203], [ctx.memory.read::<f32>(max)], 2);

    let pts: [[f32; 3]; 5] = [
        [2.0, 5.9, -1.2],
        [-1.87, 7.9, 7.4],
        [7.43, -0.9, 11.9],
        [-6.92, 6.3, -3.8],
        [11.4, -8.1, 4.5],
    ];
    ctx.memory.write(verts, pts);
    D3DXComputeBoundingBox(&mut ctx, verts, 5, 12, min, max);
    assert_eq!(ctx.memory.read::<[f32; 3]>(min), [-6.92, -8.1, -3.8]);
    assert_eq!(ctx.memory.read::<[f32; 3]>(max), [11.4, 7.9, 11.9]);
    D3DXComputeBoundingBox(&mut ctx, verts, 4, 12, min, max);
    assert_eq!(ctx.memory.read::<[f32; 3]>(min), [-6.92, -0.9, -3.8]);
    assert_eq!(ctx.memory.read::<[f32; 3]>(max), [7.43, 7.9, 11.9]);
    D3DXComputeBoundingSphere(&mut ctx, verts, 5, 12, min, max);
    let c: [f32; 3] = ctx.memory.read(min);
    let r: f32 = ctx.memory.read(max);
    // mesh.c compares within admitted_error 0.0001.
    for (g, w) in c.iter().zip([2.408f32, 2.22, 3.76]) {
        assert!((g - w).abs() < 1e-4, "center {c:?}");
    }
    assert!((r - 13.707_883).abs() < 1e-4, "radius {r}");

    for (p, a, b) in [(0, min, max), (verts, 0, max), (verts, min, 0)] {
        assert_eq!(
            D3DXComputeBoundingBox(&mut ctx, p, 5, 12, a, b),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXComputeBoundingSphere(&mut ctx, p, 5, 12, a, b),
            D3DERR_INVALIDCALL
        );
    }
}
