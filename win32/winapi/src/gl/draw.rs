//! The draw path: primitives to WebGPU topologies, vertex inputs (buffer objects drawn from
//! their GPU copies; guest memory, immediate mode and formats WebGPU lacks copied through the
//! frame's scratch buffer), shaders (ARB programs or fixed function), pipelines, texture bind
//! groups, constant blocks and the pass state.

use super::*;
use crate::webgpu::rec::H;

/// One glBegin/glEnd vertex: position, color, normal, 8 texture coordinates (vec4s).
pub type ImmVertex = [f32; 4 + 4 + 4 + 4 * UNITS];

/// Vertices snapshotted from ONLY the currently enabled client arrays when
/// `glDrawArrays` / `glDrawElements` is compiled into a display list (GL 1.5 spec 5.4;
/// Mesa `main/dlist.c`). Disabled attributes are left absent and read from current GL
/// state at `glCallList` time.
#[derive(Default)]
pub struct SavedListDraw {
    pub has_vertex: bool,
    pub has_color: bool,
    pub has_normal: bool,
    pub texcoord_mask: u8,
    pub generic_mask: u16,
    pub positions: Vec<[f32; 4]>,
    pub colors: Vec<[f32; 4]>,
    pub normals: Vec<[f32; 4]>,
    pub texcoords: [Vec<[f32; 4]>; UNITS],
    pub generics: [Vec<[f32; 4]>; 16],
}

impl SavedListDraw {
    pub fn vertex_count(&self) -> usize {
        if self.has_vertex {
            self.positions.len()
        } else if self.generic_mask & 1 != 0 {
            self.generics[0].len()
        } else {
            0
        }
    }

    pub fn is_empty(&self) -> bool {
        self.vertex_count() == 0
    }

    fn arb_attr(&self, n: u32) -> Option<&[[f32; 4]]> {
        let i = (n as usize) & 15;
        if self.generic_mask & (1u16 << i) != 0 {
            return self.generics.get(i).map(Vec::as_slice);
        }
        match n {
            0 if self.has_vertex => Some(&self.positions),
            2 if self.has_normal => Some(&self.normals),
            3 if self.has_color => Some(&self.colors),
            8..=15 => {
                let u = (n as usize).saturating_sub(8);
                if self.texcoord_mask & (1u8 << u) != 0 {
                    self.texcoords.get(u).map(Vec::as_slice)
                } else {
                    None
                }
            }
            _ => None,
        }
    }
}

/// Source of vertex attributes for `Front::draw`.
#[derive(Clone, Copy)]
enum DrawSource<'a> {
    Arrays,
    Imm(&'a [ImmVertex]),
    SavedList(&'a SavedListDraw),
}

/// Where a location's values come from.
#[derive(Clone, Copy)]
enum Src<'a> {
    Array(Array),
    /// Immediate mode: the vec4 at this float offset of each vertex.
    Imm(usize),
    /// Display-list draw snapshot of an array that was enabled at compile time.
    Saved(&'a [[f32; 4]]),
}

/// A WebGPU vertex format for a GL array as it is (no conversion), and its byte size.
fn direct_format(a: &Array) -> Option<(&'static str, u32)> {
    Some(match (a.ty, a.size, a.normalized) {
        (e::FLOAT, 1, _) => ("float32", 4),
        (e::FLOAT, 2, _) => ("float32x2", 8),
        (e::FLOAT, 3, _) => ("float32x3", 12),
        (e::FLOAT, 4, _) => ("float32x4", 16),
        (e::UNSIGNED_BYTE, 4, true) => ("unorm8x4", 4),
        (e::UNSIGNED_BYTE, 2, true) => ("unorm8x2", 2),
        (e::BYTE, 4, true) => ("snorm8x4", 4),
        (e::SHORT, 2, true) => ("snorm16x2", 4),
        (e::SHORT, 4, true) => ("snorm16x4", 8),
        (e::UNSIGNED_SHORT, 2, true) => ("unorm16x2", 4),
        (e::UNSIGNED_SHORT, 4, true) => ("unorm16x4", 8),
        (0x140B, 2, _) => ("float16x2", 4),
        (0x140B, 4, _) => ("float16x4", 8),
        _ => return None,
    })
}

/// Component `k` of an element as a float (GL's conversion rules).
fn component(bytes: &[u8], a: &Array, k: usize) -> f32 {
    let n = a.normalized;
    match a.ty {
        e::BYTE => {
            let v = bytes[k] as i8 as f32;
            if n { (v / 127.0).max(-1.0) } else { v }
        }
        e::UNSIGNED_BYTE => {
            let v = bytes[k] as f32;
            if n { v / 255.0 } else { v }
        }
        e::SHORT => {
            let v = i16::from_le_bytes([bytes[2 * k], bytes[2 * k + 1]]) as f32;
            if n { (v / 32767.0).max(-1.0) } else { v }
        }
        e::UNSIGNED_SHORT => {
            let v = u16::from_le_bytes([bytes[2 * k], bytes[2 * k + 1]]) as f32;
            if n { v / 65535.0 } else { v }
        }
        e::INT => {
            let v = i32::from_le_bytes(bytes[4 * k..4 * k + 4].try_into().unwrap()) as f32;
            if n { v / 2147483647.0 } else { v }
        }
        e::UNSIGNED_INT => {
            let v = u32::from_le_bytes(bytes[4 * k..4 * k + 4].try_into().unwrap()) as f32;
            if n { v / 4294967295.0 } else { v }
        }
        0x140A => f64::from_le_bytes(bytes[8 * k..8 * k + 8].try_into().unwrap()) as f32,
        _ => f32::from_le_bytes(bytes[4 * k..4 * k + 4].try_into().unwrap()),
    }
}

fn gl_cmp(f: u32) -> &'static str {
    match f {
        0x0200 => "never",
        0x0201 => "less",
        0x0202 => "equal",
        0x0203 => "less-equal",
        0x0204 => "greater",
        0x0205 => "not-equal",
        0x0206 => "greater-equal",
        _ => "always",
    }
}

fn gl_stencil_op(op: u32) -> &'static str {
    match op {
        0 => "zero",
        0x1E01 => "replace",
        0x1E02 => "increment-clamp",
        0x1E03 => "decrement-clamp",
        0x150A => "invert",
        0x8507 => "increment-wrap",
        0x8508 => "decrement-wrap",
        _ => "keep",
    }
}

fn gl_blend_factor(f: u32) -> &'static str {
    match f {
        0 => "zero",
        1 => "one",
        0x0300 => "src",
        0x0301 => "one-minus-src",
        0x0302 => "src-alpha",
        0x0303 => "one-minus-src-alpha",
        0x0304 => "dst-alpha",
        0x0305 => "one-minus-dst-alpha",
        0x0306 => "dst",
        0x0307 => "one-minus-dst",
        0x0308 => "src-alpha-saturated",
        0x8001 | 0x8003 => "constant",
        0x8002 | 0x8004 => "one-minus-constant",
        _ => "one",
    }
}

fn gl_blend_op(e: u32) -> &'static str {
    match e {
        0x800A => "subtract",
        0x800B => "reverse-subtract",
        0x8007 => "min",
        0x8008 => "max",
        _ => "add",
    }
}

/// Canonicalize a `[op_rgb, src_rgb, dst_rgb, op_a, src_a, dst_a]` blend state into its
/// WebGPU-equivalent key so equivalent GL blend factor/equation combinations share one
/// compiled WebGPU pipeline (GL 1.5 spec Table 4.1: alpha `*_COLOR` == `*_ALPHA`,
/// `SRC_ALPHA_SATURATE` in alpha == `ONE`, `MIN`/`MAX` ignore factors).
pub(super) fn canonical_blend(b: [u32; 6]) -> [u32; 6] {
    let canon_rgb = |f: u32| match f {
        0x8003 => 0x8001, // GL_CONSTANT_ALPHA -> constant
        0x8004 => 0x8002, // GL_ONE_MINUS_CONSTANT_ALPHA -> one-minus-constant
        _ => f,
    };
    let canon_alpha = |f: u32| match f {
        0x0300 => 0x0302, // GL_SRC_COLOR -> GL_SRC_ALPHA
        0x0301 => 0x0303, // GL_ONE_MINUS_SRC_COLOR -> GL_ONE_MINUS_SRC_ALPHA
        0x0306 => 0x0304, // GL_DST_COLOR -> GL_DST_ALPHA
        0x0307 => 0x0305, // GL_ONE_MINUS_DST_COLOR -> GL_ONE_MINUS_DST_ALPHA
        0x0308 => 1,      // GL_SRC_ALPHA_SATURATE -> GL_ONE
        0x8003 => 0x8001, // GL_CONSTANT_ALPHA -> constant
        0x8004 => 0x8002, // GL_ONE_MINUS_CONSTANT_ALPHA -> one-minus-constant
        _ => f,
    };
    let (sr, dr) = if matches!(b[0], 0x8007 | 0x8008) {
        (1, 1)
    } else {
        (canon_rgb(b[1]), canon_rgb(b[2]))
    };
    let (sa, da) = if matches!(b[3], 0x8007 | 0x8008) {
        (1, 1)
    } else {
        (canon_alpha(b[4]), canon_alpha(b[5]))
    };
    [b[0], sr, dr, b[3], sa, da]
}

/// WebGPU blend constant for GL's `blend_color` and RGB blend factors: when RGB uses
/// `GL_CONSTANT_ALPHA` / `GL_ONE_MINUS_CONSTANT_ALPHA` (and not `GL_CONSTANT_COLOR` /
/// `GL_ONE_MINUS_CONSTANT_COLOR`), broadcast `a` to `[a, a, a, a]` so WebGPU's `"constant"`
/// factor multiplies RGB by `Ac` while alpha still sees `Ac`.
pub(super) fn effective_blend_color(color: [f32; 4], src_rgb: u32, dst_rgb: u32) -> [f32; 4] {
    let uses_alpha = matches!(src_rgb, 0x8003 | 0x8004) || matches!(dst_rgb, 0x8003 | 0x8004);
    let uses_color = matches!(src_rgb, 0x8001 | 0x8002) || matches!(dst_rgb, 0x8001 | 0x8002);
    if uses_alpha && uses_color {
        crate::faked::faked!(
            "gl",
            "glBlendFunc mixing GL_CONSTANT_COLOR and GL_CONSTANT_ALPHA in RGB factors: WebGPU has one blend constant"
        );
        color
    } else if uses_alpha {
        [color[3]; 4]
    } else {
        color
    }
}

/// GL's alpha test function as D3DCMPFUNC (0: no test).
fn alpha_code(st: &GlState) -> u8 {
    if !st.alpha_test || st.alpha_func == 0x0207 {
        0
    } else {
        // (glAlphaFunc keeps it in GL_NEVER..GL_ALWAYS.)
        (st.alpha_func.wrapping_sub(0x0200).wrapping_add(1) & 0xff) as u8
    }
}

/// The most vertices one draw takes (larger ones are skipped and reported).
pub(super) const MAX_DRAW_VERTICES: u32 = 1 << 22;

/// The element sequence of a primitive mode as a WebGPU topology and optional reordered index
/// list. When `flat` is true, primitives are reordered into list topologies with GL's provoking
/// vertex (GL 1.1 spec 2.13.7, Table 2.9: last vertex of each line, triangle, quad, strip, or
/// fan element; first vertex of a polygon) placed FIRST to match WebGPU's `@interpolate(flat)`
/// convention while preserving triangle winding.
pub(crate) fn topology(mode: u32, n: usize, flat: bool) -> (u8, Option<Vec<u32>>) {
    let n32 = n as u32;
    if !flat {
        return match mode {
            e::POINTS => (0, None),
            e::LINES => (1, None),
            e::LINE_STRIP => (2, None),
            e::TRIANGLES => (3, None),
            e::TRIANGLE_STRIP => (4, None),
            e::LINE_LOOP => {
                let mut v = Vec::new();
                if n32 >= 2 {
                    for i in 0..n32 {
                        v.push(i);
                        v.push((i + 1) % n32);
                    }
                }
                (1, Some(v))
            }
            e::QUADS => {
                let mut v = Vec::new();
                for q in 0..(n32 >> 2) {
                    let b = q.saturating_mul(4);
                    v.extend_from_slice(&[
                        b,
                        b.saturating_add(1),
                        b.saturating_add(2),
                        b,
                        b.saturating_add(2),
                        b.saturating_add(3),
                    ]);
                }
                (3, Some(v))
            }
            e::QUAD_STRIP => {
                let mut v = Vec::new();
                let mut i = 0u32;
                while i.saturating_add(3) < n32 {
                    v.extend_from_slice(&[
                        i,
                        i.saturating_add(1),
                        i.saturating_add(3),
                        i,
                        i.saturating_add(3),
                        i.saturating_add(2),
                    ]);
                    i = i.saturating_add(2);
                }
                (3, Some(v))
            }
            // TRIANGLE_FAN, POLYGON
            _ => {
                let mut v = Vec::new();
                for i in 1..n32.saturating_sub(1) {
                    v.extend_from_slice(&[0, i, i.saturating_add(1)]);
                }
                (3, Some(v))
            }
        };
    }
    match mode {
        e::POINTS => (0, None),
        e::LINES => {
            let mut v = Vec::with_capacity(n & !1);
            for i in 0..(n32 >> 1) {
                let b = i.saturating_mul(2);
                v.extend_from_slice(&[b.saturating_add(1), b]);
            }
            (1, Some(v))
        }
        e::LINE_STRIP => {
            let mut v = Vec::with_capacity(n.saturating_sub(1).saturating_mul(2));
            for i in 0..n32.saturating_sub(1) {
                v.extend_from_slice(&[i.saturating_add(1), i]);
            }
            (1, Some(v))
        }
        e::LINE_LOOP => {
            let mut v = Vec::new();
            if n32 >= 2 {
                v.reserve(n.saturating_mul(2));
                for i in 0..n32.saturating_sub(1) {
                    v.extend_from_slice(&[i.saturating_add(1), i]);
                }
                v.extend_from_slice(&[0, n32.saturating_sub(1)]);
            }
            (1, Some(v))
        }
        e::TRIANGLES => {
            let tris = n32.checked_div(3).unwrap_or(0);
            let mut v = Vec::with_capacity((tris.saturating_mul(3)) as usize);
            for t in 0..tris {
                let b = t.saturating_mul(3);
                v.extend_from_slice(&[b.saturating_add(2), b, b.saturating_add(1)]);
            }
            (3, Some(v))
        }
        e::TRIANGLE_STRIP => {
            let mut v = Vec::with_capacity(n.saturating_sub(2).saturating_mul(3));
            for i in 0..n32.saturating_sub(2) {
                if i & 1 == 0 {
                    v.extend_from_slice(&[i.saturating_add(2), i, i.saturating_add(1)]);
                } else {
                    v.extend_from_slice(&[i.saturating_add(2), i.saturating_add(1), i]);
                }
            }
            (3, Some(v))
        }
        e::TRIANGLE_FAN => {
            let mut v = Vec::with_capacity(n.saturating_sub(2).saturating_mul(3));
            for i in 1..n32.saturating_sub(1) {
                v.extend_from_slice(&[i.saturating_add(1), 0, i]);
            }
            (3, Some(v))
        }
        e::QUADS => {
            let qs = n32 >> 2;
            let mut v = Vec::with_capacity((qs.saturating_mul(6)) as usize);
            for q in 0..qs {
                let b = q.saturating_mul(4);
                // Diagonal b+3 -> b+1 keeps winding and puts provoking vertex b+3 first.
                v.extend_from_slice(&[
                    b.saturating_add(3),
                    b,
                    b.saturating_add(1),
                    b.saturating_add(3),
                    b.saturating_add(1),
                    b.saturating_add(2),
                ]);
            }
            (3, Some(v))
        }
        e::QUAD_STRIP => {
            let mut v = Vec::new();
            let mut i = 0u32;
            while i.saturating_add(3) < n32 {
                // Cyclic rotations of (i, i+1, i+3) and (i, i+3, i+2) putting i+3 first.
                v.extend_from_slice(&[
                    i.saturating_add(3),
                    i,
                    i.saturating_add(1),
                    i.saturating_add(3),
                    i.saturating_add(2),
                    i,
                ]);
                i = i.saturating_add(2);
            }
            (3, Some(v))
        }
        // POLYGON: vertex 0 is the provoking vertex (GL 1.1 Table 2.9), already first.
        _ => {
            let mut v = Vec::with_capacity(n.saturating_sub(2).saturating_mul(3));
            for i in 1..n32.saturating_sub(1) {
                v.extend_from_slice(&[0, i, i.saturating_add(1)]);
            }
            (3, Some(v))
        }
    }
}

impl Front {
    pub fn draw_arrays(&mut self, mem: &runtime::Memory, mode: u32, first: u32, count: u32) {
        // Mesa: main/draw_validate.c _mesa_validate_DrawArrays.
        if mode > e::POLYGON {
            return self.set_error(0x0500); // GL_INVALID_ENUM
        }
        if (count as i32) < 0 || (first as i32) < 0 {
            return self.set_error(0x0501); // GL_INVALID_VALUE
        }
        if count == 0 {
            return;
        }
        if count > MAX_DRAW_VERTICES {
            self.warn(format!("draw of {count} vertices skipped"));
            return;
        }
        self.draw(mem, mode, None, first, count, DrawSource::Arrays);
    }

    pub fn draw_elements(
        &mut self,
        mem: &runtime::Memory,
        mode: u32,
        count: u32,
        ty: u32,
        ptr: u32,
    ) {
        // Mesa: _mesa_validate_DrawElements.
        if mode > e::POLYGON
            || !matches!(ty, e::UNSIGNED_BYTE | e::UNSIGNED_SHORT | e::UNSIGNED_INT)
        {
            return self.set_error(0x0500); // GL_INVALID_ENUM
        }
        if (count as i32) < 0 {
            return self.set_error(0x0501); // GL_INVALID_VALUE
        }
        if count == 0 {
            return;
        }
        if count > MAX_DRAW_VERTICES {
            self.warn(format!("draw of {count} vertices skipped"));
            return;
        }
        let size = match ty {
            e::UNSIGNED_BYTE => 1,
            e::UNSIGNED_SHORT => 2,
            _ => 4,
        };
        // (count < 2^31 here; times 4 it can still pass 2^32: more than guest memory holds.)
        let Some(n) = count.checked_mul(size).map(|n| n as usize) else {
            return crate::guest::bad_pointer("glDrawElements", ptr);
        };
        let bytes: Vec<u8> = if self.st.element_buffer != 0 {
            match self.buffers.get(&self.st.element_buffer) {
                Some(b) => match (ptr as usize)
                    .checked_add(n)
                    .and_then(|end| b.data.get(ptr as usize..end))
                {
                    Some(s) => s.to_vec(),
                    None => return,
                },
                None => return,
            }
        } else {
            // A client index array past guest memory (Windows: an access violation in the
            // driver): nothing drawn, reported (issue 0867).
            match crate::guest::user_bytes(mem, ptr, n) {
                Some(b) => b.to_vec(),
                None => return crate::guest::bad_pointer("glDrawElements", ptr),
            }
        };
        let idx: Vec<u32> = match size {
            1 => bytes.iter().map(|&b| b as u32).collect(),
            2 => bytes
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]) as u32)
                .collect(),
            _ => bytes
                .chunks_exact(4)
                .map(|c| u32::from_le_bytes(c.try_into().unwrap()))
                .collect(),
        };
        self.draw(mem, mode, Some(idx), 0, count, DrawSource::Arrays);
    }

    /// glEnd: the vertices since glBegin.
    pub fn end_immediate(&mut self, mem: &runtime::Memory) {
        let Some((mode, verts)) = self.imm.take() else {
            return;
        };
        if verts.is_empty() {
            return;
        }
        let n = verts.len() as u32;
        self.draw(mem, mode, None, 0, n, DrawSource::Imm(&verts));
    }

    /// Replay vertices snapshotted from enabled arrays when glDrawArrays/glDrawElements
    /// was compiled into a display list (GL 1.5 spec 5.4; Mesa main/dlist.c).
    pub fn draw_saved_list(&mut self, mem: &runtime::Memory, mode: u32, saved: &SavedListDraw) {
        let n = saved.vertex_count();
        if n == 0 {
            return;
        }
        self.draw(mem, mode, None, 0, n as u32, DrawSource::SavedList(saved));
    }

    /// glDrawPixels (GL 1.1 spec 3.6.4): upload `rgba` (bottom row first) to an internal 2D
    /// texture and draw a full-window-viewport textured quad at the current raster position and
    /// pixel zoom, honoring scissor, alpha test, stencil, depth, blend and color mask.
    /// Mesa: state_tracker/st_cb_drawpixels.c draws a textured quad the same way.
    pub fn draw_pixels(&mut self, w: i32, h: i32, rgba: &[u8]) {
        if !self.st.raster_valid || w <= 0 || h <= 0 {
            return;
        }
        let (uw, uh) = (w as u32, h as u32);
        let [x0, y0, rz, _] = self.st.raster_pos;
        let [zx, zy] = self.st.pixel_zoom;
        let (x1, y1) = (x0 + w as f32 * zx, y0 + h as f32 * zy);
        if x1 == x0 || y1 == y0 {
            return;
        }
        if self.st.fog || self.st.units.iter().any(|u| u.enabled.iter().any(|&e| e)) {
            crate::faked::faked!(
                "gl",
                "glDrawPixels with texturing or fog on: fragments drawn untextured and unfogged (GL 1.1 3.6.4)"
            );
        }
        let (tex, view) = match self.pixels_tex {
            Some((pw, ph, t, v)) if pw == uw && ph == uh => (t, v),
            old => {
                if let Some((_, _, t, v)) = old {
                    self.core.flush_run();
                    self.forget_view(v);
                    self.core.emit(Op::Destroy, &[v]);
                    self.core.emit(Op::Destroy, &[t]);
                }
                let t = self.core.rec.create(
                    K::Texture,
                    &format!(
                        r#"{{"w":{uw},"h":{uh},"d":1,"levels":1,"format":"rgba8unorm","dim":"2d","usage":{},"label":"gl draw_pixels"}}"#,
                        TEX_USAGE_BINDING | TEX_USAGE_COPY_DST
                    ),
                );
                let v = self.core.rec.create(
                    K::View,
                    &format!(r#"{{"tex":{t},"dim":"2d","mip":0,"mips":1,"layer":0,"layers":1}}"#),
                );
                self.pixels_tex = Some((uw, uh, t, v));
                (t, v)
            }
        };
        if self.core.used_tex.contains(&tex) {
            self.core.submit();
        }
        self.core.emit_bytes(
            Op::WriteTexture,
            &[tex, 0, 0, 0, 0, uw, uh, 1, uw.saturating_mul(4), uh],
            rgba,
        );
        self.core.count_write(rgba.len());

        // Nearest, clamp-to-edge sampler.
        let skey = [0u32, 0, 0, 2, 2, 2, 1, 1];
        let samp = match self.samplers.get(&skey) {
            Some(&s) => s,
            None => {
                let s = self.core.rec.create(
                    K::Sampler,
                    r#"{"mag":"nearest","min":"nearest","mip":"nearest","u":"clamp-to-edge","v":"clamp-to-edge","w":"clamp-to-edge","lodMin":0,"lodMax":0,"aniso":1}"#,
                );
                self.samplers.insert(skey, s);
                s
            }
        };

        let vs_key = ModKey::FfpVs(ffp::VsKey {
            arrays: 1 | (1 << 8),
            units: 1,
            ..Default::default()
        });
        let mut pk_fs = ffp::PsKey {
            alpha_func: alpha_code(&self.st),
            ..Default::default()
        };
        pk_fs.units[0] = ffp::Unit {
            target: 1,
            mode: ffp::ENV_REPLACE,
            has_rgb: true,
            has_alpha: true,
            ..Default::default()
        };
        let fs_key = ModKey::FfpFs(pk_fs);
        let Some(vsm) = self.module(vs_key) else {
            return;
        };
        let (vs_h, vs_size) = (vsm.h, vsm.size);
        let Some(fsm) = self.module(fs_key) else {
            return;
        };
        let (fs_h, fs_size) = (fsm.h, fsm.size);

        let sig: Sig = vec![(0, 0, true)];
        let (bgl, layout) = self.core.layout(&sig);
        let entries = vec![(view, samp)];
        let bg_key = (bgl, entries);
        let bg1 = match self.core.bind_groups.get(&bg_key) {
            Some(&b) => b,
            None => {
                let b = self.core.rec.create(
                    K::BindGroup,
                    &format!(r#"{{"layout":{bgl},"entries":[[0,{view}],[1,{samp}]]}}"#),
                );
                self.core.bind_groups.insert(bg_key, b);
                b
            }
        };

        let st = &self.st;
        let swap_faces = st.front_face == 0x0900;
        let stencil = st.stencil_test.then(|| {
            let f = st.stencil[0];
            let b = if st.stencil_two_side {
                st.stencil[1]
            } else {
                f
            };
            let (f, b) = if swap_faces { (b, f) } else { (f, b) };
            [
                f.func,
                f.fail,
                f.zfail,
                f.zpass,
                b.func,
                b.fail,
                b.zfail,
                b.zpass,
                f.mask & 0xff,
                f.write_mask & 0xff,
            ]
        });
        let blend = st.blend.then(|| {
            canonical_blend([
                st.blend_eq[0],
                st.blend_src[0],
                st.blend_dst[0],
                st.blend_eq[1],
                st.blend_src[1],
                st.blend_dst[1],
            ])
        });
        let mask = st
            .color_mask
            .iter()
            .enumerate()
            .fold(0u8, |m, (i, &b)| m | (b as u8) << i);
        let pipe_key = PipeKey {
            layout,
            vs: vs_h,
            fs: fs_h,
            buffers: vec![(32, vec![(0, "float32x4", 0), (8, "float32x4", 16)])],
            topology: 3, // triangle-list
            strip: 0,
            cull: 0,
            depth: Some((
                st.depth_test && st.depth_mask,
                if st.depth_test { st.depth_func } else { 0x0207 },
            )),
            stencil,
            bias: (0, 0),
            blend,
            mask,
        };
        let p = self.pipeline(&pipe_key);

        let (fw, fh) = (self.w.max(1) as f32, self.h.max(1) as f32);
        let ndc = |v: f32, sz: f32| v * 2.0 / sz - 1.0;
        // GL 1.1 spec 3.6.4: DrawPixels uses the current raster position's window z directly
        // (already mapped through glDepthRange, including inverted near > far, by glRasterPos).
        // With a [0, 1] viewport depth range, gl_pos maps zc -> (zc + 1) * 0.5 == rz.
        let zc = rz.clamp(0.0, 1.0) * 2.0 - 1.0;
        let (ax, ay, bx, by) = (ndc(x0, fw), ndc(y0, fh), ndc(x1, fw), ndc(y1, fh));
        let verts: [[f32; 8]; 6] = [
            [ax, ay, zc, 1.0, 0.0, 0.0, 0.0, 1.0],
            [bx, ay, zc, 1.0, 1.0, 0.0, 0.0, 1.0],
            [bx, by, zc, 1.0, 1.0, 1.0, 0.0, 1.0],
            [ax, ay, zc, 1.0, 0.0, 0.0, 0.0, 1.0],
            [bx, by, zc, 1.0, 1.0, 1.0, 0.0, 1.0],
            [ax, by, zc, 1.0, 0.0, 1.0, 0.0, 1.0],
        ];
        let mut vbytes = Vec::with_capacity(6 * 32);
        for v in &verts {
            for f in v {
                vbytes.extend_from_slice(&f.to_le_bytes());
            }
        }
        self.room(vbytes.len().saturating_add(64));
        // Mark the scratch texture used AFTER room(), because room() may submit and clear
        // used_tex; ordinary draws mark used_tex after room() too (K5).
        self.core.used_tex.insert(tex);
        let Some(voff) = self.core.scratch(&vbytes, 4) else {
            return;
        };

        self.bind_targets();
        let vp = [
            0.0f32.to_bits(),
            0.0f32.to_bits(),
            fw.to_bits(),
            fh.to_bits(),
            0.0f32.to_bits(),
            1.0f32.to_bits(),
        ];
        if self.core.cur.viewport != Some(vp) {
            self.core.emit(Op::Viewport, &vp);
            self.core.cur.viewport = Some(vp);
        }
        let (tw, th) = (self.w as i32, self.h as i32);
        let sc = if self.st.scissor_test {
            let [x, y, sw, sh] = self.st.scissor;
            let sx0 = x.max(0).min(tw) as u32;
            let sy0 = y.max(0).min(th) as u32;
            let sx1 = x.saturating_add(sw).max(sx0 as i32).min(tw) as u32;
            let sy1 = y.saturating_add(sh).max(sy0 as i32).min(th) as u32;
            [sx0, sy0, sx1.saturating_sub(sx0), sy1.saturating_sub(sy0)]
        } else {
            [0, 0, self.w, self.h]
        };
        if self.core.cur.scissor != Some(sc) {
            self.core.emit(Op::Scissor, &sc);
            self.core.cur.scissor = Some(sc);
        }
        if self.core.cur.pipeline != p {
            self.core.emit(Op::SetPipeline, &[p]);
            self.core.cur.pipeline = p;
        }
        if self.core.cur.bg1 != bg1 {
            self.core.emit(Op::SetBindGroup, &[1, bg1]);
            self.core.cur.bg1 = bg1;
        }
        if stencil.is_some() {
            let r = (self.st.stencil[0].reference & 0xff) as u32;
            if self.core.cur.stencil_ref != Some(r) {
                self.core.emit(Op::StencilRef, &[r]);
                self.core.cur.stencil_ref = Some(r);
            }
        }
        if let Some(b) = blend
            && [b[1], b[2], b[4], b[5]]
                .iter()
                .any(|f| (0x8001..=0x8004).contains(f))
        {
            let eff = effective_blend_color(
                self.st.blend_color,
                self.st.blend_src[0],
                self.st.blend_dst[0],
            );
            let c = bits4(eff);
            if self.blend_sent.0 != c {
                self.blend_sent = (c, self.blend_sent.1.wrapping_add(1));
            }
            let key = self.blend_sent.1;
            if self.core.cur.blend != Some(key) {
                self.core.emit(Op::BlendConstant, &c);
                self.core.cur.blend = Some(key);
            }
        }
        let sb = self.core.scratch_buf;
        self.core.set_vb(0, sb, voff);

        let mut vb = vec![[0u32; 4]; vs_size as usize];
        if let Some(s) = vb.get_mut(0) {
            *s = bits4([1.0, -1.0, 0.0, 0.0]);
        }
        if let Some(s) = vb.get_mut(ffp::VB_COLOR as usize) {
            *s = bits4([1.0, 1.0, 1.0, 1.0]);
        }
        for r in 0..4 {
            if let Some(s) = vb.get_mut((ffp::VB_MVP as usize).saturating_add(r)) {
                *s = bits4(row(&IDENTITY, r));
            }
            if let Some(s) = vb.get_mut((ffp::VB_MODELVIEW as usize).saturating_add(r)) {
                *s = bits4(row(&IDENTITY, r));
            }
        }
        let mut pb = vec![[0u32; 4]; fs_size.max(wgsl::PS_HEADER) as usize];
        if let Some(s) = pb.get_mut(0) {
            *s = bits4([(self.st.alpha_ref.clamp(0.0, 1.0) * 255.0), 0.0, 0.0, 0.0]);
        }
        let vbase = self.core.block(vb, true);
        let pbase = self.core.block(pb, false);
        let did = self.core.hd.len() as u32;
        self.core.hd.push([vbase, pbase, 0, 0]);
        self.draws = self.draws.saturating_add(1);
        self.core.draw_now(false, 6, 0, 0, did);
    }

    /// Snapshot ONLY the currently enabled client arrays for `indices` at display-list
    /// compile time (GL 1.5 spec 5.4; Mesa `main/dlist.c`). Disabled arrays are omitted so
    /// current state is read at `glCallList` time.
    pub fn snapshot_list_vertices(&self, mem: &runtime::Memory, indices: &[u32]) -> SavedListDraw {
        let mut saved = SavedListDraw::default();
        if (!self.st.vertex.enabled && !self.st.generic[0].enabled) || indices.is_empty() {
            return saved;
        }
        let read_attr = |a: &Array, idx: u32, mut out: [f32; 4]| -> [f32; 4] {
            let bpc = match a.ty {
                e::BYTE | e::UNSIGNED_BYTE => 1u32,
                e::SHORT | e::UNSIGNED_SHORT => 2,
                0x140A => 8,
                _ => 4,
            };
            let stride = if a.stride == 0 {
                a.size.saturating_mul(bpc)
            } else {
                a.stride
            };
            let off =
                u64::from(a.ptr).saturating_add(u64::from(idx).saturating_mul(u64::from(stride)));
            let need = (a.size.min(4).saturating_mul(bpc)) as usize;
            let bytes: Option<&[u8]> = if a.buffer != 0 {
                self.buffers.get(&a.buffer).and_then(|b| {
                    usize::try_from(off)
                        .ok()
                        .and_then(|s| s.checked_add(need).and_then(|e| b.data.get(s..e)))
                })
            } else {
                u32::try_from(off)
                    .ok()
                    .and_then(|o| crate::guest::user_bytes(mem, o, need))
            };
            if let Some(b) = bytes {
                for k in 0..(a.size as usize).min(4) {
                    if let Some(slot) = out.get_mut(k) {
                        *slot = component(b, a, k);
                    }
                }
            }
            out
        };
        let collect_array = |a: &Array, default: [f32; 4]| -> Vec<[f32; 4]> {
            indices
                .iter()
                .map(|&idx| read_attr(a, idx, default))
                .collect()
        };
        if self.st.vertex.enabled {
            saved.has_vertex = true;
            saved.positions = collect_array(&self.st.vertex, [0.0, 0.0, 0.0, 1.0]);
        }
        if self.st.color_array.enabled {
            saved.has_color = true;
            saved.colors = collect_array(&self.st.color_array, [0.0, 0.0, 0.0, 1.0]);
        }
        if self.st.normal_array.enabled {
            saved.has_normal = true;
            saved.normals = collect_array(&self.st.normal_array, [0.0, 0.0, 1.0, 1.0]);
        }
        for u in 0..UNITS {
            if let (Some(ta), Some(slot)) = (self.st.texcoord.get(u), saved.texcoords.get_mut(u))
                && ta.enabled
            {
                saved.texcoord_mask |= 1u8 << u;
                *slot = collect_array(ta, [0.0, 0.0, 0.0, 1.0]);
            }
        }
        for i in 0..16 {
            if let (Some(ga), Some(slot)) = (self.st.generic.get(i), saved.generics.get_mut(i))
                && ga.enabled
            {
                saved.generic_mask |= 1u16 << i;
                *slot = collect_array(ga, [0.0, 0.0, 0.0, 1.0]);
            }
        }
        saved
    }

    /// The texture of unit `u` for `target` slot (0 2D, 1 cube, 2 3D) if it can be sampled:
    /// its view and sampler.
    fn unit_texture(&mut self, u: usize, slot: usize) -> Option<(H, H, H)> {
        let name = self.st.units[u].bound[slot];
        let t = self.texture(slot, name)?;
        let (tex, view) = t.gpu?;
        let levels = t.complete_levels();
        if levels == 0 {
            return None;
        }
        let mipped = matches!(t.min, 0x2700..=0x2703);
        let lin = |f: u32| matches!(f, 0x2601 | 0x2701 | 0x2703);
        let wrap = |w: u32| match w {
            0x2901 => 0,
            0x8370 => 1,
            _ => 2,
        };
        let key = [
            lin(t.mag) as u32,
            lin(t.min) as u32,
            matches!(t.min, 0x2702 | 0x2703) as u32,
            wrap(t.wrap[0]),
            wrap(t.wrap[1]),
            wrap(t.wrap[2]),
            if mipped {
                levels.min(t.max_level.saturating_add(1))
            } else {
                1
            },
            t.aniso.clamp(1.0, 16.0) as u32,
        ];
        let s = match self.samplers.get(&key) {
            Some(&s) => s,
            None => {
                let f = |b: u32| if b != 0 { "linear" } else { "nearest" };
                let w = |k: u32| ["repeat", "mirror-repeat", "clamp-to-edge"][k as usize];
                let s = self.core.rec.create(
                    K::Sampler,
                    &format!(
                        r#"{{"mag":"{}","min":"{}","mip":"{}","u":"{}","v":"{}","w":"{}","lodMin":0,"lodMax":{},"aniso":{}}}"#,
                        f(key[0]),
                        f(key[1]),
                        f(key[2]),
                        w(key[3]),
                        w(key[4]),
                        w(key[5]),
                        key[6] - 1,
                        key[7]
                    ),
                );
                self.samplers.insert(key, s);
                s
            }
        };
        Some((tex, view, s))
    }

    /// The fixed-function fragment key and its textures (per unit: slot, dimension, view,
    /// sampler, texture).
    fn ffp_fragment(&mut self, clip: bool, flat: bool) -> (ffp::PsKey, Vec<(u8, u8, H, H, H)>) {
        let fog = if self.st.fog {
            match self.st.fog_mode {
                0x2601 => 1, // GL_LINEAR
                0x0800 => 2, // GL_EXP
                0x0801 => 3, // GL_EXP2
                _ => 0,
            }
        } else {
            0
        };
        let mut k = ffp::PsKey {
            alpha_func: alpha_code(&self.st),
            fog,
            clip,
            flat,
            ..Default::default()
        };
        let mut texs = Vec::new();
        for u in 0..UNITS {
            let en = self.st.units[u].enabled;
            // Cube maps take precedence over 3D over 2D.
            let slot = if en[1] {
                1
            } else if en[2] {
                2
            } else if en[0] {
                0
            } else {
                continue;
            };
            let Some((tex, view, samp)) = self.unit_texture(u, slot) else {
                continue;
            };
            let base = self
                .texture(slot, self.st.units[u].bound[slot])
                .map_or(Base::Rgba, |t| t.base);
            let env = self.st.units[u].env;
            let mode = match env.mode {
                0x1E01 => ffp::ENV_REPLACE,
                0x2101 => ffp::ENV_DECAL,
                0x0BE2 => ffp::ENV_BLEND,
                0x0104 => ffp::ENV_ADD,
                0x8570 => ffp::ENV_COMBINE,
                _ => ffp::ENV_MODULATE,
            };
            let func = |f: u32| match f {
                0x1E01 => ffp::C_REPLACE,
                0x0104 => ffp::C_ADD,
                0x8574 => ffp::C_ADD_SIGNED,
                0x8575 => ffp::C_INTERPOLATE,
                0x84E7 => ffp::C_SUBTRACT,
                0x86AE => ffp::C_DOT3_RGB,
                0x86AF => ffp::C_DOT3_RGBA,
                0x8740 => ffp::C_DOT3_RGB_EXT,
                0x8741 => ffp::C_DOT3_RGBA_EXT,
                _ => ffp::C_MODULATE,
            };
            let src = |s: u32| match s {
                0x1702 => ffp::S_TEXTURE,
                0x8576 => ffp::S_CONSTANT,
                0x8577 => ffp::S_PRIMARY,
                0x8578 => ffp::S_PREVIOUS,
                t if (0x84C0..0x84C8).contains(&t) => 4 + (t - 0x84C0) as u8,
                _ => ffp::S_PREVIOUS,
            };
            let opnd = |o: u32| (o.wrapping_sub(0x0300)).min(3) as u8;
            let scale = |s: f32| {
                if s >= 3.9 {
                    2
                } else if s >= 1.9 {
                    1
                } else {
                    0
                }
            };
            let base_code = match base {
                Base::Rgba => 0,
                Base::Rgb => 1,
                Base::Alpha => 2,
                Base::Luminance => 3,
                Base::LuminanceAlpha => 4,
                Base::Intensity => 5,
            };
            let arity = |f: u8| match f {
                ffp::C_REPLACE => 1usize,
                ffp::C_INTERPOLATE => 3,
                _ => 2,
            };
            let (rgb, alpha) = if mode == ffp::ENV_COMBINE {
                let fr = func(env.combine_rgb);
                let fa = func(env.combine_alpha);
                let rn = arity(fr);
                let ar: [(u8, u8); 3] = std::array::from_fn(|i| {
                    if i < rn {
                        (src(env.src_rgb[i]), opnd(env.op_rgb[i]))
                    } else {
                        (0, 0)
                    }
                });
                let sr = if matches!(fr, ffp::C_DOT3_RGB_EXT | ffp::C_DOT3_RGBA_EXT) {
                    0
                } else {
                    scale(env.scale_rgb)
                };
                let alpha = match fr {
                    ffp::C_DOT3_RGBA_EXT => (0, [(0, 0); 3], 0),
                    ffp::C_DOT3_RGBA => (0, [(0, 0); 3], scale(env.scale_alpha)),
                    _ => {
                        let an = arity(fa);
                        let aa: [(u8, u8); 3] = std::array::from_fn(|i| {
                            if i < an {
                                (src(env.src_alpha[i]), opnd(env.op_alpha[i]))
                            } else {
                                (0, 0)
                            }
                        });
                        (fa, aa, scale(env.scale_alpha))
                    }
                };
                ((fr, ar, sr), alpha)
            } else {
                ((0, [(0, 0); 3], 0), (0, [(0, 0); 3], 0))
            };
            if let Some(unit) = k.units.get_mut(u) {
                *unit = ffp::Unit {
                    target: [1, 2, 3].get(slot).copied().unwrap_or(1),
                    mode,
                    has_rgb: base.has_rgb(),
                    has_alpha: base.has_alpha(),
                    intensity: base == Base::Intensity,
                    base: base_code,
                    rgb,
                    alpha,
                };
            }
            texs.push((u as u8, slot as u8, view, samp, tex));
        }
        (k, texs)
    }

    fn module(&mut self, key: ModKey) -> Option<&Module> {
        if !self.modules.contains_key(&key) {
            let made = match &key {
                ModKey::FfpVs(k) => {
                    let code = ffp::vertex(k);
                    let mut inputs = 1u16;
                    if k.arrays & 2 != 0 {
                        inputs |= 1 << 3;
                    }
                    if k.arrays & 4 != 0 {
                        inputs |= 1 << 2;
                    }
                    for u in 0..UNITS {
                        if k.units & (1 << u) != 0 && k.arrays & (1 << (8 + u)) != 0 {
                            inputs |= 1 << (8 + u);
                        }
                    }
                    Some((code, inputs, 0, ffp::VB_SIZE, "gl ffp vs".to_string()))
                }
                ModKey::FfpFs(k) => Some((
                    ffp::fragment(k),
                    0,
                    ffp::PB_ENV,
                    if k.clip {
                        ffp::PB_SIZE_CLIP
                    } else {
                        ffp::PB_SIZE
                    },
                    "gl ffp fs".to_string(),
                )),
                ModKey::ArbVs(name, _, present) => {
                    let p = self.programs.get(name)?.parsed.as_ref()?;
                    let key = wgsl::VsKey {
                        present: *present,
                        ..Default::default()
                    };
                    match wgsl::vertex_gl(&p.shader, key) {
                        Ok(t) => Some((
                            t.wgsl,
                            p.inputs,
                            t.layout.c,
                            t.layout.size,
                            format!("arb vp {name}"),
                        )),
                        Err(e) => {
                            log::warn!("OpenGL: vertex program {name}: {e}");
                            None
                        }
                    }
                }
                ModKey::ArbFs(name, _, alpha) => {
                    let p = self.programs.get(name)?.parsed.as_ref()?;
                    let mut key = crate::d3d9::glsl::PsKey::default();
                    key.common.alpha_func = *alpha;
                    for &(u, ty) in &p.textures {
                        key.tex_types[u as usize & 15] = match ty {
                            3 => 1,
                            4 => 2,
                            _ => 0,
                        };
                    }
                    match wgsl::pixel_gl(&p.shader, key) {
                        Ok(t) => Some((
                            t.wgsl,
                            0,
                            t.layout.c,
                            t.layout.size,
                            format!("arb fp {name}"),
                        )),
                        Err(e) => {
                            log::warn!("OpenGL: fragment program {name}: {e}");
                            None
                        }
                    }
                }
            };
            let (code, inputs, consts_at, size, label) = made?;
            if host::env_var("THESEUS_GL_WGSL").is_some() {
                log::info!("OpenGL: {label}:\n{code}");
            }
            let h = self.core.rec.create(
                K::Shader,
                &format!(r#"{{"label":"{label}","code":{}}}"#, json_str(&code)),
            );
            self.modules.insert(
                key.clone(),
                Module {
                    h,
                    inputs,
                    consts_at,
                    size,
                },
            );
        }
        self.modules.get(&key)
    }

    fn matrix(&self, m: arb::StateMatrix) -> M4 {
        let base = match m.which {
            arb::MODELVIEW => *self.st.mv(),
            arb::PROJECTION => *self.st.proj(),
            arb::MVP => mul(self.st.proj(), self.st.mv()),
            w if (arb::TEXTURE0..arb::TEXTURE0 + UNITS as u8).contains(&w) => *self.st.units
                [(w - arb::TEXTURE0) as usize]
                .matrix
                .last()
                .unwrap(),
            _ => IDENTITY,
        };
        match m.modifier {
            1 => inverse(&base),
            2 => transpose(&base),
            3 => transpose(&inverse(&base)),
            _ => base,
        }
    }

    /// An ARB program's constants into `b` from row `at`.
    fn arb_consts(
        &self,
        consts: &[arb::Const],
        prog: u32,
        fragment: bool,
        b: &mut [[u32; 4]],
        at: u32,
    ) {
        let env = if fragment {
            &self.st.fp_env
        } else {
            &self.st.vp_env
        };
        let local = self.programs.get(&prog).map(|p| &p.local);
        for (k, c) in consts.iter().enumerate() {
            let v = match *c {
                arb::Const::Env(n) => env.get(n as usize).copied().unwrap_or([0.0; 4]),
                arb::Const::Local(n) => local
                    .and_then(|l| l.get(n as usize))
                    .copied()
                    .unwrap_or([0.0; 4]),
                arb::Const::Matrix(m, r) => row(&self.matrix(m), r as usize & 3),
            };
            if let Some(slot) = b.get_mut((at as usize) + k) {
                *slot = bits4(v);
            }
        }
    }

    /// The current value of input location `n` (an input without an array).
    fn current(&self, n: u32) -> [f32; 4] {
        match n {
            2 => {
                let v = self.st.normal;
                [v[0], v[1], v[2], 1.0]
            }
            3 => self.st.color,
            8..=15 => self.st.units[n as usize - 8].texcoord,
            n => self.st.attribs[n as usize & 15],
        }
    }

    /// The array feeding input location `n` with a vertex program bound: its generic attribute
    /// when enabled, else the conventional array it aliases (NVIDIA's mapping).
    fn arb_array(&self, n: u32) -> Option<Array> {
        let g = self.st.generic[n as usize & 15];
        if g.enabled {
            return Some(g);
        }
        let a = match n {
            0 => self.st.vertex,
            2 => self.st.normal_array,
            3 => self.st.color_array,
            8..=15 => self.st.texcoord[n as usize - 8],
            _ => return None,
        };
        a.enabled.then_some(a)
    }

    /// Room for a draw's blocks, header and scratch, or submit first.
    pub(super) fn room(&mut self, scratch: usize) {
        if self.core.data.len() * 16 + 32768 > DATA_BYTES as usize
            || self.core.hd.len() * 16 + 16 > HD_BYTES as usize
            || self.core.scratch.len() + scratch + 4096 > SCRATCH_BYTES as usize
        {
            self.core.submit();
        }
    }

    fn draw(
        &mut self,
        mem: &runtime::Memory,
        mode: u32,
        indices: Option<Vec<u32>>,
        first: u32,
        count: u32,
        source: DrawSource<'_>,
    ) {
        if self.st.cull && self.st.cull_face == 0x0408 && mode >= e::TRIANGLES {
            return; // FRONT_AND_BACK culls every polygon
        }
        // A count past the vertex cap is skipped before anything is sized by it (the element
        // order below is up to 6/4 of it).
        if count > MAX_DRAW_VERTICES {
            self.warn(format!("draw of {count} vertices skipped"));
            return;
        }
        // ---- Vertex/fragment stages.
        let vp = self
            .st
            .vertex_program
            .then_some(self.st.vp)
            .filter(|n| self.programs.get(n).is_some_and(|p| p.parsed.is_some()));
        let fp = self
            .st
            .fragment_program
            .then_some(self.st.fp)
            .filter(|n| self.programs.get(n).is_some_and(|p| p.parsed.is_some()));
        if (self.st.vertex_program && vp.is_none()) || (self.st.fragment_program && fp.is_none()) {
            // An enabled program that didn't translate: GL would raise INVALID_OPERATION.
            return;
        }
        // glShadeModel(GL_FLAT): use @interpolate(flat) in the FFP shaders and reorder indices
        // so GL's Table 2.9 provoking vertex is first (no CPU vertex copying; works directly on
        // GPU VBOs). Only enabled when per-vertex color varies (Y6); uniform current color gives
        // the same result with smooth shading without building an index buffer or extra shaders.
        let flat = if self.st.shade_model == 0x1D00 && mode != e::POINTS {
            if vp.is_some() || fp.is_some() {
                crate::faked::faked!(
                    "gl",
                    "glShadeModel(GL_FLAT) with ARB vertex or fragment program: interpolated smoothly"
                );
                false
            } else {
                match source {
                    DrawSource::Imm(_) => true,
                    DrawSource::SavedList(s) => s.has_color,
                    DrawSource::Arrays => self.st.color_array.enabled,
                }
            }
        } else {
            false
        };
        // Elements in draw order, and the topology.
        let (topo, order) = topology(mode, count as usize, flat);
        let elems: Option<Vec<u32>> = match (&indices, &order) {
            (Some(ix), Some(o)) => Some(
                o.iter()
                    .map(|&i| ix.get(i as usize).copied().unwrap_or(0))
                    .collect(),
            ),
            (Some(ix), None) => Some(ix.clone()),
            (None, Some(o)) => Some(o.iter().map(|&i| first.wrapping_add(i)).collect()),
            (None, None) => None,
        };
        let (vmin, vmax) = match &elems {
            Some(e) if !e.is_empty() => (*e.iter().min().unwrap(), *e.iter().max().unwrap()),
            Some(_) => return,
            None => match first.checked_add(count.saturating_sub(1)) {
                Some(last) => (first, last),
                None => return crate::guest::bad_pointer("glDrawArrays", first),
            },
        };
        // (In u64: indices spanning 0..=0xffffffff are 1 << 32 vertices.)
        let nverts = u64::from(vmax.saturating_sub(vmin)).saturating_add(1);
        if nverts > u64::from(MAX_DRAW_VERTICES) {
            self.warn(format!("draw over {nverts} vertices skipped"));
            return;
        }
        // Clip planes are evaluated in the FFP fragment shader via a dedicated eye-position
        // varying (only compiled when a clip plane is enabled). Mask them to 0 when an ARB
        // vertex or fragment program is active and register the divergence.
        let frag_clip_mask = if self.st.clip_mask == 0 {
            0
        } else if vp.is_some() {
            crate::faked::faked!(
                "gl",
                "user clip planes with ARB_vertex_program (including position-invariant vertex programs): masked off"
            );
            0
        } else if fp.is_some() {
            crate::faked::faked!(
                "gl",
                "user clip planes with ARB_fragment_program (triangles, lines, points): masked off"
            );
            0
        } else {
            self.st.clip_mask
        };
        let (fs_key, mut ftex) = match fp {
            Some(p) => {
                let prog = self.programs[&p].parsed.as_ref().unwrap();
                let ver = self.programs[&p].version;
                let textures = prog.textures.clone();
                let mut ftex = Vec::new();
                for (u, ty) in textures {
                    let slot = match ty {
                        3 => 1usize,
                        4 => 2,
                        _ => 0,
                    };
                    let (tex, view, samp) = match self.unit_texture(u as usize, slot) {
                        Some(t) => t,
                        None => {
                            let (t, v) = self.dummies[slot];
                            let s = self.dummy_sampler();
                            (t, v, s)
                        }
                    };
                    ftex.push((u, slot as u8, view, samp, tex));
                }
                (ModKey::ArbFs(p, ver, alpha_code(&self.st)), ftex)
            }
            None => {
                let (k, t) = self.ffp_fragment(frag_clip_mask != 0, flat);
                (ModKey::FfpFs(k), t)
            }
        };
        ftex.sort_by_key(|t| t.0);
        // Inputs: (location, source).
        let mut inputs: Vec<(u32, Src<'_>)> = Vec::new();
        let mut missing: Vec<u32> = Vec::new();
        let vs_key = match vp {
            Some(p) => {
                let prog = self.programs[&p].parsed.as_ref().unwrap();
                let ver = self.programs[&p].version;
                let want = prog.inputs;
                let mut present = 0u16;
                for n in 0..16u32 {
                    if want & (1 << n) == 0 {
                        continue;
                    }
                    let src = match source {
                        DrawSource::Imm(_) => match n {
                            0 => Some(Src::Imm(0)),
                            3 => Some(Src::Imm(4)),
                            2 => Some(Src::Imm(8)),
                            8..=15 => Some(Src::Imm(12 + 4 * (n as usize - 8))),
                            _ => None,
                        },
                        DrawSource::SavedList(s) => s.arb_attr(n).map(Src::Saved),
                        DrawSource::Arrays => self.arb_array(n).map(Src::Array),
                    };
                    match src {
                        Some(s) => {
                            present |= 1 << n;
                            inputs.push((n, s));
                        }
                        None => missing.push(n),
                    }
                }
                ModKey::ArbVs(p, ver, present)
            }
            None => {
                let mut k = ffp::VsKey {
                    fog: self.st.fog,
                    clip: frag_clip_mask != 0,
                    flat,
                    ..Default::default()
                };
                // Units whose coordinates the fragment stage reads.
                let mut units = 0u8;
                match fs_key {
                    ModKey::FfpFs(f) => {
                        for u in 0..UNITS {
                            if f.units.get(u).is_some_and(|unit| unit.target != 0) {
                                units |= 1 << u;
                            }
                        }
                    }
                    _ => {
                        // A fragment program reads fragment.texcoord[n]: all units' coordinates.
                        units = 0xff;
                    }
                }
                k.units = units;
                let mut normal_needed = false;
                for u in 0..UNITS {
                    if units & (1 << u) == 0 {
                        continue;
                    }
                    let unit = &self.st.units[u];
                    for c in 0..4 {
                        let g = unit.texgen[c];
                        if !g.enabled {
                            continue;
                        }
                        k.texgen[u][c] = match g.mode {
                            0x2401 => ffp::TG_OBJECT,
                            0x2400 => ffp::TG_EYE,
                            0x2402 => ffp::TG_SPHERE,
                            0x8512 => ffp::TG_REFLECTION,
                            0x8511 => ffp::TG_NORMAL,
                            _ => ffp::TG_OFF,
                        };
                        if matches!(
                            k.texgen[u][c],
                            ffp::TG_SPHERE | ffp::TG_REFLECTION | ffp::TG_NORMAL
                        ) {
                            normal_needed = true;
                        }
                    }
                    if *unit.matrix.last().unwrap() != IDENTITY {
                        k.tex_matrix |= 1 << u;
                    }
                }
                k.arrays = 1;
                match source {
                    DrawSource::Imm(_) => {
                        inputs.push((0, Src::Imm(0)));
                        k.arrays |= 2;
                        inputs.push((3, Src::Imm(4)));
                        if normal_needed {
                            k.arrays |= 4;
                            inputs.push((2, Src::Imm(8)));
                        }
                        for u in 0..UNITS {
                            if units & (1 << u) != 0 {
                                k.arrays |= 1u16 << 8u32.saturating_add(u as u32);
                                inputs.push((
                                    8u32.saturating_add(u as u32),
                                    Src::Imm(12usize.saturating_add(4usize.saturating_mul(u))),
                                ));
                            }
                        }
                    }
                    DrawSource::SavedList(s) => {
                        if !s.has_vertex {
                            return;
                        }
                        inputs.push((0, Src::Saved(&s.positions)));
                        if s.has_color {
                            k.arrays |= 2;
                            inputs.push((3, Src::Saved(&s.colors)));
                        }
                        if normal_needed && s.has_normal {
                            k.arrays |= 4;
                            inputs.push((2, Src::Saved(&s.normals)));
                        }
                        for u in 0..UNITS {
                            if units & (1 << u) != 0
                                && s.texcoord_mask & (1u8 << u) != 0
                                && let Some(tc) = s.texcoords.get(u)
                            {
                                k.arrays |= 1u16 << 8u32.saturating_add(u as u32);
                                inputs.push((8u32.saturating_add(u as u32), Src::Saved(tc)));
                            }
                        }
                    }
                    DrawSource::Arrays => {
                        if !self.st.vertex.enabled {
                            return;
                        }
                        inputs.push((0, Src::Array(self.st.vertex)));
                        if self.st.color_array.enabled {
                            k.arrays |= 2;
                            inputs.push((3, Src::Array(self.st.color_array)));
                        }
                        if normal_needed && self.st.normal_array.enabled {
                            k.arrays |= 4;
                            inputs.push((2, Src::Array(self.st.normal_array)));
                        }
                        for u in 0..UNITS {
                            let a = self.st.texcoord[u];
                            if units & (1 << u) != 0 && a.enabled {
                                k.arrays |= 1 << (8 + u);
                                inputs.push((8 + u as u32, Src::Array(a)));
                            }
                        }
                    }
                }
                ModKey::FfpVs(k)
            }
        };

        // ---- Vertex buffers: GPU copies of buffer objects as they are, else copies.
        let direct = matches!(source, DrawSource::Arrays)
            && inputs.iter().all(|(_, s)| match s {
                Src::Array(a) => {
                    a.buffer != 0
                        && direct_format(a).is_some()
                        && a.ptr % 4 == 0
                        && a.stride() % 4 == 0
                        && self.buffers.get(&a.buffer).is_some_and(|b| {
                            u64::from(a.ptr)
                                .saturating_add(
                                    u64::from(vmax).saturating_mul(u64::from(a.stride())),
                                )
                                .saturating_add(u64::from(a.elem_size()))
                                <= b.data.len() as u64
                        })
                }
                Src::Imm(_) | Src::Saved(_) => false,
            });
        let mut feeds: Vec<(u32, Feed)> = Vec::new();
        if direct {
            for &(loc, s) in &inputs {
                let Src::Array(a) = s else { continue };
                let Some(h) = self.gpu_buffer(a.buffer) else {
                    return;
                };
                let Some((f, _)) = direct_format(&a) else {
                    return;
                };
                feeds.push((loc, Feed::Gpu(h, a.ptr, a.stride(), f)));
            }
        } else {
            for &(loc, s) in &inputs {
                let mut out = Vec::new();
                let fmt = match s {
                    Src::Imm(off) => {
                        let DrawSource::Imm(verts) = source else {
                            continue;
                        };
                        out.reserve((nverts as usize).saturating_mul(16));
                        for v in vmin..=vmax {
                            if let Some(vert) = verts.get(v as usize)
                                && let Some(slice) = vert.get(off..off.saturating_add(4))
                            {
                                for x in slice {
                                    out.extend_from_slice(&x.to_le_bytes());
                                }
                            }
                        }
                        "float32x4"
                    }
                    Src::Saved(slice) => {
                        out.reserve(nverts as usize * 16);
                        for v in vmin..=vmax {
                            let val = slice
                                .get(v as usize)
                                .copied()
                                .unwrap_or([0.0, 0.0, 0.0, 1.0]);
                            for x in val {
                                out.extend_from_slice(&x.to_le_bytes());
                            }
                        }
                        "float32x4"
                    }
                    Src::Array(a) => {
                        let es = a.elem_size() as usize;
                        let stride = a.stride();
                        let direct_f = direct_format(&a).filter(|(_, sz)| sz % 4 == 0);
                        let host: Option<&[u8]> = if a.buffer != 0 {
                            self.buffers.get(&a.buffer).map(|b| &b.data[..])
                        } else {
                            None
                        };
                        if a.buffer != 0 && host.is_none() {
                            return;
                        }
                        out.reserve(nverts as usize * 16);
                        // An element past the buffer's data or past guest memory reads as
                        // zeros (issue 0867); offsets in u64, so nothing wraps. A client
                        // array is checked once, its whole span, and reported once.
                        let zeros = direct_f.map_or(16, |f| f.1 as usize).min(16);
                        let at = |v: u32| {
                            u64::from(a.ptr)
                                .saturating_add(u64::from(v).saturating_mul(u64::from(stride)))
                        };
                        let span_end = at(vmax).saturating_add(es as u64);
                        let client_ok = host.is_some()
                            || (u32::try_from(span_end).is_ok()
                                && crate::guest::user_bytes(
                                    mem,
                                    at(vmin) as u32,
                                    span_end.saturating_sub(at(vmin)) as usize,
                                )
                                .is_some());
                        if !client_ok {
                            crate::guest::bad_pointer("a client vertex array", a.ptr);
                        }
                        for v in vmin..=vmax {
                            let el: Option<&[u8]> = match (host, usize::try_from(at(v))) {
                                (Some(h), Ok(o)) => o.checked_add(es).and_then(|e| h.get(o..e)),
                                (None, Ok(_)) if client_ok => {
                                    crate::guest::user_bytes(mem, at(v) as u32, es)
                                }
                                _ => None,
                            };
                            let Some(el) = el else {
                                out.resize(out.len().saturating_add(zeros), 0);
                                continue;
                            };
                            match direct_f {
                                Some(_) => out.extend_from_slice(el),
                                None => {
                                    let mut c = [0.0f32, 0.0, 0.0, 1.0];
                                    for (k, slot) in
                                        c.iter_mut().enumerate().take(a.size.min(4) as usize)
                                    {
                                        *slot = component(el, &a, k);
                                    }
                                    for x in c {
                                        out.extend_from_slice(&x.to_le_bytes());
                                    }
                                }
                            }
                        }
                        direct_f.map_or("float32x4", |f| f.0)
                    }
                };
                let stride = (out.len() / nverts as usize) as u32;
                feeds.push((loc, Feed::Bytes(out, stride, fmt)));
            }
        }
        let scratch_need: usize = feeds
            .iter()
            .map(|(_, f)| match f {
                Feed::Bytes(b, _, _) => b.len().saturating_add(4),
                _ => 0,
            })
            .sum::<usize>()
            .saturating_add(
                elems
                    .as_ref()
                    .map_or(0, |e| e.len().saturating_mul(4).saturating_add(4)),
            );
        if scratch_need.saturating_add(8192) > SCRATCH_BYTES as usize {
            // Split draws exceeding the 4 MiB scratch buffer along primitive boundaries so
            // arbitrarily large meshes (both GPU VBOs with huge index lists and client arrays)
            // render completely without dropping or shrinking geometry.
            let (step, overlap): (usize, usize) = match topo {
                0 => (1, 0),
                1 => (2, 0),
                2 => (1, 1),
                3 => (3, 0),
                _ => (2, 2),
            };
            let align_step = |n: usize| n.checked_div(step).unwrap_or(0).saturating_mul(step);
            if direct {
                if let Some(ix) = elems.as_deref() {
                    let budget = (SCRATCH_BYTES as usize) >> 3;
                    let body = align_step(budget.saturating_sub(overlap));
                    let cap = body.max(step).saturating_add(overlap);
                    let mut off = 0usize;
                    while off.saturating_add(overlap) < ix.len() {
                        let raw_end = off.saturating_add(cap).min(ix.len());
                        let usable = if topo == 4 && raw_end == ix.len() {
                            raw_end.saturating_sub(off)
                        } else {
                            overlap.saturating_add(align_step(
                                raw_end.saturating_sub(off).saturating_sub(overlap),
                            ))
                        };
                        if usable <= overlap {
                            break;
                        }
                        let end = off.saturating_add(usable);
                        if let Some(chunk) = ix.get(off..end) {
                            let chunk_scratch = chunk.len().saturating_mul(4).saturating_add(4);
                            self.submit_draw(
                                topo,
                                Some(chunk),
                                0,
                                chunk.len() as u32,
                                vmin,
                                vmax,
                                true,
                                &feeds,
                                &vs_key,
                                &fs_key,
                                &ftex,
                                &missing,
                                frag_clip_mask,
                                chunk_scratch,
                            );
                        }
                        if end >= ix.len() {
                            break;
                        }
                        off = end.saturating_sub(overlap);
                    }
                }
                return;
            }
            let bytes_per_vert: usize = feeds
                .iter()
                .map(|(_, f)| match f {
                    Feed::Bytes(_, stride, _) => *stride as usize,
                    _ => 0,
                })
                .sum::<usize>()
                .max(1);
            let max_verts = ((SCRATCH_BYTES as usize) >> 1)
                .checked_div(bytes_per_vert)
                .unwrap_or(1)
                .max(step.saturating_add(overlap));
            let body = align_step(max_verts.saturating_sub(overlap));
            let cap = body.max(step).saturating_add(overlap);
            match elems.as_deref() {
                Some(ix) => {
                    let mut off = 0usize;
                    while off.saturating_add(overlap) < ix.len() {
                        let raw_end = off.saturating_add(cap).min(ix.len());
                        let usable = if topo == 4 && raw_end == ix.len() {
                            raw_end.saturating_sub(off)
                        } else {
                            overlap.saturating_add(align_step(
                                raw_end.saturating_sub(off).saturating_sub(overlap),
                            ))
                        };
                        if usable <= overlap {
                            break;
                        }
                        let end = off.saturating_add(usable);
                        let Some(chunk) = ix.get(off..end) else {
                            break;
                        };
                        let mut cfeeds: Vec<(u32, Feed)> = Vec::with_capacity(feeds.len());
                        for &(loc, ref f) in &feeds {
                            if let Feed::Bytes(b, stride, fmt) = f {
                                let s = *stride as usize;
                                let mut out = Vec::with_capacity(chunk.len().saturating_mul(s));
                                for &idx in chunk {
                                    let rel = idx.saturating_sub(vmin) as usize;
                                    let start = rel.saturating_mul(s);
                                    if let Some(el) =
                                        start.checked_add(s).and_then(|e| b.get(start..e))
                                    {
                                        out.extend_from_slice(el);
                                    } else {
                                        out.resize(out.len().saturating_add(s), 0);
                                    }
                                }
                                cfeeds.push((loc, Feed::Bytes(out, *stride, fmt)));
                            }
                        }
                        let clen = chunk.len() as u32;
                        let chunk_scratch: usize = cfeeds
                            .iter()
                            .map(|(_, f)| match f {
                                Feed::Bytes(b, _, _) => b.len().saturating_add(4),
                                _ => 0,
                            })
                            .sum();
                        self.submit_draw(
                            topo,
                            None,
                            0,
                            clen,
                            0,
                            clen.saturating_sub(1),
                            false,
                            &cfeeds,
                            &vs_key,
                            &fs_key,
                            &ftex,
                            &missing,
                            frag_clip_mask,
                            chunk_scratch,
                        );
                        if end >= ix.len() {
                            break;
                        }
                        off = end.saturating_sub(overlap);
                    }
                }
                None => {
                    let total = count as usize;
                    let mut off = 0usize;
                    while off.saturating_add(overlap) < total {
                        let raw_end = off.saturating_add(cap).min(total);
                        let usable = if topo == 4 && raw_end == total {
                            raw_end.saturating_sub(off)
                        } else {
                            overlap.saturating_add(align_step(
                                raw_end.saturating_sub(off).saturating_sub(overlap),
                            ))
                        };
                        if usable <= overlap {
                            break;
                        }
                        let end = off.saturating_add(usable);
                        let mut cfeeds: Vec<(u32, Feed)> = Vec::with_capacity(feeds.len());
                        for &(loc, ref f) in &feeds {
                            if let Feed::Bytes(b, stride, fmt) = f {
                                let s = *stride as usize;
                                let lo = off.saturating_mul(s);
                                let hi = end.saturating_mul(s);
                                let slice = b.get(lo..hi).unwrap_or(&[]);
                                cfeeds.push((loc, Feed::Bytes(slice.to_vec(), *stride, fmt)));
                            }
                        }
                        let clen = usable as u32;
                        let chunk_scratch: usize = cfeeds
                            .iter()
                            .map(|(_, f)| match f {
                                Feed::Bytes(b, _, _) => b.len().saturating_add(4),
                                _ => 0,
                            })
                            .sum();
                        self.submit_draw(
                            topo,
                            None,
                            0,
                            clen,
                            0,
                            clen.saturating_sub(1),
                            false,
                            &cfeeds,
                            &vs_key,
                            &fs_key,
                            &ftex,
                            &missing,
                            frag_clip_mask,
                            chunk_scratch,
                        );
                        if end >= total {
                            break;
                        }
                        off = end.saturating_sub(overlap);
                    }
                }
            }
            return;
        }
        self.submit_draw(
            topo,
            elems.as_deref(),
            first,
            count,
            vmin,
            vmax,
            direct,
            &feeds,
            &vs_key,
            &fs_key,
            &ftex,
            &missing,
            frag_clip_mask,
            scratch_need,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn submit_draw(
        &mut self,
        topo: u8,
        elems: Option<&[u32]>,
        first: u32,
        count: u32,
        vmin: u32,
        vmax: u32,
        direct: bool,
        feeds: &[(u32, Feed)],
        vs_key: &ModKey,
        fs_key: &ModKey,
        ftex: &[(u8, u8, H, H, H)],
        missing: &[u32],
        frag_clip_mask: u8,
        scratch_need: usize,
    ) {
        self.room(scratch_need);

        // Slots: buffer objects grouped by (buffer, stride) where the attributes fit one
        // stride from the lowest; copies one slot each.
        let mut slots: Vec<(H, u32, u32, Vec<(u32, &'static str, u32)>)> = Vec::new();
        let mut gpu: Vec<(H, u32, u32, u32, &'static str)> = Vec::new();
        for (loc, f) in feeds {
            match f {
                Feed::Gpu(h, ptr, stride, fmt) => gpu.push((*h, *stride, *ptr, *loc, fmt)),
                Feed::Bytes(b, stride, fmt) => {
                    let Some(at) = self.core.scratch(b, 4) else {
                        return;
                    };
                    slots.push((self.core.scratch_buf, at, *stride, vec![(*loc, fmt, 0)]));
                }
            }
        }
        gpu.sort_by_key(|g| (g.0, g.1, g.2));
        let fsize = |f: &str| -> u32 {
            match f {
                "float32" | "unorm8x4" | "snorm8x4" | "snorm16x2" | "unorm16x2" | "float16x2" => 4,
                "unorm8x2" => 2,
                "float32x2" | "snorm16x4" | "unorm16x4" | "float16x4" => 8,
                "float32x3" => 12,
                _ => 16,
            }
        };
        for (h, stride, ptr, loc, fmt) in gpu {
            match slots.last_mut() {
                Some(s)
                    if s.0 == h
                        && s.2 == stride
                        && ptr
                            .checked_sub(s.1)
                            .is_some_and(|off| off.saturating_add(fsize(fmt)) <= stride) =>
                {
                    s.3.push((loc, fmt, ptr.saturating_sub(s.1)));
                }
                _ => slots.push((h, ptr, stride, vec![(loc, fmt, 0)])),
            }
        }
        if slots.len() > 8 {
            self.warn(format!("draw with {} vertex buffers skipped", slots.len()));
            return;
        }
        // Copied vertices start at vmin; buffer objects at vertex 0.
        let base_vertex: i32 = if direct {
            0
        } else {
            (vmin as i32).wrapping_neg()
        };

        // ---- Shaders.
        let Some(vsm) = self.module(vs_key.clone()) else {
            return;
        };
        let (vs_h, vs_at, vs_size) = (vsm.h, vsm.consts_at, vsm.size);
        let _ = vsm.inputs;
        let Some(fsm) = self.module(fs_key.clone()) else {
            return;
        };
        let (fs_h, fs_at, fs_size) = (fsm.h, fsm.consts_at, fsm.size);

        // ---- Textures: bind group 1 (pre-sorted by unit in `draw`).
        let sig: Sig = ftex.iter().map(|t| (t.0, t.1, true)).collect();
        let (bgl, layout) = self.core.layout(&sig);
        let bg1 = if bgl == 0 {
            0
        } else {
            let entries: Vec<(H, H)> = ftex.iter().map(|t| (t.2, t.3)).collect();
            let key = (bgl, entries.clone());
            match self.core.bind_groups.get(&key) {
                Some(&b) => b,
                None => {
                    let mut e = String::new();
                    for t in ftex {
                        if !e.is_empty() {
                            e.push(',');
                        }
                        let _ = write!(
                            e,
                            "[{},{}],[{},{}]",
                            t.0.saturating_mul(2),
                            t.2,
                            t.0.saturating_mul(2).saturating_add(1),
                            t.3
                        );
                    }
                    let b = self.core.rec.create(
                        K::BindGroup,
                        &format!(r#"{{"layout":{bgl},"entries":[{e}]}}"#),
                    );
                    self.core.bind_groups.insert(key, b);
                    b
                }
            }
        };
        for t in ftex {
            self.core.used_tex.insert(t.4);
        }

        // ---- Pipeline.
        let st = &self.st;
        let swap_faces = st.front_face == 0x0900; // CW front faces
        let cull = if st.cull && topo >= 3 {
            match (st.cull_face, swap_faces) {
                (0x0404, false) | (0x0405, true) => 1, // front
                _ => 2,                                // back
            }
        } else {
            0
        };
        let stencil = st.stencil_test.then(|| {
            let f = st.stencil[0];
            let b = if st.stencil_two_side {
                st.stencil[1]
            } else {
                f
            };
            let (f, b) = if swap_faces { (b, f) } else { (f, b) };
            [
                f.func,
                f.fail,
                f.zfail,
                f.zpass,
                b.func,
                b.fail,
                b.zfail,
                b.zpass,
                f.mask & 0xff,
                f.write_mask & 0xff,
            ]
        });
        let blend = st.blend.then(|| {
            canonical_blend([
                st.blend_eq[0],
                st.blend_src[0],
                st.blend_dst[0],
                st.blend_eq[1],
                st.blend_src[1],
                st.blend_dst[1],
            ])
        });
        let mask = st
            .color_mask
            .iter()
            .enumerate()
            .fold(0u8, |m, (i, &b)| m | (b as u8) << i);
        let bias = if st.offset_fill && topo >= 3 {
            (st.offset[1] as i32, st.offset[0].to_bits())
        } else {
            (0, 0)
        };
        let indexed = elems.is_some();
        // 16-bit indices unless a vertex index needs more (or is a strip's restart value).
        let wide = vmax >= 0xffff;
        let pk = PipeKey {
            layout,
            vs: vs_h,
            fs: fs_h,
            buffers: slots.iter().map(|s| (s.2, s.3.clone())).collect(),
            topology: topo,
            strip: if indexed && matches!(topo, 2 | 4) {
                1u8.saturating_add(wide as u8)
            } else {
                0
            },
            cull,
            depth: Some((
                st.depth_test && st.depth_mask,
                if st.depth_test { st.depth_func } else { 0x0207 },
            )),
            stencil,
            bias,
            blend,
            mask,
        };
        let p = self.pipeline(&pk);

        // ---- Pass state.
        self.bind_targets();
        let pf = self.apply_view();
        if self.core.cur.pipeline != p {
            self.core.emit(Op::SetPipeline, &[p]);
            self.core.cur.pipeline = p;
            if let Some(s) = self.core.stats.as_mut() {
                s.pipelines = s.pipelines.saturating_add(1);
            }
        }
        if bg1 != 0 && self.core.cur.bg1 != bg1 {
            self.core.emit(Op::SetBindGroup, &[1, bg1]);
            self.core.cur.bg1 = bg1;
            if let Some(s) = self.core.stats.as_mut() {
                s.bind_groups = s.bind_groups.saturating_add(1);
            }
        }
        if stencil.is_some() {
            let r = (self.st.stencil[0].reference & 0xff) as u32;
            if self.core.cur.stencil_ref != Some(r) {
                self.core.emit(Op::StencilRef, &[r]);
                self.core.cur.stencil_ref = Some(r);
            }
        }
        if let Some(b) = blend
            && [b[1], b[2], b[4], b[5]]
                .iter()
                .any(|f| (0x8001..=0x8004).contains(f))
        {
            // The pass's blend key: a number per run of the same color (a hash of the color
            // could match another).
            let eff = effective_blend_color(
                self.st.blend_color,
                self.st.blend_src[0],
                self.st.blend_dst[0],
            );
            let c = bits4(eff);
            if self.blend_sent.0 != c {
                self.blend_sent = (c, self.blend_sent.1.wrapping_add(1));
            }
            let key = self.blend_sent.1;
            if self.core.cur.blend != Some(key) {
                self.core.emit(Op::BlendConstant, &c);
                self.core.cur.blend = Some(key);
            }
        }
        for (k, s) in slots.iter().enumerate() {
            self.core.set_vb(k, s.0, s.1);
            if s.0 != self.core.scratch_buf {
                let (lo, hi) = (
                    s.1.saturating_add(vmin.saturating_mul(s.2)),
                    s.1.saturating_add(vmax.saturating_add(1).saturating_mul(s.2)),
                );
                self.core.drawn.entry(s.0).or_default().push((lo, hi));
            }
        }

        // ---- Constant blocks.
        let mut vb = vec![[0u32; 4]; vs_size as usize];
        if let Some(slot) = vb.get_mut(0) {
            *slot = bits4(pf);
        }
        match vs_key {
            ModKey::FfpVs(_) => self.ffp_vs_block(&mut vb),
            ModKey::ArbVs(p, _, _) => {
                for (k, &n) in missing.iter().enumerate() {
                    if let Some(r) = vb.get_mut(1usize.saturating_add(k)) {
                        *r = bits4(self.current(n));
                    }
                }
                if let Some(parsed) = self.programs.get(p).and_then(|pr| pr.parsed.as_ref()) {
                    let consts = parsed.consts.clone();
                    self.arb_consts(&consts, *p, false, &mut vb, vs_at);
                }
            }
            _ => {}
        }
        let mut pb = vec![[0u32; 4]; fs_size.max(wgsl::PS_HEADER) as usize];
        if let Some(r) = pb.get_mut(0) {
            *r = bits4([
                (self.st.alpha_ref.clamp(0.0, 1.0) * 255.0),
                frag_clip_mask as f32,
                0.0,
                0.0,
            ]);
        }
        if self.st.fog {
            let mode = match self.st.fog_mode {
                0x2601 => 1.0f32, // GL_LINEAR
                0x0800 => 2.0,    // GL_EXP
                0x0801 => 3.0,    // GL_EXP2
                _ => 0.0,
            };
            // Mesa: main/fog.c update_fog_scale, 1 when start == end.
            let inv_range = if self.st.fog_end == self.st.fog_start {
                1.0
            } else {
                1.0 / (self.st.fog_end - self.st.fog_start)
            };
            if let Some(r) = pb.get_mut(1) {
                *r = bits4(self.st.fog_color);
            }
            if let Some(r) = pb.get_mut(2) {
                *r = bits4([mode, self.st.fog_end, inv_range, self.st.fog_density]);
            }
        }
        match fs_key {
            ModKey::FfpFs(pk) => {
                for u in 0..UNITS {
                    if let (Some(r), Some(unit)) = (
                        pb.get_mut((ffp::PB_ENV as usize).saturating_add(u)),
                        self.st.units.get(u),
                    ) {
                        *r = bits4(unit.env.color);
                    }
                }
                if pk.clip {
                    for i in 0..6 {
                        if let (Some(r), Some(pl)) = (
                            pb.get_mut((ffp::PB_CLIP_PLANES as usize).saturating_add(i)),
                            self.st.clip_planes.get(i),
                        ) {
                            *r = bits4(pl.map(|x| x as f32));
                        }
                    }
                }
            }
            ModKey::ArbFs(p, _, _) => {
                if let Some(parsed) = self.programs.get(p).and_then(|pr| pr.parsed.as_ref()) {
                    let consts = parsed.consts.clone();
                    self.arb_consts(&consts, *p, true, &mut pb, fs_at);
                }
            }
            _ => {}
        }
        let vbase = self.core.block(vb, true);
        let pbase = self.core.block(pb, false);
        let did = self.core.hd.len() as u32;
        self.core.hd.push([vbase, pbase, 0, 0]);
        if let Some(s) = self.core.stats.as_mut() {
            s.draws = s.draws.saturating_add(1);
        }
        self.draws = self.draws.saturating_add(1);

        // ---- The draw.
        match elems {
            Some(ix) => {
                let bytes: Vec<u8> = if wide {
                    ix.iter().flat_map(|v| v.to_le_bytes()).collect()
                } else {
                    let mut b: Vec<u8> =
                        ix.iter().flat_map(|&v| (v as u16).to_le_bytes()).collect();
                    if b.len() % 4 != 0 {
                        b.extend_from_slice(&[0, 0]);
                    }
                    b
                };
                let Some(at) = self.core.scratch(&bytes, 4) else {
                    return;
                };
                let sb = self.core.scratch_buf;
                self.core.set_ib(sb, wide, at);
                self.core
                    .draw_now(true, ix.len() as u32, 0, base_vertex, did);
            }
            None => {
                let first = (first as i32).wrapping_add(base_vertex) as u32;
                self.core.draw_now(false, count, first, 0, did);
            }
        }
    }

    fn dummy_sampler(&mut self) -> H {
        let key = [1, 1, 0, 0, 0, 0, 1, 1];
        if let Some(&s) = self.samplers.get(&key) {
            return s;
        }
        let s = self.core.rec.create(
            K::Sampler,
            r#"{"mag":"linear","min":"linear","mip":"nearest","u":"repeat","v":"repeat","w":"repeat","lodMin":0,"lodMax":0}"#,
        );
        self.samplers.insert(key, s);
        s
    }

    /// The fixed-function vertex block (ffp.rs's rows).
    fn ffp_vs_block(&self, b: &mut [[u32; 4]]) {
        let st = &self.st;
        let mut put = |row: u32, v: [f32; 4]| {
            if let Some(r) = b.get_mut(row as usize) {
                *r = bits4(v);
            }
        };
        put(ffp::VB_COLOR, st.color);
        put(
            ffp::VB_NORMAL,
            [st.normal[0], st.normal[1], st.normal[2], 1.0],
        );
        for u in 0..UNITS {
            put(ffp::VB_TEXCOORD + u as u32, st.units[u].texcoord);
        }
        let mv = *st.mv();
        let mvp = mul(st.proj(), &mv);
        for r in 0..4 {
            put(ffp::VB_MVP + r as u32, row(&mvp, r));
            put(ffp::VB_MODELVIEW + r as u32, row(&mv, r));
        }
        // The normal matrix: the inverse transpose's upper 3x3 rows = the inverse's columns.
        let inv = inverse(&mv);
        for r in 0..3 {
            put(
                ffp::VB_NORMAL_MATRIX + r as u32,
                [inv[r * 4], inv[r * 4 + 1], inv[r * 4 + 2], 0.0],
            );
        }
        for u in 0..UNITS {
            let unit = &st.units[u];
            let base = ffp::VB_UNITS + 8 * u as u32;
            let m = unit.matrix.last().unwrap();
            for r in 0..4 {
                put(base + r as u32, row(m, r));
            }
            for c in 0..4 {
                let g = unit.texgen[c];
                let plane = if g.mode == 0x2401 { g.object } else { g.eye };
                put(base + 4 + c as u32, plane);
            }
        }
    }

    /// The viewport and scissor for the draw: inside the target, with gl_pos's mapping from
    /// GL's viewport to the one set (and the y flip).
    fn apply_view(&mut self) -> [f32; 4] {
        let (tw, th) = (self.w as i32, self.h as i32);
        let [vx, vy, vw, vh] = self.st.viewport;
        let (vw, vh) = (vw.max(1), vh.max(1));
        let cx = vx.clamp(0, tw);
        let cy = vy.clamp(0, th);
        let cw = (vx + vw).clamp(cx, tw) - cx;
        let ch = (vy + vh).clamp(cy, th) - cy;
        let (cwf, chf) = (cw.max(1) as f32, ch.max(1) as f32);
        let pf = [
            vw as f32 / cwf,
            -(vh as f32) / chf,
            (2.0 * (vx - cx) as f32 + vw as f32 - cwf) / cwf,
            (chf - vh as f32 - 2.0 * (vy - cy) as f32) / chf,
        ];
        let [n, f] = self.st.depth_range;
        let (n, f) = (n.clamp(0.0, 1.0), f.clamp(0.0, 1.0));
        let vp = [
            (cx as f32).to_bits(),
            (cy as f32).to_bits(),
            (cw.max(1) as f32).min((tw - cx) as f32).to_bits(),
            (ch.max(1) as f32).min((th - cy) as f32).to_bits(),
            n.min(f).to_bits(),
            f.max(n).to_bits(),
        ];
        if self.core.cur.viewport != Some(vp) {
            self.core.emit(Op::Viewport, &vp);
            self.core.cur.viewport = Some(vp);
        }
        let sc = if self.st.scissor_test {
            let [x, y, w, h] = self.st.scissor;
            let x0 = x.clamp(0, tw) as u32;
            let y0 = y.clamp(0, th) as u32;
            let x1 = (x + w).clamp(x0 as i32, tw) as u32;
            let y1 = (y + h).clamp(y0 as i32, th) as u32;
            [x0, y0, x1 - x0, y1 - y0]
        } else {
            [0, 0, self.w, self.h]
        };
        if self.core.cur.scissor != Some(sc) {
            self.core.emit(Op::Scissor, &sc);
            self.core.cur.scissor = Some(sc);
        }
        pf
    }

    pub(super) fn pipeline(&mut self, k: &PipeKey) -> H {
        if let Some(&p) = self.pipelines.get(k) {
            return p;
        }
        let mut bufs = String::new();
        for (stride, attrs) in &k.buffers {
            let mut a = String::new();
            for (loc, f, off) in attrs {
                if !a.is_empty() {
                    a.push(',');
                }
                let _ = write!(a, r#"[{loc},"{f}",{off}]"#);
            }
            if !bufs.is_empty() {
                bufs.push(',');
            }
            let _ = write!(bufs, r#"{{"stride":{stride},"attrs":[{a}]}}"#);
        }
        let topo = [
            "point-list",
            "line-list",
            "line-strip",
            "triangle-list",
            "triangle-strip",
        ][k.topology as usize];
        let strip = match k.strip {
            1 => r#","strip":"uint16""#,
            2 => r#","strip":"uint32""#,
            _ => "",
        };
        let cull = ["none", "front", "back"][k.cull as usize];
        let (write, compare) = k.depth.unwrap_or((false, 0x0207));
        let (front, back, rmask, wmask) = match k.stencil {
            Some(s) => {
                let face = |f: &[u32]| {
                    format!(
                        r#"["{}","{}","{}","{}"]"#,
                        gl_cmp(f[0]),
                        gl_stencil_op(f[1]),
                        gl_stencil_op(f[2]),
                        gl_stencil_op(f[3])
                    )
                };
                (face(&s[0..4]), face(&s[4..8]), s[8], s[9])
            }
            None => (
                r#"["always","keep","keep","keep"]"#.to_string(),
                r#"["always","keep","keep","keep"]"#.to_string(),
                0xff,
                0,
            ),
        };
        let depth = format!(
            r#"{{"format":"depth24plus-stencil8","write":{write},"compare":"{}","bias":{},"slope":{},"front":{front},"back":{back},"rmask":{rmask},"wmask":{wmask}}}"#,
            gl_cmp(compare),
            k.bias.0,
            f32::from_bits(k.bias.1)
        );
        let blend = match k.blend {
            Some(b) => {
                let f = |op: u32, x: u32| {
                    if matches!(op, 0x8007 | 0x8008) {
                        "one"
                    } else {
                        gl_blend_factor(x)
                    }
                };
                format!(
                    r#"["{}","{}","{}","{}","{}","{}"]"#,
                    gl_blend_op(b[0]),
                    f(b[0], b[1]),
                    f(b[0], b[2]),
                    gl_blend_op(b[3]),
                    f(b[3], b[4]),
                    f(b[3], b[5])
                )
            }
            None => "null".into(),
        };
        let json = format!(
            r#"{{"layout":{},"vs":{},"fs":{},"buffers":[{bufs}],"topology":"{topo}"{strip},"cull":"{cull}","depth":{depth},"targets":[{{"format":"rgba8unorm","blend":{blend},"mask":{}}}]}}"#,
            k.layout, k.vs, k.fs, k.mask
        );
        let p = self.core.rec.create(K::Pipeline, &json);
        self.pipelines.insert(k.clone(), p);
        p
    }
}
