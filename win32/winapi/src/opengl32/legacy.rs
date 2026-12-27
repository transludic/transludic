//! GL 1.1 state and commands of the GL 1.x front that GLES has no counterpart for, done on the
//! CPU or kept for queries: the accumulation and color index clear values and index mask
//! (4.2.3, 4.3.1), pixel transfer and pixel maps (3.6.3), the polygon stipple (3.5.2), user clip
//! planes (2.11), texture coordinate generation (2.10.4), evaluators (5.1), selection and
//! feedback (5.2, 5.3), the color index array and glInterleavedArrays (2.8), the line stipple
//! (3.4.2) and texture residency (3.8.8). Section numbers are the GL 1.1 specification's;
//! initial values are its chapter 6 state tables'. Where drawing ignores kept state the command
//! says so with faked!.
//!
//! Wine's opengl32 passes all of these to the host GL (dlls/opengl32/opengl32.spec, thunks), so
//! the behaviour checked against is the GL specification's and Mesa's (cited per function).
// provenance-file: clean (written from the GL 1.1 specification; Mesa (MIT) cited for behaviour, no code copied)

use super::front;
use super::list::{self, GL_INVALID_ENUM, GL_INVALID_OPERATION, GL_INVALID_VALUE};
use crate::Context;
use std::collections::HashMap;

const GL_STACK_OVERFLOW: u32 = list::GL_STACK_OVERFLOW;
const GL_STACK_UNDERFLOW: u32 = list::GL_STACK_UNDERFLOW;

// Evaluators (5.1, table 5.1).
const GL_MAP1_COLOR_4: u32 = 0x0d90;
const GL_MAP2_COLOR_4: u32 = 0x0db0;
const GL_AUTO_NORMAL: u32 = 0x0d80;
const GL_COEFF: u32 = 0x0a00;
const GL_ORDER: u32 = 0x0a01;
const GL_DOMAIN: u32 = 0x0a02;
/// Mesa's MAX_EVAL_ORDER (main/config.h).
pub const MAX_EVAL_ORDER: u32 = 30;
const GL_POINT: u32 = 0x1b00;
const GL_LINE: u32 = 0x1b01;
const GL_FILL: u32 = 0x1b02;
const GL_POINTS: u32 = 0;
const GL_LINE_STRIP: u32 = 3;
const GL_QUAD_STRIP: u32 = 8;

/// glEnable capabilities legacy.rs draws: GL_AUTO_NORMAL, GL_MAP1_*, GL_MAP2_*.
pub const EVAL_CAPS: [std::ops::RangeInclusive<u32>; 3] =
    [0x0d80..=0x0d80, 0x0d90..=0x0d98, 0x0db0..=0x0db8];

// Selection and feedback (5.2, 5.3).
const GL_RENDER: u32 = 0x1c00;
const GL_FEEDBACK: u32 = 0x1c01;
const GL_SELECT: u32 = 0x1c02;
/// Mesa's MAX_NAME_STACK_DEPTH (main/config.h).
pub const MAX_NAME_STACK_DEPTH: usize = 64;

// Pixel maps (3.6.3, table 3.3).
const GL_PIXEL_MAP_I_TO_I: u32 = 0x0c70;
const GL_PIXEL_MAP_S_TO_S: u32 = 0x0c71;
const GL_PIXEL_MAP_A_TO_A: u32 = 0x0c79;
/// Mesa's MAX_PIXEL_MAP_TABLE (main/config.h).
pub const MAX_PIXEL_MAP_TABLE: u32 = 256;

// Texture coordinate generation (2.10.4).
const GL_S: u32 = 0x2000;
const GL_Q: u32 = 0x2003;
const GL_EYE_LINEAR: u32 = 0x2400;
const GL_OBJECT_LINEAR: u32 = 0x2401;
const GL_SPHERE_MAP: u32 = 0x2402;
const GL_TEXTURE_GEN_MODE: u32 = 0x2500;
const GL_OBJECT_PLANE: u32 = 0x2501;
const GL_EYE_PLANE: u32 = 0x2502;

const GL_CLIP_PLANE0: u32 = 0x3000;
const MAX_CLIP_PLANES: u32 = 6;

/// Pixel transfer parameters (table 3.2): name and initial value.
const TRANSFER: [(u32, f32); 14] = [
    (0x0d10, 0.), // GL_MAP_COLOR
    (0x0d11, 0.), // GL_MAP_STENCIL
    (0x0d12, 0.), // GL_INDEX_SHIFT
    (0x0d13, 0.), // GL_INDEX_OFFSET
    (0x0d14, 1.), // GL_RED_SCALE
    (0x0d15, 0.), // GL_RED_BIAS
    (0x0d18, 1.), // GL_GREEN_SCALE
    (0x0d19, 0.), // GL_GREEN_BIAS
    (0x0d1a, 1.), // GL_BLUE_SCALE
    (0x0d1b, 0.), // GL_BLUE_BIAS
    (0x0d1c, 1.), // GL_ALPHA_SCALE
    (0x0d1d, 0.), // GL_ALPHA_BIAS
    (0x0d1e, 1.), // GL_DEPTH_SCALE
    (0x0d1f, 0.), // GL_DEPTH_BIAS
];

/// One evaluator map (5.1): the domain, the order(s) and the control points, `k` values each,
/// u-major (point (i, j) at (j * uorder + i) * k).
#[derive(Clone)]
struct Map {
    u: [f32; 2],
    v: [f32; 2],
    order: [u32; 2],
    points: Vec<f32>,
}

/// A texture coordinate's generation state (2.10.4, table 6.14).
#[derive(Clone, Copy)]
struct TexGen {
    mode: u32,
    object: [f64; 4],
    eye: [f64; 4],
}

/// One context's legacy state, with the GL 1.1 initial values.
#[derive(Clone)]
pub struct Legacy {
    accum_clear: [f32; 4],
    index_clear: f32,
    index_mask: u32,
    transfer: [f32; 14],
    /// glPixelZoom's x and y factors (table 6.17, PIXEL_MODE_BIT).
    zoom: [f32; 2],
    pixel_maps: [Vec<f32>; 10],
    stipple: [u8; 128],
    clip: [[f64; 4]; MAX_CLIP_PLANES as usize],
    texgen: [TexGen; 4],
    maps1: HashMap<u32, Map>,
    maps2: HashMap<u32, Map>,
    /// glMapGrid1: n, u1, u2. glMapGrid2: un, u1, u2, vn, v1, v2.
    grid1: (i32, f32, f32),
    grid2: (i32, f32, f32, i32, f32, f32),
    render_mode: u32,
    names: Vec<u32>,
    select_buffer: Option<(u32, i32)>,
    feedback_buffer: Option<(u32, i32, u32)>,
    /// glIndexPointer: type, stride, pointer.
    index_array: (u32, i32, u32),
    /// glLineStipple: factor, pattern.
    line_stipple: (i32, u16),
}

impl Legacy {
    /// Whether primitives reach the framebuffer: GL_SELECT and GL_FEEDBACK produce no
    /// fragments (GL 1.1 5.2, 5.3).
    /// glPixelZoom's factors.
    pub(super) fn zoom(&self) -> [f32; 2] {
        self.zoom
    }

    /// Eye-space user clip planes 0..5 as floats (for render.rs).
    pub(super) fn clip_planes(&self) -> [[f32; 4]; 6] {
        self.clip.map(|p| p.map(|x| x as f32))
    }

    pub(super) fn rasterizes(&self) -> bool {
        self.render_mode == GL_RENDER
    }

    /// glPopAttrib / wglCopyContext: the groups in `mask` from `s` (GL 1.1 6.1.12 and tables
    /// 6.5-6.23: line stipple in LINE_BIT, the stipple in POLYGON_STIPPLE_BIT, clip planes in
    /// TRANSFORM_BIT, texgen in TEXTURE_BIT, maps and grids in EVAL_BIT, pixel transfer and
    /// maps in PIXEL_MODE_BIT, the accumulation clear in ACCUM_BUFFER_BIT, the index clear
    /// and mask in COLOR_BUFFER_BIT).
    pub(super) fn restore_groups(&mut self, mask: u32, s: &Legacy) {
        const LINE: u32 = 0x4;
        const POLYGON_STIPPLE: u32 = 0x10;
        const PIXEL_MODE: u32 = 0x20;
        const ACCUM_BUFFER: u32 = 0x200;
        const TRANSFORM: u32 = 0x1000;
        const COLOR_BUFFER: u32 = 0x4000;
        const EVAL: u32 = 0x10000;
        const TEXTURE: u32 = 0x40000;
        let on = |b: u32| mask & b != 0;
        if on(LINE) {
            self.line_stipple = s.line_stipple;
        }
        if on(POLYGON_STIPPLE) {
            self.stipple = s.stipple;
        }
        if on(PIXEL_MODE) {
            self.transfer = s.transfer;
            self.zoom = s.zoom;
            self.pixel_maps = s.pixel_maps.clone();
        }
        if on(ACCUM_BUFFER) {
            self.accum_clear = s.accum_clear;
        }
        if on(TRANSFORM) {
            self.clip = s.clip;
        }
        if on(COLOR_BUFFER) {
            (self.index_clear, self.index_mask) = (s.index_clear, s.index_mask);
        }
        if on(EVAL) {
            self.maps1 = s.maps1.clone();
            self.maps2 = s.maps2.clone();
            (self.grid1, self.grid2) = (s.grid1, s.grid2);
        }
        if on(TEXTURE) {
            self.texgen = s.texgen;
        }
    }
}

impl Default for Legacy {
    fn default() -> Self {
        let plane =
            |i: usize| -> [f64; 4] { std::array::from_fn(|j| (i == j && i < 2) as u8 as f64) };
        Legacy {
            accum_clear: [0.; 4],
            index_clear: 0.,
            index_mask: !0,
            transfer: TRANSFER.map(|(_, v)| v),
            zoom: [1.; 2],
            // Each map has one entry, 0 (table 6.17).
            pixel_maps: std::array::from_fn(|_| vec![0.]),
            stipple: [0xff; 128],
            clip: [[0.; 4]; MAX_CLIP_PLANES as usize],
            // EYE_LINEAR; s's planes (1, 0, 0, 0), t's (0, 1, 0, 0), r's and q's zero.
            texgen: std::array::from_fn(|i| TexGen {
                mode: GL_EYE_LINEAR,
                object: plane(i),
                eye: plane(i),
            }),
            maps1: HashMap::new(),
            maps2: HashMap::new(),
            grid1: (1, 0., 1.),
            grid2: (1, 0., 1., 1, 0., 1.),
            render_mode: GL_RENDER,
            names: Vec::new(),
            select_buffer: None,
            feedback_buffer: None,
            index_array: (0x1406, 0, 0), // GL_FLOAT
            line_stipple: (1, 0xffff),
        }
    }
}

/// Whether the GL 1.x front isn't the one serving (the compatibility front, gl/, or the core
/// front, opengl32_core): these commands have no implementation there.
fn other_front(what: &'static str) -> bool {
    if crate::gl::active() || crate::opengl32_core::active() {
        crate::faked::faked!(
            "opengl32",
            "a GL 1.1 command the compatibility and core fronts don't implement: ignored (legacy.rs)"
        );
        log::debug!("opengl32: {what} ignored on this front");
        return true;
    }
    false
}

fn with<R: Default>(f: impl FnOnce(&mut Legacy) -> R) -> R {
    front::legacy(f)
}

/// The glGet values legacy.rs keeps (front::get asks here).
pub(super) fn legacy_query(pname: u32) -> Option<Vec<f64>> {
    let f = |v: &[f32]| v.iter().map(|&x| x as f64).collect::<Vec<f64>>();
    front::legacy(|l| {
        Some(match pname {
            0x0b80 => f(&l.accum_clear),                 // GL_ACCUM_CLEAR_VALUE
            0x0c20 => vec![l.index_clear as f64],        // GL_INDEX_CLEAR_VALUE
            0x0c21 => vec![l.index_mask as i32 as f64],  // GL_INDEX_WRITEMASK
            0x0b25 => vec![l.line_stipple.1 as f64],     // GL_LINE_STIPPLE_PATTERN
            0x0b26 => vec![l.line_stipple.0 as f64],     // GL_LINE_STIPPLE_REPEAT
            0x0c40 => vec![l.render_mode as f64],        // GL_RENDER_MODE
            0x0d70 => vec![l.names.len() as f64],        // GL_NAME_STACK_DEPTH
            0x0d37 => vec![MAX_NAME_STACK_DEPTH as f64], // GL_MAX_NAME_STACK_DEPTH
            0x0d30 => vec![MAX_EVAL_ORDER as f64],       // GL_MAX_EVAL_ORDER
            0x0d34 => vec![MAX_PIXEL_MAP_TABLE as f64],  // GL_MAX_PIXEL_MAP_TABLE
            0x0d32 => vec![MAX_CLIP_PLANES as f64],      // GL_MAX_CLIP_PLANES
            0x0dd0 => vec![l.grid1.1 as f64, l.grid1.2 as f64], // GL_MAP1_GRID_DOMAIN
            0x0dd1 => vec![l.grid1.0 as f64],            // GL_MAP1_GRID_SEGMENTS
            0x0dd2 => {
                let g = l.grid2; // GL_MAP2_GRID_DOMAIN
                vec![g.1 as f64, g.2 as f64, g.4 as f64, g.5 as f64]
            }
            0x0dd3 => vec![l.grid2.0 as f64, l.grid2.3 as f64], // GL_MAP2_GRID_SEGMENTS
            0x8085 => vec![l.index_array.0 as f64],             // GL_INDEX_ARRAY_TYPE
            0x8086 => vec![l.index_array.1 as f64],             // GL_INDEX_ARRAY_STRIDE
            // GL_PIXEL_MAP_I_TO_I_SIZE .. GL_PIXEL_MAP_A_TO_A_SIZE
            0x0d16 | 0x0d17 => {
                let [x, y] = l.zoom; // GL_ZOOM_X, GL_ZOOM_Y
                vec![if pname == 0x0d16 { x } else { y } as f64]
            }
            p @ 0x0cb0..=0x0cb9 => {
                vec![l.pixel_maps.get(p.wrapping_sub(0x0cb0) as usize)?.len() as f64]
            }
            p => {
                let i = TRANSFER.iter().position(|&(n, _)| n == p)?;
                vec![*l.transfer.get(i)? as f64]
            }
        })
    })
}

// ---- Accumulation and color index clear values, index mask (4.2.3, 4.3.1).

/// GL_ACCUM_CLEAR_VALUE, each component clamped to [-1, 1] (4.3.1; Mesa: main/accum.c
/// _mesa_ClearAccum). No pixel format has an accumulation buffer (pixelformat.rs: accum 0), so
/// there is nothing more to do.
#[win32_derive::dllexport(nolock)]
pub fn glClearAccum(_ctx: &mut Context, r: f32, g: f32, b: f32, a: f32) {
    if list::save(move |c| glClearAccum(c, r, g, b, a)) || !list::outside_begin_end() {
        return;
    }
    if other_front("glClearAccum") {
        return;
    }
    with(|l| l.accum_clear = [r, g, b, a].map(|x| x.clamp(-1., 1.)));
}

/// GL_INDEX_CLEAR_VALUE (4.3.1; Mesa: main/clear.c _mesa_ClearIndex). The pixel formats are
/// RGBA, so it never clears anything.
#[win32_derive::dllexport(nolock)]
pub fn glClearIndex(_ctx: &mut Context, c: f32) {
    if list::save(move |x| glClearIndex(x, c)) || !list::outside_begin_end() {
        return;
    }
    if other_front("glClearIndex") {
        return;
    }
    with(|l| l.index_clear = c);
}

/// GL_INDEX_WRITEMASK (4.2.3; Mesa: main/blend.c _mesa_IndexMask). RGBA formats only: no effect.
#[win32_derive::dllexport(nolock)]
pub fn glIndexMask(_ctx: &mut Context, mask: u32) {
    if list::save(move |c| glIndexMask(c, mask)) || !list::outside_begin_end() {
        return;
    }
    if other_front("glIndexMask") {
        return;
    }
    with(|l| l.index_mask = mask);
}

// ---- Pixel transfer and pixel maps (3.6.3).

/// glPixelTransfer (table 3.2): GL_MAP_COLOR and GL_MAP_STENCIL are booleans, the index shift
/// and offset integers; another name is GL_INVALID_ENUM (Mesa: main/pixel.c _mesa_PixelTransferf).
#[win32_derive::dllexport(nolock)]
pub fn glPixelTransferf(_ctx: &mut Context, pname: u32, param: f32) {
    if list::save(move |c| glPixelTransferf(c, pname, param)) || !list::outside_begin_end() {
        return;
    }
    if other_front("glPixelTransferf") {
        return;
    }
    let Some(i) = TRANSFER.iter().position(|&(n, _)| n == pname) else {
        return list::error(GL_INVALID_ENUM);
    };
    let v = match pname {
        0x0d10 | 0x0d11 => (param != 0.) as u8 as f32,
        0x0d12 | 0x0d13 => param.round(),
        _ => param,
    };
    with(|l| l.transfer.get_mut(i).map(|t| *t = v));
    if TRANSFER.get(i).is_some_and(|&(_, init)| v != init) {
        crate::faked::faked!(
            "opengl32",
            "glPixelTransfer: colour scale, bias and maps kept for glGet, not applied to pixel transfers (index shift/offset and the I_TO_RGBA maps apply only to colour-index textures; depth scale/bias and stencil shift/offset and the S_TO_S map apply only to depth/stencil glReadPixels)"
        );
    }
}

/// The pixel transfer glReadPixels of depth applies (GL 1.1 spec 4.3.2): d * GL_DEPTH_SCALE +
/// GL_DEPTH_BIAS, clamped to [0, 1]; None when they are 1 and 0, which changes nothing. Mesa:
/// main/pixeltransfer.c _mesa_scale_and_bias_depth.
pub fn depth_scale_bias() -> Option<(f32, f32)> {
    with(|l| {
        let get = |pname: u32| {
            TRANSFER
                .iter()
                .position(|&(n, _)| n == pname)
                .and_then(|i| l.transfer.get(i))
                .copied()
        };
        let (scale, bias) = (get(0x0d1e)?, get(0x0d1f)?);
        (scale != 1. || bias != 0.).then_some((scale, bias))
    })
}

/// Stencil indices read back (GL 1.1 spec 4.3.2) through the index arithmetic and, with
/// GL_MAP_STENCIL, GL_PIXEL_MAP_S_TO_S (the index ANDed with the map's size - 1), kept to
/// 8 bits as Mesa keeps them: main/pixeltransfer.c _mesa_apply_stencil_transfer_ops.
pub fn stencil_transfer(s: &mut [u8]) {
    with(|l| {
        let get = |pname: u32| {
            TRANSFER
                .iter()
                .position(|&(n, _)| n == pname)
                .and_then(|i| l.transfer.get(i))
                .copied()
                .unwrap_or(0.)
        };
        // Both integers (glPixelTransfer rounds them).
        let (map, shift, offset) = (get(0x0d11) != 0., get(0x0d12) as i32, get(0x0d13) as i32);
        let s_to_s = l
            .pixel_maps
            .get(GL_PIXEL_MAP_S_TO_S.wrapping_sub(GL_PIXEL_MAP_I_TO_I) as usize)
            .map_or(&[][..], |v| v.as_slice());
        for v in s.iter_mut() {
            let x = u32::from(*v);
            let x = match shift {
                n if n > 0 => x.checked_shl(n.unsigned_abs()).unwrap_or(0),
                n if n < 0 => x.checked_shr(n.unsigned_abs()).unwrap_or(0),
                _ => x,
            }
            .wrapping_add(offset as u32);
            let mut b = x as u8;
            if map {
                let mask = (s_to_s.len() as u32).wrapping_sub(1);
                b = s_to_s
                    .get((u32::from(b) & mask) as usize)
                    .copied()
                    .unwrap_or(0.) as u8;
            }
            *v = b;
        }
    })
}

/// glPixelZoom (GL 1.1 spec 3.6.4): the factors glDrawPixels and glCopyPixels scale their
/// rectangles by; any value, negative ones mirroring. Compiled into lists. Mesa: main/pixel.c
/// _mesa_PixelZoom.
#[win32_derive::dllexport(nolock)]
pub fn glPixelZoom(_ctx: &mut Context, xfactor: f32, yfactor: f32) {
    if list::save(move |c| glPixelZoom(c, xfactor, yfactor)) || !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::pixel_zoom(xfactor, yfactor);
        return;
    }
    if other_front("glPixelZoom") {
        return;
    }
    with(|l| l.zoom = [xfactor, yfactor]);
}

/// Mesa: main/pixel.c _mesa_PixelTransferi.
#[win32_derive::dllexport(nolock)]
pub fn glPixelTransferi(ctx: &mut Context, pname: u32, param: i32) {
    glPixelTransferf(ctx, pname, param as f32);
}

/// Store a pixel map (Mesa: main/pixel.c store_pixelmap): the size is at most
/// MAX_PIXEL_MAP_TABLE, and a power of two for the maps from indices (GL_INVALID_VALUE);
/// values of the maps to colors are clamped to [0, 1].
fn pixel_map(map: u32, values: Vec<f32>) {
    if !list::outside_begin_end() {
        return;
    }
    if !(GL_PIXEL_MAP_I_TO_I..=GL_PIXEL_MAP_A_TO_A).contains(&map) {
        return list::error(GL_INVALID_ENUM);
    }
    let n = values.len() as u32;
    if n < 1 || n > MAX_PIXEL_MAP_TABLE {
        return list::error(GL_INVALID_VALUE);
    }
    // GL_PIXEL_MAP_I_TO_* and S_TO_S: indexed by a color or stencil index.
    let from_index = map <= GL_PIXEL_MAP_S_TO_S || (0x0c72..=0x0c75).contains(&map);
    if from_index && !n.is_power_of_two() {
        return list::error(GL_INVALID_VALUE);
    }
    let to_index = map <= GL_PIXEL_MAP_S_TO_S;
    let v = if to_index {
        values
    } else {
        values.into_iter().map(|x| x.clamp(0., 1.)).collect()
    };
    with(|l| {
        l.pixel_maps
            .get_mut(map.wrapping_sub(GL_PIXEL_MAP_I_TO_I) as usize)
            .map(|m| *m = v)
    });
}

/// Colour indices as RGBA8 pixels (GL 1.1 spec 3.6.3): each index is shifted by
/// GL_INDEX_SHIFT bits (left if positive) and GL_INDEX_OFFSET added ("Arithmetic on Indices"),
/// then converted by the GL_PIXEL_MAP_I_TO_R, _G, _B and _A maps, the index ANDed with each
/// map's size - 1 ("Index Lookup", which an RGBA destination always does, GL_MAP_COLOR or not).
/// Mesa: main/pixeltransfer.c _mesa_shift_and_offset_ci and _mesa_map_ci_to_rgba.
pub fn index_rgba(indexes: &[u32]) -> Vec<u8> {
    with(|l| {
        let transfer = |pname: u32| {
            TRANSFER
                .iter()
                .position(|&(n, _)| n == pname)
                .and_then(|i| l.transfer.get(i))
                .copied()
                .unwrap_or(0.)
        };
        // Both are integers (glPixelTransfer rounds them).
        let (shift, offset) = (transfer(0x0d12) as i32, transfer(0x0d13) as i32);
        let maps: Vec<&[f32]> = (0x0c72..=0x0c75u32)
            .map(|m| {
                l.pixel_maps
                    .get(m.wrapping_sub(GL_PIXEL_MAP_I_TO_I) as usize)
                    .map_or(&[][..], |v| v.as_slice())
            })
            .collect();
        let mut out = Vec::with_capacity(indexes.len().saturating_mul(4));
        for &ci in indexes {
            let ci = match shift {
                s if s > 0 => ci.checked_shl(s.unsigned_abs()).unwrap_or(0),
                s if s < 0 => ci.checked_shr(s.unsigned_abs()).unwrap_or(0),
                _ => ci,
            }
            .wrapping_add(offset as u32);
            for m in &maps {
                let mask = (m.len() as u32).wrapping_sub(1);
                let c = m.get((ci & mask) as usize).copied().unwrap_or(0.);
                out.push((c.clamp(0., 1.) * 255.).round() as u8);
            }
        }
        out
    })
}

/// The pixel map's values read from the program, `size` entries of T as floats: unsigned
/// integers of the maps to colors are normalized (table 2.6), the index maps' taken as they are.
fn read_map(map: u32, size: i32, max: f64, read: impl Fn(u32) -> f64) -> Vec<f32> {
    let to_index = map == GL_PIXEL_MAP_I_TO_I || map == GL_PIXEL_MAP_S_TO_S;
    // Only a valid size is read (pixel_map_cmd refuses another).
    let n = if (1..=MAX_PIXEL_MAP_TABLE as i32).contains(&size) {
        size as u32
    } else {
        0
    };
    (0..n)
        .map(|i| {
            let x = read(i);
            if to_index || max == 0. {
                x as f32
            } else {
                (x / max) as f32
            }
        })
        .collect()
}

/// glPixelMapfv: the values are copied when the command is compiled into a list (5.4).
/// Mesa: main/pixel.c _mesa_PixelMapfv.
#[win32_derive::dllexport(nolock)]
pub fn glPixelMapfv(ctx: &mut Context, map: u32, size: i32, values: u32) {
    if crate::gl::active() || crate::opengl32_core::active() {
        if list::save(move |c| glPixelMapfv(c, map, size, values)) || !list::outside_begin_end() {
            return;
        }
        other_front("glPixelMapfv");
        return;
    }
    let v = read_map(map, size, 0., |i| {
        ctx.memory
            .read::<f32>(values.wrapping_add(i.wrapping_mul(4))) as f64
    });
    pixel_map_cmd(map, size, v);
}

/// Mesa: main/pixel.c _mesa_PixelMapuiv.
#[win32_derive::dllexport(nolock)]
pub fn glPixelMapuiv(ctx: &mut Context, map: u32, size: i32, values: u32) {
    if crate::gl::active() || crate::opengl32_core::active() {
        if list::save(move |c| glPixelMapuiv(c, map, size, values)) || !list::outside_begin_end() {
            return;
        }
        other_front("glPixelMapuiv");
        return;
    }
    let v = read_map(map, size, u32::MAX as f64, |i| {
        ctx.memory
            .read::<u32>(values.wrapping_add(i.wrapping_mul(4))) as f64
    });
    pixel_map_cmd(map, size, v);
}

/// Mesa: main/pixel.c _mesa_PixelMapusv.
#[win32_derive::dllexport(nolock)]
pub fn glPixelMapusv(ctx: &mut Context, map: u32, size: i32, values: u32) {
    if crate::gl::active() || crate::opengl32_core::active() {
        if list::save(move |c| glPixelMapusv(c, map, size, values)) || !list::outside_begin_end() {
            return;
        }
        other_front("glPixelMapusv");
        return;
    }
    let v = read_map(map, size, u16::MAX as f64, |i| {
        ctx.memory
            .read::<u16>(values.wrapping_add(i.wrapping_mul(2))) as f64
    });
    pixel_map_cmd(map, size, v);
}

fn pixel_map_cmd(map: u32, size: i32, v: Vec<f32>) {
    if size < 1 || size as u32 > MAX_PIXEL_MAP_TABLE {
        // GL_INVALID_VALUE (checked again when run, for a compiled one).
        if list::save(move |_| {
            if list::outside_begin_end() {
                list::error(GL_INVALID_VALUE)
            }
        }) {
            return;
        }
        if list::outside_begin_end() {
            list::error(GL_INVALID_VALUE);
        }
        return;
    }
    let vv = v.clone();
    if list::save(move |_| pixel_map(map, vv.clone())) {
        return;
    }
    pixel_map(map, v);
}

/// A pixel map's values for glGetPixelMap*, or None (GL_INVALID_ENUM recorded).
fn get_pixel_map(map: u32) -> Option<Vec<f32>> {
    if !list::outside_begin_end() {
        return None;
    }
    if !(GL_PIXEL_MAP_I_TO_I..=GL_PIXEL_MAP_A_TO_A).contains(&map) {
        list::error(GL_INVALID_ENUM);
        return None;
    }
    with(|l| {
        l.pixel_maps
            .get(map.wrapping_sub(GL_PIXEL_MAP_I_TO_I) as usize)
            .cloned()
    })
}

/// Mesa: main/pixel.c _mesa_GetnPixelMapfvARB.
#[win32_derive::dllexport(nolock)]
pub fn glGetPixelMapfv(ctx: &mut Context, map: u32, values: u32) {
    if !list::outside_begin_end() || other_front("glGetPixelMapfv") {
        return;
    }
    for (i, x) in get_pixel_map(map)
        .unwrap_or_default()
        .into_iter()
        .enumerate()
    {
        ctx.memory
            .write::<f32>(values.wrapping_add((i as u32).wrapping_mul(4)), x);
    }
}

/// Mesa: main/pixel.c _mesa_GetnPixelMapuivARB: index maps as integers, color maps
/// FLOAT_TO_UINT (main/macros.h).
#[win32_derive::dllexport(nolock)]
pub fn glGetPixelMapuiv(ctx: &mut Context, map: u32, values: u32) {
    if !list::outside_begin_end() || other_front("glGetPixelMapuiv") {
        return;
    }
    let to_index = map == GL_PIXEL_MAP_I_TO_I || map == GL_PIXEL_MAP_S_TO_S;
    for (i, x) in get_pixel_map(map)
        .unwrap_or_default()
        .into_iter()
        .enumerate()
    {
        let v = if to_index {
            x as u32
        } else {
            (x.clamp(0., 1.) as f64 * u32::MAX as f64) as u32
        };
        ctx.memory
            .write::<u32>(values.wrapping_add((i as u32).wrapping_mul(4)), v);
    }
}

/// Mesa: main/pixel.c _mesa_GetnPixelMapusvARB: index maps as integers, color maps
/// FLOAT_TO_USHORT (main/macros.h: rounded).
#[win32_derive::dllexport(nolock)]
pub fn glGetPixelMapusv(ctx: &mut Context, map: u32, values: u32) {
    if !list::outside_begin_end() || other_front("glGetPixelMapusv") {
        return;
    }
    let to_index = map == GL_PIXEL_MAP_I_TO_I || map == GL_PIXEL_MAP_S_TO_S;
    for (i, x) in get_pixel_map(map)
        .unwrap_or_default()
        .into_iter()
        .enumerate()
    {
        let v = if to_index {
            x as u32 as u16
        } else {
            (x.clamp(0., 1.) * 65535.).round() as u16
        };
        ctx.memory
            .write::<u16>(values.wrapping_add((i as u32).wrapping_mul(2)), v);
    }
}

// ---- The polygon stipple (3.5.2).

/// The stipple's 32 rows of 4 bytes at `p`, rows `align`-aligned (the 32x32 bitmap, unpacked
/// as glPixelStore says: 4-byte rows are aligned for 1, 2 and 4, padded to 8 for 8).
fn stipple_stride(align: u32) -> u32 {
    if align == 8 { 8 } else { 4 }
}

/// glPolygonStipple: the pattern is copied when compiled (5.4). Drawing ignores it (registered
/// with glEnable(GL_POLYGON_STIPPLE), front.rs UNDRAWN_CAPS).
/// Mesa: main/polygon.c _mesa_PolygonStipple.
#[win32_derive::dllexport(nolock)]
pub fn glPolygonStipple(ctx: &mut Context, mask: u32) {
    if crate::gl::active() || crate::opengl32_core::active() {
        if list::save(move |c| glPolygonStipple(c, mask)) || !list::outside_begin_end() {
            return;
        }
        other_front("glPolygonStipple");
        return;
    }
    let stride = stipple_stride(front::aligns().0);
    let mut pat = [0u8; 128];
    for (row, bytes) in pat.chunks_exact_mut(4).enumerate() {
        for (b, x) in bytes.iter_mut().enumerate() {
            let at = (row as u32).wrapping_mul(stride).wrapping_add(b as u32);
            *x = ctx.memory.read::<u8>(mask.wrapping_add(at));
        }
    }
    let set = move || {
        if list::outside_begin_end() {
            with(|l| l.stipple = pat);
        }
    };
    let s2 = set.clone();
    if list::save(move |_| s2()) {
        return;
    }
    set();
}

/// glGetPolygonStipple: the pattern, packed as glPixelStore's GL_PACK_ALIGNMENT says.
/// Mesa: main/polygon.c _mesa_GetPolygonStipple.
#[win32_derive::dllexport(nolock)]
pub fn glGetPolygonStipple(ctx: &mut Context, mask: u32) {
    if !list::outside_begin_end() || other_front("glGetPolygonStipple") {
        return;
    }
    let stride = stipple_stride(front::aligns().1);
    let pat = with(|l| l.stipple.to_vec());
    for (row, bytes) in pat.chunks_exact(4).enumerate() {
        for (col, &b) in bytes.iter().enumerate() {
            let at = (row as u32).wrapping_mul(stride).wrapping_add(col as u32);
            ctx.memory.write::<u8>(mask.wrapping_add(at), b);
        }
    }
}

// ---- Line stipple (3.4.2).

/// glLineStipple: the factor clamped to [1, 256] (Mesa: main/lines.c _mesa_LineStipple). Lines
/// draw solid: registered.
#[win32_derive::dllexport(nolock)]
pub fn glLineStipple(_ctx: &mut Context, factor: i32, pattern: u32) {
    if list::save(move |c| glLineStipple(c, factor, pattern)) || !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::faked::faked!("opengl32", "glLineStipple: lines drawn solid");
        return;
    }
    if other_front("glLineStipple") {
        return;
    }
    with(|l| l.line_stipple = (factor.clamp(1, 256), pattern as u16));
    // Known gap: no GL 1.x implementation yet (both front ends); registered, never silent.
    crate::faked::faked!("opengl32", "glLineStipple: lines drawn solid");
}

// ---- User clip planes (2.11).

/// The inverse of a column-major matrix (None when singular).
fn invert(m: [f64; 16]) -> Option<[f64; 16]> {
    let a = |r: usize, c: usize| {
        m.get(c.wrapping_mul(4).wrapping_add(r))
            .copied()
            .unwrap_or(0.)
    };
    // The i-th of 0..4 without `skip`.
    let pick = |skip: usize, i: usize| if i < skip { i } else { i.wrapping_add(1) };
    let mut inv = [0f64; 16];
    // The adjugate by cofactors, column-major: inv[c * 4 + r].
    for (c, col) in inv.chunks_exact_mut(4).enumerate() {
        for (r, x) in col.iter_mut().enumerate() {
            let d = |i: usize, j: usize| a(pick(c, i), pick(r, j));
            let minor = d(0, 0) * (d(1, 1) * d(2, 2) - d(1, 2) * d(2, 1))
                - d(0, 1) * (d(1, 0) * d(2, 2) - d(1, 2) * d(2, 0))
                + d(0, 2) * (d(1, 0) * d(2, 1) - d(1, 1) * d(2, 0));
            let sign = if (r ^ c) & 1 == 0 { 1. } else { -1. };
            *x = sign * minor;
        }
    }
    // inv holds the adjugate: det is row 0 of m times column 0 of it.
    let det: f64 = inv
        .iter()
        .take(4)
        .enumerate()
        .map(|(k, x)| a(0, k) * x)
        .sum();
    if det == 0. {
        return None;
    }
    Some(inv.map(|x| x / det))
}

/// A plane given in object coordinates, in eye coordinates: (p1 p2 p3 p4) M^-1 with M the
/// current modelview matrix (2.11, 2.10.4). A singular matrix leaves the plane as given.
fn to_eye(p: [f64; 4]) -> [f64; 4] {
    let m = front::modelview().map(|x| x as f64);
    let Some(inv) = invert(m) else {
        return p;
    };
    std::array::from_fn(|c| {
        p.iter()
            .zip(inv.iter().skip(c.wrapping_mul(4)))
            .map(|(x, y)| x * y)
            .sum()
    })
}

/// glClipPlane: the plane is stored in eye coordinates (2.11; Mesa: main/clip.c
/// _mesa_ClipPlane); a plane other than GL_CLIP_PLANE0..5 is GL_INVALID_ENUM. Compiled with
/// its values (5.4). Clipped in the fragment shader when enabled (render.rs, gl/ffp.rs).
#[win32_derive::dllexport(nolock)]
pub fn glClipPlane(ctx: &mut Context, plane: u32, equation: u32) {
    let eq: [f64; 4] = std::array::from_fn(|i| {
        ctx.memory
            .read::<f64>(equation.wrapping_add((i as u32).wrapping_mul(8)))
    });
    if list::save(move |_| clip_plane(plane, eq)) {
        return;
    }
    clip_plane(plane, eq);
}

fn clip_plane(plane: u32, eq: [f64; 4]) {
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::clip_plane(plane, eq);
        return;
    }
    if other_front("glClipPlane") {
        return;
    }
    let i = plane.wrapping_sub(GL_CLIP_PLANE0);
    if i >= MAX_CLIP_PLANES {
        return list::error(GL_INVALID_ENUM);
    }
    front::flush_pending();
    let e = to_eye(eq);
    with(|l| l.clip.get_mut(i as usize).map(|c| *c = e));
}

/// glGetClipPlane: the plane in eye coordinates (6.1.11; Mesa: main/clip.c _mesa_GetClipPlane).
#[win32_derive::dllexport(nolock)]
pub fn glGetClipPlane(ctx: &mut Context, plane: u32, equation: u32) {
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::get_clip_plane(ctx, plane, equation);
        return;
    }
    if other_front("glGetClipPlane") {
        return;
    }
    let i = plane.wrapping_sub(GL_CLIP_PLANE0);
    if i >= MAX_CLIP_PLANES {
        return list::error(GL_INVALID_ENUM);
    }
    let e = with(|l| l.clip.get(i as usize).copied()).unwrap_or_default();
    for (k, x) in e.iter().enumerate() {
        ctx.memory
            .write::<f64>(equation.wrapping_add((k as u32).wrapping_mul(8)), *x);
    }
}

// ---- Texture coordinate generation (2.10.4).

/// glTexGen: GL_TEXTURE_GEN_MODE (GL_SPHERE_MAP for s and t only), or a plane through the
/// vector forms; the eye plane is stored in eye coordinates. Mesa: main/texgen.c
/// _mesa_TexGenfv. Generation itself isn't done: registered.
fn tex_gen(coord: u32, pname: u32, v: [f64; 4], vector: bool) {
    if !list::outside_begin_end() {
        return;
    }
    if !(GL_S..=GL_Q).contains(&coord) {
        return list::error(GL_INVALID_ENUM);
    }
    let i = coord.wrapping_sub(GL_S) as usize;
    match pname {
        GL_TEXTURE_GEN_MODE => {
            let mode = v[0] as u32;
            let ok = match mode {
                GL_OBJECT_LINEAR | GL_EYE_LINEAR => true,
                GL_SPHERE_MAP => i < 2,
                _ => false,
            };
            if !ok || v[0] != mode as f64 {
                return list::error(GL_INVALID_ENUM);
            }
            with(|l| l.texgen.get_mut(i).map(|t| t.mode = mode));
        }
        GL_OBJECT_PLANE if vector => {
            with(|l| l.texgen.get_mut(i).map(|t| t.object = v));
        }
        GL_EYE_PLANE if vector => {
            let e = to_eye(v);
            with(|l| l.texgen.get_mut(i).map(|t| t.eye = e));
        }
        _ => return list::error(GL_INVALID_ENUM),
    }
    // Known gap on the GL 1.x front (front.rs): registered, never silent.
    crate::faked::faked!(
        "opengl32",
        "texture coordinate generation (glTexGen*) kept for glGetTexGen, not done on the GL 1.x front (GL 1.1 spec 2.10.4)"
    );
}

fn tex_gen_cmd(coord: u32, pname: u32, v: [f64; 4], vector: bool) {
    if list::save(move |_| tex_gen_cmd(coord, pname, v, vector)) {
        return;
    }
    if crate::gl::active() {
        if !list::outside_begin_end() {
            return;
        }
        crate::gl::exports::tex_gen_values(coord, pname, v.map(|x| x as f32));
        return;
    }
    if other_front("glTexGen") {
        return;
    }
    tex_gen(coord, pname, v, vector);
}

/// Mesa: main/texgen.c _mesa_TexGeni.
#[win32_derive::dllexport(nolock)]
pub fn glTexGeni(_ctx: &mut Context, coord: u32, pname: u32, param: i32) {
    tex_gen_cmd(coord, pname, [param as f64, 0., 0., 0.], false);
}

/// Mesa: main/texgen.c _mesa_TexGenf.
#[win32_derive::dllexport(nolock)]
pub fn glTexGenf(_ctx: &mut Context, coord: u32, pname: u32, param: f32) {
    tex_gen_cmd(coord, pname, [param as f64, 0., 0., 0.], false);
}

/// Mesa: main/texgen.c _mesa_TexGend.
#[win32_derive::dllexport(nolock)]
pub fn glTexGend(_ctx: &mut Context, coord: u32, pname: u32, param: f64) {
    tex_gen_cmd(coord, pname, [param, 0., 0., 0.], false);
}

/// The vector forms read four values for a plane, one for the mode.
fn gen_count(pname: u32) -> u32 {
    if pname == GL_TEXTURE_GEN_MODE { 1 } else { 4 }
}

/// Mesa: main/texgen.c _mesa_TexGenfv.
#[win32_derive::dllexport(nolock)]
pub fn glTexGenfv(ctx: &mut Context, coord: u32, pname: u32, params: u32) {
    let n = gen_count(pname);
    let v = std::array::from_fn(|i| {
        if (i as u32) < n {
            ctx.memory
                .read::<f32>(params.wrapping_add((i as u32).wrapping_mul(4))) as f64
        } else {
            0.
        }
    });
    tex_gen_cmd(coord, pname, v, true);
}

/// Mesa: main/texgen.c _mesa_TexGeniv.
#[win32_derive::dllexport(nolock)]
pub fn glTexGeniv(ctx: &mut Context, coord: u32, pname: u32, params: u32) {
    let n = gen_count(pname);
    let v = std::array::from_fn(|i| {
        if (i as u32) < n {
            ctx.memory
                .read::<i32>(params.wrapping_add((i as u32).wrapping_mul(4))) as f64
        } else {
            0.
        }
    });
    tex_gen_cmd(coord, pname, v, true);
}

/// Mesa: main/texgen.c _mesa_TexGendv.
#[win32_derive::dllexport(nolock)]
pub fn glTexGendv(ctx: &mut Context, coord: u32, pname: u32, params: u32) {
    let n = gen_count(pname);
    let v = std::array::from_fn(|i| {
        if (i as u32) < n {
            ctx.memory
                .read::<f64>(params.wrapping_add((i as u32).wrapping_mul(8)))
        } else {
            0.
        }
    });
    tex_gen_cmd(coord, pname, v, true);
}

/// glGetTexGen's values: the mode, or a plane (6.1.7; Mesa: main/texgen.c _mesa_GetTexGendv).
fn get_tex_gen(coord: u32, pname: u32) -> Option<Vec<f64>> {
    if !list::outside_begin_end() {
        return None;
    }
    if !(GL_S..=GL_Q).contains(&coord) {
        list::error(GL_INVALID_ENUM);
        return None;
    }
    let t = with(|l| l.texgen.get(coord.wrapping_sub(GL_S) as usize).copied())?;
    Some(match pname {
        GL_TEXTURE_GEN_MODE => vec![t.mode as f64],
        GL_OBJECT_PLANE => t.object.to_vec(),
        GL_EYE_PLANE => t.eye.to_vec(),
        _ => {
            list::error(GL_INVALID_ENUM);
            return None;
        }
    })
}

/// Mesa: main/texgen.c _mesa_GetTexGendv.
#[win32_derive::dllexport(nolock)]
pub fn glGetTexGendv(ctx: &mut Context, coord: u32, pname: u32, params: u32) {
    if !list::outside_begin_end() || other_front("glGetTexGendv") {
        return;
    }
    for (i, x) in get_tex_gen(coord, pname)
        .unwrap_or_default()
        .into_iter()
        .enumerate()
    {
        ctx.memory
            .write::<f64>(params.wrapping_add((i as u32).wrapping_mul(8)), x);
    }
}

/// Mesa: main/texgen.c _mesa_GetTexGenfv.
#[win32_derive::dllexport(nolock)]
pub fn glGetTexGenfv(ctx: &mut Context, coord: u32, pname: u32, params: u32) {
    if !list::outside_begin_end() || other_front("glGetTexGenfv") {
        return;
    }
    for (i, x) in get_tex_gen(coord, pname)
        .unwrap_or_default()
        .into_iter()
        .enumerate()
    {
        ctx.memory
            .write::<f32>(params.wrapping_add((i as u32).wrapping_mul(4)), x as f32);
    }
}

/// Planes round to the nearest integer (6.1.2; Mesa: IROUND).
#[win32_derive::dllexport(nolock)]
pub fn glGetTexGeniv(ctx: &mut Context, coord: u32, pname: u32, params: u32) {
    if !list::outside_begin_end() || other_front("glGetTexGeniv") {
        return;
    }
    for (i, x) in get_tex_gen(coord, pname)
        .unwrap_or_default()
        .into_iter()
        .enumerate()
    {
        ctx.memory.write::<i32>(
            params.wrapping_add((i as u32).wrapping_mul(4)),
            x.round() as i32,
        );
    }
}

// ---- Evaluators (5.1).

/// The number of values a map target has (table 5.1), or None for another target. Map1
/// targets are GL_MAP1_COLOR_4 + 0..8, map2 GL_MAP2_COLOR_4 + 0..8, in this order: color 4,
/// index 1, normal 3, texture coordinates 1..4, vertex 3, vertex 4.
fn map_k(base: u32, target: u32) -> Option<usize> {
    const K: [usize; 9] = [4, 1, 3, 1, 2, 3, 4, 3, 4];
    K.get(target.checked_sub(base)? as usize).copied()
}

/// The values a map gives before glMap sets it (table 6.24's initial coefficients).
fn map_default(i: usize) -> Vec<f32> {
    match i {
        0 => vec![1., 1., 1., 1.],
        1 => vec![1.],
        2 => vec![0., 0., 1.],
        3 => vec![0.],
        4 => vec![0., 0.],
        5 => vec![0., 0., 0.],
        6 => vec![0., 0., 0., 1.],
        7 => vec![0., 0., 0.],
        _ => vec![0., 0., 0., 1.],
    }
}

/// glMap1/glMap2's checks (5.1; Mesa: main/eval.c map1, map2): u1 == u2, a stride below k, an
/// order outside 1..=MAX_EVAL_ORDER are GL_INVALID_VALUE; another target GL_INVALID_ENUM.
fn map_cmd(two: bool, target: u32, map: Map) {
    if !list::outside_begin_end() {
        return;
    }
    let base = if two {
        GL_MAP2_COLOR_4
    } else {
        GL_MAP1_COLOR_4
    };
    if map_k(base, target).is_none() {
        return list::error(GL_INVALID_ENUM);
    }
    with(|l| {
        if two {
            l.maps2.insert(target, map);
        } else {
            l.maps1.insert(target, map);
        }
    });
}

/// Read a map's control points (`T` of `size` bytes each) into a Map, checking the arguments
/// first (an error is recorded, also when compiled, and None returned).
#[allow(clippy::too_many_arguments)]
fn read_map_points(
    ctx: &Context,
    two: bool,
    target: u32,
    u: [f64; 2],
    ustride: i32,
    uorder: i32,
    v: [f64; 2],
    vstride: i32,
    vorder: i32,
    points: u32,
    double: bool,
) -> Result<Map, u32> {
    let base = if two {
        GL_MAP2_COLOR_4
    } else {
        GL_MAP1_COLOR_4
    };
    let k = map_k(base, target).ok_or(GL_INVALID_ENUM)? as i32;
    let bad_order = |o: i32| o < 1 || o > MAX_EVAL_ORDER as i32;
    if u[0] == u[1] || ustride < k || bad_order(uorder) {
        return Err(GL_INVALID_VALUE);
    }
    if two && (v[0] == v[1] || vstride < k || bad_order(vorder)) {
        return Err(GL_INVALID_VALUE);
    }
    let (vo, size) = (if two { vorder } else { 1 }, if double { 8 } else { 4 });
    let mut pts = Vec::with_capacity(uorder.wrapping_mul(vo).wrapping_mul(k) as usize);
    for j in 0..vo {
        for i in 0..uorder {
            // (Guest strides: wrapping, as the guest's own pointer arithmetic would.)
            let at = i
                .wrapping_mul(ustride)
                .wrapping_add(j.wrapping_mul(vstride)) as u32;
            for c in 0..k as u32 {
                let a = points.wrapping_add(at.wrapping_add(c).wrapping_mul(size));
                pts.push(if double {
                    ctx.memory.read::<f64>(a) as f32
                } else {
                    ctx.memory.read::<f32>(a)
                });
            }
        }
    }
    Ok(Map {
        u: [u[0] as f32, u[1] as f32],
        v: [v[0] as f32, v[1] as f32],
        order: [uorder as u32, vo as u32],
        points: pts,
    })
}

/// Compile or run a glMap: control points are copied when compiled (5.4).
fn map_dispatch(two: bool, target: u32, m: Result<Map, u32>) {
    let run = move || match &m {
        Ok(map) => map_cmd(two, target, map.clone()),
        Err(e) => {
            if list::outside_begin_end() {
                list::error(*e)
            }
        }
    };
    let r2 = run.clone();
    if list::save(move |_| r2()) {
        return;
    }
    run();
}

/// Mesa: main/eval.c _mesa_Map1f.
#[win32_derive::dllexport(nolock)]
pub fn glMap1f(
    ctx: &mut Context,
    target: u32,
    u1: f32,
    u2: f32,
    stride: i32,
    order: i32,
    points: u32,
) {
    if other_front("glMap1f") {
        return;
    }
    let u = [u1 as f64, u2 as f64];
    let m = read_map_points(
        ctx,
        false,
        target,
        u,
        stride,
        order,
        [0., 1.],
        0,
        1,
        points,
        false,
    );
    map_dispatch(false, target, m);
}

/// Mesa: main/eval.c _mesa_Map1d.
#[win32_derive::dllexport(nolock)]
pub fn glMap1d(
    ctx: &mut Context,
    target: u32,
    u1: f64,
    u2: f64,
    stride: i32,
    order: i32,
    points: u32,
) {
    if other_front("glMap1d") {
        return;
    }
    let m = read_map_points(
        ctx,
        false,
        target,
        [u1, u2],
        stride,
        order,
        [0., 1.],
        0,
        1,
        points,
        true,
    );
    map_dispatch(false, target, m);
}

/// Mesa: main/eval.c _mesa_Map2f.
#[win32_derive::dllexport(nolock)]
pub fn glMap2f(
    ctx: &mut Context,
    target: u32,
    u1: f32,
    u2: f32,
    ustride: i32,
    uorder: i32,
    v1: f32,
    v2: f32,
    vstride: i32,
    vorder: i32,
    points: u32,
) {
    if other_front("glMap2f") {
        return;
    }
    let (u, v) = ([u1 as f64, u2 as f64], [v1 as f64, v2 as f64]);
    let m = read_map_points(
        ctx, true, target, u, ustride, uorder, v, vstride, vorder, points, false,
    );
    map_dispatch(true, target, m);
}

/// Mesa: main/eval.c _mesa_Map2d.
#[win32_derive::dllexport(nolock)]
pub fn glMap2d(
    ctx: &mut Context,
    target: u32,
    u1: f64,
    u2: f64,
    ustride: i32,
    uorder: i32,
    v1: f64,
    v2: f64,
    vstride: i32,
    vorder: i32,
    points: u32,
) {
    if other_front("glMap2d") {
        return;
    }
    let m = read_map_points(
        ctx,
        true,
        target,
        [u1, u2],
        ustride,
        uorder,
        [v1, v2],
        vstride,
        vorder,
        points,
        true,
    );
    map_dispatch(true, target, m);
}

/// glGetMap's values (6.1.8; Mesa: main/eval.c _mesa_GetnMapdvARB): GL_COEFF the control
/// points, GL_ORDER the order(s), GL_DOMAIN the domain; a map not set yet answers its initial
/// state (order 1, domain [0, 1], the default value as its one control point).
fn get_map(target: u32, query: u32) -> Option<Vec<f64>> {
    if !list::outside_begin_end() {
        return None;
    }
    let (two, i) = if let Some(i) = target.checked_sub(GL_MAP1_COLOR_4).filter(|&i| i < 9) {
        (false, i as usize)
    } else if let Some(i) = target.checked_sub(GL_MAP2_COLOR_4).filter(|&i| i < 9) {
        (true, i as usize)
    } else {
        list::error(GL_INVALID_ENUM);
        return None;
    };
    let m = with(|l| {
        Some(if two {
            l.maps2.get(&target).cloned()
        } else {
            l.maps1.get(&target).cloned()
        })
    })?;
    let m = m.unwrap_or_else(|| Map {
        u: [0., 1.],
        v: [0., 1.],
        order: [1, 1],
        points: map_default(i),
    });
    let f = |v: &[f32]| v.iter().map(|&x| x as f64).collect::<Vec<f64>>();
    Some(match query {
        GL_COEFF => f(&m.points),
        GL_ORDER if two => vec![m.order[0] as f64, m.order[1] as f64],
        GL_ORDER => vec![m.order[0] as f64],
        GL_DOMAIN if two => f(&[m.u[0], m.u[1], m.v[0], m.v[1]]),
        GL_DOMAIN => f(&m.u),
        _ => {
            list::error(GL_INVALID_ENUM);
            return None;
        }
    })
}

/// Mesa: main/eval.c _mesa_GetMapdv.
#[win32_derive::dllexport(nolock)]
pub fn glGetMapdv(ctx: &mut Context, target: u32, query: u32, v: u32) {
    if other_front("glGetMapdv") {
        return;
    }
    for (i, x) in get_map(target, query)
        .unwrap_or_default()
        .into_iter()
        .enumerate()
    {
        ctx.memory
            .write::<f64>(v.wrapping_add((i as u32).wrapping_mul(8)), x);
    }
}

/// Mesa: main/eval.c _mesa_GetMapfv.
#[win32_derive::dllexport(nolock)]
pub fn glGetMapfv(ctx: &mut Context, target: u32, query: u32, v: u32) {
    if other_front("glGetMapfv") {
        return;
    }
    for (i, x) in get_map(target, query)
        .unwrap_or_default()
        .into_iter()
        .enumerate()
    {
        ctx.memory
            .write::<f32>(v.wrapping_add((i as u32).wrapping_mul(4)), x as f32);
    }
}

/// Coefficients and domains round to the nearest integer (Mesa: main/eval.c
/// _mesa_GetnMapivARB, lroundf).
#[win32_derive::dllexport(nolock)]
pub fn glGetMapiv(ctx: &mut Context, target: u32, query: u32, v: u32) {
    if other_front("glGetMapiv") {
        return;
    }
    for (i, x) in get_map(target, query)
        .unwrap_or_default()
        .into_iter()
        .enumerate()
    {
        ctx.memory
            .write::<i32>(v.wrapping_add((i as u32).wrapping_mul(4)), x.round() as i32);
    }
}

/// glMapGrid1: n < 1 is GL_INVALID_VALUE (5.1; Mesa: main/eval.c _mesa_MapGrid1f).
fn map_grid1(n: i32, u1: f32, u2: f32) {
    if !list::outside_begin_end() {
        return;
    }
    if n < 1 {
        return list::error(GL_INVALID_VALUE);
    }
    with(|l| l.grid1 = (n, u1, u2));
}

fn map_grid2(un: i32, u1: f32, u2: f32, vn: i32, v1: f32, v2: f32) {
    if !list::outside_begin_end() {
        return;
    }
    if un < 1 || vn < 1 {
        return list::error(GL_INVALID_VALUE);
    }
    with(|l| l.grid2 = (un, u1, u2, vn, v1, v2));
}

/// Mesa: main/eval.c _mesa_MapGrid1f.
#[win32_derive::dllexport(nolock)]
pub fn glMapGrid1f(_ctx: &mut Context, n: i32, u1: f32, u2: f32) {
    if other_front("glMapGrid1f") || list::save(move |_| map_grid1(n, u1, u2)) {
        return;
    }
    map_grid1(n, u1, u2);
}

/// Mesa: main/eval.c _mesa_MapGrid1d.
#[win32_derive::dllexport(nolock)]
pub fn glMapGrid1d(_ctx: &mut Context, n: i32, u1: f64, u2: f64) {
    glMapGrid1f(_ctx, n, u1 as f32, u2 as f32);
}

/// Mesa: main/eval.c _mesa_MapGrid2f.
#[win32_derive::dllexport(nolock)]
pub fn glMapGrid2f(_ctx: &mut Context, un: i32, u1: f32, u2: f32, vn: i32, v1: f32, v2: f32) {
    if other_front("glMapGrid2f") || list::save(move |_| map_grid2(un, u1, u2, vn, v1, v2)) {
        return;
    }
    map_grid2(un, u1, u2, vn, v1, v2);
}

/// Mesa: main/eval.c _mesa_MapGrid2d.
#[win32_derive::dllexport(nolock)]
pub fn glMapGrid2d(_ctx: &mut Context, un: i32, u1: f64, u2: f64, vn: i32, v1: f64, v2: f64) {
    glMapGrid2f(_ctx, un, u1 as f32, u2 as f32, vn, v1 as f32, v2 as f32);
}

/// The Bernstein polynomials of degree n at t (5.1), and their derivatives in t.
fn bernstein(n: usize, t: f64) -> (Vec<f64>, Vec<f64>) {
    let binom = |n: usize, i: usize| -> f64 {
        (0..i).fold(1., |a, k| {
            a * n.saturating_sub(k) as f64 / k.saturating_add(1) as f64
        })
    };
    let b = |n: usize, i: isize| -> f64 {
        if i < 0 || i as usize > n {
            return 0.;
        }
        let i = i as usize;
        binom(n, i) * t.powi(i as i32) * (1. - t).powi(n.saturating_sub(i) as i32)
    };
    let val = (0..=n).map(|i| b(n, i as isize)).collect();
    let der = (0..=n)
        .map(|i| {
            let (m, i) = (n.saturating_sub(1), i as isize);
            if n == 0 {
                0.
            } else {
                n as f64 * (b(m, i.wrapping_sub(1)) - b(m, i))
            }
        })
        .collect();
    (val, der)
}

/// Evaluate a map at (u, v): the value and its partial derivatives in u and v.
fn eval_map(m: &Map, k: usize, u: f32, v: f32) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
    let su = (m.u[1] - m.u[0]) as f64;
    let sv = (m.v[1] - m.v[0]) as f64;
    let tu = (u - m.u[0]) as f64 / su;
    let tv = (v - m.v[0]) as f64 / sv;
    let (bu, du) = bernstein((m.order[0] as usize).saturating_sub(1), tu);
    let (bv, dv) = bernstein((m.order[1] as usize).saturating_sub(1), tv);
    let (mut val, mut pu, mut pv) = (vec![0.; k], vec![0.; k], vec![0.; k]);
    // bu, du have order[0] entries, bv, dv order[1]; control point (i, j) starts at
    // (j * order[0] + i) * k.
    for (j, (&bvj, &dvj)) in bv.iter().zip(&dv).enumerate() {
        for (i, (&bui, &dui)) in bu.iter().zip(&du).enumerate() {
            let at = j
                .wrapping_mul(m.order[0] as usize)
                .wrapping_add(i)
                .wrapping_mul(k);
            let sums = val.iter_mut().zip(pu.iter_mut()).zip(pv.iter_mut());
            for (c, ((val, pu), pv)) in sums.enumerate() {
                let p = m.points.get(at.wrapping_add(c)).copied().unwrap_or(0.) as f64;
                *val += bui * bvj * p;
                *pu += dui / su * bvj * p;
                *pv += bui * dvj / sv * p;
            }
        }
    }
    (val, pu, pv)
}

/// glEvalCoord (5.1): each enabled map's value at (u, v) for this vertex; a vertex only when a
/// vertex map is enabled (GL_MAP*_VERTEX_4 before _3), texture coordinates from the highest
/// enabled dimension, and with GL_AUTO_NORMAL a map2 vertex's normal from its derivatives
/// (Mesa: vbo/vbo_exec_eval.c vbo_exec_do_EvalCoord2f). Allowed between glBegin and glEnd.
fn eval_coord(two: bool, u: f32, v: f32) {
    let base = if two {
        GL_MAP2_COLOR_4
    } else {
        GL_MAP1_COLOR_4
    };
    let maps = with(|l| {
        Some(if two {
            l.maps2.clone()
        } else {
            l.maps1.clone()
        })
    })
    .unwrap_or_default();
    let get = |i: u32| -> Option<(Vec<f64>, Vec<f64>, Vec<f64>)> {
        let t = base.wrapping_add(i);
        if !front::is_enabled(t) {
            return None;
        }
        let k = map_k(base, t)?;
        Some(match maps.get(&t) {
            Some(m) => eval_map(m, k, u, if two { v } else { 0. }),
            None => (
                map_default(i as usize).iter().map(|&x| x as f64).collect(),
                vec![0.; k],
                vec![0.; k],
            ),
        })
    };
    let v4 = |x: &[f64], fill: [f32; 4]| -> [f32; 4] {
        let mut out = fill;
        out.iter_mut().zip(x).for_each(|(o, &y)| *o = y as f32);
        out
    };
    let vertex = get(8)
        .map(|(p, du, dv)| (v4(&p, [0., 0., 0., 1.]), du, dv, 4))
        .or_else(|| get(7).map(|(p, du, dv)| (v4(&p, [0., 0., 0., 1.]), du, dv, 3)));
    let Some((pos, du, dv, n)) = vertex else {
        return;
    };
    let color = get(0).map(|(c, _, _)| v4(&c, [0., 0., 0., 1.]));
    let index = get(1).and_then(|(x, _, _)| x.first().map(|&y| y as f32));
    let tc = (3..=6)
        .rev()
        .find_map(|i| get(i))
        .map(|(t, _, _)| v4(&t, [0., 0., 0., 1.]));
    let mut normal = get(2)
        .and_then(|(x, _, _)| Some([*x.first()? as f32, *x.get(1)? as f32, *x.get(2)? as f32]));
    if two && front::is_enabled(GL_AUTO_NORMAL) {
        // m = dp/du x dp/dv; for a 4-component vertex, of the projected point (up to w^2).
        let p: [f64; 4] = pos.map(|x| x as f64);
        let at = |x: &[f64], c: usize| x.get(c).copied().unwrap_or(0.);
        let d = |x: &[f64], c: usize| {
            if n == 4 {
                at(x, c) * p[3] - at(x, 3) * at(&p, c)
            } else {
                at(x, c)
            }
        };
        let (a, b) = (
            [d(&du, 0), d(&du, 1), d(&du, 2)],
            [d(&dv, 0), d(&dv, 1), d(&dv, 2)],
        );
        let m = [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ];
        let len = (m[0] * m[0] + m[1] * m[1] + m[2] * m[2]).sqrt();
        if len > 0. {
            normal = Some(m.map(|x| (x / len) as f32));
        }
    }
    front::eval_vertex(pos, color, tc, normal, index);
}

fn eval_coord_cmd(two: bool, u: f32, v: f32) {
    if list::save(move |_| eval_coord(two, u, v)) {
        return;
    }
    eval_coord(two, u, v);
}

/// Mesa: vbo/vbo_exec_api.c _mesa_EvalCoord1f.
#[win32_derive::dllexport(nolock)]
pub fn glEvalCoord1f(_ctx: &mut Context, u: f32) {
    if !other_front("glEvalCoord1f") {
        eval_coord_cmd(false, u, 0.);
    }
}

/// Mesa: vbo/vbo_attrib_tmp.h TAG(EvalCoord1d).
#[win32_derive::dllexport(nolock)]
pub fn glEvalCoord1d(_ctx: &mut Context, u: f64) {
    if !other_front("glEvalCoord1d") {
        eval_coord_cmd(false, u as f32, 0.);
    }
}

/// Mesa: vbo/vbo_exec_api.c _mesa_EvalCoord1fv.
#[win32_derive::dllexport(nolock)]
pub fn glEvalCoord1fv(ctx: &mut Context, u: u32) {
    if !other_front("glEvalCoord1fv") {
        eval_coord_cmd(false, ctx.memory.read::<f32>(u), 0.);
    }
}

/// Mesa: vbo/vbo_attrib_tmp.h TAG(EvalCoord1dv).
#[win32_derive::dllexport(nolock)]
pub fn glEvalCoord1dv(ctx: &mut Context, u: u32) {
    if !other_front("glEvalCoord1dv") {
        eval_coord_cmd(false, ctx.memory.read::<f64>(u) as f32, 0.);
    }
}

/// Mesa: vbo/vbo_exec_api.c _mesa_EvalCoord2f.
#[win32_derive::dllexport(nolock)]
pub fn glEvalCoord2f(_ctx: &mut Context, u: f32, v: f32) {
    if !other_front("glEvalCoord2f") {
        eval_coord_cmd(true, u, v);
    }
}

/// Mesa: vbo/vbo_attrib_tmp.h TAG(EvalCoord2d).
#[win32_derive::dllexport(nolock)]
pub fn glEvalCoord2d(_ctx: &mut Context, u: f64, v: f64) {
    if !other_front("glEvalCoord2d") {
        eval_coord_cmd(true, u as f32, v as f32);
    }
}

/// Mesa: vbo/vbo_exec_api.c _mesa_EvalCoord2fv.
#[win32_derive::dllexport(nolock)]
pub fn glEvalCoord2fv(ctx: &mut Context, uv: u32) {
    if !other_front("glEvalCoord2fv") {
        let (u, v) = (
            ctx.memory.read::<f32>(uv),
            ctx.memory.read::<f32>(uv.wrapping_add(4)),
        );
        eval_coord_cmd(true, u, v);
    }
}

/// Mesa: vbo/vbo_attrib_tmp.h TAG(EvalCoord2dv).
#[win32_derive::dllexport(nolock)]
pub fn glEvalCoord2dv(ctx: &mut Context, uv: u32) {
    if !other_front("glEvalCoord2dv") {
        let (u, v) = (
            ctx.memory.read::<f64>(uv),
            ctx.memory.read::<f64>(uv.wrapping_add(8)),
        );
        eval_coord_cmd(true, u as f32, v as f32);
    }
}

/// A grid point's domain value (5.1): i * (u2 - u1) / n + u1, exactly u2 at i = n.
fn grid(i: i32, n: i32, u1: f32, u2: f32) -> f32 {
    if i == n {
        u2
    } else {
        i as f32 * (u2 - u1) / n as f32 + u1
    }
}

fn eval_point1(i: i32) {
    let (n, u1, u2) = with(|l| Some(l.grid1)).unwrap_or((1, 0., 1.));
    eval_coord(false, grid(i, n, u1, u2), 0.);
}

fn eval_point2(i: i32, j: i32) {
    let (un, u1, u2, vn, v1, v2) = with(|l| Some(l.grid2)).unwrap_or((1, 0., 1., 1, 0., 1.));
    eval_coord(true, grid(i, un, u1, u2), grid(j, vn, v1, v2));
}

/// Mesa: vbo/vbo_exec_api.c _mesa_EvalPoint1.
#[win32_derive::dllexport(nolock)]
pub fn glEvalPoint1(_ctx: &mut Context, i: i32) {
    if other_front("glEvalPoint1") || list::save(move |_| eval_point1(i)) {
        return;
    }
    eval_point1(i);
}

/// Mesa: vbo/vbo_exec_api.c _mesa_EvalPoint2.
#[win32_derive::dllexport(nolock)]
pub fn glEvalPoint2(_ctx: &mut Context, i: i32, j: i32) {
    if other_front("glEvalPoint2") || list::save(move |_| eval_point2(i, j)) {
        return;
    }
    eval_point2(i, j);
}

/// glEvalMesh1 (5.1): GL_POINT or GL_LINE, as glBegin(GL_POINTS or GL_LINE_STRIP), glEvalPoint1
/// for i1..=i2, glEnd; another mode is GL_INVALID_ENUM (Mesa: main/draw.c _mesa_EvalMesh1).
fn eval_mesh1(mode: u32, i1: i32, i2: i32) {
    if !list::outside_begin_end() {
        return;
    }
    let prim = match mode {
        GL_POINT => GL_POINTS,
        GL_LINE => GL_LINE_STRIP,
        _ => return list::error(GL_INVALID_ENUM),
    };
    if front::eval_begin(prim) {
        for i in i1..=i2 {
            eval_point1(i);
        }
        front::eval_end();
    }
}

/// glEvalMesh2 (5.1): GL_FILL as quad strips along u for each row j1..j2, GL_LINE as line
/// strips along both directions, GL_POINT as points; another mode is GL_INVALID_ENUM (Mesa:
/// main/draw.c _mesa_EvalMesh2).
fn eval_mesh2(mode: u32, i1: i32, i2: i32, j1: i32, j2: i32) {
    if !list::outside_begin_end() {
        return;
    }
    match mode {
        GL_POINT => {
            if front::eval_begin(GL_POINTS) {
                for j in j1..=j2 {
                    for i in i1..=i2 {
                        eval_point2(i, j);
                    }
                }
                front::eval_end();
            }
        }
        GL_LINE => {
            for j in j1..=j2 {
                if front::eval_begin(GL_LINE_STRIP) {
                    (i1..=i2).for_each(|i| eval_point2(i, j));
                    front::eval_end();
                }
            }
            for i in i1..=i2 {
                if front::eval_begin(GL_LINE_STRIP) {
                    (j1..=j2).for_each(|j| eval_point2(i, j));
                    front::eval_end();
                }
            }
        }
        GL_FILL => {
            for j in j1..j2 {
                if front::eval_begin(GL_QUAD_STRIP) {
                    for i in i1..=i2 {
                        eval_point2(i, j);
                        eval_point2(i, j.wrapping_add(1));
                    }
                    front::eval_end();
                }
            }
        }
        _ => list::error(GL_INVALID_ENUM),
    }
}

/// Mesa: main/draw.c _mesa_EvalMesh1.
#[win32_derive::dllexport(nolock)]
pub fn glEvalMesh1(_ctx: &mut Context, mode: u32, i1: i32, i2: i32) {
    if other_front("glEvalMesh1") || list::save(move |_| eval_mesh1(mode, i1, i2)) {
        return;
    }
    eval_mesh1(mode, i1, i2);
}

/// Mesa: main/draw.c _mesa_EvalMesh2.
#[win32_derive::dllexport(nolock)]
pub fn glEvalMesh2(_ctx: &mut Context, mode: u32, i1: i32, i2: i32, j1: i32, j2: i32) {
    if other_front("glEvalMesh2") || list::save(move |_| eval_mesh2(mode, i1, i2, j1, j2)) {
        return;
    }
    eval_mesh2(mode, i1, i2, j1, j2);
}

// ---- Selection and feedback (5.2, 5.3).

/// glRenderMode (5.2): the value for the mode left (0 from GL_RENDER; from GL_SELECT the hit
/// records written, from GL_FEEDBACK the values written: none here, registered), then the new
/// mode. GL_SELECT without glSelectBuffer, GL_FEEDBACK without glFeedbackBuffer, and any call
/// between glBegin and glEnd are GL_INVALID_OPERATION; another mode GL_INVALID_ENUM. Leaving
/// GL_SELECT empties the name stack (Mesa: main/feedback.c _mesa_RenderMode). Not compiled.
#[win32_derive::dllexport(nolock)]
pub fn glRenderMode(_ctx: &mut Context, mode: u32) -> u32 {
    if !list::outside_begin_end() || other_front("glRenderMode") {
        return 0;
    }
    let ok = with(|l| {
        Some(match mode {
            GL_RENDER => Ok(()),
            GL_SELECT if l.select_buffer.is_none() => Err(GL_INVALID_OPERATION),
            GL_FEEDBACK if l.feedback_buffer.is_none() => Err(GL_INVALID_OPERATION),
            GL_SELECT | GL_FEEDBACK => Ok(()),
            _ => Err(GL_INVALID_ENUM),
        })
    });
    match ok {
        Some(Ok(())) => {}
        Some(Err(e)) => {
            list::error(e);
            return 0;
        }
        None => return 0,
    }
    // What was batched in the old mode is drawn (or dropped) under it.
    front::flush_batch();
    with(|l| {
        if l.render_mode == GL_SELECT {
            l.names.clear();
        }
        l.render_mode = mode;
    });
    if mode != GL_RENDER {
        crate::faked::faked!(
            "opengl32",
            "glRenderMode(GL_SELECT/GL_FEEDBACK): no hit or feedback records (glRenderMode answers 0); primitives and clears are dropped (GL 1.1 spec 5.2, 5.3)"
        );
    }
    0
}

/// glSelectBuffer (5.2): a negative size is GL_INVALID_VALUE, a call in GL_SELECT mode
/// GL_INVALID_OPERATION (Mesa: main/feedback.c _mesa_SelectBuffer). Not compiled.
#[win32_derive::dllexport(nolock)]
pub fn glSelectBuffer(_ctx: &mut Context, size: i32, buffer: u32) {
    if !list::outside_begin_end() || other_front("glSelectBuffer") {
        return;
    }
    if size < 0 {
        return list::error(GL_INVALID_VALUE);
    }
    let e = with(|l| {
        if l.render_mode == GL_SELECT {
            return Some(GL_INVALID_OPERATION);
        }
        l.select_buffer = Some((buffer, size));
        None
    });
    if let Some(e) = e {
        list::error(e);
    }
}

/// glFeedbackBuffer (5.3): a negative size is GL_INVALID_VALUE, a type other than GL_2D ..
/// GL_4D_COLOR_TEXTURE GL_INVALID_ENUM, a call in GL_FEEDBACK mode GL_INVALID_OPERATION (Mesa:
/// main/feedback.c _mesa_FeedbackBuffer). Not compiled.
#[win32_derive::dllexport(nolock)]
pub fn glFeedbackBuffer(_ctx: &mut Context, size: i32, ty: u32, buffer: u32) {
    if !list::outside_begin_end() || other_front("glFeedbackBuffer") {
        return;
    }
    let e = with(|l| {
        Some(if l.render_mode == GL_FEEDBACK {
            GL_INVALID_OPERATION
        } else if size < 0 {
            GL_INVALID_VALUE
        } else if !(0x0600..=0x0604).contains(&ty) {
            GL_INVALID_ENUM
        } else {
            l.feedback_buffer = Some((buffer, size, ty));
            return None;
        })
    });
    if let Some(e) = e {
        list::error(e);
    }
}

/// The name stack (5.2): ignored outside GL_SELECT mode (Mesa: main/feedback.c _mesa_InitNames,
/// _mesa_LoadName, _mesa_PushName, _mesa_PopName); a push onto a full stack is
/// GL_STACK_OVERFLOW, a pop of an empty one GL_STACK_UNDERFLOW, a load into an empty one
/// GL_INVALID_OPERATION. Compiled into lists.
fn names(op: u8, name: u32) {
    if !list::outside_begin_end() {
        return;
    }
    let e = with(|l| {
        if l.render_mode != GL_SELECT {
            return None;
        }
        match op {
            0 => l.names.clear(),
            1 => match l.names.last_mut() {
                Some(top) => *top = name,
                None => return Some(GL_INVALID_OPERATION),
            },
            2 if l.names.len() >= MAX_NAME_STACK_DEPTH => return Some(GL_STACK_OVERFLOW),
            2 => l.names.push(name),
            _ => {
                if l.names.pop().is_none() {
                    return Some(GL_STACK_UNDERFLOW);
                }
            }
        }
        None
    });
    if let Some(e) = e {
        list::error(e);
    }
}

fn names_cmd(op: u8, name: u32) {
    if list::save(move |_| names(op, name)) {
        return;
    }
    names(op, name);
}

/// Mesa: main/feedback.c _mesa_InitNames.
#[win32_derive::dllexport(nolock)]
pub fn glInitNames(_ctx: &mut Context) {
    if !other_front("glInitNames") {
        names_cmd(0, 0);
    }
}

/// Mesa: main/feedback.c _mesa_LoadName.
#[win32_derive::dllexport(nolock)]
pub fn glLoadName(_ctx: &mut Context, name: u32) {
    if !other_front("glLoadName") {
        names_cmd(1, name);
    }
}

/// Mesa: main/feedback.c _mesa_PushName.
#[win32_derive::dllexport(nolock)]
pub fn glPushName(_ctx: &mut Context, name: u32) {
    if !other_front("glPushName") {
        names_cmd(2, name);
    }
}

/// Mesa: main/feedback.c _mesa_PopName.
#[win32_derive::dllexport(nolock)]
pub fn glPopName(_ctx: &mut Context) {
    if !other_front("glPopName") {
        names_cmd(3, 0);
    }
}

/// glPassThrough (5.3): a marker in feedback mode, ignored in the others (Mesa: main/feedback.c
/// _mesa_PassThrough). Compiled into lists.
fn pass_through(token: f32) {
    if !list::outside_begin_end() {
        return;
    }
    if with(|l| l.render_mode == GL_FEEDBACK) {
        crate::faked::faked!(
            "opengl32",
            "glPassThrough in GL_FEEDBACK mode: no feedback record written (GL 1.1 spec 5.3)"
        );
        log::debug!("opengl32: glPassThrough({token}) not recorded");
    }
}

/// Mesa: main/feedback.c _mesa_PassThrough.
#[win32_derive::dllexport(nolock)]
pub fn glPassThrough(_ctx: &mut Context, token: f32) {
    if other_front("glPassThrough") || list::save(move |_| pass_through(token)) {
        return;
    }
    pass_through(token);
}

// ---- Client arrays (2.8).

/// glIndexPointer: GL_UNSIGNED_BYTE, GL_SHORT, GL_INT, GL_FLOAT or GL_DOUBLE, else
/// GL_INVALID_ENUM; a negative stride GL_INVALID_VALUE (Mesa: main/varray.c _mesa_IndexPointer).
/// The pixel formats are RGBA, so the index array is never drawn from. Not compiled.
#[win32_derive::dllexport(nolock)]
pub fn glIndexPointer(_ctx: &mut Context, ty: u32, stride: i32, ptr: u32) {
    if !list::outside_begin_end() || other_front("glIndexPointer") {
        return;
    }
    if !matches!(ty, 0x1401 | 0x1402 | 0x1404 | 0x1406 | 0x140a) {
        return list::error(GL_INVALID_ENUM);
    }
    if stride < 0 {
        return list::error(GL_INVALID_VALUE);
    }
    with(|l| l.index_array = (ty, stride, ptr));
}

/// glInterleavedArrays (2.8, table 2.5): sets and enables the arrays a format has, disables the
/// others (the edge flag and index arrays too); a negative stride is GL_INVALID_VALUE, another
/// format GL_INVALID_ENUM (Mesa: main/varray.c _mesa_InterleavedArrays). Not compiled.
#[win32_derive::dllexport(nolock)]
pub fn glInterleavedArrays(ctx: &mut Context, format: u32, stride: i32, ptr: u32) {
    if !list::outside_begin_end() {
        return;
    }
    if stride < 0 {
        return list::error(GL_INVALID_VALUE);
    }
    // Table 2.5: (tex coord size, color size and type, normal, vertex size, color offset,
    // normal offset, vertex offset, stride), offsets in bytes; color type GL_FLOAT or
    // GL_UNSIGNED_BYTE (0x1401).
    let (t, c, cty, n, v, pc, pn, pv, s): (i32, i32, u32, bool, i32, u32, u32, u32, i32) =
        match format {
            0x2a20 => (0, 0, 0, false, 2, 0, 0, 0, 8),        // GL_V2F
            0x2a21 => (0, 0, 0, false, 3, 0, 0, 0, 12),       // GL_V3F
            0x2a22 => (0, 4, 0x1401, false, 2, 0, 0, 4, 12),  // GL_C4UB_V2F
            0x2a23 => (0, 4, 0x1401, false, 3, 0, 0, 4, 16),  // GL_C4UB_V3F
            0x2a24 => (0, 3, 0x1406, false, 3, 0, 0, 12, 24), // GL_C3F_V3F
            0x2a25 => (0, 0, 0, true, 3, 0, 0, 12, 24),       // GL_N3F_V3F
            0x2a26 => (0, 4, 0x1406, true, 3, 0, 16, 28, 40), // GL_C4F_N3F_V3F
            0x2a27 => (2, 0, 0, false, 3, 0, 0, 8, 20),       // GL_T2F_V3F
            0x2a28 => (4, 0, 0, false, 4, 0, 0, 16, 32),      // GL_T4F_V4F
            0x2a29 => (2, 4, 0x1401, false, 3, 8, 0, 12, 24), // GL_T2F_C4UB_V3F
            0x2a2a => (2, 3, 0x1406, false, 3, 8, 0, 20, 32), // GL_T2F_C3F_V3F
            0x2a2b => (2, 0, 0, true, 3, 0, 8, 20, 32),       // GL_T2F_N3F_V3F
            0x2a2c => (2, 4, 0x1406, true, 3, 8, 24, 36, 48), // GL_T2F_C4F_N3F_V3F
            0x2a2d => (4, 4, 0x1406, true, 4, 16, 32, 44, 60), // GL_T4F_C4F_N3F_V4F
            _ => return list::error(GL_INVALID_ENUM),
        };
    let s = if stride == 0 { s } else { stride };
    const GL_VERTEX_ARRAY: u32 = 0x8074;
    const GL_NORMAL_ARRAY: u32 = 0x8075;
    const GL_COLOR_ARRAY: u32 = 0x8076;
    const GL_INDEX_ARRAY: u32 = 0x8077;
    const GL_TEXTURE_COORD_ARRAY: u32 = 0x8078;
    const GL_EDGE_FLAG_ARRAY: u32 = 0x8079;
    let on = |ctx: &mut Context, a: u32, yes: bool| {
        if yes {
            front::glEnableClientState(ctx, a)
        } else {
            front::glDisableClientState(ctx, a)
        }
    };
    on(ctx, GL_EDGE_FLAG_ARRAY, false);
    on(ctx, GL_INDEX_ARRAY, false);
    on(ctx, GL_TEXTURE_COORD_ARRAY, t > 0);
    if t > 0 {
        front::glTexCoordPointer(ctx, t, 0x1406, s, ptr);
    }
    on(ctx, GL_COLOR_ARRAY, c > 0);
    if c > 0 {
        front::glColorPointer(ctx, c, cty, s, ptr.wrapping_add(pc));
    }
    on(ctx, GL_NORMAL_ARRAY, n);
    if n {
        super::glNormalPointer(ctx, 0x1406, s, ptr.wrapping_add(pn));
    }
    on(ctx, GL_VERTEX_ARRAY, true);
    front::glVertexPointer(ctx, v, 0x1406, s, ptr.wrapping_add(pv));
}

// ---- Texture residency (3.8.8).

/// glAreTexturesResident: every texture is resident, so GL_TRUE and `residences` untouched; a
/// negative n, or a name that is 0 or no texture, is GL_INVALID_VALUE and GL_FALSE (Mesa:
/// main/texobj.c _mesa_AreTexturesResident).
#[win32_derive::dllexport(nolock)]
pub fn glAreTexturesResident(ctx: &mut Context, n: i32, textures: u32, _residences: u32) -> u32 {
    if !list::outside_begin_end() {
        return 0;
    }
    if crate::gl::active() || crate::opengl32_core::active() {
        // The compat and core fronts: as before legacy.rs (main forwarded both to gl/):
        // gl::exports writes 1 into each residence and answers GL_TRUE.
        return crate::gl::exports::glAreTexturesResident(ctx, n as u32, textures, _residences);
    }
    if n < 0 {
        list::error(GL_INVALID_VALUE);
        return 0;
    }
    for i in 0..n as u32 {
        let t = ctx
            .memory
            .read::<u32>(textures.wrapping_add(i.wrapping_mul(4)));
        if t == 0 || !front::is_texture(t) {
            list::error(GL_INVALID_VALUE);
            return 0;
        }
    }
    1
}

#[cfg(test)]
#[path = "legacy_tests.rs"]
mod tests;
