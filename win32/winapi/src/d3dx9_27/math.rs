// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance: wine-port dlls/d3dx9_36/math.c dlls/d3dx9_36/mesh.c include/d3dx9math.inl (LGPL-2.1-or-later)
// Wine's D3DX math, with the same operations in the same order. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/d3dx9_36/math.c:
//   Copyright (C) 2008 David Adam
//   Copyright (C) 2008 Luis Busquets
//   Copyright (C) 2008 Jérôme Gardou
//   Copyright (C) 2008 Philip Nilsson
//   Copyright (C) 2008 Henri Verbeet
// Wine 12.0-rc1 dlls/d3dx9_36/mesh.c:
//   Copyright (C) 2005 Henri Verbeet
//   Copyright (C) 2006 Ivan Gyurdiev
//   Copyright (C) 2009 David Adam
//   Copyright (C) 2010 Tony Wasserka
//   Copyright (C) 2011 Dylan Smith
//   Copyright (C) 2011 Michael Mc Donnell
//   Copyright (C) 2013 Christian Costa
// Wine 12.0-rc1 include/d3dx9math.inl:
//   Copyright (C) 2007 David Adam
//   Copyright (C) 2007 Tony Wasserka
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.

//! D3DX's math exports beyond the few in mod.rs: matrices, planes, quaternions, vectors, half
//! floats, FVF sizes and bounding volumes.
//!
//! Each one is Wine's (dlls/d3dx9_36/math.c, mesh.c and the inline helpers of
//! include/d3dx9math.inl) with the same f32 operations in the same order, so the results match
//! Wine's bit for bit where its code decides them (sinf/cosf/tanf/acosf/sqrtf are the vendored
//! libm's, as msvcrt's are). Like Wine, none of them checks its pointers unless noted.

use runtime::Context;

use super::{D3DERR_INVALIDCALL, S_OK};
use crate::com::note;

type M = [[f32; 4]; 4];
type V3 = [f32; 3];
type V4 = [f32; 4];

fn rd_m(ctx: &Context, addr: u32) -> M {
    ctx.memory.read(addr)
}

fn rd3(ctx: &Context, addr: u32) -> V3 {
    ctx.memory.read(addr)
}

fn rd4(ctx: &Context, addr: u32) -> V4 {
    ctx.memory.read(addr)
}

/// d3dx9math.inl D3DXMatrixIdentity.
fn identity() -> M {
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

/// d3dx9math.inl D3DXVec3Dot.
fn dot3(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// d3dx9math.inl D3DXVec3Length.
fn length3(v: V3) -> f32 {
    libm::sqrtf(v[0] * v[0] + v[1] * v[1] + v[2] * v[2])
}

/// d3dx9math.inl D3DXVec3Cross.
fn cross3(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// d3dx9math.inl D3DXVec3Subtract.
fn sub3(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// Wine: dlls/d3dx9_36/math.c D3DXVec3Normalize (a zero vector stays zero).
fn normalize3(v: V3) -> V3 {
    let norm = length3(v);
    if norm == 0.0 {
        [0.0; 3]
    } else {
        [v[0] / norm, v[1] / norm, v[2] / norm]
    }
}

/// Wine: dlls/d3dx9_36/math.c D3DXMatrixMultiply: each element m1[i][0]*m2[0][j] + ... + m1[i][3]*m2[3][j].
fn multiply(a: &M, b: &M) -> M {
    let mut out = [[0.0f32; 4]; 4];
    for (orow, arow) in out.iter_mut().zip(a) {
        for (j, o) in orow.iter_mut().enumerate() {
            let [b0, b1, b2, b3] = b.map(|r| r.get(j).copied().unwrap_or(0.0));
            *o = arow[0] * b0 + arow[1] * b1 + arow[2] * b2 + arow[3] * b3;
        }
    }
    out
}

/// Wine: dlls/d3dx9_36/math.c D3DXMatrixInverse: the inverse (Wine's cofactor order), or None when the
/// determinant is 0 (Wine returns NULL and leaves the output alone).
fn inverse(pm: &M) -> Option<(M, f32)> {
    let m = |i: usize, j: usize| pm.get(i).and_then(|r| r.get(j)).copied().unwrap_or(0.0);
    let mut t = [0f32; 3];
    let mut v = [0f32; 16];
    t[0] = m(2, 2) * m(3, 3) - m(2, 3) * m(3, 2);
    t[1] = m(1, 2) * m(3, 3) - m(1, 3) * m(3, 2);
    t[2] = m(1, 2) * m(2, 3) - m(1, 3) * m(2, 2);
    v[0] = m(1, 1) * t[0] - m(2, 1) * t[1] + m(3, 1) * t[2];
    v[4] = -m(1, 0) * t[0] + m(2, 0) * t[1] - m(3, 0) * t[2];

    t[0] = m(1, 0) * m(2, 1) - m(2, 0) * m(1, 1);
    t[1] = m(1, 0) * m(3, 1) - m(3, 0) * m(1, 1);
    t[2] = m(2, 0) * m(3, 1) - m(3, 0) * m(2, 1);
    v[8] = m(3, 3) * t[0] - m(2, 3) * t[1] + m(1, 3) * t[2];
    v[12] = -m(3, 2) * t[0] + m(2, 2) * t[1] - m(1, 2) * t[2];

    let det = m(0, 0) * v[0] + m(0, 1) * v[4] + m(0, 2) * v[8] + m(0, 3) * v[12];
    if det == 0.0 {
        return None;
    }

    t[0] = m(2, 2) * m(3, 3) - m(2, 3) * m(3, 2);
    t[1] = m(0, 2) * m(3, 3) - m(0, 3) * m(3, 2);
    t[2] = m(0, 2) * m(2, 3) - m(0, 3) * m(2, 2);
    v[1] = -m(0, 1) * t[0] + m(2, 1) * t[1] - m(3, 1) * t[2];
    v[5] = m(0, 0) * t[0] - m(2, 0) * t[1] + m(3, 0) * t[2];

    t[0] = m(0, 0) * m(2, 1) - m(2, 0) * m(0, 1);
    t[1] = m(3, 0) * m(0, 1) - m(0, 0) * m(3, 1);
    t[2] = m(2, 0) * m(3, 1) - m(3, 0) * m(2, 1);
    v[9] = -m(3, 3) * t[0] - m(2, 3) * t[1] - m(0, 3) * t[2];
    v[13] = m(3, 2) * t[0] + m(2, 2) * t[1] + m(0, 2) * t[2];

    t[0] = m(1, 2) * m(3, 3) - m(1, 3) * m(3, 2);
    t[1] = m(0, 2) * m(3, 3) - m(0, 3) * m(3, 2);
    t[2] = m(0, 2) * m(1, 3) - m(0, 3) * m(1, 2);
    v[2] = m(0, 1) * t[0] - m(1, 1) * t[1] + m(3, 1) * t[2];
    v[6] = -m(0, 0) * t[0] + m(1, 0) * t[1] - m(3, 0) * t[2];

    t[0] = m(0, 0) * m(1, 1) - m(1, 0) * m(0, 1);
    t[1] = m(3, 0) * m(0, 1) - m(0, 0) * m(3, 1);
    t[2] = m(1, 0) * m(3, 1) - m(3, 0) * m(1, 1);
    v[10] = m(3, 3) * t[0] + m(1, 3) * t[1] + m(0, 3) * t[2];
    v[14] = -m(3, 2) * t[0] - m(1, 2) * t[1] - m(0, 2) * t[2];

    t[0] = m(1, 2) * m(2, 3) - m(1, 3) * m(2, 2);
    t[1] = m(0, 2) * m(2, 3) - m(0, 3) * m(2, 2);
    t[2] = m(0, 2) * m(1, 3) - m(0, 3) * m(1, 2);
    v[3] = -m(0, 1) * t[0] + m(1, 1) * t[1] - m(2, 1) * t[2];
    v[7] = m(0, 0) * t[0] - m(1, 0) * t[1] + m(2, 0) * t[2];

    v[11] = -m(0, 0) * (m(1, 1) * m(2, 3) - m(1, 3) * m(2, 1))
        + m(1, 0) * (m(0, 1) * m(2, 3) - m(0, 3) * m(2, 1))
        - m(2, 0) * (m(0, 1) * m(1, 3) - m(0, 3) * m(1, 1));

    v[15] = m(0, 0) * (m(1, 1) * m(2, 2) - m(1, 2) * m(2, 1))
        - m(1, 0) * (m(0, 1) * m(2, 2) - m(0, 2) * m(2, 1))
        + m(2, 0) * (m(0, 1) * m(1, 2) - m(0, 2) * m(1, 1));

    let inv_det = 1.0f32 / det;
    let mut out = [[0f32; 4]; 4];
    for (row, vrow) in out.iter_mut().zip(v.chunks_exact(4)) {
        for (o, x) in row.iter_mut().zip(vrow) {
            *o = *x * inv_det;
        }
    }
    Some((out, det))
}

/// Wine: dlls/d3dx9_36/math.c D3DXVec3TransformCoord: (v, 1) * M divided by its w.
fn transform_coord(v: V3, m: &M) -> V3 {
    let norm = m[0][3] * v[0] + m[1][3] * v[1] + m[2][3] * v[2] + m[3][3];
    [
        (m[0][0] * v[0] + m[1][0] * v[1] + m[2][0] * v[2] + m[3][0]) / norm,
        (m[0][1] * v[0] + m[1][1] * v[1] + m[2][1] * v[2] + m[3][1]) / norm,
        (m[0][2] * v[0] + m[1][2] * v[1] + m[2][2] * v[2] + m[3][2]) / norm,
    ]
}

/// Wine: dlls/d3dx9_36/math.c D3DXMatrixRotationX (identity, then cos/sin in rows 1-2); returns pout.
#[win32_derive::dllexport]
pub fn D3DXMatrixRotationX(ctx: &mut Context, pOut: u32, angle: f32) -> u32 {
    note("D3DXMatrixRotationX");
    let mut m = identity();
    m[1][1] = libm::cosf(angle);
    m[2][2] = libm::cosf(angle);
    m[1][2] = libm::sinf(angle);
    m[2][1] = -libm::sinf(angle);
    ctx.memory.write(pOut, m);
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXMatrixRotationY; returns pout.
#[win32_derive::dllexport]
pub fn D3DXMatrixRotationY(ctx: &mut Context, pOut: u32, angle: f32) -> u32 {
    note("D3DXMatrixRotationY");
    let mut m = identity();
    m[0][0] = libm::cosf(angle);
    m[2][2] = libm::cosf(angle);
    m[0][2] = -libm::sinf(angle);
    m[2][0] = libm::sinf(angle);
    ctx.memory.write(pOut, m);
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXMatrixRotationZ; returns pout.
#[win32_derive::dllexport]
pub fn D3DXMatrixRotationZ(ctx: &mut Context, pOut: u32, angle: f32) -> u32 {
    note("D3DXMatrixRotationZ");
    let mut m = identity();
    m[0][0] = libm::cosf(angle);
    m[1][1] = libm::cosf(angle);
    m[0][1] = libm::sinf(angle);
    m[1][0] = -libm::sinf(angle);
    ctx.memory.write(pOut, m);
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXMatrixRotationAxis (the axis normalized first; a zero axis gives zeros);
/// returns out.
#[win32_derive::dllexport]
pub fn D3DXMatrixRotationAxis(ctx: &mut Context, pOut: u32, pV: u32, angle: f32) -> u32 {
    note("D3DXMatrixRotationAxis");
    let nv = normalize3(rd3(ctx, pV));
    let sangle = libm::sinf(angle);
    let cangle = libm::cosf(angle);
    let cdiff = 1.0f32 - cangle;
    let [x, y, z] = nv;
    let m: M = [
        [
            cdiff * x * x + cangle,
            cdiff * y * x + sangle * z,
            cdiff * z * x - sangle * y,
            0.0,
        ],
        [
            cdiff * x * y - sangle * z,
            cdiff * y * y + cangle,
            cdiff * z * y + sangle * x,
            0.0,
        ],
        [
            cdiff * x * z + sangle * y,
            cdiff * y * z - sangle * x,
            cdiff * z * z + cangle,
            0.0,
        ],
        [0.0, 0.0, 0.0, 1.0],
    ];
    ctx.memory.write(pOut, m);
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXMatrixRotationQuaternion (no normalization of q); returns pout.
#[win32_derive::dllexport]
pub fn D3DXMatrixRotationQuaternion(ctx: &mut Context, pOut: u32, pQ: u32) -> u32 {
    note("D3DXMatrixRotationQuaternion");
    let [x, y, z, w] = rd4(ctx, pQ);
    let mut m = identity();
    m[0][0] = 1.0f32 - 2.0f32 * (y * y + z * z);
    m[0][1] = 2.0f32 * (x * y + z * w);
    m[0][2] = 2.0f32 * (x * z - y * w);
    m[1][0] = 2.0f32 * (x * y - z * w);
    m[1][1] = 1.0f32 - 2.0f32 * (x * x + z * z);
    m[1][2] = 2.0f32 * (y * z + x * w);
    m[2][0] = 2.0f32 * (x * z + y * w);
    m[2][1] = 2.0f32 * (y * z - x * w);
    m[2][2] = 1.0f32 - 2.0f32 * (x * x + y * y);
    ctx.memory.write(pOut, m);
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXMatrixTranslation; returns pout.
#[win32_derive::dllexport]
pub fn D3DXMatrixTranslation(ctx: &mut Context, pOut: u32, x: f32, y: f32, z: f32) -> u32 {
    note("D3DXMatrixTranslation");
    let mut m = identity();
    m[3][0] = x;
    m[3][1] = y;
    m[3][2] = z;
    ctx.memory.write(pOut, m);
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXMatrixOrthoLH (no checks for w, h or zf == zn); returns pout.
#[win32_derive::dllexport]
pub fn D3DXMatrixOrthoLH(ctx: &mut Context, pOut: u32, w: f32, h: f32, zn: f32, zf: f32) -> u32 {
    note("D3DXMatrixOrthoLH");
    let mut m = identity();
    m[0][0] = 2.0f32 / w;
    m[1][1] = 2.0f32 / h;
    m[2][2] = 1.0f32 / (zf - zn);
    m[3][2] = zn / (zn - zf);
    ctx.memory.write(pOut, m);
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXMatrixOrthoOffCenterLH; returns pout.
#[win32_derive::dllexport]
pub fn D3DXMatrixOrthoOffCenterLH(
    ctx: &mut Context,
    pOut: u32,
    l: f32,
    r: f32,
    b: f32,
    t: f32,
    zn: f32,
    zf: f32,
) -> u32 {
    note("D3DXMatrixOrthoOffCenterLH");
    let mut m = identity();
    m[0][0] = 2.0f32 / (r - l);
    m[1][1] = 2.0f32 / (t - b);
    m[2][2] = 1.0f32 / (zf - zn);
    m[3][0] = -1.0f32 - 2.0f32 * l / (r - l);
    m[3][1] = 1.0f32 + 2.0f32 * t / (b - t);
    m[3][2] = zn / (zn - zf);
    ctx.memory.write(pOut, m);
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXMatrixPerspectiveFovLH; returns pout.
#[win32_derive::dllexport]
pub fn D3DXMatrixPerspectiveFovLH(
    ctx: &mut Context,
    pOut: u32,
    fovy: f32,
    aspect: f32,
    zn: f32,
    zf: f32,
) -> u32 {
    note("D3DXMatrixPerspectiveFovLH");
    let mut m = identity();
    m[0][0] = 1.0f32 / (aspect * libm::tanf(fovy / 2.0f32));
    m[1][1] = 1.0f32 / libm::tanf(fovy / 2.0f32);
    m[2][2] = zf / (zf - zn);
    m[2][3] = 1.0;
    m[3][2] = (zf * zn) / (zn - zf);
    m[3][3] = 0.0;
    ctx.memory.write(pOut, m);
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXMatrixLookAtRH: right = up x dir and upn = dir x right, each normalized
/// after both crosses (Wine's order); returns out.
#[win32_derive::dllexport]
pub fn D3DXMatrixLookAtRH(ctx: &mut Context, pOut: u32, pEye: u32, pAt: u32, pUp: u32) -> u32 {
    note("D3DXMatrixLookAtRH");
    let eye = rd3(ctx, pEye);
    let at = rd3(ctx, pAt);
    let up = rd3(ctx, pUp);
    let vec = normalize3(sub3(at, eye));
    let right = cross3(up, vec);
    let upn = cross3(vec, right);
    let right = normalize3(right);
    let upn = normalize3(upn);
    let m: M = [
        [-right[0], upn[0], -vec[0], 0.0],
        [-right[1], upn[1], -vec[1], 0.0],
        [-right[2], upn[2], -vec[2], 0.0],
        [dot3(right, eye), -dot3(upn, eye), dot3(vec, eye), 1.0],
    ];
    ctx.memory.write(pOut, m);
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXPlaneFromPointNormal: (n, -point.n), read in Wine's order; returns pout.
#[win32_derive::dllexport]
pub fn D3DXPlaneFromPointNormal(ctx: &mut Context, pOut: u32, pPoint: u32, pNormal: u32) -> u32 {
    note("D3DXPlaneFromPointNormal");
    let n = rd3(ctx, pNormal);
    plane_from_point_normal(ctx, pOut, pPoint, n);
    pOut
}

/// Wine's order: a, b and c are stored before the point is read for d, so a point that is the
/// output plane itself (tests/math.c D3DXPlaneTest) is read as the normal.
fn plane_from_point_normal(ctx: &mut Context, out: u32, point: u32, n: V3) {
    ctx.memory.write(out, n);
    let p = rd3(ctx, point);
    ctx.memory.write::<f32>(out.wrapping_add(12), -dot3(p, n));
}

/// Wine: dlls/d3dx9_36/math.c D3DXPlaneFromPoints: the normalized (v2-v1) x (v3-v1) through v1; returns pout.
#[win32_derive::dllexport]
pub fn D3DXPlaneFromPoints(ctx: &mut Context, pOut: u32, pV1: u32, pV2: u32, pV3: u32) -> u32 {
    note("D3DXPlaneFromPoints");
    let v1 = rd3(ctx, pV1);
    let v2 = rd3(ctx, pV2);
    let v3 = rd3(ctx, pV3);
    let n = normalize3(cross3(sub3(v2, v1), sub3(v3, v1)));
    plane_from_point_normal(ctx, pOut, pV1, n);
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXPlaneIntersectLine: NULL for a line parallel to the plane (n.dir == 0),
/// else pout.
#[win32_derive::dllexport]
pub fn D3DXPlaneIntersectLine(ctx: &mut Context, pOut: u32, pP: u32, pV1: u32, pV2: u32) -> u32 {
    note("D3DXPlaneIntersectLine");
    let p = rd4(ctx, pP);
    let v1 = rd3(ctx, pV1);
    let v2 = rd3(ctx, pV2);
    let normal = [p[0], p[1], p[2]];
    let direction = [v2[0] - v1[0], v2[1] - v1[1], v2[2] - v1[2]];
    let dot = dot3(normal, direction);
    if dot == 0.0 {
        return 0;
    }
    let temp = (p[3] + dot3(normal, v1)) / dot;
    ctx.memory.write(
        pOut,
        [
            v1[0] - temp * direction[0],
            v1[1] - temp * direction[1],
            v1[2] - temp * direction[2],
        ],
    );
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXPlaneNormalize: divided by |(a, b, c)|, or all zero when that is 0;
/// returns out.
#[win32_derive::dllexport]
pub fn D3DXPlaneNormalize(ctx: &mut Context, pOut: u32, pP: u32) -> u32 {
    note("D3DXPlaneNormalize");
    let p = rd4(ctx, pP);
    let norm = libm::sqrtf(p[0] * p[0] + p[1] * p[1] + p[2] * p[2]);
    let out = if norm != 0.0 {
        [p[0] / norm, p[1] / norm, p[2] / norm, p[3] / norm]
    } else {
        [0.0; 4]
    };
    ctx.memory.write(pOut, out);
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXPlaneTransform: M * plane (column-wise); returns pout.
#[win32_derive::dllexport]
pub fn D3DXPlaneTransform(ctx: &mut Context, pOut: u32, pPlane: u32, pM: u32) -> u32 {
    note("D3DXPlaneTransform");
    let [a, b, c, d] = rd4(ctx, pPlane);
    let m = rd_m(ctx, pM);
    let col = |j: usize| m.map(|row| row.get(j).copied().unwrap_or(0.0));
    let out: V4 = std::array::from_fn(|j| {
        let [m0, m1, m2, m3] = col(j);
        m0 * a + m1 * b + m2 * c + m3 * d
    });
    ctx.memory.write(pOut, out);
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXQuaternionMultiply: q1 * q2 in D3DX's order (q2 applied after q1);
/// returns pout.
#[win32_derive::dllexport]
pub fn D3DXQuaternionMultiply(ctx: &mut Context, pOut: u32, pQ1: u32, pQ2: u32) -> u32 {
    note("D3DXQuaternionMultiply");
    let q1 = rd4(ctx, pQ1);
    let q2 = rd4(ctx, pQ2);
    let out = [
        q2[3] * q1[0] + q2[0] * q1[3] + q2[1] * q1[2] - q2[2] * q1[1],
        q2[3] * q1[1] - q2[0] * q1[2] + q2[1] * q1[3] + q2[2] * q1[0],
        q2[3] * q1[2] + q2[0] * q1[1] - q2[1] * q1[0] + q2[2] * q1[3],
        q2[3] * q1[3] - q2[0] * q1[0] - q2[1] * q1[1] - q2[2] * q1[2],
    ];
    ctx.memory.write(pOut, out);
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXQuaternionNormalize: divided by its length (a zero quaternion gives NaNs,
/// as in Wine); returns out.
#[win32_derive::dllexport]
pub fn D3DXQuaternionNormalize(ctx: &mut Context, pOut: u32, pQ: u32) -> u32 {
    note("D3DXQuaternionNormalize");
    let q = rd4(ctx, pQ);
    let norm = libm::sqrtf(q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]);
    ctx.memory
        .write(pOut, [q[0] / norm, q[1] / norm, q[2] / norm, q[3] / norm]);
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXQuaternionRotationMatrix: from the trace when it is > 1, else from the
/// largest diagonal element; returns out.
#[win32_derive::dllexport]
pub fn D3DXQuaternionRotationMatrix(ctx: &mut Context, pOut: u32, pM: u32) -> u32 {
    note("D3DXQuaternionRotationMatrix");
    let m = rd_m(ctx, pM);
    let trace = m[0][0] + m[1][1] + m[2][2] + 1.0f32;
    let out = if trace > 1.0 {
        let s = 2.0f32 * libm::sqrtf(trace);
        [
            (m[1][2] - m[2][1]) / s,
            (m[2][0] - m[0][2]) / s,
            (m[0][1] - m[1][0]) / s,
            0.25f32 * s,
        ]
    } else {
        let mut maxi = 0;
        if m[1][1] > m[0][0] {
            maxi = 1;
        }
        let max = if maxi == 1 { m[1][1] } else { m[0][0] };
        if m[2][2] > max {
            maxi = 2;
        }
        match maxi {
            0 => {
                let s = 2.0f32 * libm::sqrtf(1.0f32 + m[0][0] - m[1][1] - m[2][2]);
                [
                    0.25f32 * s,
                    (m[0][1] + m[1][0]) / s,
                    (m[0][2] + m[2][0]) / s,
                    (m[1][2] - m[2][1]) / s,
                ]
            }
            1 => {
                let s = 2.0f32 * libm::sqrtf(1.0f32 + m[1][1] - m[0][0] - m[2][2]);
                [
                    (m[0][1] + m[1][0]) / s,
                    0.25f32 * s,
                    (m[1][2] + m[2][1]) / s,
                    (m[2][0] - m[0][2]) / s,
                ]
            }
            _ => {
                let s = 2.0f32 * libm::sqrtf(1.0f32 + m[2][2] - m[0][0] - m[1][1]);
                [
                    (m[0][2] + m[2][0]) / s,
                    (m[1][2] + m[2][1]) / s,
                    0.25f32 * s,
                    (m[0][1] - m[1][0]) / s,
                ]
            }
        }
    };
    ctx.memory.write(pOut, out);
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXQuaternionToAxisAngle: the axis is (x, y, z) as it is, the angle
/// 2 acos(w); either output may be NULL. Returns nothing.
#[win32_derive::dllexport]
pub fn D3DXQuaternionToAxisAngle(ctx: &mut Context, pQ: u32, pAxis: u32, pAngle: u32) {
    note("D3DXQuaternionToAxisAngle");
    let q = rd4(ctx, pQ);
    if pAxis != 0 {
        ctx.memory.write(pAxis, [q[0], q[1], q[2]]);
    }
    if pAngle != 0 {
        ctx.memory.write::<f32>(pAngle, 2.0f32 * libm::acosf(q[3]));
    }
}

/// Wine: dlls/d3dx9_36/math.c D3DXQuaternionSlerp: the shorter arc (t negated for a negative dot), linear
/// when 1 - dot <= 0.001; returns out.
#[win32_derive::dllexport]
pub fn D3DXQuaternionSlerp(ctx: &mut Context, pOut: u32, pQ1: u32, pQ2: u32, t: f32) -> u32 {
    note("D3DXQuaternionSlerp");
    let q1 = rd4(ctx, pQ1);
    let q2 = rd4(ctx, pQ2);
    let mut t = t;
    let mut temp = 1.0f32 - t;
    let mut dot = q1[0] * q2[0] + q1[1] * q2[1] + q1[2] * q2[2] + q1[3] * q2[3];
    if dot < 0.0 {
        t = -t;
        dot = -dot;
    }
    if 1.0f32 - dot > 0.001f32 {
        let theta = libm::acosf(dot);
        temp = libm::sinf(theta * temp) / libm::sinf(theta);
        t = libm::sinf(theta * t) / libm::sinf(theta);
    }
    let mut out = [0.0f32; 4];
    for ((o, a), b) in out.iter_mut().zip(q1).zip(q2) {
        *o = temp * a + t * b;
    }
    ctx.memory.write(pOut, out);
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXVec2Normalize (a zero vector stays zero); returns pout.
#[win32_derive::dllexport]
pub fn D3DXVec2Normalize(ctx: &mut Context, pOut: u32, pV: u32) -> u32 {
    note("D3DXVec2Normalize");
    let v: [f32; 2] = ctx.memory.read(pV);
    let norm = libm::sqrtf(v[0] * v[0] + v[1] * v[1]);
    let out = if norm == 0.0 {
        [0.0; 2]
    } else {
        [v[0] / norm, v[1] / norm]
    };
    ctx.memory.write(pOut, out);
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXVec3CatmullRom; returns pout.
#[win32_derive::dllexport]
pub fn D3DXVec3CatmullRom(
    ctx: &mut Context,
    pOut: u32,
    pV0: u32,
    pV1: u32,
    pV2: u32,
    pV3: u32,
    s: f32,
) -> u32 {
    note("D3DXVec3CatmullRom");
    let v0 = rd3(ctx, pV0);
    let v1 = rd3(ctx, pV1);
    let v2 = rd3(ctx, pV2);
    let v3 = rd3(ctx, pV3);
    let mut out = [0.0f32; 3];
    for (i, o) in out.iter_mut().enumerate() {
        let get = |v: V3| v.get(i).copied().unwrap_or(0.0);
        let (p0, p1, p2, p3) = (get(v0), get(v1), get(v2), get(v3));
        *o = 0.5f32
            * (2.0f32 * p1
                + (p2 - p0) * s
                + (2.0f32 * p0 - 5.0f32 * p1 + 4.0f32 * p2 - p3) * s * s
                + (p3 - 3.0f32 * p2 + 3.0f32 * p1 - p0) * s * s * s);
    }
    ctx.memory.write(pOut, out);
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXVec3Hermite; returns pout.
#[win32_derive::dllexport]
pub fn D3DXVec3Hermite(
    ctx: &mut Context,
    pOut: u32,
    pV1: u32,
    pT1: u32,
    pV2: u32,
    pT2: u32,
    s: f32,
) -> u32 {
    note("D3DXVec3Hermite");
    let v1 = rd3(ctx, pV1);
    let t1 = rd3(ctx, pT1);
    let v2 = rd3(ctx, pV2);
    let t2 = rd3(ctx, pT2);
    let h1 = 2.0f32 * s * s * s - 3.0f32 * s * s + 1.0f32;
    let h2 = s * s * s - 2.0f32 * s * s + s;
    let h3 = -2.0f32 * s * s * s + 3.0f32 * s * s;
    let h4 = s * s * s - s * s;
    let mut out = [0.0f32; 3];
    for (i, o) in out.iter_mut().enumerate() {
        let get = |v: V3| v.get(i).copied().unwrap_or(0.0);
        *o = h1 * get(v1) + h2 * get(t1) + h3 * get(v2) + h4 * get(t2);
    }
    ctx.memory.write(pOut, out);
    pOut
}

/// D3DVIEWPORT9 { X, Y, Width, Height (DWORDs), MinZ, MaxZ }.
fn viewport(ctx: &Context, addr: u32) -> ([f32; 4], f32, f32) {
    let [x, y, w, h]: [u32; 4] = ctx.memory.read(addr);
    let [min_z, max_z]: [f32; 2] = ctx.memory.read(addr.wrapping_add(16));
    ([x as f32, y as f32, w as f32, h as f32], min_z, max_z)
}

/// The product world * view * projection Wine's Project/Unproject build (each may be NULL).
fn wvp(ctx: &Context, projection: u32, view: u32, world: u32) -> M {
    let mut m = identity();
    for p in [world, view, projection] {
        if p != 0 {
            m = multiply(&m, &rd_m(ctx, p));
        }
    }
    m
}

/// Wine: dlls/d3dx9_36/math.c D3DXVec3Project: transformed by world*view*projection, then mapped to the
/// viewport when there is one; returns pout.
#[win32_derive::dllexport]
pub fn D3DXVec3Project(
    ctx: &mut Context,
    pOut: u32,
    pV: u32,
    pViewport: u32,
    pProjection: u32,
    pView: u32,
    pWorld: u32,
) -> u32 {
    note("D3DXVec3Project");
    let m = wvp(ctx, pProjection, pView, pWorld);
    let mut out = transform_coord(rd3(ctx, pV), &m);
    if pViewport != 0 {
        let ([x, y, w, h], min_z, max_z) = viewport(ctx, pViewport);
        out[0] = x + (1.0f32 + out[0]) * w / 2.0f32;
        out[1] = y + (1.0f32 - out[1]) * h / 2.0f32;
        out[2] = min_z + out[2] * (max_z - min_z);
    }
    ctx.memory.write(pOut, out);
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXVec3Unproject: the viewport mapping undone, then transformed by the
/// inverse of world*view*projection (left as it is when singular); returns out.
#[win32_derive::dllexport]
pub fn D3DXVec3Unproject(
    ctx: &mut Context,
    pOut: u32,
    pV: u32,
    pViewport: u32,
    pProjection: u32,
    pView: u32,
    pWorld: u32,
) -> u32 {
    note("D3DXVec3Unproject");
    let mut m = wvp(ctx, pProjection, pView, pWorld);
    if let Some((inv, _)) = inverse(&m) {
        m = inv;
    }
    let mut out = rd3(ctx, pV);
    if pViewport != 0 {
        let ([x, y, w, h], min_z, max_z) = viewport(ctx, pViewport);
        out[0] = 2.0f32 * (out[0] - x) / w - 1.0f32;
        out[1] = 1.0f32 - 2.0f32 * (out[1] - y) / h;
        out[2] = (out[2] - min_z) / (max_z - min_z);
    }
    ctx.memory.write(pOut, transform_coord(out, &m));
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXVec3TransformCoord; returns pout.
#[win32_derive::dllexport]
pub fn D3DXVec3TransformCoord(ctx: &mut Context, pOut: u32, pV: u32, pM: u32) -> u32 {
    note("D3DXVec3TransformCoord");
    let out = transform_coord(rd3(ctx, pV), &rd_m(ctx, pM));
    ctx.memory.write(pOut, out);
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXVec3TransformCoordArray: element i from in + instride*i to
/// out + outstride*i, in order (overlapping arrays behave as in Wine); returns out.
#[win32_derive::dllexport]
pub fn D3DXVec3TransformCoordArray(
    ctx: &mut Context,
    pOut: u32,
    OutStride: u32,
    pV: u32,
    VStride: u32,
    pM: u32,
    n: u32,
) -> u32 {
    note("D3DXVec3TransformCoordArray");
    let m = rd_m(ctx, pM);
    for i in 0..n {
        let v = rd3(ctx, pV.wrapping_add(VStride.wrapping_mul(i)));
        ctx.memory.write(
            pOut.wrapping_add(OutStride.wrapping_mul(i)),
            transform_coord(v, &m),
        );
    }
    pOut
}

/// Wine: dlls/d3dx9_36/math.c D3DXVec3TransformNormal: v * the upper 3x3 of M; returns pout.
#[win32_derive::dllexport]
pub fn D3DXVec3TransformNormal(ctx: &mut Context, pOut: u32, pV: u32, pM: u32) -> u32 {
    note("D3DXVec3TransformNormal");
    let v = rd3(ctx, pV);
    let m = rd_m(ctx, pM);
    let col = |j: usize| m.map(|row| row.get(j).copied().unwrap_or(0.0));
    let out: V3 = std::array::from_fn(|j| {
        let [m0, m1, m2, _] = col(j);
        m0 * v[0] + m1 * v[1] + m2 * v[2]
    });
    ctx.memory.write(pOut, out);
    pOut
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c float_32_to_16: round half to even, overflow and infinity to 0x7fff
/// (0xffff negative; native d3dx9 has no half infinity), NaN as infinity, denormals kept.
pub(super) fn float_32_to_16(input: f32) -> u16 {
    let mut exp: i32 = 0;
    let mut tmp = input.abs();
    let sign = input.is_sign_negative();
    if input.is_infinite() || input.is_nan() {
        return if sign { 0xffff } else { 0x7fff };
    }
    if input == 0.0 {
        return if sign { 0x8000 } else { 0x0000 };
    }
    if tmp < 1024.0 {
        while tmp < 1024.0 {
            tmp *= 2.0;
            exp = exp.wrapping_sub(1);
        }
    } else if tmp >= 2048.0 {
        while tmp >= 2048.0 {
            tmp /= 2.0;
            exp = exp.wrapping_add(1);
        }
    }
    exp = exp.wrapping_add(10 + 15);
    let origexp = exp;
    let mut mantissa = tmp as u32;
    let frac = tmp - mantissa as f32;
    if (frac == 0.5 && mantissa & 1 == 1) || frac > 0.5 {
        mantissa = mantissa.wrapping_add(1);
    }
    if mantissa == 2048 {
        mantissa = 1024;
        exp = exp.wrapping_add(1);
    }
    let ret: u32 = if exp > 31 {
        0x7fff
    } else if exp <= 0 {
        if exp < -11 {
            return if sign { 0x8000 } else { 0x0000 };
        }
        let exp = origexp;
        let mut mantissa = (tmp * (1u32 << 13) as f32) as u32;
        let shift = 1i32.wrapping_sub(exp).clamp(0, 31) as u32;
        mantissa >>= shift;
        mantissa = mantissa.wrapping_sub(!(mantissa >> 13) & 1);
        mantissa >>= 12;
        let rounding = mantissa & 1;
        mantissa >>= 1;
        mantissa.wrapping_add(rounding)
    } else {
        ((exp as u32) << 10) | (mantissa & 0x3ff)
    };
    (ret as u16) | if sign { 0x8000 } else { 0 }
}

/// Wine: dlls/d3dx9_36/math.c D3DXFloat32To16Array: n halves, each float_32_to_16; returns pout.
#[win32_derive::dllexport]
pub fn D3DXFloat32To16Array(ctx: &mut Context, pOut: u32, pIn: u32, n: u32) -> u32 {
    note("D3DXFloat32To16Array");
    for i in 0..n {
        let f: f32 = ctx.memory.read(pIn.wrapping_add(i.wrapping_mul(4)));
        ctx.memory
            .write::<u16>(pOut.wrapping_add(i.wrapping_mul(2)), float_32_to_16(f));
    }
    pOut
}

const D3DFVF_POSITION_MASK: u32 = 0x400e;
const D3DFVF_XYZ: u32 = 0x002;
const D3DFVF_XYZRHW: u32 = 0x004;
const D3DFVF_XYZB1: u32 = 0x006;
const D3DFVF_XYZB2: u32 = 0x008;
const D3DFVF_XYZB3: u32 = 0x00a;
const D3DFVF_XYZB4: u32 = 0x00c;
const D3DFVF_XYZB5: u32 = 0x00e;
const D3DFVF_XYZW: u32 = 0x4002;
const D3DFVF_NORMAL: u32 = 0x010;
const D3DFVF_PSIZE: u32 = 0x020;
const D3DFVF_DIFFUSE: u32 = 0x040;
const D3DFVF_SPECULAR: u32 = 0x080;

/// Wine: dlls/d3dx9_36/mesh.c D3DXGetFVFVertexSize: the position, normal, colours, point size and each of
/// the (FVF >> 8) & 0xf texture coordinate sets (1-4 floats by its TEXCOORDSIZE bits).
#[win32_derive::dllexport]
pub fn D3DXGetFVFVertexSize(_ctx: &mut Context, FVF: u32) -> u32 {
    note("D3DXGetFVFVertexSize");
    let mut size: u32 = 0;
    if FVF & D3DFVF_NORMAL != 0 {
        size = size.wrapping_add(12);
    }
    for flag in [D3DFVF_DIFFUSE, D3DFVF_SPECULAR, D3DFVF_PSIZE] {
        if FVF & flag != 0 {
            size = size.wrapping_add(4);
        }
    }
    size = size.wrapping_add(match FVF & D3DFVF_POSITION_MASK {
        D3DFVF_XYZ => 12,
        D3DFVF_XYZRHW | D3DFVF_XYZB1 | D3DFVF_XYZW => 16,
        D3DFVF_XYZB2 => 20,
        D3DFVF_XYZB3 => 24,
        D3DFVF_XYZB4 => 28,
        D3DFVF_XYZB5 => 32,
        _ => 0,
    });
    let textures = (FVF & 0xf00) >> 8;
    for i in 0..textures {
        // Wine: Get_TexCoord_Size_From_FVF: ((FVF >> (16 + 2i)) + 1) & 3) + 1.
        let shift = 16u32.wrapping_add(i.wrapping_mul(2)) & 31;
        let floats = ((FVF >> shift).wrapping_add(1) & 3).wrapping_add(1);
        size = size.wrapping_add(floats.wrapping_mul(4));
    }
    size
}

/// Wine: dlls/d3dx9_36/math.c D3DXComputeBoundingBox: D3DERR_INVALIDCALL for a NULL positions, min or max
/// pointer; else the componentwise min and max of the vertices (min and max start at the
/// first position, so 0 vertices give it), D3D_OK.
#[win32_derive::dllexport]
pub fn D3DXComputeBoundingBox(
    ctx: &mut Context,
    pFirstPosition: u32,
    NumVertices: u32,
    dwStride: u32,
    pMin: u32,
    pMax: u32,
) -> u32 {
    note("D3DXComputeBoundingBox");
    if pFirstPosition == 0 || pMin == 0 || pMax == 0 {
        return D3DERR_INVALIDCALL;
    }
    let mut min = rd3(ctx, pFirstPosition);
    let mut max = min;
    for i in 0..NumVertices {
        let v = rd3(ctx, pFirstPosition.wrapping_add(dwStride.wrapping_mul(i)));
        for ((lo, hi), x) in min.iter_mut().zip(max.iter_mut()).zip(v) {
            if x < *lo {
                *lo = x;
            }
            if x > *hi {
                *hi = x;
            }
        }
    }
    ctx.memory.write(pMin, min);
    ctx.memory.write(pMax, max);
    S_OK
}

/// Wine: dlls/d3dx9_36/math.c D3DXComputeBoundingSphere: D3DERR_INVALIDCALL for a NULL positions, center
/// or radius pointer; else the centroid and the largest distance from it, D3D_OK (0 vertices
/// give a NaN center and radius 0, as in Wine).
#[win32_derive::dllexport]
pub fn D3DXComputeBoundingSphere(
    ctx: &mut Context,
    pFirstPosition: u32,
    NumVertices: u32,
    dwStride: u32,
    pCenter: u32,
    pRadius: u32,
) -> u32 {
    note("D3DXComputeBoundingSphere");
    if pFirstPosition == 0 || pCenter == 0 || pRadius == 0 {
        return D3DERR_INVALIDCALL;
    }
    let at = |i: u32| pFirstPosition.wrapping_add(dwStride.wrapping_mul(i));
    let mut temp = [0.0f32; 3];
    for i in 0..NumVertices {
        let v = rd3(ctx, at(i));
        temp = [temp[0] + v[0], temp[1] + v[1], temp[2] + v[2]];
    }
    let scale = 1.0f32 / NumVertices as f32;
    let center = [temp[0] * scale, temp[1] * scale, temp[2] * scale];
    let mut radius = 0.0f32;
    for i in 0..NumVertices {
        let d = length3(sub3(rd3(ctx, at(i)), center));
        if d > radius {
            radius = d;
        }
    }
    ctx.memory.write(pCenter, center);
    ctx.memory.write::<f32>(pRadius, radius);
    S_OK
}
