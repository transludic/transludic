// SPDX-License-Identifier: Apache-2.0 AND SGI-B-2.0
// `perspective_matrix`, `normalize3`, `cross3`, `look_at_rotation`, `gluPerspective`,
// `gluLookAt`, `gluUnProject`, `gluSphere` and `gluErrorString` follow SGI GLU (libutil/project.c,
// libutil/quad.c and libutil/error.c; Wine carries the first two in dlls/glu32), under the SGI Free Software
// License B, version 2.0; the rest is Apache-2.0. See NOTICE and doc/LICENSING.md.
// SGI GLU libutil/project.c, libutil/quad.c, libutil/error.c:
//   Copyright (C) 1991-2000 Silicon Graphics, Inc. All Rights Reserved.
// The permission notice: LICENSES/SGI-B-2.0.txt (http://oss.sgi.com/projects/FreeB/).
//! glu32.dll: OpenGL Utility Library projection matrices and quadric sphere tessellation.
// provenance-default: wine-informed (dlls/glu32/project.c, dlls/glu32/quad.c, dlls/glu32/glu32.spec)

#![allow(non_snake_case)]

use std::collections::HashMap;
use std::f64::consts::PI;
use std::sync::Mutex;

use runtime::Context;

const GL_POINTS: u32 = 0x0000;
const GL_LINE_LOOP: u32 = 0x0002;
const GL_LINE_STRIP: u32 = 0x0003;
const GL_TRIANGLE_FAN: u32 = 0x0006;
const GL_QUAD_STRIP: u32 = 0x0008;

const GLU_SMOOTH: u32 = 100000;
const GLU_FLAT: u32 = 100001;
const GLU_NONE: u32 = 100002;
const GLU_POINT: u32 = 100010;
const GLU_LINE: u32 = 100011;
const GLU_FILL: u32 = 100012;
const GLU_SILHOUETTE: u32 = 100013;
const GLU_OUTSIDE: u32 = 100020;
const GLU_INSIDE: u32 = 100021;

const GLU_INVALID_ENUM: i32 = 100900;
const GLU_INVALID_VALUE: i32 = 100901;
const GLU_OUT_OF_MEMORY: i32 = 100902;

const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_RED: u32 = 0x1903;
const GL_ALPHA: u32 = 0x1906;
const GL_RGB: u32 = 0x1907;
const GL_RGBA: u32 = 0x1908;
const GL_LUMINANCE: u32 = 0x1909;
const GL_LUMINANCE_ALPHA: u32 = 0x190A;
const GL_BGR: u32 = 0x80E0;
const GL_BGRA: u32 = 0x80E1;

static ERROR_STRINGS: Mutex<Option<HashMap<u32, u32>>> = Mutex::new(None);

#[derive(Clone, Copy, Debug)]
struct Quadric {
    normals: u32,
    texture_coords: bool,
    orientation: u32,
    draw_style: u32,
}

impl Default for Quadric {
    fn default() -> Self {
        Self {
            normals: GLU_SMOOTH,
            texture_coords: false,
            orientation: GLU_OUTSIDE,
            draw_style: GLU_FILL,
        }
    }
}

struct QuadricTable {
    next_id: u32,
    items: HashMap<u32, Quadric>,
}

impl QuadricTable {
    fn new() -> Self {
        Self {
            next_id: 0x6100_0001,
            items: HashMap::new(),
        }
    }
}

static QUADRICS: Mutex<Option<QuadricTable>> = Mutex::new(None);

fn with_quadrics<R>(f: impl FnOnce(&mut QuadricTable) -> R) -> R {
    let mut guard = QUADRICS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let table = guard.get_or_insert_with(QuadricTable::new);
    f(table)
}

/// Multiply the active OpenGL matrix by column-major 4x4 matrix `m` using a temporary saved
/// scratch slot in guest memory so display-list recording and all GL backends stay consistent.
fn mult_matrix_d(ctx: &mut Context, m: &[f64; 16]) {
    let mut bytes = [0u8; 128];
    for (dst, &val) in bytes.chunks_exact_mut(8).zip(m.iter()) {
        for (d, s) in dst.iter_mut().zip(val.to_le_bytes()) {
            *d = s;
        }
    }
    // Prefer space just below the guest stack pointer; fall back to a low page if needed.
    let candidates = [ctx.cpu.regs.esp.wrapping_sub(128) & !7, 0x1000];
    for scratch in candidates {
        let mut saved = [0u8; 128];
        let Some(orig) = crate::guest::bytes(&ctx.memory, scratch, 128) else {
            continue;
        };
        for (d, &s) in saved.iter_mut().zip(orig.iter()) {
            *d = s;
        }
        if !crate::guest::write_bytes(&mut ctx.memory, scratch, &bytes) {
            continue;
        }
        crate::opengl32::glMultMatrixd(ctx, scratch);
        let _ = crate::guest::write_bytes(&mut ctx.memory, scratch, &saved);
        return;
    }
}

/// Compute the column-major perspective projection matrix defined by GLU's `gluPerspective`.
// provenance: other-SGI-B-2.0 dlls/glu32/project.c gluPerspective (SGI-B-2.0)
fn perspective_matrix(fovy: f64, aspect: f64, z_near: f64, z_far: f64) -> Option<[f64; 16]> {
    let delta_z = z_far - z_near;
    let radians = fovy * 0.5 * PI / 180.0;
    let sine = radians.sin();
    if delta_z == 0.0 || sine == 0.0 || aspect == 0.0 {
        return None;
    }
    let cotangent = radians.cos() / sine;
    let mut m = [0.0f64; 16];
    m[0] = cotangent / aspect;
    m[5] = cotangent;
    m[10] = -(z_far + z_near) / delta_z;
    m[11] = -1.0;
    m[14] = -2.0 * z_near * z_far / delta_z;
    Some(m)
}

// provenance: other-SGI-B-2.0 dlls/glu32/project.c normalize (SGI-B-2.0)
fn normalize3(v: [f64; 3]) -> [f64; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len == 0.0 {
        v
    } else {
        [v[0] / len, v[1] / len, v[2] / len]
    }
}

// provenance: other-SGI-B-2.0 dlls/glu32/project.c cross (SGI-B-2.0)
fn cross3(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Compute the column-major viewing rotation matrix defined by GLU's `gluLookAt`.
// provenance: other-SGI-B-2.0 dlls/glu32/project.c gluLookAt (SGI-B-2.0)
fn look_at_rotation(eye: [f64; 3], center: [f64; 3], up_in: [f64; 3]) -> [f64; 16] {
    let forward = normalize3([center[0] - eye[0], center[1] - eye[1], center[2] - eye[2]]);
    let side = normalize3(cross3(forward, up_in));
    let up = cross3(side, forward);
    [
        side[0],
        up[0],
        -forward[0],
        0.0,
        side[1],
        up[1],
        -forward[1],
        0.0,
        side[2],
        up[2],
        -forward[2],
        0.0,
        0.0,
        0.0,
        0.0,
        1.0,
    ]
}

/// Set up a perspective projection matrix on the current OpenGL matrix stack.
// provenance: other-SGI-B-2.0 dlls/glu32/project.c gluPerspective (SGI-B-2.0)
// Wine: dlls/glu32/project.c gluPerspective
#[win32_derive::dllexport]
pub fn gluPerspective(ctx: &mut Context, fovy: f64, aspect: f64, zNear: f64, zFar: f64) {
    if let Some(m) = perspective_matrix(fovy, aspect, zNear, zFar) {
        mult_matrix_d(ctx, &m);
    }
}

/// Define a viewing transformation on the current OpenGL matrix stack.
// provenance: other-SGI-B-2.0 dlls/glu32/project.c gluLookAt (SGI-B-2.0)
// Wine: dlls/glu32/project.c gluLookAt
#[win32_derive::dllexport]
pub fn gluLookAt(
    ctx: &mut Context,
    eyeX: f64,
    eyeY: f64,
    eyeZ: f64,
    centerX: f64,
    centerY: f64,
    centerZ: f64,
    upX: f64,
    upY: f64,
    upZ: f64,
) {
    let m = look_at_rotation(
        [eyeX, eyeY, eyeZ],
        [centerX, centerY, centerZ],
        [upX, upY, upZ],
    );
    mult_matrix_d(ctx, &m);
    crate::opengl32::glTranslated(ctx, -eyeX, -eyeY, -eyeZ);
}

/// Allocate and initialize a new GLUquadric object handle.
// Wine: dlls/glu32/quad.c gluNewQuadric
#[win32_derive::dllexport]
pub fn gluNewQuadric(_ctx: &mut Context) -> u32 {
    with_quadrics(|table| {
        let id = table.next_id;
        table.next_id = table.next_id.wrapping_add(1).max(0x6100_0001);
        table.items.insert(id, Quadric::default());
        id
    })
}

/// Free a GLUquadric object handle previously created by `gluNewQuadric`.
// Wine: dlls/glu32/quad.c gluDeleteQuadric
#[win32_derive::dllexport]
pub fn gluDeleteQuadric(_ctx: &mut Context, quad: u32) {
    if quad == 0 {
        return;
    }
    with_quadrics(|table| {
        table.items.remove(&quad);
    });
}

/// Set the draw style (`GLU_POINT`, `GLU_LINE`, `GLU_FILL`, `GLU_SILHOUETTE`) on a quadric.
// GLU 1.3 specification. Wine: dlls/glu32/glu32.spec gluQuadricDrawStyle (the export)
#[win32_derive::dllexport]
pub fn gluQuadricDrawStyle(_ctx: &mut Context, quad: u32, draw: u32) {
    if !matches!(draw, GLU_POINT | GLU_LINE | GLU_FILL | GLU_SILHOUETTE) {
        return;
    }
    with_quadrics(|table| {
        if let Some(q) = table.items.get_mut(&quad) {
            q.draw_style = draw;
        }
    });
}

/// Set the normal generation mode (`GLU_NONE`, `GLU_FLAT`, `GLU_SMOOTH`) on a quadric.
// GLU 1.3 specification. Wine: dlls/glu32/glu32.spec gluQuadricNormals (the export)
#[win32_derive::dllexport]
pub fn gluQuadricNormals(_ctx: &mut Context, quad: u32, normal: u32) {
    if !matches!(normal, GLU_NONE | GLU_FLAT | GLU_SMOOTH) {
        return;
    }
    with_quadrics(|table| {
        if let Some(q) = table.items.get_mut(&quad) {
            q.normals = normal;
        }
    });
}

/// Enable or disable texture coordinate generation on a quadric.
// GLU 1.3 specification. Wine: dlls/glu32/glu32.spec gluQuadricTexture (the export)
#[win32_derive::dllexport]
pub fn gluQuadricTexture(_ctx: &mut Context, quad: u32, texture: u32) {
    with_quadrics(|table| {
        if let Some(q) = table.items.get_mut(&quad) {
            q.texture_coords = texture != 0;
        }
    });
}

/// Set the surface orientation (`GLU_OUTSIDE` or `GLU_INSIDE`) on a quadric.
// GLU 1.3 specification. Wine: dlls/glu32/glu32.spec gluQuadricOrientation (the export)
#[win32_derive::dllexport]
pub fn gluQuadricOrientation(_ctx: &mut Context, quad: u32, orientation: u32) {
    if !matches!(orientation, GLU_OUTSIDE | GLU_INSIDE) {
        return;
    }
    with_quadrics(|table| {
        if let Some(q) = table.items.get_mut(&quad) {
            q.orientation = orientation;
        }
    });
}

/// Define a 2D orthographic projection matrix (`glOrtho(left, right, bottom, top, -1, 1)`).
// GLU 1.3 specification. Wine: dlls/glu32/glu32.spec gluOrtho2D (the export)
#[win32_derive::dllexport]
pub fn gluOrtho2D(ctx: &mut Context, left: f64, right: f64, bottom: f64, top: f64) {
    crate::opengl32::glOrtho(ctx, left, right, bottom, top, -1.0, 1.0);
}

fn read_f64_mat4(mem: &runtime::Memory, addr: u32) -> Option<[f64; 16]> {
    let raw = crate::guest::user_bytes(mem, addr, 128)?;
    let mut out = [0.0f64; 16];
    for (slot, chunk) in out.iter_mut().zip(raw.chunks_exact(8)) {
        let arr = <[u8; 8]>::try_from(chunk).ok()?;
        *slot = f64::from_le_bytes(arr);
    }
    Some(out)
}

fn read_i32_vec4(mem: &runtime::Memory, addr: u32) -> Option<[i32; 4]> {
    let raw = crate::guest::user_bytes(mem, addr, 16)?;
    let mut out = [0i32; 4];
    for (slot, chunk) in out.iter_mut().zip(raw.chunks_exact(4)) {
        let arr = <[u8; 4]>::try_from(chunk).ok()?;
        *slot = i32::from_le_bytes(arr);
    }
    Some(out)
}

/// Multiply column-major 4x4 matrix `m` by 4-vector `v`.
fn mul_mat4_vec4(m: &[f64; 16], v: [f64; 4]) -> [f64; 4] {
    [
        m[0] * v[0] + m[4] * v[1] + m[8] * v[2] + m[12] * v[3],
        m[1] * v[0] + m[5] * v[1] + m[9] * v[2] + m[13] * v[3],
        m[2] * v[0] + m[6] * v[1] + m[10] * v[2] + m[14] * v[3],
        m[3] * v[0] + m[7] * v[1] + m[11] * v[2] + m[15] * v[3],
    ]
}

/// Multiply two column-major 4x4 matrices `a * b`.
fn mul_mat4(a: &[f64; 16], b: &[f64; 16]) -> [f64; 16] {
    let mut out = [0.0f64; 16];
    for (to, from) in out
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(b.as_chunks::<4>().0)
    {
        *to = mul_mat4_vec4(a, *from);
    }
    out
}

/// Invert a column-major 4x4 matrix via Gauss-Jordan elimination with partial pivoting.
fn invert_mat4(m: &[f64; 16]) -> Option<[f64; 16]> {
    // Row-major augmented [A | I].
    let [
        m00,
        m10,
        m20,
        m30,
        m01,
        m11,
        m21,
        m31,
        m02,
        m12,
        m22,
        m32,
        m03,
        m13,
        m23,
        m33,
    ] = *m;
    let mut aug = [
        [m00, m01, m02, m03, 1.0, 0.0, 0.0, 0.0],
        [m10, m11, m12, m13, 0.0, 1.0, 0.0, 0.0],
        [m20, m21, m22, m23, 0.0, 0.0, 1.0, 0.0],
        [m30, m31, m32, m33, 0.0, 0.0, 0.0, 1.0],
    ];
    let at = |row: &[f64; 8], col: usize| row.get(col).copied().unwrap_or(0.0);
    for col in 0..4usize {
        let mut pivot_row = col;
        let mut pivot = 0.0f64;
        for (r, row) in aug.iter().enumerate().skip(col) {
            let v = at(row, col);
            if r == col || v.abs() > pivot.abs() {
                pivot = v;
                pivot_row = r;
            }
        }
        if !pivot.is_finite() || pivot.abs() < 1e-18 {
            return None;
        }
        if pivot_row != col {
            aug.swap(col, pivot_row);
        }
        let inv_diag = 1.0 / pivot;
        let pivot_vals = aug.get(col)?.map(|v| v * inv_diag);
        *aug.get_mut(col)? = pivot_vals;
        for (r, row) in aug.iter_mut().enumerate() {
            if r == col {
                continue;
            }
            let factor = at(row, col);
            if factor != 0.0 {
                for (dst, &pv) in row.iter_mut().zip(pivot_vals.iter()) {
                    *dst -= factor * pv;
                }
            }
        }
    }
    let [
        [_, _, _, _, i00, i01, i02, i03],
        [_, _, _, _, i10, i11, i12, i13],
        [_, _, _, _, i20, i21, i22, i23],
        [_, _, _, _, i30, i31, i32, i33],
    ] = aug;
    let inv = [
        i00, i10, i20, i30, i01, i11, i21, i31, i02, i12, i22, i32, i03, i13, i23, i33,
    ];
    inv.iter().all(|v| v.is_finite()).then_some(inv)
}

/// Map object coordinates to window coordinates (`GL_TRUE` on success, `GL_FALSE` on failure).
// GLU 1.3 specification. Wine: dlls/glu32/glu32.spec gluProject (the export)
#[win32_derive::dllexport]
pub fn gluProject(
    ctx: &mut Context,
    objX: f64,
    objY: f64,
    objZ: f64,
    model: u32,
    proj: u32,
    view: u32,
    winX: u32,
    winY: u32,
    winZ: u32,
) -> i32 {
    if winX == 0 || winY == 0 || winZ == 0 {
        return 0;
    }
    let (Some(m), Some(p), Some(vp)) = (
        read_f64_mat4(&ctx.memory, model),
        read_f64_mat4(&ctx.memory, proj),
        read_i32_vec4(&ctx.memory, view),
    ) else {
        return 0;
    };
    let eye = mul_mat4_vec4(&m, [objX, objY, objZ, 1.0]);
    let clip = mul_mat4_vec4(&p, eye);
    if clip[3] == 0.0 || !clip[3].is_finite() {
        return 0;
    }
    let inv_w = 1.0 / clip[3];
    let wx = f64::from(vp[0]) + f64::from(vp[2]) * (clip[0] * inv_w * 0.5 + 0.5);
    let wy = f64::from(vp[1]) + f64::from(vp[3]) * (clip[1] * inv_w * 0.5 + 0.5);
    let wz = clip[2] * inv_w * 0.5 + 0.5;
    if !crate::guest::write_user(&mut ctx.memory, winX, &wx.to_le_bytes())
        || !crate::guest::write_user(&mut ctx.memory, winY, &wy.to_le_bytes())
        || !crate::guest::write_user(&mut ctx.memory, winZ, &wz.to_le_bytes())
    {
        return 0;
    }
    1
}

/// Map window coordinates back to object coordinates (`GL_TRUE` on success, `GL_FALSE` on failure).
// SGI GLU: libutil/project.c gluUnProject (the steps; the matrix inverse is our own)
// Wine: dlls/glu32/glu32.spec gluUnProject (the export)
#[win32_derive::dllexport]
pub fn gluUnProject(
    ctx: &mut Context,
    winX: f64,
    winY: f64,
    winZ: f64,
    model: u32,
    proj: u32,
    view: u32,
    objX: u32,
    objY: u32,
    objZ: u32,
) -> i32 {
    if objX == 0 || objY == 0 || objZ == 0 {
        return 0;
    }
    let (Some(m), Some(p), Some(vp)) = (
        read_f64_mat4(&ctx.memory, model),
        read_f64_mat4(&ctx.memory, proj),
        read_i32_vec4(&ctx.memory, view),
    ) else {
        return 0;
    };
    if vp[2] == 0 || vp[3] == 0 {
        return 0;
    }
    let pm = mul_mat4(&p, &m);
    let Some(inv) = invert_mat4(&pm) else {
        return 0;
    };
    let nx = 2.0 * (winX - f64::from(vp[0])) / f64::from(vp[2]) - 1.0;
    let ny = 2.0 * (winY - f64::from(vp[1])) / f64::from(vp[3]) - 1.0;
    let nz = 2.0 * winZ - 1.0;
    let out = mul_mat4_vec4(&inv, [nx, ny, nz, 1.0]);
    if out[3] == 0.0 || !out[3].is_finite() {
        return 0;
    }
    let inv_w = 1.0 / out[3];
    let ox = out[0] * inv_w;
    let oy = out[1] * inv_w;
    let oz = out[2] * inv_w;
    if !crate::guest::write_user(&mut ctx.memory, objX, &ox.to_le_bytes())
        || !crate::guest::write_user(&mut ctx.memory, objY, &oy.to_le_bytes())
        || !crate::guest::write_user(&mut ctx.memory, objZ, &oz.to_le_bytes())
    {
        return 0;
    }
    1
}

/// Return a NUL-terminated ASCII description of a GL or GLU error code, or NULL for unknown codes.
/// SGI's texts for the tessellator and NURBS codes are left out: glu32 has neither here.
// SGI GLU: libutil/error.c gluErrorString (codes and texts)
// Wine: dlls/glu32/glu32.spec gluErrorString (the export)
#[win32_derive::dllexport]
pub fn gluErrorString(ctx: &mut Context, error: u32) -> u32 {
    let text: &'static [u8] = match error {
        0 => b"no error\0",
        0x0500 => b"invalid enumerant\0",
        0x0501 => b"invalid value\0",
        0x0502 => b"invalid operation\0",
        0x0503 => b"stack overflow\0",
        0x0504 => b"stack underflow\0",
        0x0505 => b"out of memory\0",
        0x0506 => b"invalid framebuffer operation\0",
        0x8031 => b"table too large\0",
        100900 => b"invalid enumerant\0",
        100901 => b"invalid value\0",
        100902 => b"out of memory\0",
        100903 => b"incompatible gl version\0",
        100904 => b"invalid operation\0",
        _ => return 0,
    };
    let mut guard = ERROR_STRINGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let cache = guard.get_or_insert_with(HashMap::new);
    if let Some(&addr) = cache.get(&error)
        && crate::guest::bytes(&ctx.memory, addr, text.len()) == Some(text)
    {
        return addr;
    }
    let Ok(len) = u32::try_from(text.len()) else {
        return 0;
    };
    let Some(addr) = crate::kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, len)
    else {
        return 0;
    };
    if !crate::guest::write_bytes(&mut ctx.memory, addr, text) {
        return 0;
    }
    cache.insert(error, addr);
    addr
}

fn format_components(format: u32) -> Option<usize> {
    match format {
        GL_RED | GL_ALPHA | GL_LUMINANCE => Some(1),
        GL_LUMINANCE_ALPHA => Some(2),
        GL_RGB | GL_BGR => Some(3),
        GL_RGBA | GL_BGRA => Some(4),
        _ => None,
    }
}

/// Downsample an unsigned-byte image by 2x along each dimension (clamped to >= 1) via box filter.
fn downsample_box_u8(
    src: &[u8],
    w: usize,
    h: usize,
    comps: usize,
) -> Option<(Vec<u8>, usize, usize)> {
    let nw = (w >> 1).max(1);
    let nh = (h >> 1).max(1);
    let dst_len = nw.checked_mul(nh)?.checked_mul(comps)?;
    let mut dst = Vec::new();
    dst.try_reserve_exact(dst_len).ok()?;
    dst.resize(dst_len, 0);
    for y in 0..nh {
        let sy0 = (y.saturating_mul(2)).min(h.saturating_sub(1));
        let sy1 = sy0.saturating_add(1).min(h.saturating_sub(1));
        for x in 0..nw {
            let sx0 = (x.saturating_mul(2)).min(w.saturating_sub(1));
            let sx1 = sx0.saturating_add(1).min(w.saturating_sub(1));
            let dst_base = y.saturating_mul(nw).saturating_add(x).saturating_mul(comps);
            let p00 = sy0
                .saturating_mul(w)
                .saturating_add(sx0)
                .saturating_mul(comps);
            let p10 = sy0
                .saturating_mul(w)
                .saturating_add(sx1)
                .saturating_mul(comps);
            let p01 = sy1
                .saturating_mul(w)
                .saturating_add(sx0)
                .saturating_mul(comps);
            let p11 = sy1
                .saturating_mul(w)
                .saturating_add(sx1)
                .saturating_mul(comps);
            for c in 0..comps {
                let s0 = u32::from(src.get(p00.saturating_add(c)).copied().unwrap_or(0));
                let s1 = u32::from(src.get(p10.saturating_add(c)).copied().unwrap_or(0));
                let s2 = u32::from(src.get(p01.saturating_add(c)).copied().unwrap_or(0));
                let s3 = u32::from(src.get(p11.saturating_add(c)).copied().unwrap_or(0));
                if let Some(out_byte) = dst.get_mut(dst_base.saturating_add(c)) {
                    *out_byte = ([s0, s1, s2, s3, 2].iter().sum::<u32>() >> 2) as u8;
                }
            }
        }
    }
    Some((dst, nw, nh))
}

/// Build a 2D mipmap pyramid and upload every level with `glTexImage2D`.
#[win32_derive::dllexport]
pub fn gluBuild2DMipmaps(
    ctx: &mut Context,
    target: u32,
    internalFormat: i32,
    width: i32,
    height: i32,
    format: u32,
    type_: u32,
    data: u32,
) -> i32 {
    if width < 1 || height < 1 || data == 0 {
        return GLU_INVALID_VALUE;
    }
    let Some(comps) = format_components(format) else {
        return GLU_INVALID_ENUM;
    };
    if type_ != GL_UNSIGNED_BYTE {
        crate::faked::faked!(
            "glu32",
            "gluBuild2DMipmaps: non-GL_UNSIGNED_BYTE pixel type uploaded at level 0 only"
        );
        crate::opengl32::glTexImage2D(
            ctx,
            target,
            0,
            internalFormat,
            width,
            height,
            0,
            format,
            type_,
            data,
        );
        return 0;
    }
    let (Ok(mut w), Ok(mut h)) = (usize::try_from(width), usize::try_from(height)) else {
        return GLU_INVALID_VALUE;
    };
    let Some(base_bytes) = w.checked_mul(h).and_then(|n| n.checked_mul(comps)) else {
        return GLU_INVALID_VALUE;
    };
    let Some(src_slice) = crate::guest::user_bytes(&ctx.memory, data, base_bytes) else {
        return GLU_INVALID_VALUE;
    };
    let mut cur = Vec::new();
    if cur.try_reserve_exact(base_bytes).is_err() {
        return GLU_OUT_OF_MEMORY;
    }
    cur.extend_from_slice(src_slice);

    // Upload level 0 directly from caller's guest memory.
    crate::opengl32::glTexImage2D(
        ctx,
        target,
        0,
        internalFormat,
        width,
        height,
        0,
        format,
        type_,
        data,
    );

    let mut level: i32 = 1;
    while w > 1 || h > 1 {
        let Some((next, nw, nh)) = downsample_box_u8(&cur, w, h, comps) else {
            return GLU_OUT_OF_MEMORY;
        };
        let Ok(byte_len) = u32::try_from(next.len()) else {
            return GLU_OUT_OF_MEMORY;
        };
        let Some(tmp) = crate::kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, byte_len)
        else {
            return GLU_OUT_OF_MEMORY;
        };
        let wrote = crate::guest::write_bytes(&mut ctx.memory, tmp, &next);
        if wrote {
            crate::opengl32::glTexImage2D(
                ctx,
                target,
                level,
                internalFormat,
                nw as i32,
                nh as i32,
                0,
                format,
                type_,
                tmp,
            );
        }
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, tmp);
        cur = next;
        w = nw;
        h = nh;
        level = level.saturating_add(1);
    }
    0
}

/// Tessellate and draw a sphere of the given `radius`, `slices`, and `stacks` centered at the
/// origin along the Z axis using the OpenGL immediate-mode pipeline.
// provenance: other-SGI-B-2.0 dlls/glu32/quad.c gluSphere (SGI-B-2.0)
// Wine: dlls/glu32/quad.c gluSphere
#[win32_derive::dllexport]
pub fn gluSphere(ctx: &mut Context, quad: u32, radius: f64, slices: i32, stacks: i32) {
    let Some(q) = with_quadrics(|table| table.items.get(&quad).copied()) else {
        return;
    };
    if slices < 2 || stacks < 1 || radius < 0.0 || !radius.is_finite() {
        return;
    }
    let slices = slices.min(256) as usize;
    let stacks = stacks.min(256) as usize;
    let r = radius as f32;
    let nsign: f32 = if q.orientation == GLU_OUTSIDE {
        1.0
    } else {
        -1.0
    };

    let mut sin_a = Vec::with_capacity(slices.saturating_add(1));
    let mut cos_a = Vec::with_capacity(slices.saturating_add(1));
    for i in 0..slices {
        let angle = 2.0 * PI * (i as f64) / (slices as f64);
        sin_a.push(angle.sin() as f32);
        cos_a.push(angle.cos() as f32);
    }
    sin_a.push(sin_a.first().copied().unwrap_or(0.0));
    cos_a.push(cos_a.first().copied().unwrap_or(1.0));

    let mut sin_b = Vec::with_capacity(stacks.saturating_add(1));
    let mut cos_b = Vec::with_capacity(stacks.saturating_add(1));
    for j in 0..=stacks {
        let angle = PI * (j as f64) / (stacks as f64);
        let sb = if j == 0 || j == stacks {
            0.0
        } else {
            angle.sin() as f32
        };
        sin_b.push(sb);
        cos_b.push(angle.cos() as f32);
    }

    let emit_normal = |ctx: &mut Context, nx: f32, ny: f32, nz: f32| {
        if q.normals == GLU_SMOOTH || q.normals == GLU_FLAT {
            crate::opengl32::glNormal3f(ctx, nx * nsign, ny * nsign, nz * nsign);
        }
    };

    match q.draw_style {
        GLU_POINT => {
            crate::opengl32::glBegin(ctx, GL_POINTS);
            for j in 0..=stacks {
                let sb = sin_b.get(j).copied().unwrap_or(0.0);
                let cb = cos_b.get(j).copied().unwrap_or(1.0);
                for i in 0..slices {
                    let sa = sin_a.get(i).copied().unwrap_or(0.0);
                    let ca = cos_a.get(i).copied().unwrap_or(1.0);
                    let (nx, ny, nz) = (sa * sb, ca * sb, cb);
                    emit_normal(ctx, nx, ny, nz);
                    crate::opengl32::glVertex3f(ctx, nx * r, ny * r, nz * r);
                }
            }
            crate::opengl32::glEnd(ctx);
        }
        GLU_LINE | GLU_SILHOUETTE => {
            for j in 1..stacks {
                let sb = sin_b.get(j).copied().unwrap_or(0.0);
                let cb = cos_b.get(j).copied().unwrap_or(1.0);
                crate::opengl32::glBegin(ctx, GL_LINE_LOOP);
                for i in 0..slices {
                    let sa = sin_a.get(i).copied().unwrap_or(0.0);
                    let ca = cos_a.get(i).copied().unwrap_or(1.0);
                    let (nx, ny, nz) = (sa * sb, ca * sb, cb);
                    emit_normal(ctx, nx, ny, nz);
                    crate::opengl32::glVertex3f(ctx, nx * r, ny * r, nz * r);
                }
                crate::opengl32::glEnd(ctx);
            }
            for i in 0..slices {
                let sa = sin_a.get(i).copied().unwrap_or(0.0);
                let ca = cos_a.get(i).copied().unwrap_or(1.0);
                crate::opengl32::glBegin(ctx, GL_LINE_STRIP);
                for j in 0..=stacks {
                    let sb = sin_b.get(j).copied().unwrap_or(0.0);
                    let cb = cos_b.get(j).copied().unwrap_or(1.0);
                    let (nx, ny, nz) = (sa * sb, ca * sb, cb);
                    emit_normal(ctx, nx, ny, nz);
                    crate::opengl32::glVertex3f(ctx, nx * r, ny * r, nz * r);
                }
                crate::opengl32::glEnd(ctx);
            }
        }
        _ => {
            // GLU_FILL: north/south pole triangle fans when untextured, quad strips for bands.
            let (start, finish) = if !q.texture_coords && stacks >= 2 {
                // North pole (+Z)
                let sb1 = sin_b.get(1).copied().unwrap_or(0.0);
                let cb1 = cos_b.get(1).copied().unwrap_or(1.0);
                crate::opengl32::glBegin(ctx, GL_TRIANGLE_FAN);
                if q.normals == GLU_SMOOTH {
                    emit_normal(ctx, 0.0, 0.0, 1.0);
                }
                crate::opengl32::glVertex3f(ctx, 0.0, 0.0, r);
                for step in 0..=slices {
                    let i = if q.orientation == GLU_OUTSIDE {
                        slices.saturating_sub(step)
                    } else {
                        step
                    };
                    let sa = sin_a.get(i).copied().unwrap_or(0.0);
                    let ca = cos_a.get(i).copied().unwrap_or(1.0);
                    let (nx, ny, nz) = (sa * sb1, ca * sb1, cb1);
                    if q.normals != GLU_NONE {
                        emit_normal(ctx, nx, ny, nz);
                    }
                    crate::opengl32::glVertex3f(ctx, nx * r, ny * r, nz * r);
                }
                crate::opengl32::glEnd(ctx);

                // South pole (-Z)
                let sb_last = sin_b.get(stacks.saturating_sub(1)).copied().unwrap_or(0.0);
                let cb_last = cos_b.get(stacks.saturating_sub(1)).copied().unwrap_or(-1.0);
                crate::opengl32::glBegin(ctx, GL_TRIANGLE_FAN);
                if q.normals == GLU_SMOOTH {
                    emit_normal(ctx, 0.0, 0.0, -1.0);
                }
                crate::opengl32::glVertex3f(ctx, 0.0, 0.0, -r);
                for step in 0..=slices {
                    let i = if q.orientation == GLU_OUTSIDE {
                        step
                    } else {
                        slices.saturating_sub(step)
                    };
                    let sa = sin_a.get(i).copied().unwrap_or(0.0);
                    let ca = cos_a.get(i).copied().unwrap_or(1.0);
                    let (nx, ny, nz) = (sa * sb_last, ca * sb_last, cb_last);
                    if q.normals != GLU_NONE {
                        emit_normal(ctx, nx, ny, nz);
                    }
                    crate::opengl32::glVertex3f(ctx, nx * r, ny * r, nz * r);
                }
                crate::opengl32::glEnd(ctx);
                (1, stacks.saturating_sub(1))
            } else {
                (0, stacks)
            };

            let ds = 1.0f32 / (slices as f32);
            let dt = 1.0f32 / (stacks as f32);
            for j in start..finish {
                let j1 = j.saturating_add(1);
                let sb0 = sin_b.get(j).copied().unwrap_or(0.0);
                let cb0 = cos_b.get(j).copied().unwrap_or(1.0);
                let sb1 = sin_b.get(j1).copied().unwrap_or(0.0);
                let cb1 = cos_b.get(j1).copied().unwrap_or(-1.0);
                let t0 = 1.0 - (j as f32) * dt;
                let t1 = 1.0 - (j1 as f32) * dt;
                crate::opengl32::glBegin(ctx, GL_QUAD_STRIP);
                for i in 0..=slices {
                    let sa = sin_a.get(i).copied().unwrap_or(0.0);
                    let ca = cos_a.get(i).copied().unwrap_or(1.0);
                    let s = 1.0 - (i as f32) * ds;
                    let (n0x, n0y, n0z) = (sa * sb0, ca * sb0, cb0);
                    let (n1x, n1y, n1z) = (sa * sb1, ca * sb1, cb1);
                    if q.orientation == GLU_OUTSIDE {
                        if q.normals != GLU_NONE {
                            emit_normal(ctx, n1x, n1y, n1z);
                        }
                        if q.texture_coords {
                            crate::opengl32::glTexCoord2f(ctx, s, t1);
                        }
                        crate::opengl32::glVertex3f(ctx, n1x * r, n1y * r, n1z * r);
                        if q.normals != GLU_NONE {
                            emit_normal(ctx, n0x, n0y, n0z);
                        }
                        if q.texture_coords {
                            crate::opengl32::glTexCoord2f(ctx, s, t0);
                        }
                        crate::opengl32::glVertex3f(ctx, n0x * r, n0y * r, n0z * r);
                    } else {
                        if q.normals != GLU_NONE {
                            emit_normal(ctx, n0x, n0y, n0z);
                        }
                        if q.texture_coords {
                            crate::opengl32::glTexCoord2f(ctx, s, t0);
                        }
                        crate::opengl32::glVertex3f(ctx, n0x * r, n0y * r, n0z * r);
                        if q.normals != GLU_NONE {
                            emit_normal(ctx, n1x, n1y, n1z);
                        }
                        if q.texture_coords {
                            crate::opengl32::glTexCoord2f(ctx, s, t1);
                        }
                        crate::opengl32::glVertex3f(ctx, n1x * r, n1y * r, n1z * r);
                    }
                }
                crate::opengl32::glEnd(ctx);
            }
        }
    }
}

#[cfg(test)]
#[path = "glu32_extra_tests.rs"]
mod extra_tests;

#[cfg(test)]
mod tests {
    use super::*;

    const GL_PROJECTION: u32 = 0x1701;
    const GL_MODELVIEW: u32 = 0x1700;
    const GL_MODELVIEW_MATRIX: u32 = 0x0BA6;
    const GL_PROJECTION_MATRIX: u32 = 0x0BA7;

    fn read_matrix(ctx: &mut Context, pname: u32) -> [f32; 16] {
        let addr = 0x3000;
        crate::opengl32::glGetFloatv(ctx, pname, addr);
        std::array::from_fn(|i| ctx.memory.read::<f32>(addr + (i as u32) * 4))
    }

    fn with_gl_context(f: impl FnOnce(&mut Context)) {
        let _g = crate::gl::exports::TEST_SERIAL
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut ctx = crate::test_util::context();
        crate::gl::exports::fresh();
        crate::gl::make_current(true);
        struct Off;
        impl Drop for Off {
            fn drop(&mut self) {
                crate::gl::make_current(false);
            }
        }
        let _off = Off;
        f(&mut ctx);
    }

    #[test]
    fn glu_perspective_and_look_at_update_gl_matrices() {
        with_gl_context(|ctx| {
            crate::opengl32::glMatrixMode(ctx, GL_PROJECTION);
            crate::opengl32::glLoadIdentity(ctx);
            gluPerspective(ctx, 90.0, 2.0, 1.0, 101.0);
            let proj = read_matrix(ctx, GL_PROJECTION_MATRIX);
            assert!((proj[0] - 0.5).abs() < 1e-4, "proj[0]={}", proj[0]);
            assert!((proj[5] - 1.0).abs() < 1e-4, "proj[5]={}", proj[5]);
            assert!((proj[10] - (-1.02)).abs() < 1e-4, "proj[10]={}", proj[10]);
            assert!((proj[11] - (-1.0)).abs() < 1e-4, "proj[11]={}", proj[11]);
            assert!((proj[14] - (-2.02)).abs() < 1e-4, "proj[14]={}", proj[14]);
            assert!((proj[15]).abs() < 1e-4, "proj[15]={}", proj[15]);

            // Degenerate inputs leave the matrix untouched.
            gluPerspective(ctx, 0.0, 2.0, 1.0, 10.0);
            gluPerspective(ctx, 90.0, 0.0, 1.0, 10.0);
            gluPerspective(ctx, 90.0, 2.0, 5.0, 5.0);
            assert_eq!(read_matrix(ctx, GL_PROJECTION_MATRIX), proj);

            // gluLookAt looking from (0, 0, 5) to origin with +Y up -> translates by (0, 0, -5).
            crate::opengl32::glMatrixMode(ctx, GL_MODELVIEW);
            crate::opengl32::glLoadIdentity(ctx);
            gluLookAt(ctx, 0.0, 0.0, 5.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0);
            let mv = read_matrix(ctx, GL_MODELVIEW_MATRIX);
            assert!((mv[0] - 1.0).abs() < 1e-4, "mv={mv:?}");
            assert!((mv[5] - 1.0).abs() < 1e-4, "mv={mv:?}");
            assert!((mv[10] - 1.0).abs() < 1e-4, "mv={mv:?}");
            assert!((mv[14] - (-5.0)).abs() < 1e-4, "mv={mv:?}");
            assert!((mv[15] - 1.0).abs() < 1e-4, "mv={mv:?}");

            // Rotated camera: eye at (5, 0, 0) looking at origin with +Y up.
            // f = (-1, 0, 0), s = f x up = (0, 0, -1), u = s x f = (0, 1, 0).
            // Column-major: col0=(0, 0, 1, 0), col1=(0, 1, 0, 0), col2=(-1, 0, 0, 0), col3=(0, 0, -5, 1).
            crate::opengl32::glLoadIdentity(ctx);
            gluLookAt(ctx, 5.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0);
            let rot = read_matrix(ctx, GL_MODELVIEW_MATRIX);
            assert!(rot[0].abs() < 1e-4, "rot={rot:?}");
            assert!((rot[2] - 1.0).abs() < 1e-4, "rot={rot:?}");
            assert!((rot[5] - 1.0).abs() < 1e-4, "rot={rot:?}");
            assert!((rot[8] - (-1.0)).abs() < 1e-4, "rot={rot:?}");
            assert!(rot[10].abs() < 1e-4, "rot={rot:?}");
            assert!(rot[12].abs() < 1e-4, "rot={rot:?}");
            assert!((rot[14] - (-5.0)).abs() < 1e-4, "rot={rot:?}");
            assert!((rot[15] - 1.0).abs() < 1e-4, "rot={rot:?}");
        });
    }

    #[test]
    fn glu_quadric_lifecycle_and_sphere() {
        with_gl_context(|ctx| {
            let q1 = gluNewQuadric(ctx);
            let q2 = gluNewQuadric(ctx);
            assert_ne!(q1, 0);
            assert_ne!(q2, 0);
            assert_ne!(q1, q2);

            gluSphere(ctx, q1, 2.5, 8, 6);
            assert_eq!(crate::opengl32::glGetError(ctx), 0);

            // Invalid parameters and deleted handles are safe no-ops.
            gluSphere(ctx, q1, -1.0, 8, 6);
            gluSphere(ctx, q1, 1.0, 1, 6);
            gluSphere(ctx, q1, 1.0, 8, 0);
            gluDeleteQuadric(ctx, q1);
            gluDeleteQuadric(ctx, 0);
            gluSphere(ctx, q1, 1.0, 8, 6);
            gluDeleteQuadric(ctx, q2);
        });
    }
}
