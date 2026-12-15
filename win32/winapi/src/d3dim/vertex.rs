// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/wined3d/device.c process_vertices_strided, init_transformed_lights, compute_light, update_light_diffuse_specular, update_fog_factor, compute_normal_matrix, invert_matrix_3d, wined3d_get_material_colour_source (LGPL-2.1-or-later)
// A port of Wine 12.0-rc1 code (see NOTICE and doc/LICENSING.md):
// dlls/wined3d/device.c:
//   Copyright 2002 Lionel Ulmer
//   Copyright 2002-2005 Jason Edmeades
//   Copyright 2003-2004 Raphael Junqueira
//   Copyright 2004 Christian Costa
//   Copyright 2005 Oliver Stieber
//   Copyright 2006-2008 Stefan Dösinger for CodeWeavers
//   Copyright 2006-2008 Henri Verbeet
//   Copyright 2007 Andrew Riedi
//   Copyright 2009-2011 Henri Verbeet for CodeWeavers
//   Copyright 2016, 2018 Józef Kucia for CodeWeavers
//   Copyright 2020 Zebediah Figura
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.

//! D3DOP_PROCESSVERTICES' software transform, lighting and fog into D3DTLVERTEX, as wined3d's
//! wined3d_device_process_vertices (ddraw's execute buffers call it; legacy lighting, as ddraw
//! asks for every interface before IDirectDraw7). Kept apart from the opcode interpreter so it can
//! be replaced as a unit.

use super::execbuf::{PV_COPY, PV_TRANSFORM, PV_TRANSFORMLIGHT, VSIZE, ensure_dst};
use super::*;

// ---- Software vertex processing (wined3d process_vertices_strided) ----

#[derive(Clone, Copy, Default)]
struct Color {
    r: f32,
    g: f32,
    b: f32,
    a: f32,
}

fn color_of(c: u32) -> Color {
    let ch = |s: u32| ((c >> s) & 0xff) as f32 / 255.0;
    Color {
        r: ch(16),
        g: ch(8),
        b: ch(0),
        a: ch(24),
    }
}

fn color4(w: &[u32]) -> Color {
    let f = |i: usize| f32::from_bits(w.get(i).copied().unwrap_or(0));
    Color {
        r: f(0),
        g: f(1),
        b: f(2),
        a: f(3),
    }
}

/// wined3d_format_convert_from_float for B8G8R8A8 (rounded to nearest).
fn d3dcolor(c: Color) -> u32 {
    let q = |v: f32| ((v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32).min(255);
    q(c.a) << 24 | q(c.r) << 16 | q(c.g) << 8 | q(c.b)
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn normalise(v: [f32; 3]) -> [f32; 3] {
    let r = 1.0 / dot(v, v).sqrt();
    if r.is_finite() {
        [v[0] * r, v[1] * r, v[2] * r]
    } else {
        v
    }
}

fn mat(m: &[f32; 16], r: usize, c: usize) -> f32 {
    m.get(super::ix(r, c)).copied().unwrap_or(0.0)
}

fn vec4_transform(v: [f32; 4], m: &[f32; 16]) -> [f32; 4] {
    let mut o = [0f32; 4];
    for (j, x) in o.iter_mut().enumerate() {
        *x = v[0] * mat(m, 0, j) + v[1] * mat(m, 1, j) + v[2] * mat(m, 2, j) + v[3] * mat(m, 3, j);
    }
    o
}

fn vec3_transform(v: [f32; 3], m: &[f32; 16]) -> [f32; 3] {
    let mut o = [0f32; 3];
    for (j, x) in o.iter_mut().enumerate() {
        *x = v[0] * mat(m, 0, j) + v[1] * mat(m, 1, j) + v[2] * mat(m, 2, j);
    }
    o
}

// provenance: wine-port dlls/wined3d/device.c invert_matrix_3d (LGPL-2.1-or-later)
/// wined3d: invert_matrix_3d (the upper-left 3x3; a singular matrix is kept as it is).
fn invert_3d(m: &[f32; 16]) -> [f32; 16] {
    let g = |r: usize, c: usize| mat(m, r.wrapping_sub(1), c.wrapping_sub(1));
    let terms = [
        g(1, 1) * g(2, 2) * g(3, 3),
        g(2, 1) * g(3, 2) * g(1, 3),
        g(3, 1) * g(1, 2) * g(2, 3),
        -g(3, 1) * g(2, 2) * g(1, 3),
        -g(2, 1) * g(1, 2) * g(3, 3),
        -g(1, 1) * g(3, 2) * g(2, 3),
    ];
    let (mut pos, mut neg) = (0f32, 0f32);
    for t in terms {
        if t >= 0.0 {
            pos += t;
        } else {
            neg += t;
        }
    }
    let det = pos + neg;
    if det.abs() < 1e-25 {
        return *m;
    }
    let det = 1.0 / det;
    let mut o = *m;
    let mut set = |r: usize, c: usize, v: f32| {
        if let Some(x) = o.get_mut(super::ix(r.wrapping_sub(1), c.wrapping_sub(1))) {
            *x = v;
        }
    };
    set(1, 1, (g(2, 2) * g(3, 3) - g(3, 2) * g(2, 3)) * det);
    set(1, 2, -(g(1, 2) * g(3, 3) - g(3, 2) * g(1, 3)) * det);
    set(1, 3, (g(1, 2) * g(2, 3) - g(2, 2) * g(1, 3)) * det);
    set(2, 1, -(g(2, 1) * g(3, 3) - g(3, 1) * g(2, 3)) * det);
    set(2, 2, (g(1, 1) * g(3, 3) - g(3, 1) * g(1, 3)) * det);
    set(2, 3, -(g(1, 1) * g(2, 3) - g(2, 1) * g(1, 3)) * det);
    set(3, 1, (g(2, 1) * g(3, 2) - g(3, 1) * g(2, 2)) * det);
    set(3, 2, -(g(1, 1) * g(3, 2) - g(3, 1) * g(1, 2)) * det);
    set(3, 3, (g(1, 1) * g(2, 2) - g(2, 1) * g(1, 2)) * det);
    o
}

// provenance: wine-port dlls/wined3d/device.c compute_normal_matrix (LGPL-2.1-or-later)
/// wined3d: compute_normal_matrix with legacy lighting (ddraw's devices before IDirectDraw7).
fn normal_matrix(modelview: &[f32; 16]) -> [f32; 16] {
    let mv = invert_3d(modelview);
    let mut n = [0f32; 16];
    for r in 0..3 {
        for c in 0..3 {
            if let Some(x) = n.get_mut(super::ix(r, c)) {
                *x = mat(&mv, c, r);
            }
        }
    }
    n
}

/// A light as wined3d's struct light_transformed.
#[derive(Clone, Copy, Default)]
struct LightT {
    ty: u32,
    position: [f32; 4],
    direction: [f32; 3],
    range: f32,
    falloff: f32,
    c_att: f32,
    l_att: f32,
    q_att: f32,
    cos_htheta: f32,
    cos_hphi: f32,
    diffuse: Color,
    specular: Color,
    ambient: Color,
}

/// wined3d's struct lights_settings.
#[derive(Default)]
struct Lights {
    lighting: bool,
    fog_mode: u32,
    range_fog: bool,
    fog_start: f32,
    fog_end: f32,
    fog_density: f32,
    modelview: [f32; 16],
    normal: [f32; 16],
    ambient: Color,
    normalise: bool,
    localviewer: bool,
    lights: Vec<LightT>,
    position: [f32; 4],
}

// provenance: wine-port dlls/wined3d/device.c init_transformed_lights (LGPL-2.1-or-later)
/// wined3d: init_transformed_lights (legacy lighting): directional, point, spot, then
/// parallel-point lights, in index order.
fn init_lights(
    rs: &dyn Fn(u32) -> u32,
    compute: bool,
    view: &[f32; 16],
    world: &[f32; 16],
) -> Lights {
    let f = |s: u32| f32::from_bits(rs(s));
    let mut ls = Lights {
        lighting: compute,
        fog_mode: rs(140),
        range_fog: rs(48) != 0,
        fog_start: f(36),
        fog_end: f(37),
        fog_density: f(38),
        ..Default::default()
    };
    if ls.fog_mode == 0 && !compute {
        return ls;
    }
    ls.modelview = multiply_matrix(view, world);
    if !compute {
        return ls;
    }
    ls.normal = normal_matrix(&ls.modelview);
    ls.ambient = color_of(rs(139));
    ls.normalise = rs(143) != 0;
    ls.localviewer = rs(142) != 0;
    let mut enabled: Vec<(u32, [u32; 26])> = crate::d3d9::lock()
        .lights
        .iter()
        .filter(|(_, (_, on))| *on)
        .map(|(i, (l, _))| (*i, *l))
        .collect();
    enabled.sort_by_key(|(i, _)| *i);
    let fl = |l: &[u32; 26], i: usize| f32::from_bits(l.get(i).copied().unwrap_or(0));
    for want in [3u32, 1, 2, 4] {
        for (_, l) in &enabled {
            if l[0] != want {
                continue;
            }
            let mut t = LightT {
                ty: want,
                diffuse: color4(l.get(1..5).unwrap_or(&[])),
                specular: color4(l.get(5..9).unwrap_or(&[])),
                ambient: color4(l.get(9..13).unwrap_or(&[])),
                range: fl(l, 19),
                falloff: fl(l, 20),
                c_att: fl(l, 21),
                l_att: fl(l, 22),
                q_att: fl(l, 23),
                cos_htheta: (fl(l, 24) / 2.0).cos(),
                cos_hphi: (fl(l, 25) / 2.0).cos(),
                ..Default::default()
            };
            let pos = [fl(l, 13), fl(l, 14), fl(l, 15), 1.0];
            // wined3d_light_state_set_light's constants.direction: negated (towards the light)
            // for a directional light only; a spot light keeps its own direction, which
            // compute_light's cone test (t = -dot(towards the light, direction)) expects.
            let along = [fl(l, 16), fl(l, 17), fl(l, 18), 0.0];
            let dir = [-along[0], -along[1], -along[2], 0.0];
            match want {
                3 => {
                    let d = vec4_transform(dir, view);
                    t.direction = normalise([d[0], d[1], d[2]]);
                }
                1 => t.position = vec4_transform(pos, view),
                2 => {
                    t.position = vec4_transform(pos, view);
                    let d = vec4_transform(along, view);
                    t.direction = normalise([d[0], d[1], d[2]]);
                }
                _ => {
                    let p = vec4_transform(pos, view);
                    let n = normalise([p[0], p[1], p[2]]);
                    t.position = [n[0], n[1], n[2], p[3]];
                }
            }
            ls.lights.push(t);
        }
    }
    ls
}

fn mul_add(dst: &mut Color, src: &Color, c: f32) {
    dst.r += src.r * c;
    dst.g += src.g * c;
    dst.b += src.b * c;
}

// provenance: wine-port dlls/wined3d/device.c update_light_diffuse_specular (LGPL-2.1-or-later)
/// wined3d: update_light_diffuse_specular.
#[allow(clippy::too_many_arguments)]
fn light_diffuse_specular(
    diffuse: &mut Color,
    specular: &mut Color,
    dir: [f32; 3],
    att: f32,
    shininess: f32,
    normal: [f32; 3],
    pos_n: [f32; 3],
    light: &LightT,
    ls: &Lights,
) {
    let c = dot(dir, normal).clamp(0.0, 1.0);
    mul_add(diffuse, &light.diffuse, c * att);
    let mut v = dir;
    if ls.localviewer {
        v = [v[0] - pos_n[0], v[1] - pos_n[1], v[2] - pos_n[2]];
    } else {
        v[2] -= 1.0;
    }
    let v = normalise(v);
    let t = dot(normal, v);
    // Legacy lighting: only with a shininess above 0.
    if t > 0.0 && shininess > 0.0 && dot(dir, normal) > 0.0 {
        mul_add(specular, &light.specular, att * t.powf(shininess));
    }
}

// provenance: wine-port dlls/wined3d/device.c compute_light (LGPL-2.1-or-later)
/// wined3d: compute_light (legacy lighting).
fn compute_light(ls: &Lights, normal: Option<[f32; 3]>, shininess: f32) -> (Color, Color, Color) {
    let p = ls.position;
    let pos_n = normalise([p[0], p[1], p[2]]);
    let n = normal.map(|n| {
        let t = vec3_transform(n, &ls.normal);
        if ls.normalise { normalise(t) } else { t }
    });
    let mut diffuse = Color::default();
    let mut specular = Color::default();
    let mut ambient = ls.ambient;
    for light in &ls.lights {
        match light.ty {
            3 | 4 => {
                mul_add(&mut ambient, &light.ambient, 1.0);
                if let Some(n) = n {
                    let dir = if light.ty == 3 {
                        light.direction
                    } else {
                        [light.position[0], light.position[1], light.position[2]]
                    };
                    light_diffuse_specular(
                        &mut diffuse,
                        &mut specular,
                        dir,
                        1.0,
                        shininess,
                        n,
                        pos_n,
                        light,
                        ls,
                    );
                }
            }
            1 | 2 => {
                let dir = [
                    light.position[0] - p[0],
                    light.position[1] - p[1],
                    light.position[2] - p[2],
                ];
                let d2 = dot(dir, dir);
                let d = (light.range - d2.sqrt()) / light.range;
                if !(d > 0.0) {
                    continue;
                }
                let dst = [1.0, d, d * d];
                let mut att = dst[0] * light.c_att + dst[1] * light.l_att + dst[2] * light.q_att;
                let dir_n = normalise(dir);
                if light.ty == 2 {
                    let t = -dot(dir_n, light.direction);
                    let spot = if t > light.cos_htheta {
                        1.0
                    } else if t <= light.cos_hphi {
                        0.0
                    } else {
                        ((t - light.cos_hphi) / (light.cos_htheta - light.cos_hphi))
                            .powf(light.falloff)
                    };
                    att *= spot;
                }
                mul_add(&mut ambient, &light.ambient, att);
                if let Some(n) = n {
                    light_diffuse_specular(
                        &mut diffuse,
                        &mut specular,
                        dir_n,
                        att,
                        shininess,
                        n,
                        pos_n,
                        light,
                        ls,
                    );
                }
            }
            _ => {}
        }
    }
    (ambient, diffuse, specular)
}

// provenance: wine-port dlls/wined3d/device.c update_fog_factor (LGPL-2.1-or-later)
/// wined3d: update_fog_factor.
fn fog_factor(ls: &Lights, alpha: f32) -> f32 {
    if ls.fog_mode == 0 {
        return alpha;
    }
    let p = ls.position;
    let c = if ls.range_fog {
        dot([p[0], p[1], p[2]], [p[0], p[1], p[2]]).sqrt()
    } else {
        p[2].abs()
    };
    match ls.fog_mode {
        3 => (ls.fog_end - c) / (ls.fog_end - ls.fog_start),
        1 => (-c * ls.fog_density).exp(),
        2 => (-c * c * ls.fog_density * ls.fog_density).exp(),
        _ => 0.0,
    }
}

// provenance: wine-port dlls/ddraw/executebuffer.c D3DOP_PROCESSVERTICES (LGPL-2.1-or-later)
/// Wine: D3DOP_PROCESSVERTICES: TRANSFORMLIGHT (D3DVERTEX in, lit when the device has a
/// material) and TRANSFORM (D3DLVERTEX in) through wined3d_device_process_vertices into
/// D3DTLVERTEX; COPY copies D3DTLVERTEX records.
#[allow(clippy::too_many_arguments)]
pub(super) fn process_vertices(
    ctx: &mut Context,
    this: u32,
    device: u32,
    op: u32,
    src: &[u8],
    start: u32,
    dest: u32,
    n: u32,
) {
    let Some(need) = dest.checked_add(n) else {
        return;
    };
    let Some(dst) = ensure_dst(ctx, this, need) else {
        return;
    };
    let rec = |i: u32| -> Option<[u32; 8]> {
        let off = start.checked_add(i)?.checked_mul(VSIZE)? as usize;
        let b = src.get(off..off.checked_add(VSIZE as usize)?)?;
        let mut w = [0u32; 8];
        for (o, c) in w.iter_mut().zip(b.chunks_exact(4)) {
            *o = u32::from_le_bytes(c.try_into().unwrap_or_default());
        }
        Some(w)
    };
    if op == PV_COPY {
        for i in 0..n {
            let Some(w) = rec(i) else { break };
            wr_words(
                ctx,
                dst.wrapping_add(dest.wrapping_add(i).wrapping_mul(VSIZE)),
                &w,
            );
        }
        return;
    }
    if op != PV_TRANSFORMLIGHT && op != PV_TRANSFORM {
        log::warn!("d3dim: D3DPROCESSVERTICES op {op}: unhandled (Wine: FIXME)");
        return;
    }
    let has_material = super::device::current(device).is_some_and(|d| d.material != 0);
    let light_on = op == PV_TRANSFORMLIGHT && has_material;
    // The device's render states and transforms (Wine applies the state block first).
    let (rs, world, view, proj, material, vp) = {
        let st = crate::d3d9::lock();
        let t = |s: u32| st.transforms.get(&s).copied().unwrap_or(IDENTITY);
        (
            st.render_states.clone(),
            t(super::device::TS_WORLD),
            t(super::device::TS_VIEW),
            t(super::device::TS_PROJECTION),
            st.material,
            st.viewport,
        )
    };
    let rsf = |s: u32| rs.get(s as usize).copied().unwrap_or(0);
    if let Some(r) = crate::d3d9::lock().render_states.get_mut(137) {
        *r = light_on as u32;
    }
    // Source: D3DVERTEX (normal, no colors) for TRANSFORMLIGHT, D3DLVERTEX (colors) for TRANSFORM.
    let has_colors = op == PV_TRANSFORM;
    let lighting = light_on; // the destination (D3DTLVERTEX) has diffuse and specular
    let m = multiply_matrix(&proj, &multiply_matrix(&view, &world));
    let mut ls = init_lights(&rsf, lighting, &view, &world);
    // wined3d_get_material_colour_source.
    let (diffuse_src, specular_src, ambient_src, emissive_src) = if !light_on {
        (1, 2, 0, 0)
    } else if rsf(141) == 0 {
        (0, 0, 0, 0)
    } else {
        let valid = |s: u32| match s {
            1 if !has_colors => 0,
            2 if !has_colors => 0,
            s => s,
        };
        (
            valid(rsf(145)),
            valid(rsf(146)),
            valid(rsf(147)),
            valid(rsf(148)),
        )
    };
    let mf = |i: usize| material.get(i).copied().unwrap_or(0.0);
    let mat_diffuse = Color {
        r: mf(0),
        g: mf(1),
        b: mf(2),
        a: mf(3),
    };
    let mat_ambient = Color {
        r: mf(4),
        g: mf(5),
        b: mf(6),
        a: mf(7),
    };
    let mat_specular = Color {
        r: mf(8),
        g: mf(9),
        b: mf(10),
        a: mf(11),
    };
    let mat_emissive = Color {
        r: mf(12),
        g: mf(13),
        b: mf(14),
        a: mf(15),
    };
    let power = mf(16);
    let spec_state = if rsf(29) != 0 {
        mat_specular
    } else {
        Color::default()
    };
    let (vx, vy, vw, vh) = (vp[0] as f32, vp[1] as f32, vp[2] as f32, vp[3] as f32);
    let (min_z, max_z) = (f32::from_bits(vp[4]), f32::from_bits(vp[5]));
    for i in 0..n {
        let Some(w) = rec(i) else { break };
        let p = [
            f32::from_bits(w[0]),
            f32::from_bits(w[1]),
            f32::from_bits(w[2]),
        ];
        if ls.fog_mode != 0 || ls.lighting {
            let t = vec4_transform([p[0], p[1], p[2], 1.0], &ls.modelview);
            let r = 1.0 / t[3];
            ls.position = [t[0] * r, t[1] * r, t[2] * r, t[3]];
        }
        let mut x =
            p[0] * mat(&m, 0, 0) + p[1] * mat(&m, 1, 0) + p[2] * mat(&m, 2, 0) + mat(&m, 3, 0);
        let mut y =
            p[0] * mat(&m, 0, 1) + p[1] * mat(&m, 1, 1) + p[2] * mat(&m, 2, 1) + mat(&m, 3, 1);
        let mut z =
            p[0] * mat(&m, 0, 2) + p[1] * mat(&m, 1, 2) + p[2] * mat(&m, 2, 2) + mat(&m, 3, 2);
        let mut rhw =
            p[0] * mat(&m, 0, 3) + p[1] * mat(&m, 1, 3) + p[2] * mat(&m, 2, 3) + mat(&m, 3, 3);
        // Clipping is disabled in wined3d ("broken and disabled for now"): always the viewport
        // transform.
        x /= rhw;
        y /= rhw;
        z /= rhw;
        y = -y;
        x = x * (vw / 2.0) + vw / 2.0 + vx;
        y = y * (vh / 2.0) + vh / 2.0 + vy;
        z = z * (max_z - min_z) + min_z;
        rhw = 1.0 / rhw;
        let (ambient, diffuse, specular) = if lighting {
            let normal = (!has_colors).then(|| {
                [
                    f32::from_bits(w[3]),
                    f32::from_bits(w[4]),
                    f32::from_bits(w[5]),
                ]
            });
            compute_light(&ls, normal, if rsf(29) != 0 { power } else { 0.0 })
        } else {
            Default::default()
        };
        let vcol = |src: u32, mat_c: Color| -> Color {
            match src {
                1 if has_colors => color_of(w[4]),
                1 => Color {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                },
                2 if has_colors => color_of(w[5]),
                2 => Color::default(),
                _ => mat_c,
            }
        };
        let md = vcol(diffuse_src, mat_diffuse);
        let dc = if lighting {
            let ma = vcol(ambient_src, mat_ambient);
            let me = vcol(emissive_src, mat_emissive);
            Color {
                r: ambient.r * ma.r + diffuse.r * md.r + me.r,
                g: ambient.g * ma.g + diffuse.g * md.g + me.g,
                b: ambient.b * ma.b + diffuse.b * md.b + me.b,
                a: md.a,
            }
        } else {
            md
        };
        let ms = vcol(specular_src, spec_state);
        let mut sc = if lighting {
            Color {
                r: specular.r * ms.r,
                g: specular.g * ms.g,
                b: specular.b * ms.b,
                a: 0.0,
            }
        } else {
            ms
        };
        sc.a = fog_factor(&ls, sc.a);
        let out = [
            x.to_bits(),
            y.to_bits(),
            z.to_bits(),
            rhw.to_bits(),
            d3dcolor(dc),
            d3dcolor(sc),
            w[6],
            w[7],
        ];
        wr_words(
            ctx,
            dst.wrapping_add(dest.wrapping_add(i).wrapping_mul(VSIZE)),
            &out,
        );
    }
}

#[cfg(test)]
mod tests {
    //! Expected values: Wine's dlls/ddraw/tests/ddraw1.c test_specular_lighting,
    //! expected_spot_local (Windows' colours; compare_color tolerance 1).
    use super::*;

    #[test]
    fn spot_light_lights_along_its_direction() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::spot_light_lights_along_its_direction"),
            || {
                // ddraw1.c's spot: D3DLIGHT2 colour (1, 1, 1, 0) at the origin pointing at +z,
                // range 100, falloff 1, attenuation (0, 0, 1), theta pi/12, phi pi/3.
                let one = 1.0f32.to_bits();
                let pi = std::f32::consts::PI;
                // dwLightType, dcvColor (5..9), dvDirection.z (18), dvRange, dvFalloff,
                // dvAttenuation0..2 (21..24), dvTheta, dvPhi.
                #[rustfmt::skip]
                let l7: [u32; 26] = [
                    2, 0, 0, 0, 0, one, one, one, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, one,
                    100.0f32.to_bits(), one, 0, 0, one, (pi / 12.0).to_bits(), (pi / 3.0).to_bits(),
                ];
                crate::d3dim::device::set_light(0, &l7);
                crate::d3dim::device::light_enable(0, true);
                #[rustfmt::skip]
                let id = [
                    1.0f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0,
                    0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
                ];
                // D3DRENDERSTATE_LOCALVIEWER (142) on, as by default.
                let rs = |s: u32| u32::from(s == 142);
                let mut ls = init_lights(&rs, true, &id, &id);
                // The 5x5 grid's vertices at z = 1 (normal -z) under the pixels the test reads;
                // material power 30, specular (1, 1, 1).
                for (x, y, want) in [
                    (0.0f32, 0.0f32, 0xfau32),
                    (0.0, 0.5, 0x02),
                    (0.5, 0.0, 0x02),
                    (-0.5, 0.0, 0x02),
                    (0.0, -0.5, 0x02),
                    (0.5, 0.5, 0x00),
                    (-0.5, -0.5, 0x00),
                ] {
                    ls.position = [x, y, 1.0, 1.0];
                    let (_, _, specular) = compute_light(&ls, Some([0.0, 0.0, -1.0]), 30.0);
                    let got = d3dcolor(specular) & 0xff;
                    assert!(
                        got.abs_diff(want) <= 1,
                        "spot specular at ({x}, {y}): {got:#04x}, Windows {want:#04x}"
                    );
                }
            },
        );
    }
}
