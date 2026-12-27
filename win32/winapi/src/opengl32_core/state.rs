//! The OpenGL 4.6 core-profile state, kept on the program's side, and its mapping onto GLES 3.0
//! (WebGL2): the one backend opengl32's renderer drives (glow natively, the page's WebGL2 in the
//! browser, see opengl32/remote.rs).
//!
//! - **Names** are the program's; each object keeps its backend object.
//! - **DSA** (glCreate*, glNamed*, glTexture*, glVertexArray*) works by binding to edit: textures
//!   on a scratch unit no program samples (SCRATCH_UNIT), buffers on COPY_WRITE_BUFFER (index
//!   buffers on ELEMENT_ARRAY_BUFFER with no vertex array bound), framebuffers on
//!   DRAW_FRAMEBUFFER. The bindings the program sees are kept here and put back lazily, before
//!   the draws, clears and blits that depend on them (`prepare`).
//! - **Buffers** keep a copy of their contents. WebGL2 fixes a buffer's type at its first binding
//!   (index data or other data, spec 5.1), but DSA fills a buffer before its use is known, so the
//!   backend buffer is made at first use, from the copy, as the kind that use needs (both kinds if
//!   it is used both ways). Mapping (glMapNamedBufferRange) hands out guest memory and uploads
//!   what was written at unmap (or at each draw, for persistent mappings).
//! - **Vertex formats** follow GL 4.3's model (formats, binding points, buffers): emitted as
//!   vertexAttrib(I)Pointer at draw time, only where they changed.
//! - **Shaders** are translated to GLSL ES 3.00 (glsl.rs) at glCompileShader. Uniform locations,
//!   attribute locations and block indices are answered from the translation (no waiting for the
//!   page); layout(binding=) becomes glUniform1i/glUniformBlockBinding after linking.
//! - **Framebuffer 0** is renderer's offscreen framebuffer (frames are shown from it at
//!   SwapBuffers); viewports and scissor boxes on it are scaled like the GL 1.x path's.

#![allow(clippy::too_many_arguments)]

use super::glsl::{self, Stage, Translated};
use crate::Context;
use crate::opengl32::render::{Gl, Renderer};
#[cfg(not(target_family = "wasm"))]
use glow::HasContext;
use std::collections::{BTreeSet, HashMap, HashSet};

#[cfg(target_family = "wasm")]
use crate::opengl32::remote::{
    Buffer, Framebuffer, Handle as Sampler, Program, Renderbuffer, Shader, Texture,
    UniformLocation, VertexArray,
};
#[cfg(not(target_family = "wasm"))]
use glow::{
    Buffer, Framebuffer, Program, Renderbuffer, Sampler, Shader, Texture, UniformLocation,
    VertexArray,
};

// ---- Enums used here.
pub const ARRAY_BUFFER: u32 = 0x8892;
pub const ELEMENT_ARRAY_BUFFER: u32 = 0x8893;
pub const UNIFORM_BUFFER: u32 = 0x8a11;
pub const PIXEL_UNPACK_BUFFER: u32 = 0x88ec;
pub const PIXEL_PACK_BUFFER: u32 = 0x88eb;
pub const COPY_WRITE_BUFFER: u32 = 0x8f37;
pub const TEXTURE_2D: u32 = 0x0de1;
pub const TEXTURE_3D: u32 = 0x806f;
pub const TEXTURE_2D_ARRAY: u32 = 0x8c1a;
pub const TEXTURE_CUBE_MAP: u32 = 0x8513;
pub const TEXTURE0: u32 = 0x84c0;
pub const FRAMEBUFFER: u32 = 0x8d40;
pub const READ_FRAMEBUFFER: u32 = 0x8ca8;
pub const DRAW_FRAMEBUFFER: u32 = 0x8ca9;
pub const RENDERBUFFER: u32 = 0x8d41;
pub const COLOR_ATTACHMENT0: u32 = 0x8ce0;
pub const COLOR: u32 = 0x1800;
pub const FLOAT: u32 = 0x1406;
pub const UNSIGNED_BYTE: u32 = 0x1401;
const VERTEX_SHADER: u32 = 0x8b31;
const FRAGMENT_SHADER: u32 = 0x8b30;
const STATIC_DRAW: u32 = 0x88e4;
const DYNAMIC_DRAW: u32 = 0x88e8;
const UNPACK_ALIGNMENT: u32 = 0x0cf5;

/// The texture unit DSA edits textures on: past what we report as MAX_COMBINED_TEXTURE_IMAGE_UNITS
/// (31) and within WebGL2's minimum of 32, so no program samples it.
const SCRATCH_UNIT: u32 = 31;
pub const MAX_ATTRIBS: usize = 16;

/// Log a warning once per message.
pub fn warn_once(msg: String) {
    thread_local! {
        static SEEN: std::cell::RefCell<HashSet<String>> = Default::default();
    }
    SEEN.with_borrow_mut(|s| {
        if s.insert(msg.clone()) {
            log::warn!("OpenGL core: {msg}");
        }
    });
}

/// Which backend buffer a use needs (WebGL2 buffer types).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Data,
    Index,
}

pub struct Mapping {
    pub offset: u32,
    pub len: u32,
    pub access: u32,
}

#[derive(Default)]
pub struct Buf {
    pub data: Vec<u8>,
    data_be: Option<Buffer>,
    index_be: Option<Buffer>,
    usage: u32,
    pub map: Option<Mapping>,
    /// Guest memory mappings are handed out from (the buffer's size), made at the first map.
    map_mem: u32,
    map_cap: u32,
}

impl Buf {
    /// glBufferData's new contents. A mapping of the old ones ends and nothing is taken from it
    /// (GL_ARB_vertex_buffer_object, BufferDataARB); its guest block stays for the next map, as
    /// after glUnmapBuffer.
    fn new_store(&mut self, data: Vec<u8>) {
        self.data = data;
        self.map = None;
    }

    /// The pointer `Core::map` handed out, 0 while the buffer isn't mapped.
    fn mapped_at(&self) -> u32 {
        self.map
            .as_ref()
            .map_or(0, |m| self.map_mem.wrapping_add(m.offset))
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct Attrib {
    pub enabled: bool,
    pub size: i32,
    pub ty: u32,
    pub normalized: bool,
    pub integer: bool,
    pub offset: u32,
    pub binding: u32,
}

impl Default for Attrib {
    fn default() -> Self {
        Attrib {
            enabled: false,
            size: 4,
            ty: FLOAT,
            normalized: false,
            integer: false,
            offset: 0,
            binding: 0,
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq)]
pub struct Binding {
    pub buffer: u32,
    pub offset: u32,
    pub stride: i32,
    pub divisor: u32,
}

/// An attribute as last given to the backend.
#[derive(Clone, Copy, PartialEq)]
struct Emitted {
    enabled: bool,
    buffer: Option<Buffer>,
    attrib: Attrib,
    stride: i32,
    offset: u32,
    divisor: u32,
}

pub struct Vao {
    be: Option<VertexArray>,
    pub attribs: [Attrib; MAX_ATTRIBS],
    pub bindings: [Binding; MAX_ATTRIBS],
    pub element: u32,
    emitted: [Option<Emitted>; MAX_ATTRIBS],
    emitted_element: Option<Option<Buffer>>,
}

impl Vao {
    fn new(be: Option<VertexArray>) -> Self {
        Vao {
            be,
            attribs: std::array::from_fn(|i| Attrib {
                binding: i as u32,
                ..Default::default()
            }),
            bindings: [Binding::default(); MAX_ATTRIBS],
            element: 0,
            emitted: [None; MAX_ATTRIBS],
            emitted_element: None,
        }
    }
}

pub struct Tex {
    be: Texture,
    pub target: u32,
    pub ifmt: u32,
    /// Level 0's size as the program gave it.
    pub size: (i32, i32, i32),
    /// Level 0's width and height in the backend. Smaller than `size` for a texture stored
    /// reduced (host_texture.rs: an image kept smaller than the program was told): the
    /// program's coordinates are normalized, so sampling is unaffected, and its uploads are
    /// resampled to this size.
    pub store: (i32, i32),
    /// glTexStorage2D's level count, while the backend's storage is not made yet: it waits for
    /// the first use, which tells whether the texture is stored reduced (`materialize`).
    pub deferred: Option<i32>,
}

/// THESEUS_GL_TEXTURE_LIMIT=<n>: the largest texture side the device takes (a page passes its
/// context's MAX_TEXTURE_SIZE), when that is less than the MAX_TEXTURE_SIZE the program was
/// given: larger 2D textures are stored reduced to it. None set: no limit.
pub fn texture_limit() -> i32 {
    static LIMIT: std::sync::OnceLock<i32> = std::sync::OnceLock::new();
    *LIMIT.get_or_init(|| {
        host::env_var("THESEUS_GL_TEXTURE_LIMIT")
            .and_then(|v| v.parse().ok())
            .filter(|&n| n >= 64)
            .unwrap_or(i32::MAX)
    })
}

/// Log the largest texture dimension the backend was asked for, as it grows.
pub fn note_texture_size(w: i32, h: i32) {
    use std::sync::atomic::{AtomicI32, Ordering};
    static MAX: AtomicI32 = AtomicI32::new(0);
    let m = w.max(h);
    if MAX.fetch_max(m, Ordering::Relaxed) < m {
        log::info!("largest backend texture so far: {w}x{h}");
    }
}

#[derive(Default)]
pub struct Fb {
    be: Option<Framebuffer>,
    /// Texture names at the color attachments (for integer formats, which glClear can't clear).
    pub color: [u32; 8],
    /// What is attached, by attachment point (DEPTH_STENCIL_ATTACHMENT as both DEPTH_ and
    /// STENCIL_ATTACHMENT), for glCheckFramebufferStatus.
    attachments: HashMap<u32, Attached>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Attached {
    /// A texture and its mip level.
    Tex(u32, i32),
    Rb(u32),
}

const DEPTH_ATTACHMENT: u32 = 0x8d00;
const STENCIL_ATTACHMENT: u32 = 0x8d20;
const DEPTH_STENCIL_ATTACHMENT: u32 = 0x821a;
pub const FRAMEBUFFER_COMPLETE: u32 = 0x8cd5;
const FRAMEBUFFER_INCOMPLETE_ATTACHMENT: u32 = 0x8cd6;
const FRAMEBUFFER_INCOMPLETE_MISSING_ATTACHMENT: u32 = 0x8cd7;

/// Whether WebGL2 can draw into a sized format at this attachment point. Formats not known to be
/// unrenderable count as renderable (natively, a disagreement with the driver is logged). Float
/// formats are color-renderable: the page enables EXT_color_buffer_float (GLES 3.2 has them).
fn renderable(attachment: u32, ifmt: u32) -> bool {
    const DEPTH: [u32; 3] = [0x81a5, 0x81a6, 0x8cac]; // DEPTH_COMPONENT16, 24, 32F
    const DEPTH_STENCIL: [u32; 2] = [0x88f0, 0x8cad]; // DEPTH24_STENCIL8, DEPTH32F_STENCIL8
    const STENCIL_INDEX8: u32 = 0x8d48;
    match attachment {
        DEPTH_ATTACHMENT => DEPTH.contains(&ifmt) || DEPTH_STENCIL.contains(&ifmt),
        STENCIL_ATTACHMENT => DEPTH_STENCIL.contains(&ifmt) || ifmt == STENCIL_INDEX8,
        _ => {
            !(DEPTH.contains(&ifmt) || DEPTH_STENCIL.contains(&ifmt) || ifmt == STENCIL_INDEX8)
                && !matches!(
                    ifmt,
                    // RGB32F RGB16F SRGB8 RGB9_E5, the SNORM formats, RGB integer formats
                    0x8815 | 0x881b | 0x8c41 | 0x8c3d | 0x8f94
                        ..=0x8f97 | 0x8d71 | 0x8d77 | 0x8d7d | 0x8d83 | 0x8d89 | 0x8d8f
                )
        }
    }
}

pub struct Sh {
    pub kind: u32,
    pub source: String,
    pub translated: Option<Translated>,
    pub ok: bool,
    pub compiled: bool,
    pub log: String,
    be: Option<Shader>,
    /// glDeleteShader while attached to a program: deleted when no program has it attached.
    pub delete_pending: bool,
}

pub struct Loc {
    be: Option<UniformLocation>,
}

pub struct Prog {
    be: Program,
    pub shaders: Vec<u32>,
    pub linked: bool,
    pub log: String,
    locs: Vec<Option<Loc>>,
    /// Uniform base names (and "name[0]") -> location; arrays take consecutive locations.
    pub uniforms: HashMap<String, (i32, u32)>,
    pub uniform_types: Vec<(String, u32, u32)>,
    /// Uniform blocks: name, binding, std140 size.
    pub blocks: Vec<(String, u32, u32)>,
    pub attribs: HashMap<String, u32>,
    bound_attribs: Vec<(String, u32)>,
    frag_locs: Vec<(String, u32)>,
    /// A fragment shader translated again for this program (glBindFragDataLocation).
    own_frag: Option<Shader>,
    /// Its vertex shader's glsl::FLIP_DEPTH_UNIFORM, and the value last set.
    flip_loc: Option<UniformLocation>,
    flip_sent: Option<bool>,
}

/// One face's stencil state (GL 3.3 core 4.1.4, initial values in table 6.21): function,
/// reference, value mask, the stencil-fail, depth-fail and depth-pass operations, write mask.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Stencil {
    pub func: u32,
    pub reference: i32,
    pub value_mask: u32,
    pub ops: [u32; 3],
    pub write_mask: u32,
}

impl Stencil {
    /// ALWAYS, 0, all ones, KEEP KEEP KEEP, all ones.
    pub const INITIAL: Stencil = Stencil {
        func: 0x0207,
        reference: 0,
        value_mask: !0,
        ops: [0x1e00; 3],
        write_mask: !0,
    };
}

pub struct Core {
    next: u32,
    pub buffers: HashMap<u32, Buf>,
    pub textures: HashMap<u32, Tex>,
    samplers: HashMap<u32, Sampler>,
    pub fbs: HashMap<u32, Fb>,
    rbs: HashMap<u32, Renderbuffer>,
    /// Renderbuffer storage: sized format, width, height.
    rb_storage: HashMap<u32, (u32, i32, i32)>,
    /// Textures whose backend storage is not made yet (Tex::deferred).
    deferred: u32,
    pub vaos: HashMap<u32, Vao>,
    pub shaders: HashMap<u32, Sh>,
    pub programs: HashMap<u32, Prog>,
    // What the program has bound.
    pub program: u32,
    pub vao: u32,
    pub active_unit: u32,
    pub unit_tex: HashMap<(u32, u32), u32>,
    pub unit_sampler: HashMap<u32, u32>,
    pub bound: HashMap<u32, u32>,
    pub indexed: HashMap<(u32, u32), u32>,
    pub draw_fb: u32,
    pub read_fb: u32,
    pub rb: u32,
    pub viewport: [i32; 4],
    pub scissor: [i32; 4],
    pub caps: HashSet<u32>,
    pub unpack: [i32; 6],
    pub pack_alignment: i32,
    pub clear_color: [f32; 4],
    pub clear_depth: f32,
    pub blend: [u32; 6],
    pub depth_func: u32,
    pub depth_mask: bool,
    pub color_mask: [bool; 4],
    pub cull_face: u32,
    pub front_face: u32,
    /// Front and back stencil state, glClearStencil, glPolygonOffset (factor, units),
    /// glLineWidth and glBlendColor as the program set them: kept to set them again after the
    /// GL 1.x front drew (`retake`).
    pub stencil: [Stencil; 2],
    pub clear_stencil: i32,
    pub polygon_offset: [f32; 2],
    pub line_width: f32,
    pub blend_color: [f32; 4],
    /// glDepthRange as the program set it. Near > far, which WebGL refuses, is given to the
    /// backend the right way round, with clip-space z negated by the vertex shaders
    /// (glsl::FLIP_DEPTH_UNIFORM): that maps depth the same way.
    pub depth_range: [f32; 2],
    pub flip_depth: bool,
    /// The guest strings handed out (glGetString, glGetStringi), by key.
    pub strings: HashMap<(u32, u32), u32>,
    // What the backend has bound (None: unknown).
    be_program: Option<u32>,
    be_vao: Option<u32>,
    be_unit: Option<u32>,
    be_draw_fb: Option<u32>,
    be_read_fb: Option<u32>,
    be_viewport_default: Option<bool>,
    /// Buffers mapped with MAP_PERSISTENT_BIT: uploaded from guest memory before each draw.
    persistent: BTreeSet<u32>,
}

/// Sized internal formats as GLES takes them: the format and type to upload with, bytes per
/// pixel, and whether it's an integer format. (Khronos, OpenGL ES 3.0 glTexImage2D, the table of
/// sized internal formats.)
pub fn es_format(ifmt: u32) -> Option<(u32, u32, u32, bool)> {
    const RGBA: u32 = 0x1908;
    const RGB: u32 = 0x1907;
    const RG: u32 = 0x8227;
    const RED: u32 = 0x1903;
    const RED_INT: u32 = 0x8d94;
    const RG_INT: u32 = 0x8228;
    const RGBA_INT: u32 = 0x8d99;
    const UB: u32 = UNSIGNED_BYTE;
    Some(match ifmt {
        0x8058 | 0x8c43 => (RGBA, UB, 4, false), // RGBA8, SRGB8_ALPHA8
        0x8051 | 0x8c41 => (RGB, UB, 3, false),  // RGB8, SRGB8
        0x822b => (RG, UB, 2, false),            // RG8
        0x8229 => (RED, UB, 1, false),           // R8
        0x8d62 => (RGB, 0x8363, 2, false),       // RGB565
        0x8056 => (RGBA, 0x8033, 2, false),      // RGBA4
        0x8057 => (RGBA, 0x8034, 2, false),      // RGB5_A1
        0x8f97 => (RGBA, 0x1400, 4, false),      // RGBA8_SNORM
        0x8f96 => (RGB, 0x1400, 3, false),       // RGB8_SNORM
        0x8f95 => (RG, 0x1400, 2, false),        // RG8_SNORM
        0x8f94 => (RED, 0x1400, 1, false),       // R8_SNORM
        0x8059 => (RGBA, 0x8368, 4, false),      // RGB10_A2
        0x8232 => (RED_INT, UB, 1, true),        // R8UI
        0x8231 => (RED_INT, 0x1400, 1, true),    // R8I
        0x8234 => (RED_INT, 0x1403, 2, true),    // R16UI
        0x8236 => (RED_INT, 0x1405, 4, true),    // R32UI
        0x8235 => (RED_INT, 0x1404, 4, true),    // R32I
        0x8238 => (RG_INT, UB, 2, true),         // RG8UI
        0x8d7c => (RGBA_INT, UB, 4, true),       // RGBA8UI
        0x8d70 => (RGBA_INT, 0x1405, 16, true),  // RGBA32UI
        0x822e => (RED, FLOAT, 4, false),        // R32F
        0x8230 => (RG, FLOAT, 8, false),         // RG32F
        0x8815 => (RGB, FLOAT, 12, false),       // RGB32F
        0x8814 => (RGBA, FLOAT, 16, false),      // RGBA32F
        0x822d => (RED, 0x140b, 2, false),       // R16F
        0x881a => (RGBA, 0x140b, 8, false),      // RGBA16F
        0x822f => (RG, 0x140b, 4, false),        // RG16F
        0x881b => (RGB, 0x140b, 6, false),       // RGB16F
        0x8c3a => (RGB, 0x140b, 6, false),       // R11F_G11F_B10F
        0x8c3d => (RGB, 0x140b, 6, false),       // RGB9_E5
        0x81a6 => (0x1902, 0x1405, 4, false),    // DEPTH_COMPONENT24
        0x81a5 => (0x1902, 0x1403, 2, false),    // DEPTH_COMPONENT16
        0x8cac => (0x1902, FLOAT, 4, false),     // DEPTH_COMPONENT32F
        0x88f0 => (0x84f9, 0x84fa, 4, false),    // DEPTH24_STENCIL8
        _ => return None,
    })
}

/// A sized format GLES has for one of glTexImage2D's internalformats: for an unsized one, and one
/// with the same components for those that only desktop GL has. Those of more than 8 bits get half
/// floats, which near 1 have 11 bits (R16: 8 bits).
pub fn sized(ifmt: u32) -> u32 {
    match ifmt {
        0x1908 | 4 => 0x8058,                        // RGBA -> RGBA8
        0x1907 | 3 => 0x8051,                        // RGB -> RGB8
        0x8227 | 2 => 0x822b,                        // RG -> RG8
        0x1903 | 1 => 0x8229,                        // RED -> R8
        0x1902 | 0x81a7 => 0x81a6,                   // DEPTH_COMPONENT(32) -> 24
        0x84f9 => 0x88f0,                            // DEPTH_STENCIL
        0x8c40 => 0x8c41,                            // SRGB -> SRGB8
        0x8c42 => 0x8c43,                            // SRGB_ALPHA
        0x805b => 0x881a,                            // RGBA16 (unorm, not in ES) -> RGBA16F
        0x805a | 0x8f9b => 0x881a,                   // RGBA12, RGBA16_SNORM
        0x8052 | 0x8053 | 0x8054 | 0x8f9a => 0x881b, // RGB10, RGB12, RGB16, RGB16_SNORM -> RGB16F
        0x822c | 0x8f99 => 0x822f,                   // RG16, RG16_SNORM -> RG16F
        0x8f98 => 0x822d,                            // R16_SNORM -> R16F
        0x2a10 | 0x804f | 0x8050 => 0x8d62,          // R3_G3_B2, RGB4, RGB5 -> RGB565
        0x8055 => 0x8056,                            // RGBA2 -> RGBA4
        0x8225 => 0x8229, // COMPRESSED_RED, of the implementation's choice: not compressed
        0x8226 => 0x822b, // COMPRESSED_RG
        0x84ed => 0x8051, // COMPRESSED_RGB
        0x84ee => 0x8058, // COMPRESSED_RGBA
        0x8c48 => 0x8c41, // COMPRESSED_SRGB
        0x8c49 => 0x8c43, // COMPRESSED_SRGB_ALPHA
        0x8229 | 0x822a => 0x8229, // R16 -> R8 (precision loss)
        f => f,
    }
}

/// Says that a texture of a sized format es_format doesn't know gets no levels.
pub fn no_format(ifmt: u32) {
    crate::faked::hit_dyn(
        "faked",
        "opengl32",
        &format!("a texture of format {ifmt:#x} in a core context: no GLES 3.0 format, no levels"),
    );
}

/// A client pixel layout: (channels, bytes per channel), or None (packed types: bytes per pixel
/// in .1 with 0 channels).
fn src_layout(format: u32, ty: u32) -> Option<(u32, u32)> {
    let channels = match format {
        0x1903 | 0x8d94 | 0x1902 | 0x1906 => 1, // RED(_INTEGER), DEPTH, ALPHA
        0x8227 | 0x8228 | 0x84f9 => 2,          // RG(_INTEGER), DEPTH_STENCIL (packed below)
        0x1907 | 0x80e0 | 0x8d98 => 3,          // RGB, BGR, RGB_INTEGER
        0x1908 | 0x80e1 | 0x8d99 | 0x8d9b => 4, // RGBA, BGRA, RGBA(BGRA)_INTEGER
        _ => return None,
    };
    let size = match ty {
        0x1400 | 0x1401 => 1,
        0x1402 | 0x1403 | 0x140b => 2,
        0x1404 | 0x1405 | 0x1406 => 4,
        // Packed: one value per pixel.
        // 8_8_8_8_REV, 8_8_8_8, 24_8, 2_10_10_10_REV
        0x8367 | 0x8035 | 0x84fa | 0x8368 => return Some((0, 4)),
        0x8363 | 0x8033 | 0x8034 => return Some((0, 2)),
        _ => return None,
    };
    Some((channels, size))
}

fn is_bgra(format: u32) -> bool {
    matches!(format, 0x80e0 | 0x80e1 | 0x8d9b)
}

/// Pixels of one format and type made into what a GLES texture of `ifmt` takes, or None.
fn convert(data: Vec<u8>, format: u32, ty: u32, ifmt: u32, n: usize) -> Option<Vec<u8>> {
    let (es_fmt, es_ty, es_bpp, integer) = es_format(ifmt)?;
    if format == es_fmt && ty == es_ty {
        return Some(data);
    }
    let (ch, size) = src_layout(format, ty)?;
    if ch == 0 {
        // UNSIGNED_INT_8_8_8_8(_REV) on a four-component format: one byte per component, the
        // first in the lowest byte of the word with _REV (as UNSIGNED_BYTE data), in the highest
        // without (each pixel's bytes reversed).
        if matches!(ty, 0x8035 | 0x8367) && src_layout(format, UNSIGNED_BYTE) == Some((4, 1)) {
            let mut data = data;
            if ty == 0x8035 {
                data.chunks_exact_mut(4).for_each(|px| px.reverse());
            }
            return convert(data, format, UNSIGNED_BYTE, ifmt, n);
        }
    }
    // Colours and depth of another type than the texture's are converted by value, and so is a
    // packed type whose components are in another order (24_8 has the depth and the stencil in one
    // word, and is copied).
    if !integer && (ty != es_ty || ch == 0) && ty != 0x84fa {
        return super::texels::by_value(&data, (format, ty), (es_fmt, es_ty), n);
    }
    if ch == 0 {
        return (size == es_bpp).then_some(data);
    }
    let es_ch = match src_layout(es_fmt, es_ty) {
        Some((c, _)) if c > 0 => c,
        _ => return (ch * size == es_bpp).then_some(data),
    };
    if size != es_bpp / es_ch.max(1) {
        // A different component type (e.g. floats into RGBA8): only when the bytes agree.
        warn_once(format!(
            "texture upload {format:#x}/{ty:#x} into {ifmt:#x}: component types differ"
        ));
        return (ch * size == es_bpp).then_some(data);
    }
    let (ch, es_ch, size) = (ch as usize, es_ch as usize, size as usize);
    let mut out = vec![0u8; n * es_ch * size];
    // A missing alpha is 1 in the component type.
    let one: Vec<u8> = match es_ty {
        _ if integer => 1u32.to_le_bytes()[..size].to_vec(),
        FLOAT => 1f32.to_le_bytes().to_vec(),
        0x140b => 0x3c00u16.to_le_bytes().to_vec(), // HALF_FLOAT
        0x1400 => vec![0x7f],                       // BYTE (signed normalized)
        _ => vec![0xff; size],                      // unsigned normalized
    };
    for p in 0..n {
        let src = &data[p * ch * size..][..ch * size];
        let dst = &mut out[p * es_ch * size..][..es_ch * size];
        for c in 0..es_ch {
            let sc = if is_bgra(format) && c < 3 && ch >= 3 {
                2 - c
            } else {
                c
            };
            if sc < ch {
                dst[c * size..][..size].copy_from_slice(&src[sc * size..][..size]);
            } else if c == 3 {
                dst[c * size..][..size].copy_from_slice(&one);
            }
        }
    }
    Some(out)
}

impl Core {
    pub fn new(r: &Renderer) -> Self {
        unsafe {
            #[cfg(target_family = "wasm")]
            r.gl.core_profile();
            // Uploads are packed here (the program's row length and alignment are applied
            // reading its memory).
            r.gl.pixel_store_i32(UNPACK_ALIGNMENT, 1);
        }
        let mut vaos = HashMap::new();
        vaos.insert(0, Vao::new(None));
        let mut fbs = HashMap::new();
        fbs.insert(0, Fb::default());
        let (w, h) = (r.width as i32, r.height as i32);
        Core {
            next: 1,
            buffers: HashMap::new(),
            textures: HashMap::new(),
            samplers: HashMap::new(),
            fbs,
            rbs: HashMap::new(),
            rb_storage: HashMap::new(),
            vaos,
            shaders: HashMap::new(),
            programs: HashMap::new(),
            program: 0,
            vao: 0,
            active_unit: 0,
            deferred: 0,
            unit_tex: HashMap::new(),
            unit_sampler: HashMap::new(),
            bound: HashMap::new(),
            indexed: HashMap::new(),
            draw_fb: 0,
            read_fb: 0,
            rb: 0,
            viewport: [0, 0, w, h],
            scissor: [0, 0, w, h],
            caps: HashSet::from([0x0bd0]), // DITHER
            unpack: [4, 0, 0, 0, 0, 0],
            pack_alignment: 4,
            clear_color: [0.; 4],
            clear_depth: 1.,
            blend: [1, 0, 1, 0, 0x8006, 0x8006], // ONE ZERO ONE ZERO ADD ADD
            depth_func: 0x0201,
            depth_mask: true,
            color_mask: [true; 4],
            cull_face: 0x0405,
            front_face: 0x0901,
            stencil: [Stencil::INITIAL; 2],
            clear_stencil: 0,
            polygon_offset: [0.; 2],
            line_width: 1.,
            blend_color: [0.; 4],
            depth_range: [0., 1.],
            flip_depth: false,
            strings: HashMap::new(),
            be_program: None,
            be_vao: None,
            be_unit: None,
            be_draw_fb: None,
            be_read_fb: None,
            be_viewport_default: None,
            persistent: BTreeSet::new(),
        }
    }

    pub fn name(&mut self) -> u32 {
        let n = self.next;
        self.next = self.next.wrapping_add(1).max(1);
        n
    }

    /// A glGen* name: one no object has, including a name the program bound without
    /// generating it (glBindBuffer/glBindTexture take any unused name; Mesa's
    /// _mesa_HashFindFreeKeyBlock never hands one in use out). Issue 0862.
    pub fn free_name(&mut self) -> u32 {
        loop {
            let n = self.name();
            let used = self.buffers.contains_key(&n)
                || self.textures.contains_key(&n)
                || self.vaos.contains_key(&n)
                || self.fbs.contains_key(&n)
                || self.rbs.contains_key(&n)
                || self.samplers.contains_key(&n);
            if !used {
                return n;
            }
        }
    }

    // ---- Buffers.

    pub fn new_buffer(&mut self) -> u32 {
        let n = self.free_name();
        self.buffers.insert(n, Buf::default());
        n
    }

    /// The backend buffer of `name` for a use of this kind, made (from the copy) if needed.
    fn be_buffer(&mut self, gl: &Gl, name: u32, kind: Kind) -> Option<Buffer> {
        let b = self.buffers.get_mut(&name)?;
        let slot = match kind {
            Kind::Data => &mut b.data_be,
            Kind::Index => &mut b.index_be,
        };
        if let Some(h) = *slot {
            return Some(h);
        }
        unsafe {
            let h = gl.create_buffer().ok()?;
            let usage = if b.usage == 0 { DYNAMIC_DRAW } else { b.usage };
            match kind {
                Kind::Data => {
                    gl.bind_buffer(ARRAY_BUFFER, Some(h));
                    gl.buffer_data_u8_slice(ARRAY_BUFFER, &b.data, usage);
                }
                Kind::Index => {
                    // Not into the bound vertex array's element binding.
                    gl.bind_vertex_array(None);
                    gl.bind_buffer(ELEMENT_ARRAY_BUFFER, Some(h));
                    gl.buffer_data_u8_slice(ELEMENT_ARRAY_BUFFER, &b.data, usage);
                }
            }
            *slot = Some(h);
            if kind == Kind::Index {
                self.element_bound_on_vao0();
            }
            Some(h)
        }
    }

    /// Send `data[offset..offset + len]` of a buffer's copy to its backend buffers (or all of it
    /// with `whole`, after the size changed).
    fn upload_buffer(&mut self, gl: &Gl, name: u32, offset: usize, len: usize, whole: bool) {
        let Some(b) = self.buffers.get(&name) else {
            return;
        };
        let usage = if b.usage == 0 { DYNAMIC_DRAW } else { b.usage };
        let end = (offset + len).min(b.data.len());
        if !whole && offset >= end {
            return;
        }
        unsafe {
            if let Some(h) = b.data_be {
                gl.bind_buffer(COPY_WRITE_BUFFER, Some(h));
                if whole {
                    gl.buffer_data_u8_slice(COPY_WRITE_BUFFER, &b.data, usage);
                } else {
                    gl.buffer_sub_data_u8_slice(
                        COPY_WRITE_BUFFER,
                        offset as i32,
                        &b.data[offset..end],
                    );
                }
            }
            if let Some(h) = b.index_be {
                gl.bind_vertex_array(None);
                gl.bind_buffer(ELEMENT_ARRAY_BUFFER, Some(h));
                if whole {
                    gl.buffer_data_u8_slice(ELEMENT_ARRAY_BUFFER, &b.data, usage);
                } else {
                    gl.buffer_sub_data_u8_slice(
                        ELEMENT_ARRAY_BUFFER,
                        offset as i32,
                        &b.data[offset..end],
                    );
                }
                self.element_bound_on_vao0();
            }
        }
    }

    /// An index buffer was bound with no vertex array bound: that changed the element binding of
    /// the backend's default vertex array, which is vertex array 0's, and unbound the program's.
    fn element_bound_on_vao0(&mut self) {
        self.be_vao = None;
        if let Some(v) = self.vaos.get_mut(&0) {
            v.emitted_element = None;
        }
    }

    /// glBufferData/glBufferStorage/glNamedBuffer{Data,Storage}.
    pub fn buffer_data(&mut self, gl: &Gl, name: u32, data: Vec<u8>, usage: u32) {
        let Some(b) = self.buffers.get_mut(&name) else {
            return warn_once(format!("buffer data for unknown buffer {name}"));
        };
        b.new_store(data);
        self.persistent.remove(&name);
        b.usage = match usage {
            0x88e0..=0x88ea => usage,
            // glBufferStorage flags: dynamic if the program will change it.
            f if f & (0x100 | 0x2) != 0 => DYNAMIC_DRAW, // DYNAMIC_STORAGE_BIT, MAP_WRITE_BIT
            _ => STATIC_DRAW,
        };
        self.upload_buffer(gl, name, 0, 0, true);
    }

    pub fn buffer_sub_data(&mut self, gl: &Gl, name: u32, offset: usize, data: &[u8]) {
        let Some(b) = self.buffers.get_mut(&name) else {
            return warn_once(format!("buffer sub data for unknown buffer {name}"));
        };
        let Some(dst) = b.data.get_mut(offset..offset + data.len()) else {
            return warn_once(format!("buffer {name}: sub data past its end"));
        };
        dst.copy_from_slice(data);
        self.upload_buffer(gl, name, offset, data.len(), false);
    }

    pub fn copy_buffer(&mut self, gl: &Gl, src: u32, dst: u32, so: usize, d_o: usize, n: usize) {
        let Some(bytes) = self.buffers.get(&src).and_then(|b| b.data.get(so..so + n)) else {
            return;
        };
        let bytes = bytes.to_vec();
        self.buffer_sub_data(gl, dst, d_o, &bytes);
    }

    /// Returns the deleted buffer's guest block (0 if it was never mapped), for the caller to
    /// free.
    #[must_use]
    pub fn delete_buffer(&mut self, gl: &Gl, name: u32) -> u32 {
        if let Some(b) = self.buffers.remove(&name) {
            unsafe {
                for h in [b.data_be, b.index_be].into_iter().flatten() {
                    gl.delete_buffer(h);
                }
            }
            self.persistent.remove(&name);
            return b.map_mem;
        }
        0
    }

    /// glMap(Named)BufferRange: guest memory holding the range (its current contents unless
    /// the program said they may be discarded).
    pub fn map(&mut self, ctx: &mut Context, name: u32, offset: u32, len: u32, access: u32) -> u32 {
        let Some(b) = self.buffers.get_mut(&name) else {
            return 0;
        };
        if offset as usize + len as usize > b.data.len() || b.map.is_some() {
            warn_once(format!("buffer {name}: bad map {offset}+{len}"));
            return 0;
        }
        let size = b.data.len() as u32;
        if b.map_cap < size {
            let heap = &crate::kernel32::lock().process_heap;
            if b.map_mem != 0 {
                heap.free(&mut ctx.memory, b.map_mem);
            }
            b.map_mem = heap.alloc(&mut ctx.memory, size.max(4));
            b.map_cap = size;
        }
        let addr = b.map_mem + offset;
        const INVALIDATE: u32 = 0x4 | 0x8;
        if access & INVALIDATE == 0 || access & 1 != 0 {
            // (offset..offset + len was checked against the buffer above, and the copy is the
            // heap's block of the buffer's size: a range outside either is a bug of ours, and
            // the map fails.)
            let src = b
                .data
                .get(offset as usize..)
                .and_then(|d| d.get(..len as usize));
            if !src.is_some_and(|src| crate::guest::write_bytes(&mut ctx.memory, addr, src)) {
                log::error!("buffer {name}: map copy {addr:#x}+{len:#x} isn't guest memory");
                return 0;
            }
        }
        b.map = Some(Mapping {
            offset,
            len,
            access,
        });
        if access & 0x40 != 0 {
            self.persistent.insert(name);
        }
        addr
    }

    /// Take what the program wrote into a mapped range (`offset`/`len` relative to the buffer).
    pub fn take_mapped(&mut self, ctx: &Context, gl: &Gl, name: u32, offset: u32, len: u32) {
        let Some(b) = self.buffers.get_mut(&name) else {
            return;
        };
        let (o, n) = (offset as usize, len as usize);
        if o + n > b.data.len() || b.map_mem == 0 {
            return;
        }
        // (The heap's copy, as big as the buffer: a range outside the guest memory is a bug of
        // ours, and nothing is taken.)
        let Some(src) = crate::guest::bytes(&ctx.memory, b.map_mem + offset, n) else {
            log::error!(
                "buffer {name}: mapped copy {:#x} isn't guest memory",
                b.map_mem
            );
            return;
        };
        let Some((lo, hi)) = changed_range(&b.data[o..o + n], src) else {
            return;
        };
        b.data[o + lo..o + hi].copy_from_slice(&src[lo..hi]);
        self.upload_buffer(gl, name, o + lo, hi - lo, false);
    }

    /// The pointer `map` handed out for the buffer, 0 while it isn't mapped; None without
    /// such a buffer.
    pub fn map_pointer(&self, name: u32) -> Option<u32> {
        self.buffers.get(&name).map(Buf::mapped_at)
    }

    pub fn unmap(&mut self, ctx: &Context, gl: &Gl, name: u32) -> bool {
        let Some(m) = self.buffers.get_mut(&name).and_then(|b| b.map.take()) else {
            return false;
        };
        self.persistent.remove(&name);
        // MAP_WRITE_BIT without MAP_FLUSH_EXPLICIT_BIT: everything mapped may have changed.
        if m.access & 0x2 != 0 && m.access & 0x10 == 0 {
            self.take_mapped(ctx, gl, name, m.offset, m.len);
        }
        true
    }

    pub fn flush_mapped(&mut self, ctx: &Context, gl: &Gl, name: u32, offset: u32, len: u32) {
        let Some(base) = self
            .buffers
            .get(&name)
            .and_then(|b| b.map.as_ref())
            .map(|m| m.offset)
        else {
            return;
        };
        self.take_mapped(ctx, gl, name, base + offset, len);
    }

    // ---- Vertex arrays.

    pub fn new_vao(&mut self, gl: &Gl) -> u32 {
        let n = self.free_name();
        let be = unsafe { gl.create_vertex_array().ok() };
        self.vaos.insert(n, Vao::new(be));
        n
    }

    pub fn delete_vao(&mut self, gl: &Gl, name: u32) {
        if name == 0 {
            return;
        }
        if let Some(v) = self.vaos.remove(&name) {
            if let Some(be) = v.be {
                unsafe { gl.delete_vertex_array(be) };
            }
            if self.vao == name {
                self.vao = 0;
            }
            self.be_vao = None;
        }
    }

    // ---- Textures.

    pub fn new_texture(&mut self, gl: &Gl, target: u32) -> u32 {
        let n = self.free_name();
        if let Ok(be) = unsafe { gl.create_texture() } {
            self.textures.insert(
                n,
                Tex {
                    be,
                    target,
                    ifmt: 0,
                    size: (0, 0, 0),
                    store: (0, 0),
                    deferred: None,
                },
            );
        }
        n
    }

    fn set_unit(&mut self, gl: &Gl, unit: u32) {
        if self.be_unit != Some(unit) {
            unsafe { gl.active_texture(TEXTURE0 + unit) };
            self.be_unit = Some(unit);
        }
    }

    /// Bind a texture for editing (on the scratch unit); its target.
    pub fn edit_texture(&mut self, gl: &Gl, name: u32) -> Option<u32> {
        let (be, target) = {
            let t = self.textures.get(&name)?;
            (t.be, if t.target == 0 { TEXTURE_2D } else { t.target })
        };
        self.set_unit(gl, SCRATCH_UNIT);
        unsafe { gl.bind_texture(target, Some(be)) };
        Some(target)
    }

    /// glBindTexture on a unit (glBindTextureUnit, or the active one).
    pub fn bind_texture(&mut self, gl: &Gl, unit: u32, target: Option<u32>, name: u32) {
        if name == 0 {
            let targets = match target {
                Some(t) => vec![t],
                None => vec![TEXTURE_2D, TEXTURE_3D, TEXTURE_2D_ARRAY, TEXTURE_CUBE_MAP],
            };
            self.set_unit(gl, unit);
            for t in targets {
                if self.unit_tex.remove(&(unit, t)).is_some() {
                    unsafe { gl.bind_texture(t, None) };
                }
            }
            return;
        }
        let Some(t) = self.textures.get_mut(&name) else {
            return warn_once(format!("bind of unknown texture {name}"));
        };
        if t.target == 0 {
            t.target = target.unwrap_or(TEXTURE_2D);
        }
        let (be, target) = (t.be, t.target);
        self.set_unit(gl, unit);
        unsafe { gl.bind_texture(target, Some(be)) };
        self.unit_tex.insert((unit, target), name);
    }

    pub fn delete_texture(&mut self, gl: &Gl, name: u32) {
        if let Some(t) = self.textures.remove(&name) {
            if t.deferred.is_some() {
                self.deferred -= 1;
            }
            unsafe { gl.delete_texture(t.be) };
            self.unit_tex.retain(|_, n| *n != name);
        }
    }

    pub fn tex_storage(
        &mut self,
        gl: &Gl,
        name: u32,
        levels: i32,
        ifmt: u32,
        w: i32,
        h: i32,
        d: i32,
    ) {
        let Some(target) = self.edit_texture(gl, name) else {
            return;
        };
        let ifmt = sized(ifmt);
        if es_format(ifmt).is_none() {
            no_format(ifmt);
        }
        // An image stored smaller than the program was told (host_texture.rs) may be about to
        // be uploaded to this texture: its storage is made at the first use, at the image's
        // size if that is the upload (tex_sub_image), at this size otherwise.
        let defer = target == TEXTURE_2D
            && d == 1
            && w > 0
            && h > 0
            && es_format(ifmt).is_some_and(|f| f.1 == UNSIGNED_BYTE && !f.3)
            && crate::host_texture::reduced_like(w as u32, h as u32);
        let t = self.textures.get_mut(&name).unwrap();
        if t.deferred.is_some() {
            return; // immutable storage, as in GL
        }
        (t.ifmt, t.size, t.store) = (ifmt, (w, h, d), (w, h));
        if defer {
            t.deferred = Some(levels);
            self.deferred += 1;
            return;
        }
        // A texture over the device's limit (THESEUS_GL_TEXTURE_LIMIT) is stored reduced to
        // it; the program's uploads are resampled (tex_sub_image).
        let limit = texture_limit();
        let (mut w, mut h, mut levels) = (w, h, levels);
        if (w > limit || h > limit) && target == TEXTURE_2D && d == 1 {
            if es_format(ifmt).is_some_and(|f| f.1 == UNSIGNED_BYTE && !f.3) {
                t.store = (w.min(limit), h.min(limit));
                log::info!(
                    "texture {name}: {w}x{h} for the program, stored {}x{} (the limit is {limit})",
                    t.store.0,
                    t.store.1
                );
                (w, h) = t.store;
                levels = levels.min(32 - (w.max(h) as u32).leading_zeros() as i32);
            } else {
                warn_once(format!(
                    "a {w}x{h} texture of format {ifmt:#x} is over the limit of {limit}"
                ));
            }
        }
        note_texture_size(w, h);
        unsafe {
            if target == TEXTURE_3D || target == TEXTURE_2D_ARRAY {
                gl.tex_storage_3d(target, levels, ifmt, w, h, d);
            } else {
                gl.tex_storage_2d(target, levels, ifmt, w, h);
            }
        }
    }

    /// Make the backend storage of a texture whose glTexStorage2D was deferred: at the size
    /// `reduced` (the texture is then stored reduced), or at the size the program gave (up to
    /// the device's limit).
    /// Leaves the texture bound for editing, like edit_texture.
    pub fn materialize(&mut self, gl: &Gl, name: u32, reduced: Option<(i32, i32)>) {
        let Some(t) = self.textures.get_mut(&name) else {
            return;
        };
        let Some(levels) = t.deferred.take() else {
            return;
        };
        self.deferred -= 1;
        let limit = texture_limit();
        let (w, h) = reduced.unwrap_or((t.size.0.min(limit), t.size.1.min(limit)));
        t.store = (w, h);
        let (ifmt, size) = (t.ifmt, t.size);
        // No more levels than the size has.
        let levels = levels.min(32 - (w.max(h) as u32).leading_zeros() as i32);
        if reduced.is_some() {
            log::info!(
                "texture {name}: {}x{} for the program, stored {w}x{h} ({levels} levels)",
                size.0,
                size.1
            );
        }
        note_texture_size(w, h);
        if let Some(target) = self.edit_texture(gl, name) {
            unsafe { gl.tex_storage_2d(target, levels, ifmt, w, h) };
        }
    }

    /// Before a draw: textures bound to a unit whose storage still waits get it now, at the
    /// program's size (it draws with a texture it never uploaded to).
    fn materialize_bound(&mut self, gl: &Gl) {
        let names: Vec<u32> = (self.unit_tex.values().copied())
            .filter(|n| self.textures.get(n).is_some_and(|t| t.deferred.is_some()))
            .collect();
        for name in names {
            self.materialize(gl, name, None);
        }
    }

    /// A program's upload rectangle (at `level`) in the backend's texture, for a texture
    /// stored reduced: the texels the rectangle covers. None: the texture is stored as given.
    pub fn store_rect(
        &self,
        name: u32,
        level: i32,
        (x, y, w, h): (i32, i32, i32, i32),
    ) -> Option<(i32, i32, i32, i32)> {
        let t = self.textures.get(&name)?;
        if t.store == (t.size.0, t.size.1) {
            return None;
        }
        let at = |v: i32| (v >> level.clamp(0, 30)).max(1) as i64;
        let map = |lo: i32, n: i32, given: i32, store: i32| {
            let (given, store) = (at(given), at(store));
            let a = (lo.max(0) as i64 * store / given).min(store - 1);
            let b = ((lo.max(0) as i64 + n.max(0) as i64) * store + given - 1) / given;
            let b = b.clamp(a + 1, store);
            (a as i32, (b - a) as i32)
        };
        let (x, w) = map(x, w, t.size.0, t.store.0);
        let (y, h) = map(y, h, t.size.1, t.store.1);
        Some((x, y, w, h))
    }

    /// Pixels the program passes (from its memory, or from the bound PIXEL_UNPACK_BUFFER at an
    /// offset), read with its unpack state (row length, skips, alignment), packed tightly and
    /// made into what GLES takes for `ifmt`.
    pub fn read_pixels_in(
        &self,
        ctx: &Context,
        w: i32,
        h: i32,
        d: i32,
        format: u32,
        ty: u32,
        ifmt: u32,
        pixels: u32,
    ) -> Option<Vec<u8>> {
        let pbo = self.bound.get(&PIXEL_UNPACK_BUFFER).copied().unwrap_or(0);
        // A token for an image kept on the host (host_texture.rs): its rows are read whole, laid
        // out as the unpack state reads them (plain rows at its aligned stride), and only for
        // an upload of exactly the image. Never guest memory at the token.
        let host = match crate::host_texture::get(pixels).filter(|_| pbo == 0) {
            None => None,
            Some(img) => {
                let Some((bpp, stride)) = self.plain_rows(w, format, ty).filter(|&(bpp, _)| {
                    d <= 1 && (img.width as i32, img.height as i32, img.bpp) == (w, h, bpp)
                }) else {
                    log::warn!(
                        "host texture {:?} ({}x{}, {} bytes/pixel): not uploadable as {w}x{h}x{d} \
                         {format:#x}/{ty:#x} with this unpack state",
                        img.name,
                        img.width,
                        img.height,
                        img.bpp
                    );
                    return None;
                };
                let size = if h > 0 {
                    (h as usize - 1) * stride + w as usize * bpp
                } else {
                    0
                };
                let resident = crate::host_texture::resident(size);
                let mut buf = vec![0u8; size];
                if !(img.open)().is_some_and(|mut rows| rows.next_rows(&mut buf, stride)) {
                    log::warn!("host texture {:?}: its source failed", img.name);
                    return None;
                }
                Some((buf, resident))
            }
        };
        let src: &[u8] = if pbo != 0 {
            let b = self.buffers.get(&pbo)?;
            b.data.get(pixels as usize..)?
        } else if let Some((host, _)) = &host {
            host
        } else {
            if pixels == 0 {
                return None;
            }
            let need = self.unpack_need(w, h, d, format, ty)?;
            // Pixels past guest memory (Windows: an access violation in the driver): no
            // upload, reported (issue 0860).
            match crate::guest::user_bytes(&ctx.memory, pixels, need as usize) {
                Some(b) => b,
                None => {
                    crate::guest::bad_pointer("a texture upload", pixels);
                    return None;
                }
            }
        };
        self.unpack_from(src, w, h, d, format, ty, ifmt)
    }

    /// No pixel unpack buffer is bound: `pixels` of an upload is an address.
    pub fn client_pixels(&self) -> bool {
        self.bound.get(&PIXEL_UNPACK_BUFFER).copied().unwrap_or(0) == 0
    }

    /// Bytes per pixel and per row of a client image `w` wide, when the unpack state reads it
    /// as plain consecutive rows (no skips, no row length): it can then be read in strips.
    pub fn plain_rows(&self, w: i32, format: u32, ty: u32) -> Option<(usize, usize)> {
        let (ch, size) = src_layout(format, ty)?;
        let bpp = if ch == 0 { size } else { ch * size } as usize;
        let [align, row_len, skip_rows, skip_px, _, skip_img] = self.unpack.map(|v| v as usize);
        if row_len != 0 || skip_rows != 0 || skip_px != 0 || skip_img != 0 {
            return None;
        }
        let stride = (w.max(0) as usize * bpp).div_ceil(align.max(1)) * align.max(1);
        Some((bpp, stride))
    }

    /// The bytes a client image takes with the unpack state.
    fn unpack_need(&self, w: i32, h: i32, d: i32, format: u32, ty: u32) -> Option<usize> {
        let (ch, size) = src_layout(format, ty).or_else(|| {
            warn_once(format!("texture upload format {format:#x} type {ty:#x}"));
            None
        })?;
        let bpp = if ch == 0 { size } else { ch * size } as usize;
        let [align, row_len, skip_rows, skip_px, img_h, skip_img] = self.unpack.map(|v| v as usize);
        let (w, h, d) = (w.max(0) as usize, h.max(0) as usize, d.max(1) as usize);
        let row_px = if row_len > 0 { row_len } else { w };
        let stride = (row_px * bpp).div_ceil(align.max(1)) * align.max(1);
        let img_rows = if img_h > 0 { img_h } else { h };
        Some(
            ((skip_img + d - 1) * img_rows + skip_rows + h.max(1) - 1) * stride
                + (skip_px + w) * bpp,
        )
    }

    /// read_pixels_in from the image's bytes.
    pub fn unpack_from(
        &self,
        src: &[u8],
        w: i32,
        h: i32,
        d: i32,
        format: u32,
        ty: u32,
        ifmt: u32,
    ) -> Option<Vec<u8>> {
        let (ch, size) = src_layout(format, ty).or_else(|| {
            warn_once(format!("texture upload format {format:#x} type {ty:#x}"));
            None
        })?;
        let bpp = if ch == 0 { size } else { ch * size } as usize;
        let [align, row_len, skip_rows, skip_px, img_h, skip_img] = self.unpack.map(|v| v as usize);
        let (w, h, d) = (w.max(0) as usize, h.max(0) as usize, d.max(1) as usize);
        let row_px = if row_len > 0 { row_len } else { w };
        let stride = (row_px * bpp).div_ceil(align.max(1)) * align.max(1);
        let img_rows = if img_h > 0 { img_h } else { h };
        let mut out = Vec::with_capacity(w * h * d * bpp);
        for z in 0..d {
            for y in 0..h {
                let at = ((skip_img + z) * img_rows + skip_rows + y) * stride + skip_px * bpp;
                out.extend_from_slice(src.get(at..at + w * bpp)?);
            }
        }
        convert(out, format, ty, ifmt, w * h * d)
    }

    /// glReadPixels of RGBA bytes from the read framebuffer: into the bound PIXEL_PACK_BUFFER
    /// at offset `out` (its copy, then its backend), or else the pixels, for guest memory at
    /// `out`.
    pub fn read_pixels(
        &mut self,
        r: &mut Renderer,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        out: u32,
    ) -> Option<Vec<u8>> {
        let mut buf = vec![0u8; (w.max(0) * h.max(0) * 4) as usize];
        self.sync_fb(r);
        if self.read_fb == 0 {
            // Framebuffer 0 at the program's size (downsampled when drawn at a scale).
            r.read_rect(x, y, w, h, &mut buf);
            self.after_present();
        } else {
            let px = glow::PixelPackData::Slice(Some(&mut buf));
            unsafe { r.gl.read_pixels(x, y, w, h, 0x1908, UNSIGNED_BYTE, px) };
        }
        let pbo = self.bound.get(&PIXEL_PACK_BUFFER).copied().unwrap_or(0);
        if pbo == 0 {
            return Some(buf);
        }
        self.buffer_sub_data(&r.gl, pbo, out as usize, &buf);
        None
    }

    // ---- Framebuffers.

    pub fn new_fb(&mut self, gl: &Gl) -> u32 {
        let n = self.free_name();
        let be = unsafe { gl.create_framebuffer().ok() };
        self.fbs.insert(
            n,
            Fb {
                be,
                ..Default::default()
            },
        );
        n
    }

    fn be_fb(&self, r: &Renderer, name: u32) -> Option<Framebuffer> {
        if name == 0 {
            Some(r.frame_fbo())
        } else {
            self.fbs.get(&name).and_then(|f| f.be)
        }
    }

    /// Bind a framebuffer for editing (as DRAW_FRAMEBUFFER).
    pub fn edit_fb(&mut self, r: &Renderer, name: u32) -> bool {
        let Some(be) = self.be_fb(r, name) else {
            return false;
        };
        if self.be_draw_fb != Some(name) {
            unsafe { r.gl.bind_framebuffer(DRAW_FRAMEBUFFER, Some(be)) };
            self.be_draw_fb = Some(name);
        }
        true
    }

    pub fn delete_fb(&mut self, gl: &Gl, name: u32) {
        if name == 0 {
            return;
        }
        if let Some(f) = self.fbs.remove(&name) {
            if let Some(be) = f.be {
                unsafe { gl.delete_framebuffer(be) };
            }
            if self.draw_fb == name {
                self.draw_fb = 0;
            }
            if self.read_fb == name {
                self.read_fb = 0;
            }
            self.be_draw_fb = None;
            self.be_read_fb = None;
        }
    }

    pub fn new_rb(&mut self, gl: &Gl) -> u32 {
        let n = self.free_name();
        if let Ok(be) = unsafe { gl.create_renderbuffer() } {
            self.rbs.insert(n, be);
        }
        n
    }

    pub fn rb_storage(&mut self, gl: &Gl, name: u32, samples: i32, ifmt: u32, w: i32, h: i32) {
        let Some(&be) = self.rbs.get(&name) else {
            return;
        };
        let ifmt = sized(ifmt);
        self.rb_storage.insert(name, (ifmt, w, h));
        unsafe {
            gl.bind_renderbuffer(RENDERBUFFER, Some(be));
            if samples > 0 {
                #[cfg(not(target_family = "wasm"))]
                gl.renderbuffer_storage_multisample(RENDERBUFFER, samples, ifmt, w, h);
                #[cfg(target_family = "wasm")]
                {
                    warn_once("multisampled renderbuffers: single-sampled".into());
                    gl.renderbuffer_storage(RENDERBUFFER, ifmt, w, h);
                }
            } else {
                gl.renderbuffer_storage(RENDERBUFFER, ifmt, w, h);
            }
        }
    }

    pub fn delete_rb(&mut self, gl: &Gl, name: u32) {
        if let Some(be) = self.rbs.remove(&name) {
            unsafe { gl.delete_renderbuffer(be) };
        }
        self.rb_storage.remove(&name);
    }

    /// Attach a texture's level: glFramebufferTexture2D (`textarget`: TEXTURE_2D or a cube map
    /// face), glNamedFramebufferTexture (None: the whole texture, which WebGL2 can't attach
    /// layered: a cube map's first face, a 3D or array texture's first layer).
    pub fn fb_texture(
        &mut self,
        r: &Renderer,
        fb: u32,
        attachment: u32,
        tex: u32,
        level: i32,
        textarget: Option<u32>,
    ) {
        self.materialize(&r.gl, tex, None);
        if (self.textures.get(&tex)).is_some_and(|t| t.store != (t.size.0, t.size.1)) {
            // The program's viewport and scissor are for the size it gave.
            warn_once(format!("texture {tex}, stored reduced, is a render target"));
        }
        if !self.edit_fb(r, fb) {
            return;
        }
        // GLES makes a texture object at its first binding (a name only, before: attaching it
        // fails), as glCreateTextures' program may not have bound it yet.
        self.edit_texture(&r.gl, tex);
        let (be, target) = match self.textures.get(&tex) {
            Some(t) => (
                Some(t.be),
                if t.target == 0 { TEXTURE_2D } else { t.target },
            ),
            None => (None, TEXTURE_2D),
        };
        unsafe {
            match target {
                _ if be.is_none() => {
                    r.gl.framebuffer_texture_2d(DRAW_FRAMEBUFFER, attachment, TEXTURE_2D, None, 0)
                }
                TEXTURE_3D | TEXTURE_2D_ARRAY => {
                    warn_once(format!(
                        "framebuffer attachment of a {target:#x} texture: its first layer"
                    ));
                    r.gl.framebuffer_texture_layer(DRAW_FRAMEBUFFER, attachment, be, level, 0)
                }
                TEXTURE_CUBE_MAP => {
                    let face = match textarget {
                        Some(f @ 0x8515..=0x851a) => f,
                        _ => {
                            warn_once("framebuffer attachment of a whole cube map: +X".into());
                            0x8515
                        }
                    };
                    r.gl.framebuffer_texture_2d(DRAW_FRAMEBUFFER, attachment, face, be, level)
                }
                _ => {
                    if textarget.is_some_and(|t| t != target) {
                        warn_once(format!(
                            "framebuffer attachment of a {target:#x} texture as {:#x}",
                            textarget.unwrap()
                        ));
                    }
                    r.gl.framebuffer_texture_2d(DRAW_FRAMEBUFFER, attachment, target, be, level)
                }
            }
        };
        let att = be.map(|_| Attached::Tex(tex, level));
        self.set_attachment(fb, attachment, att);
        let i = attachment.wrapping_sub(COLOR_ATTACHMENT0) as usize;
        if let (Some(f), true) = (self.fbs.get_mut(&fb), i < 8) {
            f.color[i] = tex;
        }
    }

    fn set_attachment(&mut self, fb: u32, attachment: u32, att: Option<Attached>) {
        let Some(f) = self.fbs.get_mut(&fb) else {
            return;
        };
        let points: &[u32] = if attachment == DEPTH_STENCIL_ATTACHMENT {
            &[DEPTH_ATTACHMENT, STENCIL_ATTACHMENT]
        } else {
            &[attachment]
        };
        for &p in points {
            match att {
                Some(a) => f.attachments.insert(p, a),
                None => f.attachments.remove(&p),
            };
        }
    }

    /// glCheckFramebufferStatus, from what is attached (the page answers no queries without a
    /// wait): missing or empty attachments, and formats WebGL2 can't draw into there (which
    /// GLES counts as an incomplete attachment).
    pub fn fb_status(&self, fb: u32) -> u32 {
        if fb == 0 {
            return FRAMEBUFFER_COMPLETE;
        }
        let Some(f) = self.fbs.get(&fb) else {
            return 0;
        };
        if f.attachments.is_empty() {
            return FRAMEBUFFER_INCOMPLETE_MISSING_ATTACHMENT;
        }
        for (&point, &a) in &f.attachments {
            let image = match a {
                Attached::Tex(t, level) => self.textures.get(&t).and_then(|t| {
                    let (w, h, _) = t.size;
                    let level = level.clamp(0, 31);
                    (t.ifmt != 0 && (w >> level > 0 || h >> level > 0)).then_some(t.ifmt)
                }),
                Attached::Rb(rb) => self
                    .rb_storage
                    .get(&rb)
                    .filter(|(_, w, h)| *w > 0 && *h > 0)
                    .map(|s| s.0),
            };
            if !image.is_some_and(|ifmt| renderable(point, ifmt)) {
                return FRAMEBUFFER_INCOMPLETE_ATTACHMENT;
            }
        }
        FRAMEBUFFER_COMPLETE
    }

    pub fn fb_renderbuffer(&mut self, r: &Renderer, fb: u32, attachment: u32, rb: u32) {
        if !self.edit_fb(r, fb) {
            return;
        }
        let be = self.rbs.get(&rb).copied();
        unsafe {
            r.gl.framebuffer_renderbuffer(DRAW_FRAMEBUFFER, attachment, RENDERBUFFER, be)
        };
        self.set_attachment(fb, attachment, be.map(|_| Attached::Rb(rb)));
        let i = attachment.wrapping_sub(COLOR_ATTACHMENT0) as usize;
        if let (Some(f), true) = (self.fbs.get_mut(&fb), i < 8) {
            f.color[i] = 0;
        }
    }

    /// Whether a framebuffer's first color attachment is an integer texture.
    pub fn integer_color(&self, fb: u32) -> bool {
        let tex = self.fbs.get(&fb).map_or(0, |f| f.color[0]);
        self.textures
            .get(&tex)
            .and_then(|t| es_format(t.ifmt))
            .is_some_and(|f| f.3)
    }

    // ---- Samplers.

    pub fn new_sampler(&mut self, gl: &Gl) -> u32 {
        let n = self.free_name();
        if let Ok(be) = unsafe { gl.create_sampler() } {
            self.samplers.insert(n, be);
        }
        n
    }

    pub fn sampler(&self, name: u32) -> Option<Sampler> {
        self.samplers.get(&name).copied()
    }

    pub fn delete_sampler(&mut self, gl: &Gl, name: u32) {
        if let Some(be) = self.samplers.remove(&name) {
            unsafe { gl.delete_sampler(be) };
        }
    }

    // ---- Shaders and programs.

    pub fn new_shader(&mut self, kind: u32) -> u32 {
        let n = self.name();
        self.shaders.insert(
            n,
            Sh {
                kind,
                source: String::new(),
                translated: None,
                ok: false,
                compiled: false,
                log: String::new(),
                be: None,
                delete_pending: false,
            },
        );
        n
    }

    fn stage(kind: u32) -> Option<Stage> {
        match kind {
            VERTEX_SHADER => Some(Stage::Vertex),
            FRAGMENT_SHADER => Some(Stage::Fragment),
            _ => None,
        }
    }

    /// Make a backend shader of this source (natively, its compile log too).
    unsafe fn compile_be(gl: &Gl, kind: u32, src: &str) -> Result<Shader, String> {
        unsafe {
            let s = gl.create_shader(kind)?;
            gl.shader_source(s, src);
            gl.compile_shader(s);
            if !gl.get_shader_compile_status(s) {
                return Err(gl.get_shader_info_log(s));
            }
            Ok(s)
        }
    }

    pub fn compile(&mut self, gl: &Gl, name: u32) {
        let Some(sh) = self.shaders.get_mut(&name) else {
            return;
        };
        sh.compiled = true;
        let Some(stage) = Self::stage(sh.kind) else {
            sh.ok = false;
            sh.log = format!(
                "ERROR: shader type {:#x} (geometry, tessellation, compute) is not in WebGL2\n",
                sh.kind
            );
            log::warn!("OpenGL core: {}", sh.log.trim());
            return;
        };
        match glsl::translate(&sh.source, stage, &[]) {
            Err(e) => {
                sh.ok = false;
                sh.log = e;
                sh.translated = None;
                log::warn!("OpenGL core: shader {name} doesn't translate:\n{}", sh.log);
            }
            Ok(t) => {
                if let Some(old) = sh.be.take() {
                    unsafe { gl.delete_shader(old) };
                }
                match unsafe { Self::compile_be(gl, sh.kind, &t.source) } {
                    Ok(s) => {
                        sh.be = Some(s);
                        sh.ok = true;
                        sh.log = t.warnings.clone();
                    }
                    Err(e) => {
                        sh.ok = false;
                        sh.log = format!("ERROR: the translated shader doesn't compile: {e}\n");
                        log::warn!(
                            "OpenGL core: shader {name}: {}\n{}",
                            sh.log.trim(),
                            t.source
                        );
                    }
                }
                sh.translated = Some(t);
            }
        }
    }

    pub fn new_program(&mut self, gl: &Gl) -> u32 {
        let n = self.name();
        if let Ok(be) = unsafe { gl.create_program() } {
            self.programs.insert(
                n,
                Prog {
                    be,
                    shaders: Vec::new(),
                    linked: false,
                    log: String::new(),
                    locs: Vec::new(),
                    uniforms: HashMap::new(),
                    uniform_types: Vec::new(),
                    blocks: Vec::new(),
                    attribs: HashMap::new(),
                    bound_attribs: Vec::new(),
                    frag_locs: Vec::new(),
                    own_frag: None,
                    flip_loc: None,
                    flip_sent: None,
                },
            );
        }
        n
    }

    pub fn attach(&mut self, gl: &Gl, prog: u32, shader: u32, on: bool) {
        let Some(p) = self.programs.get_mut(&prog) else {
            return;
        };
        if on {
            if !p.shaders.contains(&shader) {
                p.shaders.push(shader);
            }
        } else {
            p.shaders.retain(|&s| s != shader);
            if let Some(be) = self.shaders.get(&shader).and_then(|s| s.be) {
                unsafe { gl.detach_shader(p.be, be) };
            }
            self.finish_delete(gl, shader);
        }
    }

    pub fn bind_attrib(&mut self, prog: u32, index: u32, name: String) {
        if let Some(p) = self.programs.get_mut(&prog) {
            p.bound_attribs.retain(|(n, _)| *n != name);
            p.bound_attribs.push((name, index));
        }
    }

    pub fn bind_frag_data(&mut self, prog: u32, index: u32, name: String) {
        if let Some(p) = self.programs.get_mut(&prog) {
            p.frag_locs.retain(|(n, _)| *n != name);
            p.frag_locs.push((name, index));
        }
    }

    pub fn link(&mut self, gl: &Gl, prog: u32) {
        let Some(p) = self.programs.get_mut(&prog) else {
            return;
        };
        p.linked = false;
        p.log.clear();
        let mut vs = None;
        let mut fs = None;
        let mut bad = Vec::new();
        for &s in &p.shaders {
            match self.shaders.get(&s) {
                Some(sh) if sh.ok && sh.be.is_some() => {
                    if sh.kind == VERTEX_SHADER {
                        vs = Some(s)
                    } else {
                        fs = Some(s)
                    }
                }
                _ => bad.push(s),
            }
        }
        if !bad.is_empty() || vs.is_none() || fs.is_none() {
            p.log = format!(
                "ERROR: a vertex and a fragment shader, both compiled, are needed (bad: {bad:?})\n"
            );
            return;
        }
        let (vs, fs) = (&self.shaders[&vs.unwrap()], &self.shaders[&fs.unwrap()]);
        let (vt, ft) = (
            vs.translated.as_ref().unwrap(),
            fs.translated.as_ref().unwrap(),
        );
        unsafe {
            gl.attach_shader(p.be, vs.be.unwrap());
            // glBindFragDataLocation: ES has only layout(location=) in the source.
            let mut frag = fs.be.unwrap();
            let mut ft_own = None;
            if let Some(old) = p.own_frag.take() {
                gl.detach_shader(p.be, old);
                gl.delete_shader(old);
            }
            if !p.frag_locs.is_empty() {
                match glsl::translate(&fs.source, Stage::Fragment, &p.frag_locs) {
                    Ok(t) => match Self::compile_be(gl, FRAGMENT_SHADER, &t.source) {
                        Ok(s) => {
                            gl.detach_shader(p.be, frag);
                            frag = s;
                            p.own_frag = Some(s);
                            ft_own = Some(t);
                        }
                        Err(e) => p.log.push_str(&e),
                    },
                    Err(e) => p.log.push_str(&e),
                }
            }
            let ft = ft_own.as_ref().unwrap_or(ft);
            gl.attach_shader(p.be, frag);
            // Attributes, so locations are known here without asking the page.
            p.attribs = attrib_locations(&vt.inputs, &p.bound_attribs);
            for (n, &i) in &p.attribs {
                if vt.inputs.iter().any(|(m, l, _)| m == n && l.is_none()) {
                    gl.bind_attrib_location(p.be, i, n);
                }
            }
            gl.link_program(p.be);
            if !gl.get_program_link_status(p.be) {
                p.log.push_str(&gl.get_program_info_log(p.be));
                log::warn!("OpenGL core: program {prog} doesn't link: {}", p.log);
                return;
            }
            p.flip_loc = gl.get_uniform_location(p.be, glsl::FLIP_DEPTH_UNIFORM);
            p.flip_sent = None;
            // Uniforms of both stages: locations as the program will see them.
            let mut all: Vec<&glsl::Uniform> = Vec::new();
            for u in vt.uniforms.iter().chain(ft.uniforms.iter()) {
                if !all.iter().any(|v| v.name == u.name) {
                    all.push(u);
                }
            }
            p.uniforms.clear();
            p.uniform_types.clear();
            p.locs.clear();
            let mut taken: HashSet<u32> = HashSet::new();
            for u in &all {
                if let Some(l) = u.location {
                    for i in 0..u.array.unwrap_or(1) {
                        taken.insert(l + i);
                    }
                }
            }
            let mut next = 0u32;
            for u in &all {
                let n = u.array.unwrap_or(1);
                let base = match u.location {
                    Some(l) => l,
                    None => {
                        while (next..next + n).any(|l| taken.contains(&l)) {
                            next += 1;
                        }
                        let b = next;
                        next += n;
                        b
                    }
                };
                for i in 0..n {
                    let el = if u.array.is_some() {
                        format!("{}[{i}]", u.name)
                    } else {
                        u.name.clone()
                    };
                    let be = gl.get_uniform_location(p.be, &el);
                    let at = (base + i) as usize;
                    if p.locs.len() <= at {
                        p.locs.resize_with(at + 1, || None);
                    }
                    p.locs[at] = Some(Loc { be });
                    if i > 0 {
                        p.uniforms.insert(el, (at as i32, u.gl_type));
                    }
                }
                p.uniforms.insert(u.name.clone(), (base as i32, u.gl_type));
                if u.array.is_some() {
                    p.uniforms
                        .insert(format!("{}[0]", u.name), (base as i32, u.gl_type));
                }
                p.uniform_types.push((u.name.clone(), u.gl_type, n));
            }
            // layout(binding=) on samplers.
            let bindings: Vec<(usize, i32)> = all
                .iter()
                .filter_map(|u| u.binding.map(|b| (u, b)))
                .flat_map(|(u, b)| {
                    let base = p.uniforms[&u.name].0 as usize;
                    (0..u.array.unwrap_or(1)).map(move |i| (base + i as usize, (b + i) as i32))
                })
                .collect();
            if !bindings.is_empty() {
                gl.use_program(Some(p.be));
                self.be_program = Some(prog);
                for (at, unit) in bindings {
                    if let Some(Some(l)) = p.locs.get(at) {
                        gl.uniform_1_i32(l.be.as_ref(), unit);
                    }
                }
            }
            // Uniform blocks, and layout(binding=) on them.
            p.blocks.clear();
            for b in vt.blocks.iter().chain(ft.blocks.iter()) {
                if p.blocks.iter().any(|(n, ..)| *n == b.name) {
                    continue;
                }
                let binding = b.binding.unwrap_or(0);
                p.blocks.push((b.name.clone(), binding, b.size));
                if b.binding.is_some() {
                    block_binding(gl, p.be, &b.name, binding);
                }
            }
            p.linked = true;
        }
    }

    pub fn delete_program(&mut self, gl: &Gl, name: u32) {
        if let Some(p) = self.programs.remove(&name) {
            unsafe {
                gl.delete_program(p.be);
                if let Some(s) = p.own_frag {
                    gl.delete_shader(s);
                }
            }
            if self.be_program == Some(name) {
                self.be_program = None;
            }
            for s in p.shaders {
                self.finish_delete(gl, s);
            }
        }
    }

    /// glDeleteShader. Attached to a program, the shader is only flagged (as GL does): it stays
    /// usable, so the program can be linked again, and goes when it is detached everywhere.
    pub fn delete_shader(&mut self, gl: &Gl, name: u32) {
        let Some(sh) = self.shaders.get_mut(&name) else {
            return;
        };
        sh.delete_pending = true;
        self.finish_delete(gl, name);
    }

    /// Delete a shader flagged for deletion once no program has it attached.
    fn finish_delete(&mut self, gl: &Gl, name: u32) {
        if !self.shaders.get(&name).is_some_and(|s| s.delete_pending)
            || self.programs.values().any(|p| p.shaders.contains(&name))
        {
            return;
        }
        if let Some(be) = self.shaders.remove(&name).and_then(|s| s.be) {
            unsafe { gl.delete_shader(be) };
        }
    }

    pub fn block_binding(&mut self, gl: &Gl, prog: u32, index: u32, binding: u32) {
        let Some(p) = self.programs.get_mut(&prog) else {
            return;
        };
        let Some((name, b, _)) = p.blocks.get_mut(index as usize) else {
            return;
        };
        *b = binding;
        unsafe { block_binding(gl, p.be, name, binding) };
    }

    /// glUniform*/glProgramUniform* (`prog` 0: the current program).
    pub fn uniform(
        &mut self,
        gl: &Gl,
        prog: u32,
        loc: i32,
        kind: u32,
        transpose: bool,
        words: &[u32],
    ) {
        let prog = if prog == 0 { self.program } else { prog };
        if loc < 0 {
            return;
        }
        let Some(p) = self.programs.get(&prog) else {
            return;
        };
        let Some(Some(l)) = p.locs.get(loc as usize) else {
            return;
        };
        unsafe {
            if self.be_program != Some(prog) {
                gl.use_program(Some(p.be));
                self.be_program = Some(prog);
            }
            uniform(gl, kind, l.be.as_ref(), transpose, words);
        }
    }

    // ---- Drawing.

    /// Viewport and scissor box, scaled on framebuffer 0 (frames are drawn at the renderer's
    /// scale there), as the program set them.
    pub fn emit_viewport(&mut self, r: &Renderer) {
        let default = self.draw_fb == 0;
        let [x, y, w, h] = self.viewport;
        let [sx, sy, sw, sh] = self.scissor;
        if default {
            r.viewport(x, y, w, h);
            r.scissor(sx, sy, sw, sh);
        } else {
            unsafe {
                r.gl.viewport(x, y, w, h);
                r.gl.scissor(sx, sy, sw, sh);
            }
        }
        self.be_viewport_default = Some(default);
    }

    /// Put back the framebuffers the program has bound.
    pub fn sync_fb(&mut self, r: &Renderer) {
        unsafe {
            if self.be_draw_fb != Some(self.draw_fb) {
                r.gl.bind_framebuffer(DRAW_FRAMEBUFFER, self.be_fb(r, self.draw_fb));
                self.be_draw_fb = Some(self.draw_fb);
            }
            if self.be_read_fb != Some(self.read_fb) {
                r.gl.bind_framebuffer(READ_FRAMEBUFFER, self.be_fb(r, self.read_fb));
                self.be_read_fb = Some(self.read_fb);
            }
        }
        if self.be_viewport_default != Some(self.draw_fb == 0) {
            self.emit_viewport(r);
        }
    }

    /// Before a draw: the program's framebuffers, program, persistent mappings and vertex array
    /// as the backend needs them.
    pub fn prepare(&mut self, ctx: &Context, r: &Renderer) -> bool {
        let gl = &r.gl;
        if self.deferred != 0 {
            self.materialize_bound(gl);
        }
        self.sync_fb(r);
        for name in self.persistent.clone() {
            if let Some((o, n)) = self.buffers[&name].map.as_ref().map(|m| (m.offset, m.len)) {
                self.take_mapped(ctx, gl, name, o, n);
            }
        }
        if self.be_program != Some(self.program) {
            let be = self.programs.get(&self.program).map(|p| p.be);
            unsafe { gl.use_program(be) };
            self.be_program = Some(self.program);
        }
        self.send_flip_depth(gl);
        // Make the buffers first (making an index buffer unbinds the vertex array).
        let Some(v) = self.vaos.get(&self.vao) else {
            return false;
        };
        let element = v.element;
        let mut used = Vec::new();
        for a in v.attribs.iter().filter(|a| a.enabled) {
            used.push(v.bindings[a.binding as usize % MAX_ATTRIBS].buffer);
        }
        let mut be_of = HashMap::new();
        for b in used {
            if b != 0 {
                be_of.insert(b, self.be_buffer(gl, b, Kind::Data));
            }
        }
        let element_be = if element != 0 {
            self.be_buffer(gl, element, Kind::Index)
        } else {
            None
        };
        let v = self.vaos.get_mut(&self.vao).unwrap();
        unsafe {
            if self.be_vao != Some(self.vao) {
                gl.bind_vertex_array(v.be);
                self.be_vao = Some(self.vao);
            }
            if v.emitted_element != Some(element_be) {
                gl.bind_buffer(ELEMENT_ARRAY_BUFFER, element_be);
                v.emitted_element = Some(element_be);
            }
            for i in 0..MAX_ATTRIBS {
                let a = v.attribs[i];
                let b = v.bindings[a.binding as usize % MAX_ATTRIBS];
                let e = Emitted {
                    enabled: a.enabled,
                    buffer: be_of.get(&b.buffer).copied().flatten(),
                    attrib: Attrib { enabled: true, ..a },
                    stride: b.stride,
                    offset: b.offset + a.offset,
                    divisor: b.divisor,
                };
                let last = v.emitted[i];
                if last == Some(e) || (!a.enabled && last.is_none_or(|l| !l.enabled)) {
                    continue;
                }
                let i32_ = i as u32;
                if !a.enabled {
                    gl.disable_vertex_attrib_array(i32_);
                    v.emitted[i] = Some(e);
                    continue;
                }
                if last.is_none_or(|l| {
                    (l.buffer, l.attrib, l.stride, l.offset)
                        != (e.buffer, e.attrib, e.stride, e.offset)
                }) {
                    gl.bind_buffer(ARRAY_BUFFER, e.buffer);
                    if a.integer {
                        gl.vertex_attrib_pointer_i32(i32_, a.size, a.ty, b.stride, e.offset as i32);
                    } else {
                        gl.vertex_attrib_pointer_f32(
                            i32_,
                            a.size,
                            a.ty,
                            a.normalized,
                            b.stride,
                            e.offset as i32,
                        );
                    }
                }
                if last.is_none_or(|l| l.divisor != e.divisor) {
                    gl.vertex_attrib_divisor(i32_, e.divisor);
                }
                if last.is_none_or(|l| !l.enabled) {
                    gl.enable_vertex_attrib_array(i32_);
                }
                v.emitted[i] = Some(e);
            }
        }
        true
    }

    /// glDepthRange. Near > far is given to the backend the right way round, and the vertex
    /// shaders negate z (`flip_depth`).
    pub fn set_depth_range(&mut self, gl: &Gl, n: f64, f: f64) {
        let (n, f) = (n.clamp(0., 1.) as f32, f.clamp(0., 1.) as f32);
        self.depth_range = [n, f];
        self.flip_depth = n > f;
        unsafe { gl.depth_range_f32(n.min(f), n.max(f)) }
    }

    /// The current program's flip of clip-space z, if it changed (the program is in use).
    fn send_flip_depth(&mut self, gl: &Gl) {
        if let Some(p) = self.programs.get_mut(&self.program) {
            if p.flip_sent != Some(self.flip_depth) {
                unsafe { gl.uniform_1_i32(p.flip_loc.as_ref(), self.flip_depth as i32) };
                p.flip_sent = Some(self.flip_depth);
            }
        }
    }

    /// Before SwapBuffers: the frame is in framebuffer 0, which the renderer shows (and reads
    /// back) bound as the read framebuffer.
    pub fn before_present(&mut self, ctx: &Context, r: &Renderer) {
        for name in self.persistent.clone() {
            if let Some((o, n)) = self.buffers[&name].map.as_ref().map(|m| (m.offset, m.len)) {
                self.take_mapped(ctx, &r.gl, name, o, n);
            }
        }
        unsafe { r.gl.bind_framebuffer(FRAMEBUFFER, Some(r.frame_fbo())) };
        self.be_draw_fb = Some(0);
        self.be_read_fb = Some(0);
    }

    /// The stencil state of the faces a glStencil*Separate face names (FRONT, BACK or
    /// FRONT_AND_BACK; others name none, and GLES reports them).
    pub fn stencil_faces(&mut self, face: u32) -> impl Iterator<Item = &mut Stencil> {
        self.stencil
            .iter_mut()
            .zip([0x0404, 0x0405])
            .filter(move |&(_, f)| face == f || face == 0x0408)
            .map(|(st, _)| st)
    }

    /// The core profile is made current after the GL 1.x front drew on the shared GLES context
    /// (render.rs `lend` took it from the front): the front's draws bound their own program,
    /// vertex array, framebuffer, unit-0 texture and sampler, unpack alignment and viewport,
    /// and its apply_gles set its capabilities, blending, depth, stencil, masks, faces, offset
    /// and clear values. Those are each context's own state (GL 3.3 core 2.1, a command
    /// changes the current context's state only; Wine wgl.c wglMakeCurrent switches contexts,
    /// never their state; Mesa main/context.c _mesa_make_current binds the new context's
    /// whole state): forget what the backend had bound, so the next draw binds it all again,
    /// and set the rest again from this context's copy (issue 1327).
    pub fn retake(&mut self, r: &mut Renderer) {
        self.be_program = None;
        self.be_vao = None;
        self.be_unit = None;
        self.be_draw_fb = None;
        self.be_read_fb = None;
        self.be_viewport_default = None;
        for cap in super::shared::GLES_CAPS {
            r.set_cap(cap, self.caps.contains(&cap));
        }
        let gl = &r.gl;
        let mut units: Vec<((u32, u32), u32)> =
            self.unit_tex.iter().map(|(&k, &n)| (k, n)).collect();
        units.sort_unstable();
        unsafe {
            // The front's draws and uploads bind TEXTURE_2D on unit 0.
            if !self.unit_tex.contains_key(&(0, TEXTURE_2D)) {
                self.set_unit(gl, 0);
                gl.bind_texture(TEXTURE_2D, None);
            }
            for ((unit, target), name) in units {
                if let Some(be) = self.textures.get(&name).map(|t| t.be) {
                    self.set_unit(gl, unit);
                    gl.bind_texture(target, Some(be));
                }
            }
            for (&unit, &name) in &self.unit_sampler {
                gl.bind_sampler(unit, self.sampler(name));
            }
            gl.pixel_store_i32(UNPACK_ALIGNMENT, 1);
            let [s, d, sa, da, eq_rgb, eq_alpha] = self.blend;
            gl.blend_func_separate(s, d, sa, da);
            gl.blend_equation_separate(eq_rgb, eq_alpha);
            let [cr, cg, cb, ca] = self.blend_color;
            gl.blend_color(cr, cg, cb, ca);
            gl.depth_func(self.depth_func);
            gl.depth_mask(self.depth_mask);
            let [mr, mg, mb, ma] = self.color_mask;
            gl.color_mask(mr, mg, mb, ma);
            gl.cull_face(self.cull_face);
            gl.front_face(self.front_face);
            let [factor, units] = self.polygon_offset;
            gl.polygon_offset(factor, units);
            gl.line_width(self.line_width);
            let [n, f] = self.depth_range;
            gl.depth_range_f32(n.min(f), n.max(f));
            let [cr, cg, cb, ca] = self.clear_color;
            gl.clear_color(cr, cg, cb, ca);
            gl.clear_depth_f32(self.clear_depth);
            gl.clear_stencil(self.clear_stencil);
            let [front, back] = self.stencil;
            for (face, st) in [(0x0404, front), (0x0405, back)] {
                gl.stencil_func_separate(face, st.func, st.reference, st.value_mask);
                let [sfail, dpfail, dppass] = st.ops;
                gl.stencil_op_separate(face, sfail, dpfail, dppass);
                gl.stencil_mask_separate(face, st.write_mask);
            }
        }
    }

    /// After SwapBuffers: the page (or the read back) may have changed bindings.
    pub fn after_present(&mut self) {
        self.be_draw_fb = None;
        self.be_read_fb = None;
        self.be_viewport_default = None;
    }

    pub fn vao_mut(&mut self, name: u32) -> Option<&mut Vao> {
        let name = if name == u32::MAX { self.vao } else { name };
        self.vaos.get_mut(&name)
    }

    /// Guest name of a backend vertex array binding change: the program bound another.
    pub fn bind_vao(&mut self, name: u32) {
        if self.vaos.contains_key(&name) {
            self.vao = name;
        } else {
            warn_once(format!("bind of unknown vertex array {name}"));
        }
    }

    pub fn bind_buffer_indexed(
        &mut self,
        gl: &Gl,
        target: u32,
        index: u32,
        name: u32,
        range: Option<(i32, i32)>,
    ) {
        self.indexed.insert((target, index), name);
        self.bound.insert(target, name);
        let be = if name == 0 {
            None
        } else {
            self.be_buffer(gl, name, Kind::Data)
        };
        unsafe {
            match range {
                Some((o, n)) => gl.bind_buffer_range(target, index, be, o, n),
                None => gl.bind_buffer_base(target, index, be),
            }
        }
    }
}

/// Vertex attribute locations: explicit ones, then the program's glBindAttribLocation bindings
/// (for inputs without one), then the lowest free run of indices. An input takes as many
/// consecutive locations as it has slots (matrix columns times array elements).
fn attrib_locations(
    inputs: &[(String, Option<u32>, u32)],
    bound: &[(String, u32)],
) -> HashMap<String, u32> {
    let mut out = HashMap::new();
    let mut used = HashSet::new();
    let take = |used: &mut HashSet<u32>, at: u32, slots: u32| used.extend(at..at + slots);
    for (n, l, slots) in inputs {
        if let Some(l) = *l {
            take(&mut used, l, *slots);
            out.insert(n.clone(), l);
        }
    }
    for (n, i) in bound {
        if let Some((_, _, slots)) = inputs.iter().find(|(m, l, _)| m == n && l.is_none()) {
            take(&mut used, *i, *slots);
            out.insert(n.clone(), *i);
        }
    }
    for (n, _, slots) in inputs {
        if out.contains_key(n) {
            continue;
        }
        let i = (0..)
            .find(|&i| (i..i + slots).all(|k| !used.contains(&k)))
            .unwrap();
        take(&mut used, i, *slots);
        out.insert(n.clone(), i);
    }
    out
}

unsafe fn block_binding(gl: &Gl, program: Program, name: &str, binding: u32) {
    #[cfg(target_family = "wasm")]
    gl.uniform_block_binding_by_name(program, name, binding);
    #[cfg(not(target_family = "wasm"))]
    unsafe {
        match gl.get_uniform_block_index(program, name) {
            Some(i) => gl.uniform_block_binding(program, i, binding),
            None => warn_once(format!("uniform block {name} not in the program")),
        }
    }
}

/// Uniform kinds (as remote.rs and webgl.ts number them): 0-3 float vectors of 1-4, 4-7 int,
/// 8-11 uint, 12-14 mat2, mat3, mat4.
unsafe fn uniform(gl: &Gl, kind: u32, l: Option<&UniformLocation>, transpose: bool, w: &[u32]) {
    #[cfg(target_family = "wasm")]
    gl.uniform_words(kind, l, transpose, w);
    #[cfg(not(target_family = "wasm"))]
    unsafe {
        let f: Vec<f32> = w.iter().map(|&x| f32::from_bits(x)).collect();
        let i: Vec<i32> = w.iter().map(|&x| x as i32).collect();
        match kind {
            0 => gl.uniform_1_f32_slice(l, &f),
            1 => gl.uniform_2_f32_slice(l, &f),
            2 => gl.uniform_3_f32_slice(l, &f),
            3 => gl.uniform_4_f32_slice(l, &f),
            4 => gl.uniform_1_i32_slice(l, &i),
            5 => gl.uniform_2_i32_slice(l, &i),
            6 => gl.uniform_3_i32_slice(l, &i),
            7 => gl.uniform_4_i32_slice(l, &i),
            8 => gl.uniform_1_u32_slice(l, w),
            9 => gl.uniform_2_u32_slice(l, w),
            10 => gl.uniform_3_u32_slice(l, w),
            11 => gl.uniform_4_u32_slice(l, w),
            12 => gl.uniform_matrix_2_f32_slice(l, transpose, &f),
            13 => gl.uniform_matrix_3_f32_slice(l, transpose, &f),
            _ => gl.uniform_matrix_4_f32_slice(l, transpose, &f),
        }
    }
}

/// The part of `new` that differs from `old` (same length), as a range from the first to the last
/// differing byte, or None if they're equal. Scans eight bytes at a time from both ends: a byte
/// slice `==` is a call to memcmp, which in wasm is compiler-builtins' byte-at-a-time loop, and an
/// unmap compared whole mapped buffers each time (WC2R: a third of its main thread). A buffer
/// rewritten from the start stops both scans at once.
pub fn changed_range(old: &[u8], new: &[u8]) -> Option<(usize, usize)> {
    debug_assert_eq!(old.len(), new.len());
    let n = old.len().min(new.len());
    let word = |s: &[u8], i: usize| u64::from_ne_bytes(s[i..i + 8].try_into().unwrap());
    let mut lo = 0;
    while lo + 8 <= n && word(old, lo) == word(new, lo) {
        lo += 8;
    }
    while lo < n && old[lo] == new[lo] {
        lo += 1;
    }
    if lo == n {
        return None;
    }
    let mut hi = n;
    while hi >= lo + 8 && word(old, hi - 8) == word(new, hi - 8) {
        hi -= 8;
    }
    while old[hi - 1] == new[hi - 1] {
        hi -= 1;
    }
    Some((lo, hi))
}

#[cfg(test)]
#[path = "tests_map_pointer.rs"]
mod tests_map_pointer;

#[cfg(test)]
mod tests {
    use super::*;

    const RGBA: u32 = 0x1908;
    const RGB: u32 = 0x1907;
    const BGRA: u32 = 0x80e1;
    const RGBA8: u32 = 0x8058;

    #[test]
    fn changed_range_matches_bytewise() {
        let brute = |a: &[u8], b: &[u8]| {
            let lo = (0..a.len()).find(|&i| a[i] != b[i])?;
            let hi = (0..a.len()).rev().find(|&i| a[i] != b[i]).unwrap() + 1;
            Some((lo, hi))
        };
        for n in [0usize, 1, 7, 8, 9, 15, 16, 17, 33, 64] {
            let a: Vec<u8> = (0..n).map(|i| i as u8).collect();
            assert_eq!(changed_range(&a, &a), None);
            for i in 0..n {
                for j in i..n {
                    let mut b = a.clone();
                    b[i] ^= 0x80;
                    b[j] ^= 0x01;
                    assert_eq!(changed_range(&a, &b), brute(&a, &b), "n={n} i={i} j={j}");
                }
            }
        }
    }

    #[test]
    fn uint_8_8_8_8_is_byte_reversed() {
        // 0xRRGGBBAA words, stored little-endian: A, B, G, R.
        let words: Vec<u8> = [0x11223344u32, 0xaabbccdd]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect();
        let rgba = convert(words.clone(), RGBA, 0x8035, RGBA8, 2).unwrap();
        assert_eq!(rgba, [0x11, 0x22, 0x33, 0x44, 0xaa, 0xbb, 0xcc, 0xdd]);
        // BGRA: the word is 0xBBGGRRAA.
        let bgra = convert(words.clone(), BGRA, 0x8035, RGBA8, 2).unwrap();
        assert_eq!(bgra, [0x33, 0x22, 0x11, 0x44, 0xcc, 0xbb, 0xaa, 0xdd]);
        // _REV: the first component in the lowest byte, as bytes.
        let rev = convert(words.clone(), RGBA, 0x8367, RGBA8, 2).unwrap();
        assert_eq!(rev, words);
        let rev_bgra = convert(words, BGRA, 0x8367, RGBA8, 2).unwrap();
        assert_eq!(rev_bgra, [0x22, 0x33, 0x44, 0x11, 0xbb, 0xcc, 0xdd, 0xaa]);
    }

    #[test]
    fn missing_alpha_is_one_in_the_component_type() {
        // Normalized bytes.
        let out = convert(vec![1, 2, 3], RGB, UNSIGNED_BYTE, RGBA8, 1).unwrap();
        assert_eq!(out, [1, 2, 3, 0xff]);
        // Floats.
        let px: Vec<u8> = [0.25f32, 0.5, 0.75]
            .iter()
            .flat_map(|f| f.to_le_bytes())
            .collect();
        let out = convert(px, RGB, FLOAT, 0x8814, 1).unwrap();
        let f: Vec<f32> = out
            .chunks(4)
            .map(|c| f32::from_le_bytes(c.try_into().unwrap()))
            .collect();
        assert_eq!(f, [0.25, 0.5, 0.75, 1.0]);
        // Half floats.
        let px: Vec<u8> = [0x3400u16, 0x3800, 0x3a00]
            .iter()
            .flat_map(|h| h.to_le_bytes())
            .collect();
        let out = convert(px, RGB, 0x140b, 0x881a, 1).unwrap();
        assert_eq!(&out[6..], &0x3c00u16.to_le_bytes());
        // Integers: 1, not 0xff.
        let out = convert(vec![7, 8, 9], 0x8d98, UNSIGNED_BYTE, 0x8d7c, 1).unwrap();
        assert_eq!(out, [7, 8, 9, 1]);
        let px: Vec<u8> = [5u32, 6, 7].iter().flat_map(|v| v.to_le_bytes()).collect();
        let out = convert(px, 0x8d98, 0x1405, 0x8d70, 1).unwrap();
        assert_eq!(&out[12..], &1u32.to_le_bytes());
        // Signed normalized bytes: 127.
        let out = convert(vec![1, 2, 3], RGB, 0x1400, 0x8f97, 1).unwrap();
        assert_eq!(out, [1, 2, 3, 0x7f]);
    }

    /// An upload of another type than the texture's keeps its values (texels.rs has the cases).
    #[test]
    fn other_types_are_converted_by_value() {
        let red = vec![255, 0, 0, 255];
        let rgb565 = convert(red.clone(), RGBA, UNSIGNED_BYTE, 0x8d62, 1);
        assert_eq!(rgb565, Some(0xf800u16.to_le_bytes().to_vec()));
        let floats: Vec<u8> = [1f32, 0., 0., 1.]
            .iter()
            .flat_map(|f| f.to_le_bytes())
            .collect();
        assert_eq!(convert(red, RGBA, UNSIGNED_BYTE, 0x8814, 1), Some(floats));
        // Depth from bytes, and from floats of a depth texture's size.
        let depth = Some(vec![0xff; 4]);
        assert_eq!(convert(vec![0xff], 0x1902, UNSIGNED_BYTE, 0x81a6, 1), depth);
        let one = 1f32.to_le_bytes().to_vec();
        assert_eq!(convert(one, 0x1902, FLOAT, 0x81a6, 1), depth);
    }

    /// A packed type in the texture's own order is copied, in another order converted.
    #[test]
    fn packed_components_keep_their_order() {
        // Red 1023, green 0, blue 512, alpha 3.
        let word = 0xe000_03ffu32.to_le_bytes().to_vec();
        let same = convert(word.clone(), RGBA, 0x8368, 0x8059, 1);
        assert_eq!(same, Some(word.clone()));
        let swapped = convert(word, BGRA, 0x8368, 0x8059, 1);
        assert_eq!(swapped, Some(0xfff0_0200u32.to_le_bytes().to_vec()));
    }

    /// Every sized colour format of core OpenGL that isn't an integer one, and every generic
    /// compressed one, has a GLES format here.
    #[test]
    fn every_colour_format_of_core_opengl_has_one() {
        let one_and_two = [
            0x8229, 0x8f94, 0x822a, 0x8f98, 0x822d, 0x822e, 0x8225, // R8 .. COMPRESSED_RED
            0x822b, 0x8f95, 0x822c, 0x8f99, 0x822f, 0x8230, 0x8226, // RG8 .. COMPRESSED_RG
        ];
        let three = [
            0x2a10, 0x804f, 0x8050, 0x8d62, 0x8051, 0x8f96, 0x8052, // R3_G3_B2 .. RGB10
            0x8053, 0x8054, 0x8f9a, 0x8c41, 0x881b, 0x8815, 0x8c3a, // RGB12 .. R11F_G11F_B10F
            0x8c3d, 0x84ed, 0x8c48, // RGB9_E5, COMPRESSED_RGB, COMPRESSED_SRGB
        ];
        let four = [
            0x8055, 0x8056, 0x8057, 0x8058, 0x8f97, 0x8059, 0x805a, // RGBA2 .. RGBA12
            0x805b, 0x8f9b, 0x8c43, 0x881a, 0x8814, 0x84ee,
            0x8c49, // RGBA16 .. COMPRESSED_SRGB_ALPHA
        ];
        for format in one_and_two.into_iter().chain(three).chain(four) {
            let es = es_format(sized(format)).filter(|f| !f.3);
            let Some((es_fmt, es_ty, size, _)) = es else {
                panic!("{format:#x}");
            };
            let made = convert(vec![0xff; 4], RGBA, UNSIGNED_BYTE, sized(format), 1);
            let len = made.map(|m| m.len());
            assert_eq!(
                len,
                Some(size as usize),
                "{format:#x} {es_fmt:#x}/{es_ty:#x}"
            );
        }
    }

    #[test]
    fn rgba8_snorm_is_not_rgba16() {
        assert_eq!(sized(0x8f97), 0x8f97);
        assert_eq!(es_format(0x8f97), Some((RGBA, 0x1400, 4, false)));
        assert_eq!(sized(0x805b), 0x881a);
        // Signed bytes go in as they are.
        let px = vec![0x81, 0x7f, 0, 0x40];
        assert_eq!(convert(px.clone(), RGBA, 0x1400, 0x8f97, 1), Some(px));
    }

    fn input(name: &str, loc: Option<u32>, slots: u32) -> (String, Option<u32>, u32) {
        (name.into(), loc, slots)
    }

    #[test]
    fn matrix_and_array_inputs_take_consecutive_locations() {
        // mat4 at 0 takes 0-3; the next free index for `uv` is 4, a vec4[2] after it 5-6.
        let inputs = [
            input("model", None, 4),
            input("uv", None, 1),
            input("w", None, 2),
        ];
        let l = attrib_locations(&inputs, &[]);
        assert_eq!((l["model"], l["uv"], l["w"]), (0, 4, 5));
        // Explicit mat3 at 1 takes 1-3: a vec2 goes at 0, a mat2 needs two free in a row (4-5).
        let inputs = [
            input("pos", None, 1),
            input("m3", Some(1), 3),
            input("m2", None, 2),
        ];
        let l = attrib_locations(&inputs, &[]);
        assert_eq!((l["pos"], l["m3"], l["m2"]), (0, 1, 4));
        // A bound mat4 at 2 reserves 2-5.
        let inputs = [
            input("a", None, 1),
            input("m", None, 4),
            input("b", None, 2),
        ];
        let l = attrib_locations(&inputs, &[("m".into(), 2)]);
        assert_eq!((l["a"], l["m"], l["b"]), (0, 2, 6));
        // A binding doesn't move an input with a location of its own.
        let inputs = [input("e", Some(3), 1)];
        let l = attrib_locations(&inputs, &[("e".into(), 0)]);
        assert_eq!(l["e"], 3);
    }

    #[test]
    fn integer_queries_scale_normalized_state() {
        use crate::opengl32_core::shared::to_integer;
        // COLOR_CLEAR_VALUE: 1.0 is the largest integer, -1.0 the most negative but one.
        assert_eq!(to_integer(0x0c22, 1.0), i32::MAX);
        assert_eq!(to_integer(0x0c22, 0.5), 1073741824);
        assert_eq!(to_integer(0x0c22, -1.0), -i32::MAX);
        assert_eq!(to_integer(0x0c22, 0.0), 0);
        assert_eq!(to_integer(0x0b73, 1.0), i32::MAX); // DEPTH_CLEAR_VALUE
        assert_eq!(to_integer(0x0b70, 0.25), 536870912); // DEPTH_RANGE
        // Other state rounds.
        assert_eq!(to_integer(0x0b21, 1.6), 2); // LINE_WIDTH
        assert_eq!(to_integer(0x0ba2, 640.0), 640); // VIEWPORT
    }

    /// Tests on a real GLES 3 context (EGL surfaceless, as native runs use; as d3d9's gltest).
    /// Skipped when no EGL device is available.
    #[cfg(not(target_family = "wasm"))]
    mod gl {
        use super::*;
        use crate::opengl32::render::Renderer;

        fn setup() -> Option<(Core, Renderer)> {
            let gl = match crate::opengl32::egl::create() {
                Ok(gl) => gl,
                Err(e) => {
                    eprintln!("no EGL context, skipped: {e}");
                    return None;
                }
            };
            let r = Renderer::new(gl, 64, 64).ok()?;
            let c = Core::new(&r);
            Some((c, r))
        }

        /// glGenBuffers/glGenTextures skip a name the program bound without generating it
        /// (issue 0862: glBindBuffer of name 5, then a glGenBuffers that returns 5, wiped the
        /// buffer; Mesa's _mesa_HashFindFreeKeyBlock never hands out a name in use).
        #[test]
        fn gen_skips_names_bound_without_gen() {
            let Some((mut c, r)) = setup() else { return };
            let start = c.next;
            c.buffers.insert(start, Default::default());
            let b = c.new_buffer();
            assert_ne!(b, start);
            let t = c.new_texture(&r.gl, 0x0de1);
            assert!(t != start && t != b);
        }

        /// A texture upload from pixels past guest memory reads nothing (issue 0860: it sliced
        /// guest memory raw and panicked the host).
        #[test]
        fn upload_past_guest_memory_reads_nothing() {
            let Some((c, _r)) = setup() else { return };
            let ctx = crate::test_util::context();
            // GL_RGBA, GL_UNSIGNED_BYTE, GL_RGBA8 at the top of the address space.
            let got = c.read_pixels_in(&ctx, 4, 4, 1, 0x1908, 0x1401, 0x8058, 0xffff_ff00);
            assert!(got.is_none());
        }

        /// The model's status. The driver must agree on complete or not; for incomplete ones
        /// Mesa's reasons differ (no image: MISSING_ATTACHMENT, a format it can't draw into:
        /// UNSUPPORTED), where GLES 3.0 4.4.4 and WebGL say INCOMPLETE_ATTACHMENT.
        fn status(c: &mut Core, r: &Renderer, fb: u32) -> u32 {
            let model = c.fb_status(fb);
            assert!(c.edit_fb(r, fb));
            let driver = unsafe { r.gl.check_framebuffer_status(DRAW_FRAMEBUFFER) };
            assert_eq!(
                model == FRAMEBUFFER_COMPLETE,
                driver == FRAMEBUFFER_COMPLETE,
                "framebuffer {fb}: model {model:#x}, driver {driver:#x}"
            );
            if model == FRAMEBUFFER_INCOMPLETE_MISSING_ATTACHMENT {
                assert_eq!(driver, model);
            }
            model
        }

        #[test]
        fn framebuffer_status() {
            let Some((mut c, r)) = setup() else { return };
            let gl = &r.gl;
            let fb = c.new_fb(gl);
            assert_eq!(status(&mut c, &r, fb), 0x8cd7); // MISSING_ATTACHMENT
            // A texture without an image.
            let t = c.new_texture(gl, TEXTURE_2D);
            c.fb_texture(&r, fb, COLOR_ATTACHMENT0, t, 0, Some(TEXTURE_2D));
            assert_eq!(status(&mut c, &r, fb), 0x8cd6); // INCOMPLETE_ATTACHMENT
            c.tex_storage(gl, t, 1, 0x8058, 16, 16, 1);
            assert_eq!(status(&mut c, &r, fb), FRAMEBUFFER_COMPLETE);
            // Depth: a depth renderbuffer completes it, a color one doesn't.
            let rb = c.new_rb(gl);
            c.rb_storage(gl, rb, 0, 0x8058, 16, 16);
            c.fb_renderbuffer(&r, fb, DEPTH_ATTACHMENT, rb);
            assert_eq!(status(&mut c, &r, fb), 0x8cd6);
            c.rb_storage(gl, rb, 0, 0x81a6, 16, 16);
            assert_eq!(status(&mut c, &r, fb), FRAMEBUFFER_COMPLETE);
            // RGB32F isn't color-renderable.
            let f = c.new_texture(gl, TEXTURE_2D);
            c.tex_storage(gl, f, 1, 0x8815, 16, 16, 1);
            c.fb_texture(&r, fb, COLOR_ATTACHMENT0 + 1, f, 0, Some(TEXTURE_2D));
            assert_eq!(status(&mut c, &r, fb), 0x8cd6);
            // Formats the model doesn't list are renderable unless known not to be: RGBA16UI.
            let u = c.new_texture(gl, TEXTURE_2D);
            c.tex_storage(gl, u, 1, 0x8d76, 16, 16, 1);
            c.fb_texture(&r, fb, COLOR_ATTACHMENT0 + 1, u, 0, Some(TEXTURE_2D));
            assert_eq!(status(&mut c, &r, fb), FRAMEBUFFER_COMPLETE);
            // Detached again.
            c.fb_texture(&r, fb, COLOR_ATTACHMENT0 + 1, 0, 0, Some(TEXTURE_2D));
            assert_eq!(status(&mut c, &r, fb), FRAMEBUFFER_COMPLETE);
            assert_eq!(c.fb_status(0), FRAMEBUFFER_COMPLETE);
        }

        #[test]
        fn cube_faces_and_layers_attach() {
            let Some((mut c, r)) = setup() else { return };
            let gl = &r.gl;
            let fb = c.new_fb(gl);
            let cube = c.new_texture(gl, TEXTURE_CUBE_MAP);
            c.tex_storage(gl, cube, 1, 0x8058, 8, 8, 1);
            c.fb_texture(&r, fb, COLOR_ATTACHMENT0, cube, 0, Some(0x8517)); // +Y
            assert_eq!(status(&mut c, &r, fb), FRAMEBUFFER_COMPLETE);
            let face = unsafe {
                gl.get_framebuffer_attachment_parameter_i32(
                    DRAW_FRAMEBUFFER,
                    COLOR_ATTACHMENT0,
                    0x8cd3,
                )
            };
            assert_eq!(face, 0x8517);
            let array = c.new_texture(gl, TEXTURE_2D_ARRAY);
            c.tex_storage(gl, array, 1, 0x8058, 8, 8, 4);
            c.fb_texture(&r, fb, COLOR_ATTACHMENT0, array, 0, None);
            assert_eq!(status(&mut c, &r, fb), FRAMEBUFFER_COMPLETE);
            let (name, layer) = unsafe {
                (
                    gl.get_framebuffer_attachment_parameter_i32(
                        DRAW_FRAMEBUFFER,
                        COLOR_ATTACHMENT0,
                        0x8cd1,
                    ),
                    gl.get_framebuffer_attachment_parameter_i32(
                        DRAW_FRAMEBUFFER,
                        COLOR_ATTACHMENT0,
                        0x8cd4,
                    ),
                )
            };
            assert_ne!(name, 0);
            assert_eq!(layer, 0);
        }

        const VS: &str = "#version 330 core
            layout(location = 0) in vec2 p;
            void main() { gl_Position = vec4(p, 0.5, 1.0); }";
        const FS: &str = "#version 330 core
            out vec4 o;
            void main() { o = vec4(gl_FragCoord.z, 0.0, 0.0, 1.0); }";

        fn shader(c: &mut Core, gl: &Gl, kind: u32, src: &str) -> u32 {
            let s = c.new_shader(kind);
            c.shaders.get_mut(&s).unwrap().source = src.into();
            c.compile(gl, s);
            assert!(c.shaders[&s].ok, "{}", c.shaders[&s].log);
            s
        }

        fn program(c: &mut Core, gl: &Gl) -> (u32, u32, u32) {
            let (vs, fs) = (
                shader(c, gl, VERTEX_SHADER, VS),
                shader(c, gl, FRAGMENT_SHADER, FS),
            );
            let p = c.new_program(gl);
            c.attach(gl, p, vs, true);
            c.attach(gl, p, fs, true);
            c.link(gl, p);
            assert!(c.programs[&p].linked, "{}", c.programs[&p].log);
            (p, vs, fs)
        }

        #[test]
        fn shader_deleted_while_attached_stays_until_detached() {
            let Some((mut c, r)) = setup() else { return };
            let gl = &r.gl;
            let (p, vs, fs) = program(&mut c, gl);
            c.delete_shader(gl, vs);
            assert!(c.shaders[&vs].delete_pending && c.shaders[&vs].ok);
            // The program still links with it.
            c.link(gl, p);
            assert!(c.programs[&p].linked, "{}", c.programs[&p].log);
            c.attach(gl, p, vs, false);
            assert!(!c.shaders.contains_key(&vs));
            // Deleting the program deletes its flagged shaders.
            c.delete_shader(gl, fs);
            assert!(c.shaders.contains_key(&fs));
            c.delete_program(gl, p);
            assert!(!c.shaders.contains_key(&fs));
            // A shader attached nowhere goes at once.
            let s = shader(&mut c, gl, VERTEX_SHADER, VS);
            c.delete_shader(gl, s);
            assert!(!c.shaders.contains_key(&s));
        }

        /// gl_FragCoord.z (as a byte) of a full-screen triangle at NDC z 0.5.
        fn draw_depth(c: &mut Core, r: &mut Renderer, prog: u32) -> u8 {
            let gl = &r.gl;
            unsafe {
                c.sync_fb(r);
                gl.disable(glow::DEPTH_TEST);
                gl.disable(glow::SCISSOR_TEST);
                gl.use_program(Some(c.programs[&prog].be));
                c.be_program = Some(prog);
                c.program = prog;
                c.send_flip_depth(gl);
                let vao = gl.create_vertex_array().unwrap();
                gl.bind_vertex_array(Some(vao));
                c.be_vao = None;
                let b = gl.create_buffer().unwrap();
                gl.bind_buffer(ARRAY_BUFFER, Some(b));
                let v: [f32; 6] = [-1., -1., 3., -1., -1., 3.];
                let bytes: Vec<u8> = v.iter().flat_map(|f| f.to_le_bytes()).collect();
                gl.buffer_data_u8_slice(ARRAY_BUFFER, &bytes, STATIC_DRAW);
                gl.enable_vertex_attrib_array(0);
                gl.vertex_attrib_pointer_f32(0, 2, FLOAT, false, 8, 0);
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
            }
            let mut px = [0u8; 4];
            r.read_rect(32, 32, 1, 1, &mut px);
            px[0]
        }

        #[test]
        fn reversed_depth_range_is_flipped() {
            let Some((mut c, mut r)) = setup() else {
                return;
            };
            let (p, _, _) = program(&mut c, &r.gl);
            // GLES itself takes near > far: the reference (window z 1 - 0.75 = 0.25).
            unsafe { r.gl.depth_range_f32(1., 0.) };
            let reference = draw_depth(&mut c, &mut r, p);
            assert!((reference as i32 - 64).abs() <= 1, "{reference}");
            // As WebGL needs it: the range set the right way round, z negated.
            c.set_depth_range(&r.gl, 1., 0.);
            assert!(c.flip_depth);
            assert_eq!(draw_depth(&mut c, &mut r, p), reference);
            // The usual range: 0.75.
            c.set_depth_range(&r.gl, 0., 1.);
            assert!((draw_depth(&mut c, &mut r, p) as i32 - 191).abs() <= 1);
        }

        #[test]
        fn read_pixels_into_a_pack_buffer() {
            let Some((mut c, mut r)) = setup() else {
                return;
            };
            unsafe {
                c.sync_fb(&r);
                r.gl.disable(glow::SCISSOR_TEST);
                r.gl.clear_color(1.0, 0.0, 1.0, 1.0);
                r.gl.clear(glow::COLOR_BUFFER_BIT);
            }
            let pbo = c.new_buffer();
            c.buffer_data(&r.gl, pbo, vec![7; 16], STATIC_DRAW);
            c.bound.insert(PIXEL_PACK_BUFFER, pbo);
            assert_eq!(c.read_pixels(&mut r, 0, 0, 2, 1, 4), None);
            assert_eq!(
                c.buffers[&pbo].data,
                [7, 7, 7, 7, 255, 0, 255, 255, 255, 0, 255, 255, 7, 7, 7, 7]
            );
            c.bound.insert(PIXEL_PACK_BUFFER, 0);
            assert_eq!(
                c.read_pixels(&mut r, 0, 0, 1, 1, 0),
                Some(vec![255, 0, 255, 255])
            );
        }

        #[test]
        fn index_buffers_rebind_vertex_array_0s_elements() {
            let Some((mut c, r)) = setup() else { return };
            let gl = &r.gl;
            let b = c.new_buffer();
            c.buffer_data(gl, b, vec![0; 6], STATIC_DRAW);
            // Vertex array 0 had no element buffer, as last sent.
            c.vaos.get_mut(&0).unwrap().emitted_element = Some(None);
            let h = c.be_buffer(gl, b, Kind::Index);
            assert!(h.is_some());
            // The backend's default vertex array now has it bound: what was sent is unknown.
            assert_eq!(c.vaos[&0].emitted_element, None);
            assert_eq!(c.be_vao, None);
            let bound = unsafe { gl.get_parameter_i32(glow::ELEMENT_ARRAY_BUFFER_BINDING) };
            assert_ne!(bound, 0);
        }
    }
}
