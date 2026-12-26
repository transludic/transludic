// SPDX-License-Identifier: Apache-2.0 AND SGI-B-2.0
// `perspective_matrix`, `normalize3`, `cross3`, `look_at_rotation`, `gluPerspective`,
// `gluLookAt`, and `gluSphere` follow SGI GLU (libutil/project.c and libutil/quad.c, as Wine
// carries them in dlls/glu32/project.c and dlls/glu32/quad.c), under the SGI Free Software
// License B, version 2.0; the rest is Apache-2.0. See NOTICE and doc/LICENSING.md.
// SGI GLU libutil/project.c, libutil/quad.c:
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
