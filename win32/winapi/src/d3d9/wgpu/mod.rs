//! The Direct3D 9 device's WebGPU backend, in the browser: the page runs WebGPU (web/webgpu.ts)
//! from a command stream recorded here (rec.rs). Where the GL backend (backend.rs) turns the
//! device's state into GL calls per draw, this one turns it into a few encoder commands:
//!
//! - **Pipelines** per (vertex module, pixel module, vertex layout, topology, pipeline.rs's
//!   PipelineKey without the pass state, target formats), made once.
//! - **Constants**: every draw's vertex and pixel blocks go into one storage buffer per frame
//!   (written once, before the submit), and a header per draw (`HD`) holds their bases; a draw
//!   passes its header's index as firstInstance. A block equal to the last one of its stage is
//!   reused. Bind group 0 never changes; nothing per draw is set for constants.
//! - **Textures**: bind group 1 holds the pixel stage's textures and samplers, cached by
//!   content, its layout by the samplers' types.
//! - **Buffers**: a GPUBuffer per vertex and index buffer; locked ranges are uploaded when a draw
//!   reads them, DISCARD gives the buffer fresh storage (on the page). Draws use base vertices, so
//!   setVertexBuffer and setIndexBuffer repeat only when a buffer changes.
//! - User-pointer draws, system-memory buffers and triangle fans (which WebGPU lacks) go through
//!   a per-frame scratch buffer.
//!
//! Direct3D's orientation is WebGPU's: nothing is flipped (wgsl.rs).

mod rec;

use super::backend::{Backend, Draw, Element, Frame, decl_elements, fvf_elements, rs, ss, tss};
use super::ffp_wgsl;
use super::format::{self, fmt};
use super::glbackend as gl;
use super::pipeline::{self, PipelineKey};
use super::shader::{self, usage};
use super::{Kind, Object, State, ffp, glsl, wgsl};
use rec::{H, Kind as K, Op, Rec, json_str};
use runtime::Context;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;
use std::sync::Mutex;

pub struct WebGpu;

/// Bytes of the frame's constant blocks, headers and scratch data: past these a draw submits
/// what is recorded first (mid-frame).
const DATA_BYTES: u32 = 4 << 20;
const HD_BYTES: u32 = 1 << 20;
const SCRATCH_BYTES: u32 = 4 << 20;

const TEX_USAGE_COPY_SRC: u32 = 1;
const TEX_USAGE_COPY_DST: u32 = 2;
const TEX_USAGE_BINDING: u32 = 4;
const TEX_USAGE_RENDER: u32 = 16;

const BUF_COPY_DST: u32 = 8;
const BUF_INDEX: u32 = 16;
const BUF_VERTEX: u32 = 32;
const BUF_STORAGE: u32 = 128;

/// How a texture's texels go to WebGPU.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Upload {
    /// Direct3D's bytes as they are, rows at Direct3D's pitch (A8R8G8B8 as bgra8unorm, BC).
    Raw,
    /// format.rs's conversion (GL's layout); RGB results expanded to RGBA.
    Convert(format::GlFormat),
    /// Not uploaded (depth).
    None,
}

struct Tex {
    h: H,
    format: &'static str,
    upload: Upload,
    /// Texel (or 4x4 block) bytes; blocks: `block` is true.
    bpt: u32,
    block: bool,
    /// 0 2D, 1 cube, 2 volume.
    ty: u8,
    levels: u32,
    width: u32,
    height: u32,
    depth: u32,
    /// The sampled view (all levels).
    view: H,
    filterable: bool,
    /// A depth format (`stencil`: with stencil).
    is_depth: bool,
    stencil: bool,
    /// Shader fixup code (wgsl::fixup).
    fixup: u8,
    /// A layer of a 2D array shared with textures of its size, format and levels
    /// (THESEUS_D3D9_TEXARRAY=1): `h` and `view` are the array's, `base` the layer.
    arrayed: bool,
    base: u32,
}

/// The 2D arrays of one (width, height, format, levels) class (THESEUS_D3D9_TEXARRAY): chunks
/// of growing size (4, 8, ... 64 layers), each a texture and its array view, with its free layers.
#[derive(Default)]
struct ArrayClass {
    chunks: Vec<(H, H, u32, Vec<u32>)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum ModKey {
    Vs(u32, wgsl::VsKey),
    Ps(u32, glsl::PsKey),
    FfpVs(ffp::VsKey, ffp_wgsl::Inputs),
    FfpPs(ffp::PsKey),
}

struct Module {
    h: H,
    /// The stage's block size (vec4s) and layout.
    size: u32,
    layout: wgsl::Layout,
    /// Pixel modules: the samplers used and their texture types.
    samplers: u16,
    tex_types: [u8; 16],
    /// Translated vertex shaders: their input registers.
    inputs: Vec<(u8, u8, u8)>,
}

/// A vertex attribute as the pipeline sees it: (location, slot, WebGPU format, offset).
type Attr = (u8, u8, &'static str, u32);

#[derive(Clone, PartialEq, Eq, Hash)]
struct PipeKey {
    vs: H,
    ps: H,
    /// Per slot: (stride); attributes.
    strides: Vec<u32>,
    attrs: Vec<Attr>,
    topology: u8,
    strip_index: u8,
    state: PipelineKey,
    colors: [Option<&'static str>; 4],
    depth: Option<&'static str>,
    layout: H,
}

/// The pixel stage's textures as a bind group layout sees them: per sampler (slot, view
/// dimension 0 2D 1 cube 2 3D, filterable).
type Sig = Vec<(u8, u8, bool)>;

#[derive(Default, Clone, Copy, PartialEq)]
struct TargetsKey {
    colors: [H; 4],
    depth: H,
    size: (u32, u32),
}

/// What the page's pass has (so unchanged commands aren't sent). The page restores its own
/// copy after passes it breaks itself (copies, uploads of textures in use).
#[derive(Default)]
struct Cur {
    targets: Option<TargetsKey>,
    pipeline: H,
    bg1: H,
    vbs: [Option<(H, u32)>; 8],
    ib: Option<(H, u32, u32)>,
    viewport: Option<[u32; 6]>,
    scissor: Option<[u32; 4]>,
    stencil_ref: Option<u32>,
    blend: Option<u32>,
}

/// What draws must share to merge: the pass state they're drawn with.
#[derive(Clone, PartialEq)]
struct RunKey {
    targets: Option<TargetsKey>,
    pipeline: H,
    bg1: H,
    vbs: [Option<(H, u32)>; 8],
    ib: Option<(H, u32, u32)>,
    viewport: Option<[u32; 6]>,
    scissor: Option<[u32; 4]>,
    stencil_ref: Option<u32>,
    blend: Option<u32>,
}

/// Consecutive indexed triangle-list draws with the same state (THESEUS_D3D9_MERGE): drawn as
/// one, their indices made absolute (index + base vertex) in the frame's scratch buffer, and a
/// run header whose entries map each draw's first vertex to its header (wgsl::DID).
struct Run {
    key: RunKey,
    /// Per draw: (index count, first index, base vertex, first vertex, header).
    draws: Vec<(u32, u32, i32, u32, u32)>,
    indices: Vec<u32>,
    /// The draws' vertex ranges (first, last), sorted: draws merge while their ranges are
    /// disjoint, the header's entries sorted by first vertex for the vertex stage's search.
    ranges: Vec<(u32, u32)>,
}

#[derive(Default)]
struct Stats {
    frames: u32,
    draws: u64,
    pipelines: u64,
    bind_groups: u64,
    vbs: u64,
    ibs: u64,
    writes: u64,
    write_bytes: u64,
    data_bytes: u64,
    blocks_reused: u64,
    /// Draw calls made (merged runs count once) and draws merged into runs.
    calls: u64,
    merged: u64,
    /// Submits mid-frame for writes over what earlier draws read.
    hazard_submits: u64,
    /// Why a draw didn't join the run before it (THESEUS_D3D9_MERGE): not mergeable (topology,
    /// user pointers, ...), vertices not after the run's, and each RunKey field that differed.
    breaks: [u64; 11],
    since: u64,
}

pub struct Gpu {
    rec: Rec,
    bc: bool,
    data_buf: H,
    hd_buf: H,
    scratch_buf: H,
    bg0: H,
    bgl0: H,
    /// The frame's constant blocks, headers and scratch bytes since the last submit.
    data: Vec<[u32; 4]>,
    hd: Vec<[u32; 4]>,
    scratch: Vec<u8>,
    /// The last vertex and pixel blocks: (contents, base).
    last_vs: (Vec<[u32; 4]>, u32),
    last_ps: (Vec<[u32; 4]>, u32),
    textures: HashMap<u32, Tex>,
    /// Attachment views: (texture owner, level, layer) -> view.
    att_views: HashMap<(u32, u32, u32), H>,
    /// Depth surfaces standing in at another size: (depth owner, width, height) -> texture.
    depth_subst: HashMap<(u32, u32, u32), (H, H)>,
    samplers: HashMap<[u32; 8], H>,
    buffers: HashMap<u32, (H, u32)>,
    modules: HashMap<ModKey, Module>,
    pipelines: HashMap<PipeKey, H>,
    layouts: HashMap<Sig, (H, H)>,
    bind_groups: HashMap<(H, Vec<(H, H)>), H>,
    /// Dummy textures for samplers with nothing bound (2D, cube, 3D).
    dummies: [H; 4],
    decls: HashMap<u32, Vec<Element>>,
    vs_dcls: HashMap<u32, Vec<(u8, u8, u8)>>,
    palette: [[u8; 4]; 256],
    cur: Cur,
    warned: std::collections::HashSet<String>,
    stats: Option<Stats>,
    window: (u32, u32),
    /// THESEUS_D3D9_MERGE=1: merge runs of draws; the run being gathered.
    merge: bool,
    run: Option<Run>,
    /// The vertex stages' position fixup for the current viewport (apply_view, wgsl::FIXUP).
    posfix: [f32; 4],
    /// Per buffer, the byte ranges draws read since the last submit (sync_buffer).
    drawn: HashMap<H, Vec<(u32, u32)>>,
    /// Textures sampled or drawn into since the last submit: writing one submits first, here
    /// (the page would otherwise submit the draws before this frame's blocks are written).
    used_tex: HashSet<H>,
    /// The key of the run drawn last, while no other draw followed (the merge stats).
    last_run: Option<RunKey>,
    /// THESEUS_D3D9_TEXARRAY=1: 2D textures as layers of shared arrays, by class; and the bytes
    /// the arrays take against the bytes their used layers would (the stats' memory overhead).
    texarray: bool,
    arrays: HashMap<(u32, u32, &'static str, u32), ArrayClass>,
    array_bytes: (u64, u64),
    /// Owner -> (class, chunk index) of an arrayed texture, to free its layer.
    array_of: HashMap<u32, ((u32, u32, &'static str, u32), usize)>,
}

unsafe impl Send for Gpu {}

static GPU: Mutex<Option<Gpu>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut Gpu) -> R) -> Option<R> {
    let mut g = GPU.lock().unwrap();
    g.as_mut().map(f)
}

const CMP: [&str; 8] = [
    "never",
    "less",
    "equal",
    "less-equal",
    "greater",
    "not-equal",
    "greater-equal",
    "always",
];

fn cmp(f: u32) -> &'static str {
    CMP[(f.clamp(1, 8) - 1) as usize]
}

fn blend_factor(b: u32) -> &'static str {
    match b {
        1 => "zero",
        2 => "one",
        3 => "src",
        4 => "one-minus-src",
        5 => "src-alpha",
        6 => "one-minus-src-alpha",
        7 => "dst-alpha",
        8 => "one-minus-dst-alpha",
        9 => "dst",
        10 => "one-minus-dst",
        11 => "src-alpha-saturated",
        14 => "constant",
        15 => "one-minus-constant",
        _ => "one",
    }
}

fn blend_op(op: u32) -> &'static str {
    match op {
        2 => "subtract",
        3 => "reverse-subtract",
        4 => "min",
        5 => "max",
        _ => "add",
    }
}

fn stencil_op(op: u32) -> &'static str {
    match op {
        2 => "zero",
        3 => "replace",
        4 => "increment-clamp",
        5 => "decrement-clamp",
        6 => "invert",
        7 => "increment-wrap",
        8 => "decrement-wrap",
        _ => "keep",
    }
}

/// A D3DDECLTYPE as a WebGPU vertex format, and the WGSL kind it arrives as (wgsl::VsKey).
fn vertex_format(ty: u8) -> Option<(&'static str, u8)> {
    Some(match ty {
        0 => ("float32", 0),
        1 => ("float32x2", 0),
        2 => ("float32x3", 0),
        3 => ("float32x4", 0),
        4 => ("unorm8x4", 0),
        5 => ("uint8x4", 1),
        6 => ("sint16x2", 2),
        7 => ("sint16x4", 2),
        8 => ("unorm8x4", 0),
        9 => ("snorm16x2", 0),
        10 => ("snorm16x4", 0),
        11 => ("unorm16x2", 0),
        12 => ("unorm16x4", 0),
        15 => ("float16x2", 0),
        16 => ("float16x4", 0),
        _ => return None,
    })
}

/// A GL internal format (format.rs) as a WebGPU format, and whether it is filterable.
fn gl_to_wgpu(internal: u32) -> Option<(&'static str, bool)> {
    use format::*;
    Some(match internal {
        GL_RGBA8 | GL_RGB8 => ("rgba8unorm", true),
        GL_R8 => ("r8unorm", true),
        GL_RG8 => ("rg8unorm", true),
        GL_RGB10_A2 => ("rgb10a2unorm", true),
        GL_RGBA8_SNORM => ("rgba8snorm", true),
        GL_R16F => ("r16float", true),
        GL_RG16F => ("rg16float", true),
        GL_RGBA16F => ("rgba16float", true),
        GL_R32F => ("r32float", false),
        GL_RG32F => ("rg32float", false),
        GL_RGBA32F => ("rgba32float", false),
        GL_DEPTH_COMPONENT16 => ("depth16unorm", false),
        GL_DEPTH24_STENCIL8 => ("depth24plus-stencil8", false),
        GL_DEPTH_COMPONENT32F => ("depth32float", false),
        _ => return None,
    })
}

/// Whether blending works on a target format (32-bit floats need a feature).
fn blendable(f: &str) -> bool {
    !f.ends_with("32float")
}

impl Gpu {
    fn new(w: u32, h: u32) -> Gpu {
        let rec = Rec::new();
        let features = host::env_var("THESEUS_WEBGPU_FEATURES").unwrap_or_default();
        let bc = features.split(',').any(|f| f == "texture-compression-bc")
            && host::env_var("THESEUS_D3D9_DXT").as_deref() != Some("decode");
        log::info!(
            "d3d9: WebGPU backend, window {w}x{h}; DXT textures {}",
            if bc {
                "as BC blocks"
            } else {
                "decoded to RGBA8"
            }
        );
        rec.call(Op::Canvas, &[w, h, 1]);
        let bgl0 = rec.create(
            K::BindGroupLayout,
            r#"{"label":"d3d9 constants","entries":[[0,"storage",3],[1,"storage",3]]}"#,
        );
        let buf = |size: u32, usage: u32, label: &str| {
            rec.create(
                K::Buffer,
                &format!(r#"{{"size":{size},"usage":{usage},"label":"{label}"}}"#),
            )
        };
        let data_buf = buf(DATA_BYTES, BUF_STORAGE | BUF_COPY_DST, "d3d9 blocks");
        let hd_buf = buf(HD_BYTES, BUF_STORAGE | BUF_COPY_DST, "d3d9 headers");
        let scratch_buf = buf(
            SCRATCH_BYTES,
            BUF_VERTEX | BUF_INDEX | BUF_COPY_DST,
            "d3d9 scratch",
        );
        let bg0 = rec.create(
            K::BindGroup,
            &format!(r#"{{"layout":{bgl0},"entries":[[0,{data_buf}],[1,{hd_buf}]]}}"#),
        );
        // Group 0 (blocks and headers) never changes: set once, the page keeps it across passes.
        rec.call(Op::SetBindGroup, &[0, bg0]);
        let mut dummies = [0; 4];
        for (i, (dim, layers, vdim)) in [
            ("2d", 1, "2d"),
            ("2d", 6, "cube"),
            ("3d", 1, "3d"),
            ("2d", 1, "2d-array"),
        ]
        .into_iter()
        .enumerate()
        {
            let t = rec.create(
                K::Texture,
                &format!(
                    r#"{{"w":1,"h":1,"d":{layers},"levels":1,"format":"rgba8unorm","dim":"{dim}","usage":{},"label":"dummy"}}"#,
                    TEX_USAGE_BINDING | TEX_USAGE_COPY_DST
                ),
            );
            for l in 0..layers {
                rec.call_bytes(
                    Op::WriteTexture,
                    &[t, 0, l, 0, 0, 1, 1, 1, 4, 1],
                    &[0, 0, 0, 255],
                );
            }
            dummies[i] = rec.create(
                K::View,
                &format!(
                    r#"{{"tex":{t},"dim":"{vdim}","mip":0,"mips":1,"layer":0,"layers":{layers}}}"#
                ),
            );
        }
        Gpu {
            rec,
            bc,
            data_buf,
            hd_buf,
            scratch_buf,
            bg0,
            bgl0,
            data: Vec::new(),
            hd: Vec::new(),
            scratch: Vec::new(),
            last_vs: (Vec::new(), u32::MAX),
            last_ps: (Vec::new(), u32::MAX),
            textures: HashMap::new(),
            att_views: HashMap::new(),
            depth_subst: HashMap::new(),
            samplers: HashMap::new(),
            buffers: HashMap::new(),
            modules: HashMap::new(),
            pipelines: HashMap::new(),
            layouts: HashMap::new(),
            bind_groups: HashMap::new(),
            dummies,
            decls: HashMap::new(),
            vs_dcls: HashMap::new(),
            palette: [[255; 4]; 256],
            cur: Cur::default(),
            warned: Default::default(),
            stats: host::env_var("THESEUS_D3D9_STATS").map(|_| Stats {
                since: host::host().time_ns(),
                ..Default::default()
            }),
            window: (w, h),
            merge: host::env_var("THESEUS_D3D9_MERGE").is_some_and(|v| v == "1"),
            posfix: [1.0, 1.0, 0.0, 0.0],
            drawn: HashMap::new(),
            used_tex: HashSet::new(),
            last_run: None,
            texarray: host::env_var("THESEUS_D3D9_TEXARRAY").is_some_and(|v| v == "1"),
            arrays: HashMap::new(),
            array_bytes: (0, 0),
            array_of: HashMap::new(),
            run: None,
        }
    }

    /// Record a command; any but buffer writes draws the pending run first (they change what
    /// it would be drawn with, or how the page tracks what the frame uses).
    fn emit(&mut self, op: Op, args: &[u32]) {
        if !matches!(op, Op::WriteBuffer) {
            self.flush_run();
        }
        self.rec.call(op, args);
    }

    fn emit_bytes(&mut self, op: Op, args: &[u32], bytes: &[u8]) {
        if !matches!(op, Op::WriteBuffer) {
            self.flush_run();
        }
        self.rec.call_bytes(op, args, bytes);
    }

    /// Draw the pending run: one draw as it was, several as one.
    fn flush_run(&mut self) {
        let Some(r) = self.run.take() else {
            return;
        };
        self.last_run = Some(r.key.clone());
        if r.draws.len() == 1 {
            let (count, first, base, _, did) = r.draws[0];
            self.rec
                .call(Op::DrawIndexed, &[count, 1, first, base as u32, did]);
            if let Some(s) = self.stats.as_mut() {
                s.calls += 1;
            }
            return;
        }
        let bytes: &[u8] = unsafe {
            std::slice::from_raw_parts(r.indices.as_ptr() as *const u8, r.indices.len() * 4)
        };
        let Some(at) = self.scratch(bytes, 4) else {
            // No room: one by one.
            for &(count, first, base, _, did) in &r.draws {
                self.rec
                    .call(Op::DrawIndexed, &[count, 1, first, base as u32, did]);
            }
            return;
        };
        let sh = self.scratch_buf;
        self.rec.call(Op::SetIndexBuffer, &[sh, 1, at]);
        self.cur.ib = Some((sh, 1, at));
        let header = self.hd.len() as u32;
        self.hd.push([0, 0, r.draws.len() as u32, header + 1]);
        let mut entries: Vec<[u32; 4]> = r.draws.iter().map(|d| [d.3, d.4, 0, 0]).collect();
        entries.sort_unstable_by_key(|e| e[0]);
        self.hd.extend_from_slice(&entries);
        self.rec
            .call(Op::DrawIndexed, &[r.indices.len() as u32, 1, 0, 0, header]);
        // The draws that follow were set up with the run's index buffer (their set_ib saw it
        // bound): bind it again.
        if let Some(ib) = r.key.ib {
            self.rec.call(Op::SetIndexBuffer, &[ib.0, ib.1, ib.2]);
            self.cur.ib = Some(ib);
        }
        if let Some(s) = self.stats.as_mut() {
            s.calls += 1;
            s.merged += r.draws.len() as u64;
        }
    }

    fn warn_once(&mut self, msg: String) {
        if self.warned.len() < 200 && self.warned.insert(msg.clone()) {
            log::warn!("d3d9 (WebGPU): {msg}");
        }
    }

    /// Write the frame's blocks, headers and scratch bytes, before a submit.
    fn flush_data(&mut self) {
        self.flush_run();
        if !self.data.is_empty() {
            let n = {
                let bytes = words_bytes(&self.data);
                self.rec
                    .call_bytes(Op::WriteBuffer, &[self.data_buf, 0], bytes);
                bytes.len()
            };
            self.count_write(n);
            if let Some(s) = self.stats.as_mut() {
                s.data_bytes += n as u64;
            }
            self.data.clear();
        }
        if !self.hd.is_empty() {
            let n = {
                let bytes = words_bytes(&self.hd);
                self.rec
                    .call_bytes(Op::WriteBuffer, &[self.hd_buf, 0], bytes);
                bytes.len()
            };
            self.count_write(n);
            self.hd.clear();
        }
        if !self.scratch.is_empty() {
            let s = std::mem::take(&mut self.scratch);
            self.rec
                .call_bytes(Op::WriteBuffer, &[self.scratch_buf, 0], &s);
            self.count_write(s.len());
            self.scratch = s;
            self.scratch.clear();
        }
        self.last_vs.1 = u32::MAX;
        self.last_ps.1 = u32::MAX;
    }

    /// Submit what is recorded (mid-frame: the frame's buffers are full, or before a read-back).
    fn submit(&mut self) {
        self.drawn.clear();
        self.used_tex.clear();
        self.flush_data();
        self.emit(Op::Submit, &[]);
    }

    fn count_write(&mut self, n: usize) {
        if let Some(s) = self.stats.as_mut() {
            s.writes += 1;
            s.write_bytes += n as u64;
        }
    }

    // ---- Textures.

    /// The WebGPU texture of `owner` (texture, cube, volume texture or standalone surface), made
    /// on first use, with the levels written since uploaded.
    fn texture(&mut self, ctx: &Context, st: &mut State, owner: u32) -> Option<&Tex> {
        let o = st.objects.get(&owner)?.clone();
        if !self.textures.contains_key(&owner) {
            let t = self.make_texture(st, owner, &o)?;
            self.textures.insert(owner, t);
            // Contents written before the texture existed.
            let parts = if o.children.is_empty() {
                vec![owner]
            } else {
                o.children.clone()
            };
            for c in parts {
                if let Some(co) = st.objects.get_mut(&c)
                    && co.data != 0
                {
                    co.dirty = true;
                }
            }
        }
        let parts: Vec<u32> = if o.children.is_empty() {
            vec![owner]
        } else {
            o.children.clone()
        };
        for (i, part) in parts.iter().enumerate() {
            let Some(po) = st.objects.get_mut(part) else {
                continue;
            };
            if !po.dirty || po.data == 0 {
                continue;
            }
            po.dirty = false;
            let po = po.clone();
            self.upload_level(ctx, owner, i as u32, &po);
        }
        self.textures.get(&owner)
    }

    fn make_texture(&mut self, _st: &State, owner: u32, o: &Object) -> Option<Tex> {
        let (ty, levels) = match o.kind {
            Some(Kind::Texture) => (0, o.children.len() as u32),
            Some(Kind::CubeTexture) => (1, o.children.len() as u32 / 6),
            Some(Kind::VolumeTexture) => (2, o.children.len() as u32),
            _ => (0, 1),
        };
        let levels = levels.max(1);
        let render = o.usage & (super::D3DUSAGE_RENDERTARGET | super::D3DUSAGE_DEPTHSTENCIL) != 0
            || o.kind == Some(Kind::Surface);
        let whole_blocks = o.width % 4 == 0 && o.height % 4 == 0;
        let (format, upload, bpt, block, filterable, fixup, is_depth, stencil) = match o.format {
            fmt::A8R8G8B8 => ("bgra8unorm", Upload::Raw, 4, false, true, 0, false, false),
            fmt::X8R8G8B8 => ("bgra8unorm", Upload::Raw, 4, false, true, 6, false, false),
            f if self.bc
                && matches!(o.kind, Some(Kind::Texture | Kind::CubeTexture))
                && whole_blocks
                && format::gl_format_s3tc(f).is_some() =>
            {
                let (name, bytes) = match f {
                    fmt::DXT1 => ("bc1-rgba-unorm", 8),
                    fmt::DXT2 | fmt::DXT3 => ("bc2-rgba-unorm", 16),
                    _ => ("bc3-rgba-unorm", 16),
                };
                (name, Upload::Raw, bytes, true, true, 0, false, false)
            }
            _ => {
                let glf = gl::texture_format(o)
                    .unwrap_or_else(|| format::gl_format(fmt::A8R8G8B8).unwrap());
                let Some((name, filterable)) = gl_to_wgpu(glf.internal) else {
                    self.warn_once(format!("format {:#x} has no WebGPU format", o.format));
                    return None;
                };
                let bpt = if glf.internal == format::GL_RGB8 {
                    4
                } else {
                    glf.bytes
                };
                let upload = if glf.depth {
                    Upload::None
                } else {
                    Upload::Convert(glf)
                };
                (
                    name,
                    upload,
                    bpt,
                    false,
                    filterable,
                    glf.fixup.code(),
                    glf.depth,
                    glf.stencil,
                )
            }
        };
        let mut usage = TEX_USAGE_BINDING | TEX_USAGE_COPY_DST | TEX_USAGE_COPY_SRC;
        // Render targets, and anything that may become one (a swap chain's back buffer is owned by
        // the chain object; StretchRect may draw into a plain texture).
        let _ = render;
        if !block && format != "rgba8snorm" {
            usage |= TEX_USAGE_RENDER;
        }
        if self.texarray
            && ty == 0
            && o.kind == Some(Kind::Texture)
            && !render
            && !is_depth
            && o.usage & 0x200 == 0
        {
            // (Not D3DUSAGE_DYNAMIC: rewritten often, a layer would cost an array's sync.)
            let class = (o.width.max(1), o.height.max(1), format, levels);
            let (h, view, base, chunk) = self.array_layer(class, usage, bpt, block);
            self.array_of.insert(owner, (class, chunk));
            return Some(Tex {
                h,
                format,
                upload,
                bpt,
                block,
                ty,
                levels,
                width: o.width.max(1),
                height: o.height.max(1),
                depth: 1,
                view,
                filterable,
                is_depth,
                stencil,
                fixup,
                arrayed: true,
                base,
            });
        }
        let (dim, layers) = match ty {
            1 => ("2d", 6),
            2 => ("3d", o.depth.max(1)),
            _ => ("2d", 1),
        };
        let h = self.rec.create(
            K::Texture,
            &format!(
                r#"{{"w":{},"h":{},"d":{layers},"levels":{levels},"format":"{format}","dim":"{dim}","usage":{usage},"label":"d3d9 {owner:#x} fmt {:#x}"}}"#,
                o.width.max(1),
                o.height.max(1),
                o.format
            ),
        );
        let vdim = ["2d", "cube", "3d"][ty as usize];
        let aspect = if is_depth {
            ",\"aspect\":\"depth-only\""
        } else {
            ""
        };
        let vl = if ty == 1 { 6 } else { 1 };
        let view = self.rec.create(
            K::View,
            &format!(
                r#"{{"tex":{h},"dim":"{vdim}","mip":0,"mips":{levels},"layer":0,"layers":{vl}{aspect}}}"#
            ),
        );
        Some(Tex {
            h,
            format,
            upload,
            bpt,
            block,
            ty,
            levels,
            width: o.width.max(1),
            height: o.height.max(1),
            depth: o.depth.max(1),
            view,
            filterable: filterable && !is_depth,
            is_depth,
            stencil,
            fixup,
            arrayed: false,
            base: 0,
        })
    }

    /// A free layer of a 2D array of `class` (width, height, format, levels): (texture, view,
    /// layer, chunk index), a new chunk (twice the last's layers, up to 64) when all are taken.
    fn array_layer(
        &mut self,
        class: (u32, u32, &'static str, u32),
        usage: u32,
        bpt: u32,
        block: bool,
    ) -> (H, H, u32, usize) {
        let (w, h, format, levels) = class;
        let c = self.arrays.entry(class).or_default();
        if let Some(i) = c.chunks.iter().position(|ch| !ch.3.is_empty()) {
            let layer = c.chunks[i].3.pop().unwrap();
            let (t, v) = (c.chunks[i].0, c.chunks[i].1);
            self.array_bytes.1 += level_bytes(w, h, levels, bpt, block);
            return (t, v, layer, i);
        }
        // The first chunk: up to 4 layers, fewer for large textures (at most 1 MB of them, at
        // least 1); then twice the last, up to 64.
        let per = level_bytes(w, h, levels, bpt, block);
        let first = ((1u64 << 20) / per.max(1)).clamp(1, 4) as u32;
        let cap = c.chunks.last().map_or(first, |ch| (ch.2 * 2).min(64));
        let t = self.rec.create(
            K::Texture,
            &format!(
                r#"{{"w":{w},"h":{h},"d":{cap},"levels":{levels},"format":"{format}","dim":"2d","usage":{usage},"label":"d3d9 array {w}x{h} {format}"}}"#
            ),
        );
        let v = self.rec.create(
            K::View,
            &format!(
                r#"{{"tex":{t},"dim":"2d-array","mip":0,"mips":{levels},"layer":0,"layers":{cap}}}"#
            ),
        );
        let c = self.arrays.get_mut(&class).unwrap();
        c.chunks.push((t, v, cap, (1..cap).rev().collect()));
        self.array_bytes.0 += per * cap as u64;
        self.array_bytes.1 += per;
        (t, v, 0, c.chunks.len() - 1)
    }

    /// Upload part `i` of `owner` (a level, or a cube face's level) from guest memory.
    fn upload_level(&mut self, ctx: &Context, owner: u32, i: u32, po: &Object) {
        let t = &self.textures[&owner];
        let (h, upload, bpt, block, ty, levels) = (t.h, t.upload, t.bpt, t.block, t.ty, t.levels);
        if upload != Upload::None && self.used_tex.contains(&h) {
            if let Some(s) = self.stats.as_mut() {
                s.hazard_submits += 1;
            }
            self.submit();
        }
        let t = &self.textures[&owner];
        let (level, layer) = if ty == 1 {
            (i % levels, i / levels)
        } else {
            (i, t.base)
        };
        let (pitch, slice) = super::image_size(po.format, po.width, po.height);
        let (w, hgt) = (po.width.max(1), po.height.max(1));
        let depth = if ty == 2 { po.depth.max(1) } else { 1 };
        let mem = &ctx.memory;
        match upload {
            Upload::None => {}
            Upload::Raw if block => {
                let src = &mem[po.data..][..slice as usize];
                let (bw, bh) = (w.div_ceil(4), hgt.div_ceil(4));
                self.emit_bytes(
                    Op::WriteTexture,
                    &[h, level, layer, 0, 0, bw * 4, bh * 4, 1, pitch, bh],
                    src,
                );
                self.count_write(src.len());
            }
            Upload::Raw => {
                let src = &mem[po.data..][..(slice * depth) as usize];
                self.emit_bytes(
                    Op::WriteTexture,
                    &[h, level, layer, 0, 0, w, hgt, depth, pitch, hgt],
                    src,
                );
                self.count_write(src.len());
            }
            Upload::Convert(f) => {
                let mut all = Vec::new();
                for z in 0..depth {
                    let src = &mem[po.data + z * slice..][..slice as usize];
                    let px = format::convert(&f, src, pitch as usize, w, hgt, &self.palette);
                    if f.internal == format::GL_RGB8 {
                        for p in px.chunks_exact(3) {
                            all.extend_from_slice(&[p[0], p[1], p[2], 255]);
                        }
                    } else {
                        all.extend_from_slice(&px);
                    }
                }
                self.emit_bytes(
                    Op::WriteTexture,
                    &[h, level, layer, 0, 0, w, hgt, depth, w * bpt, hgt],
                    &all,
                );
                self.count_write(all.len());
            }
        }
    }

    /// The view drawing into a surface (a level, or a cube face's level), and its texture.
    fn attachment(&mut self, ctx: &Context, st: &mut State, surface: u32) -> Option<(H, u32)> {
        let (owner, target, level) = gl::surface_place(st, surface)?;
        let layer = target.saturating_sub(0x8515).min(5);
        let layer = if target >= 0x8515 { layer } else { 0 };
        let t = self.texture(ctx, st, owner)?;
        let th = t.h;
        let layer = layer + t.base;
        self.used_tex.insert(th);
        if let Some(&v) = self.att_views.get(&(owner, level, layer)) {
            return Some((v, owner));
        }
        let aspect = "";
        let v = self.rec.create(
            K::View,
            &format!(r#"{{"tex":{th},"dim":"2d","mip":{level},"mips":1,"layer":{layer},"layers":1{aspect}}}"#),
        );
        self.att_views.insert((owner, level, layer), v);
        Some((v, owner))
    }

    // ---- Passes.

    /// Point the pass at the device's render targets; returns their size and formats.
    fn targets(
        &mut self,
        ctx: &Context,
        st: &mut State,
        colors: [u32; 4],
        depth: u32,
    ) -> Option<(
        (u32, u32),
        [Option<&'static str>; 4],
        Option<&'static str>,
        [u32; 5],
    )> {
        let mut key = TargetsKey::default();
        let mut formats = [None; 4];
        let mut owners = [0u32; 5];
        let mut size = None;
        for (i, &c) in colors.iter().enumerate() {
            if c == 0 {
                continue;
            }
            let (v, owner) = self.attachment(ctx, st, c)?;
            let o = st.objects.get(&c)?;
            let sz = (o.width.max(1), o.height.max(1));
            if *size.get_or_insert(sz) != sz {
                continue;
            }
            key.colors[i] = v;
            formats[i] = Some(self.textures[&owner].format);
            owners[i] = owner;
        }
        let mut dformat = None;
        if depth != 0 {
            let o = st.objects.get(&depth)?.clone();
            let dsz = (o.width.max(1), o.height.max(1));
            let size = *size.get_or_insert(dsz);
            if let Some((v, owner)) = self.attachment(ctx, st, depth) {
                let f = self.textures[&owner].format;
                if dsz == size {
                    key.depth = v;
                } else {
                    // WebGPU wants every attachment the same size: a depth buffer of the
                    // targets' size stands in (its contents aren't shared).
                    let k = (owner, size.0, size.1);
                    let v = match self.depth_subst.get(&k) {
                        Some(&(_, v)) => v,
                        None => {
                            let t = self.rec.create(
                                K::Texture,
                                &format!(
                                    r#"{{"w":{},"h":{},"d":1,"levels":1,"format":"{f}","dim":"2d","usage":{},"label":"depth stand-in"}}"#,
                                    size.0,
                                    size.1,
                                    TEX_USAGE_RENDER
                                ),
                            );
                            let v = self.rec.create(
                                K::View,
                                &format!(r#"{{"tex":{t},"dim":"2d","mip":0,"mips":1,"layer":0,"layers":1}}"#),
                            );
                            self.depth_subst.insert(k, (t, v));
                            v
                        }
                    };
                    key.depth = v;
                }
                dformat = Some(f);
                owners[4] = owner;
            }
        }
        let size = size?;
        key.size = size;
        if self.cur.targets != Some(key) {
            self.emit(
                Op::Targets,
                &[
                    size.0,
                    size.1,
                    key.colors[0],
                    key.colors[1],
                    key.colors[2],
                    key.colors[3],
                    key.depth,
                ],
            );
            // The page sets its last pass state again in the new pass (webgpu.ts restore), so
            // what is known here still holds.
            self.cur.targets = Some(key);
        }
        Some((size, formats, dformat, owners))
    }

    fn apply_view(&mut self, st: &State, size: (u32, u32)) {
        let k = pipeline::view_key(st);
        let [x, y, w, h, minz, maxz] = k.viewport;
        // Inside the target (WebGPU refuses others).
        let (sw, sh) = size;
        let x = x.min(sw);
        let y = y.min(sh);
        let w = w.min(sw - x);
        let h = h.min(sh - y);
        let vp = [
            (x as f32).to_bits(),
            (y as f32).to_bits(),
            (w as f32).to_bits(),
            (h as f32).to_bits(),
            f32::from_bits(minz).clamp(0.0, 1.0).to_bits(),
            f32::from_bits(maxz).clamp(0.0, 1.0).to_bits(),
        ];
        // WebGPU's viewport must lie inside the target; Direct3D's may run past it (Blood Money
        // draws 640x360 targets with a 1280x720 viewport). The vertex stages map positions from
        // Direct3D's viewport to the one set (wgsl::FIXUP), with the half-pixel offset.
        let [fx, fy, fw, fh] =
            [k.viewport[0], k.viewport[1], k.viewport[2], k.viewport[3]].map(|v| v as f32);
        let (cw, ch) = (w.max(1) as f32, h.max(1) as f32);
        self.posfix = [
            fw.max(1.0) / cw,
            fh.max(1.0) / ch,
            (2.0 * (fx - x as f32) + fw.max(1.0) - cw + 1.0) / cw,
            (ch - fh.max(1.0) - 2.0 * (fy - y as f32) - 1.0) / ch,
        ];
        if self.cur.viewport != Some(vp) {
            self.emit(Op::Viewport, &vp);
            self.cur.viewport = Some(vp);
        }
        let sc = match k.scissor {
            Some([l, t, r, b]) => {
                let l = l.clamp(0, sw as i32) as u32;
                let t = t.clamp(0, sh as i32) as u32;
                let r = r.clamp(l as i32, sw as i32) as u32;
                let b = b.clamp(t as i32, sh as i32) as u32;
                [l, t, r - l, b - t]
            }
            None => [0, 0, sw, sh],
        };
        if self.cur.scissor != Some(sc) {
            self.emit(Op::Scissor, &sc);
            self.cur.scissor = Some(sc);
        }
    }

    // ---- Shaders.

    fn module(&mut self, st: &State, key: ModKey) -> Option<&Module> {
        if self.modules.contains_key(&key) {
            return self.modules.get(&key);
        }
        let (code, m) = match key {
            ModKey::Vs(obj, k) => {
                let sh = shader::parse(&shader::tokens(&st.objects.get(&obj)?.blob))
                    .map_err(|e| log::error!("d3d9: vertex shader {obj:#x}: {e}"))
                    .ok()?;
                let t = wgsl::vertex(&sh, k).ok()?;
                let size = t.layout.size;
                (
                    t.wgsl,
                    Module {
                        h: 0,
                        size,
                        layout: t.layout,
                        samplers: 0,
                        tex_types: [0; 16],
                        inputs: t.inputs,
                    },
                )
            }
            ModKey::Ps(obj, k) => {
                let sh = shader::parse(&shader::tokens(&st.objects.get(&obj)?.blob))
                    .map_err(|e| log::error!("d3d9: pixel shader {obj:#x}: {e}"))
                    .ok()?;
                let t = wgsl::pixel(&sh, k).ok()?;
                // Texture types as the translation saw them (shader model 2+: its dcls).
                let mut tex_types = k.tex_types;
                if tex_types == [0; 16] {
                    for i in &sh.ins {
                        if let (shader::op::DCL, Some(d), Some(dc)) = (i.op, i.dst, i.decl)
                            && d.reg.ty == shader::reg::SAMPLER
                        {
                            tex_types[d.reg.num as usize & 15] = match dc.texture_type {
                                3 => 1,
                                4 => 2,
                                _ => 0,
                            };
                        }
                    }
                }
                let size = t.layout.size;
                (
                    t.wgsl,
                    Module {
                        h: 0,
                        size,
                        layout: t.layout,
                        samplers: t.samplers,
                        tex_types,
                        inputs: Vec::new(),
                    },
                )
            }
            ModKey::FfpVs(k, inp) => {
                let (code, size) = ffp_wgsl::vertex(&k, &inp);
                (
                    code,
                    Module {
                        h: 0,
                        size,
                        layout: wgsl::Layout::default(),
                        samplers: 0,
                        tex_types: [0; 16],
                        inputs: Vec::new(),
                    },
                )
            }
            ModKey::FfpPs(k) => {
                let mut tex_types = [0; 16];
                for i in 0..k.count as usize {
                    tex_types[i] = k.stages[i].tex_type;
                }
                (
                    ffp_wgsl::fragment(&k),
                    Module {
                        h: 0,
                        size: ffp_wgsl::ps::SIZE,
                        layout: wgsl::Layout::default(),
                        samplers: ffp_wgsl::samplers(&k),
                        tex_types,
                        inputs: Vec::new(),
                    },
                )
            }
        };
        if let Some(dir) = host::env_var("THESEUS_WGSL_DUMP") {
            let _ = std::fs::write(format!("{dir}/{}.wgsl", self.modules.len()), &code);
        }
        let label = match key {
            ModKey::Vs(o, _) => format!("vs {o:#x}"),
            ModKey::Ps(o, _) => format!("ps {o:#x}"),
            ModKey::FfpVs(..) => "ffp vs".into(),
            ModKey::FfpPs(..) => "ffp ps".into(),
        };
        let h = self.rec.create(
            K::Shader,
            &format!(r#"{{"label":"{label}","code":{}}}"#, json_str(&code)),
        );
        self.modules.insert(key, Module { h, ..m });
        self.modules.get(&key)
    }

    /// The pipeline layout for a pixel stage's sampler signature (group 1's layout).
    fn layout(&mut self, sig: &Sig) -> (H, H) {
        if let Some(&l) = self.layouts.get(sig) {
            return l;
        }
        let bgl = if sig.is_empty() {
            0
        } else {
            let mut e = String::new();
            for &(slot, dim, filt) in sig {
                let vd = ["2d", "cube", "3d", "2d-array"][dim as usize];
                let st = if filt { "float" } else { "unfilterable-float" };
                let sm = if filt { "filtering" } else { "non-filtering" };
                if !e.is_empty() {
                    e.push(',');
                }
                let _ = write!(
                    e,
                    r#"[{},"texture",2,"{vd}","{st}"],[{},"sampler",2,"{sm}"]"#,
                    2 * slot,
                    2 * slot + 1
                );
            }
            self.rec.create(
                K::BindGroupLayout,
                &format!(r#"{{"label":"d3d9 textures","entries":[{e}]}}"#),
            )
        };
        let groups = if bgl == 0 {
            format!("[{}]", self.bgl0)
        } else {
            format!("[{},{bgl}]", self.bgl0)
        };
        let pl = self
            .rec
            .create(K::PipelineLayout, &format!(r#"{{"groups":{groups}}}"#));
        self.layouts.insert(sig.clone(), (bgl, pl));
        (bgl, pl)
    }

    fn pipeline(&mut self, k: PipeKey) -> H {
        if let Some(&p) = self.pipelines.get(&k) {
            return p;
        }
        let mut bufs = String::new();
        for (slot, stride) in k.strides.iter().enumerate() {
            let mut attrs = String::new();
            for a in k.attrs.iter().filter(|a| a.1 as usize == slot) {
                if !attrs.is_empty() {
                    attrs.push(',');
                }
                let _ = write!(attrs, r#"[{},"{}",{}]"#, a.0, a.2, a.3);
            }
            if !bufs.is_empty() {
                bufs.push(',');
            }
            let _ = write!(bufs, r#"{{"stride":{stride},"attrs":[{attrs}]}}"#);
        }
        let topo = [
            "point-list",
            "line-list",
            "line-strip",
            "triangle-list",
            "triangle-strip",
        ][k.topology as usize];
        let strip = match k.strip_index {
            1 => r#","strip":"uint16""#,
            2 => r#","strip":"uint32""#,
            _ => "",
        };
        let s = &k.state;
        // Direct3D's front faces are clockwise; WebGPU is told so (frontFace "cw").
        let cull = match s.cull {
            2 => "front",
            3 => "back",
            _ => "none",
        };
        let tri = k.topology >= 3;
        let depth = match k.depth {
            None => "null".to_string(),
            Some(f) => {
                let has_stencil = f.contains("stencil");
                let (front, back, rmask, wmask) = match s.stencil.filter(|_| has_stencil) {
                    Some(stc) => {
                        let face = |x: &pipeline::StencilFace| {
                            format!(
                                r#"["{}","{}","{}","{}"]"#,
                                cmp(x.func),
                                stencil_op(x.fail),
                                stencil_op(x.zfail),
                                stencil_op(x.pass)
                            )
                        };
                        (
                            face(&stc.cw),
                            face(stc.ccw.as_ref().unwrap_or(&stc.cw)),
                            stc.mask & 0xff,
                            stc.write_mask & 0xff,
                        )
                    }
                    None => (
                        r#"["always","keep","keep","keep"]"#.to_string(),
                        r#"["always","keep","keep","keep"]"#.to_string(),
                        0xff,
                        0,
                    ),
                };
                let (bias, slope) = match s.bias.filter(|_| tri) {
                    Some((b, sl)) => {
                        // Direct3D's bias is in depth units; WebGPU's in the format's steps.
                        let steps = if f.starts_with("depth16") {
                            65535.0
                        } else {
                            16777215.0
                        };
                        (
                            (f32::from_bits(b) * steps).round() as i32,
                            f32::from_bits(sl),
                        )
                    }
                    None => (0, 0.0),
                };
                format!(
                    r#"{{"format":"{f}","write":{},"compare":"{}","bias":{bias},"slope":{slope},"front":{front},"back":{back},"rmask":{rmask},"wmask":{wmask}}}"#,
                    s.depth.write,
                    s.depth.func.map_or("always", cmp),
                )
            }
        };
        let mut targets = String::new();
        // Up to the last target (the page's passes leave trailing empty slots out too).
        let n = k
            .colors
            .iter()
            .rposition(|c| c.is_some())
            .map_or(0, |i| i + 1);
        for (i, f) in k.colors[..n].iter().enumerate() {
            if !targets.is_empty() {
                targets.push(',');
            }
            let Some(f) = f else {
                targets.push_str("null");
                continue;
            };
            let blend = match s.blend.filter(|_| blendable(f) && i == 0) {
                Some(b) => {
                    // Min and max ignore the factors in Direct3D; WebGPU wants them one.
                    let f = |op: u32, x: u32| {
                        if matches!(op, 4 | 5) {
                            "one"
                        } else {
                            blend_factor(x)
                        }
                    };
                    format!(
                        r#"["{}","{}","{}","{}","{}","{}"]"#,
                        blend_op(b.op),
                        f(b.op, b.src),
                        f(b.op, b.dst),
                        blend_op(b.op_alpha),
                        f(b.op_alpha, b.src_alpha),
                        f(b.op_alpha, b.dst_alpha)
                    )
                }
                None => "null".into(),
            };
            // Only target 0 is written (the shaders have one output).
            let mask = if i == 0 { s.color_mask as u32 } else { 0 };

            let _ = write!(
                targets,
                r#"{{"format":"{f}","blend":{blend},"mask":{mask}}}"#
            );
        }
        let json = format!(
            r#"{{"layout":{},"vs":{},"fs":{},"buffers":[{bufs}],"topology":"{topo}"{strip},"cull":"{cull}","depth":{depth},"targets":[{targets}]}}"#,
            k.layout, k.vs, k.ps
        );
        let p = self.rec.create(K::Pipeline, &json);
        self.pipelines.insert(k, p);
        p
    }

    fn sampler(&mut self, s: &[u32; 14], levels: u32, filterable: bool) -> H {
        let lin = |v: u32| filterable && v >= 2;
        let mip = if levels > 1 { s[ss::MIPFILTER] } else { 0 };
        let key = [
            lin(s[ss::MAGFILTER]) as u32,
            lin(s[ss::MINFILTER]) as u32,
            (filterable && mip >= 2) as u32,
            s[ss::ADDRESSU],
            s[ss::ADDRESSV],
            s[ss::ADDRESSW],
            if mip == 0 { 0 } else { s[ss::MAXMIPLEVEL] + 1 },
            filterable as u32,
        ];
        if let Some(&h) = self.samplers.get(&key) {
            return h;
        }
        let f = |b: u32| if b != 0 { "linear" } else { "nearest" };
        let wrap = |a: u32| match a {
            2 | 5 => "mirror-repeat",
            3 | 4 => "clamp-to-edge",
            _ => "repeat",
        };
        // No mip filter: level 0 only. MAXMIPLEVEL: the most detailed level used.
        let (lmin, lmax) = if mip == 0 {
            (0.0, 0.0)
        } else {
            (s[ss::MAXMIPLEVEL] as f32, 32.0)
        };
        let h = self.rec.create(
            K::Sampler,
            &format!(
                r#"{{"mag":"{}","min":"{}","mip":"{}","u":"{}","v":"{}","w":"{}","lodMin":{lmin},"lodMax":{lmax}}}"#,
                f(key[0]),
                f(key[1]),
                f(key[2]),
                wrap(key[3]),
                wrap(key[4]),
                wrap(key[5])
            ),
        );
        self.samplers.insert(key, h);
        h
    }

    // ---- Buffers.

    /// The GPUBuffer of vertex or index buffer `obj`, made and filled on first use, then given
    /// the ranges locked since that the draw reads (`need`: offset, length).
    fn sync_buffer(
        &mut self,
        ctx: &Context,
        st: &mut State,
        obj: u32,
        index: bool,
        need: (u32, u32),
    ) -> Option<H> {
        let o = st.objects.get_mut(&obj)?;
        let size4 = o.size.div_ceil(4) * 4;
        let mut writes: Vec<(u32, u32)> = Vec::new();
        let h = match self.buffers.get(&obj) {
            Some(&(h, _)) => {
                if std::mem::take(&mut o.discarded) {
                    self.emit(Op::Discard, &[h]);
                    // A fresh buffer on the page: what earlier draws read is elsewhere, and it
                    // has to be bound again (the page binds buffers, not handles).
                    self.drawn.remove(&h);
                    for v in self.cur.vbs.iter_mut() {
                        if v.is_some_and(|v| v.0 == h) {
                            *v = None;
                        }
                    }
                    if self.cur.ib.is_some_and(|i| i.0 == h) {
                        self.cur.ib = None;
                    }
                }
                let (lo, hi) = (
                    need.0.min(o.size),
                    need.0.saturating_add(need.1).min(o.size),
                );
                let mut rest = Vec::new();
                for (offset, len) in o.locked.drain(..) {
                    let (a, b) = (offset.max(lo), (offset + len).min(hi));
                    if a >= b {
                        rest.push((offset, len));
                        continue;
                    }
                    writes.push((a, b));
                    if offset < a {
                        rest.push((offset, a - offset));
                    }
                    if offset + len > b {
                        rest.push((b, offset + len - b));
                    }
                }
                o.locked = rest;
                h
            }
            None => {
                let usage = BUF_COPY_DST | if index { BUF_INDEX } else { BUF_VERTEX };
                let h = self.rec.create(
                    K::Buffer,
                    &format!(r#"{{"size":{size4},"usage":{usage},"label":"d3d9 {obj:#x}"}}"#),
                );
                o.locked.clear();
                o.discarded = false;
                writes.push((0, o.size));
                self.buffers.insert(obj, (h, size4));
                h
            }
        };
        let data = o.data;
        // A write over what a draw since the last submit reads (a buffer locked again without
        // DISCARD or NOOVERWRITE, e.g. one quad's vertices rewritten for the next pass) would
        // reach that draw too: writes land before the frame's commands run. Submit first.
        if !writes.is_empty()
            && let Some(r) = self.drawn.get(&h)
            && writes
                .iter()
                .any(|&(a, b)| r.iter().any(|&(x, y)| a < y && x < b))
        {
            self.submit();
            if let Some(s) = self.stats.as_mut() {
                s.hazard_submits += 1;
            }
        }
        // What this draw reads.
        let (lo, hi) = (need.0.min(size4), need.0.saturating_add(need.1).min(size4));
        if lo < hi {
            let r = self.drawn.entry(h).or_default();
            if let Some(l) = r.last_mut()
                && l.1 == lo
            {
                l.1 = hi;
            } else if r.len() < 64 {
                r.push((lo, hi));
            } else {
                let (a, b) = r
                    .iter()
                    .fold((lo, hi), |(a, b), &(x, y)| (a.min(x), b.max(y)));
                r.clear();
                r.push((a, b));
            }
        }
        for (a, b) in writes {
            // Word-aligned (the buffer is sized in words; guest memory runs on).
            let a4 = a & !3;
            let b4 = (b.div_ceil(4) * 4).min(size4);
            if b4 <= a4 {
                continue;
            }
            let bytes = &ctx.memory[data + a4..][..(b4 - a4) as usize];
            self.emit_bytes(Op::WriteBuffer, &[h, a4], bytes);
            if let Some(s) = self.stats.as_mut() {
                s.writes += 1;
                s.write_bytes += bytes.len() as u64;
            }
        }
        Some(h)
    }

    /// Copy bytes into the frame's scratch buffer (word-aligned): their offset there.
    fn scratch(&mut self, bytes: &[u8], align: usize) -> Option<u32> {
        let at = self.scratch.len().div_ceil(align.max(4)) * align.max(4);
        if at + bytes.len() > SCRATCH_BYTES as usize {
            return None;
        }
        self.scratch.resize(at, 0);
        self.scratch.extend_from_slice(bytes);
        while self.scratch.len() % 4 != 0 {
            self.scratch.push(0);
        }
        Some(at as u32)
    }

    fn set_vb(&mut self, slot: usize, h: H, offset: u32) {
        if self.cur.vbs[slot] != Some((h, offset)) {
            // (Through emit: a pending merged run draws with the buffers it was gathered with.)
            self.emit(Op::SetVertexBuffer, &[slot as u32, h, offset]);
            self.cur.vbs[slot] = Some((h, offset));
            if let Some(s) = self.stats.as_mut() {
                s.vbs += 1;
            }
        }
    }

    fn set_ib(&mut self, h: H, wide: bool, offset: u32) {
        let k = (h, wide as u32, offset);
        if self.cur.ib != Some(k) {
            self.emit(Op::SetIndexBuffer, &[h, wide as u32, offset]);
            self.cur.ib = Some(k);
            if let Some(s) = self.stats.as_mut() {
                s.ibs += 1;
            }
        }
    }

    /// Append a block to the frame's blocks (or reuse the last of its stage): its base.
    fn block(&mut self, b: Vec<[u32; 4]>, vertex: bool) -> u32 {
        let last = if vertex { &self.last_vs } else { &self.last_ps };
        if last.1 != u32::MAX && last.0 == b {
            if let Some(s) = self.stats.as_mut() {
                s.blocks_reused += 1;
            }
            return last.1;
        }
        let base = self.data.len() as u32;
        self.data.extend_from_slice(&b);
        if vertex {
            self.last_vs = (b, base);
        } else {
            self.last_ps = (b, base);
        }
        base
    }

    // ---- Draws.

    fn draw(&mut self, ctx: &Context, st: &mut State, d: &Draw) {
        // Room for this draw's blocks, header and scratch, or submit first.
        if self.data.len() * 16 + 16384 > DATA_BYTES as usize
            || self.hd.len() * 16 + 16 > HD_BYTES as usize
            || self.scratch.len() + (1 << 20) > SCRATCH_BYTES as usize
        {
            self.submit();
        }
        let Some((size, colors, dformat, owners)) =
            self.targets(ctx, st, st.render_targets, st.depth_stencil)
        else {
            return;
        };
        self.apply_view(st, size);
        let state = pipeline::pipeline_key(st);
        // Vertex layout.
        let decl_obj = st.vertex_declaration;
        let elems = match st.objects.get(&decl_obj) {
            Some(o) if decl_obj != 0 && st.use_decl => self
                .decls
                .entry(decl_obj)
                .or_insert_with(|| decl_elements(&o.blob))
                .clone(),
            _ => fvf_elements(st.fvf).0,
        };
        let vs_obj = st
            .objects
            .get(&st.vertex_shader)
            .filter(|o| o.kind == Some(Kind::VertexShader) && !o.blob.is_empty())
            .map(|_| st.vertex_shader);
        let ps_obj = st
            .objects
            .get(&st.pixel_shader)
            .filter(|o| o.kind == Some(Kind::PixelShader) && !o.blob.is_empty())
            .map(|_| st.pixel_shader);
        // Attribute locations: (location, element).
        let (vs_key, locations): (ModKey, Vec<(u32, Element)>) = match vs_obj {
            Some(obj) => {
                let dcls = self
                    .vs_dcls
                    .entry(obj)
                    .or_insert_with(|| gl::vs_input_dcls(&st.objects[&obj].blob))
                    .clone();
                let mut key = wgsl::VsKey::default();
                let mut locs = Vec::new();
                for &(r, u, i) in &dcls {
                    let e = elems
                        .iter()
                        .find(|e| e.usage == u && e.index == i)
                        .or_else(|| {
                            (u == usage::POSITION && i == 0)
                                .then(|| elems.iter().find(|e| e.usage == usage::POSITIONT))
                                .flatten()
                        });
                    let Some(e) = e else { continue };
                    let Some((_, kind)) = vertex_format(e.ty) else {
                        continue;
                    };
                    key.present |= 1 << r;
                    key.kinds[r as usize & 15] = kind;
                    if e.ty == 4 {
                        key.color_inputs |= 1 << r;
                    }
                    locs.push((r as u32, *e));
                }
                (ModKey::Vs(obj, key), locs)
            }
            None => {
                let k = gl::Backend::ffp_vs_key(st, &elems);
                let mut inp = ffp_wgsl::Inputs::default();
                let mut locs = Vec::new();
                for e in &elems {
                    if let Some(l) = gl::ffp_location(e.usage, e.index)
                        && let Some((_, kind)) = vertex_format(e.ty)
                        && inp.present & (1 << l) == 0
                    {
                        inp.present |= 1 << l;
                        inp.kinds[l as usize] = kind;
                        locs.push((l, *e));
                    }
                }
                (ModKey::FfpVs(k, inp), locs)
            }
        };
        let vertex_fog = matches!(vs_key, ModKey::Vs(..))
            || matches!(vs_key, ModKey::FfpVs(k, _) if k.fog != 0 && k.fog != 5);
        let mut arr_mask = 0u16;
        let ps_key = match ps_obj {
            Some(obj) => {
                let mut key = glsl::PsKey {
                    common: gl::Backend::frag_common(st, vertex_fog),
                    ..Default::default()
                };
                let ver = st.objects[&obj]
                    .blob
                    .get(..4)
                    .map_or(0, |b| u32::from_le_bytes(b.try_into().unwrap()) & 0xffff);
                if ver >= 0x0300 {
                    key.common.fog = 0;
                }
                for i in 0..16 {
                    if let Some((ty, _)) = gl::Backend::stage_texture(st, i) {
                        if ver < 0x0200 {
                            key.tex_types[i] = ty;
                        }
                        key.fixups[i] = self.stage_fixup(st, i);
                        if self.arrayed_stage(ctx, st, i) {
                            key.fixups[i] |= wgsl::ARRAYED;
                            arr_mask |= 1 << i;
                        }
                    }
                    if ver < 0x0200
                        && i < 8
                        && st.stage_states[i][tss::TEXTURETRANSFORMFLAGS] & 0x100 != 0
                    {
                        key.projected |= 1 << i;
                    }
                }
                ModKey::Ps(obj, key)
            }
            None => {
                let mut k = gl::Backend::ffp_ps_key(st);
                k.common = gl::Backend::frag_common(st, vertex_fog);
                for i in 0..k.count as usize {
                    k.stages[i].fixup = self.stage_fixup(st, i);
                    if self.arrayed_stage(ctx, st, i) {
                        k.stages[i].fixup |= wgsl::ARRAYED;
                        arr_mask |= 1 << i;
                    }
                }
                ModKey::FfpPs(k)
            }
        };
        let Some(vm) = self.module(st, vs_key) else {
            return;
        };
        let (vs_h, vs_size, vs_layout) = (vm.h, vm.size, vm.layout);
        let Some(pm) = self.module(st, ps_key) else {
            return;
        };
        let (ps_h, ps_size, ps_layout, samplers, tex_types) =
            (pm.h, pm.size, pm.layout, pm.samplers, pm.tex_types);

        // Textures: the signature, views and samplers.
        let mut sig: Sig = Vec::new();
        let mut entries: Vec<(H, H)> = Vec::new();
        let dump = keydump(st.frames);
        let mut tex_info = String::new();
        for n in 0..16usize {
            if samplers & (1 << n) == 0 {
                continue;
            }
            let ty = tex_types[n];
            let want_arr = arr_mask & (1 << n) != 0;
            let dim = if want_arr { 3 } else { ty };
            let t = st.textures.get(&(n as u32)).copied().unwrap_or(0);
            let mut chosen = None;
            if t != 0 && !owners.contains(&t) {
                let sstate = st.sampler_states[n];
                if let Some(tx) = self.texture(ctx, st, t)
                    && tx.ty == ty
                    && tx.arrayed == want_arr
                {
                    let (view, levels, filt, th) = (tx.view, tx.levels, tx.filterable, tx.h);
                    if dump {
                        let _ = write!(
                            tex_info,
                            "{n}:{t:x}:{}x{}:{}:{}:{}|",
                            tx.width, tx.height, tx.format, levels, tx.ty
                        );
                    }
                    self.used_tex.insert(th);
                    let smp = self.sampler(&sstate, levels, filt);
                    chosen = Some((view, smp, filt));
                }
            }
            let (view, smp, filt) = chosen.unwrap_or_else(|| {
                let smp = self.sampler(&st.sampler_states[n], 1, true);
                (self.dummies[dim as usize % 4], smp, true)
            });
            sig.push((n as u8, dim, filt));
            entries.push((view, smp));
        }
        let (bgl, layout) = self.layout(&sig);
        let bg1 = if bgl == 0 {
            0
        } else {
            let k = (bgl, entries);
            match self.bind_groups.get(&k) {
                Some(&b) => b,
                None => {
                    let mut e = String::new();
                    for (i, &(slot, _, _)) in sig.iter().enumerate() {
                        if !e.is_empty() {
                            e.push(',');
                        }
                        let _ = write!(
                            e,
                            "[{},{}],[{},{}]",
                            2 * slot,
                            k.1[i].0,
                            2 * slot + 1,
                            k.1[i].1
                        );
                    }
                    let b = self.rec.create(
                        K::BindGroup,
                        &format!(r#"{{"layout":{bgl},"entries":[{e}]}}"#),
                    );
                    self.bind_groups.insert(k, b);
                    b
                }
            }
        };

        // Vertex streams to slots, and the pipeline's buffers.
        let (topology, verts, fan) = match d.prim {
            1 => (0u8, d.count, false),
            2 => (1, d.count * 2, false),
            3 => (2, d.count + 1, false),
            4 => (3, d.count * 3, false),
            5 => (4, d.count + 2, false),
            6 => (3, d.count * 3, true),
            _ => return,
        };
        let mut streams: Vec<u32> = locations.iter().map(|(_, e)| e.stream).collect();
        streams.sort_unstable();
        streams.dedup();
        if streams.len() > 8 {
            self.warn_once("more than 8 vertex streams".into());
            return;
        }
        let mut strides = Vec::new();
        for &s in &streams {
            let stride = if d.up.is_some() {
                d.up.unwrap().1
            } else {
                st.streams.get(&s).map_or(0, |v| v.2)
            };
            strides.push(stride);
        }
        if strides.iter().any(|s| s % 4 != 0) {
            self.warn_once(format!("vertex stride not a multiple of 4: {strides:?}"));
            return;
        }
        let mut attrs: Vec<Attr> = Vec::new();
        for &(loc, e) in &locations {
            let slot = streams.iter().position(|&s| s == e.stream).unwrap() as u8;
            let (f, _) = vertex_format(e.ty).unwrap();
            if e.offset % 4 != 0 && !f.contains("8x4") {
                self.warn_once(format!("vertex element offset {} unaligned", e.offset));
            }
            attrs.push((loc as u8, slot, f, e.offset));
        }

        // Vertex and index data.
        const SYSTEMMEM: u32 = 2;
        let usable = |st: &State, obj: u32| {
            st.objects
                .get(&obj)
                .is_some_and(|o| o.data != 0 && o.pool != SYSTEMMEM && o.size != 0)
        };
        let indexed = d.indexed.is_some() || d.up_indices.is_some();
        let direct = d.up.is_none()
            && d.up_indices.is_none()
            && !fan
            && streams.iter().all(|s| {
                st.streams
                    .get(s)
                    .is_some_and(|&(vb, off, _)| usable(st, vb) && off % 4 == 0)
            })
            && (d.indexed.is_none() || usable(st, st.indices));
        // (first index, base vertex, index count) of the draw that follows.
        let mut first_index = 0u32;
        let mut base_vertex = d.start;
        let mut wide = false;
        let mut strip_index = 0u8;
        let mut count = verts;
        if direct {
            let (first, num) = match d.indexed {
                Some((_, min, num)) if num != 0 => (min as u64, num as u64),
                Some(_) => (0, u32::MAX as u64),
                None => (d.start.max(0) as u64, verts as u64),
            };
            let base = if d.indexed.is_some() {
                d.start.max(0) as u64
            } else {
                0
            };
            for (slot, &s) in streams.iter().enumerate() {
                let (vb, off, stride) = st.streams[&s];
                let start = off as u64 + (base + first) * stride as u64;
                let len = (num * stride as u64).min(u32::MAX as u64);
                let Some(h) = self.sync_buffer(
                    ctx,
                    st,
                    vb,
                    false,
                    (start.min(u32::MAX as u64) as u32, len as u32),
                ) else {
                    return;
                };
                self.set_vb(slot, h, off);
            }
            if let Some((start_index, _, _)) = d.indexed {
                let ib = st.indices;
                wide = st.objects[&ib].format == fmt::INDEX32;
                let isz = if wide { 4 } else { 2 };
                let Some(h) = self.sync_buffer(ctx, st, ib, true, (start_index * isz, verts * isz))
                else {
                    return;
                };
                self.set_ib(h, wide, 0);
                first_index = start_index;
                if topology == 2 || topology == 4 {
                    strip_index = if wide { 2 } else { 1 };
                }
            }
        } else {
            // Through the scratch buffer: the vertices the draw reads (rebased to 0) and, for
            // fans or user indices, indices.
            let (index_addr, ifmt) = match d.up_indices {
                Some((p, f)) => (Some(p), f),
                None => match d.indexed {
                    Some(_) => match st.objects.get(&st.indices) {
                        Some(o) if o.data != 0 => (Some(o.data), o.format),
                        _ => return,
                    },
                    None => (None, fmt::INDEX16),
                },
            };
            let iwide = ifmt == fmt::INDEX32;
            let isz = if iwide { 4 } else { 2 };
            let (start_index, min, mut num) = d.indexed.unwrap_or((0, 0, 0));
            let idx: Option<Vec<u32>> = index_addr.map(|a| {
                let n = if fan { d.count + 2 } else { verts };
                let bytes = &ctx.memory[a + start_index * isz..][..(n * isz) as usize];
                bytes
                    .chunks_exact(isz as usize)
                    .map(|c| {
                        if iwide {
                            u32::from_le_bytes(c.try_into().unwrap())
                        } else {
                            u16::from_le_bytes(c.try_into().unwrap()) as u32
                        }
                    })
                    .collect()
            });
            // The vertex range: [first, first + num) of each stream.
            let first = match (&idx, d.up) {
                (Some(_), _) => (d.start + min as i32).max(0) as u32,
                (None, Some(_)) => 0,
                (None, None) => d.start.max(0) as u32,
            };
            if let Some(ix) = &idx {
                if num == 0 {
                    num = ix.iter().copied().max().unwrap_or(0) + 1
                        - min.min(ix.iter().copied().max().unwrap_or(0) + 1);
                }
            } else {
                num = if fan { d.count + 2 } else { verts };
            }
            for (slot, &s) in streams.iter().enumerate() {
                let (addr, stride) = match d.up {
                    Some((p, stride)) => (p, stride),
                    None => {
                        let Some(&(vb, off, stride)) = st.streams.get(&s) else {
                            return;
                        };
                        let Some(o) = st.objects.get(&vb) else { return };
                        if o.data == 0 {
                            return;
                        }
                        (o.data + off, stride)
                    }
                };
                let start = addr as usize + (first * stride) as usize;
                let mem_len = ctx.memory.bytes.len();
                let len = (num * stride) as usize;
                if start + len > mem_len {
                    return;
                }
                let bytes = ctx.memory.bytes[start..][..len].to_vec();
                let Some(at) = self.scratch(&bytes, 4) else {
                    return;
                };
                let sh = self.scratch_buf;
                self.set_vb(slot, sh, at);
            }
            // Indices rebased to the copied range, fans unrolled to lists.
            let rebase = |v: u32| v.wrapping_sub(min);
            let list: Option<Vec<u32>> = match (&idx, fan) {
                (Some(ix), false) => Some(ix.iter().map(|&v| rebase(v)).collect()),
                (Some(ix), true) => Some(
                    (0..d.count as usize)
                        .flat_map(|t| [rebase(ix[0]), rebase(ix[t + 1]), rebase(ix[t + 2])])
                        .collect(),
                ),
                (None, true) => Some((0..d.count).flat_map(|t| [0, t + 1, t + 2]).collect()),
                (None, false) => None,
            };
            base_vertex = 0;
            if let Some(list) = list {
                let bytes: Vec<u8> = list.iter().flat_map(|v| v.to_le_bytes()).collect();
                let Some(at) = self.scratch(&bytes, 4) else {
                    return;
                };
                let sh = self.scratch_buf;
                wide = true;
                self.set_ib(sh, true, at);
                count = list.len() as u32;
                first_index = 0;
                if topology == 2 || topology == 4 {
                    strip_index = 2;
                }
            }
        }
        let is_indexed = indexed || fan;

        // The pipeline.
        let mut state = state;
        if let Some(st_) = state.stencil.as_mut() {
            st_.reference = 0;
        }
        if let Some(b) = state.blend.as_mut() {
            b.factor = 0;
        }
        let pk = PipeKey {
            vs: vs_h,
            ps: ps_h,
            strides,
            attrs,
            topology,
            strip_index: if is_indexed { strip_index } else { 0 },
            state,
            colors,
            depth: dformat,
            layout,
        };
        let p = self.pipeline(pk);
        if self.cur.pipeline != p {
            self.emit(Op::SetPipeline, &[p]);
            self.cur.pipeline = p;
            if let Some(s) = self.stats.as_mut() {
                s.pipelines += 1;
            }
        }
        if bg1 != 0 && self.cur.bg1 != bg1 {
            self.emit(Op::SetBindGroup, &[1, bg1]);
            self.cur.bg1 = bg1;
            if let Some(s) = self.stats.as_mut() {
                s.bind_groups += 1;
            }
        }
        if self.cur.bg1 == 0 && bg1 == 0 && self.cur.pipeline == p {
            // (group 1 unused by this layout.)
        }
        // Pass state.
        let full = pipeline::pipeline_key(st);
        if let Some(stc) = full.stencil
            && dformat.is_some_and(|f| f.contains("stencil"))
            && self.cur.stencil_ref != Some(stc.reference & 0xff)
        {
            self.emit(Op::StencilRef, &[stc.reference & 0xff]);
            self.cur.stencil_ref = Some(stc.reference & 0xff);
        }
        if let Some(b) = full.blend
            && matches!(b.src, 14 | 15) | matches!(b.dst, 14 | 15)
            && self.cur.blend != Some(b.factor)
        {
            let c = gl::color(b.factor);
            self.emit(
                Op::BlendConstant,
                &[
                    c[0].to_bits(),
                    c[1].to_bits(),
                    c[2].to_bits(),
                    c[3].to_bits(),
                ],
            );
            self.cur.blend = Some(b.factor);
        }

        // Constants.
        let vb = self.vs_block(st, vs_key, vs_size, &vs_layout);
        let pb = self.ps_block(st, ps_key, ps_size, &ps_layout);
        let vbase = self.block(vb, true);
        let pbase = self.block(pb, false);
        let did = self.hd.len() as u32;
        self.hd.push([vbase, pbase, 0, 0]);

        if dump {
            let t = self.cur.targets.unwrap_or_default();
            log::info!(
                "keydump f={} own={:x} vp={:?} pf={:?} fvf={:x} vs={:x} ps={:x} rt={}x{}:{:?}:{} pl={p} bg={bg1} vb={:?} ib={:?} tex={tex_info} smp={:?} blend={} z={}",
                st.frames,
                owners[0],
                &st.viewport[..4],
                self.posfix,
                st.fvf,
                st.vertex_shader,
                st.pixel_shader,
                t.size.0,
                t.size.1,
                colors,
                t.depth,
                self.cur
                    .vbs
                    .iter()
                    .flatten()
                    .map(|v| v.0)
                    .collect::<Vec<_>>(),
                self.cur.ib.map(|i| i.0),
                self.bind_groups
                    .iter()
                    .find(|(_, b)| **b == bg1)
                    .map(|(k, _)| k.1.iter().map(|e| e.1).collect::<Vec<_>>())
                    .unwrap_or_default(),
                full.blend.is_some(),
                full.depth.func.is_some(),
            );
        }
        if let Some(s) = self.stats.as_mut() {
            s.draws += 1;
        }
        let mergeable = self.merge
            && direct
            && topology == 3
            && d.indexed.is_some_and(|(_, _, num)| num != 0)
            && base_vertex >= 0;
        if mergeable {
            let key = RunKey {
                targets: self.cur.targets,
                pipeline: self.cur.pipeline,
                bg1: self.cur.bg1,
                vbs: self.cur.vbs,
                ib: self.cur.ib,
                viewport: self.cur.viewport,
                scissor: self.cur.scissor,
                stencil_ref: self.cur.stencil_ref,
                blend: self.cur.blend,
            };
            // This draw's indices, absolute (the guest may rewrite them before the run is drawn).
            let ib = &st.objects[&st.indices];
            let isz = if wide { 4 } else { 2 };
            let src = &ctx.memory[ib.data + first_index * isz..][..(count * isz) as usize];
            // The vertices it reads, from its indices (the declared range may be loose): a run's
            // draws read increasing, disjoint ranges, which the vertex stage tells apart.
            let abs: Vec<u32> = src
                .chunks_exact(isz as usize)
                .map(|c| {
                    let v = if wide {
                        u32::from_le_bytes(c.try_into().unwrap())
                    } else {
                        u16::from_le_bytes(c.try_into().unwrap()) as u32
                    };
                    v.wrapping_add(base_vertex as u32)
                })
                .collect();
            let first_vertex = abs.iter().copied().min().unwrap_or(0);
            let last = abs.iter().copied().max().unwrap_or(0);
            // Where this draw's range would go among the run's, if disjoint from them.
            let slot = self.run.as_ref().and_then(|r| {
                if r.key != key || r.indices.len() + count as usize > 1 << 18 {
                    return None;
                }
                let i = r.ranges.partition_point(|&(a, _)| a < first_vertex);
                let after_prev = i == 0 || r.ranges[i - 1].1 < first_vertex;
                let before_next = i == r.ranges.len() || last < r.ranges[i].0;
                (after_prev && before_next).then_some(i)
            });
            if slot.is_none() {
                let prev = self
                    .run
                    .as_ref()
                    .map(|r| r.key.clone())
                    .or(self.last_run.take());
                if let (Some(k), Some(s)) = (prev, self.stats.as_mut()) {
                    let k = &k;
                    let diff = [
                        k.targets != key.targets,
                        k.pipeline != key.pipeline,
                        k.bg1 != key.bg1,
                        k.vbs != key.vbs,
                        k.ib != key.ib,
                        k.viewport != key.viewport,
                        k.scissor != key.scissor,
                        k.stencil_ref != key.stencil_ref,
                        k.blend != key.blend,
                    ];
                    if diff.iter().any(|&d| d) {
                        for (i, d) in diff.iter().enumerate() {
                            s.breaks[2 + i] += *d as u64;
                        }
                    } else {
                        s.breaks[1] += 1;
                    }
                }
                self.flush_run();
                self.run = Some(Run {
                    key,
                    draws: Vec::new(),
                    indices: Vec::new(),
                    ranges: Vec::new(),
                });
            }
            let r = self.run.as_mut().unwrap();
            r.indices.extend_from_slice(&abs);
            r.draws
                .push((count, first_index, base_vertex, first_vertex, did));
            r.ranges.insert(slot.unwrap_or(0), (first_vertex, last));
            return;
        }
        self.last_run = None;
        if let Some(s) = self.stats.as_mut() {
            s.calls += 1;
            if self.merge {
                s.breaks[0] += 1;
            }
        }
        if is_indexed {
            self.emit(
                Op::DrawIndexed,
                &[count, 1, first_index, base_vertex as u32, did],
            );
        } else {
            let first = if direct { d.start.max(0) as u32 } else { 0 };
            self.emit(Op::Draw, &[count, 1, first, did]);
        }
        let _ = wide;
    }

    /// Whether stage `i`'s texture is a layer of an array (THESEUS_D3D9_TEXARRAY).
    fn arrayed_stage(&mut self, ctx: &Context, st: &mut State, i: usize) -> bool {
        if !self.texarray {
            return false;
        }
        let t = st.textures.get(&(i as u32)).copied().unwrap_or(0);
        t != 0 && self.texture(ctx, st, t).is_some_and(|x| x.arrayed)
    }

    /// The shader fixup for stage `i`'s texture (X8R8G8B8 reads alpha 1; others as GL).
    fn stage_fixup(&self, st: &State, i: usize) -> u8 {
        let t = st.textures.get(&(i as u32)).copied().unwrap_or(0);
        let Some(o) = st.objects.get(&t) else {
            return 0;
        };
        if o.format == fmt::X8R8G8B8 {
            return 6;
        }
        if o.format == fmt::A8R8G8B8 {
            return 0;
        }
        if let Some(tx) = self.textures.get(&t) {
            return tx.fixup;
        }
        gl::texture_format(o).map_or(0, |f| f.fixup.code())
    }

    fn vs_block(&self, st: &State, key: ModKey, size: u32, l: &wgsl::Layout) -> Vec<[u32; 4]> {
        let mut b = vec![[0u32; 4]; size as usize];
        let [vx, vy, vw, vh, _, _] = st.viewport;
        let f4 = |v: [f32; 4]| v.map(f32::to_bits);
        b[0] = f4(self.posfix);
        let r = &st.render_states;
        match key {
            ModKey::Vs(..) => {
                let n = (l.consts as usize).min(st.vs_const_f.len());
                for (k, c) in st.vs_const_f[..n].iter().enumerate() {
                    b[l.c as usize + k] = c.map(f32::to_bits);
                }
                if let Some(i) = l.ints {
                    for (k, c) in st.vs_const_i.iter().take(16).enumerate() {
                        b[i as usize + k] = c.map(|v| v as u32);
                    }
                }
                if let Some(bo) = l.bools {
                    let mut bits = 0u32;
                    for (k, &v) in st.vs_const_b.iter().take(32).enumerate() {
                        if v != 0 {
                            bits |= 1 << k;
                        }
                    }
                    b[bo as usize][0] = bits;
                }
            }
            ModKey::FfpVs(k, _) => {
                use ffp_wgsl::vs;
                let ident = super::IDENTITY;
                let world = st.transforms.get(&256).copied().unwrap_or(ident);
                let view = st.transforms.get(&2).copied().unwrap_or(ident);
                let proj = st.transforms.get(&3).copied().unwrap_or(ident);
                let wv = gl::mat_mul(&world, &view);
                let mat = |b: &mut Vec<[u32; 4]>, at: u32, m: &[f32; 16]| {
                    for c in 0..4 {
                        b[at as usize + c] =
                            f4([m[c * 4], m[c * 4 + 1], m[c * 4 + 2], m[c * 4 + 3]]);
                    }
                };
                mat(&mut b, vs::WV, &wv);
                mat(&mut b, vs::PROJ, &proj);
                let nm = gl::normal_matrix(&wv);
                for c in 0..3 {
                    b[(vs::NORMAL + c) as usize] = f4([
                        nm[c as usize * 3],
                        nm[c as usize * 3 + 1],
                        nm[c as usize * 3 + 2],
                        0.0,
                    ]);
                }
                b[vs::SCREEN as usize] = f4([
                    vx as f32,
                    vy as f32,
                    2.0 / vw.max(1) as f32,
                    -2.0 / vh.max(1) as f32,
                ]);
                let m = &st.material;
                b[vs::MAT_DIFFUSE as usize] = f4([m[0], m[1], m[2], m[3]]);
                b[vs::MAT_AMBIENT as usize] = f4([m[4], m[5], m[6], m[7]]);
                b[vs::MAT_SPECULAR as usize] = f4([m[8], m[9], m[10], m[11]]);
                b[vs::MAT_EMISSIVE as usize] = f4([m[12], m[13], m[14], m[15]]);
                b[vs::MAT_POWER as usize] = f4([m[16], 0.0, 0.0, 0.0]);
                b[vs::AMBIENT as usize] = f4(gl::color(r[rs::AMBIENT]));
                b[vs::FOG as usize] = f4(fog_param(st));
                b[vs::POINTSIZE as usize] = [
                    r[rs::POINTSIZE],
                    r[rs::POINTSIZE_MIN],
                    r[rs::POINTSIZE_MAX],
                    0,
                ];
                for i in 0..8u32 {
                    let t = st.transforms.get(&(16 + i)).copied().unwrap_or(ident);
                    mat(&mut b, vs::TEXMAT + 4 * i, &t);
                }
                if size >= vs::LIT_SIZE && k.lighting {
                    let mut lights: Vec<_> = st.lights.iter().filter(|(_, l)| l.1).collect();
                    lights.sort_by_key(|(i, _)| **i);
                    let xform = |v: [f32; 3], w: f32| -> [f32; 4] {
                        let mut o = [0f32; 4];
                        for (c, oc) in o.iter_mut().enumerate() {
                            *oc = v[0] * view[c]
                                + v[1] * view[4 + c]
                                + v[2] * view[8 + c]
                                + w * view[12 + c];
                        }
                        o
                    };
                    for (n, (_, (l, _))) in lights.iter().take(8).enumerate() {
                        let f = |i: usize| f32::from_bits(l[i]);
                        let n = n as u32;
                        b[(vs::L_DIFFUSE + n) as usize] = f4([f(1), f(2), f(3), f(4)]);
                        b[(vs::L_SPECULAR + n) as usize] = f4([f(5), f(6), f(7), f(8)]);
                        b[(vs::L_AMBIENT + n) as usize] = f4([f(9), f(10), f(11), f(12)]);
                        b[(vs::L_POS + n) as usize] = f4(xform([f(13), f(14), f(15)], 1.0));
                        b[(vs::L_DIR + n) as usize] = f4(xform([f(16), f(17), f(18)], 0.0));
                        b[(vs::L_ATT + n) as usize] = f4([f(19), f(21), f(22), f(23)]);
                        b[(vs::L_SPOT + n) as usize] =
                            f4([(f(24) / 2.0).cos(), (f(25) / 2.0).cos(), f(20), 0.0]);
                    }
                }
            }
            _ => {}
        }
        b
    }

    fn ps_block(&self, st: &State, key: ModKey, size: u32, l: &wgsl::Layout) -> Vec<[u32; 4]> {
        let mut b = vec![[0u32; 4]; size as usize];
        let r = &st.render_states;
        let f4 = |v: [f32; 4]| v.map(f32::to_bits);
        b[0] = f4([(r[rs::ALPHAREF] & 255) as f32, 0.0, 0.0, 0.0]);
        b[1] = f4(gl::color(r[rs::FOGCOLOR]));
        b[2] = f4(fog_param(st));
        // Array layers of the samplers' textures (THESEUS_D3D9_TEXARRAY; wgsl::layer).
        let row = match key {
            ModKey::Ps(..) => Some(wgsl::PS_LAYERS as usize),
            ModKey::FfpPs(..) => Some(ffp_wgsl::ps::LAYERS as usize),
            _ => None,
        };
        if let Some(row) = row
            && self.texarray
        {
            for n in 0..16usize {
                let t = st.textures.get(&(n as u32)).copied().unwrap_or(0);
                if let Some(tx) = self.textures.get(&t)
                    && tx.arrayed
                    && row + n / 4 < b.len()
                {
                    b[row + n / 4][n % 4] = tx.base;
                }
            }
        }
        let bump = |b: &mut Vec<[u32; 4]>, at: usize| {
            for (i, s) in st.stage_states.iter().take(8).enumerate() {
                b[at + i] = [
                    s[tss::BUMPENVMAT00],
                    s[tss::BUMPENVMAT00 + 1],
                    s[tss::BUMPENVMAT00 + 2],
                    s[tss::BUMPENVMAT00 + 3],
                ];
                b[at + 8 + i] = [s[tss::BUMPENVLSCALE], s[tss::BUMPENVLOFFSET], 0, 0];
            }
        };
        match key {
            ModKey::Ps(..) => {
                if let Some(k) = l.bump {
                    bump(&mut b, k as usize);
                }
                let n = (l.consts as usize).min(st.ps_const_f.len());
                for (k, c) in st.ps_const_f[..n].iter().enumerate() {
                    b[l.c as usize + k] = c.map(f32::to_bits);
                }
                if let Some(i) = l.ints {
                    for (k, c) in st.ps_const_i.iter().take(16).enumerate() {
                        b[i as usize + k] = c.map(|v| v as u32);
                    }
                }
                if let Some(bo) = l.bools {
                    let mut bits = 0u32;
                    for (k, &v) in st.ps_const_b.iter().take(32).enumerate() {
                        if v != 0 {
                            bits |= 1 << k;
                        }
                    }
                    b[bo as usize][0] = bits;
                }
            }
            ModKey::FfpPs(_) => {
                use ffp_wgsl::ps;
                b[ps::TFACTOR as usize] = f4(gl::color(r[rs::TEXTUREFACTOR]));
                for (i, s) in st.stage_states.iter().take(8).enumerate() {
                    b[ps::TSSCONST as usize + i] = f4(gl::color(s[tss::CONSTANT]));
                }
                bump(&mut b, ps::BUMPENV as usize);
            }
            _ => {}
        }
        b
    }

    fn count_frame(&mut self) {
        let Some(s) = self.stats.as_mut() else {
            return;
        };
        s.frames += 1;
        if s.frames < 300 {
            return;
        }
        let words = self.rec.words.take();
        let now = host::host().time_ns();
        let n = s.frames as f64;
        log::info!(
            "d3d9 WebGPU stats: {:.1} draws/frame in {:.1} draw calls ({:.1} merged, {:.1} hazard submits); per frame: {:.1} setPipeline, {:.1} setBindGroup, {:.1} setVertexBuffer, {:.1} setIndexBuffer, {:.1} writes ({:.1} KB), {:.1} KB of constant blocks ({:.1} blocks reused), {:.1} KB of commands; frame {:.2} ms",
            s.draws as f64 / n,
            s.calls as f64 / n,
            s.merged as f64 / n,
            s.hazard_submits as f64 / n,
            s.pipelines as f64 / n,
            s.bind_groups as f64 / n,
            s.vbs as f64 / n,
            s.ibs as f64 / n,
            s.writes as f64 / n,
            s.write_bytes as f64 / n / 1024.0,
            s.data_bytes as f64 / n / 1024.0,
            s.blocks_reused as f64 / n,
            (words * 4) as f64 / n / 1024.0,
            (now - s.since) as f64 / n / 1e6,
        );
        if self.merge {
            let b = s.breaks.map(|v| v as f64 / n);
            log::info!(
                "d3d9 WebGPU merge breaks per frame: {:.1} not mergeable, {:.1} vertices before the run's; key: targets {:.1}, pipeline {:.1}, textures {:.1}, vertex buffers {:.1}, index buffer {:.1}, viewport {:.1}, scissor {:.1}, stencil ref {:.1}, blend factor {:.1}",
                b[0],
                b[1],
                b[2],
                b[3],
                b[4],
                b[5],
                b[6],
                b[7],
                b[8],
                b[9],
                b[10]
            );
        }
        if self.texarray {
            let (all, used) = self.array_bytes;
            log::info!(
                "d3d9 WebGPU texture arrays: {} classes, {} chunks, {:.1} MB allocated for {:.1} MB of layers in use ({:.1} MB overhead)",
                self.arrays.len(),
                self.arrays.values().map(|c| c.chunks.len()).sum::<usize>(),
                all as f64 / 1048576.0,
                used as f64 / 1048576.0,
                (all - used) as f64 / 1048576.0,
            );
        }
        *s = Stats {
            since: now,
            ..Default::default()
        };
    }
}

/// THESEUS_D3D9_KEYDUMP=<frame>: log every draw's run key (targets, pipeline, bind group, buffers,
/// textures and samplers) of that frame, for working out how draws would merge.
fn keydump(frame: u64) -> bool {
    static AT: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    AT.get_or_init(|| host::env_var("THESEUS_D3D9_KEYDUMP").and_then(|v| v.parse().ok()))
        .is_some_and(|f| f == frame)
}

fn fog_param(st: &State) -> [f32; 4] {
    let r = &st.render_states;
    let (fs, fe, fd) = (
        f32::from_bits(r[rs::FOGSTART]),
        f32::from_bits(r[rs::FOGEND]),
        f32::from_bits(r[rs::FOGDENSITY]),
    );
    let inv = if fe != fs { 1.0 / (fe - fs) } else { 0.0 };
    [fs, fe, fd, inv]
}

/// The bytes of a 2D texture's levels.
fn level_bytes(w: u32, h: u32, levels: u32, bpt: u32, block: bool) -> u64 {
    (0..levels)
        .map(|l| {
            let (lw, lh) = ((w >> l).max(1), (h >> l).max(1));
            if block {
                (lw.div_ceil(4) * lh.div_ceil(4) * bpt) as u64
            } else {
                (lw * lh * bpt) as u64
            }
        })
        .sum()
}

fn words_bytes(w: &[[u32; 4]]) -> &[u8] {
    // Safety: plain words.
    unsafe { std::slice::from_raw_parts(w.as_ptr() as *const u8, w.len() * 16) }
}

impl Backend for WebGpu {
    fn init(_thread: u32, width: u32, height: u32) {
        let mut g = GPU.lock().unwrap();
        if g.is_none() {
            let (w, h) = crate::user32::host_window_size().unwrap_or((width, height));
            *g = Some(Gpu::new(w, h));
        }
    }

    fn forget(this: u32) {
        with(|g| {
            if let Some((h, _)) = g.buffers.remove(&this) {
                g.emit(Op::Destroy, &[h]);
            }
            g.decls.remove(&this);
            g.vs_dcls.remove(&this);
            if let Some(t) = g.textures.remove(&this) {
                if t.arrayed {
                    // A layer of a shared array: free it (the array and its view stay).
                    if let Some((class, i)) = g.array_of.remove(&this)
                        && let Some(c) = g.arrays.get_mut(&class)
                    {
                        c.chunks[i].3.push(t.base);
                        g.array_bytes.1 -= level_bytes(t.width, t.height, t.levels, t.bpt, t.block);
                    }
                    // Views of its layer drawn into (StretchRect): dropped with their bind groups.
                    let mut dead = Vec::new();
                    g.att_views.retain(|k, v| {
                        if k.0 == this {
                            dead.push(*v);
                            false
                        } else {
                            true
                        }
                    });
                    for v in dead {
                        g.emit(Op::Destroy, &[v]);
                    }
                    g.cur.targets = None;
                    return;
                }
                let mut dead = vec![t.view];
                g.att_views.retain(|k, v| {
                    if k.0 == this {
                        dead.push(*v);
                        false
                    } else {
                        true
                    }
                });
                let gone: Vec<_> = g
                    .bind_groups
                    .keys()
                    .filter(|k| k.1.iter().any(|e| dead.contains(&e.0)))
                    .cloned()
                    .collect();
                for k in gone {
                    if let Some(b) = g.bind_groups.remove(&k) {
                        g.emit(Op::Destroy, &[b]);
                    }
                }
                let subst: Vec<_> = g
                    .depth_subst
                    .keys()
                    .filter(|k| k.0 == this)
                    .copied()
                    .collect();
                for k in subst {
                    if let Some((t, v)) = g.depth_subst.remove(&k) {
                        g.emit(Op::Destroy, &[v]);
                        g.emit(Op::Destroy, &[t]);
                    }
                }
                for v in dead {
                    g.emit(Op::Destroy, &[v]);
                }
                g.emit(Op::Destroy, &[t.h]);
                // Its views may have been the targets: they're named anew when used.
                g.cur.targets = None;
            }
            let gone: Vec<_> = g
                .modules
                .keys()
                .filter(|k| matches!(k, ModKey::Vs(o, _) | ModKey::Ps(o, _) if *o == this))
                .copied()
                .collect();
            for k in gone {
                if let Some(m) = g.modules.remove(&k) {
                    g.pipelines.retain(|pk, _| pk.vs != m.h && pk.ps != m.h);
                }
            }
        });
    }

    fn draw(ctx: &Context, st: &mut State, d: &Draw) {
        with(|g| g.draw(ctx, st, d));
    }

    fn clear(
        ctx: &Context,
        st: &mut State,
        rects: &[[i32; 4]],
        flags: u32,
        c: u32,
        z: f32,
        s: u32,
    ) {
        with(|g| {
            let Some((size, _, dformat, _)) =
                g.targets(ctx, st, st.render_targets, st.depth_stencil)
            else {
                return;
            };
            let [x, y, w, h, _, _] = st.viewport;
            let mut area = [x as i32, y as i32, (x + w) as i32, (y + h) as i32];
            if st.render_states[rs::SCISSORTESTENABLE] != 0 {
                let sc = st.scissor;
                area = [
                    area[0].max(sc[0]),
                    area[1].max(sc[1]),
                    area[2].min(sc[2]),
                    area[3].min(sc[3]),
                ];
            }
            area = [
                area[0].max(0),
                area[1].max(0),
                area[2].min(size.0 as i32),
                area[3].min(size.1 as i32),
            ];
            let mut flags = flags & 7;
            match dformat {
                None => flags &= 1,
                Some(f) if !f.contains("stencil") => flags &= 3,
                _ => {}
            }
            if flags == 0 {
                return;
            }
            let col = gl::color(c);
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
                let all = l == 0 && t == 0 && rr == size.0 as i32 && b == size.1 as i32;
                let (x, y, w, h) = if all {
                    (0, 0, 0, 0)
                } else {
                    (l as u32, t as u32, (rr - l) as u32, (b - t) as u32)
                };
                g.emit(
                    Op::Clear,
                    &[
                        flags,
                        col[0].to_bits(),
                        col[1].to_bits(),
                        col[2].to_bits(),
                        col[3].to_bits(),
                        z.clamp(0.0, 1.0).to_bits(),
                        s & 0xff,
                        x,
                        y,
                        w,
                        h,
                    ],
                );
            }
        });
    }

    fn color_fill(
        ctx: &Context,
        st: &mut State,
        surface: u32,
        rect: Option<[i32; 4]>,
        c: u32,
    ) -> bool {
        with(|g| {
            let Some((size, _, _, _)) = g.targets(ctx, st, [surface, 0, 0, 0], 0) else {
                return false;
            };
            let r = rect.unwrap_or([0, 0, size.0 as i32, size.1 as i32]);
            let (l, t) = (r[0].max(0), r[1].max(0));
            let (rr, b) = (r[2].min(size.0 as i32), r[3].min(size.1 as i32));
            if rr > l && b > t {
                let all = l == 0 && t == 0 && rr == size.0 as i32 && b == size.1 as i32;
                let col = gl::color(c);
                let (x, y, w, h) = if all {
                    (0, 0, 0, 0)
                } else {
                    (l as u32, t as u32, (rr - l) as u32, (b - t) as u32)
                };
                g.emit(
                    Op::Clear,
                    &[
                        1,
                        col[0].to_bits(),
                        col[1].to_bits(),
                        col[2].to_bits(),
                        col[3].to_bits(),
                        0,
                        0,
                        x,
                        y,
                        w,
                        h,
                    ],
                );
            }
            true
        })
        .unwrap_or(false)
    }

    fn stretch_rect(
        ctx: &Context,
        st: &mut State,
        src: u32,
        src_rect: Option<[i32; 4]>,
        dst: u32,
        dst_rect: Option<[i32; 4]>,
        filter: u32,
    ) {
        with(|g| {
            let depth = |o: Option<&Object>| o.is_some_and(|o| o.usage & 2 != 0);
            if depth(st.objects.get(&src)) || depth(st.objects.get(&dst)) {
                g.warn_once("StretchRect of depth surfaces skipped".into());
                return;
            }
            let Some((sv, sowner)) = g.attachment(ctx, st, src) else {
                return;
            };
            let Some((dv, downer)) = g.attachment(ctx, st, dst) else {
                return;
            };
            let (so, dobj) = (st.objects[&src].clone(), st.objects[&dst].clone());
            let s = src_rect.unwrap_or([0, 0, so.width as i32, so.height as i32]);
            let d = dst_rect.unwrap_or([0, 0, dobj.width as i32, dobj.height as i32]);
            let (st_, dt) = (&g.textures[&sowner], &g.textures[&downer]);
            if keydump(st.frames) {
                log::warn!(
                    "keydump stretch {src:x}({sowner:x} {}) {s:?} -> {dst:x}({downer:x} {}) {d:?} filter {filter}",
                    st_.format,
                    dt.format
                );
            }
            let same = st_.format == dt.format
                && s[2] - s[0] == d[2] - d[0]
                && s[3] - s[1] == d[3] - d[1]
                && !st_.block;
            if same {
                let (sp, dp) = (
                    gl::surface_place(st, src).unwrap(),
                    gl::surface_place(st, dst).unwrap(),
                );
                let layer = |t: u32| if t >= 0x8515 { t - 0x8515 } else { 0 };
                g.emit(
                    Op::CopyTexture,
                    &[
                        st_.h,
                        sp.2,
                        layer(sp.1) + st_.base,
                        s[0].max(0) as u32,
                        s[1].max(0) as u32,
                        dt.h,
                        dp.2,
                        layer(dp.1) + dt.base,
                        d[0].max(0) as u32,
                        d[1].max(0) as u32,
                        (s[2] - s[0]).max(0) as u32,
                        (s[3] - s[1]).max(0) as u32,
                    ],
                );
            } else {
                let w = |v: i32| v as u32;
                g.emit(
                    Op::Blit,
                    &[
                        sv,
                        dv,
                        w(s[0]),
                        w(s[1]),
                        w(s[2]),
                        w(s[3]),
                        w(d[0]),
                        w(d[1]),
                        w(d[2]),
                        w(d[3]),
                        (filter >= 2) as u32,
                    ],
                );
            }
        });
    }

    fn read_rgba(ctx: &Context, st: &mut State, surface: u32) -> Option<Vec<u8>> {
        let o = st.objects.get(&surface)?.clone();
        let mut px = vec![0u8; (o.width * o.height * 4) as usize];
        let fmt_ = with(|g| {
            let (owner, target, level) = gl::surface_place(st, surface)?;
            let t = g.texture(ctx, st, owner)?;
            if t.bpt != 4 || t.block {
                return None;
            }
            let (h, f) = (t.h, t.format);
            let layer = if target >= 0x8515 { target - 0x8515 } else { 0 } + t.base;
            g.submit();
            g.emit(
                Op::ReadTexture,
                &[
                    h,
                    level,
                    layer,
                    o.width,
                    o.height,
                    4,
                    px.as_mut_ptr() as u32,
                ],
            );
            g.flush_run();
            g.rec.sync();
            Some(f)
        })??;
        if fmt_ == "bgra8unorm" {
            for p in px.chunks_exact_mut(4) {
                p.swap(0, 2);
            }
        }
        Some(px)
    }

    fn read_back(ctx: &mut Context, st: &mut State, surface: u32, into: u32) {
        let Some(mut px) = Self::read_rgba(ctx, st, surface) else {
            return;
        };
        let (Some(o), Some(dst)) = (st.objects.get(&surface), st.objects.get(&into)) else {
            return;
        };
        if dst.data == 0 || super::format_block(dst.format).1 != 4 {
            return;
        }
        let (pitch, _) = super::image_size(dst.format, dst.width, dst.height);
        for p in px.chunks_exact_mut(4) {
            p.swap(0, 2);
        }
        for y in 0..o.height.min(dst.height) {
            for x in 0..o.width.min(dst.width) {
                let s = &px[((y * o.width + x) * 4) as usize..][..4];
                let at = dst.data + y * pitch + x * 4;
                ctx.memory[at..][..4].copy_from_slice(s);
            }
        }
    }

    fn present(ctx: &mut Context, st: &mut State, backbuffer: u32) -> Frame {
        with(|g| {
            let Some((v, owner)) = g.attachment(ctx, st, backbuffer) else {
                return;
            };
            let t = &g.textures[&owner];
            let (w, h) = (t.width, t.height);
            g.flush_data();
            g.emit(Op::Present, &[v, w, h]);
            g.drawn.clear();
            g.count_frame();
            g.flush_run();
            g.rec.send(true);
        });
        None
    }

    fn show(_ctx: &mut Context, _frame: Frame) {}

    fn set_palette(entries: &[[u8; 4]; 256]) {
        with(|g| g.palette = *entries);
    }

    fn dump_surface(_ctx: &Context, _st: &mut State, _surface: u32, _label: &str) {}

    fn dump_unlocked(ctx: &Context, st: &State, surface: u32) {
        gl::dump_unlocked(ctx, st, surface)
    }
}
