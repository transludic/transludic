// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// ffp_ps_key and probe_depth_bias_scale follow Wine; the rest is this
// project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/wined3d/utils.c:
//   Copyright 2002-2004 Jason Edmeades
//   Copyright 2003-2004 Raphael Junqueira
//   Copyright 2004 Christian Costa
//   Copyright 2005 Oliver Stieber
//   Copyright 2006-2008 Henri Verbeet
//   Copyright 2007-2008 Stefan Dösinger for CodeWeavers
//   Copyright 2009-2010 Henri Verbeet for CodeWeavers
// Wine 12.0-rc1 dlls/wined3d/swapchain.c:
//   Copyright 2002-2003 Jason Edmeades
//   Copyright 2002-2003 Raphael Junqueira
//   Copyright 2005 Oliver Stieber
//   Copyright 2007-2008 Stefan Dösinger for CodeWeavers
//   Copyright 2011 Henri Verbeet for CodeWeavers
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! The Direct3D 9 device's GL backend: GLES 3.0 natively (EGL, as opengl32's renderer) and
//! WebGL2 in the browser (opengl32/remote.rs records the same calls for the page). It reuses
//! opengl32's `Renderer` for the context, the frame framebuffer the window shows, and the
//! native readback; everything Direct3D-specific is here.
//!
//! - **Resources** stay in guest memory, where Lock hands them out: textures are uploaded
//!   (converted, format.rs) when drawn with after a lock; vertex and index data are uploaded
//!   per draw from the range the draw uses. Render targets and depth buffers live in GL only.
//! - **Orientation**: every render target is drawn with Direct3D's row 0 at GL's row 0 (y is
//!   flipped in the vertex stage, glsl::POSITION_FIXUP), so render targets, uploaded textures and
//!   StretchRect all share one orientation; only Present flips, into the frame the window shows.
//! - **Programs** pair a vertex half (fixed function, ffp.rs, or a translated shader, glsl.rs)
//!   with a pixel half, keyed by the state they depend on.
//! - **Threads**: natively the EGL context is current on the thread that made the device; GL
//!   work asked for on another thread (Hitman presents from a loading thread) is skipped and
//!   counted.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use super::format::{self, GlFormat};
use super::pipeline::{self, PipelineKey, ViewKey};
use super::shader::{self, usage};
use super::{Kind, Object, State, ffp, glsl};
use crate::fxhash::FxHashMap as HashMap;
#[cfg(target_family = "wasm")]
use crate::opengl32::remote::{
    Buffer, Framebuffer, Handle as Sampler, Program, Texture, UniformLocation, VertexArray,
};
use crate::opengl32::render::{Gl, Renderer};
#[cfg(not(target_family = "wasm"))]
use glow::{
    Buffer, Framebuffer, HasContext, Program, Sampler, Texture, UniformLocation, VertexArray,
};
use runtime::Context;
use std::sync::Mutex;

// GL enums used here (GLES 3.0).
const TEXTURE_2D: u32 = 0x0de1;
const TEXTURE_3D: u32 = 0x806f;
const TEXTURE_CUBE_MAP: u32 = 0x8513;
const TEXTURE_CUBE_MAP_POSITIVE_X: u32 = 0x8515;
const TEXTURE0: u32 = 0x84c0;
const TEXTURE_MAX_LEVEL: u32 = 0x813d;
const TEXTURE_BASE_LEVEL: u32 = 0x813c;
const TEXTURE_MIN_FILTER: u32 = 0x2801;
const TEXTURE_MAG_FILTER: u32 = 0x2800;
const TEXTURE_WRAP_S: u32 = 0x2802;
const TEXTURE_WRAP_T: u32 = 0x2803;
const TEXTURE_WRAP_R: u32 = 0x8072;
const TEXTURE_MIN_LOD: u32 = 0x813a;
const TEXTURE_MAX_LOD: u32 = 0x813b;
const NEAREST: i32 = 0x2600;
const LINEAR: i32 = 0x2601;
const NEAREST_MIPMAP_NEAREST: i32 = 0x2700;
const LINEAR_MIPMAP_NEAREST: i32 = 0x2701;
const NEAREST_MIPMAP_LINEAR: i32 = 0x2702;
const LINEAR_MIPMAP_LINEAR: i32 = 0x2703;
const REPEAT: i32 = 0x2901;
const CLAMP_TO_EDGE: i32 = 0x812f;
const MIRRORED_REPEAT: i32 = 0x8370;
const FRAMEBUFFER: u32 = 0x8d40;
const READ_FRAMEBUFFER: u32 = 0x8ca8;
const DRAW_FRAMEBUFFER: u32 = 0x8ca9;
const COLOR_ATTACHMENT0: u32 = 0x8ce0;
const DEPTH_ATTACHMENT: u32 = 0x8d00;
const DEPTH_STENCIL_ATTACHMENT: u32 = 0x821a;
const COLOR_BUFFER_BIT: u32 = 0x4000;
const DEPTH_BUFFER_BIT: u32 = 0x0100;
const STENCIL_BUFFER_BIT: u32 = 0x0400;
const ARRAY_BUFFER: u32 = 0x8892;
const ELEMENT_ARRAY_BUFFER: u32 = 0x8893;
const STREAM_DRAW: u32 = 0x88e0;
const STATIC_DRAW: u32 = 0x88e4;
const DYNAMIC_DRAW: u32 = 0x88e8;
const VERTEX_SHADER: u32 = 0x8b31;
const FRAGMENT_SHADER: u32 = 0x8b30;
const DEPTH_TEST: u32 = 0x0b71;
const STENCIL_TEST: u32 = 0x0b90;
const BLEND: u32 = 0x0be2;
const CULL_FACE: u32 = 0x0b44;
const SCISSOR_TEST: u32 = 0x0c11;
const POLYGON_OFFSET_FILL: u32 = 0x8037;
const FRONT: u32 = 0x0404;
const BACK: u32 = 0x0405;
const FRONT_AND_BACK: u32 = 0x0408;
const CCW: u32 = 0x0901;
const UNSIGNED_SHORT: u32 = 0x1403;
const UNSIGNED_INT: u32 = 0x1405;
const UNPACK_ALIGNMENT: u32 = 0x0cf5;
const PACK_ALIGNMENT: u32 = 0x0d05;
const RGBA: u32 = 0x1908;
/// The texture unit uploads bind on, apart from the 16 units draws use.
const UPLOAD_UNIT: u32 = 31;
const UNSIGNED_BYTE: u32 = 0x1401;

// Direct3D render states used here (D3DRENDERSTATETYPE).
pub mod rs {
    pub const ZENABLE: usize = 7;
    pub const FILLMODE: usize = 8;
    pub const SHADEMODE: usize = 9;
    pub const ZWRITEENABLE: usize = 14;
    pub const ALPHATESTENABLE: usize = 15;
    pub const SRCBLEND: usize = 19;
    pub const DESTBLEND: usize = 20;
    pub const CULLMODE: usize = 22;
    pub const ZFUNC: usize = 23;
    pub const ALPHAREF: usize = 24;
    pub const ALPHAFUNC: usize = 25;
    pub const ALPHABLENDENABLE: usize = 27;
    pub const FOGENABLE: usize = 28;
    pub const SPECULARENABLE: usize = 29;
    pub const FOGCOLOR: usize = 34;
    pub const FOGTABLEMODE: usize = 35;
    pub const FOGSTART: usize = 36;
    pub const FOGEND: usize = 37;
    pub const FOGDENSITY: usize = 38;
    pub const RANGEFOGENABLE: usize = 48;
    pub const STENCILENABLE: usize = 52;
    pub const STENCILFAIL: usize = 53;
    pub const STENCILZFAIL: usize = 54;
    pub const STENCILPASS: usize = 55;
    pub const STENCILFUNC: usize = 56;
    pub const STENCILREF: usize = 57;
    pub const STENCILMASK: usize = 58;
    pub const STENCILWRITEMASK: usize = 59;
    pub const TEXTUREFACTOR: usize = 60;
    pub const CLIPPING: usize = 136;
    pub const LIGHTING: usize = 137;
    pub const VERTEXBLEND: usize = 151;
    pub const CLIPPLANEENABLE: usize = 152;
    pub const AMBIENT: usize = 139;
    pub const FOGVERTEXMODE: usize = 140;
    pub const COLORVERTEX: usize = 141;
    pub const LOCALVIEWER: usize = 142;
    pub const NORMALIZENORMALS: usize = 143;
    pub const DIFFUSEMATERIALSOURCE: usize = 145;
    pub const SPECULARMATERIALSOURCE: usize = 146;
    pub const AMBIENTMATERIALSOURCE: usize = 147;
    pub const EMISSIVEMATERIALSOURCE: usize = 148;
    pub const POINTSIZE: usize = 154;
    pub const POINTSIZE_MIN: usize = 155;
    pub const POINTSPRITEENABLE: usize = 156;
    pub const POINTSCALEENABLE: usize = 157;
    pub const POINTSCALE_A: usize = 158;
    pub const POINTSCALE_B: usize = 159;
    pub const POINTSCALE_C: usize = 160;
    pub const POINTSIZE_MAX: usize = 166;
    pub const COLORWRITEENABLE: usize = 168;
    pub const COLORWRITEENABLE1: usize = 190;
    pub const COLORWRITEENABLE2: usize = 191;
    pub const COLORWRITEENABLE3: usize = 192;
    pub const BLENDOP: usize = 171;
    pub const SCISSORTESTENABLE: usize = 174;
    pub const SLOPESCALEDEPTHBIAS: usize = 175;
    pub const TWOSIDEDSTENCILMODE: usize = 185;
    pub const CCW_STENCILFAIL: usize = 186;
    pub const CCW_STENCILZFAIL: usize = 187;
    pub const CCW_STENCILPASS: usize = 188;
    pub const CCW_STENCILFUNC: usize = 189;
    pub const BLENDFACTOR: usize = 193;
    pub const SRGBWRITEENABLE: usize = 194;
    pub const DEPTHBIAS: usize = 195;
    pub const SEPARATEALPHABLENDENABLE: usize = 206;
    pub const SRCBLENDALPHA: usize = 207;
    pub const DESTBLENDALPHA: usize = 208;
    pub const BLENDOPALPHA: usize = 209;
}

/// Texture stage states (D3DTEXTURESTAGESTATETYPE).
pub mod tss {
    pub const COLOROP: usize = 1;
    pub const COLORARG1: usize = 2;
    pub const COLORARG2: usize = 3;
    pub const ALPHAOP: usize = 4;
    pub const ALPHAARG1: usize = 5;
    pub const ALPHAARG2: usize = 6;
    pub const BUMPENVMAT00: usize = 7;
    pub const TEXCOORDINDEX: usize = 11;
    pub const BUMPENVLSCALE: usize = 22;
    pub const BUMPENVLOFFSET: usize = 23;
    pub const TEXTURETRANSFORMFLAGS: usize = 24;
    pub const COLORARG0: usize = 26;
    pub const ALPHAARG0: usize = 27;
    pub const RESULTARG: usize = 28;
    pub const CONSTANT: usize = 32;
}

/// Sampler states (D3DSAMPLERSTATETYPE).
pub mod ss {
    pub const ADDRESSU: usize = 1;
    pub const ADDRESSV: usize = 2;
    pub const ADDRESSW: usize = 3;
    pub const MAGFILTER: usize = 5;
    pub const MINFILTER: usize = 6;
    pub const MIPFILTER: usize = 7;
    pub const MAXMIPLEVEL: usize = 9;
    pub const MAXANISOTROPY: usize = 10;
}

/// The arguments of a draw.
#[derive(Clone, Copy, Debug)]
pub struct Draw {
    pub prim: u32,
    pub count: u32,
    /// Non-indexed: the first vertex. Indexed: the base vertex index.
    pub start: i32,
    /// Indexed: the first index, and the vertex range the indices address.
    pub indexed: Option<(u32, u32, u32)>,
    /// DrawPrimitiveUP / DrawIndexedPrimitiveUP: vertices (address, stride) and indices
    /// (address, D3DFMT_INDEX16/32).
    pub up: Option<(u32, u32)>,
    pub up_indices: Option<(u32, u32)>,
}

/// A GL texture standing for a Direct3D texture or surface (keyed by the owning object).
struct Tex {
    tex: Texture,
    target: u32,
    gl: GlFormat,
    levels: u32,
    /// Last GL_TEXTURE_BASE_LEVEL set on this texture (SetLOD).
    base_level: u32,
    /// Bytes of GL storage (all levels and faces), for THESEUS_D3D9_STATS.
    bytes: u64,
    /// Per-subresource `Object::data_gen` last uploaded for D3DPOOL_SYSTEMMEM textures.
    uploaded_gen: Vec<u32>,
    /// `(current_palette, palette_version)` last used to convert a P8/A8P8 texture.
    uploaded_palette: Option<(u32, u64)>,
}

enum Trash {
    Texture(Texture),
    Framebuffer(Framebuffer),
    Program(Program),
    Buffer(Buffer),
}

/// What the GL context is known to hold, so a draw sets only what differs from the last one
/// (THESEUS_D3D9_CACHE=0: everything, every draw). Operations other than draws (Clear,
/// StretchRect, Present, read-backs) set GL state their own way: `with` forgets all of it
/// around them.
#[derive(Default)]
struct GlState {
    pipeline: Option<PipelineKey>,
    view: Option<ViewKey>,
    fbo: Option<Framebuffer>,
    program: Option<Program>,
    active: Option<u32>,
    /// Per texture unit: the texture bound (target and texture; None: unbound), if known.
    bound: [Option<Option<(u32, Texture)>>; 16],
    /// Per unit: whether its sampler object is bound, and the parameters it was given (min
    /// filter, mag filter, wrap s/t/r, min LOD).
    sampler_bound: u16,
    sampler_params: [Option<[i32; 6]>; 16],
    /// The buffer bound to ARRAY_BUFFER, if known.
    array_buffer: Option<Buffer>,
    /// Per attribute location of the VAO: the buffer and the vertexAttribPointer arguments
    /// (size, type, normalized, stride, offset) it was given, if known.
    attribs: [Option<(Buffer, i32, u32, bool, i32, i32)>; 16],
    /// Last depth-bias scale factor (float bits) applied to `gl.polygon_offset`.
    depth_bias_scale: u32,
}

/// One vertex or pixel half of a program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum VsHalf {
    Ffp(ffp::VsKey),
    Shader(u32, glsl::VsKey),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum PsHalf {
    Ffp(ffp::PsKey),
    Shader(u32, glsl::PsKey),
}

struct Prog {
    program: Program,
    /// Uniforms by name: located once, and the words last uploaded (skipped when unchanged).
    uniforms: HashMap<&'static str, (Option<UniformLocation>, Vec<u32>)>,
    /// Translated vertex shader: (input register, usage, usage index), and constants to upload.
    vs_inputs: Vec<(u8, u8, u8)>,
    vs_consts: usize,
    ps_consts: usize,
    vs_defs: Vec<(u16, [u32; 4])>,
    ps_defs: Vec<(u16, [u32; 4])>,
    /// True for ps_1_1..ps_1_4: clamp uploaded `ps_const_f` values once to [-1.0, 1.0].
    ps_clamp_consts: bool,
    /// Samplers the pixel half reads (bit per stage).
    samplers: u16,
}

pub struct Backend {
    /// Cached `glPolygonOffset` constant-bias scale factor per GL depth internal format
    /// (Wine: dlls/wined3d/utils.c wined3d_adapter_find_polyoffset_scale).
    depth_bias_scales: HashMap<u32, f32>,
    /// The renderer (holds the GL context).
    r: Renderer,
    /// The thread the context is current on (native).
    thread: u32,
    skipped: u64,
    /// read_depth's depth-to-colour program, made at its first use.
    depth_read: Option<Program>,
    /// write_depth's program (depth from an RGBA8 texture into gl_FragDepth).
    depth_write: Option<Program>,
    textures: HashMap<u32, Tex>,
    fbos: HashMap<([Option<(u32, u32)>; 4], Option<(u32, u32)>), Framebuffer>,
    /// WebGL: depth textures standing in for a depth surface larger than the render target it
    /// draws with, per (depth surface's owner, size) (see framebuffer).
    depth_fit: HashMap<(u32, u32, u32), Texture>,
    programs: HashMap<(VsHalf, PsHalf), Prog>,
    vao: VertexArray,
    vbufs: Vec<Buffer>,
    ibuf: Buffer,
    samplers: Vec<Sampler>,
    /// 1x1 (0, 0, 0, 255) dummy textures for unbound 2D, Cube, and 3D samplers
    /// (Wine: dlls/d3d9/tests/visual.c:16973-17001).
    dummies: [Texture; 3],
    /// Attribute arrays enabled now.
    enabled: u32,
    /// Attribute arrays stepping once per instance now (vertex attrib divisor 1, set_divisors).
    divisors: u32,
    /// Attribute arrays of stride-0 streams (the largest divisor, set_divisors).
    constants: u32,
    /// Streams the last setup_vertices uploaded from guest memory (a flat draw needs one).
    uploaded_streams: usize,
    /// The size of the render target drawn to now.
    rt_size: (u32, u32),
    frame: Vec<u8>,
    /// GL objects of freed Direct3D objects, deleted on the context's thread.
    trash: Vec<Trash>,
    palette: [[u8; 4]; 256],
    /// The screen's palette and the objects converted through it (set_screen_palette).
    screen_palette: [[u8; 4]; 256],
    screen: Vec<u32>,
    /// THESEUS_D3D9_STATS: per-frame counters, logged every STATS_FRAMES frames.
    stats: Option<Stats>,
    /// THESEUS_D3D9_CACHE (default on): the caches below and in GlState.
    caching: bool,
    cache: GlState,
    /// Vertex and index buffers kept in GL buffers, by object (uploaded whole on first use,
    /// then the ranges locked since).
    buffers: HashMap<u32, Buffer>,
    /// Vertex shaders' input registers: (register, usage, usage index), by object.
    /// Parsed vertex shader dcls and SM3 extra-interpolator links, cached per shader object.
    vs_dcls: HashMap<u32, (Vec<(u8, u8, u8)>, [u16; 3])>,
    /// Vertex declarations' elements, by object.
    decls: HashMap<u32, Vec<Element>>,
    /// DXT textures are stored as S3TC blocks (the context has S3TC, and THESEUS_D3D9_DXT isn't
    /// `decode`); otherwise decoded to RGBA8.
    s3tc: bool,
    /// DXT formats (FourCCs) decoded even with S3TC: THESEUS_D3D9_DXT=decode:DXT3,DXT5.
    dxt_decode: Vec<u32>,
    /// Textures alive and their GL storage: (count, bytes, bytes as S3TC blocks).
    tex_live: (u64, u64, u64),
}

/// THESEUS_D3D9_STATS counters, since the last report.
#[derive(Default)]
struct Stats {
    frames: u32,
    draws: u64,
    /// Draws from GL buffers (draw_buffers), the rest uploading per draw.
    buffer_draws: u64,
    /// Vertex and index bytes handed to GL.
    upload: u64,
    /// Texture levels uploaded, their bytes handed to GL, and the time converting and handing
    /// them over (recording them, on the web).
    tex_uploads: u64,
    tex_bytes: u64,
    tex_ns: u64,
    /// The same for DXT levels (as blocks or decoded): (levels, bytes, ns).
    dxt: (u64, u64, u64),
    /// Time spent in the backend (GL calls natively; recording them on the web).
    backend_ns: u64,
    /// Uploads per texture (owner): levels, bytes, and the first level's size and format, for
    /// finding what is uploaded again and again.
    by_tex: HashMap<u32, (u32, u64, u32, u32, u32)>,
    /// When the report period started.
    since: u64,
}

const STATS_FRAMES: u32 = 300;

// The backend is used from one guest thread at a time (gil.rs), and natively only from the
// thread its context is current on (checked in `with`).
unsafe impl Send for Backend {}

static BACKEND: Mutex<Option<Backend>> = Mutex::new(None);

/// BACKEND, recovered if a panic while it was held poisoned it (logged once; the panic itself
/// was reported where it happened). The backend carries on with the state it had.
fn backend_lock() -> std::sync::MutexGuard<'static, Option<Backend>> {
    BACKEND.lock().unwrap_or_else(|e| {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            log::error!(
                "d3d9: an earlier panic poisoned the GL backend's lock; carrying on with its state"
            )
        });
        e.into_inner()
    })
}

/// Create the backend for a device whose back buffer is `width` x `height`.
pub fn init(thread: u32, width: u32, height: u32) {
    // THESEUS_D3D9_CS: the context is made (current) on the render thread (cs.rs).
    super::cs::sync(|| init_here(thread, width, height))
}

fn init_here(thread: u32, width: u32, height: u32) {
    let mut b = backend_lock();
    if b.is_some() {
        return;
    }
    let (w, h) = crate::user32::host_window_size().unwrap_or((width, height));
    match create(thread, w, h) {
        Ok(backend) => *b = Some(backend),
        Err(e) => log::error!("d3d9: no GL backend: {e}"),
    }
}

/// Make the backend again after a lost device (mod.rs rebuild_backend): the old one's GL objects
/// were the lost context's, and the page's WebGL (web/webgl.ts) forgot them when the context came
/// back; the new one numbers its objects from the start and fills each from its guest copy when
/// it makes it.
pub fn recreate(thread: u32, width: u32, height: u32) {
    // (The old backend's GL objects are deleted where its context is current.)
    super::cs::sync(|| {
        // A poisoned lock is taken too: a Reset after a panic makes the backend afresh.
        backend_lock().take();
        init_here(thread, width, height);
    })
}

fn create(thread: u32, w: u32, h: u32) -> Result<Backend, String> {
    #[cfg(not(target_family = "wasm"))]
    let gl = crate::opengl32::egl::create()?;
    #[cfg(target_family = "wasm")]
    let gl = crate::opengl32::remote::Gl::new();
    let r = Renderer::new(gl, w, h)?;
    #[cfg(target_family = "wasm")]
    r.gl.core_profile();
    let gl = &r.gl;
    // S3TC: WebGL's name (the page's probe), or GL's natively.
    let ext = gl
        .supported_extensions()
        .iter()
        .find(|e| *e == "WEBGL_compressed_texture_s3tc" || *e == "GL_EXT_texture_compression_s3tc")
        .cloned();
    let dxt_env = host::env_var("THESEUS_D3D9_DXT");
    let decode = dxt_env.as_deref() == Some("decode");
    let dxt_decode: Vec<u32> = dxt_env
        .as_deref()
        .and_then(|v| v.strip_prefix("decode:"))
        .map(|l| {
            l.split(',')
                .filter(|f| f.len() == 4)
                .map(|f| u32::from_le_bytes(f.as_bytes().try_into().unwrap()))
                .collect()
        })
        .unwrap_or_default();
    let s3tc = ext.is_some() && !decode;
    match &ext {
        Some(e) if s3tc => log::info!("d3d9: DXT textures: uploaded as S3TC blocks ({e})"),
        Some(e) => log::info!(
            "d3d9: DXT textures: decoded to RGBA8 (THESEUS_D3D9_DXT=decode; {e} is there)"
        ),
        None => log::info!("d3d9: DXT textures: decoded to RGBA8 (no S3TC extension)"),
    }
    unsafe {
        let vao = gl.create_vertex_array()?;
        let mut vbufs = Vec::new();
        for _ in 0..16 {
            vbufs.push(gl.create_buffer()?);
        }
        let ibuf = gl.create_buffer()?;
        let mut samplers = Vec::new();
        for _ in 0..20 {
            samplers.push(gl.create_sampler()?);
        }
        let px = [0u8, 0, 0, 255];
        let make_dummy = |target: u32| -> Result<Texture, String> {
            let t = gl.create_texture()?;
            gl.active_texture(TEXTURE0 + UPLOAD_UNIT);
            gl.bind_texture(target, Some(t));
            gl.tex_parameter_i32(target, TEXTURE_MIN_FILTER, NEAREST as i32);
            gl.tex_parameter_i32(target, TEXTURE_MAG_FILTER, NEAREST as i32);
            if target == TEXTURE_3D {
                gl.tex_storage_3d(target, 1, format::GL_RGBA8, 1, 1, 1);
                gl.tex_sub_image_3d(
                    target,
                    0,
                    0,
                    0,
                    0,
                    1,
                    1,
                    1,
                    RGBA,
                    UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(&px)),
                );
            } else if target == TEXTURE_CUBE_MAP {
                gl.tex_storage_2d(target, 1, format::GL_RGBA8, 1, 1);
                for f in 0..6u32 {
                    gl.tex_sub_image_2d(
                        TEXTURE_CUBE_MAP_POSITIVE_X.wrapping_add(f),
                        0,
                        0,
                        0,
                        1,
                        1,
                        RGBA,
                        UNSIGNED_BYTE,
                        glow::PixelUnpackData::Slice(Some(&px)),
                    );
                }
            } else {
                gl.tex_storage_2d(target, 1, format::GL_RGBA8, 1, 1);
                gl.tex_sub_image_2d(
                    target,
                    0,
                    0,
                    0,
                    1,
                    1,
                    RGBA,
                    UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(&px)),
                );
            }
            gl.bind_texture(target, None);
            Ok(t)
        };
        let dummies = [
            make_dummy(TEXTURE_2D)?,
            make_dummy(TEXTURE_CUBE_MAP)?,
            make_dummy(TEXTURE_3D)?,
        ];
        log::info!("d3d9: GL backend ready, window {w}x{h}");
        Ok(Backend {
            thread,
            skipped: 0,
            depth_read: None,
            depth_write: None,
            textures: HashMap::default(),
            fbos: HashMap::default(),
            depth_fit: HashMap::default(),
            programs: HashMap::default(),
            vao,
            vbufs,
            ibuf,
            samplers,
            dummies,
            enabled: 0,
            divisors: 0,
            constants: 0,
            uploaded_streams: 0,
            rt_size: (w, h),
            frame: Vec::new(),
            trash: Vec::new(),
            palette: [[255; 4]; 256],
            screen_palette: [[255; 4]; 256],
            screen: Vec::new(),
            stats: host::env_var("THESEUS_D3D9_STATS").map(|_| Stats {
                since: host::host().time_ns(),
                ..Default::default()
            }),
            caching: host::env_var("THESEUS_D3D9_CACHE").is_none_or(|v| v != "0"),
            cache: GlState::default(),
            buffers: HashMap::default(),
            vs_dcls: HashMap::default(),
            decls: HashMap::default(),
            s3tc,
            dxt_decode,
            tex_live: (0, 0, 0),
            depth_bias_scales: HashMap::default(),
            r,
        })
    }
}

/// Run `f` on the backend, if there is one and this thread may use its context: an operation
/// that sets GL state its own way, so what the state cache knows is forgotten around it.
fn with<R>(gx: &Gx<'_>, f: impl FnOnce(&mut Backend) -> R) -> Option<R> {
    with_cache(gx, |b| {
        b.cache = GlState::default();
        let out = f(b);
        b.cache = GlState::default();
        out
    })
}

/// `with` for draws, which keep the state cache up to date. THESEUS_D3D9_CS: run on the render
/// thread, the caller waiting (the sync class; cs.rs), so GL is only ever called there.
fn with_cache<R>(gx: &Gx<'_>, f: impl FnOnce(&mut Backend) -> R) -> Option<R> {
    super::cs::sync(|| with_cache_here(gx, f))
}

fn with_cache_here<R>(gx: &Gx<'_>, f: impl FnOnce(&mut Backend) -> R) -> Option<R> {
    let mut g = backend_lock();
    let b = g.as_mut()?;
    #[cfg(not(target_family = "wasm"))]
    if gx.thread_id != b.thread {
        b.skipped = b.skipped.saturating_add(1);
        if b.skipped.is_power_of_two() {
            log::warn!(
                "d3d9: {} GL operations skipped on thread {} (the context is thread {}'s)",
                b.skipped,
                gx.thread_id,
                b.thread
            );
        }
        return None;
    }
    #[cfg(target_family = "wasm")]
    let _ = gx;
    if !b.trash.is_empty() {
        // Deleted objects come unbound, and natively their names may be given out again.
        b.cache = GlState::default();
    }
    for t in std::mem::take(&mut b.trash) {
        unsafe {
            match t {
                Trash::Texture(x) => b.r.gl.delete_texture(x),
                Trash::Framebuffer(x) => b.r.gl.delete_framebuffer(x),
                Trash::Program(x) => b.r.gl.delete_program(x),
                Trash::Buffer(x) => b.r.gl.delete_buffer(x),
            }
        }
    }
    if b.stats.is_none() {
        return Some(f(b));
    }
    let start = host::host().time_ns();
    let out = f(b);
    if let Some(s) = b.stats.as_mut() {
        s.backend_ns = s
            .backend_ns
            .saturating_add(host::host().time_ns().saturating_sub(start));
    }
    Some(out)
}

/// The vertex shader a draw runs, if any: none when the vertex layout has pretransformed
/// (POSITIONT, D3DFVF_XYZRHW) positions, which take the fixed-function path whatever shader is
/// bound (d3d9 visual.c test_fog draws XYZRHW with a shader still set and expects
/// pretransformed results).
// provenance: wine-informed dlls/wined3d/wined3d_private.h use_vs (position_transformed)
pub(super) fn vertex_shader_in_use(st: &State, elems: &[Element]) -> Option<u32> {
    if elems.iter().any(|e| e.usage == usage::POSITIONT) {
        return None;
    }
    st.objects
        .get(&st.vertex_shader)
        .filter(|o| o.kind == Some(Kind::VertexShader) && !o.blob.is_empty())
        .map(|_| st.vertex_shader)
}

/// A D3DFOGMODE (D3DRS_FOGTABLEMODE, D3DRS_FOGVERTEXMODE: NONE 0, EXP 1, EXP2 2, LINEAR 3) as the
/// shaders' fog formula (glsl::FragCommon::fog, ffp::VsKey::fog: 1 linear, 2 exp, 3 exp2; 0 none,
/// also for a value outside the enum). The two numberings differ: taking the D3D value as the
/// formula made EXP fog linear on (start, end) = (0, 1) by default, i.e. everything past
/// z = 0 fogged (the Thief II demo's fog option painted the whole view in its fog color).
/// Wine: dlls/wined3d/utils.c wined3d_ffp_get_fs_settings (WINED3D_FOG_EXP ->
/// WINED3D_FFP_PS_FOG_EXP ...), glsl_shader.c shader_glsl_generate_fog_code.
pub(super) fn fog_formula(d3d_mode: u32) -> u8 {
    match d3d_mode {
        3 => 1, // D3DFOG_LINEAR
        1 => 2, // D3DFOG_EXP
        2 => 3, // D3DFOG_EXP2
        _ => 0,
    }
}

impl Backend {
    /// A frame was presented: count it, and report every STATS_FRAMES frames.
    fn count_frame(&mut self) {
        let Some(s) = self.stats.as_mut() else {
            return;
        };
        s.frames += 1;
        if s.frames < STATS_FRAMES {
            return;
        }
        let now = host::host().time_ns();
        let n = s.frames as f64;
        log::info!(
            "d3d9 stats: {:.1} draws/frame ({:.1} from GL buffers), {:.1} KB vertices+indices/frame, backend {:.2} ms/frame, frame {:.2} ms",
            s.draws as f64 / n,
            s.buffer_draws as f64 / n,
            s.upload as f64 / n / 1024.0,
            s.backend_ns as f64 / n / 1e6,
            (now - s.since) as f64 / n / 1e6,
        );
        let (live, bytes, blocks) = self.tex_live;
        log::info!(
            "d3d9 stats: textures: {live} alive, {:.1} MB of GL storage ({:.1} MB as S3TC blocks); {} levels uploaded since, {:.1} MB, {:.1} ms converting; DXT {}: {} levels, {:.1} MB, {:.1} ms converting",
            bytes as f64 / 1048576.0,
            blocks as f64 / 1048576.0,
            s.tex_uploads,
            s.tex_bytes as f64 / 1048576.0,
            s.tex_ns as f64 / 1e6,
            if self.s3tc { "as blocks" } else { "decoded" },
            s.dxt.0,
            s.dxt.1 as f64 / 1048576.0,
            s.dxt.2 as f64 / 1e6,
        );
        let mut top: Vec<_> = s.by_tex.iter().collect();
        top.sort_by_key(|(_, v)| std::cmp::Reverse(v.1));
        for (owner, (n, b, w, h, f)) in top.into_iter().take(8) {
            log::info!(
                "d3d9 stats:   texture {owner:#x} {w}x{h} format {f:#x}: {n} levels uploaded, {:.1} MB",
                *b as f64 / 1048576.0
            );
        }
        *s = Stats {
            since: now,
            ..Default::default()
        };
    }

    fn count_draw(&mut self) {
        if let Some(s) = self.stats.as_mut() {
            s.draws += 1;
        }
    }

    fn count_upload(&mut self, upload: usize) {
        if let Some(s) = self.stats.as_mut() {
            s.upload += upload as u64;
        }
    }
}

/// An object was freed: drop what stands for it (its GL objects go when the context's thread
/// next draws: this may run on any thread).
fn forget_here(this: u32) {
    let mut g = BACKEND
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(b) = g.as_mut() else { return };
    if let Some(buf) = b.buffers.remove(&this) {
        b.trash.push(Trash::Buffer(buf));
    }
    b.vs_dcls.remove(&this);
    b.decls.remove(&this);
    if let Some(t) = b.textures.remove(&this) {
        b.tex_live.0 = b.tex_live.0.saturating_sub(1);
        b.tex_live.1 = b.tex_live.1.saturating_sub(t.bytes);
        if t.gl.convert == format::Convert::Blocks {
            b.tex_live.2 = b.tex_live.2.saturating_sub(t.bytes);
        }
        b.trash.push(Trash::Texture(t.tex));
        let fitted: Vec<_> = b
            .depth_fit
            .keys()
            .filter(|k| k.0 == this)
            .copied()
            .collect();
        for k in fitted {
            if let Some(t) = b.depth_fit.remove(&k) {
                b.trash.push(Trash::Texture(t));
            }
        }
        let stale: Vec<_> = b
            .fbos
            .keys()
            .filter(|(c, d)| {
                c.iter().flatten().any(|a| a.0 == this) || d.is_some_and(|d| d.0 == this)
            })
            .copied()
            .collect();
        for k in stale {
            if let Some(f) = b.fbos.remove(&k) {
                b.trash.push(Trash::Framebuffer(f));
            }
        }
    }
    let stale: Vec<_> = b
        .programs
        .keys()
        .filter(|(v, p)| {
            matches!(v, VsHalf::Shader(s, _) if *s == this)
                || matches!(p, PsHalf::Shader(s, _) if *s == this)
        })
        .copied()
        .collect();
    for k in stale {
        if let Some(p) = b.programs.remove(&k) {
            b.trash.push(Trash::Program(p.program));
        }
    }
}

/// A vertex shader's input registers and SM3 extra-interpolator semantics.
pub(super) fn vs_dcl_info(blob: &[u8]) -> (Vec<(u8, u8, u8)>, [u16; 3]) {
    let Ok(sh) = shader::parse(&shader::tokens(blob)) else {
        return (Vec::new(), [0; 3]);
    };
    let inputs = sh
        .ins
        .iter()
        .filter_map(|i| match (i.op, i.dst, i.decl) {
            (shader::op::DCL, Some(dst), Some(dc)) if dst.reg.ty == shader::reg::INPUT => {
                Some((dst.reg.num as u8, dc.usage, dc.index))
            }
            _ => None,
        })
        .collect();
    (inputs, super::wgsl::sm3_links(&sh))
}

/// A vertex shader's input registers: (register, usage, usage index) of its dcls.
pub(super) fn vs_input_dcls(blob: &[u8]) -> Vec<(u8, u8, u8)> {
    vs_dcl_info(blob).0
}

/// Uniform kinds as remote.rs numbers them: 0-3 float vectors of 1-4, 4-7 int, 13 mat3,
/// 14 mat4.
unsafe fn uniform(gl: &Gl, kind: u32, l: Option<&UniformLocation>, w: &[u32]) {
    if l.is_none() || w.is_empty() {
        return;
    }
    #[cfg(target_family = "wasm")]
    gl.uniform_words(kind, l, false, w);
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
            7 => gl.uniform_4_i32_slice(l, &i),
            13 => gl.uniform_matrix_3_f32_slice(l, false, &f),
            _ => gl.uniform_matrix_4_f32_slice(l, false, &f),
        }
    }
}

fn fw(v: &[f32]) -> Vec<u32> {
    v.iter().map(|x| x.to_bits()).collect()
}

/// D3DCOLOR (A8R8G8B8) as RGBA floats.
pub(super) fn color(c: u32) -> [f32; 4] {
    [
        ((c >> 16) & 255) as f32 / 255.0,
        ((c >> 8) & 255) as f32 / 255.0,
        (c & 255) as f32 / 255.0,
        (c >> 24) as f32 / 255.0,
    ]
}

pub(super) fn mat_mul(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    // Direct3D row-major, row vectors: (a * b)[r][c] = sum a[r][k] * b[k][c].
    let mut m = [0f32; 16];
    for r in 0..4 {
        for c in 0..4 {
            m[r * 4 + c] = (0..4).map(|k| a[r * 4 + k] * b[k * 4 + c]).sum();
        }
    }
    m
}

/// The inverse of a 4x4 matrix (Direct3D's row-major layout, as `transforms` holds it), None
/// when it is singular.
pub(super) fn invert(m: &[f32; 16]) -> Option<[f32; 16]> {
    let m: [f64; 16] = m.map(|v| v as f64);
    let mut inv = [0f64; 16];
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
    if det.abs() < 1e-30 {
        return None;
    }
    Some(inv.map(|v| (v / det) as f32))
}

pub(super) fn transpose(m: &[f32; 16]) -> [f32; 16] {
    let [
        m00,
        m01,
        m02,
        m03,
        m10,
        m11,
        m12,
        m13,
        m20,
        m21,
        m22,
        m23,
        m30,
        m31,
        m32,
        m33,
    ] = *m;
    [
        m00, m10, m20, m30, m01, m11, m21, m31, m02, m12, m22, m32, m03, m13, m23, m33,
    ]
}

/// Row vector `v` times matrix `m` (Direct3D's convention: v' = v M).
pub(super) fn transform4(m: &[f32; 16], v: [f32; 4]) -> [f32; 4] {
    let [x, y, z, w] = v;
    let [
        m00,
        m01,
        m02,
        m03,
        m10,
        m11,
        m12,
        m13,
        m20,
        m21,
        m22,
        m23,
        m30,
        m31,
        m32,
        m33,
    ] = *m;
    [
        x * m00 + y * m10 + z * m20 + w * m30,
        x * m01 + y * m11 + z * m21 + w * m31,
        x * m02 + y * m12 + z * m22 + w * m32,
        x * m03 + y * m13 + z * m23 + w * m33,
    ]
}

/// The inverse transpose of a matrix's upper 3x3, as GL's column-major mat3 of the row-vector
/// convention (normals transform as n * (M^-1)^T, and the column-major upload transposes).
/// With `legacy_lighting` (DirectDraw before 7), only the upper 3x3 is inverted; otherwise the
/// full 4x4 modelview is inverted first so non-affine matrices match Direct3D 7-9.
// provenance: wine-informed dlls/wined3d/utils.c compute_normal_matrix
// Wine: dlls/wined3d/utils.c compute_normal_matrix (invert_matrix vs invert_matrix_3d; a singular
// modelview is used unchanged, transposed as an inverse would be).
pub(super) fn normal_matrix(m: &[f32; 16], legacy_lighting: bool) -> [f32; 9] {
    let a = |r: usize, c: usize| m[r * 4 + c];
    let unchanged = || {
        [
            a(0, 0),
            a(1, 0),
            a(2, 0),
            a(0, 1),
            a(1, 1),
            a(2, 1),
            a(0, 2),
            a(1, 2),
            a(2, 2),
        ]
    };
    let affine = a(0, 3) == 0.0 && a(1, 3) == 0.0 && a(2, 3) == 0.0 && a(3, 3) == 1.0;
    if !legacy_lighting && !affine {
        return match invert(m) {
            Some(inv) => [
                inv[0], inv[4], inv[8], inv[1], inv[5], inv[9], inv[2], inv[6], inv[10],
            ],
            None => unchanged(),
        };
    }
    let det = a(0, 0) * (a(1, 1) * a(2, 2) - a(1, 2) * a(2, 1))
        - a(0, 1) * (a(1, 0) * a(2, 2) - a(1, 2) * a(2, 0))
        + a(0, 2) * (a(1, 0) * a(2, 1) - a(1, 1) * a(2, 0));
    if det.abs() < 1e-20 {
        return unchanged();
    }
    let inv = 1.0 / det;
    // Cofactor matrix / det = (M^-1)^T; uploaded column-major, GL sees its transpose, M^-1,
    // and GL's M^-1 * n (column vector) equals n * (M^-1)^T as a row vector.
    let cof = [
        a(1, 1) * a(2, 2) - a(1, 2) * a(2, 1),
        -(a(1, 0) * a(2, 2) - a(1, 2) * a(2, 0)),
        a(1, 0) * a(2, 1) - a(1, 1) * a(2, 0),
        -(a(0, 1) * a(2, 2) - a(0, 2) * a(2, 1)),
        a(0, 0) * a(2, 2) - a(0, 2) * a(2, 0),
        -(a(0, 0) * a(2, 1) - a(0, 1) * a(2, 0)),
        a(0, 1) * a(1, 2) - a(0, 2) * a(1, 1),
        -(a(0, 0) * a(1, 2) - a(0, 2) * a(1, 0)),
        a(0, 0) * a(1, 1) - a(0, 1) * a(1, 0),
    ];
    let mut out = [0f32; 9];
    for (o, c) in out.iter_mut().zip(cof.iter()) {
        *o = *c * inv;
    }
    out
}

/// A vertex element: stream, offset, D3DDECLTYPE, usage, usage index.
#[derive(Debug, Clone, Copy)]
pub struct Element {
    pub stream: u32,
    pub offset: u32,
    pub ty: u8,
    pub usage: u8,
    pub index: u8,
}

/// The elements of an FVF (all in stream 0), and its stride.
pub fn fvf_elements(fvf: u32) -> (Vec<Element>, u32) {
    let mut v = Vec::new();
    let mut off = 0;
    let mut push = |ty: u8, usage: u8, index: u8, size: u32| {
        v.push(Element {
            stream: 0,
            offset: off,
            ty,
            usage,
            index,
        });
        off += size;
    };
    // D3DFVF_POSITION_MASK (0x400e): XYZ 2, XYZRHW 4, XYZB1-5 6..0xe, XYZW 0x4002.
    match fvf & 0x400e {
        0x2 => push(2, usage::POSITION, 0, 12),
        0x4 => push(3, usage::POSITIONT, 0, 16),
        0x4002 => push(3, usage::POSITION, 0, 16),
        p @ 0x6..=0xe => {
            push(2, usage::POSITION, 0, 12);
            let blend = (p - 0x4) / 2; // XYZB1 = 0x6 -> 1 weight
            let mut weights = blend;
            let last_ubyte4 = fvf & 0x1000 != 0 || fvf & 0x8000 != 0;
            if last_ubyte4 {
                weights -= 1;
            }
            if weights > 0 {
                push((weights - 1) as u8, usage::BLENDWEIGHT, 0, 4 * weights);
            }
            if last_ubyte4 {
                push(
                    if fvf & 0x8000 != 0 { 4 } else { 5 },
                    usage::BLENDINDICES,
                    0,
                    4,
                );
            }
        }
        _ => {}
    }
    if fvf & 0x10 != 0 {
        push(2, usage::NORMAL, 0, 12);
    }
    if fvf & 0x20 != 0 {
        push(0, usage::PSIZE, 0, 4);
    }
    if fvf & 0x40 != 0 {
        push(4, usage::COLOR, 0, 4);
    }
    if fvf & 0x80 != 0 {
        push(4, usage::COLOR, 1, 4);
    }
    let count = (fvf >> 8) & 15;
    for i in 0..count.min(8) {
        // D3DFVF_TEXCOORDSIZE: 0 = 2D, 1 = 3D, 2 = 4D, 3 = 1D.
        let (ty, size) = match (fvf >> (16 + 2 * i)) & 3 {
            0 => (1, 8),
            1 => (2, 12),
            2 => (3, 16),
            _ => (0, 4),
        };
        push(ty, usage::TEXCOORD, i as u8, size);
    }
    (v, off)
}

/// The elements of a vertex declaration blob (D3DVERTEXELEMENT9: Stream u16, Offset u16, Type,
/// Method, Usage, UsageIndex).
pub fn decl_elements(blob: &[u8]) -> Vec<Element> {
    blob.chunks_exact(8)
        .take_while(|e| e[0] != 0xff)
        .filter(|e| e[4] != 17) // D3DDECLTYPE_UNUSED
        .map(|e| Element {
            stream: u16::from_le_bytes([e[0], e[1]]) as u32,
            offset: u16::from_le_bytes([e[2], e[3]]) as u32,
            ty: e[4],
            usage: e[6],
            index: e[7],
        })
        .collect()
}

/// GL attribute format of a D3DDECLTYPE: (components, type, normalized, bytes).
fn decl_type(ty: u8) -> (i32, u32, bool, u32) {
    const FLOAT: u32 = 0x1406;
    const UBYTE: u32 = 0x1401;
    const SHORT: u32 = 0x1402;
    const USHORT: u32 = 0x1403;
    const HALF: u32 = 0x140b;
    const INT_2_10_10_10: u32 = 0x8d9f;
    const UINT_2_10_10_10: u32 = 0x8368;
    match ty {
        0 => (1, FLOAT, false, 4),
        1 => (2, FLOAT, false, 8),
        2 => (3, FLOAT, false, 12),
        3 => (4, FLOAT, false, 16),
        4 => (4, UBYTE, true, 4),
        5 => (4, UBYTE, false, 4),
        6 => (2, SHORT, false, 4),
        7 => (4, SHORT, false, 8),
        8 => (4, UBYTE, true, 4),
        9 => (2, SHORT, true, 4),
        10 => (4, SHORT, true, 8),
        11 => (2, USHORT, true, 4),
        12 => (4, USHORT, true, 8),
        13 => (4, UINT_2_10_10_10, false, 4),
        14 => (4, INT_2_10_10_10, true, 4),
        15 => (2, HALF, false, 4),
        16 => (4, HALF, false, 8),
        _ => (4, FLOAT, false, 16),
    }
}

/// The fixed-function attribute location of a usage.
pub(super) fn ffp_location(usage_: u8, index: u8) -> Option<u32> {
    Some(match (usage_, index) {
        (usage::POSITION, 0) | (usage::POSITIONT, 0) => ffp::attr::POSITION,
        (usage::BLENDWEIGHT, 0) => ffp::attr::BLENDWEIGHT,
        (usage::BLENDINDICES, 0) => ffp::attr::BLENDINDICES,
        (usage::NORMAL, 0) => ffp::attr::NORMAL,
        (usage::PSIZE, 0) => ffp::attr::PSIZE,
        (usage::COLOR, 0) => ffp::attr::DIFFUSE,
        (usage::COLOR, 1) => ffp::attr::SPECULAR,
        (usage::TEXCOORD, i) if i < 8 => ffp::attr::TEXCOORD0 + i as u32,
        _ => return None,
    })
}

fn cmp_func(f: u32) -> u32 {
    0x0200 + (f.clamp(1, 8) - 1)
}

fn blend_factor(b: u32, alpha: bool) -> u32 {
    match b {
        1 => 0,
        2 => 1,
        3 => 0x0300,
        4 => 0x0301,
        5 | 12 => 0x0302,
        6 | 13 => 0x0303,
        7 => 0x0304,
        8 => 0x0305,
        9 => 0x0306,
        10 => 0x0307,
        11 => 0x0308,
        14 => {
            if alpha {
                0x8003
            } else {
                0x8001
            }
        }
        15 => {
            if alpha {
                0x8004
            } else {
                0x8002
            }
        }
        _ => 1,
    }
}

fn blend_eq(op: u32) -> u32 {
    match op {
        2 => 0x800a,
        3 => 0x800b,
        4 => 0x8007,
        5 => 0x8008,
        _ => 0x8006,
    }
}

fn stencil_op(op: u32) -> u32 {
    match op {
        2 => 0,
        3 => 0x1e01,
        4 => 0x1e02,
        5 => 0x1e03,
        6 => 0x150a,
        7 => 0x8507,
        8 => 0x8508,
        _ => 0x1e00,
    }
}

/// Where a surface lives: the object owning the GL texture, the GL target (2D or a cube face)
/// and the level.
pub(super) fn surface_place(st: &State, surface: u32) -> Option<(u32, u32, u32)> {
    let o = st.objects.get(&surface)?;
    if o.parent == 0 {
        return Some((surface, TEXTURE_2D, 0));
    }
    let p = st.objects.get(&o.parent)?;
    let idx = p.children.iter().position(|&c| c == surface)? as u32;
    let faces = if p.kind == Some(Kind::CubeTexture) {
        6
    } else {
        1
    };
    let levels = (p.children.len() as u32 / faces).max(1);
    let target = if faces == 6 {
        TEXTURE_CUBE_MAP_POSITIVE_X + idx / levels
    } else {
        TEXTURE_2D
    };
    Some((o.parent, target, idx % levels))
}

/// The GL storage of a texture (or standalone surface) `o`: its format's (format::gl_format),
/// except that sampled textures in L8, A8 and A8L8 are stored as R8 or RG8
/// (format::gl_format_compact) unless THESEUS_D3D9_LUM=rgba.
pub(super) fn texture_format(o: &Object) -> Option<GlFormat> {
    static RGBA: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let rgba = *RGBA.get_or_init(|| host::env_var("THESEUS_D3D9_LUM").as_deref() == Some("rgba"));
    if !rgba
        && matches!(
            o.kind,
            Some(Kind::Texture | Kind::CubeTexture | Kind::VolumeTexture)
        )
        && o.usage & (super::D3DUSAGE_RENDERTARGET | super::D3DUSAGE_DEPTHSTENCIL) == 0
        && let Some(f) = format::gl_format_compact(o.format)
    {
        return Some(f);
    }
    format::gl_format(o.format)
}

impl Backend {
    fn gl(&self) -> &Gl {
        &self.r.gl
    }

    /// The GL texture of `owner` (a texture, cube or volume texture, or a standalone surface),
    /// made on first use, with the levels changed in guest memory uploaded.
    fn texture(&mut self, gx: &Gx<'_>, st: &mut State, owner: u32) -> Option<&Tex> {
        let o = st.objects.get(&owner)?.clone();
        if !self.textures.contains_key(&owner) {
            let mut gl_fmt = texture_format(&o).unwrap_or_else(|| {
                log::warn!(
                    "d3d9: format {:#x} not supported, stored as RGBA8",
                    o.format
                );
                format::gl_format(format::fmt::A8R8G8B8).unwrap()
            });
            let (target, levels) = match o.kind {
                Some(Kind::Texture) => (TEXTURE_2D, o.children.len() as u32),
                Some(Kind::CubeTexture) => (TEXTURE_CUBE_MAP, o.children.len() as u32 / 6),
                Some(Kind::VolumeTexture) => (TEXTURE_3D, o.children.len() as u32),
                _ => (TEXTURE_2D, 1),
            };
            // AUTOGENMIPMAP: the generated chain under the one level the program sees.
            let levels = levels.max(o.gen_levels).max(1);
            // DXT as S3TC blocks: textures and cube textures whose top level is whole blocks
            // (WebGL, like Direct3D 9, wants level 0 in multiples of 4; levels below may be
            // smaller and are one block each). Volume textures and standalone surfaces (which
            // StretchRect may read through a framebuffer: blocks can't be attached) are decoded.
            if self.s3tc
                && matches!(o.kind, Some(Kind::Texture | Kind::CubeTexture))
                && o.width % 4 == 0
                && o.height % 4 == 0
                && !self.dxt_decode.contains(&o.format)
                && let Some(f) = format::gl_format_s3tc(o.format)
            {
                gl_fmt = f;
            }
            let faces = if target == TEXTURE_CUBE_MAP { 6 } else { 1 };
            let bytes: u64 = (0..levels)
                .map(|l| {
                    format::level_bytes(&gl_fmt, o.width >> l, o.height >> l)
                        * (o.depth.max(1) >> l).max(1) as u64
                })
                .sum::<u64>()
                * faces;
            let gl = self.gl();
            let tex = unsafe {
                let t = gl.create_texture().ok()?;
                gl.active_texture(TEXTURE0 + UPLOAD_UNIT);
                gl.bind_texture(target, Some(t));
                if target == TEXTURE_3D {
                    gl.tex_storage_3d(
                        target,
                        levels as i32,
                        gl_fmt.internal,
                        o.width as i32,
                        o.height as i32,
                        o.depth.max(1) as i32,
                    );
                } else {
                    gl.tex_storage_2d(
                        target,
                        levels as i32,
                        gl_fmt.internal,
                        o.width.max(1) as i32,
                        o.height.max(1) as i32,
                    );
                }
                gl.tex_parameter_i32(target, TEXTURE_BASE_LEVEL, 0);
                gl.tex_parameter_i32(target, TEXTURE_MAX_LEVEL, levels as i32 - 1);
                t
            };
            self.cache.active = Some(UPLOAD_UNIT);
            self.textures.insert(
                owner,
                Tex {
                    tex,
                    target,
                    gl: gl_fmt,
                    levels,
                    base_level: 0,
                    bytes,
                    uploaded_gen: Vec::new(),
                    uploaded_palette: None,
                },
            );
            self.tex_live.0 += 1;
            self.tex_live.1 += bytes;
            if gl_fmt.convert == format::Convert::Blocks {
                self.tex_live.2 += bytes;
            }
            // Contents written before the GL texture existed. SYSTEMMEM tracks upload
            // freshness via data_gen/uploaded_gen so Object::dirty stays intact for
            // UpdateTexture. Depth textures cannot be uploaded on GLES 3/WebGL2; avoid
            // falsely marking an unread/unwritten lockable depth buffer dirty on read_back.
            if o.pool != super::D3DPOOL_SYSTEMMEM && !gl_fmt.depth {
                if o.children.is_empty() {
                    if o.data != 0
                        && let Some(so) = st.objects.get_mut(&owner)
                    {
                        super::mark_dirty(so);
                        so.dirty_rows = None;
                    }
                } else {
                    for c in &o.children {
                        if let Some(co) = st.objects.get_mut(c)
                            && co.data != 0
                        {
                            super::mark_dirty(co);
                            co.dirty_rows = None;
                        }
                    }
                }
            }
        }
        // Upload the levels written since. SYSTEMMEM textures keep their dirty state for
        // UpdateTexture; direct sampling tracks uploads per level via data_gen/uploaded_gen.
        let sysmem = o.pool == super::D3DPOOL_SYSTEMMEM;
        let pal_ver = st
            .palette_versions
            .get(&st.current_palette)
            .copied()
            .unwrap_or(0);
        let pal_changed = self.textures.get_mut(&owner).is_some_and(|t| {
            super::palette_needs_upload(
                &mut t.uploaded_palette,
                o.format,
                self.screen.contains(&owner),
                st.current_palette,
                pal_ver,
            )
        });
        let parts: Vec<u32> = if o.children.is_empty() {
            vec![owner]
        } else {
            o.children.clone()
        };
        'parts: for (i, part) in parts.iter().enumerate() {
            let Some(po) = st.objects.get_mut(part) else {
                continue;
            };
            if po.data == 0 {
                continue;
            }
            let (rows, rect) = if sysmem {
                let Some(t) = self.textures.get_mut(&owner) else {
                    continue;
                };
                if !super::sysmem_needs_upload(&mut t.uploaded_gen, i, po.data_gen) && !pal_changed
                {
                    continue;
                }
                (None, None)
            } else {
                if !po.dirty && !pal_changed {
                    continue;
                }
                // Note (H63): if `po.locks != 0` (draw interleaved between LockRect and UnlockRect),
                // we upload the current bytes as Wine does, and `unlock_rect_locked` / `unlock_box_locked`
                // re-marks `dirty` on unlock when locked for writing so later writes are never lost.
                po.dirty = false;
                let rows = po.dirty_rows.take();
                let rect = po.dirty_rect.take();
                if pal_changed {
                    (None, None)
                } else {
                    (rows, rect)
                }
            };
            let po = po.clone();
            let t = &self.textures[&owner];
            if t.gl.depth {
                super::note_depth_upload_skipped(po.format);
                continue;
            }
            let (pitch, slice) = super::image_size(po.format, po.width, po.height);
            let palette = if self.screen.contains(&owner) {
                &self.screen_palette
            } else {
                &self.palette
            };
            let gl = &self.r.gl;
            // A cube's children: each face's levels in turn, as many as the program sees (one
            // for an AUTOGENMIPMAP cube, whose texture has the generated chain).
            let (target, level) = match t.target {
                TEXTURE_CUBE_MAP => {
                    let (level, face) = super::wgpu::child_place(i as u32, parts.len() as u32 / 6);
                    (TEXTURE_CUBE_MAP_POSITIVE_X + face, level)
                }
                tg => (tg, i as u32),
            };
            unsafe {
                gl.active_texture(TEXTURE0 + UPLOAD_UNIT);
                gl.bind_texture(t.target, Some(t.tex));
                gl.pixel_store_i32(UNPACK_ALIGNMENT, 1);
            }
            let depth = if t.target == TEXTURE_3D {
                po.depth.max(1)
            } else {
                1
            };
            let start = self.stats.as_ref().map(|_| host::host().time_ns());
            if t.gl.convert == format::Convert::Blocks {
                if let Some(r) = rect
                    && depth == 1
                    && let Some(sub) =
                        super::wgpu::sub_rect(po.format, (po.width, po.height), pitch, r, true)
                {
                    let Some(src) = po
                        .data
                        .checked_add(sub.offset)
                        .and_then(|a| gx.bytes(a, sub.len as usize))
                    else {
                        log::error!(
                            "d3d9: texture level {part:#x}: partial blocks aren't guest memory"
                        );
                        continue 'parts;
                    };
                    let [x, y, sw, sh] = sub.region;
                    let sw = sw.min(po.width.saturating_sub(x));
                    let sh = sh.min(po.height.saturating_sub(y));
                    if sw > 0 && sh > 0 {
                        let packed = format::convert(&t.gl, src, pitch as usize, sw, sh, palette);
                        unsafe {
                            gl.compressed_tex_sub_image_2d(
                                target,
                                level as i32,
                                x as i32,
                                y as i32,
                                sw as i32,
                                sh as i32,
                                t.gl.internal,
                                glow::CompressedPixelUnpackData::Slice(&packed),
                            );
                        }
                        self.cache.active = Some(UPLOAD_UNIT);
                        continue;
                    }
                }
                // Direct3D's level is GL's: rows of blocks, tightly packed (image_size).
                let Some(src) = gx.bytes(po.data, slice as usize) else {
                    // (The level's own heap block, sized by its format: a range outside the guest
                    // memory is a bug of ours; the level isn't uploaded.)
                    log::error!("d3d9: texture level {part:#x}: its blocks isn't guest memory");
                    continue 'parts;
                };
                unsafe {
                    gl.compressed_tex_sub_image_2d(
                        target,
                        level as i32,
                        0,
                        0,
                        po.width as i32,
                        po.height as i32,
                        t.gl.internal,
                        glow::CompressedPixelUnpackData::Slice(src),
                    );
                }
                if let Some(s) = self.stats.as_mut() {
                    // Nothing to convert (recording can wait for the page: not counted).
                    let e = s
                        .by_tex
                        .entry(owner)
                        .or_insert((0, 0, po.width, po.height, po.format));
                    (e.0, e.1) = (e.0 + 1, e.1 + slice as u64);
                    s.tex_uploads += 1;
                    s.tex_bytes += slice as u64;
                    s.dxt = (s.dxt.0 + 1, s.dxt.1 + slice as u64, s.dxt.2);
                }
                self.cache.active = Some(UPLOAD_UNIT);
                continue;
            }
            // Only the dirty rectangle (AddDirtyRect / partial LockRect on a 2D level).
            if rows.is_none()
                && let Some(r) = rect
                && depth == 1
                && let Some(sub) = super::wgpu::sub_rect(
                    po.format,
                    (po.width, po.height),
                    pitch,
                    r,
                    matches!(
                        t.gl.convert,
                        format::Convert::Dxt1 | format::Convert::Dxt3 | format::Convert::Dxt5
                    ),
                )
            {
                let Some(src) = po
                    .data
                    .checked_add(sub.offset)
                    .and_then(|a| gx.bytes(a, sub.len as usize))
                else {
                    log::error!("d3d9: texture level {part:#x}: dirty rect isn't guest memory");
                    continue 'parts;
                };
                let [x, y, sw, sh] = sub.region;
                let sw = sw.min(po.width.saturating_sub(x));
                let sh = sh.min(po.height.saturating_sub(y));
                if sw > 0 && sh > 0 {
                    let part_rect = format::convert(&t.gl, src, pitch as usize, sw, sh, palette);
                    unsafe {
                        gl.tex_sub_image_2d(
                            target,
                            level as i32,
                            x as i32,
                            y as i32,
                            sw as i32,
                            sh as i32,
                            t.gl.format,
                            t.gl.ty,
                            glow::PixelUnpackData::Slice(Some(&part_rect)),
                        );
                    }
                    if let Some(s) = self.stats.as_mut() {
                        s.tex_uploads = s.tex_uploads.saturating_add(1);
                        s.tex_bytes = s.tex_bytes.saturating_add(part_rect.len() as u64);
                    }
                    self.cache.active = Some(UPLOAD_UNIT);
                    continue;
                }
            }
            // Only the rows written (a 2D level whose rows Unlock compared).
            if let Some((y0, y1)) = rows
                && depth == 1
                && y1 < po.height
                && y0 <= y1
            {
                let n = y1 - y0 + 1;
                let Some(src) = gx.bytes(po.data + y0 * pitch, (n * pitch) as usize) else {
                    // (The level's own heap block, sized by its format: a range outside the guest
                    // memory is a bug of ours; the level isn't uploaded.)
                    log::error!(
                        "d3d9: texture level {part:#x}: the rows written isn't guest memory"
                    );
                    continue 'parts;
                };
                let part_rows = format::convert(&t.gl, src, pitch as usize, po.width, n, palette);
                unsafe {
                    gl.tex_sub_image_2d(
                        target,
                        level as i32,
                        0,
                        y0 as i32,
                        po.width as i32,
                        n as i32,
                        t.gl.format,
                        t.gl.ty,
                        glow::PixelUnpackData::Slice(Some(&part_rows)),
                    );
                }
                if let Some(s) = self.stats.as_mut() {
                    s.tex_uploads += 1;
                    s.tex_bytes += part_rows.len() as u64;
                }
                self.cache.active = Some(UPLOAD_UNIT);
                continue;
            }
            let mut all = Vec::new();
            for z in 0..depth {
                let Some(src) = gx.bytes(po.data + z * slice, slice as usize) else {
                    // (The level's own heap block, sized by its format: a range outside the guest
                    // memory is a bug of ours; the level isn't uploaded.)
                    log::error!("d3d9: texture level {part:#x}: a slice isn't guest memory");
                    continue 'parts;
                };
                all.extend(format::convert(
                    &t.gl,
                    src,
                    pitch as usize,
                    po.width,
                    po.height,
                    palette,
                ));
            }
            let converted = start.map(|start| host::host().time_ns() - start);
            unsafe {
                let data = glow::PixelUnpackData::Slice(Some(&all));
                if t.target == TEXTURE_3D {
                    gl.tex_sub_image_3d(
                        target,
                        level as i32,
                        0,
                        0,
                        0,
                        po.width as i32,
                        po.height as i32,
                        depth as i32,
                        t.gl.format,
                        t.gl.ty,
                        data,
                    );
                } else {
                    gl.tex_sub_image_2d(
                        target,
                        level as i32,
                        0,
                        0,
                        po.width as i32,
                        po.height as i32,
                        t.gl.format,
                        t.gl.ty,
                        data,
                    );
                }
            }
            dump_texture(*part, &po, &all, &t.gl);
            if copy_droppable(&o, &po, &t.gl) {
                let frame = st.frames;
                if let Some(p) = st.objects.get_mut(part) {
                    p.uploaded_ok = true;
                }
                st.uploaded.push((*part, frame));
            }
            if let (Some(s), Some(ns)) = (self.stats.as_mut(), converted) {
                let e = s
                    .by_tex
                    .entry(owner)
                    .or_insert((0, 0, po.width, po.height, po.format));
                (e.0, e.1) = (e.0 + 1, e.1 + all.len() as u64);
                s.tex_uploads += 1;
                s.tex_bytes += all.len() as u64;
                s.tex_ns += ns;
                if matches!(
                    t.gl.convert,
                    format::Convert::Dxt1 | format::Convert::Dxt3 | format::Convert::Dxt5
                ) {
                    s.dxt = (s.dxt.0 + 1, s.dxt.1 + all.len() as u64, s.dxt.2 + ns);
                }
            }
            self.cache.active = Some(UPLOAD_UNIT);
        }
        self.textures.get(&owner)
    }

    /// The framebuffer drawing into these color surfaces and depth surface.
    fn framebuffer(
        &mut self,
        gx: &Gx<'_>,
        st: &mut State,
        colors: [u32; 4],
        depth: u32,
    ) -> Option<(Framebuffer, (u32, u32))> {
        let mut key: ([Option<(u32, u32)>; 4], Option<(u32, u32)>) = ([None; 4], None);
        let mut atts = Vec::new();
        let mut size = None;
        for (i, &c) in colors.iter().enumerate() {
            if c == 0 {
                continue;
            }
            let (owner, target, level) = surface_place(st, c)?;
            let o = st.objects.get(&c)?;
            size.get_or_insert((o.width, o.height));
            let tex = self.texture(gx, st, owner)?.tex;
            key.0[i] = Some((owner, target << 8 | level));
            atts.push((COLOR_ATTACHMENT0 + i as u32, target, tex, level));
        }
        if depth != 0
            && let Some((owner, target, level)) = surface_place(st, depth)
        {
            let o = st.objects.get(&depth)?.clone();
            if size.is_none() {
                size = Some((o.width, o.height));
            }
            let t = self.texture(gx, st, owner)?;
            let att = if t.gl.stencil {
                DEPTH_STENCIL_ATTACHMENT
            } else {
                DEPTH_ATTACHMENT
            };
            let (tex, internal) = (t.tex, t.gl.internal);
            key.1 = Some((owner, target << 8 | level));
            // D3D9 draws into a render target with a larger depth surface's top-left corner (Halo's
            // smaller render-to-texture passes with the screen's depth buffer); WebGL's framebuffers
            // need attachments of one size. There the pass gets a depth texture of its own size
            // (its depth doesn't carry over to the screen's, which such passes clear anyway).
            // Native GL takes the attachments as they are (drawing where they overlap).
            let rt = size.unwrap_or((o.width, o.height));
            if cfg!(target_family = "wasm") && rt != (o.width, o.height) {
                let tex = self.fitted_depth(owner, internal, rt)?;
                atts.push((att, TEXTURE_2D, tex, 0));
            } else {
                atts.push((att, target, tex, level));
            }
        }
        let size = size?;
        if let Some(&f) = self.fbos.get(&key) {
            if self.cache.fbo != Some(f) {
                unsafe { self.gl().bind_framebuffer(FRAMEBUFFER, Some(f)) };
                self.cache.fbo = Some(f);
            }
            return Some((f, size));
        }
        // A new framebuffer is bound below.
        self.cache.fbo = None;
        let gl = &self.r.gl;
        let f = unsafe {
            let f = gl.create_framebuffer().ok()?;
            gl.bind_framebuffer(FRAMEBUFFER, Some(f));
            let mut bufs = Vec::new();
            for &(att, target, tex, level) in &atts {
                gl.framebuffer_texture_2d(FRAMEBUFFER, att, target, Some(tex), level as i32);
                if att >= COLOR_ATTACHMENT0 && att < COLOR_ATTACHMENT0 + 4 {
                    while bufs.len() < (att - COLOR_ATTACHMENT0) as usize {
                        bufs.push(0);
                    }
                    bufs.push(att);
                }
            }
            if bufs.is_empty() {
                bufs.push(0);
            }
            gl.draw_buffers(&bufs);
            #[cfg(not(target_family = "wasm"))]
            {
                let status = gl.check_framebuffer_status(FRAMEBUFFER);
                if status != 0x8cd5 {
                    log::warn!("d3d9: framebuffer {key:x?} incomplete: {status:#x}");
                }
            }
            f
        };
        self.fbos.insert(key, f);
        Some((f, size))
    }

    /// A depth texture of `size` and format `internal` standing in for depth surface `owner`.
    fn fitted_depth(&mut self, owner: u32, internal: u32, (w, h): (u32, u32)) -> Option<Texture> {
        if let Some(&t) = self.depth_fit.get(&(owner, w, h)) {
            return Some(t);
        }
        let gl = &self.r.gl;
        let t = unsafe {
            let t = gl.create_texture().ok()?;
            gl.active_texture(TEXTURE0 + UPLOAD_UNIT);
            gl.bind_texture(TEXTURE_2D, Some(t));
            gl.tex_storage_2d(TEXTURE_2D, 1, internal, w.max(1) as i32, h.max(1) as i32);
            t
        };
        self.cache.active = Some(UPLOAD_UNIT);
        self.depth_fit.insert((owner, w, h), t);
        Some(t)
    }

    /// Bind the device's render targets; returns their size.
    fn bind_targets(&mut self, gx: &Gx<'_>, st: &mut State) -> Option<(u32, u32)> {
        let (_, size) = self.framebuffer(gx, st, st.render_targets, st.depth_stencil)?;
        self.rt_size = size;
        Some(size)
    }

    /// Viewport, depth range and scissor box, where they differ from what GL has.
    fn apply_view(&mut self, k: ViewKey) {
        let old = self.cache.view;
        if old == Some(k) {
            return;
        }
        let gl = self.gl();
        let [x, y, w, h, minz, maxz] = k.viewport;
        unsafe {
            if old.map(|o| o.viewport) != Some(k.viewport) {
                gl.viewport(x as i32, y as i32, w as i32, h as i32);
                // MaxZ at least MinZ + 0.001, as wined3d ("derived from tests"); GL clamps both
                // to [0, 1] itself.
                // Wine: dlls/wined3d/wined3d_private.h wined3d_viewport_get_z_range
                let minz = f32::from_bits(minz);
                gl.depth_range_f32(minz, f32::from_bits(maxz).max(minz + 0.001));
            }
            if old.map(|o| o.scissor) != Some(k.scissor) {
                match k.scissor {
                    Some([l, t, r, b]) => {
                        gl.enable(SCISSOR_TEST);
                        gl.scissor(l, t, (r - l).max(0), (b - t).max(0));
                    }
                    None => gl.disable(SCISSOR_TEST),
                }
            }
        }
        self.cache.view = Some(k);
    }

    /// Fallback `glPolygonOffset` constant-bias scale factor for a GL depth internal format.
    pub(super) fn depth_bias_scale_fallback(internal: u32) -> f32 {
        match internal {
            format::GL_DEPTH_COMPONENT16 => 65_535.0,
            format::GL_DEPTH_COMPONENT24 | format::GL_DEPTH24_STENCIL8 => 8_388_608.0,
            _ => 16_777_215.0,
        }
    }

    /// Measure (and cache) the driver's `glPolygonOffset` constant-bias scale factor for `internal`
    /// (`GL_DEPTH_COMPONENT16`, `GL_DEPTH24_STENCIL8`, or `GL_DEPTH_COMPONENT32F`), matching
    /// Wine's `wined3d/utils.c` `wined3d_adapter_find_polyoffset_scale`.
    /// Note: WebGPU defines `depthBias` directly in depth-format r-steps (16777215 for 24-bit,
    /// 65535 for 16-bit), whereas GL drivers vary in how they interpret `glPolygonOffset`'s
    /// `units` parameter (often 2^23 on 24-bit depth buffers), so GL probes the driver here.
    // Wine: dlls/wined3d/utils.c wined3d_adapter_find_polyoffset_scale
    fn depth_bias_scale(&mut self, internal: u32) -> f32 {
        if let Some(&s) = self.depth_bias_scales.get(&internal) {
            return s;
        }
        let scale = self.probe_depth_bias_scale(internal);
        self.depth_bias_scales.insert(internal, scale);
        scale
    }

    /// Binary-search driver `glPolygonOffset` constant-bias scale factor (pure decision core of
    /// `probe_depth_bias_scale`), calling `probe(units)` and reading the two blue-channel sample
    /// pixels at x=125 and x=131.
    // provenance: wine-port dlls/wined3d/utils.c wined3d_adapter_find_polyoffset_scale (LGPL-2.1-or-later)
    pub(super) fn solve_depth_bias_scale<F>(fallback: f32, mut probe: F) -> f32
    where
        F: FnMut(f32) -> (u8, u8),
    {
        let (mut low, mut high) = (0u32, 32u32);
        while high.saturating_sub(low) > 1 {
            let cur = low.wrapping_add(high) >> 1;
            let (b125, b131) = probe(((1u64 << cur) as f32) * 0.25);
            if b125 < 0xa0 {
                high = cur;
            } else if b131 > 0xa0 {
                low = cur;
            } else {
                return (1u64 << cur) as f32;
            }
        }
        fallback
    }

    // provenance: wine-port dlls/wined3d/utils.c wined3d_adapter_find_polyoffset_scale (LGPL-2.1-or-later)
    fn probe_depth_bias_scale(&mut self, internal: u32) -> f32 {
        let fallback = Self::depth_bias_scale_fallback(internal);
        let vs = "#version 300 es
void main() {
    float x = (gl_VertexID & 1) != 0 ? 1.0 : -1.0;
    float y = (gl_VertexID & 2) != 0 ? 1.0 : -1.0;
    float z = (gl_VertexID & 1) != 0 ? 0.0 : -1.0;
    gl_Position = vec4(x, y, z, 1.0);
}
";
        let fs = "#version 300 es
precision highp float;
out vec4 c;
void main() { c = vec4(0.0, 0.0, 1.0, 1.0); }
";
        let Some(prog) = self.compile(vs, fs, &[]) else {
            return fallback;
        };
        let main_vao = self.vao;
        let gl = &self.r.gl;
        let mut scale = fallback;
        unsafe {
            let made = (
                gl.create_texture().ok(),
                gl.create_texture().ok(),
                gl.create_framebuffer().ok(),
                gl.create_vertex_array().ok(),
            );
            if let (Some(color), Some(depth), Some(fb), Some(vao)) = made {
                gl.bind_texture(TEXTURE_2D, Some(color));
                gl.tex_storage_2d(TEXTURE_2D, 1, format::GL_RGBA8, 256, 1);
                gl.bind_texture(TEXTURE_2D, Some(depth));
                gl.tex_storage_2d(TEXTURE_2D, 1, internal, 256, 1);
                gl.bind_texture(TEXTURE_2D, None);

                gl.bind_framebuffer(FRAMEBUFFER, Some(fb));
                gl.framebuffer_texture_2d(
                    FRAMEBUFFER,
                    COLOR_ATTACHMENT0,
                    TEXTURE_2D,
                    Some(color),
                    0,
                );
                let att = if internal == format::GL_DEPTH24_STENCIL8 {
                    DEPTH_STENCIL_ATTACHMENT
                } else {
                    DEPTH_ATTACHMENT
                };
                gl.framebuffer_texture_2d(FRAMEBUFFER, att, TEXTURE_2D, Some(depth), 0);

                #[cfg(not(target_family = "wasm"))]
                let complete = gl.check_framebuffer_status(FRAMEBUFFER) == 0x8cd5;
                #[cfg(target_family = "wasm")]
                let complete = true;

                if complete {
                    gl.bind_vertex_array(Some(vao));
                    for cap in [STENCIL_TEST, BLEND, CULL_FACE, SCISSOR_TEST] {
                        gl.disable(cap);
                    }
                    gl.enable(DEPTH_TEST);
                    gl.depth_func(glow::LEQUAL);
                    gl.depth_mask(true);
                    gl.color_mask(true, true, true, true);
                    gl.enable(POLYGON_OFFSET_FILL);
                    gl.viewport(0, 0, 256, 1);
                    gl.depth_range_f32(0.0, 1.0);
                    gl.clear_color(0.0, 0.0, 0.0, 1.0);
                    gl.clear_depth_f32(0.5);
                    gl.use_program(Some(prog));
                    gl.pixel_store_i32(PACK_ALIGNMENT, 1);

                    let mut px = vec![0u8; 256 * 4];
                    scale = Self::solve_depth_bias_scale(fallback, |units| {
                        gl.clear(COLOR_BUFFER_BIT | DEPTH_BUFFER_BIT);
                        gl.polygon_offset(0.0, units);
                        gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
                        gl.read_pixels(
                            0,
                            0,
                            256,
                            1,
                            RGBA,
                            UNSIGNED_BYTE,
                            glow::PixelPackData::Slice(Some(&mut px)),
                        );
                        (
                            px.get(125 * 4 + 2).copied().unwrap_or(0),
                            px.get(131 * 4 + 2).copied().unwrap_or(0),
                        )
                    });
                    gl.disable(POLYGON_OFFSET_FILL);
                    gl.bind_vertex_array(Some(main_vao));
                }
                gl.bind_framebuffer(FRAMEBUFFER, None);
                gl.delete_vertex_array(vao);
                gl.delete_framebuffer(fb);
                gl.delete_texture(depth);
                gl.delete_texture(color);
            } else {
                if let Some(t) = made.0 {
                    gl.delete_texture(t);
                }
                if let Some(t) = made.1 {
                    gl.delete_texture(t);
                }
                if let Some(f) = made.2 {
                    gl.delete_framebuffer(f);
                }
                if let Some(v) = made.3 {
                    gl.delete_vertex_array(v);
                }
            }
            gl.delete_program(prog);
        }
        self.cache = GlState::default();
        scale
    }

    /// Apply the pipeline state of `k` where it differs from what GL currently has.
    fn apply_pipeline(&mut self, k: PipelineKey, depth_scale: f32) {
        let old = self.cache.pipeline;
        if pipeline_cache_hit(old, k, self.cache.depth_bias_scale, depth_scale) {
            return;
        }
        let gl = self.gl();
        unsafe {
            if old.is_none() {
                // Culling: frames are drawn flipped (see glsl::POSITION_FIXUP), so Direct3D's
                // clockwise front faces are GL's counterclockwise ones.
                gl.front_face(CCW);
            }
            if old.is_none_or(|o| o.depth != k.depth) {
                match k.depth.func {
                    Some(f) => {
                        gl.enable(DEPTH_TEST);
                        gl.depth_func(cmp_func(f));
                    }
                    None => gl.disable(DEPTH_TEST),
                }
                gl.depth_mask(k.depth.write);
            }
            if old.is_none_or(|o| o.blend != k.blend) {
                match k.blend {
                    Some(b) => {
                        if old.is_none_or(|o| o.blend.is_none()) {
                            gl.enable(BLEND);
                        }
                        gl.blend_func_separate(
                            blend_factor(b.src, false),
                            blend_factor(b.dst, false),
                            blend_factor(b.src_alpha, true),
                            blend_factor(b.dst_alpha, true),
                        );
                        gl.blend_equation_separate(blend_eq(b.op), blend_eq(b.op_alpha));
                        let c = color(b.factor);
                        gl.blend_color(c[0], c[1], c[2], c[3]);
                    }
                    None => gl.disable(BLEND),
                }
            }
            if old.is_none_or(|o| o.cull != k.cull) {
                match k.cull {
                    2 => {
                        gl.enable(CULL_FACE);
                        gl.cull_face(FRONT);
                    }
                    3 => {
                        gl.enable(CULL_FACE);
                        gl.cull_face(BACK);
                    }
                    _ => gl.disable(CULL_FACE),
                }
            }
            if old.is_none_or(|o| o.color_mask != k.color_mask) {
                let cw = k.color_mask;
                gl.color_mask(cw & 1 != 0, cw & 2 != 0, cw & 4 != 0, cw & 8 != 0);
            }
            if old.is_none_or(|o| o.stencil != k.stencil) {
                match k.stencil {
                    Some(st) => {
                        gl.enable(STENCIL_TEST);
                        // The reference's bits of the 8-bit stencil (GL would clamp it to 255
                        // instead): wined3d masks it with the depth-stencil format's stencil
                        // size, and GL's stencil attachment here is always DEPTH24_STENCIL8.
                        // Wine: dlls/wined3d/ffp_gl.c state_stencil
                        let (sref, mask) = ((st.reference & 0xff) as i32, st.mask);
                        // Front faces (GL's back faces are Direct3D's counterclockwise ones).
                        let front = if st.ccw.is_some() {
                            FRONT
                        } else {
                            FRONT_AND_BACK
                        };
                        let face = |face, f: pipeline::StencilFace| {
                            gl.stencil_func_separate(face, cmp_func(f.func), sref, mask);
                            gl.stencil_op_separate(
                                face,
                                stencil_op(f.fail),
                                stencil_op(f.zfail),
                                stencil_op(f.pass),
                            );
                        };
                        face(front, st.cw);
                        if let Some(ccw) = st.ccw {
                            face(BACK, ccw);
                        }
                        gl.stencil_mask_separate(FRONT_AND_BACK, st.write_mask);
                    }
                    None => gl.disable(STENCIL_TEST),
                }
            }
            if old.is_none_or(|o| o.bias != k.bias)
                || self.cache.depth_bias_scale != depth_scale.to_bits()
            {
                match k.bias {
                    Some(b) => {
                        gl.enable(POLYGON_OFFSET_FILL);
                        // Direct3D's bias is in depth units of [0, 1], scaled by the active
                        // depth format's detected glPolygonOffset factor (a d3d8 ZBIAS is
                        // already in GL's steps).
                        gl.polygon_offset(f32::from_bits(b.slope), b.steps_of(depth_scale));
                    }
                    None => gl.disable(POLYGON_OFFSET_FILL),
                }
                self.cache.depth_bias_scale = depth_scale.to_bits();
            }
        }
        self.cache.pipeline = Some(k);
    }

    fn compile(&mut self, vs: &str, fs: &str, attribs: &[(String, u32)]) -> Option<Program> {
        let gl = &self.r.gl;
        unsafe {
            let p = gl.create_program().ok()?;
            for (kind, src) in [(VERTEX_SHADER, vs), (FRAGMENT_SHADER, fs)] {
                let s = gl.create_shader(kind).ok()?;
                gl.shader_source(s, src);
                gl.compile_shader(s);
                if !gl.get_shader_compile_status(s) {
                    log::error!(
                        "d3d9: shader compile failed: {}\n{src}",
                        gl.get_shader_info_log(s)
                    );
                    return None;
                }
                gl.attach_shader(p, s);
            }
            for (name, loc) in attribs {
                gl.bind_attrib_location(p, *loc, name);
            }
            gl.link_program(p);
            if !gl.get_program_link_status(p) {
                log::error!(
                    "d3d9: program link failed: {}\n{vs}\n{fs}",
                    gl.get_program_info_log(p)
                );
                return None;
            }
            Some(p)
        }
    }

    /// The draw shades flat (FragCommon::flat).
    fn flat(ps: PsHalf) -> bool {
        match ps {
            PsHalf::Ffp(k) => k.common.flat,
            PsHalf::Shader(_, k) => k.common.flat,
        }
    }

    fn program(&mut self, st: &State, vs: VsHalf, ps: PsHalf) -> Option<(VsHalf, PsHalf)> {
        let key = (vs, ps);
        if self.programs.contains_key(&key) {
            return Some(key);
        }
        let (vs_src, attribs, vs_inputs, vs_consts, vs_defs) = match vs {
            VsHalf::Ffp(k) => (
                ffp::vertex(&k),
                ffp::ATTRIB_NAMES
                    .iter()
                    .map(|(n, l)| (n.to_string(), *l))
                    .collect::<Vec<_>>(),
                Vec::new(),
                0,
                Vec::new(),
            ),
            VsHalf::Shader(obj, k) => {
                let blob = &st.objects.get(&obj)?.blob;
                let sh = shader::parse(&shader::tokens(blob))
                    .map_err(|e| log::error!("d3d9: vertex shader {obj:#x}: {e}"))
                    .ok()?;
                let t = glsl::vertex(&sh, k)
                    .map_err(|e| log::error!("d3d9: vertex shader {obj:#x}: {e}"))
                    .ok()?;
                let attribs = t
                    .inputs
                    .iter()
                    .map(|&(r, _, _)| (format!("vs_in{r}"), r as u32))
                    .collect();
                (t.glsl, attribs, t.inputs, t.consts, t.defs)
            }
        };
        let (fs_src, ps_consts, ps_defs, ps_clamp_consts, samplers) = match ps {
            PsHalf::Ffp(k) => {
                let mut samplers = 0;
                for i in 0..k.count as usize {
                    samplers |= 1 << i;
                }
                (ffp::fragment(&k), 0, Vec::new(), false, samplers)
            }
            PsHalf::Shader(obj, k) => {
                let blob = &st.objects.get(&obj)?.blob;
                let sh = shader::parse(&shader::tokens(blob))
                    .map_err(|e| log::error!("d3d9: pixel shader {obj:#x}: {e}"))
                    .ok()?;
                let clamp = sh.version.num() < 0x0200;
                let t = glsl::pixel(&sh, k)
                    .map_err(|e| log::error!("d3d9: pixel shader {obj:#x}: {e}"))
                    .ok()?;
                (t.glsl, t.consts, t.defs, clamp, t.samplers)
            }
        };
        let (vs_src, fs_src) = if Self::flat(ps) {
            (glsl::flat_varyings(&vs_src), glsl::flat_varyings(&fs_src))
        } else {
            (vs_src, fs_src)
        };
        log::debug!("d3d9: new program {vs:?} / {ps:?}");
        let program = self.compile(&vs_src, &fs_src, &attribs)?;
        self.cache.program = Some(program);
        let gl = &self.r.gl;
        unsafe {
            gl.use_program(Some(program));
            for i in 0..16 {
                if samplers & (1 << i) != 0 {
                    let l = gl.get_uniform_location(program, &format!("s{i}"));
                    gl.uniform_1_i32(l.as_ref(), i);
                }
            }
        }
        self.programs.insert(
            key,
            Prog {
                program,
                uniforms: HashMap::default(),
                vs_inputs,
                vs_consts,
                ps_consts,
                vs_defs,
                ps_defs,
                ps_clamp_consts,
                samplers,
            },
        );
        Some(key)
    }

    /// Set a uniform of the current program by name (located once per program).
    fn set(&mut self, key: (VsHalf, PsHalf), name: &'static str, kind: u32, w: &[u32]) {
        let p = self.programs.get_mut(&key).unwrap();
        let program = p.program;
        let gl = &self.r.gl;
        let (l, last) = p.uniforms.entry(name).or_insert_with(|| {
            (
                unsafe { gl.get_uniform_location(program, name) },
                Vec::new(),
            )
        });
        if l.is_none() || (self.caching && last.as_slice() == w) {
            return;
        }
        unsafe { uniform(gl, kind, l.as_ref(), w) };
        if self.caching {
            last.clear();
            last.extend_from_slice(w);
        }
    }

    /// Bind the textures of the stages in `samplers` and set their samplers' states.
    fn bind_textures(&mut self, gx: &Gx<'_>, st: &mut State, samplers: u16) {
        for i in 0..16usize {
            if samplers & (1 << i) == 0 {
                continue;
            }
            let t = st.textures.get(&(i as u32)).copied().unwrap_or(0);
            let tex = if t != 0 {
                self.texture(gx, st, t)
                    .map(|t| (t.tex, t.target, t.gl, t.levels))
            } else {
                None
            };
            let gl = &self.r.gl;
            let s = st.sampler_states[i];
            let cache = &mut self.cache;
            unsafe {
                let want = tex.map(|(tex, target, _, _)| (target, tex));
                if cache.bound[i] != Some(want) {
                    if cache.active != Some(i as u32) {
                        gl.active_texture(TEXTURE0 + i as u32);
                        cache.active = Some(i as u32);
                    }
                    match want {
                        Some((target, tex)) => gl.bind_texture(target, Some(tex)),
                        None => {
                            gl.bind_texture(TEXTURE_2D, Some(self.dummies[0]));
                            gl.bind_texture(TEXTURE_CUBE_MAP, Some(self.dummies[1]));
                            gl.bind_texture(TEXTURE_3D, Some(self.dummies[2]));
                            gl.bind_sampler(i as u32, None);
                            cache.sampler_bound &= !(1 << i);
                        }
                    }
                    cache.bound[i] = Some(want);
                }
                let Some((_, target, f, levels)) = tex else {
                    continue;
                };
                // Wine: dlls/wined3d/texture.c wined3d_texture_set_lod: managed texture LOD sets
                // GL_TEXTURE_BASE_LEVEL, and MAXMIPLEVEL shifts MIN_LOD relative to it.
                let lod = st.objects.get(&t).map_or(0, |o| o.lod);
                let base = lod.min(levels.saturating_sub(1));
                if let Some(tx) = self.textures.get_mut(&t)
                    && tx.base_level != base
                {
                    if cache.active != Some(i as u32) {
                        gl.active_texture(TEXTURE0.wrapping_add(i as u32));
                        cache.active = Some(i as u32);
                    }
                    gl.tex_parameter_i32(target, TEXTURE_BASE_LEVEL, base as i32);
                    tx.base_level = base;
                }
                let sm = self.samplers[i];
                if cache.sampler_bound & (1 << i) == 0 {
                    gl.bind_sampler(i as u32, Some(sm));
                    gl.sampler_parameter_f32(sm, TEXTURE_MAX_LOD, 1000.0);
                    cache.sampler_bound |= 1 << i;
                }
                // 32-bit float textures aren't filterable in GLES 3.
                let filterable = !matches!(
                    f.internal,
                    format::GL_R32F | format::GL_RG32F | format::GL_RGBA32F
                ) && !f.depth;
                let lin = |v: u32| v >= 2 && filterable;
                let mag = if lin(s[ss::MAGFILTER]) {
                    LINEAR
                } else {
                    NEAREST
                };
                let mip = if levels > 1 { s[ss::MIPFILTER] } else { 0 };
                let min = match (lin(s[ss::MINFILTER]), mip) {
                    (false, 0) => NEAREST,
                    (true, 0) => LINEAR,
                    (false, 1) => NEAREST_MIPMAP_NEAREST,
                    (true, 1) => LINEAR_MIPMAP_NEAREST,
                    (false, _) => {
                        if filterable {
                            NEAREST_MIPMAP_LINEAR
                        } else {
                            NEAREST_MIPMAP_NEAREST
                        }
                    }
                    (true, _) => LINEAR_MIPMAP_LINEAR,
                };
                let wrap = |a: u32| match a {
                    2 | 5 => MIRRORED_REPEAT,
                    3 | 4 => CLAMP_TO_EDGE,
                    _ => REPEAT,
                };
                let min_lod = if mip == 0 {
                    0
                } else {
                    s[ss::MAXMIPLEVEL].saturating_sub(base) as i32
                };
                let params = [
                    mag,
                    min,
                    wrap(s[ss::ADDRESSU]),
                    wrap(s[ss::ADDRESSV]),
                    wrap(s[ss::ADDRESSW]),
                    min_lod,
                ];
                let old = cache.sampler_params[i];
                let changed = |k: usize| old.is_none_or(|o| o[k] != params[k]);
                for (k, pname) in [
                    TEXTURE_MAG_FILTER,
                    TEXTURE_MIN_FILTER,
                    TEXTURE_WRAP_S,
                    TEXTURE_WRAP_T,
                    TEXTURE_WRAP_R,
                ]
                .into_iter()
                .enumerate()
                {
                    if changed(k) {
                        gl.sampler_parameter_i32(sm, pname, params[k]);
                    }
                }
                if changed(5) {
                    gl.sampler_parameter_f32(sm, TEXTURE_MIN_LOD, params[5] as f32);
                }
                cache.sampler_params[i] = Some(params);
            }
        }
    }

    /// The texture bound to stage `i`: its type (0 2D, 1 cube, 2 volume) and channel fixup.
    pub(super) fn stage_texture(st: &State, i: usize) -> Option<(u8, u8)> {
        let t = st.textures.get(&(i as u32)).copied().unwrap_or(0);
        let o = st.objects.get(&t)?;
        let ty = match o.kind {
            Some(Kind::CubeTexture) => 1,
            Some(Kind::VolumeTexture) => 2,
            _ => 0,
        };
        let fix = texture_format(o).map_or(0, |f| f.fixup.code());
        Some((ty, fix))
    }

    pub(super) fn frag_common(st: &State, vertex_fog_factor: bool) -> glsl::FragCommon {
        let r = &st.render_states;
        let alpha_func = if r[rs::ALPHATESTENABLE] != 0 && r[rs::ALPHAFUNC] != 8 {
            r[rs::ALPHAFUNC].clamp(1, 8) as u8
        } else {
            0
        };
        let fog = if r[rs::FOGENABLE] == 0 {
            0
        } else if r[rs::FOGTABLEMODE] != 0 {
            fog_formula(r[rs::FOGTABLEMODE])
        } else if vertex_fog_factor {
            4
        } else {
            0
        };
        // D3DSHADE_FLAT (1); GOURAUD and PHONG (which no hardware implements) interpolate.
        let flat = r.get(rs::SHADEMODE) == Some(&1) && !super::backend::webgpu();
        glsl::FragCommon {
            alpha_func,
            fog,
            flat,
        }
    }

    // provenance: wine-port dlls/wined3d/utils.c is_invalid_op (lines 5496-5515) and wined3d_ffp_get_fs_settings (lines 6100-6180) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
    pub(super) fn ffp_ps_key(st: &State) -> ffp::PsKey {
        let mut k = ffp::PsKey::default();
        let mut n = 0;
        for i in 0..8 {
            let t = &st.stage_states[i];
            let cop = t[tss::COLOROP] as u8;
            if cop == ffp::top::DISABLE || cop == 0 {
                break;
            }
            let tex = Self::stage_texture(st, i);
            let mut s = ffp::Stage {
                cop,
                carg: [
                    t[tss::COLORARG0] as u8,
                    t[tss::COLORARG1] as u8,
                    t[tss::COLORARG2] as u8,
                ],
                aop: t[tss::ALPHAOP] as u8,
                aarg: [
                    t[tss::ALPHAARG0] as u8,
                    t[tss::ALPHAARG1] as u8,
                    t[tss::ALPHAARG2] as u8,
                ],
                temp: t[tss::RESULTARG] == 5,
                tex_type: tex.map_or(0, |t| t.0),
                fixup: tex.map_or(0, |t| t.1),
                projected: 0,
            };
            // A stage reading a texture that isn't bound passes current through (wined3d's
            // is_invalid_op).
            let invalid = |op: u8, a: [u8; 3]| {
                let tx = |v: u8| v & ffp::ta::SELECTMASK == ffp::ta::TEXTURE;
                tex.is_none()
                    && op != ffp::top::DISABLE
                    && ((tx(a[1]) && op != ffp::top::SELECTARG2)
                        || (tx(a[2]) && op != ffp::top::SELECTARG1)
                        || (tx(a[0]) && matches!(op, ffp::top::MULTIPLYADD | ffp::top::LERP)))
            };
            if invalid(s.cop, s.carg) {
                s.cop = ffp::top::SELECTARG1;
                s.carg = [0, ffp::ta::CURRENT, 0];
            }
            if invalid(s.aop, s.aarg) {
                s.aop = ffp::top::SELECTARG1;
                s.aarg = [0, ffp::ta::CURRENT, 0];
            }
            if s.aop == ffp::top::DISABLE {
                s.aop = ffp::top::SELECTARG1;
                s.aarg = [0, ffp::ta::CURRENT, 0];
            }
            let ttff = t[tss::TEXTURETRANSFORMFLAGS];
            if ttff & 0x100 != 0 {
                s.projected = 1;
            }
            k.stages[i] = s;
            n += 1;
        }
        k.count = n;
        k.specular_add = st.render_states[rs::SPECULARENABLE] != 0;
        // Wine: wined3d_ffp_get_fs_settings color_key_enabled (stage 0 only).
        k.color_key = n > 0 && st.color_key.is_some();
        k
    }

    pub(super) fn ffp_vs_key(st: &State, elems: &[Element]) -> ffp::VsKey {
        let r = &st.render_states;
        let mut k = ffp::VsKey::default();
        for e in elems {
            match (e.usage, e.index) {
                (usage::POSITIONT, 0) => k.rhw = true,
                (usage::BLENDWEIGHT, 0) if e.ty == 4 => k.color_bgra |= 4,
                (usage::NORMAL, 0) => k.normal = true,
                (usage::COLOR, 0) => {
                    k.diffuse = true;
                    if e.ty == 4 {
                        k.color_bgra |= 1;
                    }
                }
                (usage::COLOR, 1) => {
                    k.specular = true;
                    if e.ty == 4 {
                        k.color_bgra |= 2;
                    }
                }
                (usage::TEXCOORD, i) if i < 8 => {
                    k.tex_sets = k.tex_sets.max(i + 1);
                    k.tex_dims[i as usize] = match e.ty {
                        0 => 1,
                        1 | 6 | 9 | 11 | 15 => 2,
                        2 | 13 | 14 => 3,
                        _ => 4,
                    };
                }
                (usage::PSIZE, 0) => k.point_size = true,
                _ => {}
            }
        }
        // provenance: wine-informed dlls/wined3d/glsl_shader.c get_projection_matrix (LGPL-2.1-or-later)
        // Wine: dlls/wined3d/glsl_shader.c get_projection_matrix: pretransformed z is kept only
        // when there's a depth test (a depth buffer and ZENABLE).
        k.rhw_flat_z =
            k.rhw && (st.depth_stencil == 0 || r.get(rs::ZENABLE).is_none_or(|&z| z == 0));
        // Wine: dlls/wined3d/utils.c wined3d_ffp_get_vs_settings (vertexblends: 1..=3 weights).
        k.vertex_blends = if !k.rhw {
            match r.get(rs::VERTEXBLEND).copied().unwrap_or(0) {
                1 => 1,
                2 => 2,
                3 => 3,
                255 => {
                    crate::faked::faked!(
                        "d3d9",
                        "D3DRS_VERTEXBLEND=D3DVBF_TWEENING (255) is not implemented; drawing without tweening"
                    );
                    0
                }
                256 => {
                    crate::faked::faked!(
                        "d3d9",
                        "D3DRS_VERTEXBLEND=D3DVBF_0WEIGHTS (256) is not implemented; drawing with world matrix 0"
                    );
                    0
                }
                _ => 0,
            }
        } else {
            0
        };
        k.lighting = r[rs::LIGHTING] != 0 && !k.rhw;
        if k.lighting {
            let mut n = 0;
            let mut lights: Vec<_> = st.lights.iter().filter(|(_, l)| l.1).collect();
            lights.sort_by_key(|(i, _)| **i);
            for (_, (l, _)) in lights.iter().take(8) {
                k.lights[n] = l[0].clamp(1, 4) as u8;
                n += 1;
            }
            k.local_viewer = r[rs::LOCALVIEWER] != 0;
            k.legacy_lighting = st.legacy_lighting;
            k.normalize = r[rs::NORMALIZENORMALS] != 0;
            k.specular_enable = r[rs::SPECULARENABLE] != 0;
            let cv = r[rs::COLORVERTEX] != 0;
            let src = |v: u32| match v {
                1 if cv && k.diffuse => 1,
                2 if cv && k.specular => 2,
                _ => 0,
            };
            k.mcs = [
                src(r[rs::DIFFUSEMATERIALSOURCE]),
                src(r[rs::SPECULARMATERIALSOURCE]),
                src(r[rs::AMBIENTMATERIALSOURCE]),
                src(r[rs::EMISSIVEMATERIALSOURCE]),
            ];
        }
        for i in 0..8 {
            let t = &st.stage_states[i];
            let tci = t[tss::TEXCOORDINDEX];
            let mode = match tci >> 16 {
                1 => 1,
                2 => 2,
                3 => 3,
                4 => 4,
                _ => 0,
            };
            k.texgen[i] = (mode << 4) | (tci & 7) as u8;
            if !k.rhw {
                let flags = t[tss::TEXTURETRANSFORMFLAGS];
                let count = flags & !0x100;
                if (2..=4).contains(&count) || (flags & 0x100 != 0) {
                    k.texmat_mask |= 1 << i;
                }
            }
        }
        if r[rs::FOGENABLE] != 0 {
            k.fog_coord =
                glsl::fog_coord(&st.transforms.get(&3).copied().unwrap_or(super::IDENTITY));
            k.fog = if r[rs::FOGTABLEMODE] != 0 {
                5
            } else if k.rhw || r[rs::FOGVERTEXMODE] == 0 {
                4
            } else {
                fog_formula(r[rs::FOGVERTEXMODE])
            };
            k.range_fog = r[rs::RANGEFOGENABLE] != 0;
        }
        k
    }

    // Wine: dlls/wined3d/utils.c get_texture_matrix
    // provenance: wine-port dlls/wined3d/utils.c get_texture_matrix (LGPL-2.1-or-later)
    pub(super) fn stage_texture_matrix(st: &State, k: &ffp::VsKey, stage: usize) -> [f32; 16] {
        let ident = super::IDENTITY;
        let raw = st
            .transforms
            .get(&(16u32.wrapping_add(stage as u32)))
            .copied()
            .unwrap_or(ident);
        let Some(t) = st.stage_states.get(stage) else {
            return ident;
        };
        let flags = t[tss::TEXTURETRANSFORMFLAGS];
        let tci = t[tss::TEXCOORDINDEX];
        let generated = (tci & 0xffff_0000) != 0;
        let attrib_count = if generated {
            3
        } else {
            let idx = (tci & 7) as usize;
            k.tex_dims.get(idx).copied().unwrap_or(0)
        };
        ffp::compute_texture_matrix(&raw, flags, attrib_count)
    }

    /// Upload the vertex attributes a draw uses; returns false if it can't be drawn.
    #[allow(clippy::too_many_arguments)]
    fn setup_vertices(
        &mut self,
        gx: &Gx<'_>,
        st: &State,
        elems: &[Element],
        locations: &[(u32, Element)],
        d: &Draw,
        first: u32,
        count: u32,
    ) -> bool {
        // This path binds the per-draw buffers itself.
        self.cache.array_buffer = None;
        self.cache.attribs = [None; 16];
        let gl = &self.r.gl;
        unsafe { gl.bind_vertex_array(Some(self.vao)) };
        let mut want = 0u32;
        // Per stream: (base address in guest memory, stride).
        let mut uploaded: HashMap<u32, (u32, u32)> = HashMap::default();
        let mut uploaded_bytes: usize = 0;
        let _ = elems;
        let instances = instance_count(st, d);
        let mut steps = 0u32;
        let mut constant = 0u32;
        // Per stream: where its last element's bytes end in a vertex. GL reads a stream's
        // vertices up to there, not whole strides: a stream at an offset into a buffer shared
        // with another stream (or stride 0) ends short of `count` strides (issue 2386).
        let mut elem_end: HashMap<u32, u32> = HashMap::default();
        for &(_, e) in locations {
            let end = e.offset.saturating_add(decl_type(e.ty).3);
            let v = elem_end.entry(e.stream).or_default();
            *v = (*v).max(end);
        }
        for &(loc, e) in locations {
            let per_instance = instance_stream(st, d, e.stream);
            let (addr, stride) = if let Some((data, stride)) = d.up {
                if e.stream != 0 {
                    continue;
                }
                (data, stride)
            } else {
                let Some(&(vb, offset, stride)) = st.streams.get(&e.stream) else {
                    continue;
                };
                let Some(o) = st.objects.get(&vb) else {
                    continue;
                };
                if o.data == 0 {
                    continue;
                }
                (o.data + offset, stride)
            };
            let entry = match uploaded.get(&e.stream) {
                Some(&entry) => entry,
                None => {
                    // The bytes of vertices first..first+count of this stream (an instance
                    // stream: its `instances` elements from its offset).
                    // In u64: a count or StartVertex of the program's that overflows is past
                    // the guest memory, like any other range it doesn't hold.
                    let (first, count) = if per_instance {
                        (0, instances)
                    } else {
                        (first, count)
                    };
                    let start =
                        (addr as u64).saturating_add((first as u64).saturating_mul(stride as u64));
                    let end = elem_end.get(&e.stream).copied().unwrap_or(0);
                    let len = stream_read_len(count, stride, end);
                    let (Ok(start), Ok(len)) = (u32::try_from(start), usize::try_from(len)) else {
                        log::warn!(
                            "d3d9: draw skipped: stream {} vertex range overflows",
                            e.stream
                        );
                        self.enabled |= want;
                        return false;
                    };
                    // Wine: dlls/d3d9/device.c d3d9_device_DrawPrimitive doesn't check the
                    // vertex range against the buffer: wined3d loads the whole buffer and points
                    // the attribute into it (dlls/wined3d/context.c
                    // wined3d_stream_info_from_declaration), then draws (cs.c
                    // wined3d_cs_exec_draw), whatever the range. The UP draws copy from the
                    // program's pointer, which faults past the memory. A range past the guest
                    // memory (a StartVertex or count of the program's) skips the draw instead
                    // of slicing past the memory.
                    let indexed = d.indexed.is_some() || d.up_indices.is_some();
                    let Some(bytes) = gx.draw_vertex_bytes(start, len, indexed) else {
                        log::warn!(
                            "d3d9: draw skipped: stream {} vertices {start:#x}+{len:#x} aren't guest memory (THESEUS_D3D9_CS: or in no copied buffer)",
                            e.stream
                        );
                        self.enabled |= want;
                        return false;
                    };
                    unsafe {
                        gl.bind_buffer(ARRAY_BUFFER, Some(self.vbufs[e.stream as usize & 15]));
                        gl.buffer_data_u8_slice(ARRAY_BUFFER, &bytes, STREAM_DRAW);
                    }
                    uploaded_bytes = uploaded_bytes.saturating_add(bytes.len());
                    uploaded.insert(e.stream, (start, stride));
                    (start, stride)
                }
            };
            let (size, ty, norm, _) = decl_type(e.ty);
            unsafe {
                gl.bind_buffer(ARRAY_BUFFER, Some(self.vbufs[e.stream as usize & 15]));
                gl.enable_vertex_attrib_array(loc);
                gl.vertex_attrib_pointer_f32(loc, size, ty, norm, entry.1 as i32, e.offset as i32);
            }
            want |= 1 << loc;
            if per_instance {
                steps |= 1 << loc;
            }
            if entry.1 == 0 {
                constant |= 1 << loc;
            }
        }
        for loc in 0..16 {
            if self.enabled & (1 << loc) != 0 && want & (1 << loc) == 0 {
                unsafe { gl.disable_vertex_attrib_array(loc) };
            }
        }
        self.enabled = want;
        self.set_divisors(steps, constant);
        self.count_upload(uploaded_bytes);
        self.uploaded_streams = uploaded.len();
        want & 1 != 0 || !locations.is_empty()
    }

    /// The GL buffer standing for vertex or index buffer `obj`, bound to `target`: made and
    /// filled on first use, then given the ranges locked since (Object::locked).
    fn sync_buffer(
        &mut self,
        gx: &Gx<'_>,
        st: &mut State,
        obj: u32,
        target: u32,
        need: (u32, u32),
    ) -> Option<Buffer> {
        let o = st.objects.get_mut(&obj)?;
        let gl = &self.r.gl;
        let mut uploaded = 0;
        let buf = match self.buffers.get(&obj) {
            Some(&buf) => {
                // ARRAY_BUFFER's binding is remembered (an attribute pointer reads it): bound
                // again only when it changes. ELEMENT_ARRAY_BUFFER is the VAO's (one draw's).
                if target != ARRAY_BUFFER || !self.caching || self.cache.array_buffer != Some(buf) {
                    unsafe { gl.bind_buffer(target, Some(buf)) };
                    if target == ARRAY_BUFFER {
                        self.cache.array_buffer = Some(buf);
                    }
                }
                if std::mem::take(&mut o.discarded) {
                    unsafe { gl.buffer_data_size(target, o.size as i32, DYNAMIC_DRAW) };
                }
                // Only what this draw reads (`need`, offset and length) of the ranges locked
                // since: a ring buffer is locked "to the end" (size 0) and filled a draw's
                // worth at a time. While the buffer is still mapped (`o.locks > 0`), keep
                // `o.locked` intact so subsequent draws under the same Lock upload newly written
                // vertices (Wine: dlls/d3d9/tests/visual.c test_draw_mapped_buffer).
                let (lo, hi) = (
                    need.0.min(o.size),
                    need.0.saturating_add(need.1).min(o.size),
                );
                let still_locked = o.locks > 0;
                let mut rest = Vec::new();
                let ranges: Vec<(u32, u32)> = if still_locked {
                    o.locked.clone()
                } else {
                    std::mem::take(&mut o.locked)
                };
                for (offset, len) in ranges {
                    let (a, b) = (offset.max(lo), (offset + len).min(hi));
                    if a >= b {
                        if !still_locked {
                            rest.push((offset, len));
                        }
                        continue;
                    }
                    // (a..b is inside the buffer's own heap block: a range outside the guest
                    // memory is a bug of ours, left for a later sync.)
                    let Some(bytes) = gx.bytes(o.data + a, (b - a) as usize) else {
                        log::error!(
                            "d3d9: buffer {obj:#x} range {a:#x}..{b:#x} isn't guest memory"
                        );
                        if !still_locked {
                            rest.push((offset, len));
                        }
                        continue;
                    };
                    unsafe { gl.buffer_sub_data_u8_slice(target, a as i32, bytes) };
                    uploaded += (b - a) as usize;
                    if !still_locked {
                        if offset < a {
                            rest.push((offset, a - offset));
                        }
                        if offset + len > b {
                            rest.push((b, offset + len - b));
                        }
                    }
                }
                if !still_locked {
                    o.locked = rest;
                }
                buf
            }
            None => {
                let buf = unsafe { gl.create_buffer().ok()? };
                // D3DUSAGE_DYNAMIC: rewritten often.
                let usage = if o.usage & 0x200 != 0 {
                    DYNAMIC_DRAW
                } else {
                    STATIC_DRAW
                };
                // (The buffer's own heap block: one outside the guest memory is a bug of ours;
                // no GL buffer then.)
                let Some(bytes) = gx.bytes(o.data, o.size as usize) else {
                    log::error!("d3d9: buffer {obj:#x} at {:#x} isn't guest memory", o.data);
                    unsafe { gl.delete_buffer(buf) };
                    return None;
                };
                unsafe {
                    gl.bind_buffer(target, Some(buf));
                    gl.buffer_data_u8_slice(target, bytes, usage);
                }
                if target == ARRAY_BUFFER {
                    self.cache.array_buffer = Some(buf);
                }
                if o.locks == 0 {
                    o.locked.clear();
                }
                o.discarded = false;
                uploaded = bytes.len();
                self.buffers.insert(obj, buf);
                buf
            }
        };
        self.count_upload(uploaded);
        Some(buf)
    }

    // provenance: wine-informed dlls/wined3d/context_gl.c wined3d_context_gl_draw_primitive_arrays
    /// glDrawElements, or glDrawElementsInstanced for more than one instance (Wine draws one
    /// instance alike for a count of 0 or 1).
    fn draw_elements(&self, mode: u32, count: u32, ty: u32, offset: u32, instances: u32) {
        let gl = &self.r.gl;
        unsafe {
            if instances > 1 {
                gl.draw_elements_instanced(mode, count as i32, ty, offset as i32, instances as i32);
            } else {
                gl.draw_elements(mode, count as i32, ty, offset as i32);
            }
        }
    }

    // provenance: wine-informed dlls/wined3d/context_gl.c wined3d_context_gl_load_numbered_arrays
    /// The attribute arrays' divisors (VAO state): 1 for the locations in `steps` (instance
    /// streams), 0 for the others. A location in `constant` (a stride-0 stream: every vertex
    /// reads the same element, which wined3d sets as a constant attribute with glVertexAttrib*
    /// from the element's bytes, context_gl.c wined3d_context_gl_load_numbered_arrays) gets
    /// the largest divisor: every vertex and instance reads element 0. (GL's stride 0 means
    /// tightly packed, not Direct3D's.)
    fn set_divisors(&mut self, steps: u32, constant: u32) {
        let gl = &self.r.gl;
        for loc in 0..16u32 {
            if ((self.divisors ^ steps) | (self.constants ^ constant)) & (1 << loc) != 0 {
                let divisor = if constant & (1 << loc) != 0 {
                    u32::MAX
                } else {
                    (steps >> loc) & 1
                };
                unsafe { gl.vertex_attrib_divisor(loc, divisor) };
            }
        }
        self.divisors = steps;
        self.constants = constant;
    }

    /// Draw from the vertex and index buffers kept in GL buffers (sync_buffer), the base
    /// vertex folded into the attribute offsets (WebGL2 has no base-vertex draws). False if
    /// the draw doesn't qualify: user pointers, buffers in system memory (which the program
    /// may write without locking), a negative base vertex or offsets WebGL would refuse;
    /// then it goes the per-draw upload way.
    fn draw_buffers(
        &mut self,
        gx: &Gx<'_>,
        st: &mut State,
        d: &Draw,
        locations: &[(u32, Element)],
        mode: u32,
        verts: u32,
    ) -> bool {
        const SYSTEMMEM: u32 = 2;
        if d.up.is_some() || d.up_indices.is_some() || d.start < 0 || locations.is_empty() {
            return false;
        }
        let usable = |obj: u32| {
            st.objects
                .get(&obj)
                .is_some_and(|o| o.data != 0 && o.pool != SYSTEMMEM && o.size != 0)
        };
        // Per attribute: (location, element, buffer object, byte offset).
        let base = if d.indexed.is_some() {
            d.start as u32
        } else {
            0
        };
        let mut attribs = Vec::with_capacity(locations.len());
        for &(loc, e) in locations {
            let Some(&(vb, offset, stride)) = st.streams.get(&e.stream) else {
                continue;
            };
            if !usable(vb) {
                return false;
            }
            let (_, ty, _, _) = decl_type(e.ty);
            let unit = match ty {
                0x1400 | 0x1401 => 1,          // BYTE, UNSIGNED_BYTE
                0x1402 | 0x1403 | 0x140b => 2, // SHORT, UNSIGNED_SHORT, HALF_FLOAT
                _ => 4,
            };
            // An instance stream isn't offset by the base vertex (wined3d: GL's base vertex
            // doesn't move instanced arrays).
            let per_instance = instance_stream(st, d, e.stream);
            let step = if per_instance { 0 } else { base as u64 };
            let at = (offset as u64)
                .saturating_add(step.saturating_mul(stride as u64))
                .saturating_add(e.offset as u64);
            if at % unit != 0 || stride as u64 % unit != 0 || at > i32::MAX as u64 {
                return false;
            }
            attribs.push((loc, e, vb, at as u32, stride, per_instance));
        }
        if attribs.is_empty() {
            return false;
        }
        let index = match d.indexed {
            None => None,
            Some((start_index, _, _)) => {
                let ib = st.indices;
                if !usable(ib) {
                    return false;
                }
                let wide = st.objects[&ib].format == format::fmt::INDEX32;
                let isz = if wide { 4 } else { 2 };
                Some((ib, wide, start_index * isz))
            }
        };
        unsafe { self.r.gl.bind_vertex_array(Some(self.vao)) };
        let mut want = 0u32;
        let instances = instance_count(st, d);
        let mut steps = 0u32;
        let mut constant = 0u32;
        // The vertices the draw reads: indexed, the range it declares (MinVertexIndex and
        // NumVertices, from its base vertex; all of the buffer if it declares none).
        let (first, count) = match d.indexed {
            Some((_, min, num)) if num != 0 => (min as u64, num as u64),
            Some(_) => (0, u32::MAX as u64),
            None => (0, verts as u64),
        };
        for &(loc, e, vb, at, stride, per_instance) in &attribs {
            // `at` is the attribute's address in the buffer for vertex `base` (indexed) or 0;
            // the draw reads whole vertices from there (`d.start` on for draw_arrays), an
            // instance stream its `instances` elements.
            let vertex0 = (at - e.offset) as u64;
            let skip = if per_instance {
                0
            } else if d.indexed.is_some() {
                first
            } else {
                d.start as u64
            };
            let n = if per_instance {
                instances as u64
            } else {
                count
            };
            let start = (vertex0 + skip * stride as u64).min(u32::MAX as u64);
            let len = stream_read_len(n as u32, stride, e.offset.saturating_add(decl_type(e.ty).3))
                .min(u32::MAX as u64);
            let Some(buf) = self.sync_buffer(gx, st, vb, ARRAY_BUFFER, (start as u32, len as u32))
            else {
                return false;
            };
            let (size, ty, norm, _) = decl_type(e.ty);
            let gl = &self.r.gl;
            // Enabled and pointed as the last draw left it: nothing to send. (A pointer takes
            // the buffer bound now, which sync_buffer just made `buf`.)
            let pointer = (buf, size, ty, norm, stride as i32, at as i32);
            let cached = self.caching;
            unsafe {
                if !cached || self.enabled & (1 << loc) == 0 {
                    gl.enable_vertex_attrib_array(loc);
                }
                if !cached || self.cache.attribs[loc as usize] != Some(pointer) {
                    gl.vertex_attrib_pointer_f32(loc, size, ty, norm, stride as i32, at as i32);
                    self.cache.attribs[loc as usize] = Some(pointer);
                }
            }
            want |= 1 << loc;
            if per_instance {
                steps |= 1 << loc;
            }
            if stride == 0 {
                constant |= 1 << loc;
            }
        }
        let gl = &self.r.gl;
        for loc in 0..16 {
            if self.enabled & (1 << loc) != 0 && want & (1 << loc) == 0 {
                unsafe { gl.disable_vertex_attrib_array(loc) };
            }
        }
        self.enabled = want;
        self.set_divisors(steps, constant);
        match index {
            None if crate::bot::draws_skipped() => {}
            None => unsafe { self.r.gl.draw_arrays(mode, d.start, verts as i32) },
            Some((ib, wide, offset)) => {
                if self
                    .sync_buffer(
                        gx,
                        st,
                        ib,
                        ELEMENT_ARRAY_BUFFER,
                        (offset, verts * if wide { 4 } else { 2 }),
                    )
                    .is_none()
                {
                    return false;
                }
                let ty = if wide { UNSIGNED_INT } else { UNSIGNED_SHORT };
                if !crate::bot::draws_skipped() {
                    self.draw_elements(mode, verts, ty, offset, instances);
                }
            }
        }
        true
    }

    fn draw(&mut self, gx: &Gx<'_>, st: &mut State, d: &Draw) {
        use super::timing::{Phase, span};
        let pkey = pipeline::pipeline_key(st);
        let depth_scale = if pkey.bias.is_some_and(|b| !b.steps) && st.depth_stencil != 0 {
            let internal = st
                .objects
                .get(&st.depth_stencil)
                .and_then(|o| format::gl_format(o.format))
                .map_or(format::GL_DEPTH24_STENCIL8, |f| f.internal);
            self.depth_bias_scale(internal)
        } else {
            16_777_215.0
        };
        let targets = span(Phase::DrawTargets);
        let Some(size) = self.bind_targets(gx, st) else {
            return;
        };
        drop(targets);
        self.count_draw();
        let state = span(Phase::DrawState);
        self.apply_view(pipeline::view_key(st));
        self.apply_pipeline(pkey, depth_scale);
        drop(state);
        // Vertex layout.
        let decl_obj = st.vertex_declaration;
        let elems = match st.objects.get(&decl_obj) {
            Some(o) if decl_obj != 0 && st.use_decl => {
                if !self.caching {
                    decl_elements(&o.blob)
                } else {
                    self.decls
                        .entry(decl_obj)
                        .or_insert_with(|| decl_elements(&o.blob))
                        .clone()
                }
            }
            _ => fvf_elements(st.fvf).0,
        };
        let vs_obj = vertex_shader_in_use(st, &elems);
        let ps_obj = st
            .objects
            .get(&st.pixel_shader)
            .filter(|o| o.kind == Some(Kind::PixelShader) && !o.blob.is_empty())
            .map(|_| st.pixel_shader);
        // User clip planes enabled (D3DRS_CLIPPING and D3DRS_CLIPPLANEENABLE).
        // Wine: dlls/wined3d/stateblock.c wined3d_device_apply_stateblock (WINED3D_RS_CLIPPING)
        let clip_mask = if st.render_states.get(rs::CLIPPING).copied().unwrap_or(0) != 0 {
            (st.render_states
                .get(rs::CLIPPLANEENABLE)
                .copied()
                .unwrap_or(0)
                & 0x3f) as u8
        } else {
            0
        };
        let clip_v4 = glsl::clip_vec4s(clip_mask);
        let is_points = d.prim == 1;
        let (vs, vs_links) = match vs_obj {
            Some(obj) => {
                // Inputs fed from D3DCOLOR elements are swizzled; which register reads which
                // usage is known after translation, so look it up from the dcls (parsed once
                // per shader).
                if !self.caching {
                    self.vs_dcls.remove(&obj);
                }
                let (dcls, links) = self.vs_dcls.entry(obj).or_insert_with(|| {
                    st.objects
                        .get(&obj)
                        .map_or((Vec::new(), [0; 3]), |o| vs_dcl_info(&o.blob))
                });
                let mut key = glsl::VsKey {
                    clip: clip_mask,
                    draws_points: is_points,
                    ..Default::default()
                };
                let r = &st.render_states;
                if r.get(rs::FOGENABLE).is_some_and(|&v| v != 0)
                    && r.get(rs::FOGTABLEMODE).is_some_and(|&v| v != 0)
                {
                    key.fog_src =
                        glsl::fog_coord(&st.transforms.get(&3).copied().unwrap_or(super::IDENTITY));
                }
                for &(reg, usage_, index) in dcls.iter() {
                    if elems
                        .iter()
                        .any(|e| e.usage == usage_ && e.index == index && e.ty == 4)
                    {
                        key.color_inputs |= 1 << reg;
                    }
                }
                (VsHalf::Shader(obj, key), *links)
            }
            None => {
                let mut k = Self::ffp_vs_key(st, &elems);
                k.clip = clip_mask;
                k.draws_points = is_points;
                (VsHalf::Ffp(k), [0; 3])
            }
        };
        let vertex_fog = matches!(vs, VsHalf::Shader(..))
            || matches!(vs, VsHalf::Ffp(k) if k.fog != 0 && k.fog != 5);
        let point_sprite = is_points
            && st
                .render_states
                .get(rs::POINTSPRITEENABLE)
                .copied()
                .unwrap_or(0)
                != 0;
        let ps = match ps_obj {
            Some(obj) => {
                let mut key = glsl::PsKey {
                    common: Self::frag_common(st, vertex_fog),
                    clip: clip_v4,
                    point_sprite,
                    ..Default::default()
                };
                let ver = st.objects[&obj]
                    .blob
                    .get(..4)
                    .map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()) & 0xffff);
                // Pixel shader 3.0 does its own fog: the fixed-function fog stage only follows
                // shaders before 3.0 (Direct3D 9; wined3d likewise).
                if ver >= 0x0300 {
                    key.common.fog = 0;
                    key.links = vs_links;
                }
                for i in 0..16 {
                    if let Some((ty, fix)) = Self::stage_texture(st, i) {
                        if ver < 0x0200 {
                            key.tex_types[i] = ty;
                        }
                        // Only where the dcl and the bound texture disagree (2D vs volume),
                        // so matching draws share one program.
                        let (vol, two_d) = st.objects[&obj].sampler_dcls;
                        match ty {
                            0 if vol & (1 << i) != 0 => key.bound_2d |= 1 << i,
                            2 if two_d & (1 << i) != 0 => key.bound_3d |= 1 << i,
                            _ => {}
                        }
                        key.fixups[i] = fix;
                    }
                    if ver < 0x0200
                        && i < 8
                        && st.stage_states[i][tss::TEXTURETRANSFORMFLAGS] & 0x100 != 0
                    {
                        key.projected |= 1 << i;
                    }
                }
                PsHalf::Shader(obj, key)
            }
            None => {
                let mut k = Self::ffp_ps_key(st);
                k.common = Self::frag_common(st, vertex_fog);
                k.clip = clip_v4;
                k.point_sprite = point_sprite;
                PsHalf::Ffp(k)
            }
        };
        let program_span = span(Phase::DrawProgram);
        let Some(key) = self.program(st, vs, ps) else {
            return;
        };
        let (program, samplers, vs_inputs, vs_consts, ps_consts) = {
            let p = &self.programs[&key];
            (
                p.program,
                p.samplers,
                p.vs_inputs.clone(),
                p.vs_consts,
                p.ps_consts,
            )
        };
        if self.cache.program != Some(program) {
            unsafe { self.gl().use_program(Some(program)) };
            self.cache.program = Some(program);
        }
        drop(program_span);
        let uniforms = span(Phase::DrawUniforms);
        self.set_uniforms(st, key, size, vs_consts, ps_consts, is_points);
        drop(uniforms);
        let textures = span(Phase::DrawTextures);
        self.bind_textures(gx, st, samplers);
        drop(textures);
        let _rest = span(Phase::DrawRest);
        // Attribute locations.
        let locations: Vec<(u32, Element)> = match vs {
            VsHalf::Ffp(_) => elems
                .iter()
                .filter_map(|e| ffp_location(e.usage, e.index).map(|l| (l, *e)))
                .collect(),
            VsHalf::Shader(..) => vs_inputs
                .iter()
                .filter_map(|&(r, u, i)| {
                    elems
                        .iter()
                        .find(|e| e.usage == u && e.index == i)
                        .or_else(|| {
                            // POSITIONT data read through a dcl_position.
                            (u == usage::POSITION && i == 0)
                                .then(|| elems.iter().find(|e| e.usage == usage::POSITIONT))
                                .flatten()
                        })
                        .map(|e| (r as u32, *e))
                })
                .collect(),
        };
        let Some((mode, verts)) = prim_mode(d.prim, d.count) else {
            return;
        };
        // D3DSHADE_FLAT: the vertices go in the order that puts Direct3D's shading vertex last
        // (glsl::flat_order), from the upload path below.
        // The order itself is built only after the upload path below has checked the draw's
        // range against guest memory (the count is the program's).
        let flat = Self::flat(ps) && glsl::flat_prim(d.prim);
        // D3DCAPS9.MaxPrimitiveCount: a larger count is refused before it gets here (d3d9's
        // draw calls, flat_count_refused); other callers' are skipped, since the flat copies
        // are sized by the count.
        if flat && d.count > glsl::MAX_PRIMITIVE_COUNT {
            log::warn!(
                "d3d9: flat draw of {} primitives skipped (MaxPrimitiveCount)",
                d.count
            );
            return;
        }
        if self.caching && !flat && self.draw_buffers(gx, st, d, &locations, mode, verts) {
            if let Some(s) = self.stats.as_mut() {
                s.buffer_draws += 1;
            }
            if super::tracing() {
                log::info!("trace draw: program {key:?} (GL buffers)");
            }
            return;
        }
        let gl = &self.r.gl;
        match (d.indexed, d.up_indices) {
            (None, None) => {
                if !self.setup_vertices(gx, st, &elems, &locations, d, d.start.max(0) as u32, verts)
                {
                    return;
                }
                if flat && self.uploaded_streams == 0 {
                    // No vertex range was read (an unbound stream, a NULL buffer): nothing
                    // bounds the program's count, so the flat copies aren't made.
                    log::warn!("d3d9: flat draw of {verts} vertices skipped: no vertex data");
                    return;
                }
                let order = if flat {
                    match glsl::flat_order(d.prim, verts as usize) {
                        Some(o) => Some(o),
                        None => {
                            log::warn!("d3d9: flat draw of {verts} vertices skipped: no memory");
                            return;
                        }
                    }
                } else {
                    None
                };
                match order {
                    _ if crate::bot::draws_skipped() => {}
                    None => unsafe { self.gl().draw_arrays(mode, 0, verts as i32) },
                    Some((mode, order)) => {
                        let mut idx: Vec<u8> = Vec::new();
                        if idx
                            .try_reserve_exact(order.len().saturating_mul(4))
                            .is_err()
                        {
                            log::warn!("d3d9: flat draw of {verts} vertices skipped: no memory");
                            return;
                        }
                        idx.extend(order.iter().flat_map(|&i| (i as u32).to_le_bytes()));
                        self.count_upload(idx.len());
                        let gl = &self.r.gl;
                        unsafe {
                            gl.bind_buffer(ELEMENT_ARRAY_BUFFER, Some(self.ibuf));
                            gl.buffer_data_u8_slice(ELEMENT_ARRAY_BUFFER, &idx, STREAM_DRAW);
                            gl.draw_elements(mode, order.len() as i32, UNSIGNED_INT, 0);
                        }
                    }
                }
            }
            _ => {
                // Indices: from the index buffer (or the UP pointer), rebased to the vertex
                // range uploaded.
                let (index_addr, fmt) = match d.up_indices {
                    Some((p, f)) => (p, f),
                    None => {
                        let Some(o) = st.objects.get(&st.indices) else {
                            return;
                        };
                        if o.data == 0 {
                            return;
                        }
                        (o.data, o.format)
                    }
                };
                let (start_index, min, num) = d.indexed.unwrap_or((0, 0, 0));
                let wide = fmt == format::fmt::INDEX32;
                let isz = if wide { 4 } else { 2 };
                // Wine: d3d9_device_DrawIndexedPrimitive doesn't check the index range against
                // the buffer (wined3d draws what is there); a range past the guest memory (a
                // StartIndex of the program's) skips the draw instead of slicing past it.
                let Some(ibytes) = gx.bytes(index_addr + start_index * isz, (verts * isz) as usize)
                else {
                    log::warn!(
                        "d3d9: draw skipped: indices from {start_index} aren't guest memory"
                    );
                    return;
                };
                let first = (d.start + min as i32).max(0) as u32;
                let num = if num == 0 {
                    // Find the range from the indices.
                    let mut hi = 0u32;
                    for c in ibytes.chunks_exact(isz as usize) {
                        let v = if wide {
                            u32::from_le_bytes(c.try_into().unwrap())
                        } else {
                            u16::from_le_bytes(c.try_into().unwrap()) as u32
                        };
                        hi = hi.max(v);
                    }
                    hi + 1 - min
                } else {
                    num
                };
                // Rebase: index i addresses vertex start + i; uploaded from `first`.
                let rebase = min;
                let mut idx: Vec<u8> = Vec::new();
                if idx.try_reserve_exact(ibytes.len()).is_err() {
                    log::warn!("d3d9: draw of {verts} indices skipped: no memory");
                    return;
                }
                for c in ibytes.chunks_exact(isz as usize) {
                    let v = if wide {
                        u32::from_le_bytes(c.try_into().unwrap())
                    } else {
                        u16::from_le_bytes(c.try_into().unwrap()) as u32
                    };
                    let v = v.wrapping_sub(rebase);
                    if wide {
                        idx.extend_from_slice(&v.to_le_bytes());
                    } else {
                        idx.extend_from_slice(&(v as u16).to_le_bytes());
                    }
                }
                let _ = gl;
                let (mode, verts, idx) = match flat {
                    false => (mode, verts, idx),
                    true => {
                        let n = isz as usize;
                        // The indices read (checked against guest memory above), not the count.
                        let Some((mode, order)) =
                            glsl::flat_order(d.prim, idx.len().checked_div(n).unwrap_or(0))
                        else {
                            log::warn!("d3d9: flat draw of {verts} indices skipped: no memory");
                            return;
                        };
                        let mut out = Vec::new();
                        if out
                            .try_reserve_exact(order.len().saturating_mul(n))
                            .is_err()
                        {
                            log::warn!("d3d9: flat draw of {verts} indices skipped: no memory");
                            return;
                        }
                        for &i in &order {
                            let at = i.wrapping_mul(n);
                            if let Some(c) = idx.get(at..at.wrapping_add(n)) {
                                out.extend_from_slice(c);
                            }
                        }
                        (mode, order.len() as u32, out)
                    }
                };
                if !self.setup_vertices(gx, st, &elems, &locations, d, first, num) {
                    return;
                }
                self.count_upload(idx.len());
                let gl = &self.r.gl;
                unsafe {
                    gl.bind_buffer(ELEMENT_ARRAY_BUFFER, Some(self.ibuf));
                    gl.buffer_data_u8_slice(ELEMENT_ARRAY_BUFFER, &idx, STREAM_DRAW);
                }
                if !crate::bot::draws_skipped() {
                    let ty = if wide { UNSIGNED_INT } else { UNSIGNED_SHORT };
                    self.draw_elements(mode, verts, ty, 0, instance_count(st, d));
                }
            }
        }
        if super::tracing() {
            log::info!("trace draw: program {key:?}");
        }
    }

    fn set_uniforms(
        &mut self,
        st: &State,
        key: (VsHalf, PsHalf),
        _size: (u32, u32),
        vs_consts: usize,
        ps_consts: usize,
        is_points: bool,
    ) {
        let r = &st.render_states;
        let [vx, vy, vw, vh, _, _] = st.viewport;
        self.set(
            key,
            "u_posfix",
            3,
            &fw(&[1.0 / vw.max(1) as f32, 1.0 / vh.max(1) as f32, 0.0, 0.0]),
        );
        if is_points {
            // Wine: dlls/wined3d/stateblock.c (point size & clamp constants; MaxPointSize = 64.0).
            let ps_size = f32::from_bits(r[rs::POINTSIZE]);
            let ps_min = f32::from_bits(r[rs::POINTSIZE_MIN]).max(0.0);
            let ps_max = f32::from_bits(r[rs::POINTSIZE_MAX]).max(0.0).min(64.0);
            self.set(key, "u_pointsize", 3, &fw(&[ps_size, ps_min, ps_max, 1.0]));
        }
        self.set(key, "u_alpharef", 0, &fw(&[(r[rs::ALPHAREF] & 255) as f32]));
        let (fs, fe, fd) = (
            f32::from_bits(r[rs::FOGSTART]),
            f32::from_bits(r[rs::FOGEND]),
            f32::from_bits(r[rs::FOGDENSITY]),
        );
        let inv = if fe != fs { 1.0 / (fe - fs) } else { 0.0 };
        self.set(key, "u_fogparam", 3, &fw(&[fs, fe, fd, inv]));
        self.set(key, "u_fogcolor", 3, &fw(&color(r[rs::FOGCOLOR])));
        let mut bump = Vec::new();
        let mut lum = Vec::new();
        for s in st.stage_states.iter() {
            for k in 0..4 {
                bump.push(s[tss::BUMPENVMAT00 + k]);
            }
            lum.push(s[tss::BUMPENVLSCALE]);
            lum.push(s[tss::BUMPENVLOFFSET]);
        }
        self.set(key, "u_bumpenv", 3, &bump);
        self.set(key, "u_bumplum", 1, &lum);
        match key.0 {
            VsHalf::Ffp(k) => {
                let ident = super::IDENTITY;
                let world = st.transforms.get(&256).copied().unwrap_or(ident);
                let view = st.transforms.get(&2).copied().unwrap_or(ident);
                let proj = st.transforms.get(&3).copied().unwrap_or(ident);
                let wv = mat_mul(&world, &view);
                self.set(key, "u_wv", 14, &fw(&wv));
                if k.vertex_blends > 0 {
                    let mut wvb = Vec::with_capacity(48);
                    for i in 1..=3u32 {
                        let w = st
                            .transforms
                            .get(&256u32.wrapping_add(i))
                            .copied()
                            .unwrap_or(ident);
                        wvb.extend(fw(&mat_mul(&w, &view)));
                    }
                    self.set(key, "u_wv_blend", 14, &wvb);
                }
                self.set(key, "u_proj", 14, &fw(&proj));
                if k.clip != 0 {
                    // User clip planes in eye space: (V⁻¹)ᵀ c, so dot(c', V M p) = dot(c, M p).
                    // Wine: dlls/wined3d/stateblock.c wined3d_device_apply_stateblock (FFP clip planes).
                    let it = transpose(&invert(&view).unwrap_or(ident));
                    let mut cp = Vec::with_capacity(super::MAX_CLIP_PLANES * 4);
                    for p in st.clip_planes.iter().take(super::MAX_CLIP_PLANES) {
                        cp.extend(fw(&transform4(&it, p.map(f32::from_bits))));
                    }
                    self.set(key, "u_clip_planes", 3, &cp);
                }
                if k.uses_normal() && k.vertex_blends == 0 {
                    self.set(
                        key,
                        "u_normalmat",
                        13,
                        &fw(&normal_matrix(&wv, k.legacy_lighting)),
                    );
                }
                if !k.rhw && k.texmat_mask != 0 {
                    const TEXMAT_NAMES: [&str; 8] = [
                        "u_texmat0",
                        "u_texmat1",
                        "u_texmat2",
                        "u_texmat3",
                        "u_texmat4",
                        "u_texmat5",
                        "u_texmat6",
                        "u_texmat7",
                    ];
                    for (i, &name) in TEXMAT_NAMES.iter().enumerate() {
                        if k.texmat_mask & (1 << i) != 0 {
                            self.set(key, name, 14, &fw(&Self::stage_texture_matrix(st, &k, i)));
                        }
                    }
                }
                self.set(
                    key,
                    "u_screen",
                    3,
                    &fw(&[
                        vx as f32,
                        vy as f32,
                        2.0 / vw.max(1) as f32,
                        -2.0 / vh.max(1) as f32,
                    ]),
                );
                if is_points {
                    // Wine: dlls/wined3d/stateblock.c (point scale attenuation divided by vh^2).
                    let point_scale = if r.get(rs::POINTSCALEENABLE).copied().unwrap_or(0) != 0 {
                        let h = vh.max(1) as f32;
                        let sf = h * h;
                        [
                            f32::from_bits(r.get(rs::POINTSCALE_A).copied().unwrap_or(0)) / sf,
                            f32::from_bits(r.get(rs::POINTSCALE_B).copied().unwrap_or(0)) / sf,
                            f32::from_bits(r.get(rs::POINTSCALE_C).copied().unwrap_or(0)) / sf,
                            0.0,
                        ]
                    } else {
                        [1.0, 0.0, 0.0, 0.0]
                    };
                    self.set(key, "u_pointscale", 3, &fw(&point_scale));
                }
                if k.lighting {
                    // D3DMATERIAL9: Diffuse, Ambient, Specular, Emissive (RGBA floats), Power.
                    let m = &st.material;
                    self.set(key, "u_mat_diffuse", 3, &fw(&m[0..4]));
                    self.set(key, "u_mat_ambient", 3, &fw(&m[4..8]));
                    self.set(key, "u_mat_specular", 3, &fw(&m[8..12]));
                    self.set(key, "u_mat_emissive", 3, &fw(&m[12..16]));
                    self.set(key, "u_mat_power", 0, &fw(&m[16..17]));
                    self.set(key, "u_ambient", 3, &fw(&color(r[rs::AMBIENT])));
                    let mut lights: Vec<_> = st.lights.iter().filter(|(_, l)| l.1).collect();
                    lights.sort_by_key(|(i, _)| **i);
                    let (mut dif, mut spe, mut amb, mut pos, mut dir, mut att, mut spot) = (
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                    );
                    let xform = |v: [f32; 3], w: f32| -> Vec<f32> {
                        (0..4)
                            .map(|c| {
                                v[0] * view[c]
                                    + v[1] * view[4 + c]
                                    + v[2] * view[8 + c]
                                    + w * view[12 + c]
                            })
                            .collect()
                    };
                    for (_, (l, _)) in lights.iter().take(8) {
                        // D3DLIGHT9: Type, Diffuse[4], Specular[4], Ambient[4], Position[3],
                        // Direction[3], Range, Falloff, Attenuation0-2, Theta, Phi.
                        let f = |i: usize| f32::from_bits(l[i]);
                        dif.extend_from_slice(&[f(1), f(2), f(3), f(4)]);
                        spe.extend_from_slice(&[f(5), f(6), f(7), f(8)]);
                        amb.extend_from_slice(&[f(9), f(10), f(11), f(12)]);
                        pos.extend(xform([f(13), f(14), f(15)], 1.0));
                        dir.extend(xform([f(16), f(17), f(18)], 0.0));
                        att.extend_from_slice(&[f(19), f(21), f(22), f(23)]);
                        spot.extend_from_slice(&[
                            (f(24) / 2.0).cos(),
                            (f(25) / 2.0).cos(),
                            f(20),
                            0.0,
                        ]);
                    }
                    self.set(key, "u_light_diffuse", 3, &fw(&dif));
                    self.set(key, "u_light_specular", 3, &fw(&spe));
                    self.set(key, "u_light_ambient", 3, &fw(&amb));
                    self.set(key, "u_light_pos", 3, &fw(&pos));
                    self.set(key, "u_light_dir", 3, &fw(&dir));
                    self.set(key, "u_light_att", 3, &fw(&att));
                    self.set(key, "u_light_spot", 3, &fw(&spot));
                }
            }
            VsHalf::Shader(_, k) => {
                if k.clip != 0 {
                    // Programmable vertex shader clip planes are already in clip space.
                    // Wine: dlls/wined3d/stateblock.c wined3d_device_apply_stateblock
                    let mut cp = Vec::with_capacity(super::MAX_CLIP_PLANES * 4);
                    for p in st.clip_planes.iter().take(super::MAX_CLIP_PLANES) {
                        cp.extend_from_slice(p);
                    }
                    self.set(key, "u_clip_planes", 3, &cp);
                }
                let mut c: Vec<u32> = st.vs_const_f[..vs_consts.min(st.vs_const_f.len())]
                    .iter()
                    .flatten()
                    .map(|v| v.to_bits())
                    .collect();
                if let Some(p) = self.programs.get(&key) {
                    for &(idx, bits) in &p.vs_defs {
                        let base = (idx as usize).saturating_mul(4);
                        if let Some(dst) = c.get_mut(base..base.saturating_add(4)) {
                            for (d, s) in dst.iter_mut().zip(bits) {
                                *d = s;
                            }
                        }
                    }
                }
                self.set(key, "vc", 3, &c);
                let ci: Vec<u32> = st.vs_const_i.iter().flatten().map(|&v| v as u32).collect();
                self.set(key, "vi", 7, &ci);
                self.set(key, "vb", 4, &st.vs_const_b);
            }
        }
        match key.1 {
            PsHalf::Ffp(k) => {
                if k.color_key {
                    let ck = st.color_key.unwrap_or_default();
                    self.set(key, "u_colorkey", 3, &fw(&ck));
                }
                self.set(key, "u_tfactor", 3, &fw(&color(r[rs::TEXTUREFACTOR])));
                let tc: Vec<f32> = st
                    .stage_states
                    .iter()
                    .flat_map(|s| color(s[tss::CONSTANT]))
                    .collect();
                self.set(key, "u_tssconst", 3, &fw(&tc));
            }
            PsHalf::Shader(..) => {
                let clamp = self.programs.get(&key).is_some_and(|p| p.ps_clamp_consts);
                let mut c: Vec<u32> = st.ps_const_f[..ps_consts.min(st.ps_const_f.len())]
                    .iter()
                    .flatten()
                    .map(|v| {
                        let v = if clamp { v.max(-1.0).min(1.0) } else { *v };
                        v.to_bits()
                    })
                    .collect();
                if let Some(p) = self.programs.get(&key) {
                    for &(idx, bits) in &p.ps_defs {
                        let base = (idx as usize).saturating_mul(4);
                        if let Some(dst) = c.get_mut(base..base.saturating_add(4)) {
                            for (d, s) in dst.iter_mut().zip(bits) {
                                *d = s;
                            }
                        }
                    }
                }
                self.set(key, "pc", 3, &c);
                let ci: Vec<u32> = st.ps_const_i.iter().flatten().map(|&v| v as u32).collect();
                // The pixel stage's own names (glsl.rs Gen::int_bool; issue 1055).
                self.set(key, "pi", 7, &ci);
                self.set(key, "pb", 4, &st.ps_const_b);
            }
        }
    }

    /// Clear rectangles of `fb`'s attachments (in its pixels; None: all of it, within the
    /// scissor box given).
    fn clear_rects(&self, rects: &[[i32; 4]], area: [i32; 4], flags: u32, c: u32, z: f32, s: u32) {
        let gl = self.gl();
        let col = color(c);
        unsafe {
            gl.enable(SCISSOR_TEST);
            gl.color_mask(true, true, true, true);
            gl.depth_mask(true);
            gl.stencil_mask_separate(FRONT_AND_BACK, 0xffff_ffff);
            gl.clear_color(col[0], col[1], col[2], col[3]);
            gl.clear_depth_f32(z);
            gl.clear_stencil(s as i32);
            let mut mask = 0;
            if flags & 1 != 0 {
                mask |= COLOR_BUFFER_BIT;
            }
            if flags & 2 != 0 {
                mask |= DEPTH_BUFFER_BIT;
            }
            if flags & 4 != 0 {
                mask |= STENCIL_BUFFER_BIT;
            }
            let whole = [area];
            let list: &[[i32; 4]] = if rects.is_empty() { &whole } else { rects };
            for r in list {
                let l = r[0].max(area[0]);
                let t = r[1].max(area[1]);
                let rr = r[2].min(area[2]);
                let b = r[3].min(area[3]);
                if rr <= l || b <= t {
                    continue;
                }
                gl.scissor(l, t, rr - l, b - t);
                gl.clear(mask);
            }
        }
    }
}

/// THESEUS_D3D9_TEXDUMP=<dir>: write each uploaded RGBA8 texture level as a PPM (RGB) and its
/// alpha as a PGM, for checking format conversions on real data.
fn dump_texture(part: u32, o: &Object, rgba: &[u8], f: &GlFormat) {
    static DIR: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let Some(dir) = DIR.get_or_init(|| host::env_var("THESEUS_D3D9_TEXDUMP")) else {
        return;
    };
    let (w, h) = (o.width as usize, o.height as usize);
    if f.bytes != 4 || f.format != RGBA || f.ty != UNSIGNED_BYTE || rgba.len() < w * h * 4 || w < 8
    {
        return;
    }
    let mut ppm = format!("P6 {w} {h} 255\n").into_bytes();
    for p in rgba.chunks_exact(4).take(w * h) {
        ppm.extend_from_slice(&p[..3]);
    }
    let _ = std::fs::write(
        format!("{dir}/tex-{part:x}-{:x}-{w}x{h}.ppm", o.format),
        ppm,
    );
}

/// THESEUS_D3D9_TEXDUMP: a texture's top level as the game unlocks it, converted on the CPU
/// as an upload would (whether or not it is ever drawn).
fn dump_unlocked_gx(gx: &Gx<'_>, st: &State, surface: u32) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| host::env_var("THESEUS_D3D9_TEXDUMP").is_some()) {
        return;
    }
    let Some(o) = st.objects.get(&surface) else {
        return;
    };
    let Some(f) = format::gl_format(o.format) else {
        return;
    };
    if o.data == 0 || f.depth {
        return;
    }
    let (pitch, size) = super::image_size(o.format, o.width, o.height);
    let Some(level) = gx.bytes(o.data, size as usize) else {
        return;
    };
    let rgba = format::convert(
        &f,
        level,
        pitch as usize,
        o.width,
        o.height,
        &[[255; 4]; 256],
    );
    dump_texture(surface, o, &rgba, &f);
}

// ---- Entry points for the device (d3d9 mod.rs), with the device state locked.

// provenance: wine-informed dlls/d3d9/device.c d3d9_device_DrawIndexedPrimitive
/// Hardware instancing (SetStreamSourceFreq): the instances a draw draws. An indexed draw
/// (DrawIndexedPrimitive, DrawIndexedPrimitiveUP) draws stream 0's frequency of them, whatever
/// stream 0's flags (Wine passes streams[0].frequency as the instance count; 0 and 1 draw
/// once); a plain draw draws one (Wine passes 0).
fn instance_count(st: &State, d: &Draw) -> u32 {
    if d.indexed.is_none() {
        return 1;
    }
    (st.stream_freq[0] & 0x7f_ffff).max(1)
}

// provenance: wine-informed dlls/wined3d/context.c wined3d_stream_info_from_declaration
/// Whether stream `stream` steps once per instance (D3DSTREAMSOURCE_INSTANCEDATA): its
/// attributes take divisor 1 in every draw from the streams, a plain draw reading instance 0.
fn instance_stream(st: &State, d: &Draw, stream: u32) -> bool {
    d.up.is_none()
        && st
            .stream_freq
            .get(stream as usize)
            .is_some_and(|f| f & super::STREAMSOURCE_INSTANCEDATA != 0)
}

/// A draw's GL mode and vertex count (D3DPRIMITIVETYPE 1-6), or None for another type.
fn prim_mode(prim: u32, count: u32) -> Option<(u32, u32)> {
    Some(match prim {
        1 => (0x0000, count),
        2 => (0x0001, count.wrapping_mul(2)),
        3 => (0x0003, count.wrapping_add(1)),
        4 => (0x0004, count.wrapping_mul(3)),
        5 => (0x0005, count.wrapping_add(2)),
        6 => (0x0006, count.wrapping_add(2)),
        _ => return None,
    })
}

/// Where the backend reads guest bytes from (cs.rs): the game's memory (flag off, or a sync
/// command, whose caller is blocked until it has run), or a deferred command's copies
/// (replica.rs Shadow), since by the time it runs the game may have written the memory again.
pub struct Gx<'a> {
    pub thread_id: u32,
    mem: Option<&'a runtime::Memory<'static>>,
    shadow: Option<&'a super::replica::Shadow>,
}

impl<'a> Gx<'a> {
    pub fn of(ctx: &'a Context) -> Gx<'a> {
        Gx {
            thread_id: ctx.thread_id,
            mem: Some(&ctx.memory),
            shadow: None,
        }
    }

    pub fn shadow(thread_id: u32, shadow: &'a super::replica::Shadow) -> Gx<'a> {
        Gx {
            thread_id,
            mem: None,
            shadow: Some(shadow),
        }
    }

    pub fn bytes(&self, addr: u32, len: usize) -> Option<&'a [u8]> {
        if let Some(mem) = self.mem {
            return crate::guest::bytes(mem, addr, len);
        }
        let b = self.shadow.and_then(|s| s.bytes(addr, len));
        if b.is_none() {
            // Guest memory would have answered a range past its buffer's end (a sloppy
            // NumVertices); the copies hold only each object's own bytes.
            crate::faked::faked!(
                kind: "flag",
                "d3d9",
                "THESEUS_D3D9_CS: a deferred command read guest bytes outside the copied objects (that part of the draw skipped)"
            );
        }
        b
    }

    /// A draw's vertices first..first+count of a stream at `addr`: as `bytes`, but from the
    /// copies a range running past its buffer's end is cut at that end. NumVertices is a hint
    /// that may reach past the buffer (Wine's test_sysmem_draw: BaseVertexIndex 4 and 5
    /// vertices of an 8-vertex buffer) while the indices read only vertices it holds; the
    /// flag-off draw reads the guest memory after the buffer instead.
    pub fn vertex_bytes(&self, addr: u32, len: usize) -> Option<&'a [u8]> {
        if self.mem.is_some() {
            return self.bytes(addr, len);
        }
        let shadow = self.shadow?;
        if let Some(b) = shadow.bytes(addr, len) {
            return Some(b);
        }
        let b = shadow.bytes_upto(addr, len);
        if b.is_some() {
            crate::faked::faked!(
                kind: "flag",
                "d3d9",
                "THESEUS_D3D9_CS: a deferred draw's vertex range ran past its buffer's copy; the GL buffer gets the bytes up to the buffer's end (flag off: the guest memory after it)"
            );
            return b;
        }
        self.bytes(addr, len)
    }

    /// The `len` bytes a draw's stream reads from `addr` (stream_read_len). An indexed draw's
    /// range may be cut at its buffer's end (vertex_bytes: its indices read only vertices the
    /// buffer holds). A non-indexed draw reads every vertex of its range, so from the copies a
    /// range past its buffer's copy is the copy up to the buffer's end and zeros after it, as
    /// long as draw_arrays reads (issue 2386: wined3d draws it, its range unchecked,
    /// dlls/wined3d/context.c wined3d_stream_info_from_declaration; flag off reads the guest
    /// memory after the buffer). None only for a range starting in no copy (or past the
    /// guest memory, flag off).
    pub fn draw_vertex_bytes(
        &self,
        addr: u32,
        len: usize,
        indexed: bool,
    ) -> Option<std::borrow::Cow<'a, [u8]>> {
        use std::borrow::Cow;
        if indexed || self.mem.is_some() {
            return self.vertex_bytes(addr, len).map(Cow::Borrowed);
        }
        let shadow = self.shadow?;
        if let Some(b) = shadow.bytes(addr, len) {
            return Some(Cow::Borrowed(b));
        }
        let Some(b) = shadow.bytes_upto(addr, len) else {
            crate::faked::faked!(
                kind: "flag",
                "d3d9",
                "THESEUS_D3D9_CS: a deferred draw's stream starts in no copied buffer (the draw skipped; flag off: it reads the guest memory there)"
            );
            return None;
        };
        // (Bounded: the zeros stand for guest memory flag off reads, a range it holds.)
        if len > MAX_ZERO_FILL {
            crate::faked::faked!(
                kind: "flag",
                "d3d9",
                "THESEUS_D3D9_CS: a deferred draw's vertex range ran more than 64 MiB past its buffer's copy (the draw skipped; flag off: it reads the guest memory after the buffer)"
            );
            return None;
        }
        crate::faked::faked!(
            kind: "flag",
            "d3d9",
            "THESEUS_D3D9_CS: a deferred draw's vertex range ran past its buffer's copy: zeros after the buffer's end (flag off: the guest memory after it; Wine: GL's out-of-range vertex fetch)"
        );
        let mut v = Vec::with_capacity(len);
        v.extend_from_slice(b);
        v.resize(len, 0);
        Some(Cow::Owned(v))
    }
}

/// The most zeros draw_vertex_bytes puts after a buffer's copy for a deferred draw.
const MAX_ZERO_FILL: usize = 64 << 20;

/// The bytes GL reads of a stream for `count` vertices `stride` apart whose last element ends
/// `end` bytes into a vertex: (count - 1) strides and one vertex's elements, not count whole
/// strides (a stream at an offset into a buffer shared with another stream ends short of
/// those). Stride 0 is one vertex (a constant attribute, set_divisors).
pub(crate) fn stream_read_len(count: u32, stride: u32, end: u32) -> u64 {
    if count == 0 {
        0
    } else {
        (count.saturating_sub(1) as u64)
            .saturating_mul(stride as u64)
            .saturating_add(end as u64)
    }
}

/// A DrawPrimitiveUP's guest bytes, copied for a deferred draw (cs::defer): the indices and
/// vertices `draw` reads (its index read, and setup_vertices with the same first and count).
fn up_copies(gx: &Gx<'_>, d: &Draw) -> Vec<(u32, Vec<u8>)> {
    let mut out = Vec::new();
    let (Some((data, stride)), Some((_, verts))) = (d.up, prim_mode(d.prim, d.count)) else {
        return out;
    };
    let (mut first, mut count) = (d.start.max(0) as u32, verts);
    if let Some((index_data, fmt)) = d.up_indices {
        let isz: u32 = if fmt == format::fmt::INDEX32 { 4 } else { 2 };
        let (start_index, min, num) = d.indexed.unwrap_or((0, 0, 0));
        let at = index_data.wrapping_add(start_index.wrapping_mul(isz));
        let Some(ib) = gx.bytes(at, verts.wrapping_mul(isz) as usize) else {
            return out;
        };
        first = d.start.wrapping_add(min as i32).max(0) as u32;
        count = if num == 0 {
            // (Index bytes as draw reads them: 16- or 32-bit little-endian.)
            let hi = if isz == 4 {
                ib.chunks_exact(4)
                    .map(|c| <[u8; 4]>::try_from(c).map_or(0, u32::from_le_bytes))
                    .max()
            } else {
                ib.chunks_exact(2)
                    .map(|c| <[u8; 2]>::try_from(c).map_or(0, |b| u16::from_le_bytes(b) as u32))
                    .max()
            }
            .unwrap_or(0);
            hi.wrapping_add(1).wrapping_sub(min)
        } else {
            num
        };
        out.push((at, ib.to_vec()));
    }
    let start = (data as u64).saturating_add((first as u64).saturating_mul(stride as u64));
    let len = (count as u64).saturating_mul(stride.max(1) as u64);
    if let (Ok(start), Ok(len)) = (u32::try_from(start), usize::try_from(len))
        && let Some(b) = gx.bytes(start, len)
    {
        out.push((start, b.to_vec()));
    }
    out
}

/// The objects a draw reads that are still locked (CS: replica.rs sends them as they stand):
/// its streams and indices, and the bound textures' levels.
pub(crate) fn drawn_held(st: &State) -> Vec<u32> {
    let held = |k: &u32| st.objects.get(k).is_some_and(|o| o.locks != 0);
    let mut v: Vec<u32> = st
        .streams
        .values()
        .map(|s| s.0)
        .chain([st.indices])
        .filter(held)
        .collect();
    // A texture level still locked that the draw samples goes as it stands too. Wine: a
    // write map invalidates every location but the map binding (dlls/wined3d/texture.c
    // texture_resource_sub_resource_map), and nothing at draw checks map_count, so the
    // draw loads the level from system memory as it stands, as the flag-off draw reads it.
    for k in st.objects.held() {
        if !v.contains(&k)
            && st
                .textures
                .values()
                .any(|&t| t == k || st.objects.get(&t).is_some_and(|o| o.children.contains(&k)))
        {
            v.push(k);
        }
    }
    v
}

pub fn draw(ctx: &Context, st: &mut State, d: &Draw) {
    let d = *d;
    // The buffers it reads, sent even if still locked (replica.rs): only when one is.
    let drawn: Vec<u32> = if super::cs::deferring() {
        drawn_held(st)
    } else {
        Vec::new()
    };
    super::cs::defer_drawing(
        ctx,
        st,
        &drawn,
        |gx| up_copies(gx, &d),
        move |gx, st| {
            let _t = super::timing::span(super::timing::Phase::Draw);
            draw_gx(gx, st, &d)
        },
    );
}

/// IDirect3DDevice9::Clear: rects in render target pixels (empty: the whole viewport).
pub fn clear(
    ctx: &Context,
    st: &mut State,
    rects: &[[i32; 4]],
    flags: u32,
    c: u32,
    z: f32,
    s: u32,
) {
    let rects = rects.to_vec();
    super::cs::defer(
        ctx,
        st,
        |_| Vec::new(),
        move |gx, st| {
            let _t = super::timing::span(super::timing::Phase::Clear);
            clear_gx(gx, st, &rects, flags, c, z, s)
        },
    );
}

/// ColorFill. Deferred, so true even where the surface has no framebuffer (no caller reads it).
pub fn color_fill(
    ctx: &Context,
    st: &mut State,
    surface: u32,
    rect: Option<[i32; 4]>,
    c: u32,
) -> bool {
    if !super::cs::deferring() {
        let _t = super::timing::span(super::timing::Phase::ColorFill);
        return color_fill_gx(&Gx::of(ctx), st, surface, rect, c);
    }
    super::cs::defer(
        ctx,
        st,
        |_| Vec::new(),
        move |gx, st| {
            let _t = super::timing::span(super::timing::Phase::ColorFill);
            color_fill_gx(gx, st, surface, rect, c);
        },
    );
    true
}

pub fn gen_mips(ctx: &Context, st: &mut State, tex: u32) {
    super::cs::defer(
        ctx,
        st,
        |_| Vec::new(),
        move |gx, st| {
            let _t = super::timing::span(super::timing::Phase::GenMips);
            gen_mips_gx(gx, st, tex)
        },
    );
}

pub fn stretch_rect(
    ctx: &Context,
    st: &mut State,
    src: u32,
    src_rect: Option<[i32; 4]>,
    dst: u32,
    dst_rect: Option<[i32; 4]>,
    filter: u32,
) {
    super::cs::defer(
        ctx,
        st,
        |_| Vec::new(),
        move |gx, st| {
            let _t = super::timing::span(super::timing::Phase::StretchRect);
            stretch_rect_gx(gx, st, src, src_rect, dst, dst_rect, filter)
        },
    );
}

pub fn read_rgba(ctx: &Context, st: &mut State, surface: u32) -> Option<Vec<u8>> {
    super::cs::call(ctx, st, |gx, st| {
        let _t = super::timing::span(super::timing::Phase::ReadBack);
        read_rgba_gx(gx, st, surface)
    })
}

pub fn read_depth(ctx: &Context, st: &mut State, surface: u32) -> Option<Vec<u32>> {
    super::cs::call(ctx, st, |gx, st| {
        let _t = super::timing::span(super::timing::Phase::ReadBack);
        read_depth_gx(gx, st, surface)
    })
}

pub fn write_depth(
    ctx: &Context,
    st: &mut State,
    surface: u32,
    depth: &[u32],
    stencil: Option<&[u8]>,
) -> bool {
    super::cs::call(ctx, st, |gx, st| {
        write_depth_gx(gx, st, surface, depth, stencil)
    })
}

/// THESEUS_D3D9_TEXDUMP: reads the game's memory only (no GL), so it runs here.
pub fn dump_unlocked(ctx: &Context, st: &State, surface: u32) {
    dump_unlocked_gx(&Gx::of(ctx), st, surface)
}

/// THESEUS_D3D9_RTDUMP (dump_surface_gx); without it, nothing reaches the render thread.
pub fn dump_surface(ctx: &Context, st: &mut State, surface: u32, label: &str) {
    if rtdump_dir().is_none() {
        return;
    }
    super::cs::call(ctx, st, |gx, st| dump_surface_gx(gx, st, surface, label))
}

pub fn read_back(ctx: &mut Context, st: &mut State, surface: u32, into: u32) {
    super::cs::call_mut(ctx, st, |ctx, st| {
        let _t = super::timing::span(super::timing::Phase::ReadBack);
        read_back_here(ctx, st, surface, into)
    })
}

/// Present stays sync (crender-NOTES "Stage 1b"): drain, then read the frame back. The
/// replica's `uploaded` is cleared here: copy dropping (mod.rs drop_copies) is off with the
/// stream, and the list would only grow.
pub fn present(ctx: &mut Context, st: &mut State, backbuffer: u32) -> Frame {
    #[cfg(not(target_family = "wasm"))]
    let wanted = crate::user32::frame_pixels_wanted();
    #[cfg(target_family = "wasm")]
    let wanted = true;
    let win = crate::user32::host_window_size();
    if super::cs::deferring() {
        super::cs::count_present();
        // Nothing wants this frame's pixels (no window, shot or dump due): the render thread
        // presents it later, the game goes on (frame gate THESEUS_D3D9_CS_FRAMES).
        if !wanted
            && super::cs::defer_present(ctx, st, move |gx, st| {
                let _t = super::timing::span(super::timing::Phase::Present);
                let _ = present_here(gx, st, backbuffer, false, win);
                st.uploaded.clear();
            })
        {
            return Frame::Unread;
        }
    }
    super::cs::call_mut(ctx, st, |ctx, st| {
        let _t = super::timing::span(super::timing::Phase::Present);
        let f = present_here(&Gx::of(ctx), st, backbuffer, wanted, win);
        if super::cs::on_render_thread() {
            st.uploaded.clear();
        }
        f
    })
}

pub fn rotate_surfaces(ctx: &Context, st: &mut State, surfaces: &[u32]) {
    let surfaces = surfaces.to_vec();
    super::cs::defer(
        ctx,
        st,
        |_| Vec::new(),
        move |gx, st| rotate_surfaces_gx(gx, st, &surfaces),
    );
}

/// Remap cached FBO keys in lockstep with a swapchain surface rotation so existing GL
/// framebuffers keep matching their rotated texture attachments without rebuilding every frame.
pub(super) fn remap_fbo_keys<V>(
    fbos: &mut HashMap<([Option<(u32, u32)>; 4], Option<(u32, u32)>), V>,
    surfaces: &[u32],
) {
    let n = surfaces.len();
    if n < 2 {
        return;
    }
    let map_handle = |h: u32| -> u32 {
        surfaces
            .iter()
            .position(|&s| s == h)
            .and_then(|pos| {
                let prev = pos.checked_sub(1).unwrap_or_else(|| n.saturating_sub(1));
                surfaces.get(prev).copied()
            })
            .unwrap_or(h)
    };
    let old = std::mem::take(fbos);
    for (mut k, v) in old {
        for slot in &mut k.0 {
            if let Some((o, _)) = slot {
                *o = map_handle(*o);
            }
        }
        if let Some((o, _)) = &mut k.1 {
            *o = map_handle(*o);
        }
        fbos.insert(k, v);
    }
}

// provenance: wine-port dlls/wined3d/swapchain.c wined3d_swapchain_gl_rotate (LGPL-2.1-or-later)
fn rotate_surfaces_gx(gx: &Gx<'_>, st: &mut State, surfaces: &[u32]) {
    if surfaces.len() < 2 {
        return;
    }
    with(gx, |b| {
        for &s in surfaces {
            let _ = b.texture(gx, st, s);
        }
        if !surfaces.iter().all(|s| b.textures.contains_key(s)) {
            return;
        }
        // Wine: dlls/wined3d/swapchain.c wined3d_swapchain_gl_rotate
        let Some(&first_id) = surfaces.first() else {
            return;
        };
        let Some(first) = b.textures.remove(&first_id) else {
            return;
        };
        for pair in surfaces.windows(2) {
            if let [dst, src] = *pair
                && let Some(next) = b.textures.remove(&src)
            {
                b.textures.insert(dst, next);
            }
        }
        if let Some(&last) = surfaces.last() {
            b.textures.insert(last, first);
        }
        remap_fbo_keys(&mut b.fbos, surfaces);
        b.cache.fbo = None;
    });
}

/// An object was freed: its GL objects go after the commands already queued that use them.
pub fn forget(this: u32) {
    super::cs::post(move || forget_here(this));
}

pub fn set_screen_palette(entries: &[[u8; 4]; 256], screen: &[u32]) {
    let (entries, screen) = (*entries, screen.to_vec());
    super::cs::post(move || set_screen_palette_here(&entries, &screen));
}

pub fn set_palette(entries: &[[u8; 4]; 256]) {
    let entries = *entries;
    super::cs::post(move || set_palette_here(&entries));
}

fn draw_gx(gx: &Gx<'_>, st: &mut State, d: &Draw) {
    with_cache(gx, |b| {
        if !b.caching {
            b.cache = GlState::default();
        }
        b.draw(gx, st, d)
    });
}

/// Whether `apply_pipeline` can skip GL state updates for `(k, depth_scale)`.
/// When polygon offset bias is active, a change in `depth_scale` (e.g. switching between D16 and
/// D24S8 depth buffers with the same `PipelineKey`) must still re-issue `glPolygonOffset`.
pub(super) fn pipeline_cache_hit(
    old: Option<PipelineKey>,
    k: PipelineKey,
    cached_depth_scale: u32,
    depth_scale: f32,
) -> bool {
    old == Some(k) && (k.bias.is_none() || cached_depth_scale == depth_scale.to_bits())
}

/// IDirect3DDevice9::Clear: rects in render target pixels (empty: the whole viewport).
fn clear_gx(gx: &Gx<'_>, st: &mut State, rects: &[[i32; 4]], flags: u32, c: u32, z: f32, s: u32) {
    with(gx, |b| {
        let [x, y, w, h, _, _] = st.viewport;
        let (mut a0, mut a1, mut a2, mut a3) = (
            x as i32,
            y as i32,
            x.saturating_add(w) as i32,
            y.saturating_add(h) as i32,
        );
        if st
            .render_states
            .get(rs::SCISSORTESTENABLE)
            .is_some_and(|&v| v != 0)
        {
            let [s0, s1, s2, s3] = st.scissor;
            (a0, a1, a2, a3) = (a0.max(s0), a1.max(s1), a2.min(s2), a3.min(s3));
        }
        let area = [a0, a1, a2, a3];
        let flags = if st.depth_stencil == 0 {
            flags & 1
        } else {
            flags
        };
        if flags == 0 {
            return;
        }
        // D3DRS_SRGBWRITEENABLE is intentionally not applied to Clear until draws encode sRGB
        // writes as well (clear and draws must encode identically; tracked as a ticket).
        let mut rt_sizes = st
            .render_targets
            .iter()
            .filter(|&&r| r != 0)
            .filter_map(|r| st.objects.get(r).map(|o| (o.width, o.height)));
        let first_rt = rt_sizes.next();
        let same_rts = first_rt.is_some_and(|s0| rt_sizes.all(|s| s == s0));
        let ds_size = st
            .objects
            .get(&st.depth_stencil)
            .map(|o| (o.width, o.height));

        // When all bound targets share one size, bind the draws' framebuffer directly so we avoid
        // unnecessary FBO switches.
        if first_rt.is_some() && same_rts && (st.depth_stencil == 0 || first_rt == ds_size) {
            if b.framebuffer(gx, st, st.render_targets, st.depth_stencil)
                .is_some()
            {
                b.clear_rects(rects, area, flags, c, z, s);
            }
            return;
        }
        if first_rt.is_none() {
            if flags & 6 != 0
                && st.depth_stencil != 0
                && b.framebuffer(gx, st, [0; 4], st.depth_stencil).is_some()
            {
                b.clear_rects(rects, area, flags & 6, c, z, s);
            }
            return;
        }
        // Mismatched sizes (e.g. a 1x1 RT paired with a 4x4 depth buffer in Wine's
        // test_clear_different_size_surfaces, or a larger RT with a smaller DS in
        // test_mipmap_autogen):
        // - Clear the real depth buffer alone so GL's FBO intersection doesn't clip it.
        // - On WebGL (`wasm`), draws with mismatched sizes use `fitted_depth` for the RT's size,
        //   so also clear through `(st.render_targets, st.depth_stencil)` to clear that stand-in!
        if flags & 6 != 0
            && st.depth_stencil != 0
            && b.framebuffer(gx, st, [0; 4], st.depth_stencil).is_some()
        {
            b.clear_rects(rects, area, flags & 6, c, z, s);
        }
        if cfg!(target_family = "wasm") && same_rts {
            if b.framebuffer(gx, st, st.render_targets, st.depth_stencil)
                .is_some()
            {
                b.clear_rects(rects, area, flags, c, z, s);
            }
            return;
        }
        if flags & 1 != 0 {
            for rt in st.render_targets {
                if rt != 0 && b.framebuffer(gx, st, [rt, 0, 0, 0], 0).is_some() {
                    b.clear_rects(rects, area, 1, c, z, s);
                }
            }
        }
        if cfg!(target_family = "wasm")
            && flags & 6 != 0
            && st.depth_stencil != 0
            && b.framebuffer(gx, st, st.render_targets, st.depth_stencil)
                .is_some()
        {
            b.clear_rects(rects, area, flags & 6, c, z, s);
        }
    });
}

/// IDirect3DDevice9::ColorFill of a GL-backed surface. Returns false when the surface lives in
/// guest memory only (the caller fills that).
fn color_fill_gx(
    gx: &Gx<'_>,
    st: &mut State,
    surface: u32,
    rect: Option<[i32; 4]>,
    c: u32,
) -> bool {
    with(gx, |b| {
        let Some((_, (w, h))) = b.framebuffer(gx, st, [surface, 0, 0, 0], 0) else {
            return false;
        };
        let r = rect.unwrap_or([0, 0, w as i32, h as i32]);
        b.clear_rects(&[r], [0, 0, w as i32, h as i32], 1, c, 1.0, 0);
        true
    })
    .unwrap_or(false)
}

// provenance: wine-informed dlls/wined3d/texture.c wined3d_texture_gl_generate_mipmaps
/// An AUTOGENMIPMAP texture's levels below 0, generated from it (glGenerateMipmap: a box
/// filter, as wined3d's GL path).
// Wine: dlls/wined3d/texture.c wined3d_texture_gl_generate_mipmaps (glGenerateMipmap)
fn gen_mips_gx(gx: &Gx<'_>, st: &mut State, tex: u32) {
    with(gx, |b| {
        let Some(t) = b.texture(gx, st, tex) else {
            return;
        };
        if t.levels < 2 || t.gl.convert == format::Convert::Blocks {
            return;
        }
        let (target, name) = (t.target, t.tex);
        let gl = b.gl();
        unsafe {
            gl.active_texture(TEXTURE0 + UPLOAD_UNIT);
            gl.bind_texture(target, Some(name));
            gl.generate_mipmap(target);
        }
    });
}

/// IDirect3DDevice9::StretchRect between GL-backed surfaces.
fn stretch_rect_gx(
    gx: &Gx<'_>,
    st: &mut State,
    src: u32,
    src_rect: Option<[i32; 4]>,
    dst: u32,
    dst_rect: Option<[i32; 4]>,
    filter: u32,
) {
    with(gx, |b| {
        let (sdepth, ddepth) = (
            st.objects.get(&src).is_some_and(|o| o.usage & 2 != 0),
            st.objects.get(&dst).is_some_and(|o| o.usage & 2 != 0),
        );
        let (scol, sdep) = if sdepth {
            ([0; 4], src)
        } else {
            ([src, 0, 0, 0], 0)
        };
        let (dcol, ddep) = if ddepth {
            ([0; 4], dst)
        } else {
            ([dst, 0, 0, 0], 0)
        };
        let Some((sf, (sw, sh))) = b.framebuffer(gx, st, scol, sdep) else {
            return;
        };
        let Some((df, (dw, dh))) = b.framebuffer(gx, st, dcol, ddep) else {
            return;
        };
        let s = src_rect.unwrap_or([0, 0, sw as i32, sh as i32]);
        let d = dst_rect.unwrap_or([0, 0, dw as i32, dh as i32]);
        let gl = b.gl();
        let mask = if sdepth {
            DEPTH_BUFFER_BIT | STENCIL_BUFFER_BIT
        } else {
            COLOR_BUFFER_BIT
        };
        let filter = if filter >= 2 && !sdepth {
            LINEAR as u32
        } else {
            NEAREST as u32
        };
        unsafe {
            gl.disable(SCISSOR_TEST);
            gl.color_mask(true, true, true, true);
            gl.depth_mask(true);
            gl.bind_framebuffer(READ_FRAMEBUFFER, Some(sf));
            gl.bind_framebuffer(DRAW_FRAMEBUFFER, Some(df));
            gl.blit_framebuffer(s[0], s[1], s[2], s[3], d[0], d[1], d[2], d[3], mask, filter);
        }
    });
}

/// Whether the guest copy of `part`, a level of the texture `o` just uploaded as `f`, may be
/// freed (mod.rs drop_copies): a managed, static 2D or cube texture whose level GL holds exactly
/// as Direct3D lays it out, or swizzled (read_rgba reads it back).
fn copy_droppable(o: &Object, part: &Object, f: &GlFormat) -> bool {
    use format::{Convert, fmt};
    const D3DPOOL_MANAGED: u32 = 1;
    const D3DUSAGE_DYNAMIC: u32 = 0x200;
    if super::keep_copies()
        || !matches!(o.kind, Some(Kind::Texture | Kind::CubeTexture))
        || o.pool != D3DPOOL_MANAGED
        || o.usage
            & (D3DUSAGE_DYNAMIC | super::D3DUSAGE_RENDERTARGET | super::D3DUSAGE_DEPTHSTENCIL)
            != 0
        || part.keep
    {
        return false;
    }
    match (part.format, f.convert, f.bytes) {
        (fmt::A8R8G8B8, Convert::Bgra, 4) | (fmt::A8B8G8R8, Convert::Copy, 4) => true,
        // As R8 and RG8 (format::gl_format_compact), not expanded to RGBA.
        (fmt::L8 | fmt::A8, Convert::Copy, 1) | (fmt::A8L8, Convert::Copy, 2) => true,
        _ => false,
    }
}

/// A texture level's texels read through a framebuffer, as RGBA bytes (a level that GL holds
/// as R8 or RG8 reads with its other channels 0 and alpha 255), or None if there's no backend.
fn read_rgba_gx(gx: &Gx<'_>, st: &mut State, surface: u32) -> Option<Vec<u8>> {
    let o = st.objects.get(&surface)?.clone();
    // (A level's size is the program's: one past the address space reads nothing.)
    let n = (o.width as usize)
        .checked_mul(o.height as usize)?
        .checked_mul(4)?;
    let mut px = vec![0u8; n];
    let ok = with(gx, |b| {
        if b.framebuffer(gx, st, [surface, 0, 0, 0], 0).is_none() {
            return false;
        }
        unsafe {
            b.gl().pixel_store_i32(PACK_ALIGNMENT, 1);
            b.gl().read_pixels(
                0,
                0,
                o.width as i32,
                o.height as i32,
                RGBA,
                UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut px)),
            );
        }
        true
    })?;
    ok.then_some(px)
}

// provenance: clean (our own pass: GLES 3 and WebGL2 have no glReadPixels of depth)
/// Read depth surface `surface` (a GL depth texture) as 24-bit values, 0 for Direct3D's depth
/// 0.0 to 0xffffff for 1.0, row by row as `read_back` reads colour. GLES 3 and WebGL2 can't read
/// depth with glReadPixels, so one full-target triangle samples the depth texture (texelFetch,
/// through a NEAREST sampler of its own so the texture's parameters are untouched) into a
/// temporary RGBA8 target, 8 bits of depth a channel, which is read instead. The device's GL
/// state is applied afresh at its next draw (the cache is reset). None when the surface has no
/// GL texture, or isn't a plain 2D one.
fn read_depth_gx(gx: &Gx<'_>, st: &mut State, surface: u32) -> Option<Vec<u32>> {
    const TRIANGLES: u32 = 0x0004;
    const RGBA8: i32 = 0x8058;
    const VS: &str = "#version 300 es\nvoid main() {\n    gl_Position = vec4(float((gl_VertexID & 1) << 2) - 1.0, float((gl_VertexID & 2) << 1) - 1.0, 0.0, 1.0);\n}\n";
    const FS: &str = "#version 300 es\nprecision highp float;\nprecision highp int;\nuniform highp sampler2D d;\nuniform int level;\nout vec4 o;\nvoid main() {\n    float z = clamp(texelFetch(d, ivec2(gl_FragCoord.xy), level).r, 0.0, 1.0);\n    uint v = uint(round(z * 16777215.0));\n    o = vec4(float(v >> 16u), float((v >> 8u) & 255u), float(v & 255u), 255.0) / 255.0;\n}\n";
    // (round, not + 0.5: past 2^23 a float can't hold the .5, and ties-to-even adds 1.)
    let (owner, target, level) = surface_place(st, surface)?;
    if target != TEXTURE_2D {
        return None;
    }
    let (w, h) = {
        let o = st.objects.get(&surface)?;
        (o.width, o.height)
    };
    let n = (w as usize).checked_mul(h as usize)?;
    let mut px = Vec::new();
    px.try_reserve_exact(n.checked_mul(4)?).ok()?;
    px.resize(n.saturating_mul(4), 0u8);
    let ok = with(gx, |b| {
        let tex = b.texture(gx, st, owner)?.tex;
        if b.depth_fit.keys().any(|k| k.0 == owner) {
            crate::faked::faked!(
                "d3d9",
                "WebGL: depth drawn with a smaller render target (a stand-in depth texture, see framebuffer) isn't in the depth read-back"
            );
        }
        if b.depth_read.is_none() {
            b.depth_read = b.compile(VS, FS, &[]);
        }
        let prog = b.depth_read?;
        let main_vao = b.vao;
        let gl = b.gl();
        unsafe {
            let made = (
                gl.create_texture().ok(),
                gl.create_framebuffer().ok(),
                gl.create_sampler().ok(),
                gl.create_vertex_array().ok(),
            );
            let (Some(out), Some(fb), Some(sampler), Some(vao)) = made else {
                // Nothing bound yet: free what was made.
                if let Some(t) = made.0 {
                    gl.delete_texture(t);
                }
                if let Some(f) = made.1 {
                    gl.delete_framebuffer(f);
                }
                if let Some(s) = made.2 {
                    gl.delete_sampler(s);
                }
                if let Some(v) = made.3 {
                    gl.delete_vertex_array(v);
                }
                return None;
            };
            gl.bind_texture(TEXTURE_2D, Some(out));
            gl.tex_storage_2d(TEXTURE_2D, 1, RGBA8 as u32, w as i32, h as i32);
            gl.bind_framebuffer(FRAMEBUFFER, Some(fb));
            gl.framebuffer_texture_2d(FRAMEBUFFER, COLOR_ATTACHMENT0, TEXTURE_2D, Some(out), 0);
            #[cfg(not(target_family = "wasm"))]
            let complete = gl.check_framebuffer_status(FRAMEBUFFER) == 0x8cd5;
            #[cfg(target_family = "wasm")]
            let complete = true;
            if !complete {
                crate::faked::faked!(
                    "d3d9",
                    "depth read-back: its RGBA8 framebuffer is incomplete; the Z-buffer keeps its guest copy"
                );
                gl.bind_framebuffer(FRAMEBUFFER, None);
                gl.delete_framebuffer(fb);
                gl.delete_texture(out);
                gl.delete_sampler(sampler);
                gl.delete_vertex_array(vao);
                b.cache = GlState::default();
                return None;
            }
            gl.sampler_parameter_i32(sampler, TEXTURE_MIN_FILTER, NEAREST);
            gl.sampler_parameter_i32(sampler, TEXTURE_MAG_FILTER, NEAREST);
            gl.bind_vertex_array(Some(vao));
            for cap in [DEPTH_TEST, STENCIL_TEST, BLEND, CULL_FACE, SCISSOR_TEST] {
                gl.disable(cap);
            }
            gl.color_mask(true, true, true, true);
            gl.viewport(0, 0, w as i32, h as i32);
            gl.use_program(Some(prog));
            gl.uniform_1_i32(gl.get_uniform_location(prog, "d").as_ref(), 0);
            gl.uniform_1_i32(
                gl.get_uniform_location(prog, "level").as_ref(),
                level as i32,
            );
            gl.active_texture(TEXTURE0);
            gl.bind_texture(TEXTURE_2D, Some(tex));
            gl.bind_sampler(0, Some(sampler));
            gl.draw_arrays(TRIANGLES, 0, 3);
            gl.pixel_store_i32(PACK_ALIGNMENT, 1);
            gl.read_pixels(
                0,
                0,
                w as i32,
                h as i32,
                RGBA,
                UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut px)),
            );
            gl.bind_sampler(0, None);
            gl.bind_vertex_array(Some(main_vao));
            gl.bind_framebuffer(FRAMEBUFFER, None);
            gl.delete_vertex_array(vao);
            gl.delete_sampler(sampler);
            gl.delete_framebuffer(fb);
            gl.delete_texture(out);
        }
        // Program, framebuffer, VAO, texture and sampler bindings, enables, viewport: all
        // applied again at the next draw.
        b.cache = GlState::default();
        Some(())
    })
    .flatten();
    ok?;
    Some(
        px.chunks(4)
            .map(|c| match c {
                [r, g, b, _] => u32::from(*r) << 16 | u32::from(*g) << 8 | u32::from(*b),
                _ => 0,
            })
            .collect(),
    )
}

// provenance: clean (GLES 3 / WebGL2 take depth texel data through glTexSubImage2D in the
// texture's own format: DEPTH_COMPONENT16 as UNSIGNED_SHORT, DEPTH24_STENCIL8 as
// UNSIGNED_INT_24_8, DEPTH_COMPONENT32F as FLOAT)
/// Write depth surface `surface` (a GL depth texture) from 24-bit values (0 for Direct3D's
/// depth 0.0 to 0xffffff for 1.0) and 8-bit stencil values, row by row as read_depth reads
/// them: the inverse of read_depth, for a Z-buffer the CPU wrote (Lock, Blt, DDBLT_DEPTHFILL).
/// False when the surface has no GL texture, isn't a plain 2D one, or `depth` is short.
fn write_depth_gx(
    gx: &Gx<'_>,
    st: &mut State,
    surface: u32,
    depth: &[u32],
    stencil: Option<&[u8]>,
) -> bool {
    // None: depth only, the GPU's stencil kept (it is never read back into the guest copy).
    let keep_stencil = stencil.is_none();
    let stencil = stencil.unwrap_or(&[]);
    let Some((owner, target, level)) = surface_place(st, surface) else {
        return false;
    };
    if target != TEXTURE_2D {
        return false;
    }
    let Some((w, h)) = st.objects.get(&surface).map(|o| (o.width, o.height)) else {
        return false;
    };
    let Some(n) = (w as usize).checked_mul(h as usize) else {
        return false;
    };
    let Some(depth) = depth.get(..n) else {
        return false;
    };
    with(gx, |b| {
        let t = b.texture(gx, st, owner)?;
        let (tex, gl_fmt) = (t.tex, t.gl);
        if !gl_fmt.depth {
            return None;
        }
        if b.depth_fit.keys().any(|k| k.0 == owner) {
            crate::faked::faked!(
                "d3d9",
                "WebGL: a depth upload goes to the Z-buffer's own texture, not the smaller stand-in a smaller render target draws with (see framebuffer)"
            );
        }
        let st_at = |i: usize| u32::from(stencil.get(i).copied().unwrap_or(0));
        let bytes: Vec<u8> = match gl_fmt.ty {
            format::GL_UNSIGNED_SHORT => depth
                .iter()
                .flat_map(|&v| ((v & 0xff_ffff) >> 8).to_le_bytes().into_iter().take(2))
                .collect(),
            format::GL_UNSIGNED_INT_24_8 if keep_stencil => {
                return draw_depth(gx, b, tex, level, w, h, depth);
            }
            format::GL_UNSIGNED_INT_24_8 => depth
                .iter()
                .enumerate()
                .flat_map(|(i, &v)| ((v & 0xff_ffff) << 8 | st_at(i)).to_le_bytes())
                .collect(),
            format::GL_FLOAT => depth
                .iter()
                .flat_map(|&v| ((v & 0xff_ffff) as f32 / 16_777_215.0).to_le_bytes())
                .collect(),
            _ => return None,
        };
        let gl = b.gl();
        unsafe {
            gl.active_texture(TEXTURE0 + UPLOAD_UNIT);
            gl.bind_texture(TEXTURE_2D, Some(tex));
            gl.pixel_store_i32(UNPACK_ALIGNMENT, 1);
            gl.tex_sub_image_2d(
                TEXTURE_2D,
                level as i32,
                0,
                0,
                w as i32,
                h as i32,
                gl_fmt.format,
                gl_fmt.ty,
                glow::PixelUnpackData::Slice(Some(&bytes)),
            );
        }
        b.cache = GlState::default();
        Some(())
    })
    .flatten()
    .is_some()
}

// provenance: clean (GLES 3 / WebGL2: a fragment shader's gl_FragDepth with the depth test
// ALWAYS and the stencil test off writes depth alone into a DEPTH24_STENCIL8 attachment)
/// write_depth for a depth-stencil texture whose stencil stays the GPU's: the 24-bit values go
/// up in an RGBA8 texture (read_depth's packing) and a full-screen triangle writes them as
/// gl_FragDepth into level `level` of `tex`, stencil and colour untouched.
///
/// The depth written for v is exact. GLES 3.0 section 2.1.6.1 converts a float f to a 24-bit
/// normalized depth as f x (2^24 - 1) rounded to the nearest integer (desktop GL may also
/// truncate). The old v / 16777215.0 came out a ULP or so high (GLSL ES 3.00 section 4.5.1
/// lets a division be off by up to 2.5 ULP), and rounding then stored v + 1 (0xfffffe came
/// back 0xffffff, 0x7fffff 0x800000). f is instead the float nearest the middle of v's
/// interval, (v + 0.5) / 2^24, needing no division: exactly (2v + 1) x 2^-25 below 2^23 and
/// (v + 1) x 2^-24 from there (float32's step). f x (2^24 - 1) is then v + 0.5 - (v + 0.5) /
/// 2^24, or v + 1 - (v + 1) / 2^24, both within [v, v + 0.5), so v under either rule (v =
/// 0xffffff gives 1.0).
fn draw_depth(
    gx: &Gx<'_>,
    b: &mut Backend,
    tex: Texture,
    level: u32,
    w: u32,
    h: u32,
    depth: &[u32],
) -> Option<()> {
    const TRIANGLES: u32 = 0x0004;
    const RGBA8: u32 = 0x8058;
    const ALWAYS: u32 = 0x0207;
    const VS: &str = "#version 300 es\nvoid main() {\n    gl_Position = vec4(float((gl_VertexID & 1) << 2) - 1.0, float((gl_VertexID & 2) << 1) - 1.0, 0.0, 1.0);\n}\n";
    const FS: &str = "#version 300 es\nprecision highp float;\nprecision highp int;\nuniform highp sampler2D d;\nvoid main() {\n    uvec4 c = uvec4(round(texelFetch(d, ivec2(gl_FragCoord.xy), 0) * 255.0));\n    uint v = (c.r << 16u) | (c.g << 8u) | c.b;\n    gl_FragDepth = v >= 0x800000u ? float(v + 1u) * 5.9604644775390625e-8 : float(2u * v + 1u) * 2.98023223876953125e-8;\n}\n";
    let _ = gx;
    let px: Vec<u8> = depth
        .iter()
        .flat_map(|&v| [(v >> 16) as u8, (v >> 8) as u8, v as u8, 255])
        .collect();
    if b.depth_write.is_none() {
        b.depth_write = b.compile(VS, FS, &[]);
    }
    let prog = b.depth_write?;
    let main_vao = b.vao;
    let gl = b.gl();
    let ok = unsafe {
        let made = (
            gl.create_texture().ok(),
            gl.create_framebuffer().ok(),
            gl.create_sampler().ok(),
            gl.create_vertex_array().ok(),
        );
        let (Some(src), Some(fb), Some(sampler), Some(vao)) = made else {
            if let Some(t) = made.0 {
                gl.delete_texture(t);
            }
            if let Some(f) = made.1 {
                gl.delete_framebuffer(f);
            }
            if let Some(s) = made.2 {
                gl.delete_sampler(s);
            }
            if let Some(v) = made.3 {
                gl.delete_vertex_array(v);
            }
            return None;
        };
        gl.active_texture(TEXTURE0);
        gl.bind_texture(TEXTURE_2D, Some(src));
        gl.tex_storage_2d(TEXTURE_2D, 1, RGBA8, w as i32, h as i32);
        gl.pixel_store_i32(UNPACK_ALIGNMENT, 1);
        gl.tex_sub_image_2d(
            TEXTURE_2D,
            0,
            0,
            0,
            w as i32,
            h as i32,
            RGBA,
            UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(Some(&px)),
        );
        gl.bind_framebuffer(FRAMEBUFFER, Some(fb));
        gl.framebuffer_texture_2d(
            FRAMEBUFFER,
            DEPTH_STENCIL_ATTACHMENT,
            TEXTURE_2D,
            Some(tex),
            level as i32,
        );
        gl.draw_buffers(&[glow::NONE]);
        #[cfg(not(target_family = "wasm"))]
        let complete = gl.check_framebuffer_status(FRAMEBUFFER) == 0x8cd5;
        #[cfg(target_family = "wasm")]
        let complete = true;
        if complete {
            gl.sampler_parameter_i32(sampler, TEXTURE_MIN_FILTER, NEAREST);
            gl.sampler_parameter_i32(sampler, TEXTURE_MAG_FILTER, NEAREST);
            gl.bind_vertex_array(Some(vao));
            for cap in [STENCIL_TEST, BLEND, CULL_FACE, SCISSOR_TEST] {
                gl.disable(cap);
            }
            gl.enable(DEPTH_TEST);
            // gl_FragDepth is window depth as is, but a guest viewport's MinZ/MaxZ stays out
            // of the way all the same (apply_view sets it again at the next draw).
            gl.depth_range_f32(0.0, 1.0);
            gl.depth_func(ALWAYS);
            gl.depth_mask(true);
            gl.color_mask(false, false, false, false);
            gl.viewport(0, 0, w as i32, h as i32);
            gl.use_program(Some(prog));
            gl.uniform_1_i32(gl.get_uniform_location(prog, "d").as_ref(), 0);
            gl.bind_sampler(0, Some(sampler));
            gl.draw_arrays(TRIANGLES, 0, 3);
            gl.bind_sampler(0, None);
            gl.color_mask(true, true, true, true);
        } else {
            crate::faked::faked!(
                "d3d9",
                "depth upload: the depth-only framebuffer is incomplete; the Z-buffer keeps the GPU's depth"
            );
        }
        gl.bind_vertex_array(Some(main_vao));
        gl.bind_framebuffer(FRAMEBUFFER, None);
        gl.delete_vertex_array(vao);
        gl.delete_sampler(sampler);
        gl.delete_framebuffer(fb);
        gl.delete_texture(src);
        complete
    };
    // Program, framebuffer, VAO, texture and sampler bindings, enables, depth state, masks,
    // viewport: all applied again at the next draw.
    b.cache = GlState::default();
    ok.then_some(())
}

/// Read a GL-backed surface back into its guest memory (LockRect of a render target,
/// GetRenderTargetData), converting to its Direct3D layout (8-bit BGRA formats only).
fn read_back_here(ctx: &mut Context, st: &mut State, surface: u32, into: u32) {
    let Some(o) = st.objects.get(&surface).cloned() else {
        return;
    };
    let Some(dst) = st.objects.get(&into).cloned() else {
        return;
    };
    if dst.data == 0 {
        return;
    }
    // provenance: clean (D3D9 format layouts; GLES 3.0 §4.3.2 glReadPixels format/type pairs)
    // Float targets (R16F..A32B32G32R32F) and 10-bit ones are read at their own precision:
    // GL reads a float buffer as RGBA/FLOAT (half floats are converted here) and an RGB10_A2 one
    // as RGBA/UNSIGNED_INT_2_10_10_10_REV, the pairs GLES 3 always allows for them. Wine's
    // visual.c reads A32B32G32R32F targets back this way (get_rt_readback, test_fog_interpolation).
    let src_ty = format::gl_format(o.format).map(|f| f.ty);
    if matches!(src_ty, Some(format::GL_FLOAT | format::GL_HALF_FLOAT)) {
        read_back_float(ctx, st, surface, &o, &dst);
        return;
    }
    if src_ty == Some(format::GL_UNSIGNED_INT_2_10_10_10_REV) {
        read_back_rgb10a2(ctx, st, surface, &o, &dst);
        return;
    }
    let Some(n) = (o.width as usize)
        .checked_mul(o.height as usize)
        .and_then(|n| n.checked_mul(4))
    else {
        log::warn!(
            "d3d9: read-back of {surface:#x} skipped: {}x{} is past the address space",
            o.width,
            o.height
        );
        return;
    };
    let mut px = vec![0u8; n];
    let ok = with(&Gx::of(ctx), |b| {
        if b.framebuffer(&Gx::of(ctx), st, [surface, 0, 0, 0], 0)
            .is_none()
        {
            return false;
        }
        unsafe {
            b.gl().pixel_store_i32(PACK_ALIGNMENT, 1);
            b.gl().read_pixels(
                0,
                0,
                o.width as i32,
                o.height as i32,
                RGBA,
                UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut px)),
            );
        }
        true
    })
    .unwrap_or(false);
    if !ok {
        return;
    }
    let (pitch, _) = super::image_size(dst.format, dst.width, dst.height);
    let bpp = super::format_block(dst.format).1;
    // provenance: clean (from Wine-run output: wine_probe_d3dim.txt's render lines)
    // 16-bit render targets (DirectDraw's 16-bit display modes, d3d6) are packed back, each
    // channel rounded to its width as GL rounds a color stored into a 16-bit format (Wine's
    // render targets are those formats: a D3DCOLOR 0x3f green clears an RGB565 target to 16,
    // not 63 >> 2; wine_probe_d3dim.txt's render lines).
    use format::fmt;
    fn q(v: u8, max: u16) -> u16 {
        u32::from(v)
            .wrapping_mul(u32::from(max))
            .wrapping_add(127)
            .checked_div(255)
            .unwrap_or(0) as u16
    }
    let pack16: Option<fn([u8; 4]) -> u16> = match dst.format {
        fmt::R5G6B5 => Some(|[r, g, b, _]| q(r, 31) << 11 | q(g, 63) << 5 | q(b, 31)),
        fmt::X1R5G5B5 | fmt::A1R5G5B5 => {
            Some(|[r, g, b, a]| q(a, 1) << 15 | q(r, 31) << 10 | q(g, 31) << 5 | q(b, 31))
        }
        fmt::A4R4G4B4 | fmt::X4R4G4B4 => {
            Some(|[r, g, b, a]| q(a, 15) << 12 | q(r, 15) << 8 | q(g, 15) << 4 | q(b, 15))
        }
        _ => None,
    };
    if let Some(pack) = pack16 {
        for y in 0..o.height.min(dst.height) {
            for x in 0..o.width.min(dst.width) {
                let Some(s) = texel4(&px, o.width, x, y) else {
                    return;
                };
                ctx.memory
                    .write::<u16>(dst_at(dst.data, pitch, x, y, 2), pack(s));
            }
        }
        return;
    }
    if bpp != 4 {
        crate::faked::faked!(
            "d3d9",
            "GetRenderTargetData/LockRect of a render target: an 8-bit target read into a format other than a 16/32-bit RGB one leaves the destination unwritten"
        );
        return;
    }
    // A8B8G8R8/X8B8G8R8 keep R in the low byte (as GL reads it); the others are BGRA.
    let rgba_order = matches!(dst.format, fmt::A8B8G8R8 | fmt::X8B8G8R8);
    for y in 0..o.height.min(dst.height) {
        for x in 0..o.width.min(dst.width) {
            let Some([r, g, b, a]) = texel4(&px, o.width, x, y) else {
                return;
            };
            let p = if rgba_order {
                [r, g, b, a]
            } else {
                [b, g, r, a]
            };
            ctx.memory
                .write::<[u8; 4]>(dst_at(dst.data, pitch, x, y, 4), p);
        }
    }
}

/// The 4 bytes at pixel (`x`, `y`) of a read-back `px` of rows `w` pixels wide (None past it).
fn texel4(px: &[u8], w: u32, x: u32, y: u32) -> Option<[u8; 4]> {
    let i = (y as usize)
        .checked_mul(w as usize)?
        .checked_add(x as usize)?
        .checked_mul(4)?;
    px.get(i..i.checked_add(4)?)?.try_into().ok()
}

/// The guest address of pixel (`x`, `y`) of a surface at `base` with `pitch`, `bytes` a pixel.
fn dst_at(base: u32, pitch: u32, x: u32, y: u32, bytes: u32) -> u32 {
    base.wrapping_add(y.wrapping_mul(pitch))
        .wrapping_add(x.wrapping_mul(bytes))
}

/// Read `surface`'s framebuffer (`o`'s size) as RGBA/`ty`, `elem` bytes a channel.
fn read_pixels(
    gx: &Gx<'_>,
    st: &mut State,
    surface: u32,
    o: &Object,
    ty: u32,
    elem: usize,
) -> Option<Vec<u8>> {
    let len = (o.width as usize)
        .checked_mul(o.height as usize)?
        .checked_mul(4)?
        .checked_mul(elem)?;
    let mut px = vec![0u8; len];
    let ok = with(gx, |b| {
        if b.framebuffer(gx, st, [surface, 0, 0, 0], 0).is_none() {
            return false;
        }
        unsafe {
            b.gl().pixel_store_i32(PACK_ALIGNMENT, 1);
            b.gl().read_pixels(
                0,
                0,
                o.width as i32,
                o.height as i32,
                RGBA,
                ty,
                glow::PixelPackData::Slice(Some(&mut px)),
            );
        }
        true
    })
    .unwrap_or(false);
    ok.then_some(px)
}

/// f32 to IEEE half, rounded to nearest even (as a GPU stores a half-float target).
// provenance: clean (IEEE 754 binary16)
pub(crate) fn f32_to_f16(v: f32) -> u16 {
    let x = v.to_bits();
    let sign = ((x >> 16) & 0x8000) as u16;
    let exp = ((x >> 23) & 0xff) as i32;
    let man = x & 0x7f_ffff;
    if exp == 0xff {
        let nan = if man != 0 {
            0x200 | (man >> 13) as u16
        } else {
            0
        };
        return sign | 0x7c00 | nan;
    }
    let e = exp.wrapping_sub(112);
    if e >= 0x1f {
        return sign | 0x7c00;
    }
    let (r, rem, half) = if e <= 0 {
        if e < -10 {
            return sign;
        }
        let m = man | 0x80_0000;
        // e is -10..=0 here: shift is 14..=24.
        let shift = 14i32.wrapping_sub(e) as u32;
        let low = 1u32.wrapping_shl(shift).wrapping_sub(1);
        (
            m >> shift,
            m & low,
            1u32.wrapping_shl(shift.wrapping_sub(1)),
        )
    } else {
        (((e as u32) << 10) | (man >> 13), man & 0x1fff, 0x1000)
    };
    // A carry out of the mantissa steps the exponent (to infinity at the top), as it should.
    let r = if rem > half || (rem == half && r & 1 != 0) {
        r.wrapping_add(1)
    } else {
        r
    };
    sign | r as u16
}

/// One pixel of an RGBA float read-back in a D3D float format's layout, little-endian, and its
/// size in bytes; None for a format that isn't one of them. D3D's float formats are R first
/// (D3DFORMAT, MS docs: R16F/R32F hold R, G16R16F/G32R32F R then G, A16B16G16R16F/A32B32G32R32F
/// R, G, B, A, each a 16-bit or 32-bit IEEE float); the channels a format lacks are dropped.
// provenance: clean (MS docs D3DFORMAT, IEEE 754)
pub(crate) fn float_texel(dst_format: u32, rgba: [f32; 4]) -> Option<([u8; 16], usize)> {
    use format::fmt;
    let (channels, half): (usize, bool) = match dst_format {
        fmt::R16F => (1, true),
        fmt::G16R16F => (2, true),
        fmt::A16B16G16R16F => (4, true),
        fmt::R32F => (1, false),
        fmt::G32R32F => (2, false),
        fmt::A32B32G32R32F => (4, false),
        _ => return None,
    };
    let mut out = [0u8; 16];
    let mut bytes = rgba.into_iter().take(channels).flat_map(|v| {
        let b = if half {
            let [h0, h1] = f32_to_f16(v).to_le_bytes();
            [h0, h1, 0, 0]
        } else {
            v.to_bits().to_le_bytes()
        };
        b.into_iter().take(if half { 2 } else { 4 })
    });
    let mut n = 0usize;
    for (o, b) in out.iter_mut().zip(&mut bytes) {
        *o = b;
        n = n.wrapping_add(1);
    }
    Some((out, n))
}

/// A 10-bit read-back texel (GL's RGBA/UNSIGNED_INT_2_10_10_10_REV and WebGPU's rgb10a2unorm
/// both put R in bits 0-9, G 10-19, B 20-29, A 30-31: D3DFMT_A2B10G10R10's layout) as `dst_format`'s
/// 32 bits: itself for A2B10G10R10, R and B swapped for A2R10G10B10 (B in bits 0-9, MS docs
/// D3DFORMAT); None for any other format.
// provenance: clean (MS docs D3DFORMAT; GL ES 3.0 and WebGPU packed-format layouts)
pub(crate) fn rgb10a2_texel(dst_format: u32, v: u32) -> Option<u32> {
    use format::fmt;
    match dst_format {
        fmt::A2B10G10R10 => Some(v),
        fmt::A2R10G10B10 => Some((v & 0xc00f_fc00) | (v & 0x3ff) << 20 | (v >> 20) & 0x3ff),
        _ => None,
    }
}

/// read_back of a float target: RGBA/FLOAT, written in `dst`'s layout (float_texel).
// Wine: dlls/wined3d/texture.c wined3d_texture_download_data (a float target read in its own format)
fn read_back_float(ctx: &mut Context, st: &mut State, surface: u32, o: &Object, dst: &Object) {
    if float_texel(dst.format, [0.0; 4]).is_none() {
        crate::faked::faked!(
            "d3d9",
            "GetRenderTargetData/LockRect of a float render target into a non-float format: destination unwritten"
        );
        return;
    }
    let Some(px) = read_pixels(&Gx::of(ctx), st, surface, o, format::GL_FLOAT, 4) else {
        return;
    };
    let (pitch, _) = super::image_size(dst.format, dst.width, dst.height);
    for y in 0..o.height.min(dst.height) {
        for x in 0..o.width.min(dst.width) {
            // Pixel (x, y) is 16 bytes (RGBA floats): 4 texel4s of a row 4 times as wide.
            let mut rgba = [0f32; 4];
            for (c, v) in (0u32..).zip(rgba.iter_mut()) {
                let Some(b) = texel4(
                    &px,
                    o.width.wrapping_mul(4),
                    x.wrapping_mul(4).wrapping_add(c),
                    y,
                ) else {
                    return;
                };
                *v = f32::from_le_bytes(b);
            }
            let Some((bytes, n)) = float_texel(dst.format, rgba) else {
                return;
            };
            let to = dst_at(dst.data, pitch, x, y, n as u32);
            for (i, b) in (0u32..).zip(bytes.iter().take(n)) {
                ctx.memory.write::<u8>(to.wrapping_add(i), *b);
            }
        }
    }
}

/// read_back of an RGB10_A2 target, in `dst`'s layout (rgb10a2_texel).
// Wine: dlls/wined3d/texture.c wined3d_texture_download_data
fn read_back_rgb10a2(ctx: &mut Context, st: &mut State, surface: u32, o: &Object, dst: &Object) {
    if rgb10a2_texel(dst.format, 0).is_none() {
        crate::faked::faked!(
            "d3d9",
            "GetRenderTargetData/LockRect of a 10-bit render target into another format: destination unwritten"
        );
        return;
    }
    let Some(px) = read_pixels(
        &Gx::of(ctx),
        st,
        surface,
        o,
        format::GL_UNSIGNED_INT_2_10_10_10_REV,
        1,
    ) else {
        return;
    };
    let (pitch, _) = super::image_size(dst.format, dst.width, dst.height);
    for y in 0..o.height.min(dst.height) {
        for x in 0..o.width.min(dst.width) {
            let Some(b) = texel4(&px, o.width, x, y) else {
                return;
            };
            let Some(v) = rgb10a2_texel(dst.format, u32::from_le_bytes(b)) else {
                return;
            };
            ctx.memory.write::<u32>(dst_at(dst.data, pitch, x, y, 4), v);
        }
    }
}

/// Present a back buffer: copy it, flipped to GL's orientation, into the frame the window
/// shows, and show it (natively the frame before, read back without waiting).
/// A frame read back for the window (native), shown with `show` once the device state is
/// unlocked: showing it may hand the turn to another guest thread (gil.rs).
pub enum Frame {
    /// Nothing to show (the first frame natively).
    None,
    /// A frame shown in the browser's canvas (WebGL or WebGPU): nothing comes back, but it
    /// counts as shown (user32 present_shown: the script's frame steps, the idle detector).
    Shown,
    /// A frame presented but not read back: nothing wanted its pixels (headless; user32
    /// frame_pixels_wanted). It still counts as shown.
    Unread,
    /// RGBA rows, bottom row first, and the size.
    Pixels(Vec<u8>, u32, u32),
}

/// `wanted`: user32 frame_pixels_wanted; `win`: user32 host_window_size (both taken game side).
fn present_here(
    gx: &Gx<'_>,
    st: &mut State,
    backbuffer: u32,
    wanted: bool,
    win: Option<(u32, u32)>,
) -> Frame {
    #[cfg(target_family = "wasm")]
    let _ = wanted;
    let frame = with(gx, |b| {
        b.count_frame();
        // A program that changed resolution (Reset, then MoveWindow to the new size): frames
        // are drawn at the window's new size, as the OpenGL path does (opengl32 front.rs
        // follow_window_size). Halo at 1280x1024 natively showed its 640x480 frame in a corner.
        if let Some((ww, wh)) = win {
            b.r.resize(ww, wh);
        }
        let (fb, (w, h)) = b.framebuffer(gx, st, [backbuffer, 0, 0, 0], 0)?;
        let frame_fbo = b.r.frame_fbo();
        let (fw_, fh) = (
            b.r.width.saturating_mul(b.r.scale()),
            b.r.height.saturating_mul(b.r.scale()),
        );
        let gl = b.gl();
        unsafe {
            gl.disable(SCISSOR_TEST);
            gl.color_mask(true, true, true, true);
            gl.bind_framebuffer(READ_FRAMEBUFFER, Some(fb));
            gl.bind_framebuffer(DRAW_FRAMEBUFFER, Some(frame_fbo));
            gl.blit_framebuffer(
                0,
                0,
                w as i32,
                h as i32,
                0,
                fh as i32,
                fw_ as i32,
                0,
                COLOR_BUFFER_BIT,
                LINEAR as u32,
            );
            gl.bind_framebuffer(FRAMEBUFFER, Some(frame_fbo));
        }
        // In the browser the page's canvas shows the frame (with no back buffer to show,
        // `framebuffer` above returned None: nothing shown, nothing counted).
        if crate::user32::shown_by_page() {
            #[cfg(target_family = "wasm")]
            b.r.present();
            Some(Frame::Shown)
        } else {
            // Never in the browser: there every frame is the page's.
            #[cfg(target_family = "wasm")]
            {
                None
            }
            #[cfg(not(target_family = "wasm"))]
            {
                use crate::opengl32::render::Late;
                let mut frame = std::mem::take(&mut b.frame);
                Some(match b.r.read_frame_late(&mut frame, wanted) {
                    Late::Read(w, h) => Frame::Pixels(frame, w, h),
                    late => {
                        b.frame = frame;
                        match late {
                            Late::Unread(..) => Frame::Unread,
                            _ => Frame::None,
                        }
                    }
                })
            }
        }
    })
    .flatten();
    frame.unwrap_or(Frame::None)
}

/// Show a frame `present` returned (no lock may be held).
pub fn show(ctx: &mut Context, frame: Frame) {
    match frame {
        Frame::None => {}
        Frame::Shown => crate::user32::present_shown(),
        Frame::Unread => crate::user32::present_unread(ctx),
        Frame::Pixels(frame, w, h) => {
            crate::user32::present_rgba_bottom_up(ctx, &frame, w, h);
            let mut g = BACKEND.lock().unwrap();
            if let Some(b) = g.as_mut() {
                b.frame = frame;
            }
        }
    }
}

// provenance: wine-informed dlls/wined3d/swapchain.c wined3d_swapchain_set_palette (LGPL-2.1-or-later)
/// The screen's palette changed, or which objects are the screen (issue 503: P8 primaries and
/// back buffers convert through it, textures through `set_palette`'s).
fn set_screen_palette_here(entries: &[[u8; 4]; 256], screen: &[u32]) {
    let mut g = BACKEND
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(b) = g.as_mut() {
        b.screen_palette = *entries;
        b.screen = screen.to_vec();
    }
}

/// The device's current texture palette changed (P8 textures).
fn set_palette_here(entries: &[[u8; 4]; 256]) {
    let mut g = BACKEND
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(b) = g.as_mut() {
        b.palette = *entries;
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
#[path = "tests_backend_poison.rs"]
mod tests_backend_poison;

#[cfg(test)]
mod tests {
    use super::*;

    /// IEEE binary16 encodings (round to nearest even), as a half-float target stores them.
    #[test]
    fn f32_to_f16_rounds_to_nearest_even() {
        for (v, h) in [
            (0.0f32, 0x0000u16),
            (-0.0, 0x8000),
            (1.0, 0x3c00),
            (0.5, 0x3800),
            (-2.0, 0xc000),
            (65504.0, 0x7bff),
            (65520.0, 0x7c00),
            (f32::INFINITY, 0x7c00),
            (6.1035156e-5, 0x0400),
            (5.9604645e-8, 0x0001),
            (2.9802322e-8, 0x0000),
            (1.0e-8, 0x0000),
            (1.0 + 1.0 / 2048.0, 0x3c00),
            (1.0 + 3.0 / 2048.0, 0x3c02),
            (0.678431, 0x396d),
        ] {
            assert_eq!(f32_to_f16(v), h, "{v}");
        }
        assert_eq!(f32_to_f16(f32::NAN) & 0x7e00, 0x7e00);
    }

    /// Float targets read back in D3D's float layouts (MS docs D3DFORMAT: the channel named last
    /// is the low one; R16F/R32F hold R, G16R16F R then G, A16B16G16R16F/A32B32G32R32F R, G,
    /// B, A), each channel an IEEE half (1.0 is 0x3c00, -2.0 0xc000, 0.5 0x3800, 0.25 0x3400)
    /// or float (1.0 is 0x3f800000), little-endian.
    #[test]
    fn float_read_back_layouts() {
        use format::fmt;
        let t = |f, rgba| float_texel(f, rgba).map(|(b, n)| b[..n].to_vec());
        let px = [1.0, -2.0, 0.5, 0.25];
        assert_eq!(t(fmt::R16F, px), Some(vec![0x00, 0x3c]));
        assert_eq!(t(fmt::G16R16F, px), Some(vec![0x00, 0x3c, 0x00, 0xc0]));
        assert_eq!(
            t(fmt::A16B16G16R16F, px),
            Some(vec![0x00, 0x3c, 0x00, 0xc0, 0x00, 0x38, 0x00, 0x34])
        );
        assert_eq!(t(fmt::R32F, px), Some(vec![0x00, 0x00, 0x80, 0x3f]));
        assert_eq!(
            t(fmt::G32R32F, px),
            Some(vec![0x00, 0x00, 0x80, 0x3f, 0x00, 0x00, 0x00, 0xc0])
        );
        assert_eq!(
            t(fmt::A32B32G32R32F, px),
            Some(vec![
                0x00, 0x00, 0x80, 0x3f, 0x00, 0x00, 0x00, 0xc0, 0x00, 0x00, 0x00, 0x3f, 0x00, 0x00,
                0x80, 0x3e
            ])
        );
        assert_eq!(t(fmt::A8R8G8B8, px), None);
    }

    /// 10-bit read-backs (R in bits 0-9 as read): A2B10G10R10 keeps R low; A2R10G10B10 (MS docs
    /// D3DFORMAT: B in bits 0-9, G 10-19, R 20-29, A 30-31) has R and B swapped. R 0x3ff, G
    /// 0x155, B 1, A 3.
    #[test]
    fn rgb10a2_read_back_layouts() {
        use format::fmt;
        let v = 3 << 30 | 1 << 20 | 0x155 << 10 | 0x3ff;
        assert_eq!(rgb10a2_texel(fmt::A2B10G10R10, v), Some(v));
        assert_eq!(
            rgb10a2_texel(fmt::A2R10G10B10, v),
            Some(3 << 30 | 0x3ff << 20 | 0x155 << 10 | 1)
        );
        assert_eq!(rgb10a2_texel(fmt::A8R8G8B8, v), None);
    }

    #[test]
    fn fvf_layouts() {
        // XYZRHW | DIFFUSE | TEX1 (0x144): 16 + 4 + 8.
        let (e, stride) = fvf_elements(0x144);
        assert_eq!(stride, 28);
        assert_eq!(e.len(), 3);
        assert_eq!((e[0].usage, e[0].ty), (usage::POSITIONT, 3));
        assert_eq!((e[1].usage, e[1].offset, e[1].ty), (usage::COLOR, 16, 4));
        assert_eq!((e[2].usage, e[2].offset), (usage::TEXCOORD, 20));
        // 0x344: two texture coordinate sets, stride 44 (the game's other quad).
        assert_eq!(fvf_elements(0x344).1, 0x2c);
        // XYZ | NORMAL | TEX1 with a 3D coordinate set.
        let (e, stride) = fvf_elements(0x112 | 1 << 16);
        assert_eq!(stride, 12 + 12 + 12);
        assert_eq!(e[2].ty, 2);
    }

    /// D3DFOGMODE (NONE 0, EXP 1, EXP2 2, LINEAR 3) picks the matching formula, as in Wine's
    /// wined3d_ffp_get_fs_settings / wined3d_ffp_get_vs_settings: table fog on the pixel side,
    /// vertex fog (FOGVERTEXMODE) on the vertex side; pretransformed vertices take the specular
    /// alpha.
    #[test]
    fn fog_modes_pick_their_formula() {
        let mut st = State::default();
        super::super::reset_states(&mut st, false, 640, 480);
        st.render_states[rs::FOGENABLE] = 1;
        for (mode, formula, text) in [
            (3, 1, "(u_fogparam.y - d3d_fog) * u_fogparam.w"),
            (1, 2, "exp(-u_fogparam.z * d3d_fog)"),
            (2, 3, "exp(-(u_fogparam.z * d3d_fog)"),
        ] {
            st.render_states[rs::FOGTABLEMODE] = mode;
            let f = Backend::frag_common(&st, false);
            assert_eq!(f.fog, formula, "table mode {mode}");
            let mut out = String::new();
            glsl::frag_epilogue(&mut out, f, "c");
            assert!(out.contains(text), "table mode {mode}: {out}");
        }
        // Vertex fog on untransformed vertices: the same numbering, on the vertex side.
        st.render_states[rs::FOGTABLEMODE] = 0;
        let xyz = [Element {
            stream: 0,
            offset: 0,
            ty: 2,
            usage: usage::POSITION,
            index: 0,
        }];
        for (mode, formula) in [(3, 1), (1, 2), (2, 3)] {
            st.render_states[rs::FOGVERTEXMODE] = mode;
            assert_eq!(
                Backend::ffp_vs_key(&st, &xyz).fog,
                formula,
                "vertex mode {mode}"
            );
        }
        // Pretransformed: the specular alpha, whatever FOGVERTEXMODE says.
        let rhw = [Element {
            stream: 0,
            offset: 0,
            ty: 3,
            usage: usage::POSITIONT,
            index: 0,
        }];
        assert_eq!(Backend::ffp_vs_key(&st, &rhw).fog, 4);
        // Not a D3DFOGMODE: no formula.
        assert_eq!(fog_formula(4), 0);
        assert_eq!(fog_formula(0), 0);
    }

    #[test]
    fn normal_matrix_of_scale() {
        let mut m = super::super::IDENTITY;
        m[0] = 2.0;
        let n = normal_matrix(&m, false);
        assert!((n[0] - 0.5).abs() < 1e-6 && (n[4] - 1.0).abs() < 1e-6);
    }
}

/// THESEUS_D3D9_RTDUMP: the directory render target dumps go to.
fn rtdump_dir() -> Option<&'static str> {
    static DIR: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| host::env_var("THESEUS_D3D9_RTDUMP"))
        .as_deref()
}

/// THESEUS_D3D9_RTDUMP=<dir> with THESEUS_D3D9_TRACE: during the traced frames (all of a
/// <from>-<to> range: keep it short, a frame writes a file per target), write each
/// surface drawn to as <dir>/<n>-<label>x<ops>-<surface>.ppm (RGB; row 0 is the top row, as in
/// Direct3D) when the operations move on to another surface, so each run of operations on one
/// target gives one file (`ops` of them, the last being `label`). THESEUS_D3D9_RTDUMP_ALL=1
/// writes one file per operation instead. Float targets are read as floats and scaled by their
/// largest value (shadow maps hold depths above 1).
fn dump_surface_gx(gx: &Gx<'_>, st: &mut State, surface: u32, label: &str) {
    static ALL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static PENDING: Mutex<Option<(u32, String, u32)>> = Mutex::new(None);
    let Some(dir) = rtdump_dir() else {
        return;
    };
    let all = *ALL.get_or_init(|| host::env_var("THESEUS_D3D9_RTDUMP_ALL").is_some());
    let tracing = super::tracing();
    let mut pending = PENDING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if all {
        if tracing {
            write_surface(gx, st, dir, surface, label, 1);
        }
        return;
    }
    let same = tracing && pending.as_ref().is_some_and(|p| p.0 == surface);
    if !same && let Some((s, l, ops)) = pending.take() {
        write_surface(gx, st, dir, s, &l, ops);
    }
    if !tracing || surface == 0 {
        return;
    }
    match pending.as_mut() {
        Some(p) => {
            p.1 = label.to_string();
            p.2 = p.2.saturating_add(1);
        }
        None => *pending = Some((surface, label.to_string(), 1)),
    }
}

fn write_surface(gx: &Gx<'_>, st: &mut State, dir: &str, surface: u32, label: &str, ops: u32) {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    if surface == 0 || st.objects.get(&surface).is_some_and(|o| o.usage & 2 != 0) {
        return;
    }
    let px = with(gx, |b| {
        let (owner, _, _) = surface_place(st, surface)?;
        let float = matches!(
            b.texture(gx, st, owner)?.gl.ty,
            format::GL_HALF_FLOAT | 0x1406 // GL_FLOAT
        );
        let (_, (w, h)) = b.framebuffer(gx, st, [surface, 0, 0, 0], 0)?;
        let n = (w * h) as usize;
        let mut px = vec![0u8; n * 4];
        unsafe {
            b.gl().pixel_store_i32(PACK_ALIGNMENT, 1);
            if float {
                let mut f = vec![0f32; n * 4];
                b.gl().read_pixels(
                    0,
                    0,
                    w as i32,
                    h as i32,
                    RGBA,
                    0x1406,
                    glow::PixelPackData::Slice(Some(bytemuck_f32(&mut f))),
                );
                let max = f
                    .iter()
                    .fold(1f32, |m, &v| if v.is_finite() { m.max(v) } else { m });
                for (o, v) in px.iter_mut().zip(&f) {
                    *o = (v / max * 255.0).clamp(0.0, 255.0) as u8;
                }
            } else {
                b.gl().read_pixels(
                    0,
                    0,
                    w as i32,
                    h as i32,
                    RGBA,
                    UNSIGNED_BYTE,
                    glow::PixelPackData::Slice(Some(&mut px)),
                );
            }
        }
        Some((px, w, h))
    })
    .flatten();
    let Some((px, w, h)) = px else { return };
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut ppm = format!("P6 {w} {h} 255\n").into_bytes();
    for p in px.chunks_exact(4) {
        ppm.extend_from_slice(&p[..3]);
    }
    let _ = std::fs::write(format!("{dir}/{n:04}-{label}x{ops}-{surface:x}.ppm"), ppm);
}

fn bytemuck_f32(f: &mut [f32]) -> &mut [u8] {
    // SAFETY: f32 has no invalid bit patterns and u8 has alignment 1.
    unsafe { std::slice::from_raw_parts_mut(f.as_mut_ptr().cast::<u8>(), f.len() * 4) }
}

#[cfg(test)]
pub(super) fn test_enable_stats() {
    if let Some(b) = backend_lock().as_mut()
        && b.stats.is_none()
    {
        b.stats = Some(Stats {
            since: host::host().time_ns(),
            ..Default::default()
        });
    }
}

#[cfg(test)]
pub(super) fn test_has_gl() -> bool {
    backend_lock().is_some()
}

#[cfg(test)]
pub(super) fn test_tex_uploads(owner: u32) -> u32 {
    backend_lock()
        .as_ref()
        .and_then(|b| b.stats.as_ref())
        .and_then(|s| s.by_tex.get(&owner))
        .map_or(0, |e| e.0)
}
