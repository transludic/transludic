//! The GL 1.x front end: the fixed-function state OpenGlDrv uses, with immediate mode
//! (glBegin/glEnd) and client-side vertex arrays turned into triangle batches. Draws are
//! appended to the pending batch; any state change flushes it first, so consecutive draws
//! with the same state become one draw call.

#![allow(non_snake_case)]

use super::list;
use super::render::{ClipDraw, ColorBuffer, Draw, Renderer, Vertex};
use super::texenv::TexEnv;
use super::unpack::Store as Unpack;
use crate::Context;
#[cfg(not(target_family = "wasm"))]
use glow::HasContext;
use std::cell::RefCell;

// Enums used here (the rest pass straight through to GLES, which shares them).
const GL_TEXTURE_2D: u32 = 0x0de1;
const GL_ALPHA_TEST: u32 = 0x0bc0;
const GL_VERTEX_ARRAY: u32 = 0x8074;
const GL_COLOR_ARRAY: u32 = 0x8076;
const GL_TEXTURE_COORD_ARRAY: u32 = 0x8078;
const GL_MODELVIEW: u32 = 0x1700;
const GL_PROJECTION: u32 = 0x1701;
const GL_TEXTURE: u32 = 0x1702;
const GL_FLOAT: u32 = 0x1406;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_FOG: u32 = 0x0b60;
/// Capabilities GLES has; others (fog, lighting, texture gen...) are fixed-function only.
const GLES_CAPS: [u32; 7] = [0x0be2, 0x0b71, 0x0b44, 0x8037, 0x0c11, 0x0bd0, 0x0b90]; // blend depth cull offset scissor dither stencil

/// A client array set with gl*Pointer.
#[derive(Clone, Copy, Default)]
struct Array {
    enabled: bool,
    size: u32,
    ty: u32,
    stride: u32,
    ptr: u32,
}

/// glFog's state (GL 1.1 spec 3.9; defaults from its table 6.8).
#[derive(Clone, Copy)]
struct Fog {
    enabled: bool,
    mode: u32,
    density: f32,
    start: f32,
    end: f32,
    color: [f32; 4],
}

impl Default for Fog {
    fn default() -> Self {
        Fog {
            enabled: false,
            mode: 0x0800, // GL_EXP
            density: 1.,
            start: 0.,
            end: 1.,
            color: [0.; 4],
        }
    }
}

pub struct Gl {
    pub r: Renderer,
    fog: Fog,
    pending: Vec<Vertex>,
    texturing: bool,
    bound: u32,
    alpha_test: bool,
    alpha_func: u32,
    alpha_ref: f32,
    matrices: Matrices,
    /// Texture names made by glBindTexture and not deleted since (glIsTexture).
    names: super::contexts::Shared<std::collections::HashSet<u32>>,
    /// glDepthRange with near > far, which WebGL refuses (INVALID_OPERATION): the range is set
    /// the right way round and clip-space z negated, which maps depth the same way.
    flip_depth: bool,
    /// The current vertex attributes (GL 1.1 spec 2.7, table 6.5): color, texture coordinates
    /// (s, t, r, q), normal, color index, edge flag.
    color: [f32; 4],
    tc: [f32; 4],
    normal: [f32; 3],
    index: f32,
    edge: bool,
    /// glShadeModel(GL_FLAT).
    flat: bool,
    /// glViewport and glDepthRange as set (the raster position's window transform, 2.10.1).
    viewport: Option<[i32; 4]>,
    depth_range: [f64; 2],
    /// The current raster position (GL 1.1 spec 2.12, table 6.5).
    raster: Raster,
    /// glPushAttrib's saved state, with each push's mask.
    attribs: Vec<(u32, Box<Saved>)>,
    /// glPushClientAttrib's: the mask, the arrays and the pixel-store alignments.
    client_attribs: Vec<(u32, [Array; 3], [u32; 2], Unpack)>,
    /// Between glBegin and glEnd: the mode and the vertices so far.
    immediate: Option<(u32, Vec<Vertex>)>,
    vertex_array: Array,
    color_array: Array,
    uv_array: Array,
    /// Natively, the read-back frame, reused.
    #[cfg(not(target_family = "wasm"))]
    frame: Vec<u8>,
    /// glDrawArrays' vertices, kept between calls (OpenGlDrv draws each polygon with one).
    scratch: Vec<Vertex>,
    /// The texture environment (glTexEnv, texenv.rs).
    tex_env: TexEnv,
    /// Each texture level's image as specified (glTexImage2D): what glGetTexLevelParameter
    /// returns and the base internal format the texture environment uses (GL 1.1 spec 3.8.1).
    levels: super::contexts::Shared<std::collections::HashMap<(u32, i32), Level>>,
    /// The proxy texture's level images (GL_PROXY_TEXTURE_2D, 3.8.1): sized, never stored.
    proxy: std::collections::HashMap<i32, Level>,
    /// glPixelStorei's GL_PACK_ALIGNMENT and GL_UNPACK_ALIGNMENT: the row alignment of the
    /// program's pixel data for glReadPixels and texture uploads.
    pack_align: u32,
    unpack_align: u32,
    /// glPixelStorei's other unpack state (glDrawPixels, unpack.rs).
    unpack: Unpack,
    /// The state the program reads back (glIsEnabled, glGet*), as it last set it.
    shadow: Shadow,
    /// GL 1.1 state the front keeps for queries or does on the CPU (legacy.rs).
    legacy: Box<super::legacy::Legacy>,
}

/// GL 1.x state kept for reads (the page's WebGL state can't be read without a round trip),
/// with GL's initial values (GL 1.5 spec, tables 6.20 (pixel ops), 6.21 (framebuffer control),
/// 6.13 (rasterization), 6.29 (hints)).
#[derive(Clone)]
struct Shadow {
    /// Capabilities GLES has (GLES_CAPS) that are on.
    caps: Vec<u32>,
    color_mask: [bool; 4],
    depth_mask: bool,
    /// glStencilFunc: function, reference, value mask.
    stencil_func: (u32, i32, u32),
    /// glStencilOp: stencil fail, depth fail, depth pass.
    stencil_op: [u32; 3],
    stencil_mask: u32,
    clear_stencil: i32,
    front_face: u32,
    line_width: f32,
    /// glHint's (target, mode) pairs set so far; any other target is GL_DONT_CARE.
    hints: Vec<(u32, u32)>,
    /// glLight*, glLightModel*, glMaterial*, glColorMaterial (lighting.rs).
    lighting: Box<super::lighting::Lighting>,
    /// glBlendFunc (source, destination), glDepthFunc, glCullFace, glPolygonOffset (factor,
    /// units), glClearColor, glClearDepth, glScissor's box (None: the window's).
    blend: (u32, u32),
    depth_func: u32,
    cull_mode: u32,
    offset: (f32, f32),
    clear_color: [f32; 4],
    clear_depth: f64,
    scissor: Option<[i32; 4]>,
    /// glDrawBuffer, glReadBuffer: the enums as given (issue 1339).
    draw_buffer: u32,
    read_buffer: u32,
}

const GL_ALWAYS: u32 = 0x0207;
const GL_KEEP: u32 = 0x1e00;
const GL_CCW: u32 = 0x0901;
const GL_DONT_CARE: u32 = 0x1100;
const GL_FRONT_AND_BACK: u32 = 0x0408;
const GL_FRONT_LEFT: u32 = 0x0400;
const GL_FRONT_RIGHT: u32 = 0x0401;
const GL_BACK_LEFT: u32 = 0x0402;
const GL_BACK_RIGHT: u32 = 0x0403;
const GL_FRONT: u32 = 0x0404;
const GL_BACK: u32 = 0x0405;
const GL_LEFT: u32 = 0x0406;
const GL_RIGHT: u32 = 0x0407;

impl Default for Shadow {
    fn default() -> Self {
        Shadow {
            caps: vec![0x0bd0], // GL_DITHER starts on
            color_mask: [true; 4],
            depth_mask: true,
            stencil_func: (GL_ALWAYS, 0, !0),
            stencil_op: [GL_KEEP; 3],
            stencil_mask: !0,
            clear_stencil: 0,
            front_face: GL_CCW,
            line_width: 1.,
            hints: Vec::new(),
            lighting: Box::default(),
            blend: (1, 0),      // GL_ONE, GL_ZERO
            depth_func: 0x0201, // GL_LESS
            cull_mode: 0x0405,  // GL_BACK
            offset: (0., 0.),
            clear_color: [0.; 4],
            clear_depth: 1.,
            scissor: None,
            // GL 1.1 tables 6.19, 6.21: GL_BACK for a double-buffered window (every format
            // is, pixelformat.rs).
            draw_buffer: GL_BACK,
            read_buffer: GL_BACK,
        }
    }
}

thread_local! {
    pub static GL: RefCell<Option<Gl>> = const { RefCell::new(None) };
}

/// Run `f` on the current context (OpenGlDrv only calls GL with one current).
fn with<R: Default>(f: impl FnOnce(&mut Gl) -> R) -> R {
    GL.with_borrow_mut(|g| g.as_mut().map(f).unwrap_or_default())
}

/// A state change: draw what's pending with the old state, then apply `f`.
fn change(f: impl FnOnce(&mut Gl)) {
    with(|g| {
        g.flush();
        f(g)
    })
}

/// Flush pending primitives before mutating legacy state that affects drawing (e.g. glClipPlane).
pub(super) fn flush_pending() {
    change(|_| {});
}

pub(crate) const IDENTITY: [f32; 16] = [
    1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
];

/// Column-major a * b, as GL composes matrices.
fn mul(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    std::array::from_fn(|i| {
        let (c, r) = (i / 4, i % 4);
        (0..4).map(|k| a[k * 4 + r] * b[c * 4 + k]).sum()
    })
}

/// The matrices of glMatrixMode's modes (modelview, projection, texture), the one the matrix
/// calls edit, and glPushMatrix's stacks.
struct Matrices {
    /// The index of the mode matrix calls edit.
    mode: usize,
    m: [[f32; 16]; 3],
    /// glPushMatrix's saved matrices, per mode.
    stacks: [Vec<[f32; 16]>; 3],
}

/// The stack depths, as Mesa's (main/config.h MAX_MODELVIEW_STACK_DEPTH 32,
/// MAX_PROJECTION_STACK_DEPTH 32, MAX_TEXTURE_STACK_DEPTH 10; GL 1.1 table 6.28 asks for at
/// least 32, 2 and 2).
const MAX_STACK_DEPTH: [usize; 3] = [32, 32, 10];

const MODELVIEW: usize = 0;
const PROJECTION: usize = 1;
const TEXTURE: usize = 2;

impl Default for Matrices {
    fn default() -> Self {
        Matrices {
            mode: MODELVIEW,
            m: [IDENTITY; 3],
            stacks: Default::default(),
        }
    }
}

impl Matrices {
    /// glMatrixMode. Other modes (GL_COLOR, without the imaging subset) are an error that
    /// leaves the mode as it was.
    fn set_mode(&mut self, mode: u32) {
        self.mode = match mode {
            GL_MODELVIEW => MODELVIEW,
            GL_PROJECTION => PROJECTION,
            GL_TEXTURE => TEXTURE,
            _ => return list::error(list::GL_INVALID_ENUM),
        };
    }

    /// The GL enum of the mode matrix calls edit (GL_MATRIX_MODE).
    fn mode_enum(&self) -> u32 {
        match self.mode {
            PROJECTION => GL_PROJECTION,
            TEXTURE => GL_TEXTURE,
            _ => GL_MODELVIEW,
        }
    }

    fn current(&mut self) -> &mut [f32; 16] {
        &mut self.m[self.mode]
    }

    fn mult(&mut self, m: &[f32; 16]) {
        let cur = self.current();
        *cur = mul(cur, m);
    }

    /// glPushMatrix (GL 1.1 spec 2.9.2): a full stack is GL_STACK_OVERFLOW, nothing pushed.
    fn push(&mut self) {
        let max = MAX_STACK_DEPTH.get(self.mode).copied().unwrap_or(0);
        let Some(&m) = self.m.get(self.mode) else {
            return;
        };
        let Some(stack) = self.stacks.get_mut(self.mode) else {
            return;
        };
        if stack.len() >= max.saturating_sub(1) {
            return list::error(list::GL_STACK_OVERFLOW);
        }
        stack.push(m);
    }

    /// glPopMatrix: with one matrix on the stack, GL_STACK_UNDERFLOW and the matrix stays.
    fn pop(&mut self) {
        match self.stacks.get_mut(self.mode).and_then(|s| s.pop()) {
            Some(m) => *self.current() = m,
            None => list::error(list::GL_STACK_UNDERFLOW),
        }
    }

    /// A stack's depth, the current matrix included (GL_*_STACK_DEPTH).
    fn depth(&self, mode: usize) -> usize {
        self.stacks
            .get(mode)
            .map_or(0, |s| s.len())
            .saturating_add(1)
    }

    /// Projection times modelview.
    fn mvp(&self) -> [f32; 16] {
        mul(&self.m[PROJECTION], &self.m[MODELVIEW])
    }

    /// The texture matrix, if it isn't the identity.
    fn texture(&self) -> Option<&[f32; 16]> {
        (self.m[TEXTURE] != IDENTITY).then_some(&self.m[TEXTURE])
    }
}

/// glLoadMatrix (`load`) or glMultMatrix of `m` on the current matrix: every matrix command's
/// work, compiled into a display list with the matrix itself (GL 1.1 spec 5.4: pointer
/// arguments are read when the command is compiled).
pub fn matrix_cmd(m: [f32; 16], load: bool) {
    if list::save(move |_| matrix_cmd(m, load)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::matrix_cmd(m, load);
        return;
    }
    change(|g| {
        if load {
            *g.matrices.current() = m;
        } else {
            g.matrices.mult(&m);
        }
    });
}

/// glRotate's matrix (GL 1.1 spec 2.9.2): `angle` degrees about (x, y, z), normalized. A zero
/// axis leaves the matrix as it was (Mesa: math/m_matrix.c _math_matrix_rotate).
pub fn rotation(angle: f64, x: f64, y: f64, z: f64) -> Option<[f32; 16]> {
    let len = (x * x + y * y + z * z).sqrt();
    if len == 0. {
        return None;
    }
    let (x, y, z) = (x / len, y / len, z / len);
    let (s, c) = angle.to_radians().sin_cos();
    let t = 1. - c;
    // Column-major: R = u u^T (1 - c) + I c + S s.
    Some(
        [
            x * x * t + c,
            y * x * t + z * s,
            x * z * t - y * s,
            0.,
            x * y * t - z * s,
            y * y * t + c,
            y * z * t + x * s,
            0.,
            x * z * t + y * s,
            y * z * t - x * s,
            z * z * t + c,
            0.,
            0.,
            0.,
            0.,
            1.,
        ]
        .map(|v| v as f32),
    )
}

/// glTranslate's matrix (2.9.2).
pub fn translation(x: f32, y: f32, z: f32) -> [f32; 16] {
    let mut m = IDENTITY;
    (m[12], m[13], m[14]) = (x, y, z);
    m
}

/// glScale's matrix (2.9.2).
pub fn scaling(x: f32, y: f32, z: f32) -> [f32; 16] {
    let mut m = IDENTITY;
    (m[0], m[5], m[10]) = (x, y, z);
    m
}

/// Texture coordinates (s, t, 0, 1) through the texture matrix. Vertices carry two coordinates,
/// so a projective q is divided out per vertex (GL divides per fragment).
fn transform_uv(m: &[f32; 16], [s, t]: [f32; 2]) -> [f32; 2] {
    let row = |r: usize| m[r] * s + m[4 + r] * t + m[12 + r];
    let (x, y, q) = (row(0), row(1), row(3));
    if q != 0. && q != 1. {
        [x / q, y / q]
    } else {
        [x, y]
    }
}

/// The bytes of a `w` x `h` upload with `bpp` bytes per pixel and rows padded to `align`: the
/// last row isn't padded.
/// None when that doesn't fit in memory (the caller's GL_INVALID_VALUE).
fn upload_len(w: i32, h: i32, bpp: u32, align: u32) -> Option<usize> {
    if w <= 0 || h <= 0 {
        return Some(0);
    }
    let (w, h) = (w as usize, h as usize);
    let line = w.checked_mul(bpp as usize)?;
    let row = line.checked_next_multiple_of(align.max(1) as usize)?;
    row.checked_mul(h.saturating_sub(1))?.checked_add(line)
}

/// One context's state (wglCreateContext): everything the front keeps but the renderer and
/// what the context's share group holds (Group). contexts.rs keeps it while another context
/// is current. Its default is a new context's (GL 1.1 spec chapter 6's initial values).
pub struct CtxState {
    fog: Fog,
    pending: Vec<Vertex>,
    texturing: bool,
    bound: u32,
    alpha_test: bool,
    alpha_func: u32,
    alpha_ref: f32,
    matrices: Matrices,
    flip_depth: bool,
    color: [f32; 4],
    tc: [f32; 4],
    normal: [f32; 3],
    index: f32,
    edge: bool,
    flat: bool,
    viewport: Option<[i32; 4]>,
    depth_range: [f64; 2],
    raster: Raster,
    attribs: Vec<(u32, Box<Saved>)>,
    client_attribs: Vec<(u32, [Array; 3], [u32; 2], Unpack)>,
    immediate: Option<(u32, Vec<Vertex>)>,
    vertex_array: Array,
    color_array: Array,
    uv_array: Array,
    tex_env: TexEnv,
    proxy: std::collections::HashMap<i32, Level>,
    pack_align: u32,
    unpack_align: u32,
    unpack: Unpack,
    shadow: Shadow,
    /// GL 1.1 state the front keeps for queries or does on the CPU (legacy.rs).
    legacy: Box<super::legacy::Legacy>,
}

impl Default for CtxState {
    fn default() -> Self {
        CtxState {
            fog: Fog::default(),
            pending: Vec::new(),
            texturing: false,
            bound: 0,
            alpha_test: false,
            alpha_func: 0x207, // GL_ALWAYS
            alpha_ref: 0.,
            matrices: Matrices::default(),
            flip_depth: false,
            color: [1.; 4],
            tc: [0., 0., 0., 1.],
            normal: [0., 0., 1.],
            index: 1.,
            edge: true,
            flat: false,
            viewport: None,
            depth_range: [0., 1.],
            raster: Raster::default(),
            attribs: Vec::new(),
            client_attribs: Vec::new(),
            immediate: None,
            vertex_array: Array::default(),
            color_array: Array::default(),
            uv_array: Array::default(),
            tex_env: TexEnv::default(),
            proxy: Default::default(),
            pack_align: 4,
            unpack_align: 4,
            unpack: Unpack::default(),
            shadow: Shadow::default(),
            legacy: Box::default(),
        }
    }
}

/// A share group's objects (wglShareLists, Wine: dlls/opengl32/wgl.c struct display_lists):
/// texture names and images and their GL textures. The display lists are list.rs's.
// provenance: wine-informed dlls/opengl32/wgl.c struct display_lists
#[derive(Clone, Default)]
pub struct Group {
    names: super::contexts::Shared<std::collections::HashSet<u32>>,
    levels: super::contexts::Shared<std::collections::HashMap<(u32, i32), Level>>,
    textures: super::render::Textures,
}

impl Group {
    /// The group's GL textures, to delete with its last context.
    pub(super) fn into_textures(self) -> super::render::Textures {
        self.textures
    }
}

impl Gl {
    pub fn new(r: Renderer) -> Self {
        list::reset();
        let CtxState {
            fog,
            pending,
            texturing,
            bound,
            alpha_test,
            alpha_func,
            alpha_ref,
            matrices,
            flip_depth,
            color,
            tc,
            normal,
            index,
            edge,
            flat,
            viewport,
            depth_range,
            raster,
            attribs,
            client_attribs,
            immediate,
            vertex_array,
            color_array,
            uv_array,
            tex_env,
            proxy,
            pack_align,
            unpack_align,
            unpack,
            shadow,
            legacy,
        } = CtxState::default();
        Gl {
            r,
            names: Default::default(),
            levels: Default::default(),
            #[cfg(not(target_family = "wasm"))]
            frame: Vec::new(),
            scratch: Vec::new(),
            fog,
            pending,
            texturing,
            bound,
            alpha_test,
            alpha_func,
            alpha_ref,
            matrices,
            flip_depth,
            color,
            tc,
            normal,
            index,
            edge,
            flat,
            viewport,
            depth_range,
            raster,
            attribs,
            client_attribs,
            immediate,
            vertex_array,
            color_array,
            uv_array,
            tex_env,
            proxy,
            pack_align,
            unpack_align,
            unpack,
            shadow,
            legacy,
        }
    }

    /// Exchange the current context's state with `c` (wglMakeCurrent, contexts.rs): what is
    /// pending is drawn first, and the GLES state that mirrors the front's is set to match.
    pub fn swap_context(&mut self, c: &mut CtxState) {
        self.flush();
        std::mem::swap(&mut self.fog, &mut c.fog);
        std::mem::swap(&mut self.pending, &mut c.pending);
        std::mem::swap(&mut self.texturing, &mut c.texturing);
        std::mem::swap(&mut self.bound, &mut c.bound);
        std::mem::swap(&mut self.alpha_test, &mut c.alpha_test);
        std::mem::swap(&mut self.alpha_func, &mut c.alpha_func);
        std::mem::swap(&mut self.alpha_ref, &mut c.alpha_ref);
        std::mem::swap(&mut self.matrices, &mut c.matrices);
        std::mem::swap(&mut self.flip_depth, &mut c.flip_depth);
        std::mem::swap(&mut self.color, &mut c.color);
        std::mem::swap(&mut self.tc, &mut c.tc);
        std::mem::swap(&mut self.normal, &mut c.normal);
        std::mem::swap(&mut self.index, &mut c.index);
        std::mem::swap(&mut self.edge, &mut c.edge);
        std::mem::swap(&mut self.flat, &mut c.flat);
        std::mem::swap(&mut self.viewport, &mut c.viewport);
        std::mem::swap(&mut self.depth_range, &mut c.depth_range);
        std::mem::swap(&mut self.raster, &mut c.raster);
        std::mem::swap(&mut self.attribs, &mut c.attribs);
        std::mem::swap(&mut self.client_attribs, &mut c.client_attribs);
        std::mem::swap(&mut self.immediate, &mut c.immediate);
        std::mem::swap(&mut self.vertex_array, &mut c.vertex_array);
        std::mem::swap(&mut self.color_array, &mut c.color_array);
        std::mem::swap(&mut self.uv_array, &mut c.uv_array);
        std::mem::swap(&mut self.tex_env, &mut c.tex_env);
        std::mem::swap(&mut self.proxy, &mut c.proxy);
        std::mem::swap(&mut self.pack_align, &mut c.pack_align);
        std::mem::swap(&mut self.unpack_align, &mut c.unpack_align);
        std::mem::swap(&mut self.unpack, &mut c.unpack);
        std::mem::swap(&mut self.shadow, &mut c.shadow);
        std::mem::swap(&mut self.legacy, &mut c.legacy);
        self.apply_gles();
    }

    /// Exchange the current share group's objects with `o` (contexts.rs).
    pub fn swap_group(&mut self, o: &mut Group) {
        self.flush();
        std::mem::swap(&mut self.names, &mut o.names);
        std::mem::swap(&mut self.levels, &mut o.levels);
        self.r.swap_textures(&mut o.textures);
    }

    pub fn flush(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        if !self.legacy.rasterizes() {
            // GL_SELECT / GL_FEEDBACK: no fragments (GL 1.1 5.2, 5.3).
            self.pending.clear();
            return;
        }
        let mut mvp = self.matrices.mvp();
        if self.flip_depth {
            for i in [2, 6, 10, 14] {
                mvp[i] = -mvp[i]; // row 2 (z) of the column-major matrix
            }
        }
        let mut clip_mask = 0i32;
        for i in 0..6u32 {
            if self.shadow.caps.contains(&0x3000u32.saturating_add(i)) {
                clip_mask |= 1 << i;
            }
        }
        let clip = (clip_mask != 0).then(|| {
            let planes = self.legacy.clip_planes();
            let mut clip0 = [0.0f32; 16];
            let mut clip1 = [0.0f32; 16];
            for (i, p) in planes.iter().enumerate() {
                let dst = if i < 4 {
                    let off = i.saturating_mul(4);
                    clip0.get_mut(off..off.saturating_add(4))
                } else {
                    let off = i.saturating_sub(4).saturating_mul(4);
                    clip1.get_mut(off..off.saturating_add(4))
                };
                if let Some(dst) = dst {
                    for (d, &s) in dst.iter_mut().zip(p) {
                        *d = s;
                    }
                }
            }
            ClipDraw {
                mv: self.matrices.m[MODELVIEW],
                mask: clip_mask,
                clip0,
                clip1,
            }
        });
        let d = Draw {
            mvp,
            texture: self.texturing.then_some(self.bound),
            env: self.tex_env.shader_mode()
                | self
                    .levels
                    .lock()
                    .get(&(self.bound, 0))
                    .map_or(0, |l| l.base.bits()),
            alpha_func: if self.alpha_test { self.alpha_func } else { 0 },
            alpha_ref: self.alpha_ref,
            fog: self.fog_uniform(),
            clip,
        };
        // Any matrix change flushes first, so the texture matrix applies to the whole batch.
        if let Some(t) = self.matrices.texture() {
            for v in &mut self.pending {
                [v[4], v[5]] = transform_uv(t, [v[4], v[5]]);
            }
        }
        self.r.draw(&d, &self.pending);
        self.pending.clear();
    }

    /// The fog state as render.rs's u_fog (see Draw::fog): all zero with fog off.
    fn fog_uniform(&self) -> [f32; 16] {
        let f = &self.fog;
        let u = [0.; 16];
        let mode = match f.mode {
            0x2601 => 1., // GL_LINEAR
            0x0800 => 2., // GL_EXP
            0x0801 => 3., // GL_EXP2
            _ => 0.,
        };
        let [.., e0, e1, e2, e3] = self.tex_env.color;
        if !f.enabled || mode == 0. {
            let mut u = u;
            let [.., u12, u13, u14, u15] = &mut u;
            (*u12, *u13, *u14, *u15) = (e0, e1, e2, e3);
            return u;
        }
        let mv = &self.matrices.m[MODELVIEW];
        let c = f.color;
        // Mesa: main/fog.c update_fog_scale, 1 when start == end.
        let scale = if f.end == f.start {
            1.
        } else {
            1. / (f.end - f.start)
        };
        [
            mv[2], mv[6], mv[10], mv[14], mode, f.end, scale, f.density, c[0], c[1], c[2], c[3],
            e0, e1, e2, e3,
        ]
    }

    /// Append a primitive as triangles. With glShadeModel(GL_FLAT), every vertex of a
    /// primitive takes its provoking vertex's color (GL 1.1 spec 2.13.7, table 2.9: the last
    /// vertex of each triangle, quad and strip or fan element; a polygon's first vertex).
    fn add(&mut self, mode: u32, v: &[Vertex]) {
        let flat = self.flat;
        let p = &mut self.pending;
        let before = p.len();
        let mut tri = |a: &Vertex, b: &Vertex, c: &Vertex, pv: &Vertex| {
            let mut t = [*a, *b, *c];
            if flat {
                let [.., r, g, b, alpha] = *pv;
                for x in &mut t {
                    (x[6], x[7], x[8], x[9]) = (r, g, b, alpha);
                }
            }
            p.extend(t);
        };
        match (mode, v) {
            (4, _) => v.chunks_exact(3).for_each(|t| {
                if let [a, b, c] = t {
                    tri(a, b, c, c); // GL_TRIANGLES
                }
            }),
            (6, [first, rest @ ..]) => rest.windows(2).for_each(|w| {
                if let [b, c] = w {
                    tri(first, b, c, c); // GL_TRIANGLE_FAN
                }
            }),
            (9, [first, rest @ ..]) => rest.windows(2).for_each(|w| {
                if let [b, c] = w {
                    tri(first, b, c, first); // GL_POLYGON
                }
            }),
            (5, _) => v.windows(3).enumerate().for_each(|(i, w)| {
                // GL_TRIANGLE_STRIP: every other triangle turned to keep the winding.
                if let [a, b, c] = w {
                    if i & 1 == 0 {
                        tri(a, b, c, c)
                    } else {
                        tri(b, a, c, c)
                    }
                }
            }),
            (7, _) => v.chunks_exact(4).for_each(|q| {
                if let [a, b, c, d] = q {
                    tri(a, b, c, d); // GL_QUADS
                    tri(a, c, d, d);
                }
            }),
            (8, _) => v.windows(4).step_by(2).for_each(|q| {
                if let [a, b, c, d] = q {
                    tri(a, b, d, d); // GL_QUAD_STRIP
                    tri(a, d, c, d);
                }
            }),
            (6 | 9, []) => {}
            // GL_POINTS (0), GL_LINES (1), GL_LINE_LOOP (2), GL_LINE_STRIP (3): this front
            // draws triangles only (GL 1.1 spec 3.3, 3.4 rasterize points and lines). Registered.
            (0, _) => crate::faked::faked!(
                "opengl32",
                "GL_POINTS not drawn on the GL 1.x front (GL 1.1 spec 3.3)"
            ),
            (1..=3, _) => crate::faked::faked!(
                "opengl32",
                "GL_LINES/GL_LINE_LOOP/GL_LINE_STRIP not drawn on the GL 1.x front (GL 1.1 spec 3.4)"
            ),
            _ => log::warn!("OpenGL: primitive {mode} not drawn"),
        }
        if p.len() != before && self.legacy.rasterizes() {
            super::pixelformat::note_draw();
        }
    }

    /// The current texture coordinates as a vertex carries them: (s, t), divided by q when q
    /// isn't 1 (GL divides per fragment, after interpolating; a registered approximation).
    fn uv(&self) -> [f32; 2] {
        let [s, t, _, q] = self.tc;
        if q == 1. || q == 0. {
            return [s, t];
        }
        crate::faked::faked!(
            "opengl32",
            "projective texture coordinates (q != 1) divided per vertex on the GL 1.x front, not per fragment"
        );
        [s / q, t / q]
    }

    fn vertex(&mut self, x: f32, y: f32, z: f32, w: f32) {
        let [u, v] = self.uv();
        let v = [
            x,
            y,
            z,
            w,
            u,
            v,
            self.color[0],
            self.color[1],
            self.color[2],
            self.color[3],
        ];
        if let Some((_, vs)) = &mut self.immediate {
            vs.push(v);
        }
    }
}

/// Element `i` of a client array as floats (unsigned bytes are normalized, as for colors).
fn read_array(ctx: &Context, a: &Array, i: u32, out: &mut [f32]) {
    let elem = match a.ty {
        GL_UNSIGNED_BYTE => 1,
        _ => 4,
    };
    let stride = if a.stride != 0 {
        a.stride
    } else {
        a.size * elem
    };
    // Wrapping: the index and stride are the program's (a negative glArrayElement index too).
    let base = a.ptr.wrapping_add(i.wrapping_mul(stride));
    for (k, o) in (0..a.size).zip(out.iter_mut()) {
        *o = match a.ty {
            GL_FLOAT => ctx.memory.read::<f32>(base.wrapping_add(k.wrapping_mul(4))),
            GL_UNSIGNED_BYTE => ctx.memory.read::<u8>(base.wrapping_add(k)) as f32 / 255.,
            t => {
                log::warn!("OpenGL: array type {t:#x}");
                0.
            }
        };
    }
}

fn read_f32s<const N: usize>(ctx: &Context, p: u32) -> [f32; N] {
    std::array::from_fn(|i| ctx.memory.read::<f32>(p + 4 * i as u32))
}

/// Present the frame.
pub fn swap_buffers(ctx: &mut Context) {
    crate::idle::progress(crate::idle::Progress::Frame);
    stats(None);
    fps_log();
    let has_gl = with(|g| {
        g.flush();
        g.r.swap();
        true
    });
    if has_gl || crate::opengl32_core::active() {
        crate::pace::before_present(ctx);
    }
    crate::opengl32_core::before_present(ctx);
    present(ctx);
    crate::opengl32_core::after_present();
    follow_window_size();
}

/// In the browser, the page shows the frame (render.rs, remote.rs): shown in the page's canvas,
/// it counts as a presented frame (user32 present_shown). With no current context nothing was
/// presented, and nothing counts (issue 2557).
fn present(ctx: &mut Context) {
    if crate::user32::shown_by_page() {
        let presented = with(|_g| {
            #[cfg(target_family = "wasm")]
            _g.r.present();
            true
        });
        if presented {
            crate::user32::present_shown();
        }
        return;
    }
    #[cfg(not(target_family = "wasm"))]
    present_late(ctx);
    let _ = ctx;
}

/// Natively, the window shows the frame before this one, read back without waiting.
#[cfg(not(target_family = "wasm"))]
fn present_late(ctx: &mut Context) {
    use super::render::Late;
    let wanted = crate::user32::frame_pixels_wanted();
    let frame = GL.with_borrow_mut(|g| {
        let g = g.as_mut()?;
        let mut frame = std::mem::take(&mut g.frame);
        match g.r.read_frame_late(&mut frame, wanted) {
            Late::Read(w, h) => Some(Ok((frame, w, h))),
            late => {
                g.frame = frame;
                matches!(late, Late::Unread(..)).then_some(Err(()))
            }
        }
    });
    match frame {
        Some(Ok((frame, w, h))) => {
            crate::user32::present_rgba_bottom_up(ctx, &frame, w, h);
            GL.with_borrow_mut(|g| g.as_mut().map(|g| g.frame = frame));
        }
        // Presented, not read back (headless, nothing looks at it).
        Some(Err(())) => crate::user32::present_unread(ctx),
        None => {}
    }
}

/// glReadPixels: the framebuffer's RGBA8 read back (in the browser this waits for the page,
/// remote.rs) and packed as the program asks (pack.rs: every colour format and component type
/// of GL 1.1; OpenGlDrv reads RGBA bytes for screenshots, piglit's probes read floats).
/// Mesa: src/mesa/main/readpix.c _mesa_ReadnPixelsARB, pack.c _mesa_pack_rgba_span_float.
pub fn read_pixels(
    ctx: &mut Context,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    format: u32,
    ty: u32,
    pixels: u32,
) {
    if width < 0 || height < 0 {
        // GL 1.1 spec 4.3.2 (Mesa: main/readpix.c _mesa_ReadnPixelsARB).
        return list::error(list::GL_INVALID_VALUE);
    }
    if width == 0 || height == 0 {
        return;
    }
    if matches!(
        format,
        super::unpack::DEPTH_COMPONENT | super::unpack::STENCIL_INDEX
    ) && super::pack::zs_supported(ty)
    {
        return read_depth_stencil(ctx, x, y, width, height, format, ty, pixels);
    }
    if !super::pack::supported(format, ty) {
        // Colour index, GL_BITMAP stencil and packed types: the program's buffer is left as it
        // was.
        crate::faked::faked!(
            "opengl32",
            "glReadPixels of colour index, GL_BITMAP stencil or a packed type: nothing written"
        );
        log::warn!("glReadPixels: format {format:#x} type {ty:#x} not supported");
        return;
    }
    if read_none() {
        return list::error(list::GL_INVALID_OPERATION);
    }
    // Only the part inside the window is read and written (pack::clip): the program's size
    // can't make this allocate more than the framebuffer.
    let Some((rgba, c, align)) = with(|g| {
        let fb = (i64::from(g.r.width), i64::from(g.r.height));
        let c = super::pack::clip(x.into(), y.into(), width.into(), height.into(), fb)?;
        let n = c.w.checked_mul(c.h)?.checked_mul(4)?;
        let mut rgba = vec![0; n];
        g.flush();
        let (cx, cy) = (i32::try_from(c.x).ok()?, i32::try_from(c.y).ok()?);
        let (cw, ch) = (i32::try_from(c.w).ok()?, i32::try_from(c.h).ok()?);
        g.r.read_rect(cx, cy, cw, ch, &mut rgba);
        Some((rgba, c, g.pack_align as usize))
    }) else {
        return;
    };
    let Some(rows) = super::pack::place(&rgba, c, width as usize, format, ty, align) else {
        return;
    };
    // A row past the program's memory: Windows faults in the driver; here the call stops
    // there (guest::bad_pointer).
    for (off, row) in rows {
        let at = pixels.checked_add(off);
        if !at.is_some_and(|at| crate::guest::write_bytes(&mut ctx.memory, at, &row)) {
            return crate::guest::bad_pointer("glReadPixels", at.unwrap_or(pixels));
        }
    }
}

/// glReadPixels of GL_DEPTH_COMPONENT or GL_STENCIL_INDEX (GL 1.1 spec 4.3.2): the window's
/// 24-bit depth or 8-bit stencil (render/zs.rs reads them as colour), whatever glReadBuffer
/// selects (Mesa: main/framebuffer.c renderbuffer_exists reads the depth and stencil
/// attachments), through the depth scale and bias or the stencil index arithmetic and map,
/// then packed as Mesa packs them (pack.rs depth_bytes, stencil_bytes). Depth to
/// GL_UNSIGNED_INT with no scale or bias is the 24 bits replicated into 32, as Mesa's
/// main/readpix.c read_uint_depth_pixels reads a Z24 buffer (_mesa_unpack_uint_z_row).
/// Mesa: main/readpix.c read_depth_pixels, read_stencil_pixels.
#[allow(clippy::too_many_arguments)]
fn read_depth_stencil(
    ctx: &mut Context,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    format: u32,
    ty: u32,
    pixels: u32,
) {
    let Some((zs, c, align)) = with(|g| {
        let fb = (i64::from(g.r.width), i64::from(g.r.height));
        let c = super::pack::clip(x.into(), y.into(), width.into(), height.into(), fb)?;
        g.flush();
        let (cx, cy) = (i32::try_from(c.x).ok()?, i32::try_from(c.y).ok()?);
        let (cw, ch) = (i32::try_from(c.w).ok()?, i32::try_from(c.h).ok()?);
        let zs = g.r.read_depth_stencil(cx, cy, cw, ch);
        // The passes changed state the front mirrors: set it again.
        g.apply_gles();
        Some((zs?, c, g.pack_align as usize))
    }) else {
        return;
    };
    let packed: Vec<u8> = if format == super::unpack::STENCIL_INDEX {
        let mut s: Vec<u8> = zs
            .chunks_exact(4)
            .filter_map(|p| p.get(3).copied())
            .collect();
        super::legacy::stencil_transfer(&mut s);
        s.into_iter()
            .flat_map(|v| super::pack::stencil_bytes(ty, v))
            .collect()
    } else {
        let scale_bias = super::legacy::depth_scale_bias();
        zs.chunks_exact(4)
            .flat_map(|p| {
                let &[r, g, b, _] = p else { return Vec::new() };
                let n = (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
                if ty == super::pack::e::UNSIGNED_INT && scale_bias.is_none() {
                    return ((n << 8) | (n >> 16)).to_le_bytes().to_vec();
                }
                // Mesa: _mesa_unpack_float_z_row of a 24-bit unorm, z * (1.0 / 0xffffff)
                // formed in double and cast to float once.
                let mut d = (f64::from(n) * (1.0 / 16777215.0)) as f32;
                if let Some((scale, bias)) = scale_bias {
                    d = (d * scale + bias).clamp(0., 1.);
                }
                super::pack::depth_bytes(ty, d)
            })
            .collect()
    };
    let Some(rows) = super::pack::place_single(&packed, c, width as usize, ty, align) else {
        return;
    };
    for (off, row) in rows {
        let at = pixels.checked_add(off);
        if !at.is_some_and(|at| crate::guest::write_bytes(&mut ctx.memory, at, &row)) {
            return crate::guest::bad_pointer("glReadPixels", at.unwrap_or(pixels));
        }
    }
}

/// glFog{f,i}{,v}: `v` holds the parameter's values as floats (colours already normalized).
/// GL_FOG_INDEX (colour-index mode) and GL_FOG_COORD_SRC other than fragment depth are
/// faked-registry sites. Mesa: main/fog.c _mesa_Fogfv.
pub fn fog(pname: u32, v: &[f32]) {
    const GL_FOG_INDEX: u32 = 0x0b61;
    const GL_FOG_DENSITY: u32 = 0x0b62;
    const GL_FOG_START: u32 = 0x0b63;
    const GL_FOG_END: u32 = 0x0b64;
    const GL_FOG_MODE: u32 = 0x0b65;
    const GL_FOG_COLOR: u32 = 0x0b66;
    const GL_FOG_COORD_SRC: u32 = 0x8450;
    const GL_FRAGMENT_DEPTH: u32 = 0x8452;
    let Some(&x) = v.first() else { return };
    change(|g| match pname {
        GL_FOG_MODE => match x as u32 {
            m @ (0x2601 | 0x0800 | 0x0801) => g.fog.mode = m,
            _ => list::error(list::GL_INVALID_ENUM),
        },
        // A negative density is GL_INVALID_VALUE (Mesa leaves the state).
        GL_FOG_DENSITY if x >= 0. => g.fog.density = x,
        GL_FOG_DENSITY => list::error(list::GL_INVALID_VALUE),
        GL_FOG_START => g.fog.start = x,
        GL_FOG_END => g.fog.end = x,
        GL_FOG_COLOR => {
            if let [r, gr, b, a, ..] = *v {
                g.fog.color = [r, gr, b, a].map(|c| c.clamp(0., 1.));
            }
        }
        GL_FOG_COORD_SRC if x as u32 == GL_FRAGMENT_DEPTH => {}
        GL_FOG_INDEX | GL_FOG_COORD_SRC => crate::faked::faked!(
            "opengl32",
            "glFog GL_FOG_INDEX / GL_FOG_COORDINATE source ignored: fog from fragment depth"
        ),
        // Mesa: main/fog.c _mesa_Fogfv, an unknown name.
        _ => list::error(list::GL_INVALID_ENUM),
    });
}

/// glPixelStorei: the row alignments of pixel data read back and uploaded, and the unpack
/// state glDrawPixels reads (GL 1.1 table 3.1: byte swapping, row length, skipped rows and
/// pixels). A negative row length or skip is GL_INVALID_VALUE (Mesa: main/pixelstore.c
/// pixel_storei).
pub fn pixel_store(pname: u32, value: i32) {
    const GL_UNPACK_SWAP_BYTES: u32 = 0x0cf0;
    const GL_UNPACK_ROW_LENGTH: u32 = 0x0cf2;
    const GL_UNPACK_SKIP_ROWS: u32 = 0x0cf3;
    const GL_UNPACK_SKIP_PIXELS: u32 = 0x0cf4;
    const GL_UNPACK_ALIGNMENT: u32 = 0x0cf5;
    const GL_PACK_ALIGNMENT: u32 = 0x0d05;
    let v = value.max(1) as u32;
    if matches!(
        pname,
        GL_UNPACK_ROW_LENGTH | GL_UNPACK_SKIP_ROWS | GL_UNPACK_SKIP_PIXELS
    ) && value < 0
    {
        return list::error(list::GL_INVALID_VALUE);
    }
    let n = value.max(0) as u32;
    if pname != GL_UNPACK_ALIGNMENT && pname != GL_PACK_ALIGNMENT && value != 0 {
        crate::faked::faked!(
            "opengl32",
            "glPixelStorei: unpack swap/row length/skips honoured by glDrawPixels only; texture uploads and glReadPixels ignore them (and the pack ones)"
        );
    }
    with(|g| match pname {
        GL_PACK_ALIGNMENT => g.pack_align = v,
        GL_UNPACK_ALIGNMENT => g.unpack_align = v,
        GL_UNPACK_SWAP_BYTES => g.unpack.swap_bytes = value != 0,
        GL_UNPACK_ROW_LENGTH => g.unpack.row_length = n,
        GL_UNPACK_SKIP_ROWS => g.unpack.skip_rows = n,
        GL_UNPACK_SKIP_PIXELS => g.unpack.skip_pixels = n,
        _ => {}
    });
}

/// glDrawPixels' unpack state: the alignment and the rest (`pixel_store`).
pub fn unpack_store() -> (u32, Unpack) {
    with(|g| (g.unpack_align, g.unpack))
}

/// glDrawPixels' drawing (GL 1.1 spec 3.6.4): the width x height RGBA8 image `rgba` (unpack.rs)
/// at the current raster position, zoomed by glPixelZoom, through the per-fragment operations.
/// Nothing is drawn while the raster position is invalid (2.12) or outside GL_RENDER mode.
/// Mesa: main/drawpix.c _mesa_DrawPixels (the raster position rounded to whole pixels, as
/// SGI's OpenGL), state_tracker/st_cb_drawpixels.c.
pub fn draw_pixels(width: i32, height: i32, rgba: &[u8]) {
    with(|g| {
        g.flush();
        if !g.raster.valid || width <= 0 || height <= 0 {
            return;
        }
        if !g.legacy.rasterizes() {
            crate::faked::faked!(
                "opengl32",
                "glDrawPixels in GL_FEEDBACK/GL_SELECT mode: no GL_DRAW_PIXEL_TOKEN fed back"
            );
            return;
        }
        if g.texturing || g.fog.enabled {
            crate::faked::faked!(
                "opengl32",
                "glDrawPixels with texturing or fog on: fragments drawn untextured and unfogged (GL 1.1 3.6.4 textures them with the raster position's coordinates)"
            );
        }
        let [zx, zy] = g.legacy.zoom();
        let [rx, ry, rz, _] = g.raster.pos;
        let (x, y) = (rx.round(), ry.round());
        let rect = [x, y, x + zx * width as f32, y + zy * height as f32];
        let [n, f] = g.depth_range;
        let range = [n.min(f) as f32, n.max(f) as f32];
        let alpha = (if g.alpha_test { g.alpha_func } else { 0 }, g.alpha_ref);
        // Pixel rectangles are not polygons: never culled or offset (GL 1.1 3.6.4; Mesa
        // st_cb_drawpixels.c draws with its own rasterizer state). Off around the quad, then
        // back as the program set them.
        const POLYGON_CAPS: [u32; 2] = [0x0b44, 0x8037]; // GL_CULL_FACE, GL_POLYGON_OFFSET_FILL
        let on: Vec<u32> = POLYGON_CAPS
            .into_iter()
            .filter(|c| g.shadow.caps.contains(c))
            .collect();
        for &c in &on {
            unsafe { g.r.gl.disable(c) };
        }
        super::pixelformat::note_draw();
        g.r.draw_pixels(rgba, width, height, rect, rz, range, alpha);
        for &c in &on {
            unsafe { g.r.gl.enable(c) };
        }
        let [vx, vy, vw, vh] = g
            .viewport
            .unwrap_or([0, 0, g.r.width as i32, g.r.height as i32]);
        g.r.viewport(vx, vy, vw, vh);
    });
}

/// glGetIntegerv for the pixel-store alignments.
pub fn alignment(pack: bool) -> u32 {
    GL.with_borrow(|g| {
        g.as_ref()
            .map_or(4, |g| if pack { g.pack_align } else { g.unpack_align })
    })
}

/// After a frame: if the program resized its window (a resolution change), draw the next
/// frames at the new size.
fn follow_window_size() {
    if let Some((w, h)) = crate::user32::host_window_size() {
        resize(w, h);
    }
}

/// Draw at a new window size. The viewport and scissor box are the program's, in its pixels:
/// a window's resize leaves them as they were (GL sets them to the window's size only when a
/// context is first made current: Mesa main/context.c _mesa_make_current, FirstTimeCurrent),
/// so the GLES ones are set again at the new scale (issue 0876: they kept the old one until
/// the program set them again). The core profile sets its own after each present
/// (opengl32_core after_present), and the compatibility front isn't drawn by this one.
// Mesa: mesa/main/context.c _mesa_make_current
pub fn resize(w: u32, h: u32) {
    let ours = !crate::gl::active() && !crate::opengl32_core::active();
    with(|g| {
        let window = [0, 0, g.r.width as i32, g.r.height as i32];
        if !g.r.resize(w, h) || !ours {
            return;
        }
        let [x, y, w, h] = *g.viewport.get_or_insert(window);
        g.r.viewport(x, y, w, h);
        let [x, y, w, h] = *g.shadow.scissor.get_or_insert(window);
        g.r.scissor(x, y, w, h);
    });
}

/// wglMakeCurrent of the core profile (opengl32_core), which draws through the same GLES
/// context: what this context has pending is drawn first, in order and with its state. True
/// if the context came from the front (Renderer::lend).
pub fn lend_to_core() -> bool {
    with(|g| {
        g.flush();
        g.r.lend()
    })
}

/// wglMakeCurrent of a GL 1.x context: if the core profile drew since `lend_to_core`, set the
/// GLES bindings and the state the front mirrors again (issue 0874).
pub fn reclaim_from_core() {
    with(|g| {
        if g.r.reclaim() {
            g.apply_gles();
        }
    });
}

// ---- Entry points.

// Mesa: mesa/vbo/vbo_exec_api.c _mesa_Begin
#[win32_derive::dllexport(nolock)]
pub fn glBegin(_ctx: &mut Context, mode: u32) {
    if list::save(move |c| glBegin(c, mode)) {
        return;
    }
    // GL 1.1 spec 2.6.3: glBegin inside glBegin/glEnd is GL_INVALID_OPERATION; 2.6.1: a mode
    // other than GL_POINTS..GL_POLYGON is GL_INVALID_ENUM (Mesa: main/dlist.c, vbo_exec_Begin).
    if list::inside() {
        return list::error(list::GL_INVALID_OPERATION);
    }
    if mode > 9 {
        return list::error(list::GL_INVALID_ENUM);
    }
    list::begin(true);
    if crate::gl::active() {
        crate::gl::exports::glBegin(_ctx, mode as _);
        return;
    }
    with(|g| g.immediate = Some((mode, Vec::new())));
}

// Mesa: mesa/vbo/vbo_exec_api.c _mesa_End
#[win32_derive::dllexport(nolock)]
pub fn glEnd(_ctx: &mut Context) {
    if list::save(glEnd) {
        return;
    }
    // glEnd without glBegin: GL_INVALID_OPERATION (2.6.3).
    if !list::begin(false) {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glEnd(_ctx);
        return;
    }
    with(|g| {
        if let Some((mode, vs)) = g.immediate.take() {
            g.add(mode, &vs);
        }
    });
}

/// glVertex4f, which every glVertex variant becomes (GL 1.1 spec 2.7: Vertex2 sets z = 0 and
/// w = 1, Vertex3 w = 1).
// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex4f) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex4f(_ctx: &mut Context, x: f32, y: f32, z: f32, w: f32) {
    if list::save(move |c| glVertex4f(c, x, y, z, w)) {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glVertex4f(_ctx, x as _, y as _, z as _, w as _);
        return;
    }
    with(|g| g.vertex(x, y, z, w));
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex2f) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex2f(ctx: &mut Context, x: f32, y: f32) {
    glVertex4f(ctx, x, y, 0., 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex3f) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex3f(ctx: &mut Context, x: f32, y: f32, z: f32) {
    glVertex4f(ctx, x, y, z, 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Vertex3fv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glVertex3fv(ctx: &mut Context, v: u32) {
    let [x, y, z] = read_f32s(ctx, v);
    glVertex4f(ctx, x, y, z, 1.);
}

/// glTexCoord4f, which every glTexCoord variant becomes (2.7: TexCoord1 sets t = 0, r = 0,
/// q = 1; TexCoord2 r = 0, q = 1; TexCoord3 q = 1).
// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord4f) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord4f(_ctx: &mut Context, s: f32, t: f32, r: f32, q: f32) {
    if list::save(move |c| glTexCoord4f(c, s, t, r, q)) {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glTexCoord4f(_ctx, s as _, t as _, r as _, q as _);
        return;
    }
    with(|g| g.tc = [s, t, r, q]);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord2f) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord2f(ctx: &mut Context, s: f32, t: f32) {
    glTexCoord4f(ctx, s, t, 0., 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(TexCoord2fv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glTexCoord2fv(ctx: &mut Context, v: u32) {
    let [s, t] = read_f32s(ctx, v);
    glTexCoord4f(ctx, s, t, 0., 1.);
}

/// glColor4f, which every glColor variant becomes (2.7: Color3 sets alpha 1; table 2.6
/// converts integer components).
// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color4f) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor4f(_ctx: &mut Context, r: f32, gr: f32, b: f32, a: f32) {
    if list::save(move |c| glColor4f(c, r, gr, b, a)) {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glColor4f(_ctx, r as _, gr as _, b as _, a as _);
        return;
    }
    with(|g| g.color = [r, gr, b, a]);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color3f) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor3f(ctx: &mut Context, r: f32, gr: f32, b: f32) {
    glColor4f(ctx, r, gr, b, 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color3fv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor3fv(ctx: &mut Context, v: u32) {
    let [r, gr, b] = read_f32s(ctx, v);
    glColor4f(ctx, r, gr, b, 1.);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color4fv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor4fv(ctx: &mut Context, v: u32) {
    let [r, gr, b, a] = read_f32s(ctx, v);
    glColor4f(ctx, r, gr, b, a);
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color4ub) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor4ub(ctx: &mut Context, r: u32, gr: u32, b: u32, a: u32) {
    let f = super::imm::ub;
    glColor4f(ctx, f(r), f(gr), f(b), f(a));
}

// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Color4ubv) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glColor4ubv(ctx: &mut Context, v: u32) {
    let [r, gr, b, a] = std::array::from_fn(|i| ctx.memory.read::<u8>(v + i as u32) as u32);
    glColor4ub(ctx, r, gr, b, a);
}

/// glNormal3f, which every glNormal variant becomes (2.7; table 2.6 for integer components).
/// The GL 1.x front doesn't light (glEnable(GL_LIGHTING) is a registered gap): the normal is
/// kept for glGet.
// Mesa: mesa/vbo/vbo_attrib_tmp.h TAG(Normal3f) (the immediate-mode attribute it converts to)
#[win32_derive::dllexport(nolock)]
pub fn glNormal3f(_ctx: &mut Context, x: f32, y: f32, z: f32) {
    if list::save(move |c| glNormal3f(c, x, y, z)) {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glNormal3f(_ctx, x as _, y as _, z as _);
        return;
    }
    with(|g| g.normal = [x, y, z]);
}

// Mesa: mesa/main/enable.c _mesa_EnableClientState
#[win32_derive::dllexport(nolock)]
pub fn glEnableClientState(_ctx: &mut Context, array: u32) {
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glEnableClientState(_ctx, array as _);
        return;
    }
    set_client_state(array, true);
}

// Mesa: mesa/main/enable.c _mesa_DisableClientState
#[win32_derive::dllexport(nolock)]
pub fn glDisableClientState(_ctx: &mut Context, array: u32) {
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glDisableClientState(_ctx, array as _);
        return;
    }
    set_client_state(array, false);
}

fn set_client_state(array: u32, on: bool) {
    with(|g| match array {
        GL_VERTEX_ARRAY => g.vertex_array.enabled = on,
        GL_COLOR_ARRAY => g.color_array.enabled = on,
        GL_TEXTURE_COORD_ARRAY => g.uv_array.enabled = on,
        _ => {}
    });
}

fn set_pointer(which: u32, size: i32, ty: u32, stride: i32, ptr: u32) {
    let a = Array {
        enabled: false,
        size: size as u32,
        ty,
        stride: stride as u32,
        ptr,
    };
    with(|g| {
        let slot = match which {
            GL_VERTEX_ARRAY => &mut g.vertex_array,
            GL_COLOR_ARRAY => &mut g.color_array,
            _ => &mut g.uv_array,
        };
        *slot = Array {
            enabled: slot.enabled,
            ..a
        };
    });
}

// Mesa: mesa/main/varray.c _mesa_VertexPointer
#[win32_derive::dllexport(nolock)]
pub fn glVertexPointer(_ctx: &mut Context, size: i32, ty: u32, stride: i32, ptr: u32) {
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glVertexPointer(_ctx, size as _, ty as _, stride as _, ptr as _);
        return;
    }
    set_pointer(GL_VERTEX_ARRAY, size, ty, stride, ptr);
}

// Mesa: mesa/main/varray.c _mesa_ColorPointer
#[win32_derive::dllexport(nolock)]
pub fn glColorPointer(_ctx: &mut Context, size: i32, ty: u32, stride: i32, ptr: u32) {
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glColorPointer(_ctx, size as _, ty as _, stride as _, ptr as _);
        return;
    }
    set_pointer(GL_COLOR_ARRAY, size, ty, stride, ptr);
}

// Mesa: mesa/main/varray.c _mesa_TexCoordPointer
#[win32_derive::dllexport(nolock)]
pub fn glTexCoordPointer(_ctx: &mut Context, size: i32, ty: u32, stride: i32, ptr: u32) {
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glTexCoordPointer(_ctx, size as _, ty as _, stride as _, ptr as _);
        return;
    }
    set_pointer(GL_TEXTURE_COORD_ARRAY, size, ty, stride, ptr);
}

/// Element `i` of the enabled client arrays as a vertex.
fn array_vertex(ctx: &Context, g: &Gl, i: u32) -> Vertex {
    let mut pos = [0., 0., 0., 1.];
    read_array(ctx, &g.vertex_array, i, &mut pos);
    let mut uv = g.uv();
    if g.uv_array.enabled {
        read_array(ctx, &g.uv_array, i, &mut uv);
    }
    let c = if g.color_array.enabled {
        // A color array of 3 components has alpha 1, whatever the current color.
        let mut c = [0., 0., 0., 1.];
        read_array(ctx, &g.color_array, i, &mut c);
        c
    } else {
        g.color
    };
    [
        pos[0], pos[1], pos[2], pos[3], uv[0], uv[1], c[0], c[1], c[2], c[3],
    ]
}

/// Draw the client arrays' elements `indices`. Compiled into a display list as the vertices
/// they give now (GL 1.1 spec 5.4: arrays are dereferenced when the command is compiled).
fn draw_arrays(ctx: &Context, mode: u32, indices: impl Iterator<Item = u32>) {
    if list::compiling() {
        let vs: std::sync::Arc<[Vertex]> = with(|g| {
            if !g.vertex_array.enabled {
                return Vec::new();
            }
            indices.map(|i| array_vertex(ctx, g, i)).collect()
        })
        .into();
        let saved = vs.clone();
        if !list::save(move |_| draw_vertices(mode, &saved)) {
            draw_vertices(mode, &vs);
        }
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    with(|g| {
        if !g.vertex_array.enabled {
            return;
        }
        let mut vs = std::mem::take(&mut g.scratch);
        vs.clear();
        vs.extend(indices.map(|i| array_vertex(ctx, g, i)));
        g.add(mode, &vs);
        g.scratch = vs;
    });
}

/// A primitive's vertices, as a display list keeps glDrawArrays and glDrawElements.
fn draw_vertices(mode: u32, vs: &[Vertex]) {
    if list::outside_begin_end() {
        with(|g| g.add(mode, vs));
    }
}

// Mesa: mesa/main/draw.c _mesa_DrawArrays
#[win32_derive::dllexport(nolock)]
pub fn glDrawArrays(ctx: &mut Context, mode: u32, first: i32, count: i32) {
    if crate::gl::active() {
        if list::compiling() {
            let snap = std::sync::Arc::new(crate::gl::exports::snapshot_list_arrays(
                ctx,
                mode,
                first as u32,
                count as u32,
            ));
            let saved = snap.clone();
            if list::save(move |c| {
                if list::outside_begin_end() {
                    crate::gl::exports::draw_saved_list(c, mode, &saved);
                }
            }) {
                return;
            }
            if list::outside_begin_end() {
                crate::gl::exports::draw_saved_list(ctx, mode, &snap);
            }
            return;
        }
        if !list::outside_begin_end() {
            return;
        }
        crate::gl::exports::glDrawArrays(ctx, mode as _, first as _, count as _);
        return;
    }
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::draw_arrays(ctx, mode, first, count, 1);
    }

    draw_arrays(
        ctx,
        mode,
        first.max(0) as u32..(first + count).max(0) as u32,
    );
}

/// glDrawElements: `count` indices of type `ty` (unsigned byte/short/int) at `indices`.
// Mesa: mesa/main/draw.c _mesa_DrawElements
#[win32_derive::dllexport(nolock)]
pub fn glDrawElements(ctx: &mut Context, mode: u32, count: i32, ty: u32, indices: u32) {
    if crate::gl::active() {
        if list::compiling() {
            let snap = std::sync::Arc::new(crate::gl::exports::snapshot_list_elements(
                ctx,
                mode,
                count as u32,
                ty,
                indices,
            ));
            let saved = snap.clone();
            if list::save(move |c| {
                if list::outside_begin_end() {
                    crate::gl::exports::draw_saved_list(c, mode, &saved);
                }
            }) {
                return;
            }
            if list::outside_begin_end() {
                crate::gl::exports::draw_saved_list(ctx, mode, &snap);
            }
            return;
        }
        if !list::outside_begin_end() {
            return;
        }
        crate::gl::exports::glDrawElements(ctx, mode as _, count as _, ty as _, indices as _);
        return;
    }
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::draw_elements(ctx, mode, count, ty, indices, 1);
    }

    const GL_UNSIGNED_SHORT: u32 = 0x1403;
    const GL_UNSIGNED_INT: u32 = 0x1405;
    let m = &ctx.memory;
    let index = |k: u32| match ty {
        GL_UNSIGNED_BYTE => m.read::<u8>(indices.wrapping_add(k)) as u32,
        GL_UNSIGNED_SHORT => m.read::<u16>(indices.wrapping_add(k.wrapping_mul(2))) as u32,
        GL_UNSIGNED_INT => m.read::<u32>(indices.wrapping_add(k.wrapping_mul(4))),
        _ => 0,
    };
    draw_arrays(ctx, mode, (0..count.max(0) as u32).map(index));
}

/// glArrayElement: one vertex from the client arrays, between glBegin and glEnd.
#[win32_derive::dllexport(nolock)]
pub fn glArrayElement(ctx: &mut Context, i: i32) {
    if crate::gl::active() {
        crate::faked::faked!(
            "opengl32",
            "glArrayElement on the compatibility front: no vertex emitted"
        );
        return;
    }
    // GL 1.1 spec 2.8: the enabled arrays' element i, as glColor, glTexCoord and (last)
    // glVertex would give it, so the current color and texture coordinates follow and a
    // disabled vertex array emits no vertex (Mesa: main/api_arrayelt.c). Through the
    // canonical commands, a display list records the values the arrays hold now (5.4).
    let i = i as u32;
    let (color, tc, pos) = with(|g| {
        let read = |a: &Array, init: [f32; 4]| {
            a.enabled.then(|| {
                let mut v = init;
                read_array(ctx, a, i, &mut v);
                v
            })
        };
        // A 3-component color has alpha 1; s, t given, r 0 and q 1; x, y, z given, w 1.
        Some((
            read(&g.color_array, [0., 0., 0., 1.]),
            read(&g.uv_array, [0., 0., 0., 1.]),
            read(&g.vertex_array, [0., 0., 0., 1.]),
        ))
    })
    .unwrap_or((None, None, None));
    if let Some([r, gr, b, a]) = color {
        glColor4f(ctx, r, gr, b, a);
    }
    if let Some([s, t, r, q]) = tc {
        glTexCoord4f(ctx, s, t, r, q);
    }
    if let Some([x, y, z, w]) = pos {
        glVertex4f(ctx, x, y, z, w);
    }
}

// Mesa: mesa/main/enable.c _mesa_Enable
#[win32_derive::dllexport(nolock)]
pub fn glEnable(_ctx: &mut Context, cap: u32) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::set_cap(cap, true);
    }
    if list::save(move |c| glEnable(c, cap)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glEnable(_ctx, cap as _);
        return;
    }
    set_cap(cap, true);
}

// Mesa: mesa/main/enable.c _mesa_Disable
#[win32_derive::dllexport(nolock)]
pub fn glDisable(_ctx: &mut Context, cap: u32) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::set_cap(cap, false);
    }
    if list::save(move |c| glDisable(c, cap)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glDisable(_ctx, cap as _);
        return;
    }
    set_cap(cap, false);
}

fn set_cap(cap: u32, on: bool) {
    if cap == super::lighting::GL_COLOR_MATERIAL && !on {
        // The tracked parameters keep the color they last had (2.13.3).
        super::lighting::commit_color_material();
    }
    change(|g| match cap {
        GL_TEXTURE_2D => g.texturing = on,
        GL_ALPHA_TEST => g.alpha_test = on,
        GL_FOG => g.fog.enabled = on,
        c if GLES_CAPS.contains(&c) => {
            g.shadow.caps.retain(|&x| x != c);
            if on {
                g.shadow.caps.push(c);
            }
            g.r.set_cap(c, on)
        }
        // Evaluator maps and GL_AUTO_NORMAL: evaluated on the CPU (legacy.rs).
        c if super::legacy::EVAL_CAPS.iter().any(|r| r.contains(&c)) => {
            g.shadow.caps.retain(|&x| x != c);
            if on {
                g.shadow.caps.push(c);
            }
        }
        // User clip planes (GL_CLIP_PLANE0..5): evaluated in the fragment shader (render.rs).
        c @ 0x3000..=0x3005 => {
            g.shadow.caps.retain(|&x| x != c);
            if on {
                g.shadow.caps.push(c);
            }
        }
        c if UNDRAWN_CAPS.iter().any(|r| r.contains(&c)) => {
            // Kept for glIsEnabled; drawing ignores it: registered, never silent.
            g.shadow.caps.retain(|&x| x != c);
            if on {
                g.shadow.caps.push(c);
                crate::faked::faked!(
                    "opengl32",
                    "glEnable of a GL 1.x capability the GL 1.x front doesn't draw (lighting, texgen, stipple, smoothing, logic op, 1D textures): kept for glIsEnabled only"
                );
            }
        }
        // Mesa: main/enable.c _mesa_set_enable, an unknown capability.
        _ => list::error(list::GL_INVALID_ENUM),
    });
}

/// GL 1.1 capabilities (glEnable's table, GL 1.1 spec 6.2) the GL 1.x front keeps but doesn't
/// draw: point/line/polygon smoothing and stipple, lighting and its lights, color material,
/// normalize, texture generation, logic ops, 1D textures, point and line polygon
/// offset. (Evaluator maps and auto normals are legacy.rs's EVAL_CAPS.)
const UNDRAWN_CAPS: [std::ops::RangeInclusive<u32>; 12] = [
    0x0b10..=0x0b10, // GL_POINT_SMOOTH
    0x0b20..=0x0b20, // GL_LINE_SMOOTH
    0x0b24..=0x0b24, // GL_LINE_STIPPLE
    0x0b41..=0x0b42, // GL_POLYGON_SMOOTH, GL_POLYGON_STIPPLE
    0x0b50..=0x0b50, // GL_LIGHTING
    0x0b57..=0x0b57, // GL_COLOR_MATERIAL
    0x0ba1..=0x0ba1, // GL_NORMALIZE
    0x0bf1..=0x0bf2, // GL_INDEX_LOGIC_OP, GL_COLOR_LOGIC_OP
    0x0c60..=0x0c63, // GL_TEXTURE_GEN_S..Q
    0x0de0..=0x0de0, // GL_TEXTURE_1D
    0x2a01..=0x2a02, // GL_POLYGON_OFFSET_POINT, GL_POLYGON_OFFSET_LINE
    0x4000..=0x4007, // GL_LIGHT0..7
];

/// glIsEnabled on the GL 1.x front: what glEnable/glDisable and glEnableClientState set.
pub fn is_enabled(cap: u32) -> bool {
    with(|g| match cap {
        GL_TEXTURE_2D => g.texturing,
        GL_ALPHA_TEST => g.alpha_test,
        GL_FOG => g.fog.enabled,
        GL_VERTEX_ARRAY => g.vertex_array.enabled,
        GL_COLOR_ARRAY => g.color_array.enabled,
        GL_TEXTURE_COORD_ARRAY => g.uv_array.enabled,
        c => g.shadow.caps.contains(&c),
    })
}

/// glColorMask (GL 1.5 4.2.2).
pub fn color_mask(m: [bool; 4]) {
    change(|g| {
        g.shadow.color_mask = m;
        unsafe { g.r.gl.color_mask(m[0], m[1], m[2], m[3]) }
    });
}

/// glStencilFunc (GL 1.5 4.1.5): both faces, as GL 1.x has one stencil state.
pub fn stencil_func(func: u32, reference: i32, mask: u32) {
    change(|g| {
        g.shadow.stencil_func = (func, reference, mask);
        unsafe {
            g.r.gl
                .stencil_func_separate(GL_FRONT_AND_BACK, func, reference, mask)
        }
    });
}

/// glStencilOp (GL 1.5 4.1.5).
pub fn stencil_op(fail: u32, zfail: u32, zpass: u32) {
    change(|g| {
        g.shadow.stencil_op = [fail, zfail, zpass];
        unsafe {
            g.r.gl
                .stencil_op_separate(GL_FRONT_AND_BACK, fail, zfail, zpass)
        }
    });
}

/// glStencilMask (GL 1.5 4.2.2).
pub fn stencil_mask(mask: u32) {
    change(|g| {
        g.shadow.stencil_mask = mask;
        unsafe { g.r.gl.stencil_mask_separate(GL_FRONT_AND_BACK, mask) }
    });
}

/// Which of a double-buffered, non-stereo window's colour buffers (front left, back left) an
/// enum names, as Mesa's draw_buffer_enum_to_bitmask & supported_buffer_bitmask: Err(GL error)
/// for one naming no colour buffer (GL_INVALID_ENUM) or only buffers the window lacks (the
/// right ones, GL_AUX0-3, colour attachments: GL_INVALID_OPERATION).
/// Mesa: main/buffers.c draw_buffer_enum_to_bitmask, read_buffer_enum_to_index,
/// supported_buffer_bitmask.
fn window_buffers(b: u32) -> Result<(bool, bool), u32> {
    const GL_AUX0: u32 = 0x0409;
    const GL_AUX3: u32 = 0x040c;
    const GL_COLOR_ATTACHMENT0: u32 = 0x8ce0;
    const GL_COLOR_ATTACHMENT31: u32 = 0x8cff;
    Ok(match b {
        GL_FRONT | GL_FRONT_LEFT => (true, false),
        GL_BACK | GL_BACK_LEFT => (false, true),
        GL_LEFT | GL_FRONT_AND_BACK => (true, true),
        GL_RIGHT | GL_FRONT_RIGHT | GL_BACK_RIGHT => return Err(list::GL_INVALID_OPERATION),
        GL_AUX0..=GL_AUX3 | GL_COLOR_ATTACHMENT0..=GL_COLOR_ATTACHMENT31 => {
            return Err(list::GL_INVALID_OPERATION);
        }
        _ => return Err(list::GL_INVALID_ENUM),
    })
}

/// The buffer draws go to for a glDrawBuffer enum already checked by `window_buffers`.
fn draw_target(b: u32) -> ColorBuffer {
    match window_buffers(b) {
        Ok((true, false)) => ColorBuffer::Front,
        Ok((_, true)) => ColorBuffer::Back,
        _ => ColorBuffer::None,
    }
}

/// The buffer reads come from for a glReadBuffer enum: the front for GL_LEFT and
/// GL_FRONT_AND_BACK too (Mesa read_buffer_enum_to_index: BUFFER_FRONT_LEFT).
fn read_target(b: u32) -> ColorBuffer {
    match window_buffers(b) {
        Ok((true, _)) => ColorBuffer::Front,
        Ok((false, true)) => ColorBuffer::Back,
        _ => ColorBuffer::None,
    }
}

/// glDrawBuffer (GL 1.1 spec 4.2.1): GL_NONE, or the window's front and/or back buffer.
/// Mesa: main/buffers.c draw_buffer (the errors: `window_buffers`).
pub fn draw_buffer(b: u32) {
    if b != 0 {
        match window_buffers(b) {
            Err(e) => return list::error(e),
            Ok((true, true)) => {
                // Known gap: Mesa writes both buffers; one draw here goes to one framebuffer.
                crate::faked::faked!(
                    "opengl32",
                    "glDrawBuffer(GL_FRONT_AND_BACK/GL_LEFT) on the GL 1.x front draws into the back buffer only"
                );
            }
            Ok((true, false)) => {
                // Known gap: the window shows the front buffer as of the last SwapBuffers.
                crate::faked::faked!(
                    "opengl32",
                    "glDrawBuffer(GL_FRONT) on the GL 1.x front: front-buffer drawing reaches the screen only at the next SwapBuffers"
                );
            }
            Ok(_) => {}
        }
    }
    change(|g| {
        g.shadow.draw_buffer = b;
        let read = read_target(g.shadow.read_buffer);
        g.r.set_buffers(draw_target(b), read);
    });
}

/// glReadBuffer (GL 1.1 spec 4.3.2): the buffer glReadPixels and glCopyTexImage read. GL_NONE
/// is accepted (GL 3.0+, Mesa); reads then fail (`read_none`).
/// Mesa: main/buffers.c read_buffer (the errors: `window_buffers`).
pub fn read_buffer(b: u32) {
    if b != 0 {
        if let Err(e) = window_buffers(b) {
            return list::error(e);
        }
    }
    change(|g| {
        g.shadow.read_buffer = b;
        let draw = draw_target(g.shadow.draw_buffer);
        g.r.set_buffers(draw, read_target(b));
    });
}

/// Whether the read buffer is GL_NONE: glReadPixels of a colour format and glCopyTexImage2D
/// are then GL_INVALID_OPERATION (Mesa: main/readpix.c "no readbuffer", main/teximage.c
/// copytexture_error_check "missing readbuffer", _mesa_source_buffer_exists).
fn read_none() -> bool {
    with(|g| g.shadow.read_buffer == 0)
}

/// glClearStencil (GL 1.5 4.2.3).
pub fn clear_stencil(s: i32) {
    change(|g| {
        g.shadow.clear_stencil = s;
        unsafe { g.r.gl.clear_stencil(s) }
    });
}

/// glFrontFace (GL 1.5 2.14.1).
pub fn front_face(mode: u32) {
    change(|g| {
        g.shadow.front_face = mode;
        unsafe { g.r.gl.front_face(mode) }
    });
}

/// glLineWidth (GL 1.5 3.4.2). WebGL draws only width 1 (its aliased range is [1, 1]); the
/// width is kept and read back as set.
pub fn line_width(width: f32) {
    if width <= 0. {
        return; // GL_INVALID_VALUE: no change
    }
    change(|g| {
        g.shadow.line_width = width;
        unsafe { g.r.gl.line_width(width) }
    });
}

/// glHint (GL 1.5 5.6): "the interpretation of hints is implementation dependent"; an
/// implementation may ignore them, as this one does for drawing. The mode is kept for
/// glGet (Mesa: main/hint.c stores it the same way). A mode other than GL_DONT_CARE,
/// GL_FASTEST and GL_NICEST, or a target GL 1.1 doesn't have (table 4.7: the perspective
/// correction, point/line/polygon smoothing and fog hints; the later ones need GL versions
/// this front doesn't report), is GL_INVALID_ENUM (Mesa: _mesa_Hint).
pub fn hint(target: u32, mode: u32) {
    if !(0x1100..=0x1102).contains(&mode) || !(0x0c50..=0x0c54).contains(&target) {
        return list::error(list::GL_INVALID_ENUM);
    }
    with(|g| {
        g.shadow.hints.retain(|&(t, _)| t != target);
        g.shadow.hints.push((target, mode));
    });
}

/// glGetIntegerv's pnames whose floats map [-1, 1] onto the whole integer range instead of
/// rounding (GL 1.1 spec 6.1.2: RGBA color components and normal coordinates).
pub fn get_is_normalized(pname: u32) -> bool {
    // GL_CURRENT_COLOR, GL_CURRENT_NORMAL, GL_CURRENT_RASTER_COLOR, GL_DEPTH_RANGE
    // GL_COLOR_CLEAR_VALUE, GL_DEPTH_CLEAR_VALUE, GL_ALPHA_TEST_REF (Mesa: TYPE_FLOATN)
    matches!(
        pname,
        0x0b00 | 0x0b02 | 0x0b04 | 0x0b70 | 0x0c22 | 0x0b73 | 0x0bc2 | 0x0b80 | 0x0b66
    )
}

/// The current raster position's state (GL 1.1 spec 2.12; initial values from table 6.5).
#[derive(Clone, Copy)]
struct Raster {
    pos: [f32; 4],
    valid: bool,
    distance: f32,
    color: [f32; 4],
    index: f32,
    tc: [f32; 4],
}

impl Default for Raster {
    fn default() -> Self {
        Raster {
            pos: [0., 0., 0., 1.],
            valid: true,
            distance: 0.,
            color: [1.; 4],
            index: 1.,
            tc: [0., 0., 0., 1.],
        }
    }
}

/// Column-major `m` times the column vector `v`.
fn transform(m: &[f32; 16], v: [f32; 4]) -> [f32; 4] {
    let [x, y, z, w] = v;
    let row = |r: [f32; 4]| r[0] * x + r[1] * y + r[2] * z + r[3] * w;
    [
        row([m[0], m[4], m[8], m[12]]),
        row([m[1], m[5], m[9], m[13]]),
        row([m[2], m[6], m[10], m[14]]),
        row([m[3], m[7], m[11], m[15]]),
    ]
}

/// glRasterPos4f's work (GL 1.1 spec 2.12): the point is transformed as a vertex; clipped away,
/// the raster position is invalid; else it is the window coordinates (2.10.1), with the current
/// color, index and texture coordinates (no lighting on this front), and the eye-space
/// distance. Compiled into lists.
pub fn raster_pos(x: f32, y: f32, z: f32, w: f32) {
    if list::save(move |_| raster_pos(x, y, z, w)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    with(|g| {
        let m = &g.matrices;
        let eye = transform(&m.m[MODELVIEW], [x, y, z, w]);
        let clip = transform(&m.m[PROJECTION], eye);
        let [cx, cy, cz, cw] = clip;
        let inside = cw > 0. && [cx, cy, cz].iter().all(|c| -cw <= *c && *c <= cw);
        let planes = g.legacy.clip_planes();
        let user_clipped = (0..6u32).any(|i| {
            g.shadow.caps.contains(&0x3000u32.saturating_add(i))
                && planes.get(i as usize).is_some_and(|p| {
                    eye[0] * p[0] + eye[1] * p[1] + eye[2] * p[2] + eye[3] * p[3] < 0.0
                })
        });
        if !inside || user_clipped {
            g.raster.valid = false;
            return;
        }
        let [vx, vy, vw, vh] = g
            .viewport
            .unwrap_or([0, 0, g.r.width as i32, g.r.height as i32]);
        let [n, fr] = g.depth_range;
        let (xd, yd, zd) = (cx / cw, cy / cw, cz / cw);
        let tc = match m.texture() {
            Some(t) => transform(t, g.tc),
            None => g.tc,
        };
        g.raster = Raster {
            pos: [
                (xd + 1.) * vw as f32 / 2. + vx as f32,
                (yd + 1.) * vh as f32 / 2. + vy as f32,
                ((fr - n) / 2. * zd as f64 + (n + fr) / 2.) as f32,
                cw,
            ],
            valid: true,
            distance: (eye[0] * eye[0] + eye[1] * eye[1] + eye[2] * eye[2]).sqrt(),
            color: g.color,
            index: g.index,
            tc,
        };
    });
}

/// glViewport's and glDepthRange's values as set, for the raster position.
pub fn keep_viewport(v: [i32; 4]) {
    with(|g| g.viewport = Some(v));
}

/// Initialize a fresh context's viewport and scissor box to the target window's client rect
/// on its first wglMakeCurrent (GL 1.1 spec 2.10.1, 4.1.2; Wine: tests/opengl.c:4327, 4503).
pub fn init_viewport_scissor(w: i32, h: i32) {
    let w = w.max(0);
    let h = h.max(0);
    change(|g| {
        if g.viewport.is_none() {
            g.viewport = Some([0, 0, w, h]);
            g.r.viewport(0, 0, w, h);
        }
        if g.shadow.scissor.is_none() {
            g.shadow.scissor = Some([0, 0, w, h]);
            g.r.scissor(0, 0, w, h);
        }
    });
}

pub fn keep_depth_range(n: f64, f: f64) {
    with(|g| g.depth_range = [n.clamp(0., 1.), f.clamp(0., 1.)]);
}

/// GL_MAX_ATTRIB_STACK_DEPTH: at least 16 (GL 1.1 table 6.29), Mesa's MAX_ATTRIB_STACK_DEPTH.
const MAX_ATTRIB_STACK_DEPTH: usize = 16;

/// The server state glPushAttrib saves: everything the front keeps (GL 1.1 spec 6.1.12 and the
/// attribute column of tables 6.5-6.27).
#[derive(Clone)]
struct Saved {
    /// legacy.rs's state, its groups put back by Legacy::restore_groups.
    legacy: Box<super::legacy::Legacy>,
    fog: Fog,
    texturing: bool,
    bound: u32,
    alpha_test: bool,
    alpha_func: u32,
    alpha_ref: f32,
    tex_env: TexEnv,
    mode: usize,
    color: [f32; 4],
    tc: [f32; 4],
    normal: [f32; 3],
    index: f32,
    edge: bool,
    flat: bool,
    viewport: Option<[i32; 4]>,
    depth_range: [f64; 2],
    flip_depth: bool,
    raster: Raster,
    shadow: Shadow,
    list_base: u32,
}

/// glPushAttrib's groups (GL 1.1 table 6.4's bits).
mod bits {
    pub const CURRENT: u32 = 0x1;
    pub const LINE: u32 = 0x4;
    pub const POLYGON: u32 = 0x8;
    pub const PIXEL_MODE: u32 = 0x20;
    pub const LIGHTING: u32 = 0x40;
    pub const FOG: u32 = 0x80;
    pub const DEPTH_BUFFER: u32 = 0x100;
    pub const STENCIL_BUFFER: u32 = 0x400;
    pub const VIEWPORT: u32 = 0x800;
    pub const TRANSFORM: u32 = 0x1000;
    pub const ENABLE: u32 = 0x2000;
    pub const COLOR_BUFFER: u32 = 0x4000;
    pub const HINT: u32 = 0x8000;
    pub const LIST: u32 = 0x20000;
    pub const TEXTURE: u32 = 0x40000;
    pub const SCISSOR: u32 = 0x80000;
}

/// The capabilities each group saves with its own state (GL 1.1 tables 6.x, "attribute").
fn cap_group(cap: u32) -> u32 {
    use bits::*;
    match cap {
        0x0b44 | 0x8037 | 0x0b41 | 0x0b42 | 0x2a01 | 0x2a02 => POLYGON, // cull, offset fill, smooth, stipple
        0x0b20 | 0x0b24 => LINE,
        0x0b50 | 0x0b57 | 0x4000..=0x4007 => LIGHTING,
        0x0b71 => DEPTH_BUFFER,
        0x0b90 => STENCIL_BUFFER,
        0x0ba1 | 0x3000..=0x3005 => TRANSFORM, // normalize, clip planes
        0x0be2 | 0x0bd0 | 0x0bf1 | 0x0bf2 => COLOR_BUFFER, // blend, dither, logic op
        0x0c11 => SCISSOR,
        0x0c60..=0x0c63 | 0x0de0 => TEXTURE,
        _ => 0,
    }
}

impl Gl {
    fn save(&self) -> Saved {
        Saved {
            legacy: self.legacy.clone(),
            fog: self.fog,
            texturing: self.texturing,
            bound: self.bound,
            alpha_test: self.alpha_test,
            alpha_func: self.alpha_func,
            alpha_ref: self.alpha_ref,
            tex_env: self.tex_env,
            mode: self.matrices.mode,
            color: self.color,
            tc: self.tc,
            normal: self.normal,
            index: self.index,
            edge: self.edge,
            flat: self.flat,
            viewport: self.viewport,
            depth_range: self.depth_range,
            flip_depth: self.flip_depth,
            raster: self.raster,
            shadow: self.shadow.clone(),
            list_base: list::base(),
        }
    }

    /// Put back the groups in `mask` from `s` (6.1.12), then set the GLES state that mirrors
    /// the front's to match.
    fn restore(&mut self, mask: u32, s: Saved) {
        use bits::*;
        let all = mask == !0;
        let on = |b: u32| all || mask & b != 0;
        self.legacy.restore_groups(mask, &s.legacy);
        let d = &mut self.shadow;
        if on(CURRENT) {
            (self.color, self.tc, self.normal, self.index, self.edge) =
                (s.color, s.tc, s.normal, s.index, s.edge);
            self.raster = s.raster;
        }
        if on(LINE) {
            d.line_width = s.shadow.line_width;
        }
        if on(POLYGON) {
            (d.cull_mode, d.front_face, d.offset) =
                (s.shadow.cull_mode, s.shadow.front_face, s.shadow.offset);
        }
        if on(LIGHTING) {
            self.flat = s.flat;
            d.lighting = s.shadow.lighting.clone();
        }
        if on(FOG) || on(ENABLE) {
            self.fog.enabled = s.fog.enabled;
        }
        if on(FOG) {
            self.fog = s.fog;
        }
        if on(DEPTH_BUFFER) {
            (d.depth_func, d.clear_depth, d.depth_mask) = (
                s.shadow.depth_func,
                s.shadow.clear_depth,
                s.shadow.depth_mask,
            );
        }
        if on(STENCIL_BUFFER) {
            (
                d.stencil_func,
                d.stencil_op,
                d.stencil_mask,
                d.clear_stencil,
            ) = (
                s.shadow.stencil_func,
                s.shadow.stencil_op,
                s.shadow.stencil_mask,
                s.shadow.clear_stencil,
            );
        }
        if on(VIEWPORT) {
            (self.viewport, self.depth_range, self.flip_depth) =
                (s.viewport, s.depth_range, s.flip_depth);
        }
        if on(TRANSFORM) {
            self.matrices.mode = s.mode;
        }
        if on(COLOR_BUFFER) {
            (self.alpha_func, self.alpha_ref) = (s.alpha_func, s.alpha_ref);
            (d.blend, d.color_mask, d.clear_color) =
                (s.shadow.blend, s.shadow.color_mask, s.shadow.clear_color);
            d.draw_buffer = s.shadow.draw_buffer;
        }
        if on(PIXEL_MODE) {
            d.read_buffer = s.shadow.read_buffer;
        }
        if on(HINT) {
            d.hints = s.shadow.hints.clone();
        }
        if on(LIST) {
            list::set_base(s.list_base);
        }
        if on(TEXTURE) {
            self.bound = s.bound;
            self.tex_env = s.tex_env;
        }
        if on(SCISSOR) {
            d.scissor = s.shadow.scissor;
        }
        // Enables: ENABLE restores all of them, a group its own.
        if on(ENABLE) || on(COLOR_BUFFER) {
            self.alpha_test = s.alpha_test;
        }
        if on(ENABLE) || on(TEXTURE) {
            self.texturing = s.texturing;
        }
        let keep = |c: u32| !(on(ENABLE) || on(cap_group(c)) && cap_group(c) != 0);
        let mut caps: Vec<u32> = d.caps.iter().copied().filter(|&c| keep(c)).collect();
        caps.extend(s.shadow.caps.iter().copied().filter(|&c| !keep(c)));
        d.caps = caps;
        self.apply_gles();
    }

    /// Set the GLES state the front mirrors (capabilities, masks, stencil, faces, blending,
    /// depth, offsets, clear values, viewport and scissor) from the front's copy.
    fn apply_gles(&mut self) {
        let s = self.shadow.clone();
        for c in GLES_CAPS {
            self.r.set_cap(c, s.caps.contains(&c));
        }
        let (n, f) = (self.depth_range[0], self.depth_range[1]);
        let [vx, vy, vw, vh] =
            self.viewport
                .unwrap_or([0, 0, self.r.width as i32, self.r.height as i32]);
        self.r.viewport(vx, vy, vw, vh);
        // Never set: the initial box, the window (GL 1.1 spec 4.1.2, table 6.18), as Mesa's
        // attrib.c restores the scissor unconditionally.
        let [x, y, w, h] = s
            .scissor
            .unwrap_or([0, 0, self.r.width as i32, self.r.height as i32]);
        self.r.scissor(x, y, w, h);
        self.r
            .set_buffers(draw_target(s.draw_buffer), read_target(s.read_buffer));
        let gl = &self.r.gl;
        let m = s.color_mask;
        unsafe {
            gl.color_mask(m[0], m[1], m[2], m[3]);
            gl.depth_mask(s.depth_mask);
            gl.stencil_func_separate(
                GL_FRONT_AND_BACK,
                s.stencil_func.0,
                s.stencil_func.1,
                s.stencil_func.2,
            );
            let [a, b, c] = s.stencil_op;
            gl.stencil_op_separate(GL_FRONT_AND_BACK, a, b, c);
            gl.stencil_mask_separate(GL_FRONT_AND_BACK, s.stencil_mask);
            gl.clear_stencil(s.clear_stencil);
            gl.front_face(s.front_face);
            gl.line_width(s.line_width);
            gl.blend_func(s.blend.0, s.blend.1);
            gl.depth_func(s.depth_func);
            gl.cull_face(s.cull_mode);
            gl.polygon_offset(s.offset.0, s.offset.1);
            let c = s.clear_color;
            gl.clear_color(c[0], c[1], c[2], c[3]);
            gl.clear_depth_f32(s.clear_depth as f32);
            gl.depth_range_f32(n.min(f) as f32, n.max(f) as f32);
        }
    }
}

/// glPushAttrib (GL 1.1 spec 6.1.12): a full stack is GL_STACK_OVERFLOW.
pub fn push_attrib(mask: u32) {
    with(|g| {
        if g.attribs.len() >= MAX_ATTRIB_STACK_DEPTH {
            return list::error(list::GL_STACK_OVERFLOW);
        }
        let s = g.save();
        g.attribs.push((mask, Box::new(s)));
    });
}

/// glPopAttrib: an empty stack is GL_STACK_UNDERFLOW.
pub fn pop_attrib() {
    change(|g| match g.attribs.pop() {
        Some((mask, s)) => g.restore(mask, *s),
        None => list::error(list::GL_STACK_UNDERFLOW),
    });
}

/// glPushClientAttrib (GL 1.1 spec 6.1.12): GL_CLIENT_PIXEL_STORE_BIT (the alignments) and
/// GL_CLIENT_VERTEX_ARRAY_BIT (the arrays, enables included); a full stack (16, as Mesa's
/// MAX_CLIENT_ATTRIB_STACK_DEPTH) is GL_STACK_OVERFLOW.
pub fn push_client_attrib(mask: u32) {
    with(|g| {
        if g.client_attribs.len() >= MAX_ATTRIB_STACK_DEPTH {
            return list::error(list::GL_STACK_OVERFLOW);
        }
        let arrays = [g.vertex_array, g.color_array, g.uv_array];
        g.client_attribs
            .push((mask, arrays, [g.pack_align, g.unpack_align], g.unpack));
    });
}

/// glPopClientAttrib: an empty stack is GL_STACK_UNDERFLOW.
pub fn pop_client_attrib() {
    change(|g| match g.client_attribs.pop() {
        Some((mask, [v, c, t], [pack, unpack], store)) => {
            if mask & 0x1 != 0 {
                (g.pack_align, g.unpack_align, g.unpack) = (pack, unpack, store);
            }
            if mask & 0x2 != 0 {
                (g.vertex_array, g.color_array, g.uv_array) = (v, c, t);
            }
        }
        None => list::error(list::GL_STACK_UNDERFLOW),
    });
}

/// glShadeModel (GL 1.1 spec 2.13.7): GL_FLAT or GL_SMOOTH, else GL_INVALID_ENUM.
pub fn shade_model(mode: u32) {
    match mode {
        0x1d00 | 0x1d01 => with(|g| g.flat = mode == 0x1d00),
        _ => list::error(list::GL_INVALID_ENUM),
    }
}

/// glRect (GL 1.1 spec 2.10): Begin(POLYGON); Vertex2(x1, y1); Vertex2(x2, y1);
/// Vertex2(x2, y2); Vertex2(x1, y2); End, with the current attributes.
pub fn rect(x1: f32, y1: f32, x2: f32, y2: f32) {
    if list::save(move |_| rect(x1, y1, x2, y2)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    with(|g| {
        g.immediate = Some((9, Vec::with_capacity(4)));
        for (x, y) in [(x1, y1), (x2, y1), (x2, y2), (x1, y2)] {
            g.vertex(x, y, 0., 1.);
        }
        if let Some((mode, vs)) = g.immediate.take() {
            g.add(mode, &vs);
        }
    });
}

/// The current color index (glIndex).
pub fn set_index(c: f32) {
    with(|g| g.index = c);
}

/// The current edge flag (glEdgeFlag).
pub fn set_edge_flag(on: bool) {
    with(|g| g.edge = on);
}

/// glGet* of the state above, as GL's values (booleans 0/1), or None for another pname.
pub fn get(pname: u32) -> Option<Vec<f64>> {
    if let Some(v) = list::get(pname) {
        return Some(v);
    }
    if let Some(v) = super::lighting::query(pname) {
        return Some(v);
    }
    if let Some(v) = super::legacy::legacy_query(pname) {
        return Some(v);
    }
    let b = |x: bool| if x { 1. } else { 0. };
    let f = |v: &[f32]| v.iter().map(|&x| x as f64).collect::<Vec<f64>>();
    GL.with_borrow_mut(|g| {
        let g = g.as_mut()?;
        let s = &g.shadow;
        let m = &g.matrices;
        Some(match pname {
            // Current vertex attributes (GL 1.1 spec table 6.5).
            0x0b00 => f(&g.color),          // GL_CURRENT_COLOR
            0x0b01 => vec![g.index as f64], // GL_CURRENT_INDEX
            0x0b02 => f(&g.normal),         // GL_CURRENT_NORMAL
            0x0b03 => f(&g.tc),             // GL_CURRENT_TEXTURE_COORDS
            0x0b43 => vec![b(g.edge)],      // GL_EDGE_FLAG
            0x0b54 => vec![if g.flat { 0x1d00 } else { 0x1d01 } as f64], // GL_SHADE_MODEL
            // The raster position (table 6.5).
            0x0b04 => f(&g.raster.color), // GL_CURRENT_RASTER_COLOR
            0x0b05 => vec![g.raster.index as f64], // GL_CURRENT_RASTER_INDEX
            0x0b06 => f(&g.raster.tc),    // GL_CURRENT_RASTER_TEXTURE_COORDS
            0x0b07 => f(&g.raster.pos),   // GL_CURRENT_RASTER_POSITION
            0x0b08 => vec![b(g.raster.valid)], // GL_CURRENT_RASTER_POSITION_VALID
            0x0b09 => vec![g.raster.distance as f64], // GL_CURRENT_RASTER_DISTANCE
            // GL_VIEWPORT (initially the window), GL_DEPTH_RANGE (table 6.6).
            0x0ba2 => {
                let v = g
                    .viewport
                    .unwrap_or([0, 0, g.r.width as i32, g.r.height as i32]);
                v.iter().map(|&x| x as f64).collect()
            }
            0x0b70 => g.depth_range.to_vec(),
            0x0be1 => vec![s.blend.0 as f64],     // GL_BLEND_SRC
            0x0be0 => vec![s.blend.1 as f64],     // GL_BLEND_DST
            0x0b74 => vec![s.depth_func as f64],  // GL_DEPTH_FUNC
            0x0b45 => vec![s.cull_mode as f64],   // GL_CULL_FACE_MODE
            0x8038 => vec![s.offset.0 as f64],    // GL_POLYGON_OFFSET_FACTOR
            0x2a00 => vec![s.offset.1 as f64],    // GL_POLYGON_OFFSET_UNITS
            0x0c22 => f(&s.clear_color),          // GL_COLOR_CLEAR_VALUE
            0x0c01 => vec![s.draw_buffer as f64], // GL_DRAW_BUFFER
            0x0c02 => vec![s.read_buffer as f64], // GL_READ_BUFFER
            // The unpack state (table 6.20; the alignments are answered in mod.rs).
            0x0cf0 => vec![b(g.unpack.swap_bytes)], // GL_UNPACK_SWAP_BYTES
            0x0cf2 => vec![f64::from(g.unpack.row_length)], // GL_UNPACK_ROW_LENGTH
            0x0cf3 => vec![f64::from(g.unpack.skip_rows)], // GL_UNPACK_SKIP_ROWS
            0x0cf4 => vec![f64::from(g.unpack.skip_pixels)], // GL_UNPACK_SKIP_PIXELS
            0x0b73 => vec![s.clear_depth],          // GL_DEPTH_CLEAR_VALUE
            0x0c10 => {
                // GL_SCISSOR_BOX, initially the window (4.1.2)
                let v = s
                    .scissor
                    .unwrap_or([0, 0, g.r.width as i32, g.r.height as i32]);
                v.iter().map(|&x| x as f64).collect()
            }
            0x0bc1 => vec![g.alpha_func as f64], // GL_ALPHA_TEST_FUNC
            0x0bc2 => vec![g.alpha_ref as f64],  // GL_ALPHA_TEST_REF
            0x8069 => vec![g.bound as f64],      // GL_TEXTURE_BINDING_2D
            0x0d35 => vec![MAX_ATTRIB_STACK_DEPTH as f64], // GL_MAX_ATTRIB_STACK_DEPTH
            0x0bb0 => vec![g.attribs.len() as f64], // GL_ATTRIB_STACK_DEPTH
            0x0bb1 => vec![g.client_attribs.len() as f64], // GL_CLIENT_ATTRIB_STACK_DEPTH
            0x0d3b => vec![MAX_ATTRIB_STACK_DEPTH as f64], // GL_MAX_CLIENT_ATTRIB_STACK_DEPTH
            // Transformation state (table 6.6).
            0x0ba0 => vec![m.mode_enum() as f64], // GL_MATRIX_MODE
            0x0ba3 => vec![m.depth(MODELVIEW) as f64], // GL_MODELVIEW_STACK_DEPTH
            0x0ba4 => vec![m.depth(PROJECTION) as f64],
            0x0ba5 => vec![m.depth(TEXTURE) as f64],
            0x0ba6 => f(&m.m[MODELVIEW]), // GL_MODELVIEW_MATRIX
            0x0ba7 => f(&m.m[PROJECTION]),
            0x0ba8 => f(&m.m[TEXTURE]),
            0x0d36 => vec![MAX_STACK_DEPTH[MODELVIEW] as f64], // GL_MAX_MODELVIEW_STACK_DEPTH
            0x0d38 => vec![MAX_STACK_DEPTH[PROJECTION] as f64],
            0x0d39 => vec![MAX_STACK_DEPTH[TEXTURE] as f64],
            0x0c23 => s.color_mask.iter().map(|&x| b(x)).collect(), // GL_COLOR_WRITEMASK
            0x0b72 => vec![b(s.depth_mask)],                        // GL_DEPTH_WRITEMASK
            0x0b92 => vec![s.stencil_func.0 as f64],                // GL_STENCIL_FUNC
            // GL_STENCIL_REF, clamped to [0, 2^8 - 1] for the 8-bit stencil buffer (GL 2.0
            // spec 4.1.5; Mesa: main/stencil.h _mesa_get_stencil_ref).
            0x0b97 => vec![(s.stencil_func.1 as i32).clamp(0, 255) as f64],
            0x0b93 => vec![s.stencil_func.2 as i32 as f64], // GL_STENCIL_VALUE_MASK
            0x0b94 => vec![s.stencil_op[0] as f64],         // GL_STENCIL_FAIL
            0x0b95 => vec![s.stencil_op[1] as f64],         // GL_STENCIL_PASS_DEPTH_FAIL
            0x0b96 => vec![s.stencil_op[2] as f64],         // GL_STENCIL_PASS_DEPTH_PASS
            0x0b98 => vec![s.stencil_mask as i32 as f64],   // GL_STENCIL_WRITEMASK
            0x0b91 => vec![s.clear_stencil as f64],         // GL_STENCIL_CLEAR_VALUE
            0x0b46 => vec![s.front_face as f64],            // GL_FRONT_FACE
            0x0b21 => vec![s.line_width as f64],            // GL_LINE_WIDTH
            // Fog (table 6.8): GL_FOG_INDEX (color index mode only) is 0.
            0x0b61 => vec![0.],
            0x0b62 => vec![g.fog.density as f64], // GL_FOG_DENSITY
            0x0b63 => vec![g.fog.start as f64],   // GL_FOG_START
            0x0b64 => vec![g.fog.end as f64],     // GL_FOG_END
            0x0b65 => vec![g.fog.mode as f64],    // GL_FOG_MODE
            0x0b66 => f(&g.fog.color),            // GL_FOG_COLOR
            // GL_PERSPECTIVE_CORRECTION_HINT .. GL_FOG_HINT
            t @ 0x0c50..=0x0c54 => {
                let mode = s
                    .hints
                    .iter()
                    .find(|&&(x, _)| x == t)
                    .map_or(GL_DONT_CARE, |&(_, m)| m);
                vec![mode as f64]
            }
            _ => return None,
        })
    })
}

// Mesa: mesa/main/blend.c _mesa_AlphaFunc
#[win32_derive::dllexport(nolock)]
pub fn glAlphaFunc(_ctx: &mut Context, func: u32, r: f32) {
    if list::save(move |c| glAlphaFunc(c, func, r)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glAlphaFunc(_ctx, func as _, r as _);
        return;
    }
    change(|g| (g.alpha_func, g.alpha_ref) = (func, r));
}

// Mesa: mesa/main/texobj.c _mesa_BindTexture
#[win32_derive::dllexport(nolock)]
pub fn glBindTexture(_ctx: &mut Context, target: u32, texture: u32) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::bind_texture(target, texture);
    }
    if list::save(move |c| glBindTexture(c, target, texture)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glBindTexture(_ctx, target as _, texture as _);
        return;
    }
    with(|g| {
        if g.bound != texture {
            g.flush();
            g.bound = texture;
            if texture != 0 && g.names.lock().insert(texture) {
                super::contexts::touch();
            }
        }
    });
}

/// glIsTexture: whether a name was made a texture by glBindTexture and not deleted since.
/// The current context's glPushAttrib groups, to put into another context (wglCopyContext,
/// contexts.rs).
pub struct Snapshot(Box<Saved>);

pub fn snapshot() -> Option<Snapshot> {
    GL.with_borrow_mut(|g| g.as_mut().map(|g| Snapshot(Box::new(g.save()))))
}

/// Put the groups in `mask` of `s` into the current context, as glPopAttrib would.
pub fn apply_snapshot(mask: u32, s: Snapshot) {
    change(|g| g.restore(mask, *s.0));
}

/// The current context's lighting state (lighting.rs).
pub fn lighting<R: Default>(f: impl FnOnce(&mut super::lighting::Lighting) -> R) -> R {
    with(|g| f(&mut g.shadow.lighting))
}

/// Draw what's batched (glRenderMode, legacy.rs: before the mode changes).
pub fn flush_batch() {
    change(|g| g.flush());
}

/// The current context's legacy.rs state.
pub fn legacy<R: Default>(f: impl FnOnce(&mut super::legacy::Legacy) -> R) -> R {
    with(|g| f(&mut g.legacy))
}

/// glPixelStorei's GL_UNPACK_ALIGNMENT and GL_PACK_ALIGNMENT.
pub fn aligns() -> (u32, u32) {
    with(|g| (g.unpack_align, g.pack_align))
}

/// An evaluator's glBegin and glEnd (glEvalMesh, legacy.rs): as glBegin/glEnd, never compiled
/// into a list (the glEvalMesh is). False when a glBegin is already open.
pub fn eval_begin(mode: u32) -> bool {
    if !list::begin(true) {
        return false;
    }
    with(|g| g.immediate = Some((mode, Vec::new())));
    true
}

pub fn eval_end() {
    if list::begin(false) {
        with(|g| {
            if let Some((mode, vs)) = g.immediate.take() {
                g.add(mode, &vs);
            }
        });
    }
}

/// A vertex an evaluator made (glEvalCoord, GL 1.1 spec 5.1): the attributes it evaluated
/// stand in for the current ones for this vertex only; the current ones keep their values
/// (Mesa: vbo/vbo_exec_eval.c vbo_exec_EvalCoord1f restores them). Never compiled into a list.
pub fn eval_vertex(
    pos: [f32; 4],
    color: Option<[f32; 4]>,
    tc: Option<[f32; 4]>,
    normal: Option<[f32; 3]>,
    index: Option<f32>,
) {
    with(|g| {
        let saved = (g.color, g.tc, g.normal, g.index);
        g.color = color.unwrap_or(g.color);
        g.tc = tc.unwrap_or(g.tc);
        g.normal = normal.unwrap_or(g.normal);
        g.index = index.unwrap_or(g.index);
        g.vertex(pos[0], pos[1], pos[2], pos[3]);
        (g.color, g.tc, g.normal, g.index) = saved;
    })
}

/// The current modelview matrix (column-major).
pub fn modelview() -> [f32; 16] {
    with(|g| g.matrices.m.get(MODELVIEW).copied()).unwrap_or(IDENTITY)
}

/// The current color (glColor).
pub fn current_color() -> [f32; 4] {
    with(|g| g.color)
}

pub fn is_texture(texture: u32) -> bool {
    with(|g| g.names.lock().contains(&texture))
}

// Mesa: mesa/main/texobj.c _mesa_DeleteTextures
#[win32_derive::dllexport(nolock)]
pub fn glDeleteTextures(ctx: &mut Context, n: i32, textures: u32) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::delete_textures(ctx, n, textures);
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glDeleteTextures(ctx, n as _, textures as _);
        return;
    }
    let names: Vec<u32> = (0..n.max(0) as u32)
        .map(|i| ctx.memory.read::<u32>(textures + 4 * i))
        .collect();
    change(|g| {
        for &t in &names {
            if t == 0 {
                continue;
            }
            g.r.delete_texture(t);
            g.levels.lock().retain(|&(n, _), _| n != t);
            super::contexts::touch();
            g.names.lock().remove(&t);
            // A deleted texture that is bound reverts the binding to 0 (so a later upload
            // doesn't make it again).
            if g.bound == t {
                g.bound = 0;
            }
        }
    });
}

/// Bytes per pixel of the client formats OpenGlDrv uploads (all GL_UNSIGNED_BYTE).
fn format_bytes(format: u32, ty: u32) -> Option<u32> {
    if ty != GL_UNSIGNED_BYTE {
        return None;
    }
    match format {
        0x1908 => Some(4),          // GL_RGBA
        0x1907 => Some(3),          // GL_RGB
        0x1906 | 0x1909 => Some(1), // GL_ALPHA, GL_LUMINANCE
        0x190a => Some(2),          // GL_LUMINANCE_ALPHA
        _ => None,
    }
}

/// THESEUS_FPS_LOG: the number of frames presented so far, logged about once a second with the
/// host clock (ms since start), to line frames up with outside counters (`perf stat -I`).
fn fps_log() {
    use std::cell::Cell;
    thread_local! {
        static ON: bool = host::env_var("THESEUS_FPS_LOG").is_some();
        static STATE: Cell<(u64, u32)> = const { Cell::new((0, 0)) }; // frames, last line (ms)
    }
    if !ON.with(|on| *on) {
        return;
    }
    STATE.with(|s| {
        let (frames, last) = s.get();
        let now = host::host().time();
        // The first frame's wall-clock time, to time startup against the launch (natively).
        #[cfg(not(target_family = "wasm"))]
        if frames == 0 {
            let epoch = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default();
            log::info!("fps-log: first frame at epoch {:.3} s", epoch.as_secs_f64());
        }
        if now.wrapping_sub(last) >= 1000 {
            log::info!("fps-log: {} frames at {now} ms", frames + 1);
            s.set((frames + 1, now));
        } else {
            s.set((frames + 1, last));
        }
    });
}

/// THESEUS_GL_STATS: texture uploads (calls, texels) per frame, logged every 100 frames.
fn stats(event: Option<u64>) {
    use std::cell::Cell;
    thread_local! {
        static ON: bool = host::env_var("THESEUS_GL_STATS").is_some();
        static COUNTS: Cell<(u64, u64, u64)> = Cell::new((0, 0, 0)); // frames, uploads, texels
    }
    if !ON.with(|on| *on) {
        return;
    }
    COUNTS.with(|c| {
        let (frames, uploads, texels) = c.get();
        match event {
            Some(n) => c.set((frames, uploads + 1, texels + n)),
            None if frames + 1 == 100 => {
                log::info!(
                    "OpenGL: per frame: {} texture uploads, {} texels",
                    uploads / 100,
                    texels / 100
                );
                c.set((0, 0, 0));
            }
            None => c.set((frames + 1, uploads, texels)),
        }
    });
}

fn upload(
    ctx: &Context,
    level: i32,
    offset: Option<(i32, i32)>,
    w: i32,
    h: i32,
    format: u32,
    ty: u32,
    pixels: u32,
) {
    if format == super::unpack::COLOR_INDEX {
        return upload_index(ctx, level, offset, w, h, ty, pixels);
    }
    if converted_type(format, ty) {
        return upload_converted(ctx, level, offset, w, h, format, ty, pixels);
    }
    let Some(bpp) = format_bytes(format, ty) else {
        log::warn!("OpenGL: texture format {format:#x}/{ty:#x} not supported");
        return;
    };
    let align = alignment(false);
    let Some(len) = upload_len(w, h, bpp, align) else {
        // Larger than any memory holds: GL_INVALID_VALUE (GL 1.1 spec 3.8.1's maximum size).
        return list::error(list::GL_INVALID_VALUE);
    };
    // The program's pixels; past the end of its memory (Windows: an access violation in the
    // driver) nothing is uploaded rather than a short image.
    let data = match pixels {
        0 => None,
        p => match crate::guest::bytes(&ctx.memory, p, len) {
            Some(b) => Some(b),
            None => return crate::guest::bad_pointer("glTexImage2D", p),
        },
    };
    if list::compiling() {
        // Compiled with a copy of the pixels (GL 1.1 spec 5.4).
        let data: Option<std::sync::Arc<[u8]>> = data.map(|b| b.into());
        let saved = data.clone();
        if !list::save(move |_| upload_bytes(level, offset, w, h, format, align, saved.as_deref()))
        {
            upload_bytes(level, offset, w, h, format, align, data.as_deref());
        }
        return;
    }
    upload_bytes(level, offset, w, h, format, align, data);
}

/// A GL_COLOR_INDEX image of a type `upload_index` takes.
fn index_type(format: u32, ty: u32) -> bool {
    use super::unpack;
    format == unpack::COLOR_INDEX
        && ty != unpack::HALF_FLOAT
        && unpack::check(unpack::COLOR_INDEX, ty).is_none()
}

/// glTexImage2D/glTexSubImage2D of a GL_COLOR_INDEX image (GL 1.1 spec 3.8.1: unpacked as
/// glDrawPixels' colour indices, 3.6.3, then converted to RGBA by the index maps). The indices
/// are unpacked when a list compiles the command and converted when it runs, with the pixel
/// transfer state of that time (5.4; Mesa main/dlist.c save_TexImage2D keeps the unpacked
/// image, and main/teximage.c converts it at execution).
fn upload_index(
    ctx: &Context,
    level: i32,
    offset: Option<(i32, i32)>,
    w: i32,
    h: i32,
    ty: u32,
    pixels: u32,
) {
    use super::unpack;
    const RGBA: u32 = 0x1908;
    // GL_BITMAP, or an integer or float type (GL_INVALID_ENUM otherwise, as Mesa's
    // _mesa_error_check_format_and_type for GL_COLOR_INDEX).
    if !index_type(unpack::COLOR_INDEX, ty) {
        return list::error(list::GL_INVALID_ENUM);
    }
    let (Ok(uw), Ok(uh)) = (u32::try_from(w), u32::try_from(h)) else {
        return list::error(list::GL_INVALID_VALUE);
    };
    let (align, store) = unpack_store();
    let indexes = match pixels {
        0 => None,
        p => {
            let Some(len) = unpack::index_bytes(uw, uh, ty, align, &store) else {
                return list::error(list::GL_INVALID_VALUE);
            };
            let Some(b) = crate::guest::bytes(&ctx.memory, p, len) else {
                return crate::guest::bad_pointer("glTexImage2D", p);
            };
            let Some(v) = unpack::indexes(b, uw, uh, ty, align, &store) else {
                return list::error(list::GL_INVALID_VALUE);
            };
            Some(std::sync::Arc::<[u32]>::from(v))
        }
    };
    let run = move || {
        let rgba = indexes.as_deref().map(super::legacy::index_rgba);
        // The RGBA rows are packed: alignment 1.
        upload_bytes(level, offset, w, h, RGBA, 1, rgba.as_deref());
    };
    if list::compiling() {
        let saved = run.clone();
        if !list::save(move |_| saved()) {
            run();
        }
        return;
    }
    run();
}

/// A GL_RGBA, GL_RGB, GL_ALPHA, GL_LUMINANCE or GL_LUMINANCE_ALPHA image of a type other than
/// GL_UNSIGNED_BYTE that `upload_converted` takes: a plain or packed type valid for the format.
fn converted_type(format: u32, ty: u32) -> bool {
    use super::unpack;
    ty != GL_UNSIGNED_BYTE
        && format_bytes(format, GL_UNSIGNED_BYTE).is_some()
        && unpack::check(format, ty).is_none()
        && unpack::supported(format, ty)
}

/// The components of an unpacked RGBA8 pixel that a `format` texel keeps, in order.
fn texel_components(format: u32) -> &'static [usize] {
    match format {
        0x1907 => &[0, 1, 2], // GL_RGB
        0x1906 => &[3],       // GL_ALPHA
        0x1909 => &[0],       // GL_LUMINANCE (unpack puts L in R, G and B)
        0x190a => &[0, 3],    // GL_LUMINANCE_ALPHA
        _ => &[0, 1, 2, 3],   // GL_RGBA
    }
}

/// glTexImage2D/glTexSubImage2D of a colour image of another type than GL_UNSIGNED_BYTE
/// (GL_FLOAT, the other integer types, the packed types): the pixels are unpacked as
/// glDrawPixels' (GL 1.1 spec 3.6.3, with the unpack state), converted to 8-bit components
/// clamped to [0, 1] (3.8.1: the texture's components are fixed point) and uploaded as the
/// same format of GL_UNSIGNED_BYTE. A compiled command keeps the converted image (5.4).
/// Mesa: main/texstore.c texstore_rgba (_mesa_format_convert of the source to the texture's
/// format). Mesa also applies the pixel transfer scale, bias and maps there
/// (_mesa_apply_rgba_transfer_ops); here they are not, the gap legacy.rs registers for
/// glPixelTransfer ("scale, bias and maps kept for glGet, not applied").
fn upload_converted(
    ctx: &Context,
    level: i32,
    offset: Option<(i32, i32)>,
    w: i32,
    h: i32,
    format: u32,
    ty: u32,
    pixels: u32,
) {
    use super::unpack;
    let (Ok(uw), Ok(uh)) = (u32::try_from(w), u32::try_from(h)) else {
        return list::error(list::GL_INVALID_VALUE);
    };
    let (align, store) = unpack_store();
    let data: Option<std::sync::Arc<[u8]>> = match pixels {
        0 => None,
        p => {
            let Some((_, _, total)) = unpack::layout(uw, uh, format, ty, align, &store) else {
                return list::error(list::GL_INVALID_VALUE);
            };
            let Some(b) = crate::guest::bytes(&ctx.memory, p, total) else {
                return crate::guest::bad_pointer("glTexImage2D", p);
            };
            let Some(rgba) = unpack::unpack(b, uw, uh, format, ty, align, &store) else {
                return list::error(list::GL_INVALID_VALUE);
            };
            let keep = texel_components(format);
            let mut texels = Vec::with_capacity(rgba.len());
            for px in rgba.chunks(4) {
                texels.extend(keep.iter().filter_map(|&c| px.get(c)));
            }
            Some(texels.into())
        }
    };
    // The converted rows are packed: alignment 1.
    if list::compiling() {
        let saved = data.clone();
        if !list::save(move |_| upload_bytes(level, offset, w, h, format, 1, saved.as_deref())) {
            upload_bytes(level, offset, w, h, format, 1, data.as_deref());
        }
        return;
    }
    upload_bytes(level, offset, w, h, format, 1, data.as_deref());
}

/// glTexImage2D's and glTexSubImage2D's upload of `data`, outside glBegin/glEnd.
fn upload_bytes(
    level: i32,
    offset: Option<(i32, i32)>,
    w: i32,
    h: i32,
    format: u32,
    align: u32,
    data: Option<&[u8]>,
) {
    if !list::outside_begin_end() {
        return;
    }
    stats(Some((w as i64).saturating_mul(h as i64) as u64));
    change(|g| {
        let name = g.bound;
        g.r.upload(name, level, offset, w, h, format, align, data)
    });
}

#[win32_derive::dllexport(nolock)]
pub fn glTexImage2D(
    ctx: &mut Context,
    target: u32,
    level: i32,
    internal: i32,
    w: i32,
    h: i32,
    border: i32,
    format: u32,
    ty: u32,
    pixels: u32,
) {
    if crate::gl::active() {
        // GL 1.5 spec 5.4: proxy texture targets are executed immediately, never compiled;
        // real texture uploads copy their pixel data (respecting unpack state) at compile time.
        let is_proxy = target == GL_PROXY_TEXTURE_2D || target == 0x851B; // PROXY_TEXTURE_CUBE_MAP
        if !is_proxy && list::compiling() {
            let data: Option<std::sync::Arc<[u8]>> = if w > 0 && h > 0 {
                crate::gl::exports::snapshot_tex_rgba(
                    ctx, w as u32, h as u32, 1, format, ty, pixels,
                )
                .map(Into::into)
            } else {
                None
            };
            let saved = data.clone();
            if list::save(move |_| {
                if list::outside_begin_end() {
                    crate::gl::exports::tex_image_rgba(
                        target,
                        level as u32,
                        internal as u32,
                        w as u32,
                        h as u32,
                        1,
                        saved.as_deref(),
                    );
                }
            }) {
                return;
            }
            if list::outside_begin_end() {
                crate::gl::exports::tex_image_rgba(
                    target,
                    level as u32,
                    internal as u32,
                    w as u32,
                    h as u32,
                    1,
                    data.as_deref(),
                );
            }
            return;
        }
        if !list::outside_begin_end() {
            return;
        }
        crate::gl::exports::glTexImage2D(
            ctx,
            target as _,
            level as _,
            internal as _,
            w as _,
            h as _,
            border as _,
            format as _,
            ty as _,
            pixels as _,
        );
        return;
    }
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::tex_image_2d(
            ctx,
            target,
            level,
            internal as u32,
            w,
            h,
            format,
            ty,
            pixels,
        );
    }

    // GL 1.1 spec 3.8.1: an internal format outside tables 3.15 and 3.16 is GL_INVALID_VALUE
    // (Mesa: main/teximage.c texture_error_check). In a display list the error belongs to
    // the list's execution, which this front doesn't defer: the image is compiled with its
    // pixel format's base instead, registered.
    let base = match Base::of(internal) {
        Some(b) => b,
        None if list::compiling() => {
            crate::faked::faked!(
                "opengl32",
                "glTexImage2D compiled with an unknown internal format: its pixel format's base used"
            );
            Base::of(format as i32).unwrap_or(Base::Rgba)
        }
        None => {
            if list::outside_begin_end() {
                list::error(list::GL_INVALID_VALUE);
            }
            return;
        }
    };
    if target == GL_PROXY_TEXTURE_2D {
        // Executed at once, never compiled (5.4); the texture is only sized (3.8.1).
        if !list::outside_begin_end() {
            return;
        }
        let fits =
            |n: i32| n >= 0 && n.saturating_sub(border.saturating_mul(2)) <= MAX_TEXTURE_SIZE;
        let l = Level {
            w,
            h,
            border,
            internal,
            base,
        };
        // "If the image is too large, the proxy state is set to 0" (3.8.1).
        let l = if fits(w)
            && fits(h)
            && (0..=1).contains(&border)
            && level >= 0
            && level < MAX_LEVELS
        {
            l
        } else {
            Level::default()
        };
        with(|g| g.proxy.insert(level, l));
        return;
    }
    if format_bytes(format, ty).is_some() || index_type(format, ty) || converted_type(format, ty) {
        define_level(
            level,
            Level {
                w,
                h,
                border,
                internal,
                base,
            },
        );
    }
    upload(ctx, level, None, w, h, format, ty, pixels);
}

/// GL_PROXY_TEXTURE_2D (GL 1.1 spec 3.8.1).
const GL_PROXY_TEXTURE_2D: u32 = 0x8064;
const GL_PROXY_TEXTURE_1D: u32 = 0x8063;
const GL_TEXTURE_1D: u32 = 0x0de0;
/// glGetIntegerv(GL_MAX_TEXTURE_SIZE) (mod.rs), and its number of mipmap levels.
pub(super) const MAX_TEXTURE_SIZE: i32 = 2048;
const GL_RGBA: u32 = 0x1908;
const MAX_LEVELS: i32 = 12;

/// A texture image as glTexImage2D specified it (GL 1.1 spec 3.8.1, table 6.15): width and
/// height (border included), border, the internal format as given, and its base format.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Level {
    w: i32,
    h: i32,
    border: i32,
    internal: i32,
    base: Base,
}

impl Default for Level {
    /// No image: zero sizes; the internal format GL_RGBA as Mesa reports it (OpenGL 4.0: "the
    /// initial internal format of a texel array is RGBA instead of 1"; Mesa: main/texparam.c
    /// get_tex_level_parameter_image).
    fn default() -> Self {
        Level {
            w: 0,
            h: 0,
            border: 0,
            internal: 0x1908,
            base: Base::None,
        }
    }
}

/// Base internal formats (GL 1.1 spec table 3.15).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Base {
    None,
    Rgba,
    Rgb,
    Alpha,
    Luminance,
    LuminanceAlpha,
    Intensity,
}

impl Base {
    /// An internal format's base (table 3.16's sized formats included), None for another.
    fn of(internal: i32) -> Option<Base> {
        match internal as u32 {
            4 | 0x1908 | 0x8055..=0x805b => Some(Base::Rgba),
            3 | 0x1907 | 0x2a10 | 0x804f..=0x8054 => Some(Base::Rgb),
            0x1906 | 0x803b..=0x803e => Some(Base::Alpha),
            1 | 0x1909 | 0x803f..=0x8042 => Some(Base::Luminance),
            2 | 0x190a | 0x8043..=0x8048 => Some(Base::LuminanceAlpha),
            0x8049..=0x804d => Some(Base::Intensity),
            // Formats of later versions and extensions that host drivers take under Wine
            // (Mesa: main/glformats.c _mesa_base_tex_format): generic compressed (GL 1.3),
            // S3TC and sRGB. Stored uncompressed and linear here: registered.
            f @ (0x84e9..=0x84ee | 0x83f0..=0x83f3 | 0x8c40..=0x8c47) => {
                crate::faked::faked!(
                    "opengl32",
                    "compressed (generic, S3TC) or sRGB internal format stored as plain 8-bit on the GL 1.x front"
                );
                Some(match f {
                    0x84e9 => Base::Alpha,
                    0x84ea | 0x8c46 | 0x8c47 => Base::Luminance,
                    0x84eb | 0x8c44 | 0x8c45 => Base::LuminanceAlpha,
                    0x84ec => Base::Intensity,
                    0x84ed | 0x83f0 | 0x8c40 | 0x8c41 => Base::Rgb,
                    _ => Base::Rgba,
                })
            }
            _ => None,
        }
    }

    /// As render.rs's Draw::env numbers it.
    fn bits(self) -> i32 {
        match self {
            Base::None | Base::Rgba => 0,
            Base::Rgb => 8,
            Base::Alpha => 16,
            Base::Luminance => 24,
            Base::LuminanceAlpha => 32,
            Base::Intensity => 40,
        }
    }
}

/// Record the bound texture's image at `level` (glTexImage2D), in order with its upload.
fn define_level(level: i32, l: Level) {
    if list::save(move |_| define_level(level, l)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    with(|g| {
        let name = g.bound;
        g.levels.lock().insert((name, level), l);
    });
}

/// glGetTexLevelParameteriv (GL 1.1 spec 6.1.3, table 6.15), or None after recording the
/// error: a target other than GL_TEXTURE_1D/2D and their proxies or a bad pname is
/// GL_INVALID_ENUM, a level outside [0, log2(GL_MAX_TEXTURE_SIZE)] GL_INVALID_VALUE (Mesa:
/// main/texparam.c get_tex_level_parameteriv). Sizes are the 8 bits per component the images
/// are stored with, 0 for a component the base format lacks.
pub fn tex_level_parameter(target: u32, level: i32, pname: u32) -> Option<i32> {
    if !list::outside_begin_end() {
        return None;
    }
    if ![
        GL_TEXTURE_1D,
        GL_TEXTURE_2D,
        GL_PROXY_TEXTURE_1D,
        GL_PROXY_TEXTURE_2D,
    ]
    .contains(&target)
    {
        list::error(list::GL_INVALID_ENUM);
        return None;
    }
    if !(0..MAX_LEVELS).contains(&level) {
        list::error(list::GL_INVALID_VALUE);
        return None;
    }
    let l = with(|g| match target {
        GL_TEXTURE_2D => g.levels.lock().get(&(g.bound, level)).copied(),
        GL_PROXY_TEXTURE_2D => g.proxy.get(&level).copied(),
        _ => None, // no 1D textures are stored (glTexImage1D, mod.rs)
    })
    .unwrap_or_default();
    let has = |bases: &[Base]| if bases.contains(&l.base) { 8 } else { 0 };
    use Base::{Alpha, Intensity, Luminance, LuminanceAlpha, Rgb, Rgba};
    Some(match pname {
        0x1000 => l.w,                                 // GL_TEXTURE_WIDTH
        0x1001 => l.h,                                 // GL_TEXTURE_HEIGHT
        0x1003 => l.internal,                          // GL_TEXTURE_INTERNAL_FORMAT
        0x1005 => l.border,                            // GL_TEXTURE_BORDER
        0x805c..=0x805e => has(&[Rgb, Rgba]),          // GL_TEXTURE_RED/GREEN/BLUE_SIZE
        0x805f => has(&[Alpha, LuminanceAlpha, Rgba]), // GL_TEXTURE_ALPHA_SIZE
        0x8060 => has(&[Luminance, LuminanceAlpha]),   // GL_TEXTURE_LUMINANCE_SIZE
        0x8061 => has(&[Intensity]),                   // GL_TEXTURE_INTENSITY_SIZE
        _ => {
            list::error(list::GL_INVALID_ENUM);
            return None;
        }
    })
}

/// glTexEnv's state change (texenv.rs).
pub fn set_tex_env(f: impl FnOnce(&mut TexEnv)) {
    change(|g| f(&mut g.tex_env));
}

pub fn tex_env() -> TexEnv {
    with(|g| g.tex_env)
}

// Mesa: mesa/main/teximage.c _mesa_TexSubImage2D
#[win32_derive::dllexport(nolock)]
pub fn glTexSubImage2D(
    ctx: &mut Context,
    target: u32,
    level: i32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    format: u32,
    ty: u32,
    pixels: u32,
) {
    if crate::gl::active() {
        // GL 1.5 spec 5.4: copy pixel bytes respecting current unpack state at list compile time.
        if list::compiling() {
            let data: Option<std::sync::Arc<[u8]>> = if w > 0 && h > 0 {
                crate::gl::exports::snapshot_tex_rgba(
                    ctx, w as u32, h as u32, 1, format, ty, pixels,
                )
                .map(Into::into)
            } else {
                None
            };
            let saved = data.clone();
            if list::save(move |_| {
                if list::outside_begin_end() {
                    crate::gl::exports::tex_sub_image_rgba(
                        target,
                        level as u32,
                        x as u32,
                        y as u32,
                        w as u32,
                        h as u32,
                        saved.as_deref(),
                    );
                }
            }) {
                return;
            }
            if list::outside_begin_end() {
                crate::gl::exports::tex_sub_image_rgba(
                    target,
                    level as u32,
                    x as u32,
                    y as u32,
                    w as u32,
                    h as u32,
                    data.as_deref(),
                );
            }
            return;
        }
        if !list::outside_begin_end() {
            return;
        }
        crate::gl::exports::glTexSubImage2D(
            ctx,
            target as _,
            level as _,
            x as _,
            y as _,
            w as _,
            h as _,
            format as _,
            ty as _,
            pixels as _,
        );
        return;
    }
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::tex_sub_image(
            ctx,
            None,
            target,
            level,
            (x, y, 0),
            (w, h, 1),
            format,
            ty,
            pixels,
        );
    }

    upload(ctx, level, Some((x, y)), w, h, format, ty, pixels);
}

/// glCopyTexImage2D on the GL 1.x front (GL 1.1 spec 3.8.2): the framebuffer's rectangle at
/// (x, y) becomes the bound texture's image at `level`, as glTexImage2D would define it. A
/// target other than GL_TEXTURE_2D is GL_INVALID_ENUM; a bad level, internal format, border or
/// size GL_INVALID_VALUE (Mesa: main/teximage.c copytexture_error_check). Compiled into lists.
pub(super) fn copy_tex_image_2d(
    target: u32,
    level: i32,
    internal: i32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    border: i32,
) {
    // compat.rs::glCopyTexImage2D already handled list::save and outside_begin_end (K25).
    if target != GL_TEXTURE_2D {
        return list::error(list::GL_INVALID_ENUM);
    }
    let size_ok = |n: i32| (0..=MAX_TEXTURE_SIZE.saturating_add(2)).contains(&n);
    if !(0..MAX_LEVELS).contains(&level) || !(0..=1).contains(&border) {
        return list::error(list::GL_INVALID_VALUE);
    }
    // GL 1.1 spec 3.8.2: "internalformat may not be specified as 1, 2, 3, or 4" (unlike
    // glTexImage2D). Mesa: main/teximage.c copytexture_error_check, after level and border.
    if (1..=4).contains(&internal) {
        return list::error(list::GL_INVALID_ENUM);
    }
    let Some(base) = Base::of(internal) else {
        return list::error(list::GL_INVALID_VALUE);
    };
    if !size_ok(w) || !size_ok(h) {
        return list::error(list::GL_INVALID_VALUE);
    }
    if read_none() {
        return list::error(list::GL_INVALID_OPERATION);
    }
    let rgba = read_framebuffer(x, y, w, h);
    with(|g| {
        let name = g.bound;
        g.levels.lock().insert(
            (name, level),
            Level {
                w,
                h,
                border,
                internal,
                base,
            },
        );
    });
    upload_bytes(level, None, w, h, GL_RGBA, 1, Some(&rgba));
}

/// glCopyTexSubImage2D on the GL 1.x front (GL 1.1 spec 3.8.2): the framebuffer's rectangle at
/// (x, y) replaces the texels at (xoffset, yoffset) of the bound texture's image at `level`.
/// A target other than GL_TEXTURE_2D is GL_INVALID_ENUM; an image never defined
/// GL_INVALID_OPERATION; a negative size or a rectangle outside the image GL_INVALID_VALUE
/// (Mesa: main/teximage.c copytexsubimage_error_check). Compiled into lists.
pub(super) fn copy_tex_sub_image_2d(
    target: u32,
    level: i32,
    xoff: i32,
    yoff: i32,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
) {
    // compat.rs::glCopyTexSubImage2D already handled list::save and outside_begin_end (K25).
    if target != GL_TEXTURE_2D {
        return list::error(list::GL_INVALID_ENUM);
    }
    if !(0..MAX_LEVELS).contains(&level) {
        return list::error(list::GL_INVALID_VALUE);
    }
    let Some(l) = with(|g| g.levels.lock().get(&(g.bound, level)).copied()) else {
        return list::error(list::GL_INVALID_OPERATION);
    };
    // Offsets count from the border's corner (3.8.2: -b <= xoffset, xoffset + w <= w_t - b).
    let fits = |off: i32, n: i32, size: i32| {
        n >= 0
            && off >= l.border.wrapping_neg()
            && off.saturating_add(n) <= size.saturating_sub(l.border)
    };
    if !fits(xoff, w, l.w) || !fits(yoff, h, l.h) {
        return list::error(list::GL_INVALID_VALUE);
    }
    if read_none() {
        return list::error(list::GL_INVALID_OPERATION);
    }
    if w == 0 || h == 0 {
        return;
    }
    let rgba = read_framebuffer(x, y, w, h);
    let at = (xoff.saturating_add(l.border), yoff.saturating_add(l.border));
    upload_bytes(level, Some(at), w, h, GL_RGBA, 1, Some(&rgba));
}

/// The framebuffer's w x h rectangle at (x, y) as RGBA8 rows, bottom row first (GL's order, and
/// a texture's): the pixels outside the framebuffer, undefined in GL (3.8.2), are zero. The
/// sizes are at most MAX_TEXTURE_SIZE + 2 (checked by the callers).
fn read_framebuffer(x: i32, y: i32, w: i32, h: i32) -> Vec<u8> {
    let (uw, uh) = (w.max(0) as usize, h.max(0) as usize);
    let mut rgba = vec![0u8; uw.saturating_mul(uh).saturating_mul(4)];
    with(|g| {
        g.flush();
        let fb = (i64::from(g.r.width), i64::from(g.r.height));
        let Some(c) = super::pack::clip(x.into(), y.into(), w.into(), h.into(), fb) else {
            return;
        };
        let (Ok(cx), Ok(cy), Ok(cw), Ok(ch)) = (
            i32::try_from(c.x),
            i32::try_from(c.y),
            i32::try_from(c.w),
            i32::try_from(c.h),
        ) else {
            return;
        };
        let row = c.w.saturating_mul(4).max(1);
        let mut part = vec![0u8; row.saturating_mul(c.h)];
        g.r.read_rect(cx, cy, cw, ch, &mut part);
        for r in 0..c.h {
            let lo = r.saturating_mul(row);
            let Some(src) = part.get(lo..lo.saturating_add(row)) else {
                break;
            };
            let at =
                c.dy.saturating_add(r)
                    .saturating_mul(uw)
                    .saturating_add(c.dx)
                    .saturating_mul(4);
            if let Some(dst) = rgba.get_mut(at..) {
                dst.iter_mut().zip(src).for_each(|(d, &s)| *d = s);
            }
        }
    });
    rgba
}

// Mesa: mesa/main/texparam.c _mesa_TexParameteri
#[win32_derive::dllexport(nolock)]
pub fn glTexParameteri(_ctx: &mut Context, target: u32, pname: u32, value: i32) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::tex_parameter(
            None,
            target,
            pname,
            crate::opengl32_core::shared::TexParam::I(value),
        );
    }
    if list::save(move |c| glTexParameteri(c, target, pname, value)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glTexParameteri(_ctx, target as _, pname as _, value as _);
        return;
    }
    change(|g| {
        let name = g.bound;
        g.r.tex_parameter(name, pname, value)
    });
}

// Mesa: mesa/main/matrix.c _mesa_MatrixMode
#[win32_derive::dllexport(nolock)]
pub fn glMatrixMode(_ctx: &mut Context, mode: u32) {
    if list::save(move |c| glMatrixMode(c, mode)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glMatrixMode(_ctx, mode as _);
        return;
    }
    with(|g| g.matrices.set_mode(mode));
}

// Mesa: mesa/main/matrix.c _mesa_LoadIdentity
#[win32_derive::dllexport(nolock)]
pub fn glLoadIdentity(_ctx: &mut Context) {
    matrix_cmd(IDENTITY, true);
}

// Mesa: mesa/main/matrix.c _mesa_LoadMatrixf
#[win32_derive::dllexport(nolock)]
pub fn glLoadMatrixf(ctx: &mut Context, m: u32) {
    matrix_cmd(read_f32s(ctx, m), true);
}

// Mesa: mesa/main/matrix.c _mesa_PushMatrix
#[win32_derive::dllexport(nolock)]
pub fn glPushMatrix(_ctx: &mut Context) {
    if list::save(move |c| glPushMatrix(c)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glPushMatrix(_ctx);
        return;
    }
    with(|g| g.matrices.push());
}

// Mesa: mesa/main/matrix.c _mesa_PopMatrix
#[win32_derive::dllexport(nolock)]
pub fn glPopMatrix(_ctx: &mut Context) {
    if list::save(move |c| glPopMatrix(c)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glPopMatrix(_ctx);
        return;
    }
    change(|g| g.matrices.pop());
}

// Mesa: mesa/main/matrix.c _mesa_Translatef
#[win32_derive::dllexport(nolock)]
pub fn glTranslatef(_ctx: &mut Context, x: f32, y: f32, z: f32) {
    matrix_cmd(translation(x, y, z), false);
}

// Mesa: mesa/main/texparam.c _mesa_TexParameterf
#[win32_derive::dllexport(nolock)]
pub fn glTexParameterf(ctx: &mut Context, target: u32, pname: u32, value: f32) {
    if crate::gl::active() {
        if list::save(move |c| glTexParameterf(c, target, pname, value)) {
            return;
        }
        if !list::outside_begin_end() {
            return;
        }
        crate::gl::exports::glTexParameterf(ctx, target as _, pname as _, value as _);
        return;
    }
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::tex_parameter(
            None,
            target,
            pname,
            crate::opengl32_core::shared::TexParam::F(value),
        );
    }

    // glTexParameteri records it in a display list and checks glBegin/glEnd: recording it
    // here too would run it twice from a GL_COMPILE_AND_EXECUTE list.
    glTexParameteri(ctx, target, pname, value as i32);
}

// Mesa: mesa/main/matrix.c _mesa_MultMatrixf
#[win32_derive::dllexport(nolock)]
pub fn glMultMatrixf(ctx: &mut Context, m: u32) {
    matrix_cmd(read_f32s(ctx, m), false);
}

// Mesa: mesa/main/matrix.c _mesa_Frustum
#[win32_derive::dllexport(nolock)]
pub fn glFrustum(_ctx: &mut Context, l: f64, r: f64, b: f64, t: f64, n: f64, f: f64) {
    if list::save(move |c| glFrustum(c, l, r, b, t, n, f)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glFrustum(_ctx, l as _, r as _, b as _, t as _, n as _, f as _);
        return;
    }
    // GL 1.1 spec 2.9.2: GL_INVALID_VALUE (Mesa: main/matrix.c matrix_frustum).
    if n <= 0. || f <= 0. || n == f || l == r || t == b {
        return list::error(list::GL_INVALID_VALUE);
    }
    let m = [
        2. * n / (r - l),
        0.,
        0.,
        0.,
        0.,
        2. * n / (t - b),
        0.,
        0.,
        (r + l) / (r - l),
        (t + b) / (t - b),
        -(f + n) / (f - n),
        -1.,
        0.,
        0.,
        -2. * f * n / (f - n),
        0.,
    ]
    .map(|x| x as f32);
    change(|g| g.matrices.mult(&m));
}

// Mesa: mesa/main/matrix.c _mesa_Ortho
#[win32_derive::dllexport(nolock)]
pub fn glOrtho(_ctx: &mut Context, l: f64, r: f64, b: f64, t: f64, n: f64, f: f64) {
    if list::save(move |c| glOrtho(c, l, r, b, t, n, f)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glOrtho(_ctx, l as _, r as _, b as _, t as _, n as _, f as _);
        return;
    }
    // GL 1.1 spec 2.9.2: GL_INVALID_VALUE (Mesa: main/matrix.c matrix_ortho).
    if l == r || b == t || n == f {
        return list::error(list::GL_INVALID_VALUE);
    }
    let m = [
        2. / (r - l),
        0.,
        0.,
        0.,
        0.,
        2. / (t - b),
        0.,
        0.,
        0.,
        0.,
        -2. / (f - n),
        0.,
        -(r + l) / (r - l),
        -(t + b) / (t - b),
        -(f + n) / (f - n),
        1.,
    ]
    .map(|x| x as f32);
    change(|g| g.matrices.mult(&m));
}

// ---- State GLES shares: flush, then pass it on.

// Mesa: mesa/main/blend.c _mesa_BlendFunc
#[win32_derive::dllexport(nolock)]
pub fn glBlendFunc(_ctx: &mut Context, s: u32, d: u32) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::blend_func(s, d);
    }
    if list::save(move |c| glBlendFunc(c, s, d)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glBlendFunc(_ctx, s as _, d as _);
        return;
    }
    change(|g| unsafe {
        g.shadow.blend = (s, d);
        g.r.gl.blend_func(s, d)
    });
}

// Mesa: mesa/main/depth.c _mesa_DepthFunc
#[win32_derive::dllexport(nolock)]
pub fn glDepthFunc(_ctx: &mut Context, f: u32) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::depth_func(f);
    }
    if list::save(move |c| glDepthFunc(c, f)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glDepthFunc(_ctx, f as _);
        return;
    }
    change(|g| unsafe {
        g.shadow.depth_func = f;
        g.r.gl.depth_func(f)
    });
}

// Mesa: main/depth.c _mesa_DepthMask (the flag kept for glGet GL_DEPTH_WRITEMASK)
#[win32_derive::dllexport(nolock)]
pub fn glDepthMask(_ctx: &mut Context, m: u32) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::depth_mask(m != 0);
    }
    if list::save(move |c| glDepthMask(c, m)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glDepthMask(_ctx, m as _);
        return;
    }
    change(|g| {
        g.shadow.depth_mask = m != 0;
        unsafe { g.r.gl.depth_mask(m != 0) }
    });
}

// Mesa: mesa/main/viewport.c _mesa_DepthRange
#[win32_derive::dllexport(nolock)]
pub fn glDepthRange(_ctx: &mut Context, n: f64, f: f64) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::depth_range(n, f);
    }
    if list::save(move |c| glDepthRange(c, n, f)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glDepthRange(_ctx, n as _, f as _);
        return;
    }
    // Unreal Tournament's OpenGLDrv sets near > far; WebGL allows only near <= far (see
    // Gl::flip_depth).
    keep_depth_range(n, f);
    change(|g| unsafe {
        g.flip_depth = n > f;
        g.r.gl.depth_range_f32(n.min(f) as f32, n.max(f) as f32)
    });
}

// Mesa: mesa/main/polygon.c _mesa_PolygonOffset
#[win32_derive::dllexport(nolock)]
pub fn glPolygonOffset(_ctx: &mut Context, factor: f32, units: f32) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::polygon_offset(factor, units);
    }
    if list::save(move |c| glPolygonOffset(c, factor, units)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glPolygonOffset(_ctx, factor as _, units as _);
        return;
    }
    change(|g| unsafe {
        g.shadow.offset = (factor, units);
        g.r.gl.polygon_offset(factor, units)
    });
}

/// In the program's pixels, which may be drawn at a higher resolution (render.rs).
// Mesa: mesa/main/viewport.c _mesa_Viewport
#[win32_derive::dllexport(nolock)]
pub fn glViewport(_ctx: &mut Context, x: i32, y: i32, w: i32, h: i32) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::viewport(x, y, w, h);
    }
    if list::save(move |c| glViewport(c, x, y, w, h)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glViewport(_ctx, x as _, y as _, w as _, h as _);
        return;
    }
    // Negative sizes are GL_INVALID_VALUE (GL 1.1 spec 2.10.1).
    if w < 0 || h < 0 {
        return list::error(list::GL_INVALID_VALUE);
    }
    keep_viewport([x, y, w, h]);
    change(|g| g.r.viewport(x, y, w, h));
}

// Mesa: mesa/main/scissor.c _mesa_Scissor
#[win32_derive::dllexport(nolock)]
pub fn glScissor(_ctx: &mut Context, x: i32, y: i32, w: i32, h: i32) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::scissor(x, y, w, h);
    }
    if list::save(move |c| glScissor(c, x, y, w, h)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glScissor(_ctx, x as _, y as _, w as _, h as _);
        return;
    }
    change(|g| {
        g.shadow.scissor = Some([x, y, w, h]);
        g.r.scissor(x, y, w, h)
    });
}

// Mesa: mesa/main/polygon.c _mesa_CullFace
#[win32_derive::dllexport(nolock)]
pub fn glCullFace(_ctx: &mut Context, mode: u32) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::cull_face(mode);
    }
    if list::save(move |c| glCullFace(c, mode)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glCullFace(_ctx, mode as _);
        return;
    }
    // GL_FRONT, GL_BACK or GL_FRONT_AND_BACK, else GL_INVALID_ENUM (Mesa: main/polygon.c
    // _mesa_CullFace).
    if !matches!(mode, 0x0404 | 0x0405 | 0x0408) {
        return list::error(list::GL_INVALID_ENUM);
    }
    change(|g| unsafe {
        g.shadow.cull_mode = mode;
        g.r.gl.cull_face(mode)
    });
}

// Mesa: mesa/main/clear.c _mesa_ClearColor
#[win32_derive::dllexport(nolock)]
pub fn glClearColor(_ctx: &mut Context, r: f32, gr: f32, b: f32, a: f32) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::clear_color(r, gr, b, a);
    }
    if list::save(move |c| glClearColor(c, r, gr, b, a)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glClearColor(_ctx, r as _, gr as _, b as _, a as _);
        return;
    }
    change(|g| unsafe {
        g.shadow.clear_color = [r, gr, b, a].map(|c| c.clamp(0., 1.));
        g.r.gl.clear_color(r, gr, b, a)
    });
}

// Mesa: mesa/main/depth.c _mesa_ClearDepth
#[win32_derive::dllexport(nolock)]
pub fn glClearDepth(_ctx: &mut Context, d: f64) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::clear_depth(d);
    }
    if list::save(move |c| glClearDepth(c, d)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glClearDepth(_ctx, d as _);
        return;
    }
    change(|g| unsafe {
        g.shadow.clear_depth = d.clamp(0., 1.);
        g.r.gl.clear_depth_f32(d as f32)
    });
}

// Mesa: mesa/main/clear.c _mesa_Clear
#[win32_derive::dllexport(nolock)]
pub fn glClear(_ctx: &mut Context, mask: u32) {
    if crate::opengl32_core::active() {
        return crate::opengl32_core::shared::clear(_ctx, mask);
    }
    if list::save(move |c| glClear(c, mask)) {
        return;
    }
    if !list::outside_begin_end() {
        return;
    }
    if crate::gl::active() {
        crate::gl::exports::glClear(_ctx, mask as _);
        return;
    }
    // Only GL_RENDER clears (Mesa: main/clear.c _mesa_Clear, RenderMode != GL_RENDER returns).
    change(|g| {
        if g.legacy.rasterizes() {
            if mask & 0x4000 != 0 {
                // GL_COLOR_BUFFER_BIT
                super::pixelformat::note_draw();
            }
            unsafe { g.r.gl.clear(mask) }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn translate(x: f32, y: f32, z: f32) -> [f32; 16] {
        let mut m = IDENTITY;
        m[12..15].copy_from_slice(&[x, y, z]);
        m
    }

    #[test]
    fn texture_matrix_is_its_own() {
        let mut m = Matrices::default();
        m.mult(&translate(1., 2., 3.));
        let modelview = m.m[MODELVIEW];
        m.set_mode(GL_TEXTURE);
        *m.current() = IDENTITY;
        m.mult(&translate(0.5, 0.25, 0.));
        assert_eq!(m.m[MODELVIEW], modelview);
        assert_eq!(m.m[PROJECTION], IDENTITY);
        assert_eq!(transform_uv(m.texture().unwrap(), [1., 1.]), [1.5, 1.25]);
        // An unknown mode (GL_COLOR) leaves the texture matrix selected.
        m.set_mode(0x1800);
        *m.current() = IDENTITY;
        assert!(m.texture().is_none());
        assert_eq!(m.m[MODELVIEW], modelview);
        m.set_mode(GL_PROJECTION);
        *m.current() = translate(0., 0., 1.);
        assert_eq!(m.mvp(), mul(&translate(0., 0., 1.), &modelview));
    }

    #[test]
    fn matrix_stacks_per_mode() {
        let mut m = Matrices::default();
        m.mult(&translate(1., 0., 0.));
        m.push();
        m.set_mode(GL_TEXTURE);
        m.push();
        m.mult(&translate(0., 1., 0.));
        m.set_mode(GL_MODELVIEW);
        *m.current() = IDENTITY;
        m.set_mode(GL_TEXTURE);
        m.pop();
        assert_eq!(m.m[TEXTURE], IDENTITY);
        assert_eq!(m.m[MODELVIEW], IDENTITY);
        m.set_mode(GL_MODELVIEW);
        m.pop();
        assert_eq!(m.m[MODELVIEW], translate(1., 0., 0.));
        // Popping an empty stack keeps the matrix.
        m.pop();
        assert_eq!(m.m[MODELVIEW], translate(1., 0., 0.));
    }

    #[test]
    fn projective_texture_coordinates() {
        let mut m = IDENTITY;
        m[15] = 2.; // q = 2
        assert_eq!(transform_uv(&m, [1., 3.]), [0.5, 1.5]);
    }

    #[test]
    fn upload_bytes_leave_the_last_row_unpadded() {
        // RGB, 3 pixels wide: rows of 9 bytes padded to 12.
        assert_eq!(upload_len(3, 4, 3, 4), Some(12 * 3 + 9));
        assert_eq!(upload_len(3, 1, 3, 4), Some(9));
        assert_eq!(upload_len(4, 4, 4, 4), Some(64));
        assert_eq!(upload_len(5, 2, 1, 8), Some(8 + 5));
        assert_eq!(upload_len(0, 4, 4, 4), Some(0));
        assert_eq!(upload_len(4, 0, 4, 4), Some(0));
        assert_eq!(upload_len(-1, 4, 4, 4), Some(0));
        assert_eq!(upload_len(i32::MAX, i32::MAX, 16, 4), None);
    }
}

/// The GL 1.x front's state calls on a real GLES 3 context (EGL surfaceless, as native runs
/// use): each sets the driver's state, reads back as set (glGet*, glIsEnabled), and changes
/// what is drawn as GL 1.x says. Skipped when no EGL device is available.
#[cfg(all(test, not(target_family = "wasm")))]
mod state_tests {
    use super::*;
    use crate::opengl32 as gl;

    const SCRATCH: u32 = 0x4000;
    const GL_TRIANGLE_FAN: u32 = 6;
    const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
    const GL_STENCIL_BUFFER_BIT: u32 = 0x400;
    const GL_STENCIL_TEST: u32 = 0x0b90;
    const GL_CULL_FACE: u32 = 0x0b44;
    const GL_EQUAL: u32 = 0x0202;
    const GL_REPLACE: u32 = 0x1e01;
    const GL_CW: u32 = 0x0900;

    /// A test context and a 64x64 GL 1.x context current on this thread.
    fn setup() -> Option<Context> {
        let glc = match super::super::egl::create() {
            Ok(g) => g,
            Err(e) => {
                eprintln!("no EGL context, skipped: {e}");
                return None;
            }
        };
        let r = Renderer::new(glc, 64, 64).ok()?;
        GL.with_borrow_mut(|g| *g = Some(Gl::new(r)));
        Some(crate::test_util::context())
    }

    fn driver_i(pname: u32) -> i32 {
        with(|g| unsafe { g.r.gl.get_parameter_i32(pname) })
    }

    fn get_i(ctx: &mut Context, pname: u32, n: u32) -> Vec<i32> {
        gl::glGetIntegerv(ctx, pname, SCRATCH);
        (0..n)
            .map(|i| ctx.memory.read::<i32>(SCRATCH + 4 * i))
            .collect()
    }

    fn get_b(ctx: &mut Context, pname: u32, n: u32) -> Vec<u8> {
        gl::glGetBooleanv(ctx, pname, SCRATCH);
        (0..n).map(|i| ctx.memory.read::<u8>(SCRATCH + i)).collect()
    }

    /// Clear to black, then a white quad over the whole viewport, wound counter-clockwise
    /// (or clockwise), and the center pixel.
    fn draw(ctx: &mut Context, clockwise: bool) -> [u8; 4] {
        glClearColor(ctx, 0., 0., 0., 0.);
        glClear(ctx, GL_COLOR_BUFFER_BIT);
        quad(ctx, clockwise)
    }

    fn quad(ctx: &mut Context, clockwise: bool) -> [u8; 4] {
        glColor4f(ctx, 1., 1., 1., 1.);
        glBegin(ctx, GL_TRIANGLE_FAN);
        let mut corners = [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)];
        if clockwise {
            corners.reverse();
        }
        for (x, y) in corners {
            glVertex2f(ctx, x, y);
        }
        glEnd(ctx);
        let mut px = [0u8; 4];
        with(|g| {
            g.flush();
            g.r.read_rect(32, 32, 1, 1, &mut px)
        });
        px
    }

    #[test]
    fn color_mask() {
        let Some(mut ctx) = setup() else { return };
        assert_eq!(get_b(&mut ctx, 0x0c23, 4), [1, 1, 1, 1]);
        assert_eq!(draw(&mut ctx, false), [255, 255, 255, 255]);
        // Green off: the quad leaves it as cleared. (DX's OpenGlDrv: PF_Invisible.)
        glClearColor(&mut ctx, 0., 0., 0., 0.);
        glClear(&mut ctx, GL_COLOR_BUFFER_BIT);
        gl::glColorMask(&mut ctx, 1, 0, 1, 1);
        assert_eq!(quad(&mut ctx, false), [255, 0, 255, 255]);
        assert_eq!(get_b(&mut ctx, 0x0c23, 4), [1, 0, 1, 1]);
        let mut m = [0u8; 4];
        with(|g| unsafe {
            let mut v = [0i32; 4];
            g.r.gl.get_parameter_i32_slice(0x0c23, &mut v);
            m = v.map(|x| x as u8);
        });
        assert_eq!(m, [1, 0, 1, 1]);
        // Nothing written at all: glClear is masked too (GL 1.5 4.2.3).
        gl::glColorMask(&mut ctx, 0, 0, 0, 0);
        glClearColor(&mut ctx, 0., 1., 0., 1.);
        glClear(&mut ctx, GL_COLOR_BUFFER_BIT);
        assert_eq!(quad(&mut ctx, false), [255, 0, 255, 255]);
    }

    #[test]
    fn depth_mask() {
        let Some(mut ctx) = setup() else { return };
        assert_eq!(get_b(&mut ctx, 0x0b72, 1), [1]);
        glDepthMask(&mut ctx, 0);
        assert_eq!(get_b(&mut ctx, 0x0b72, 1), [0]);
        assert_eq!(driver_i(0x0b72), 0);
    }

    #[test]
    fn stencil_func_and_clear() {
        let Some(mut ctx) = setup() else { return };
        assert_eq!(get_i(&mut ctx, 0x0b92, 1), [GL_ALWAYS as i32]);
        assert_eq!(get_i(&mut ctx, 0x0b93, 1), [-1]);
        gl::glClearStencil(&mut ctx, 1);
        assert_eq!(get_i(&mut ctx, 0x0b91, 1), [1]);
        assert_eq!(driver_i(0x0b91), 1);
        glClear(&mut ctx, GL_STENCIL_BUFFER_BIT);
        glEnable(&mut ctx, GL_STENCIL_TEST);
        gl::glStencilFunc(&mut ctx, GL_EQUAL, 1, 0xff);
        assert_eq!(draw(&mut ctx, false), [255, 255, 255, 255]);
        gl::glStencilFunc(&mut ctx, GL_EQUAL, 0, 0xff);
        assert_eq!(draw(&mut ctx, false), [0, 0, 0, 0]);
        assert_eq!(get_i(&mut ctx, 0x0b92, 1), [GL_EQUAL as i32]);
        assert_eq!(get_i(&mut ctx, 0x0b97, 1), [0]);
        assert_eq!(get_i(&mut ctx, 0x0b93, 1), [0xff]);
        assert_eq!(driver_i(0x0b92), GL_EQUAL as i32);
        assert_eq!(driver_i(0x8800), GL_EQUAL as i32); // GL_STENCIL_BACK_FUNC
    }

    #[test]
    fn stencil_op_and_mask() {
        let Some(mut ctx) = setup() else { return };
        for pname in [0x0b94, 0x0b95, 0x0b96] {
            assert_eq!(get_i(&mut ctx, pname, 1), [GL_KEEP as i32]);
        }
        gl::glClearStencil(&mut ctx, 0);
        glClear(&mut ctx, GL_STENCIL_BUFFER_BIT);
        glEnable(&mut ctx, GL_STENCIL_TEST);
        // Write 2 where the quad passes, then draw only where the stencil is 2.
        gl::glStencilFunc(&mut ctx, GL_ALWAYS, 2, 0xff);
        gl::glStencilOp(&mut ctx, GL_KEEP, GL_KEEP, GL_REPLACE);
        assert_eq!(get_i(&mut ctx, 0x0b96, 1), [GL_REPLACE as i32]);
        assert_eq!(driver_i(0x0b96), GL_REPLACE as i32);
        draw(&mut ctx, false);
        gl::glStencilFunc(&mut ctx, GL_EQUAL, 2, 0xff);
        assert_eq!(draw(&mut ctx, false), [255, 255, 255, 255]);
        // A write mask of 0 keeps the stencil: replacing with 3 changes nothing.
        gl::glStencilMask(&mut ctx, 0);
        assert_eq!(get_i(&mut ctx, 0x0b98, 1), [0]);
        assert_eq!(driver_i(0x0b98), 0);
        gl::glStencilFunc(&mut ctx, GL_ALWAYS, 3, 0xff);
        draw(&mut ctx, false);
        gl::glStencilFunc(&mut ctx, GL_EQUAL, 2, 0xff);
        assert_eq!(draw(&mut ctx, false), [255, 255, 255, 255]);
    }

    /// The write masks hold for glClear too (GL 1.5 4.2.3; piglit's masked-clear, which can't
    /// read depth or stencil back here: WebGL2's readPixels has no depth or stencil formats).
    /// Judged by drawing: a quad at depth 0.5 under GL_LESS, and GL_EQUAL stencil tests.
    #[test]
    fn masked_depth_and_stencil_clears() {
        let Some(mut ctx) = setup() else { return };
        const GL_DEPTH_BUFFER_BIT: u32 = 0x100;
        const GL_DEPTH_TEST: u32 = 0x0b71;
        const GL_LESS: u32 = 0x0201;
        glEnable(&mut ctx, GL_DEPTH_TEST);
        glDepthFunc(&mut ctx, GL_LESS);
        // Depth cleared to 0, then a masked clear to 1: still 0, so 0.5 < 0 fails.
        glClearDepth(&mut ctx, 0.);
        glClear(&mut ctx, GL_DEPTH_BUFFER_BIT);
        glDepthMask(&mut ctx, 0);
        glClearDepth(&mut ctx, 1.);
        glClear(&mut ctx, GL_DEPTH_BUFFER_BIT);
        assert_eq!(draw(&mut ctx, false), [0, 0, 0, 0]);
        // Unmasked, the clear to 1 lands and the quad passes.
        glDepthMask(&mut ctx, 1);
        glClear(&mut ctx, GL_DEPTH_BUFFER_BIT);
        assert_eq!(draw(&mut ctx, false), [255, 255, 255, 255]);
        glDisable(&mut ctx, GL_DEPTH_TEST);
        // Stencil cleared to 0, then to ~0 through a mask of bit 1: 2.
        gl::glStencilMask(&mut ctx, !0);
        gl::glClearStencil(&mut ctx, 0);
        glClear(&mut ctx, GL_STENCIL_BUFFER_BIT);
        gl::glStencilMask(&mut ctx, 1 << 1);
        gl::glClearStencil(&mut ctx, -1);
        glClear(&mut ctx, GL_STENCIL_BUFFER_BIT);
        glEnable(&mut ctx, GL_STENCIL_TEST);
        gl::glStencilFunc(&mut ctx, GL_EQUAL, 2, 0xff);
        assert_eq!(draw(&mut ctx, false), [255, 255, 255, 255]);
        gl::glStencilFunc(&mut ctx, GL_EQUAL, 0xff, 0xff);
        assert_eq!(draw(&mut ctx, false), [0, 0, 0, 0]);
    }

    #[test]
    fn front_face() {
        let Some(mut ctx) = setup() else { return };
        assert_eq!(get_i(&mut ctx, 0x0b46, 1), [GL_CCW as i32]);
        glEnable(&mut ctx, GL_CULL_FACE); // back faces culled
        assert_eq!(draw(&mut ctx, false), [255, 255, 255, 255]);
        assert_eq!(draw(&mut ctx, true), [0, 0, 0, 0]);
        gl::glFrontFace(&mut ctx, GL_CW);
        assert_eq!(draw(&mut ctx, false), [0, 0, 0, 0]);
        assert_eq!(draw(&mut ctx, true), [255, 255, 255, 255]);
        assert_eq!(get_i(&mut ctx, 0x0b46, 1), [GL_CW as i32]);
        assert_eq!(driver_i(0x0b46), GL_CW as i32);
    }

    #[test]
    fn line_width() {
        let Some(mut ctx) = setup() else { return };
        assert_eq!(get_i(&mut ctx, 0x0b21, 1), [1]);
        gl::glLineWidth(&mut ctx, 2.5);
        gl::glGetFloatv(&mut ctx, 0x0b21, SCRATCH);
        assert_eq!(ctx.memory.read::<f32>(SCRATCH), 2.5);
        // GL_INVALID_VALUE: unchanged.
        gl::glLineWidth(&mut ctx, 0.);
        gl::glGetFloatv(&mut ctx, 0x0b21, SCRATCH);
        assert_eq!(ctx.memory.read::<f32>(SCRATCH), 2.5);
    }

    #[test]
    fn is_enabled() {
        let Some(mut ctx) = setup() else { return };
        assert_eq!(gl::glIsEnabled(&mut ctx, 0x0bd0), 1); // GL_DITHER starts on
        for cap in [
            GL_STENCIL_TEST,
            GL_CULL_FACE,
            GL_TEXTURE_2D,
            GL_ALPHA_TEST,
            GL_FOG,
        ] {
            assert_eq!(gl::glIsEnabled(&mut ctx, cap), 0, "{cap:#x}");
            glEnable(&mut ctx, cap);
            assert_eq!(gl::glIsEnabled(&mut ctx, cap), 1, "{cap:#x}");
            glDisable(&mut ctx, cap);
            assert_eq!(gl::glIsEnabled(&mut ctx, cap), 0, "{cap:#x}");
        }
        glEnable(&mut ctx, GL_STENCIL_TEST);
        assert!(with(|g| unsafe { g.r.gl.is_enabled(GL_STENCIL_TEST) }));
        glEnableClientState(&mut ctx, GL_VERTEX_ARRAY);
        assert_eq!(gl::glIsEnabled(&mut ctx, GL_VERTEX_ARRAY), 1);
        assert_eq!(get_b(&mut ctx, GL_STENCIL_TEST, 1), [0]); // not a glGet pname here
    }

    #[test]
    fn tex_parameter_f() {
        let Some(mut ctx) = setup() else { return };
        const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
        const GL_NEAREST: u32 = 0x2600;
        glBindTexture(&mut ctx, GL_TEXTURE_2D, 5);
        glTexParameterf(
            &mut ctx,
            GL_TEXTURE_2D,
            GL_TEXTURE_MIN_FILTER,
            GL_NEAREST as f32,
        );
        // tex_parameter left texture 5 bound.
        let got = with(|g| unsafe {
            g.r.gl
                .get_tex_parameter_i32(glow::TEXTURE_2D, GL_TEXTURE_MIN_FILTER)
        });
        assert_eq!(got, GL_NEAREST as i32);
    }

    #[test]
    fn hint() {
        let Some(mut ctx) = setup() else { return };
        const GL_PERSPECTIVE_CORRECTION_HINT: u32 = 0x0c50;
        const GL_NICEST: u32 = 0x1102;
        assert_eq!(
            get_i(&mut ctx, GL_PERSPECTIVE_CORRECTION_HINT, 1),
            [GL_DONT_CARE as i32]
        );
        gl::glHint(&mut ctx, GL_PERSPECTIVE_CORRECTION_HINT, GL_NICEST);
        assert_eq!(
            get_i(&mut ctx, GL_PERSPECTIVE_CORRECTION_HINT, 1),
            [GL_NICEST as i32]
        );
        assert_eq!(get_i(&mut ctx, 0x0c54, 1), [GL_DONT_CARE as i32]); // GL_FOG_HINT
    }
}
