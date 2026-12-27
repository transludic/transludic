//! An OpenGL compatibility front end on the WebGPU layer (crate::webgpu): GL 1.x state with the
//! extensions 2000s GL engines use (multitexture, texture_env_combine/dot3, cube maps, S3TC,
//! vertex buffer objects, two-sided stencil, ARB vertex and fragment programs), drawn through
//! the same neutral layer and page player as the Direct3D 9 front end (d3d9/wgpu), natively
//! through webgpu/native.rs. Written for id Tech 4 (Prey); nothing in it is specific to one game.
//!
//! The pieces:
//! - state.rs: the GL state machine's data (matrices, enables, units, arrays...).
//! - arb.rs: ARB program assembly into the d3d9 shader IR, emitted by d3d9/wgsl.rs in GL mode.
//! - ffp.rs: fixed-function vertex and fragment stages as WGSL per state key.
//! - this file: objects (textures, buffers, programs) and the draw path: vertex inputs from
//!   buffer objects or guest memory, pipelines, bind groups, constant blocks, pass state.
//! - exports.rs: the entry points (opengl32's and the extensions' through opengl32_ext).
//!
//! Orientation: GL's framebuffer row 0 is its bottom row. Positions are flipped in y (gl_pos's
//! pf = (1, -1, 0, 0)), so GL's row 0 lands in the target's row 0: viewports, scissors,
//! glReadPixels, glCopyTexSubImage and fragment.position then take GL's numbers as they are,
//! textures rendered to are sampled GL's way up, and only presenting flips (a blit). The flip
//! turns GL's counter-clockwise front faces into WebGPU's "cw" ones, which the layer's pipelines
//! use.

pub mod arb;
pub mod attrib;
pub mod exports;
pub mod ffp;
pub mod state;
mod zs;

use crate::d3d9::format::{self, Convert};
use crate::d3d9::shader::Stage;
use crate::d3d9::wgsl;
use crate::webgpu::neutral::*;
use crate::webgpu::rec::{H, Kind as K, Op, json_str};
use state::*;
use std::collections::HashMap;
use std::fmt::Write;
use std::sync::Mutex;

/// The vertex stage of an ARB vertex program (tests and the front end).
pub fn program_wgsl_vertex(p: &arb::Program) -> Result<String, String> {
    let key = wgsl::VsKey {
        present: p.inputs,
        ..Default::default()
    };
    wgsl::vertex_gl(&p.shader, key).map(|t| t.wgsl)
}

/// The fragment stage of an ARB fragment program, with an alpha test (D3DCMPFUNC, 0 none).
pub fn program_wgsl_fragment(p: &arb::Program, alpha_func: u8) -> Result<String, String> {
    let mut key = crate::d3d9::glsl::PsKey::default();
    key.common.alpha_func = alpha_func;
    for &(u, ty) in &p.textures {
        key.tex_types[u as usize & 15] = match ty {
            3 => 1,
            4 => 2,
            _ => 0,
        };
    }
    wgsl::pixel_gl(&p.shader, key).map(|t| t.wgsl)
}

// ---- GL enums used here.
pub mod e {
    pub const TEXTURE_2D: u32 = 0x0DE1;
    pub const TEXTURE_3D: u32 = 0x806F;
    pub const TEXTURE_CUBE_MAP: u32 = 0x8513;
    pub const CUBE_POSITIVE_X: u32 = 0x8515;
    pub const POINTS: u32 = 0;
    pub const LINES: u32 = 1;
    pub const LINE_LOOP: u32 = 2;
    pub const LINE_STRIP: u32 = 3;
    pub const TRIANGLES: u32 = 4;
    pub const TRIANGLE_STRIP: u32 = 5;
    pub const TRIANGLE_FAN: u32 = 6;
    pub const QUADS: u32 = 7;
    pub const QUAD_STRIP: u32 = 8;
    pub const POLYGON: u32 = 9;
    pub const BYTE: u32 = 0x1400;
    pub const UNSIGNED_BYTE: u32 = 0x1401;
    pub const SHORT: u32 = 0x1402;
    pub const UNSIGNED_SHORT: u32 = 0x1403;
    pub const INT: u32 = 0x1404;
    pub const UNSIGNED_INT: u32 = 0x1405;
    pub const FLOAT: u32 = 0x1406;
    pub const VERTEX_PROGRAM: u32 = 0x8620;
    pub const FRAGMENT_PROGRAM: u32 = 0x8804;
    pub const RGBA: u32 = 0x1908;
    pub const RGB: u32 = 0x1907;
    pub const BGRA: u32 = 0x80E1;
    pub const BGR: u32 = 0x80E0;
    pub const ALPHA: u32 = 0x1906;
    pub const LUMINANCE: u32 = 0x1909;
    pub const LUMINANCE_ALPHA: u32 = 0x190A;
    pub const RED: u32 = 0x1903;
    pub const INTENSITY: u32 = 0x8049;
    pub const DXT1_RGB: u32 = 0x83F0;
    pub const DXT1_RGBA: u32 = 0x83F1;
    pub const DXT3: u32 = 0x83F2;
    pub const DXT5: u32 = 0x83F3;
}

// ---- Objects.

/// What a texture's texels give the texture environment (its base internal format).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Base {
    Rgba,
    Rgb,
    Alpha,
    Luminance,
    LuminanceAlpha,
    Intensity,
}

impl Base {
    fn of(internal: u32) -> Base {
        match internal {
            1 | 0x1909 | 0x803F..=0x8042 => Base::Luminance, // LUMINANCE4..16
            2 | 0x190A | 0x8043..=0x8048 => Base::LuminanceAlpha,
            0x1906 | 0x803B..=0x803E => Base::Alpha,
            0x8049..=0x804C => Base::Intensity,
            3 | 0x1907 | 0x804F..=0x8053 | 0x2A10 | 0x83F0 | 0x84ED => Base::Rgb, // RGB*, R3G3B2, DXT1 RGB, COMPRESSED_RGB
            _ => Base::Rgba,
        }
    }

    fn has_rgb(self) -> bool {
        self != Base::Alpha
    }

    fn has_alpha(self) -> bool {
        matches!(
            self,
            Base::Rgba | Base::Alpha | Base::LuminanceAlpha | Base::Intensity
        )
    }
}

/// How a texture is stored: rgba8unorm, or BC blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Storage {
    Rgba8,
    Bc(u8),
}

impl Storage {
    fn name(self) -> &'static str {
        match self {
            Storage::Rgba8 => "rgba8unorm",
            Storage::Bc(1) => "bc1-rgba-unorm",
            Storage::Bc(2) => "bc2-rgba-unorm",
            _ => "bc3-rgba-unorm",
        }
    }
}

/// Saveable per-texture-object sampler and level parameters (Y4: `glPushAttrib(GL_TEXTURE_BIT)`,
/// Mesa `main/attrib.c` `copy_texture_attribs`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TexParams {
    pub(crate) min: u32,
    pub(crate) mag: u32,
    pub(crate) wrap: [u32; 3],
    pub(crate) aniso: f32,
    pub(crate) base_level: u32,
    pub(crate) max_level: u32,
    pub(crate) min_lod: f32,
    pub(crate) max_lod: f32,
    pub(crate) lod_bias: f32,
    pub(crate) generate_mipmap: bool,
    pub(crate) depth_texture_mode: u32,
    pub(crate) compare_mode: u32,
    pub(crate) compare_func: u32,
    pub(crate) priority: f32,
    pub(crate) border_color: [f32; 4],
}

impl Default for TexParams {
    fn default() -> Self {
        Self {
            min: 0x2702, // NEAREST_MIPMAP_LINEAR
            mag: 0x2601, // LINEAR
            wrap: [0x2901; 3],
            aniso: 1.0,
            base_level: 0,
            max_level: 1000,
            min_lod: -1000.0,
            max_lod: 1000.0,
            lod_bias: 0.0,
            generate_mipmap: false,
            depth_texture_mode: 0x1909, // GL_LUMINANCE (GL 1.5 table 6.14)
            compare_mode: 0,            // GL_NONE
            compare_func: 0x0203,       // GL_LEQUAL
            priority: 1.0,
            border_color: [0.0; 4],
        }
    }
}

pub struct Texture {
    /// 0 until first bound; then e::TEXTURE_2D / CUBE_MAP / 3D.
    target: u32,
    base: Base,
    storage: Storage,
    w: u32,
    h: u32,
    d: u32,
    /// Levels the GPU texture has, and those defined (bit per level; cube maps: per face).
    levels: u32,
    defined: [u32; 6],
    gpu: Option<(H, H)>,
    // Sampler parameters.
    min: u32,
    mag: u32,
    wrap: [u32; 3],
    aniso: f32,
    base_level: u32,
    max_level: u32,
    min_lod: f32,
    max_lod: f32,
    lod_bias: f32,
    generate_mipmap: bool,
    depth_texture_mode: u32,
    compare_mode: u32,
    compare_func: u32,
    priority: f32,
    pub(crate) border_color: [f32; 4],
}

impl Texture {
    fn new() -> Texture {
        Texture {
            target: 0,
            base: Base::Rgba,
            storage: Storage::Rgba8,
            w: 0,
            h: 0,
            d: 1,
            levels: 0,
            defined: [0; 6],
            gpu: None,
            min: 0x2702, // NEAREST_MIPMAP_LINEAR
            mag: 0x2601, // LINEAR
            wrap: [0x2901; 3],
            aniso: 1.0,
            base_level: 0,
            max_level: 1000,
            min_lod: -1000.0,
            max_lod: 1000.0,
            lod_bias: 0.0,
            generate_mipmap: false,
            depth_texture_mode: 0x1909, // GL_LUMINANCE (GL 1.5 table 6.14)
            compare_mode: 0,            // GL_NONE
            compare_func: 0x0203,       // GL_LEQUAL
            priority: 1.0,
            border_color: [0.0; 4],
        }
    }

    fn new_target(target: u32) -> Texture {
        let mut t = Texture::new();
        t.target = target;
        t
    }

    pub(crate) fn params(&self) -> TexParams {
        TexParams {
            min: self.min,
            mag: self.mag,
            wrap: self.wrap,
            aniso: self.aniso,
            base_level: self.base_level,
            max_level: self.max_level,
            min_lod: self.min_lod,
            max_lod: self.max_lod,
            lod_bias: self.lod_bias,
            generate_mipmap: self.generate_mipmap,
            depth_texture_mode: self.depth_texture_mode,
            compare_mode: self.compare_mode,
            compare_func: self.compare_func,
            priority: self.priority,
            border_color: self.border_color,
        }
    }

    pub(crate) fn set_params(&mut self, p: TexParams) {
        self.min = p.min;
        self.mag = p.mag;
        self.wrap = p.wrap;
        self.aniso = p.aniso;
        self.base_level = p.base_level;
        self.max_level = p.max_level;
        self.min_lod = p.min_lod;
        self.max_lod = p.max_lod;
        self.lod_bias = p.lod_bias;
        self.generate_mipmap = p.generate_mipmap;
        self.depth_texture_mode = p.depth_texture_mode;
        self.compare_mode = p.compare_mode;
        self.compare_func = p.compare_func;
        self.priority = p.priority;
        self.border_color = p.border_color;
    }

    /// Levels sampled: the defined ones from 0 (all faces for a cube map).
    fn complete_levels(&self) -> u32 {
        let faces = if self.target == e::TEXTURE_CUBE_MAP {
            6
        } else {
            1
        };
        let bits = self.defined[..faces].iter().fold(!0u32, |a, b| a & b);
        (bits.trailing_ones()).min(self.levels)
    }
}

/// Give back a mapping's guest copy. Called with the front end locked, as map_buffer allocates
/// it: kernel32's lock is taken after FRONT, never the other way round.
fn free_mapping(ctx: &mut runtime::Context, p: u32) {
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, p);
}

struct Buffer {
    data: Vec<u8>,
    gpu: Option<H>,
    gpu_size: u32,
    /// Byte ranges changed since the GPU copy was written.
    dirty: Option<(u32, u32)>,
    /// glMapBufferARB: the guest block handed out.
    mapped: Option<u32>,
}

struct Prog {
    target: u32,
    parsed: Option<arb::Program>,
    /// Bumped by each glProgramStringARB (modules are keyed by it).
    version: u32,
    local: Vec<[f32; 4]>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum ModKey {
    /// (program, generation, inputs present).
    ArbVs(u32, u32, u16),
    /// (program, generation, alpha test).
    ArbFs(u32, u32, u8),
    FfpVs(ffp::VsKey),
    FfpFs(ffp::PsKey),
}

struct Module {
    h: H,
    /// Vertex: the inputs read (bit per location); the missing ones' order is the header's.
    inputs: u16,
    /// ARB: the block's size and where the constants start.
    consts_at: u32,
    size: u32,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct PipeKey {
    layout: H,
    vs: H,
    fs: H,
    /// Per slot: stride, attributes (location, format, offset).
    buffers: Vec<(u32, Vec<(u32, &'static str, u32)>)>,
    topology: u8,
    strip: u8,
    cull: u8,
    depth: Option<(bool, u32)>,
    stencil: Option<[u32; 10]>,
    bias: (i32, u32),
    blend: Option<[u32; 6]>,
    mask: u8,
}

/// Where a draw's vertex input comes from.
enum Feed {
    /// A buffer object's GPU copy: (buffer, byte offset, stride, format).
    Gpu(H, u32, u32, &'static str),
    /// Bytes (already packed per vertex of the range), as `format`.
    Bytes(Vec<u8>, u32, &'static str),
}

const DUMMY_DIMS: usize = 3;

pub struct Front {
    core: Core,
    pub st: GlState,
    w: u32,
    h: u32,
    back: (H, H),
    depth: (H, H),
    present: (H, H),
    textures: HashMap<u32, Texture>,
    /// Default texture object 0 per target slot (0: 2D, 1: cube map, 2: 3D; GL 1.1 spec 3.8.12).
    default_textures: [Texture; 3],
    buffers: HashMap<u32, Buffer>,
    programs: HashMap<u32, Prog>,
    next_name: u32,
    /// Names the program bound without generating them (glBindTexture, glBindBufferARB,
    /// glBindProgramARB of its own number): in use, so glGen* skips them (issue 0868; Mesa:
    /// main/hash.c _mesa_HashFindFreeKeyBlock never returns a name in use).
    bound_names: std::collections::HashSet<u32>,
    /// Live compat contexts (wglCreateContext less wglDeleteContext).
    contexts: u32,
    /// The versions glProgramStringARB hands out, unique for the front end's life: a program
    /// deleted and specified again under its name never meets its old modules.
    prog_versions: u32,
    modules: HashMap<ModKey, Module>,
    pipelines: HashMap<PipeKey, H>,
    samplers: HashMap<[u32; 8], H>,
    dummies: [(H, H); DUMMY_DIMS],
    /// Scratch 2D texture for glDrawPixels: (w, h, texture, view).
    pixels_tex: Option<(u32, u32, H, H)>,
    /// Depth/stencil readback and masked clear resources (zs.rs).
    zs: Option<zs::ZsResources>,
    bc: bool,
    /// The last blend constant and its number (draw.rs's blend key).
    blend_sent: ([u32; 4], u32),
    pub error: u32,
    pub prog_error: (i32, String),
    pub frames: u64,
    pub draws: u64,
    /// glBegin's mode and the vertices given since: position, color, normal, 8 texcoords.
    pub imm: Option<(u32, Vec<[f32; 4 + 4 + 4 + 4 * UNITS]>)>,
}

static FRONT: Mutex<Option<Front>> = Mutex::new(None);
/// Guest thread IDs that currently have the compat context bound (Y2: compat contexts share one
/// front end; when two threads have it current at once we allow the call and log `faked!`).
static CURRENT_TIDS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

thread_local! {
    static ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the compatibility front end is the GL context (the program's layout opted in with
/// `dynamic opengl32_ext`, or THESEUS_GL=compat).
pub fn active() -> bool {
    ACTIVE.with(|a| a.get())
}

/// Whether to make the compatibility front end the context at wglCreateContext.
pub fn wanted() -> bool {
    match host::env_var("THESEUS_GL").as_deref() {
        Some("compat") => true,
        Some(_) => false,
        None => crate::kernel32::lookup_export("opengl32_ext", "glBindProgramARB").is_some(),
    }
}

pub fn create(w: u32, h: u32) {
    let mut f = FRONT.lock().unwrap();
    match f.as_mut() {
        None => *f = Some(Front::new(w, h)),
        // A new context once the old ones are deleted shares nothing (issue 0872: at the same
        // size the old one's state and objects carried over, and each restart leaked them).
        // While one is live there's still one front end: a second context shares it.
        Some(f) if f.contexts == 0 => f.reset(w, h),
        Some(f) => {
            crate::faked::faked!(
                "gl",
                "a second live compat context shares the first's state and objects (one front end)"
            );
            // At another size only what's drawn into follows: the live context keeps its
            // objects and state.
            if f.size() != (w, h) {
                f.resize_targets(w, h);
            }
        }
    }
    if let Some(f) = f.as_mut() {
        f.contexts = f.contexts.saturating_add(1);
    }
}

/// wglDeleteContext of a compat context: when none is left, the next wglCreateContext starts
/// afresh (create).
/// False when no compat context is live (the handle isn't a context any more).
pub fn delete_context() -> bool {
    // The front end stays locked until what the last context leaves is gone: another thread's
    // wglCreateContext makes the next one after that, and keeps its display lists. (Lock order:
    // FRONT, then CURRENT_TIDS or the display lists.)
    let mut front = FRONT.lock().unwrap_or_else(|e| e.into_inner());
    let Some(f) = front.as_mut().filter(|f| f.contexts > 0) else {
        return false;
    };
    f.contexts = f.contexts.saturating_sub(1);
    if f.contexts == 0 {
        #[cfg(test)]
        {
            let hook = TEST_LAST_CONTEXT_DELETED
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some(hook) = hook {
                hook();
            }
        }
        CURRENT_TIDS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        // K12/Y9: clear process-wide compat display lists when the last compat context is
        // deleted so the next context never inherits stale list definitions.
        crate::opengl32::list::reset_compat();
    }
    true
}

/// Run once, when the last context is counted out and its display lists are still there.
#[cfg(test)]
pub(crate) static TEST_LAST_CONTEXT_DELETED: Mutex<Option<Box<dyn FnOnce() + Send>>> =
    Mutex::new(None);

/// Tests: drop the global front end so a test running on another thread creates its WebGPU
/// resources against that thread's `webgpu::native::PLAYER`.
#[cfg(test)]
pub(crate) fn drop_front() {
    *FRONT.lock().unwrap_or_else(|e| e.into_inner()) = None;
    CURRENT_TIDS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}

/// Whether a compat context is live (created and not yet deleted).
pub fn live() -> bool {
    FRONT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|f| f.contexts > 0)
}

/// wglMakeCurrent: the compatibility front end is current on this thread with its context.
pub fn make_current(current: bool) {
    make_current_on(current, 0);
}

/// wglMakeCurrent on guest thread `tid`: allows multiple threads to bind compat contexts
/// (matching main) and logs `faked!` when two threads have it current simultaneously (Y2).
pub fn make_current_on(current: bool, tid: u32) {
    let current = current && FRONT.lock().unwrap_or_else(|e| e.into_inner()).is_some();
    ACTIVE.with(|a| a.set(current));
    let mut tids = CURRENT_TIDS.lock().unwrap_or_else(|e| e.into_inner());
    if current {
        if tid != 0 && !tids.contains(&tid) {
            if !tids.is_empty() {
                crate::faked::faked!(
                    "gl",
                    "compat context current on multiple threads at once: threads share one front end"
                );
            }
            tids.push(tid);
        }
    } else if tid != 0 {
        tids.retain(|&t| t != tid);
    } else {
        tids.clear();
    }
}

/// Remove a dying thread from `CURRENT_TIDS` (kernel32/thread.rs).
pub fn thread_exited(tid: u32) {
    if tid == 0 {
        return;
    }
    CURRENT_TIDS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|&t| t != tid);
}

pub fn with<R>(f: impl FnOnce(&mut Front) -> R) -> Option<R> {
    let mut g = FRONT.lock().unwrap();
    g.as_mut().map(f)
}

fn bits4(v: [f32; 4]) -> [u32; 4] {
    v.map(f32::to_bits)
}

fn tex_json(w: u32, h: u32, d: u32, levels: u32, format: &str, usage: u32, label: &str) -> String {
    format!(
        r#"{{"w":{w},"h":{h},"d":{d},"levels":{levels},"format":"{format}","dim":"2d","usage":{usage},"label":"{label}"}}"#
    )
}

/// The last mip level of a GL_MAX_TEXTURE_SIZE (4096) texture.
pub const MAX_LEVEL: u32 = 12;
/// The last mip level of a GL_MAX_3D_TEXTURE_SIZE (256) texture.
pub const MAX_LEVEL_3D: u32 = 8;

impl Front {
    /// The back buffer, depth-stencil buffer and present target at w x h: (texture, view) each.
    fn targets(core: &mut Core, w: u32, h: u32) -> [(H, H); 3] {
        let rt = TEX_USAGE_RENDER | TEX_USAGE_BINDING | TEX_USAGE_COPY_SRC | TEX_USAGE_COPY_DST;
        let target = |format: &str, usage: u32, label: &str| {
            let t = core
                .rec
                .create(K::Texture, &tex_json(w, h, 1, 1, format, usage, label));
            let v = core.rec.create(
                K::View,
                &format!(r#"{{"tex":{t},"dim":"2d","mip":0,"mips":1,"layer":0,"layers":1}}"#),
            );
            (t, v)
        };
        [
            target("rgba8unorm", rt, "gl back buffer"),
            target(
                "depth24plus-stencil8",
                TEX_USAGE_RENDER | TEX_USAGE_BINDING,
                "gl depth stencil",
            ),
            target("rgba8unorm", rt, "gl present"),
        ]
    }

    fn new(w: u32, h: u32) -> Front {
        let mut core = Core::new(w, h);
        let [back, depth, present] = Front::targets(&mut core, w, h);
        // White 1x1 textures for units sampled with nothing usable bound.
        let mut dummies = [(0, 0); DUMMY_DIMS];
        for (i, (dim, layers, vdim)) in [("2d", 1, "2d"), ("2d", 6, "cube"), ("3d", 1, "3d")]
            .iter()
            .enumerate()
        {
            let t = core.rec.create(
                K::Texture,
                &format!(
                    r#"{{"w":1,"h":1,"d":{layers},"levels":1,"format":"rgba8unorm","dim":"{dim}","usage":{},"label":"gl dummy"}}"#,
                    TEX_USAGE_BINDING | TEX_USAGE_COPY_DST
                ),
            );
            for l in 0..*layers {
                core.rec.call_bytes(
                    Op::WriteTexture,
                    &[t, 0, l, 0, 0, 1, 1, 1, 4, 1],
                    &[255, 255, 255, 255],
                );
            }
            let v = core.rec.create(
                K::View,
                &format!(
                    r#"{{"tex":{t},"dim":"{vdim}","mip":0,"mips":1,"layer":0,"layers":{layers}}}"#
                ),
            );
            dummies[i] = (t, v);
        }
        #[cfg(target_family = "wasm")]
        let features = host::env_var("THESEUS_WEBGPU_FEATURES").unwrap_or_default();
        #[cfg(not(target_family = "wasm"))]
        let features = crate::webgpu::native::features().join(",");
        let bc = features.split(',').any(|f| f == "texture-compression-bc")
            && host::env_var("THESEUS_GL_DXT").as_deref() != Some("decode");
        log::info!(
            "OpenGL (compat on WebGPU): {w}x{h}, DXT textures {}",
            if bc { "as BC blocks" } else { "decoded" }
        );
        Front {
            core,
            st: GlState::new(w, h),
            w,
            h,
            back,
            depth,
            present,
            textures: HashMap::new(),
            default_textures: Self::make_default_textures(),
            buffers: HashMap::new(),
            programs: HashMap::new(),
            next_name: 1,
            bound_names: Default::default(),
            contexts: 0,
            prog_versions: 0,
            modules: HashMap::new(),
            pipelines: HashMap::new(),
            samplers: HashMap::new(),
            dummies,
            pixels_tex: None,
            zs: None,
            bc,
            blend_sent: ([0; 4], 0),
            error: 0,
            prog_error: (-1, String::new()),
            frames: 0,
            draws: 0,
            imm: None,
        }
    }

    pub fn warn(&mut self, m: String) {
        self.core.warn_once(m);
    }

    /// A mip level past the last a GL_MAX_TEXTURE_SIZE (4096) texture has: GL_INVALID_VALUE
    /// (Mesa: main/teximage.c _mesa_legal_texture_level, level >= MaxTextureLevels), so the
    /// level shifts below never overflow.
    pub fn bad_level(&mut self, target: u32, level: u32) -> bool {
        // A 3D texture's last level is GL_MAX_3D_TEXTURE_SIZE's (256): 8.
        let max = if target == e::TEXTURE_3D {
            MAX_LEVEL_3D
        } else {
            MAX_LEVEL
        };
        if level > max {
            self.set_error(0x0501); // GL_INVALID_VALUE
            return true;
        }
        false
    }

    pub fn set_error(&mut self, e: u32) {
        if self.error == 0 {
            self.error = e;
        }
    }

    /// A glGen* name: an unused one (not an object, nor a name bound without glGen*).
    pub fn gen_name(&mut self) -> u32 {
        loop {
            let k = self.next_name;
            self.next_name = self.next_name.wrapping_add(1).max(1);
            let used = self.textures.contains_key(&k)
                || self.buffers.contains_key(&k)
                || self.programs.contains_key(&k)
                || self.bound_names.contains(&k);
            if !used {
                return k;
            }
        }
    }

    /// A name the program binds: in use from now on (gen_name).
    pub fn note_bound(&mut self, name: u32) {
        if name != 0 && name >= self.next_name {
            self.bound_names.insert(name);
        }
    }

    fn make_default_textures() -> [Texture; 3] {
        [
            Texture::new_target(e::TEXTURE_2D),
            Texture::new_target(e::TEXTURE_CUBE_MAP),
            Texture::new_target(e::TEXTURE_3D),
        ]
    }

    // ---- Textures.

    /// The target slot, bound texture name, and cube face on the active unit.
    fn bound_target(&self, target: u32) -> (usize, u32, usize) {
        let (slot, face) = match target {
            e::TEXTURE_CUBE_MAP => (1, 0),
            t if (e::CUBE_POSITIVE_X..e::CUBE_POSITIVE_X + 6).contains(&t) => {
                (1, t.saturating_sub(e::CUBE_POSITIVE_X) as usize)
            }
            e::TEXTURE_3D => (2, 0),
            _ => (0, 0),
        };
        let name = self
            .st
            .units
            .get(self.st.active)
            .and_then(|u| u.bound.get(slot))
            .copied()
            .unwrap_or(0);
        (slot, name, face)
    }

    pub(crate) fn texture(&self, slot: usize, name: u32) -> Option<&Texture> {
        if name == 0 {
            self.default_textures.get(slot)
        } else {
            self.textures.get(&name)
        }
    }

    pub(crate) fn texture_mut(&mut self, slot: usize, name: u32) -> Option<&mut Texture> {
        if name == 0 {
            self.default_textures.get_mut(slot)
        } else {
            self.textures.get_mut(&name)
        }
    }

    pub fn bind_texture(&mut self, target: u32, name: u32) {
        let slot = match target {
            e::TEXTURE_CUBE_MAP => 1,
            e::TEXTURE_3D => 2,
            _ => 0,
        };
        self.st.units[self.st.active].bound[slot] = name;
        self.note_bound(name);
        if name != 0 {
            let t = self.textures.entry(name).or_insert_with(Texture::new);
            if t.target == 0 {
                t.target = match slot {
                    1 => e::TEXTURE_CUBE_MAP,
                    2 => e::TEXTURE_3D,
                    _ => e::TEXTURE_2D,
                };
            }
        }
    }

    pub fn delete_texture(&mut self, name: u32) {
        // GL 1.1 spec 3.8.12: glDeleteTextures silently ignores 0.
        if name == 0 {
            return;
        }
        if let Some(t) = self.textures.remove(&name)
            && let Some((tex, view)) = t.gpu
        {
            self.forget_view(view);
            self.core.emit(Op::Destroy, &[view]);
            self.core.emit(Op::Destroy, &[tex]);
        }
        for u in &mut self.st.units {
            for b in &mut u.bound {
                if *b == name {
                    *b = 0;
                }
            }
        }
    }

    /// Drop cached bind groups that name a view about to go.
    fn forget_view(&mut self, view: H) {
        for b in self.core.bind_groups.forget_views(&[view]) {
            if self.core.cur.bg1 == b {
                self.core.cur.bg1 = 0;
            }
            self.core.emit(Op::Destroy, &[b]);
        }
    }

    /// Make (or remake) the GPU texture for `(slot, name)` at its current size, format and levels.
    fn realize(&mut self, slot: usize, name: u32) {
        let Some(old_gpu) = self.texture(slot, name).map(|t| t.gpu) else {
            return;
        };
        if let Some((tex, view)) = old_gpu {
            self.forget_view(view);
            self.core.emit(Op::Destroy, &[view]);
            self.core.emit(Op::Destroy, &[tex]);
        }
        let Some((target, w, h, d, levels, storage_name)) = self
            .texture(slot, name)
            .map(|t| (t.target, t.w, t.h, t.d, t.levels, t.storage.name()))
        else {
            return;
        };
        let cube = target == e::TEXTURE_CUBE_MAP;
        let is3d = target == e::TEXTURE_3D;
        let (layers, dim, vdim) = if cube {
            (6, "2d", "cube")
        } else if is3d {
            (d, "3d", "3d")
        } else {
            (1, "2d", "2d")
        };
        let usage = TEX_USAGE_BINDING | TEX_USAGE_COPY_DST | TEX_USAGE_COPY_SRC;
        let tex = self.core.rec.create(
            K::Texture,
            &format!(
                r#"{{"w":{w},"h":{h},"d":{layers},"levels":{levels},"format":"{storage_name}","dim":"{dim}","usage":{usage},"label":"gl tex {name}"}}"#
            ),
        );
        let view = self.core.rec.create(
            K::View,
            &format!(
                r#"{{"tex":{tex},"dim":"{vdim}","mip":0,"mips":{levels},"layer":0,"layers":{}}}"#,
                if is3d { 1 } else { layers }
            ),
        );
        if let Some(t) = self.texture_mut(slot, name) {
            t.gpu = Some((tex, view));
            t.defined = [0; 6];
        }
    }

    /// glTexImage2D/3D and glCompressedTexImage2D: define level `level` (of a cube face) with
    /// `data` already converted to the texture's storage (None: undefined contents).
    #[allow(clippy::too_many_arguments)]
    fn define_level(
        &mut self,
        target: u32,
        level: u32,
        internal: u32,
        storage: Storage,
        w: u32,
        h: u32,
        d: u32,
        data: Option<&[u8]>,
    ) {
        let (slot, name, face) = self.bound_target(target);
        let t = if name == 0 {
            let Some(t) = self.default_textures.get_mut(slot) else {
                return;
            };
            t
        } else {
            self.textures.entry(name).or_insert_with(Texture::new)
        };
        if t.target == 0 {
            t.target = match target {
                e::TEXTURE_3D => e::TEXTURE_3D,
                e::TEXTURE_2D => e::TEXTURE_2D,
                _ => e::TEXTURE_CUBE_MAP,
            };
        }
        let base = Base::of(internal);
        // Level 0's size and the storage decide the GPU texture; another level 0 of a
        // different shape remakes it.
        let (lw, lh) = (w << level, h << level);
        let remake = t.gpu.is_none()
            || t.storage != storage
            || (level == 0 && (t.w != w || t.h != h || t.d != d))
            || (level > 0 && (t.w.max(1) >> level).max(1) != w);
        if remake {
            if level == 0 {
                t.w = w.max(1);
                t.h = h.max(1);
                t.d = d.max(1);
            } else if t.gpu.is_none() {
                t.w = lw.max(1);
                t.h = lh.max(1);
            }
            t.storage = storage;
            t.base = base;
            let full = 32 - t.w.max(t.h).max(t.d).leading_zeros();
            // Block-compressed textures keep their levels at least one block.
            t.levels = if matches!(storage, Storage::Bc(_)) {
                let mut n = 1;
                while n < full && (t.w >> n) >= 4 && (t.h >> n) >= 4 {
                    n += 1;
                }
                n
            } else {
                full
            };
            self.realize(slot, name);
        }
        let Some(t) = self.texture_mut(slot, name) else {
            return;
        };
        t.base = base;
        if level >= t.levels {
            return;
        }
        if let Some(def) = t.defined.get_mut(face) {
            *def |= 1 << level;
        }
        let Some(data) = data else {
            return;
        };
        let Some((tex, _)) = t.gpu else {
            return;
        };
        let layer = if t.target == e::TEXTURE_CUBE_MAP {
            face as u32
        } else {
            0
        };
        let (bpr, rows) = match storage {
            Storage::Rgba8 => (w * 4, h),
            Storage::Bc(k) => (w.div_ceil(4) * if k == 1 { 8 } else { 16 }, h.div_ceil(4)),
        };
        if self.core.used_tex.contains(&tex) {
            self.core.submit();
        }
        self.core.emit_bytes(
            Op::WriteTexture,
            &[tex, level, layer, 0, 0, w, h, d, bpr, rows],
            data,
        );
        self.core.count_write(data.len());
    }

    /// Guest pixels of an upload (rows aligned per GL_UNPACK_*) to RGBA8, applying `base`'s
    /// internal-format swizzle in the same pass (Y1: single allocation, single pass).
    #[allow(clippy::too_many_arguments)]
    fn unpack_rgba(
        &mut self,
        mem: &runtime::Memory,
        ptr: u32,
        w: u32,
        h: u32,
        format: u32,
        ty: u32,
        base: Base,
    ) -> Option<Vec<u8>> {
        let comps = match format {
            e::RGBA | e::BGRA => 4u32,
            e::RGB | e::BGR => 3,
            e::LUMINANCE_ALPHA => 2,
            _ => 1,
        };
        let bpc = match ty {
            e::UNSIGNED_BYTE | e::BYTE => 1u32,
            0x8367 => 4, // UNSIGNED_INT_8_8_8_8_REV (BGRA)
            e::FLOAT => 4,
            _ => {
                self.warn(format!("texture upload of type {ty:#x}"));
                return None;
            }
        };
        let px_bytes = if ty == 0x8367 {
            4
        } else {
            comps.saturating_mul(bpc)
        };
        let [align, row_len, skip_px, skip_rows] = self.st.unpack;
        let swap = self.st.unpack_swap_bytes;
        let align = align.max(1) as u32;
        let row_px = if row_len > 0 { row_len as u32 } else { w };
        let Some((stride, start, total_bytes, row_read)) = (|| {
            let row_raw = row_px.checked_mul(px_bytes)?;
            let stride = row_raw.div_ceil(align).checked_mul(align)?;
            let skip_r_bytes = (skip_rows.max(0) as u32).checked_mul(stride)?;
            let skip_p_bytes = (skip_px.max(0) as u32).checked_mul(px_bytes)?;
            let start = ptr.checked_add(skip_r_bytes)?.checked_add(skip_p_bytes)?;
            let total_px = w.checked_mul(h)?;
            let total_bytes = (total_px as usize).checked_mul(4)?;
            let row_read = (w.checked_mul(px_bytes)?) as usize;
            Some((stride, start, total_bytes, row_read))
        })() else {
            self.warn(format!(
                "glTexImage: pixel unpack size overflow ({w}x{h}, row_len={row_len}, skip={skip_px},{skip_rows})"
            ));
            return None;
        };
        let mut out = vec![0u8; total_bytes];
        for y in 0..h {
            // Mesa (Wine's opengl32 forwards to it) reads the client's pixels with memcpy, which
            // faults past the guest memory: here no pixels (guest::bad_pointer; the level is
            // defined without them).
            let Some(row_off) = y.checked_mul(stride).and_then(|o| start.checked_add(o)) else {
                crate::guest::bad_pointer("glTexImage", start);
                return None;
            };
            let Some(row) = crate::guest::user_bytes(mem, row_off, row_read) else {
                crate::guest::bad_pointer("glTexImage", start);
                return None;
            };
            for x in 0..w as usize {
                let p_off = x.saturating_mul(px_bytes as usize);
                let Some(p) = row.get(p_off..p_off.saturating_add(px_bytes as usize)) else {
                    break;
                };
                let ch = |k: usize| -> u8 {
                    if ty == 0x8367 {
                        let idx = if swap { 3usize.saturating_sub(k) } else { k };
                        p.get(idx).copied().unwrap_or(0)
                    } else if bpc == 4 && ty == e::FLOAT {
                        let o = k.saturating_mul(4);
                        let mut b = [
                            p.get(o).copied().unwrap_or(0),
                            p.get(o.saturating_add(1)).copied().unwrap_or(0),
                            p.get(o.saturating_add(2)).copied().unwrap_or(0),
                            p.get(o.saturating_add(3)).copied().unwrap_or(0),
                        ];
                        if swap {
                            b.reverse();
                        }
                        let v = f32::from_le_bytes(b);
                        (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
                    } else {
                        p.get(k).copied().unwrap_or(0)
                    }
                };
                let rgba = Self::swizzle_pixel(
                    base,
                    match format {
                        e::RGBA => [ch(0), ch(1), ch(2), ch(3)],
                        e::BGRA => [ch(2), ch(1), ch(0), ch(3)],
                        e::RGB => [ch(0), ch(1), ch(2), 255],
                        e::BGR => [ch(2), ch(1), ch(0), 255],
                        e::LUMINANCE => [ch(0), ch(0), ch(0), 255],
                        e::LUMINANCE_ALPHA => [ch(0), ch(0), ch(0), ch(1)],
                        e::ALPHA => [0, 0, 0, ch(0)],
                        e::INTENSITY => [ch(0), ch(0), ch(0), ch(0)],
                        _ => [ch(0), 0, 0, 255], // RED
                    },
                );
                let dst_off =
                    ((y as usize).saturating_mul(w as usize).saturating_add(x)).saturating_mul(4);
                if let Some(dst) = out.get_mut(dst_off..dst_off.saturating_add(4)) {
                    for (d, s) in dst.iter_mut().zip(rgba) {
                        *d = s;
                    }
                }
            }
        }
        Some(out)
    }

    pub(crate) fn unpack_rgba_raw(
        &mut self,
        mem: &runtime::Memory,
        ptr: u32,
        w: u32,
        h: u32,
        format: u32,
        ty: u32,
    ) -> Option<Vec<u8>> {
        self.unpack_rgba(mem, ptr, w, h, format, ty, Base::Rgba)
    }

    #[inline]
    fn swizzle_pixel(base: Base, [r, g, b, a]: [u8; 4]) -> [u8; 4] {
        match base {
            Base::Rgba => [r, g, b, a],
            Base::Rgb => [r, g, b, 255],
            Base::Luminance => [r, r, r, 255],
            Base::LuminanceAlpha => [r, r, r, a],
            Base::Alpha => [0, 0, 0, a],
            Base::Intensity => [r, r, r, r],
        }
    }

    fn apply_base_swizzle_in_place(base: Base, buf: &mut [u8]) {
        if base == Base::Rgba {
            return;
        }
        for px in buf.chunks_exact_mut(4) {
            if let [r, g, b, a] = px {
                let [nr, ng, nb, na] = Self::swizzle_pixel(base, [*r, *g, *b, *a]);
                *r = nr;
                *g = ng;
                *b = nb;
                *a = na;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn tex_image_rgba(
        &mut self,
        target: u32,
        level: u32,
        internal: u32,
        w: u32,
        h: u32,
        d: u32,
        mut raw_rgba: Option<Vec<u8>>,
    ) {
        if self.bad_level(target, level) {
            return;
        }
        if w == 0 || h == 0 || d == 0 {
            return;
        }
        if let Some(buf) = raw_rgba.as_mut() {
            Self::apply_base_swizzle_in_place(Base::of(internal), buf);
        }
        self.define_level(
            target,
            level,
            internal,
            Storage::Rgba8,
            w,
            h,
            d,
            raw_rgba.as_deref(),
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn tex_image(
        &mut self,
        mem: &runtime::Memory,
        target: u32,
        level: u32,
        internal: u32,
        w: u32,
        h: u32,
        d: u32,
        format: u32,
        ty: u32,
        pixels: u32,
    ) {
        if self.bad_level(target, level) {
            return;
        }
        if w == 0 || h == 0 || d == 0 {
            return;
        }
        let base = Base::of(internal);
        let data = if pixels != 0 && self.st.array_buffer_unpack() == 0 {
            h.checked_mul(d)
                .and_then(|rows| self.unpack_rgba(mem, pixels, w, rows, format, ty, base))
        } else {
            None
        };
        self.define_level(
            target,
            level,
            internal,
            Storage::Rgba8,
            w,
            h,
            d,
            data.as_deref(),
        );
    }

    fn validate_sub_image_2d(
        &mut self,
        target: u32,
        level: u32,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
    ) -> Option<(H, Base, u32)> {
        if self.bad_level(target, level) {
            return None;
        }
        let (slot, name, face) = self.bound_target(target);
        let t = self.texture(slot, name)?;
        let (Some((tex, _)), Storage::Rgba8) = (t.gpu, t.storage) else {
            self.warn("glTexSubImage2D of a compressed or undefined texture".into());
            return None;
        };
        let base = t.base;
        let layer = if t.target == e::TEXTURE_CUBE_MAP {
            face as u32
        } else {
            0
        };
        // The region must lie inside a level the texture has (offsets come as signed ints).
        let (lw, lh) = ((t.w >> level.min(31)).max(1), (t.h >> level.min(31)).max(1));
        if level >= t.levels
            || (x as u64).saturating_add(w as u64) > lw as u64
            || (y as u64).saturating_add(h as u64) > lh as u64
        {
            self.set_error(0x0501); // INVALID_VALUE
            return None;
        }
        Some((tex, base, layer))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn tex_sub_image_rgba(
        &mut self,
        target: u32,
        level: u32,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        raw_rgba: Option<Vec<u8>>,
    ) {
        let Some((tex, base, layer)) = self.validate_sub_image_2d(target, level, x, y, w, h) else {
            return;
        };
        if w == 0 || h == 0 {
            return;
        }
        let Some(mut data) = raw_rgba else {
            return;
        };
        Self::apply_base_swizzle_in_place(base, &mut data);
        if self.core.used_tex.contains(&tex) {
            self.core.submit();
        }
        self.core.emit_bytes(
            Op::WriteTexture,
            &[tex, level, layer, x, y, w, h, 1, w.saturating_mul(4), h],
            &data,
        );
        self.core.count_write(data.len());
    }

    #[allow(clippy::too_many_arguments)]
    pub fn tex_sub_image(
        &mut self,
        mem: &runtime::Memory,
        target: u32,
        level: u32,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
        format: u32,
        ty: u32,
        pixels: u32,
    ) {
        let Some((tex, base, layer)) = self.validate_sub_image_2d(target, level, x, y, w, h) else {
            return;
        };
        if pixels == 0 || w == 0 || h == 0 {
            return;
        }
        let Some(data) = self.unpack_rgba(mem, pixels, w, h, format, ty, base) else {
            return;
        };
        if self.core.used_tex.contains(&tex) {
            self.core.submit();
        }
        self.core.emit_bytes(
            Op::WriteTexture,
            &[tex, level, layer, x, y, w, h, 1, w.saturating_mul(4), h],
            &data,
        );
        self.core.count_write(data.len());
    }

    #[allow(clippy::too_many_arguments)]
    fn validate_sub_image_3d(
        &mut self,
        target: u32,
        level: u32,
        x: u32,
        y: u32,
        z: u32,
        w: u32,
        h: u32,
        d: u32,
    ) -> Option<(H, Base, u32)> {
        if self.bad_level(target, level) {
            return None;
        }
        let (slot, name, face) = self.bound_target(target);
        let t = self.texture(slot, name)?;
        let (Some((tex, _)), Storage::Rgba8) = (t.gpu, t.storage) else {
            self.warn("glTexSubImage3D of a compressed or undefined texture".into());
            return None;
        };
        let base = t.base;
        let layer = if t.target == e::TEXTURE_3D {
            z
        } else if t.target == e::TEXTURE_CUBE_MAP {
            face as u32
        } else {
            0
        };
        let lw = t.w.checked_shr(level).unwrap_or(0).max(1);
        let lh = t.h.checked_shr(level).unwrap_or(0).max(1);
        let ld = t.d.checked_shr(level).unwrap_or(0).max(1);
        if level >= t.levels
            || (x as u64).saturating_add(w as u64) > lw as u64
            || (y as u64).saturating_add(h as u64) > lh as u64
            || (z as u64).saturating_add(d as u64) > ld as u64
        {
            self.set_error(0x0501); // INVALID_VALUE
            return None;
        }
        Some((tex, base, layer))
    }

    /// OpenGL 1.2 spec 3.8.2 / Mesa: main/teximage.c _mesa_TexSubImage3D.
    #[allow(clippy::too_many_arguments)]
    pub fn tex_sub_image_3d_rgba(
        &mut self,
        target: u32,
        level: u32,
        x: u32,
        y: u32,
        z: u32,
        w: u32,
        h: u32,
        d: u32,
        raw_rgba: Option<Vec<u8>>,
    ) {
        let Some((tex, base, layer)) = self.validate_sub_image_3d(target, level, x, y, z, w, h, d)
        else {
            return;
        };
        if w == 0 || h == 0 || d == 0 {
            return;
        }
        let Some(mut data) = raw_rgba else {
            return;
        };
        Self::apply_base_swizzle_in_place(base, &mut data);
        if self.core.used_tex.contains(&tex) {
            self.core.submit();
        }
        self.core.emit_bytes(
            Op::WriteTexture,
            &[tex, level, layer, x, y, w, h, d, w.saturating_mul(4), h],
            &data,
        );
        self.core.count_write(data.len());
    }

    /// OpenGL 1.2 spec 3.8.2 / Mesa: main/teximage.c _mesa_TexSubImage3D.
    #[allow(clippy::too_many_arguments)]
    pub fn tex_sub_image_3d(
        &mut self,
        mem: &runtime::Memory,
        target: u32,
        level: u32,
        x: u32,
        y: u32,
        z: u32,
        w: u32,
        h: u32,
        d: u32,
        format: u32,
        ty: u32,
        pixels: u32,
    ) {
        let Some((tex, base, layer)) = self.validate_sub_image_3d(target, level, x, y, z, w, h, d)
        else {
            return;
        };
        if pixels == 0 || w == 0 || h == 0 || d == 0 {
            return;
        }
        let Some(rows_total) = h.checked_mul(d) else {
            self.set_error(0x0501);
            return;
        };
        let Some(data) = self.unpack_rgba(mem, pixels, w, rows_total, format, ty, base) else {
            return;
        };
        if self.core.used_tex.contains(&tex) {
            self.core.submit();
        }
        self.core.emit_bytes(
            Op::WriteTexture,
            &[tex, level, layer, x, y, w, h, d, w.saturating_mul(4), h],
            &data,
        );
        self.core.count_write(data.len());
    }

    /// glCompressedTexImage2DARB from already-copied compressed bytes (for display-list replay).
    #[allow(clippy::too_many_arguments)]
    pub fn compressed_tex_image_bytes(
        &mut self,
        target: u32,
        level: u32,
        internal: u32,
        w: u32,
        h: u32,
        src: Option<&[u8]>,
    ) {
        if self.bad_level(target, level) {
            return;
        }
        let (kind, conv) = match internal {
            e::DXT1_RGB | e::DXT1_RGBA => (1u8, Convert::Dxt1),
            e::DXT3 => (2, Convert::Dxt3),
            e::DXT5 => (3, Convert::Dxt5),
            f => {
                self.warn(format!("compressed format {f:#x}"));
                return;
            }
        };
        if w == 0 || h == 0 {
            return;
        }
        let Some(src) = src else {
            return;
        };
        let block = if kind == 1 { 8 } else { 16 };
        let pitch = (w.div_ceil(4).saturating_mul(block)) as usize;
        // BC needs level 0 in whole blocks; small levels of a block texture stay BC.
        let (lw0, lh0) = (w << level.min(31), h << level.min(31));
        if self.bc && lw0 % 4 == 0 && lh0 % 4 == 0 {
            self.define_level(
                target,
                level,
                internal,
                Storage::Bc(kind),
                w,
                h,
                1,
                Some(src),
            );
        } else {
            let mut rgba = format::decode_dxt(src, pitch, w, h, conv);
            if internal == e::DXT1_RGB {
                for p in rgba.chunks_exact_mut(4) {
                    if let Some(a) = p.get_mut(3) {
                        *a = 255;
                    }
                }
            }
            self.define_level(
                target,
                level,
                internal,
                Storage::Rgba8,
                w,
                h,
                1,
                Some(&rgba),
            );
        }
    }

    /// glCompressedTexImage2DARB: S3TC blocks as BC (when the device has them), else decoded.
    #[allow(clippy::too_many_arguments)]
    pub fn compressed_tex_image(
        &mut self,
        mem: &runtime::Memory,
        target: u32,
        level: u32,
        internal: u32,
        w: u32,
        h: u32,
        size: u32,
        data: u32,
    ) {
        if self.bad_level(target, level) {
            return;
        }
        if w == 0 || h == 0 {
            return;
        }
        // (As unpack_rgba_raw: client data past the guest memory faults in Mesa; nothing defined.)
        let Some(src) = crate::guest::user_bytes(mem, data, size as usize).map(|b| b.to_vec())
        else {
            crate::guest::bad_pointer("glCompressedTexImage2D", data);
            return;
        };
        self.compressed_tex_image_bytes(target, level, internal, w, h, Some(&src));
    }

    /// glCopyTexImage2D / glCopyTexSubImage2D: from the back buffer (GL window coordinates,
    /// which are the target's rows here).
    #[allow(clippy::too_many_arguments)]
    pub fn copy_tex(
        &mut self,
        target: u32,
        level: u32,
        internal: Option<u32>,
        xoff: u32,
        yoff: u32,
        x: i32,
        y: i32,
        w: u32,
        h: u32,
    ) {
        if self.bad_level(target, level) {
            return;
        }
        if let Some(internal) = internal {
            // GL 1.1 spec 3.8.2: glCopyTexImage2D forbids legacy 1..=4 component counts.
            if (1..=4).contains(&internal) {
                self.set_error(0x0500); // GL_INVALID_ENUM
                return;
            }
            self.define_level(target, level, internal, Storage::Rgba8, w, h, 1, None);
            // The whole level is copied.
            let (slot, name, face) = self.bound_target(target);
            if let Some(t) = self.texture_mut(slot, name)
                && let Some(def) = t.defined.get_mut(face)
            {
                *def |= 1 << level;
            }
        }
        let (slot, name, face) = self.bound_target(target);
        let Some(t) = self.texture(slot, name) else {
            return;
        };
        let (Some((tex, _)), Storage::Rgba8) = (t.gpu, t.storage) else {
            return;
        };
        let layer = if t.target == e::TEXTURE_CUBE_MAP {
            face as u32
        } else {
            0
        };
        // Inside both: source pixels left of or below the framebuffer aren't copied, and the
        // destination moves past them by as much.
        let (x0, y0) = (x.max(0) as u32, y.max(0) as u32);
        let (sx, sy) = (x.min(0).unsigned_abs(), y.min(0).unsigned_abs());
        let (dx, dy) = (xoff.saturating_add(sx), yoff.saturating_add(sy));
        let (w, h) = (w.saturating_sub(sx), h.saturating_sub(sy));
        let w = w
            .min(self.w.saturating_sub(x0))
            .min(((t.w >> level).max(1)).saturating_sub(dx));
        let h = h
            .min(self.h.saturating_sub(y0))
            .min(((t.h >> level).max(1)).saturating_sub(dy));
        if w == 0 || h == 0 {
            return;
        }
        self.core.flush_run();
        self.core.emit(
            Op::CopyTexture,
            &[self.back.0, 0, 0, x0, y0, tex, level, layer, dx, dy, w, h],
        );
        self.core.used_tex.insert(tex);
    }

    pub fn tex_border_color(&mut self, target: u32, color: [f32; 4]) {
        if !matches!(
            target,
            0x0DE0 | e::TEXTURE_2D | e::TEXTURE_3D | e::TEXTURE_CUBE_MAP
        ) {
            self.set_error(0x0500); // GL_INVALID_ENUM
            return;
        }
        if color != [0.0; 4] {
            crate::faked::faked!(
                "gl",
                "glTexParameter GL_TEXTURE_BORDER_COLOR: stored for glGetTexParameter, not applied in sampling"
            );
        }
        let (slot, name, _) = self.bound_target(target);
        if let Some(t) = self.texture_mut(slot, name) {
            t.border_color = color;
        }
    }

    pub fn tex_parameter(&mut self, target: u32, pname: u32, v: f32) {
        if !matches!(
            target,
            0x0DE0 | e::TEXTURE_2D | e::TEXTURE_3D | e::TEXTURE_CUBE_MAP
        ) {
            self.set_error(0x0500); // GL_INVALID_ENUM
            return;
        }
        let (slot, name, _) = self.bound_target(target);
        let Some(t) = self.texture_mut(slot, name) else {
            return;
        };
        match pname {
            0x2801 => t.min = v as u32,
            0x2800 => t.mag = v as u32,
            0x2802 => t.wrap[0] = v as u32,
            0x2803 => t.wrap[1] = v as u32,
            0x8072 => t.wrap[2] = v as u32,
            0x84FE => t.aniso = v, // TEXTURE_MAX_ANISOTROPY_EXT
            0x813A => {
                if v != -1000.0 {
                    crate::faked::faked!(
                        "gl",
                        "glTexParameter GL_TEXTURE_MIN_LOD: stored for glGetTexParameter, not applied in sampling"
                    );
                }
                t.min_lod = v;
            }
            0x813B => {
                if v != 1000.0 {
                    crate::faked::faked!(
                        "gl",
                        "glTexParameter GL_TEXTURE_MAX_LOD: stored for glGetTexParameter, not applied in sampling"
                    );
                }
                t.max_lod = v;
            }
            0x813C => {
                let lv = v.max(0.0) as u32;
                if lv != 0 {
                    crate::faked::faked!(
                        "gl",
                        "glTexParameter GL_TEXTURE_BASE_LEVEL: stored for glGetTexParameter, not applied in sampling"
                    );
                }
                t.base_level = lv;
            }
            0x813D => {
                // GL_TEXTURE_MAX_LEVEL is applied to sampler lodMax in draw.rs (DD4).
                t.max_level = v.max(0.0) as u32;
            }
            0x8191 => {
                let on = v != 0.0;
                if on {
                    crate::faked::faked!(
                        "gl",
                        "glTexParameter GL_GENERATE_MIPMAP: stored for glGetTexParameter, mipmaps not generated"
                    );
                }
                t.generate_mipmap = on;
            }
            0x8501 => {
                if v != 0.0 {
                    crate::faked::faked!(
                        "gl",
                        "glTexParameter GL_TEXTURE_LOD_BIAS: stored for glGetTexParameter, not applied in sampling"
                    );
                }
                t.lod_bias = v;
            }
            0x884B => {
                let m = v as u32;
                if m != 0x1909 {
                    crate::faked::faked!(
                        "gl",
                        "glTexParameter GL_DEPTH_TEXTURE_MODE: stored for glGetTexParameter, not applied in sampling"
                    );
                }
                t.depth_texture_mode = m;
            }
            0x884C => {
                let m = v as u32;
                if m != 0 {
                    crate::faked::faked!(
                        "gl",
                        "glTexParameter GL_TEXTURE_COMPARE_MODE: stored for glGetTexParameter, not applied in sampling"
                    );
                }
                t.compare_mode = m;
            }
            0x884D => {
                let f = v as u32;
                if f != 0x0203 {
                    crate::faked::faked!(
                        "gl",
                        "glTexParameter GL_TEXTURE_COMPARE_FUNC: stored for glGetTexParameter, not applied in sampling"
                    );
                }
                t.compare_func = f;
            }
            0x8066 => t.priority = v.clamp(0.0, 1.0),
            _ => self.set_error(0x0500), // GL_INVALID_ENUM (Y8)
        }
    }

    /// Push server attribute groups onto the compat stack (GL 1.5 spec 6.1.15; Mesa `main/attrib.c`).
    pub fn push_attrib(&mut self, mask: u32, list_base: u32) {
        if self.st.attrib_stack.len() >= attrib::MAX_ATTRIB_STACK_DEPTH {
            self.set_error(0x0503); // GL_STACK_OVERFLOW
            return;
        }
        let textures = &self.textures;
        let defaults = &self.default_textures;
        let saved = attrib::SavedAttrib::capture(&self.st, mask, list_base, |slot, name| {
            let t = if name == 0 {
                defaults.get(slot)
            } else {
                textures.get(&name)
            };
            t.map_or_else(TexParams::default, Texture::params)
        });
        self.st.attrib_stack.push(saved);
    }

    /// Pop server attribute groups from the compat stack (GL 1.5 spec 6.1.15; Mesa `main/attrib.c`).
    pub fn pop_attrib(&mut self) -> Option<u32> {
        let Some(saved) = self.st.attrib_stack.pop() else {
            self.set_error(0x0504); // GL_STACK_UNDERFLOW
            return None;
        };
        let textures = &mut self.textures;
        let defaults = &mut self.default_textures;
        saved.restore(&mut self.st, |slot, name, p| {
            let t = if name == 0 {
                defaults.get_mut(slot)
            } else {
                textures.get_mut(&name)
            };
            if let Some(t) = t {
                t.set_params(p);
            }
        })
    }

    /// OpenGL 1.5 `glGetTexParameterfv`/`iv` (GL 1.5 spec 6.1.3, table 6.14;
    /// Mesa `main/texparam.c` `get_tex_parameterfv`). Returns `None` after setting
    /// `GL_INVALID_ENUM` for an invalid target or pname.
    pub fn get_tex_parameter(&mut self, target: u32, pname: u32) -> Option<Vec<f32>> {
        if !matches!(
            target,
            0x0DE0 | e::TEXTURE_2D | e::TEXTURE_3D | e::TEXTURE_CUBE_MAP
        ) {
            self.set_error(0x0500); // GL_INVALID_ENUM
            return None;
        }
        let (slot, name, _) = self.bound_target(target);
        let default = Texture::new();
        let t = self.texture(slot, name).unwrap_or(&default);
        let vals = match pname {
            0x1004 => t.border_color.to_vec(),   // GL_TEXTURE_BORDER_COLOR
            0x2800 => vec![t.mag as f32],        // GL_TEXTURE_MAG_FILTER
            0x2801 => vec![t.min as f32],        // GL_TEXTURE_MIN_FILTER
            0x2802 => vec![t.wrap[0] as f32],    // GL_TEXTURE_WRAP_S
            0x2803 => vec![t.wrap[1] as f32],    // GL_TEXTURE_WRAP_T
            0x8072 => vec![t.wrap[2] as f32],    // GL_TEXTURE_WRAP_R
            0x8066 => vec![t.priority],          // GL_TEXTURE_PRIORITY
            0x8067 => vec![1.0],                 // GL_TEXTURE_RESIDENT
            0x813A => vec![t.min_lod],           // GL_TEXTURE_MIN_LOD
            0x813B => vec![t.max_lod],           // GL_TEXTURE_MAX_LOD
            0x813C => vec![t.base_level as f32], // GL_TEXTURE_BASE_LEVEL
            0x813D => vec![t.max_level as f32],  // GL_TEXTURE_MAX_LEVEL
            0x8191 => vec![i32::from(t.generate_mipmap) as f32], // GL_GENERATE_MIPMAP
            0x84FE => vec![t.aniso],             // GL_TEXTURE_MAX_ANISOTROPY_EXT
            0x8501 => vec![t.lod_bias],          // GL_TEXTURE_LOD_BIAS
            0x884B => vec![t.depth_texture_mode as f32], // GL_DEPTH_TEXTURE_MODE
            0x884C => vec![t.compare_mode as f32], // GL_TEXTURE_COMPARE_MODE
            0x884D => vec![t.compare_func as f32], // GL_TEXTURE_COMPARE_FUNC
            _ => {
                self.set_error(0x0500); // GL_INVALID_ENUM
                return None;
            }
        };
        Some(vals)
    }

    // ---- Buffers.

    /// OpenGL 1.5 spec 2.9 / Mesa: main/bufferobj.c _mesa_BindBuffer.
    pub fn bind_buffer(&mut self, target: u32, buffer: u32) {
        self.note_bound(buffer);
        if buffer != 0 {
            self.buffers.entry(buffer).or_insert_with(|| Buffer {
                data: Vec::new(),
                gpu: None,
                gpu_size: 0,
                dirty: None,
                mapped: None,
            });
        }
        if target == 0x8893 {
            self.st.element_buffer = buffer;
        } else {
            self.st.array_buffer = buffer;
        }
    }

    /// A mapped buffer is unmapped, what was written to the old copy dropped
    /// (GL_ARB_vertex_buffer_object, BufferDataARB).
    pub fn buffer_data(&mut self, ctx: &mut runtime::Context, target: u32, size: u32, data: u32) {
        let name = self.st.buffer_binding(target);
        if name == 0 {
            return;
        }
        // Mesa copies the client's data with memcpy, which faults past the guest memory: here
        // the buffer is left as it was (guest::bad_pointer).
        let src = match data {
            0 => None,
            _ => match crate::guest::user_bytes(&ctx.memory, data, size as usize) {
                Some(src) => Some(src),
                None => {
                    crate::guest::bad_pointer("glBufferData", data);
                    return;
                }
            },
        };
        let b = self.buffers.entry(name).or_insert_with(|| Buffer {
            data: Vec::new(),
            gpu: None,
            gpu_size: 0,
            dirty: None,
            mapped: None,
        });
        b.data.clear();
        match src {
            Some(src) => b.data.extend_from_slice(src),
            None => b.data.resize(size as usize, 0),
        }
        b.dirty = Some((0, size));
        // After the new contents are copied: the program may have given the mapping as `data`.
        if let Some(p) = b.mapped.take() {
            free_mapping(ctx, p);
        }
    }

    pub fn buffer_sub_data(
        &mut self,
        mem: &runtime::Memory,
        target: u32,
        offset: u32,
        size: u32,
        data: u32,
    ) {
        let name = self.st.buffer_binding(target);
        let Some(b) = self.buffers.get_mut(&name) else {
            return;
        };
        // A range past the buffer (or offset + size past 2^32): GL_INVALID_VALUE (ARB_vertex_
        // buffer_object; Mesa: main/bufferobj.c buffer_object_subdata_range_good).
        let Some(end) = offset
            .checked_add(size)
            .map(|e| e as usize)
            .filter(|&e| e <= b.data.len())
        else {
            return self.set_error(0x0501);
        };
        if data == 0 {
            return;
        }
        // (As glBufferData: client data past the guest memory, nothing written.)
        let Some(src) = crate::guest::user_bytes(mem, data, size as usize) else {
            crate::guest::bad_pointer("glBufferSubData", data);
            return;
        };
        // (offset..end is inside the buffer, checked above; equal lengths, so the loop is a
        // memcpy.)
        if let Some(dst) = b.data.get_mut(offset as usize..end) {
            for (d, s) in dst.iter_mut().zip(src) {
                *d = *s;
            }
        }
        b.dirty = Some(match b.dirty {
            Some((a, z)) => (a.min(offset), z.max(end as u32)),
            None => (offset, end as u32),
        });
    }

    pub fn delete_buffer(&mut self, ctx: &mut runtime::Context, name: u32) {
        if let Some(b) = self.buffers.remove(&name) {
            // Deleting a mapped buffer unmaps it.
            if let Some(p) = b.mapped {
                free_mapping(ctx, p);
            }
            if let Some(h) = b.gpu {
                self.core.emit(Op::Destroy, &[h]);
            }
        }
        let st = &mut self.st;
        if st.array_buffer == name {
            st.array_buffer = 0;
        }
        if st.element_buffer == name {
            st.element_buffer = 0;
        }
    }

    /// glMapBufferARB: a guest copy of the buffer, written back at glUnmapBufferARB.
    pub fn map_buffer(&mut self, ctx: &mut runtime::Context, target: u32) -> u32 {
        let name = self.st.buffer_binding(target);
        let Some(b) = self.buffers.get_mut(&name) else {
            return 0;
        };
        if let Some(p) = b.mapped {
            return p;
        }
        let n = b.data.len().max(4) as u32;
        // A copy the heap can't give (it panicked): NULL with GL_OUT_OF_MEMORY, as a GL that
        // can't map the buffer.
        let Some(p) = crate::kernel32::lock()
            .process_heap
            .try_alloc(&mut ctx.memory, n)
        else {
            self.set_error(0x0505); // OUT_OF_MEMORY
            return 0;
        };
        // (The heap's block is guest memory: one outside it is a heap bug.)
        if !crate::guest::write_bytes(&mut ctx.memory, p, &b.data) {
            log::error!("glMapBuffer: copy {p:#x} isn't guest memory");
            crate::kernel32::lock()
                .process_heap
                .free(&mut ctx.memory, p);
            self.set_error(0x0505);
            return 0;
        }
        b.mapped = Some(p);
        p
    }

    /// glGetBufferPointerv: what map_buffer handed out for the buffer bound to `target`, 0
    /// while it isn't mapped. None after an error, recorded (GL_ARB_vertex_buffer_object).
    pub fn buffer_map_pointer(&mut self, target: u32, pname: u32) -> Option<u32> {
        // ARRAY_BUFFER, ELEMENT_ARRAY_BUFFER (GL 1.5's buffer targets), BUFFER_MAP_POINTER.
        if !matches!(target, 0x8892 | 0x8893) || pname != 0x88BD {
            self.set_error(0x0500); // GL_INVALID_ENUM
            return None;
        }
        let name = self.st.buffer_binding(target);
        let Some(b) = self.buffers.get(&name) else {
            self.set_error(0x0502); // GL_INVALID_OPERATION: no buffer bound
            return None;
        };
        Some(b.mapped.unwrap_or(0))
    }

    pub fn unmap_buffer(&mut self, ctx: &mut runtime::Context, target: u32) -> bool {
        let name = self.st.buffer_binding(target);
        // No buffer bound, or one that isn't mapped: GL_INVALID_OPERATION.
        let Some(b) = self.buffers.get_mut(&name) else {
            self.set_error(0x0502);
            return false;
        };
        let Some(p) = b.mapped.take() else {
            self.set_error(0x0502);
            return false;
        };
        let n = b.data.len();
        // (The mapped copy is map_buffer's heap block: one outside the guest memory is a heap
        // bug, and the buffer keeps its data.)
        match crate::guest::bytes(&ctx.memory, p, n) {
            Some(src) => {
                for (d, s) in b.data.iter_mut().zip(src) {
                    *d = *s;
                }
            }
            None => log::error!("glUnmapBuffer: copy {p:#x} isn't guest memory"),
        }
        b.dirty = Some((0, n as u32));
        free_mapping(ctx, p);
        true
    }

    pub fn get_buffer_sub_data(
        &mut self,
        mem: &mut runtime::Memory,
        target: u32,
        offset: u32,
        size: u32,
        out: u32,
    ) {
        let name = self.st.buffer_binding(target);
        let range = self.buffers.get(&name).map(|b| {
            offset
                .checked_add(size)
                .map(|e| e as usize)
                .filter(|&e| e <= b.data.len())
        });
        // A range past the buffer: GL_INVALID_VALUE, nothing written (Mesa:
        // buffer_object_subdata_range_good).
        if let Some(None) = range {
            return self.set_error(0x0501);
        }
        if let (Some(b), Some(Some(end))) = (self.buffers.get(&name), range) {
            let Some(src) = b.data.get(offset as usize..end) else {
                return;
            };
            // Mesa copies into the client's memory with memcpy, which faults past the guest
            // memory: here nothing is written (guest::bad_pointer).
            if !crate::guest::write_user(mem, out, src) {
                crate::guest::bad_pointer("glGetBufferSubData", out);
            }
        }
    }

    pub fn buffer_size(&self, target: u32) -> u32 {
        let name = self.st.buffer_binding(target);
        self.buffers.get(&name).map_or(0, |b| b.data.len() as u32)
    }

    /// The GPU copy of buffer `name`, written where it changed; a write over what draws since
    /// the last submit read submits first (writes land before the submit's draws run).
    fn gpu_buffer(&mut self, name: u32) -> Option<H> {
        let b = self.buffers.get_mut(&name)?;
        let size = (b.data.len() as u32).div_ceil(4) * 4;
        if b.gpu.is_none() || b.gpu_size < size {
            if let Some(h) = b.gpu.take() {
                self.core.emit(Op::Destroy, &[h]);
            }
            let h = self.core.rec.create(
                K::Buffer,
                &format!(
                    r#"{{"size":{},"usage":{},"label":"gl buffer {name}"}}"#,
                    size.max(4),
                    BUF_VERTEX | BUF_INDEX | BUF_COPY_DST
                ),
            );
            let b = self.buffers.get_mut(&name).unwrap();
            b.gpu = Some(h);
            b.gpu_size = size.max(4);
            b.dirty = Some((0, b.data.len() as u32));
        }
        let b = self.buffers.get_mut(&name).unwrap();
        let h = b.gpu.unwrap();
        if let Some((a, z)) = b.dirty.take() {
            let a = a & !3;
            let z = (z.div_ceil(4) * 4).min(b.data.len() as u32 & !3);
            if z > a {
                let hazard = self
                    .core
                    .drawn
                    .get(&h)
                    .is_some_and(|r| r.iter().any(|&(x, y)| x < z && a < y));
                if hazard {
                    self.core.submit();
                    if let Some(s) = self.core.stats.as_mut() {
                        s.hazard_submits += 1;
                    }
                }
                let b = &self.buffers[&name];
                let bytes = b.data[a as usize..z as usize].to_vec();
                self.core.emit_bytes(Op::WriteBuffer, &[h, a], &bytes);
                self.core.count_write(bytes.len());
            }
            // An unaligned tail: the whole buffer's last words.
            let b = &self.buffers[&name];
            let len = b.data.len() as u32;
            if len % 4 != 0 {
                let mut tail = b.data[(len & !3) as usize..].to_vec();
                tail.resize(4, 0);
                self.core.emit_bytes(Op::WriteBuffer, &[h, len & !3], &tail);
            }
        }
        Some(h)
    }

    // ---- Programs.

    pub fn program_string(&mut self, target: u32, text: &str) {
        let name = if target == e::VERTEX_PROGRAM {
            self.st.vp
        } else {
            self.st.fp
        };
        let p = self.programs.entry(name).or_insert_with(|| Prog {
            target,
            parsed: None,
            version: 0,
            local: vec![[0.0; 4]; 256],
        });
        p.target = target;
        self.prog_versions += 1;
        p.version = self.prog_versions;
        match arb::parse(text) {
            Ok(prog) => {
                let want = if target == e::VERTEX_PROGRAM {
                    Stage::Vertex
                } else {
                    Stage::Pixel
                };
                if prog.shader.version.stage != want {
                    p.parsed = None;
                    self.prog_error = (0, "program for the wrong target".into());
                    self.set_error(0x0502);
                } else {
                    p.parsed = Some(prog);
                    self.prog_error = (-1, String::new());
                }
            }
            Err(e) => {
                p.parsed = None;
                let first = text.lines().nth(1).unwrap_or("").trim().to_string();
                log::warn!("OpenGL: ARB program not translated: {e} ({first})");
                self.prog_error = (0, e);
                self.set_error(0x0502);
            }
        }
    }

    pub fn program_local(&mut self, target: u32, index: u32, v: [f32; 4]) {
        let name = if target == e::VERTEX_PROGRAM {
            self.st.vp
        } else {
            self.st.fp
        };
        let p = self.programs.entry(name).or_insert_with(|| Prog {
            target,
            parsed: None,
            version: 0,
            local: vec![[0.0; 4]; 256],
        });
        if let Some(l) = p.local.get_mut(index as usize) {
            *l = v;
        }
    }

    pub fn delete_program(&mut self, name: u32) {
        self.programs.remove(&name);
    }

    pub fn is_program(&self, name: u32) -> bool {
        self.programs.contains_key(&name)
    }

    // ---- Frames.

    /// Clear (glClear) the back buffer's planes, in the scissor box if the test is on.
    pub fn clear(&mut self, mask: u32) {
        let color_bits = self
            .st
            .color_mask
            .iter()
            .enumerate()
            .fold(0u8, |m, (i, &b)| m | (b as u8) << i);
        let clear_color = mask & 0x4000 != 0 && color_bits != 0;
        let clear_depth = mask & 0x100 != 0 && self.st.depth_mask;
        let smask = self.st.stencil[0].write_mask & 0xff;
        let clear_stencil = mask & 0x400 != 0 && smask != 0;
        if !clear_color && !clear_depth && !clear_stencil {
            return;
        }
        let sc = if self.st.scissor_test {
            let [x, y, w, h] = self.st.scissor;
            let x0 = x.clamp(0, self.w as i32) as u32;
            let y0 = y.clamp(0, self.h as i32) as u32;
            let x1 = x.saturating_add(w).clamp(x0 as i32, self.w as i32) as u32;
            let y1 = y.saturating_add(h).clamp(y0 as i32, self.h as i32) as u32;
            if x1 == x0 || y1 == y0 {
                return;
            }
            [x0, y0, x1 - x0, y1 - y0]
        } else {
            [0, 0, self.w, self.h]
        };
        let partial_color = clear_color && color_bits != 0xf;
        let partial_stencil = clear_stencil && smask != 0xff;
        if partial_color || partial_stencil {
            self.masked_clear(
                clear_color,
                clear_depth,
                clear_stencil,
                color_bits,
                smask,
                sc,
            );
            return;
        }
        let mut flags = 0;
        if clear_color {
            flags |= 1;
        }
        if clear_depth {
            flags |= 2;
        }
        if clear_stencil {
            flags |= 4;
        }
        self.bind_targets();
        let rect = if sc == [0, 0, self.w, self.h] {
            [0, 0, 0, 0]
        } else {
            sc
        };
        let c = self.st.clear_color;
        self.core.emit(
            Op::Clear,
            &[
                flags,
                c[0].to_bits(),
                c[1].to_bits(),
                c[2].to_bits(),
                c[3].to_bits(),
                self.st.clear_depth.clamp(0.0, 1.0).to_bits(),
                (self.st.clear_stencil & 0xff) as u32,
                rect[0],
                rect[1],
                rect[2],
                rect[3],
            ],
        );
    }

    fn bind_targets(&mut self) {
        let key = TargetsKey {
            colors: [self.back.1, 0, 0, 0],
            depth: self.depth.1,
            size: (self.w, self.h),
        };
        if self.core.cur.targets != Some(key) {
            self.core.emit(
                Op::Targets,
                &[self.w, self.h, self.back.1, 0, 0, 0, self.depth.1],
            );
            self.core.cur.targets = Some(key);
        }
    }

    /// SwapBuffers: the back buffer, flipped (GL's row 0 is the bottom), to the screen.
    pub fn swap(&mut self) {
        self.core.flush_data();
        let (w, h) = (self.w as i32, self.h as i32);
        self.core.emit(
            Op::Blit,
            &[
                self.back.1,
                self.present.1,
                0,
                h as u32,
                w as u32,
                0,
                0,
                0,
                w as u32,
                h as u32,
                0,
            ],
        );
        self.core
            .emit(Op::Present, &[self.present.1, self.w, self.h]);
        self.core.cur.targets = None;
        self.core.drawn.clear();
        self.core.used_tex.clear();
        self.core.count_frame();
        self.core.flush_run();
        self.core.rec.send(true);
        self.frames += 1;
    }

    /// glReadPixels of the back buffer `(0, 0, read_w, read_h)` as RGBA bytes, rows from the
    /// bottom (GL's order). Reading only up to `(c.x + c.w, c.y + c.h)` avoids copying the full
    /// framebuffer on 1x1 probes.
    pub fn read_back_rect(&mut self, read_w: u32, read_h: u32) -> Vec<u8> {
        let (rw, rh) = (read_w.min(self.w).max(1), read_h.min(self.h).max(1));
        let mut px = vec![0u8; (rw as usize).saturating_mul(rh as usize).saturating_mul(4)];
        self.core.submit();
        let ptr = self.core.rec.read_ptr(px.as_mut_ptr());
        self.core
            .emit(Op::ReadTexture, &[self.back.0, 0, 0, rw, rh, 4, ptr]);
        self.core.flush_run();
        self.core.rec.sync();
        px
    }

    pub fn size(&self) -> (u32, u32) {
        (self.w, self.h)
    }

    #[cfg(test)]
    pub(crate) fn bind_group_count(&self) -> usize {
        self.core.bind_groups.len()
    }

    #[cfg(test)]
    pub(crate) fn cur_viewport(&self) -> Option<[u32; 6]> {
        self.core.cur.viewport
    }

    /// A second live context at another size: what's drawn into follows the new size; the
    /// objects and state carry on (they're the live context's too).
    fn resize_targets(&mut self, w: u32, h: u32) {
        self.core.flush_run();
        if let Some(mut z) = self.zs.take() {
            z.drop_targets(&mut self.core);
            self.zs = Some(z);
        }
        for (t, v) in [self.back, self.depth, self.present] {
            self.core.emit(Op::Destroy, &[v]);
            self.core.emit(Op::Destroy, &[t]);
        }
        self.core.rec.call(Op::Canvas, &[w, h, 1]);
        [self.back, self.depth, self.present] = Front::targets(&mut self.core, w, h);
        self.core.cur.targets = None;
        (self.w, self.h) = (w, h);
        log::info!("OpenGL (compat on WebGPU): a second live context, drawn into at {w}x{h}");
    }

    /// A new context at w x h (id Tech 4 makes one for a throwaway window first, then the real
    /// one; vid_restart and resolution changes make another): it shares nothing with the old,
    /// so the old one's objects go. The recorder (its handles and its double buffer, which the
    /// page may still be reading) and what isn't per context (samplers, layouts, the dummy
    /// textures, group 0) carry on.
    fn reset(&mut self, w: u32, h: u32) {
        self.core.flush_run();
        let mut gone: Vec<H> = Vec::new();
        for t in self.textures.values().chain(self.default_textures.iter()) {
            if let Some((tex, view)) = t.gpu {
                gone.extend([view, tex]);
            }
        }
        gone.extend(self.buffers.values().filter_map(|b| b.gpu));
        gone.extend(self.core.bind_groups.drain().map(|(_, b)| b));
        gone.extend(self.pipelines.drain().map(|(_, p)| p));
        gone.extend(self.modules.drain().map(|(_, m)| m.h));
        if let Some((_, _, tex, view)) = self.pixels_tex.take() {
            gone.extend([view, tex]);
        }
        if let Some(z) = self.zs.take() {
            z.destroy(&mut self.core);
        }
        for (t, v) in [self.back, self.depth, self.present] {
            gone.extend([v, t]);
        }
        for h in gone {
            self.core.emit(Op::Destroy, &[h]);
        }
        self.textures.clear();
        self.default_textures = Self::make_default_textures();
        self.buffers.clear();
        self.programs.clear();
        self.core.cur = Default::default();
        self.core.drawn.clear();
        self.core.used_tex.clear();
        self.core.rec.call(Op::Canvas, &[w, h, 1]);
        [self.back, self.depth, self.present] = Front::targets(&mut self.core, w, h);
        (self.w, self.h) = (w, h);
        self.st = GlState::new(w, h);
        self.next_name = 1;
        self.bound_names.clear();
        self.error = 0;
        self.prog_error = (-1, String::new());
        self.imm = None;
        // K12/Y9: reset process-wide compat display lists when a fresh compat context replaces the old one.
        crate::opengl32::list::reset_compat();
        log::info!("OpenGL (compat on WebGPU): a new context at {w}x{h}");
    }

    /// glGetTexLevelParameteriv / glGetTexLevelParameterfv.
    pub fn level_parameter(&self, target: u32, level: u32, pname: u32) -> i32 {
        let (slot, name, _) = self.bound_target(target);
        let Some(t) = self.texture(slot, name) else {
            return 0;
        };
        if t.w == 0 || t.h == 0 || t.gpu.is_none() {
            return 0;
        }
        let (w, h, d) = (
            t.w.checked_shr(level).unwrap_or(0).max(1),
            t.h.checked_shr(level).unwrap_or(0).max(1),
            t.d.checked_shr(level).unwrap_or(0).max(1),
        );
        match pname {
            0x1000 => w as i32,
            0x1001 => h as i32,
            0x8071 => d as i32, // GL_TEXTURE_DEPTH
            0x1003 => match t.storage {
                Storage::Rgba8 => 0x8058, // RGBA8
                Storage::Bc(1) => e::DXT1_RGBA as i32,
                Storage::Bc(2) => e::DXT3 as i32,
                Storage::Bc(_) => e::DXT5 as i32,
            },
            0x86A1 => matches!(t.storage, Storage::Bc(_)) as i32,
            0x86A0 => match t.storage {
                Storage::Bc(k) => {
                    (w.div_ceil(4) * h.div_ceil(4) * if k == 1 { 8 } else { 16 }) as i32
                }
                Storage::Rgba8 => (w * h * 4) as i32,
            },
            _ => 0,
        }
    }
}

impl GlState {
    pub fn buffer_binding(&self, target: u32) -> u32 {
        match target {
            0x8893 => self.element_buffer,
            _ => self.array_buffer,
        }
    }

    /// Pixel unpack buffers aren't supported: uploads read guest memory.
    fn array_buffer_unpack(&self) -> u32 {
        0
    }
}

mod draw;
#[cfg(test)]
mod tests_blend_canon;
#[cfg(test)]
mod tests_blend_pipelines;
#[cfg(test)]
mod tests_default_texture;
