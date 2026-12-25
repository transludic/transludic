// SPDX-License-Identifier: Apache-2.0 AND SGI-B-2.0
// `inverse` is SGI GLU's __gluInvertMatrixd (libutil/project.c, as Wine carries it in
// dlls/glu32/project.c), under the SGI Free Software License B, version 2.0; the rest is
// Apache-2.0. See NOTICE and doc/LICENSING.md.
// SGI GLU libutil/project.c:
//   Copyright (C) 1991-2000 Silicon Graphics, Inc. All Rights Reserved.
// The permission notice: LICENSES/SGI-B-2.0.txt (http://oss.sgi.com/projects/FreeB/).

//! GL 1.x-with-extensions state as a compatibility context keeps it: matrices and their
//! stacks, enables, blend/depth/stencil/raster state, texture units (bindings, environment,
//! texgen, current coordinates), client arrays and generic attributes, buffer bindings,
//! programs' environment parameters, pixel store. Nothing here draws.

pub type M4 = [f32; 16];

/// Column-major, as GL stores matrices.
pub const IDENTITY: M4 = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

/// Maximum matrix stack depths (GL 1.1 spec table 6.24).
pub const MAX_MODELVIEW_STACK_DEPTH: usize = 32;
pub const MAX_PROJECTION_STACK_DEPTH: usize = 16;
pub const MAX_TEXTURE_STACK_DEPTH: usize = 16;

/// a * b (column-major).
pub fn mul(a: &M4, b: &M4) -> M4 {
    let mut r = [0.0; 16];
    for c in 0..4 {
        for row in 0..4 {
            let mut s = 0.0;
            for k in 0..4 {
                s += a[k * 4 + row] * b[c * 4 + k];
            }
            r[c * 4 + row] = s;
        }
    }
    r
}

pub fn transpose(m: &M4) -> M4 {
    std::array::from_fn(|i| m[(i % 4) * 4 + i / 4])
}

/// Row `r` of a column-major matrix (the coefficients giving component r of M * v).
pub fn row(m: &M4, r: usize) -> [f32; 4] {
    [m[r], m[4 + r], m[8 + r], m[12 + r]]
}

// provenance: other-SGI-B-2.0 SGI GLU libutil/project.c, as in Wine dlls/glu32/project.c [__gluInvertMatrixd] (SGI-B-2.0)
pub fn inverse(m: &M4) -> M4 {
    let mut inv = [0.0f32; 16];
    inv[0] = m[5] * m[10] * m[15] - m[5] * m[11] * m[14] - m[9] * m[6] * m[15]
        + m[9] * m[7] * m[14]
        + m[13] * m[6] * m[11]
        - m[13] * m[7] * m[10];
    inv[4] = -m[4] * m[10] * m[15] + m[4] * m[11] * m[14] + m[8] * m[6] * m[15]
        - m[8] * m[7] * m[14]
        - m[12] * m[6] * m[11]
        + m[12] * m[7] * m[10];
    inv[8] = m[4] * m[9] * m[15] - m[4] * m[11] * m[13] - m[8] * m[5] * m[15]
        + m[8] * m[7] * m[13]
        + m[12] * m[5] * m[11]
        - m[12] * m[7] * m[9];
    inv[12] = -m[4] * m[9] * m[14] + m[4] * m[10] * m[13] + m[8] * m[5] * m[14]
        - m[8] * m[6] * m[13]
        - m[12] * m[5] * m[10]
        + m[12] * m[6] * m[9];
    inv[1] = -m[1] * m[10] * m[15] + m[1] * m[11] * m[14] + m[9] * m[2] * m[15]
        - m[9] * m[3] * m[14]
        - m[13] * m[2] * m[11]
        + m[13] * m[3] * m[10];
    inv[5] = m[0] * m[10] * m[15] - m[0] * m[11] * m[14] - m[8] * m[2] * m[15]
        + m[8] * m[3] * m[14]
        + m[12] * m[2] * m[11]
        - m[12] * m[3] * m[10];
    inv[9] = -m[0] * m[9] * m[15] + m[0] * m[11] * m[13] + m[8] * m[1] * m[15]
        - m[8] * m[3] * m[13]
        - m[12] * m[1] * m[11]
        + m[12] * m[3] * m[9];
    inv[13] = m[0] * m[9] * m[14] - m[0] * m[10] * m[13] - m[8] * m[1] * m[14]
        + m[8] * m[2] * m[13]
        + m[12] * m[1] * m[10]
        - m[12] * m[2] * m[9];
    inv[2] = m[1] * m[6] * m[15] - m[1] * m[7] * m[14] - m[5] * m[2] * m[15]
        + m[5] * m[3] * m[14]
        + m[13] * m[2] * m[7]
        - m[13] * m[3] * m[6];
    inv[6] = -m[0] * m[6] * m[15] + m[0] * m[7] * m[14] + m[4] * m[2] * m[15]
        - m[4] * m[3] * m[14]
        - m[12] * m[2] * m[7]
        + m[12] * m[3] * m[6];
    inv[10] = m[0] * m[5] * m[15] - m[0] * m[7] * m[13] - m[4] * m[1] * m[15]
        + m[4] * m[3] * m[13]
        + m[12] * m[1] * m[7]
        - m[12] * m[3] * m[5];
    inv[14] = -m[0] * m[5] * m[14] + m[0] * m[6] * m[13] + m[4] * m[1] * m[14]
        - m[4] * m[2] * m[13]
        - m[12] * m[1] * m[6]
        + m[12] * m[2] * m[5];
    inv[3] = -m[1] * m[6] * m[11] + m[1] * m[7] * m[10] + m[5] * m[2] * m[11]
        - m[5] * m[3] * m[10]
        - m[9] * m[2] * m[7]
        + m[9] * m[3] * m[6];
    inv[7] = m[0] * m[6] * m[11] - m[0] * m[7] * m[10] - m[4] * m[2] * m[11]
        + m[4] * m[3] * m[10]
        + m[8] * m[2] * m[7]
        - m[8] * m[3] * m[6];
    inv[11] = -m[0] * m[5] * m[11] + m[0] * m[7] * m[9] + m[4] * m[1] * m[11]
        - m[4] * m[3] * m[9]
        - m[8] * m[1] * m[7]
        + m[8] * m[3] * m[5];
    inv[15] = m[0] * m[5] * m[10] - m[0] * m[6] * m[9] - m[4] * m[1] * m[10]
        + m[4] * m[2] * m[9]
        + m[8] * m[1] * m[6]
        - m[8] * m[2] * m[5];
    let det = m[0] * inv[0] + m[1] * inv[4] + m[2] * inv[8] + m[3] * inv[12];
    if det == 0.0 {
        return IDENTITY;
    }
    inv.map(|v| v / det)
}

/// A client array (gl*Pointer, glVertexAttribPointerARB): its buffer (0: guest memory) is the
/// one bound to ARRAY_BUFFER when it was specified, `ptr` an offset into it then.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Array {
    pub enabled: bool,
    pub size: u32,
    pub ty: u32,
    pub normalized: bool,
    pub stride: u32,
    pub ptr: u32,
    pub buffer: u32,
}

impl Array {
    pub fn type_size(&self) -> u32 {
        match self.ty {
            0x1400 | 0x1401 => 1,          // BYTE, UNSIGNED_BYTE
            0x1402 | 0x1403 | 0x140b => 2, // SHORT, UNSIGNED_SHORT, HALF_FLOAT
            0x140a => 8,                   // DOUBLE
            _ => 4,
        }
    }

    pub fn elem_size(&self) -> u32 {
        self.size * self.type_size()
    }

    pub fn stride(&self) -> u32 {
        if self.stride == 0 {
            self.elem_size()
        } else {
            self.stride
        }
    }
}

/// One face's stencil state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct StencilFace {
    pub func: u32,
    pub reference: i32,
    pub mask: u32,
    pub fail: u32,
    pub zfail: u32,
    pub zpass: u32,
    pub write_mask: u32,
}

impl Default for StencilFace {
    fn default() -> Self {
        StencilFace {
            func: 0x0207, // ALWAYS
            reference: 0,
            mask: !0,
            fail: 0x1E00, // KEEP
            zfail: 0x1E00,
            zpass: 0x1E00,
            write_mask: !0,
        }
    }
}

/// A texture unit's environment (glTexEnv).
#[derive(Clone, Copy, Debug)]
pub struct TexEnv {
    pub mode: u32,
    pub combine_rgb: u32,
    pub combine_alpha: u32,
    pub src_rgb: [u32; 3],
    pub src_alpha: [u32; 3],
    pub op_rgb: [u32; 3],
    pub op_alpha: [u32; 3],
    pub scale_rgb: f32,
    pub scale_alpha: f32,
    pub color: [f32; 4],
    pub lod_bias: f32,
}

impl Default for TexEnv {
    fn default() -> Self {
        const TEXTURE: u32 = 0x1702;
        const PREVIOUS: u32 = 0x8578;
        const CONSTANT: u32 = 0x8576;
        const SRC_COLOR: u32 = 0x0300;
        const SRC_ALPHA: u32 = 0x0302;
        TexEnv {
            mode: 0x2100, // MODULATE
            combine_rgb: 0x2100,
            combine_alpha: 0x2100,
            src_rgb: [TEXTURE, PREVIOUS, CONSTANT],
            src_alpha: [TEXTURE, PREVIOUS, CONSTANT],
            op_rgb: [SRC_COLOR, SRC_COLOR, SRC_ALPHA],
            op_alpha: [SRC_ALPHA, SRC_ALPHA, SRC_ALPHA],
            scale_rgb: 1.0,
            scale_alpha: 1.0,
            color: [0.0; 4],
            lod_bias: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TexGen {
    pub enabled: bool,
    pub mode: u32,
    pub object: [f32; 4],
    /// Eye planes as GL keeps them: multiplied by the inverse modelview when specified.
    pub eye: [f32; 4],
}

#[derive(Clone, Debug)]
pub struct Unit {
    /// Bound texture names: 2D, cube map, 3D.
    pub bound: [u32; 3],
    /// glEnable(TEXTURE_2D / CUBE_MAP / 3D).
    pub enabled: [bool; 3],
    pub env: TexEnv,
    pub texgen: [TexGen; 4],
    pub matrix: Vec<M4>,
    pub texcoord: [f32; 4],
}

impl Default for Unit {
    fn default() -> Self {
        let mut texgen = [TexGen::default(); 4];
        // Default planes: s = x, t = y.
        texgen[0].object = [1.0, 0.0, 0.0, 0.0];
        texgen[0].eye = [1.0, 0.0, 0.0, 0.0];
        texgen[1].object = [0.0, 1.0, 0.0, 0.0];
        texgen[1].eye = [0.0, 1.0, 0.0, 0.0];
        for g in &mut texgen {
            g.mode = 0x2400; // EYE_LINEAR
        }
        Unit {
            bound: [0; 3],
            enabled: [false; 3],
            env: TexEnv::default(),
            texgen,
            matrix: vec![IDENTITY],
            texcoord: [0.0, 0.0, 0.0, 1.0],
        }
    }
}

pub const UNITS: usize = 8;

pub struct GlState {
    pub matrix_mode: u32,
    pub modelview: Vec<M4>,
    pub projection: Vec<M4>,
    pub active: usize,
    pub client_active: usize,
    pub units: Vec<Unit>,
    // Enables.
    pub blend: bool,
    pub depth_test: bool,
    pub cull: bool,
    pub alpha_test: bool,
    pub fog: bool,
    pub scissor_test: bool,
    pub stencil_test: bool,
    pub stencil_two_side: bool,
    pub offset_fill: bool,
    pub vertex_program: bool,
    pub fragment_program: bool,
    pub depth_bounds_test: bool,
    /// The enables not modelled (lighting, fog, dither, ...), for glIsEnabled.
    pub other_caps: std::collections::HashSet<u32>,
    // State.
    pub blend_src: [u32; 2],
    pub blend_dst: [u32; 2],
    pub blend_eq: [u32; 2],
    pub blend_color: [f32; 4],
    pub depth_func: u32,
    pub depth_mask: bool,
    pub depth_range: [f32; 2],
    pub color_mask: [bool; 4],
    pub cull_face: u32,
    pub front_face: u32,
    pub alpha_func: u32,
    pub alpha_ref: f32,
    pub fog_mode: u32,
    pub fog_density: f32,
    pub fog_start: f32,
    pub fog_end: f32,
    pub fog_color: [f32; 4],
    /// Eye-space user clip planes (GL_CLIP_PLANE0..5) and enable bitmask (GL 1.1 spec 2.11).
    pub clip_planes: [[f64; 4]; 6],
    pub clip_mask: u8,
    pub offset: [f32; 2],
    /// Front, back.
    pub stencil: [StencilFace; 2],
    /// glActiveStencilFaceEXT: 0 front, 1 back.
    pub stencil_face: usize,
    pub viewport: [i32; 4],
    pub scissor: [i32; 4],
    pub clear_color: [f32; 4],
    pub clear_depth: f32,
    pub clear_stencil: i32,
    pub polygon_mode: u32,
    /// GL_SMOOTH (0x1D01) or GL_FLAT (0x1D00) (GL 1.1 spec 2.13.7).
    pub shade_model: u32,
    // Current values.
    pub color: [f32; 4],
    pub normal: [f32; 3],
    pub attribs: [[f32; 4]; 16],
    // Arrays.
    pub vertex: Array,
    pub normal_array: Array,
    pub color_array: Array,
    pub texcoord: [Array; UNITS],
    pub generic: [Array; 16],
    pub array_buffer: u32,
    pub element_buffer: u32,
    // Programs.
    pub vp: u32,
    pub fp: u32,
    pub vp_env: Vec<[f32; 4]>,
    pub fp_env: Vec<[f32; 4]>,
    // Pixel store: unpack alignment, row length, skip pixels, skip rows; pack alignment.
    pub unpack: [i32; 4],
    pub unpack_swap_bytes: bool,
    pub pack_alignment: i32,
    // Raster position and pixel zoom (GL 1.1 spec 2.12, 3.6.4).
    pub raster_pos: [f32; 4],
    pub raster_valid: bool,
    pub raster_color: [f32; 4],
    pub raster_texcoord: [f32; 4],
    pub raster_distance: f32,
    pub pixel_zoom: [f32; 2],
    /// Server and client attribute stacks (glPushAttrib / glPushClientAttrib).
    pub attrib_stack: Vec<Box<super::attrib::SavedAttrib>>,
    pub client_attrib_stack: Vec<Box<super::attrib::SavedClientAttrib>>,
}

impl GlState {
    pub fn new(w: u32, h: u32) -> GlState {
        GlState {
            matrix_mode: 0x1700,
            modelview: vec![IDENTITY],
            projection: vec![IDENTITY],
            active: 0,
            client_active: 0,
            units: vec![Unit::default(); UNITS],
            blend: false,
            depth_test: false,
            cull: false,
            alpha_test: false,
            fog: false,
            scissor_test: false,
            stencil_test: false,
            stencil_two_side: false,
            offset_fill: false,
            vertex_program: false,
            fragment_program: false,
            depth_bounds_test: false,
            blend_src: [1, 1],
            blend_dst: [0, 0],
            blend_eq: [0x8006, 0x8006],
            blend_color: [0.0; 4],
            depth_func: 0x0201, // LESS
            depth_mask: true,
            depth_range: [0.0, 1.0],
            color_mask: [true; 4],
            cull_face: 0x0405,  // BACK
            front_face: 0x0901, // CCW
            alpha_func: 0x0207,
            alpha_ref: 0.0,
            fog_mode: 0x0800, // GL_EXP
            fog_density: 1.0,
            fog_start: 0.0,
            fog_end: 1.0,
            fog_color: [0.0; 4],
            clip_planes: [[0.0; 4]; 6],
            clip_mask: 0,
            offset: [0.0, 0.0],
            stencil: [StencilFace::default(); 2],
            stencil_face: 0,
            other_caps: [0x0BD0, 0x809D].into(), // DITHER and MULTISAMPLE start enabled
            viewport: [0, 0, w as i32, h as i32],
            scissor: [0, 0, w as i32, h as i32],
            clear_color: [0.0; 4],
            clear_depth: 1.0,
            clear_stencil: 0,
            polygon_mode: 0x1B02,
            shade_model: 0x1D01, // GL_SMOOTH
            color: [1.0; 4],
            normal: [0.0, 0.0, 1.0],
            attribs: [[0.0, 0.0, 0.0, 1.0]; 16],
            vertex: Array::default(),
            normal_array: Array::default(),
            color_array: Array::default(),
            texcoord: [Array::default(); UNITS],
            generic: [Array::default(); 16],
            array_buffer: 0,
            element_buffer: 0,
            vp: 0,
            fp: 0,
            vp_env: vec![[0.0; 4]; 256],
            fp_env: vec![[0.0; 4]; 256],
            unpack: [4, 0, 0, 0],
            unpack_swap_bytes: false,
            pack_alignment: 4,
            raster_pos: [0.0, 0.0, 0.0, 1.0],
            raster_valid: true,
            raster_color: [1.0; 4],
            raster_texcoord: [0.0, 0.0, 0.0, 1.0],
            raster_distance: 0.0,
            pixel_zoom: [1.0, 1.0],
            attrib_stack: Vec::new(),
            client_attrib_stack: Vec::new(),
        }
    }

    /// Maximum depth of the matrix stack glMatrixMode selects (GL 1.1 spec table 6.24).
    pub fn max_stack_depth(&self) -> usize {
        match self.matrix_mode {
            0x1701 => MAX_PROJECTION_STACK_DEPTH,
            0x1702 => MAX_TEXTURE_STACK_DEPTH,
            _ => MAX_MODELVIEW_STACK_DEPTH,
        }
    }

    /// The matrix stack glMatrixMode selects.
    pub fn stack(&mut self) -> &mut Vec<M4> {
        match self.matrix_mode {
            0x1701 => &mut self.projection,
            0x1702 => &mut self.units[self.active].matrix,
            _ => &mut self.modelview,
        }
    }

    pub fn top(&mut self) -> &mut M4 {
        self.stack().last_mut().unwrap()
    }

    pub fn mv(&self) -> &M4 {
        self.modelview.last().unwrap()
    }

    pub fn proj(&self) -> &M4 {
        self.projection.last().unwrap()
    }
}
