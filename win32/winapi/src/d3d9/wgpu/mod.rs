// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// rotate_surfaces_inner follows Wine's dlls/wined3d/swapchain.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/wined3d/swapchain.c:
//   Copyright 2002-2003 Jason Edmeades
//   Copyright 2002-2003 Raphael Junqueira
//   Copyright 2005 Oliver Stieber
//   Copyright 2007-2008 Stefan Dösinger for CodeWeavers
//   Copyright 2011 Henri Verbeet for CodeWeavers
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! The Direct3D 9 device's WebGPU backend, in the browser: the page runs WebGPU (web/webgpu.ts)
//! from a command stream recorded here (crate::webgpu::rec). Where the GL backend (backend.rs) turns the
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
//!
//! This file is the d3d9 front end; what doesn't know Direct3D (rings, the pass's state,
//! merging, texture arrays' storage, layouts, stats) is the neutral layer, crate::webgpu.

pub(crate) use crate::webgpu::rec::wait_idle;

use super::backend::{Backend, Draw, Element, Frame, decl_elements, fvf_elements, rs, ss, tss};
use super::ffp_wgsl;
use super::format::{self, fmt};
use super::glbackend::{self as gl, invert, transform4, transpose};
use super::pipeline::{self, PipelineKey};
use super::shader::{self, usage};
use super::{Kind, Object, State, ffp, glsl, wgsl};
use crate::fxhash::FxHashMap as HashMap;
use crate::webgpu::neutral::*;
use crate::webgpu::rec::{H, Kind as K, Op, json_str};
use runtime::Context;
use std::fmt::Write;
use std::sync::Mutex;

pub struct WebGpu;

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
    /// Per-subresource `Object::data_gen` last uploaded for D3DPOOL_SYSTEMMEM textures.
    uploaded_gen: Vec<u32>,
    /// `(current_palette, palette_version)` last used to convert a P8/A8P8 texture.
    uploaded_palette: Option<(u32, u64)>,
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
    /// The samplers used and their texture types (vertex modules: vertex samplers 0-3, at
    /// wgsl::VERTEX_SAMPLER_SLOT).
    samplers: u16,
    tex_types: [u8; 16],
    /// Pixel modules: the colour outputs written (wgsl::Translated::outputs).
    outputs: u8,
    /// vs_3_0 modules: the semantics in the extra interpolators (wgsl::sm3_links).
    links: [u16; wgsl::LINKS],
    /// Translated vertex shaders: their input registers.
    inputs: Vec<(u8, u8, u8)>,
    /// Inline `def cN` constants for relative addressing.
    defs: Vec<(u16, [u32; 4])>,
    /// True for ps_1_1..ps_1_4: clamp uploaded `ps_const_f` values once to [-1.0, 1.0].
    clamp_consts: bool,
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
    /// Slots stepped per instance (bit per slot; SetStreamSourceFreq's INSTANCEDATA).
    steps: u8,
    topology: u8,
    strip_index: u8,
    state: PipelineKey,
    colors: [Option<&'static str>; 4],
    /// Targets whose Direct3D format has no alpha (bit per target, no_alpha_target).
    no_alpha: u8,
    /// The pixel module's colour outputs (bit per location).
    outputs: u8,
    depth: Option<&'static str>,
    layout: H,
}

pub struct Gpu {
    /// The neutral layer (crate::webgpu::neutral).
    core: Core,
    /// The page (or the native player) steps vertex buffers per instance ("step":"instance"):
    /// SetStreamSourceFreq instancing is drawn (the "theseus-instancing" feature).
    instancing: bool,
    bc: bool,
    textures: HashMap<u32, Tex>,
    /// Attachment views: (texture owner, level, layer) -> view.
    att_views: HashMap<(u32, u32, u32), H>,
    /// Depth surfaces standing in at another size: (depth owner, width, height) -> texture.
    depth_subst: HashMap<(u32, u32, u32), (H, H)>,
    samplers: HashMap<[u32; 9], H>,
    buffers: HashMap<u32, (H, u32)>,
    modules: HashMap<ModKey, Module>,
    pipelines: HashMap<PipeKey, H>,
    /// Dummy textures for samplers with nothing bound (2D, cube, 3D).
    dummies: [H; 4],
    decls: HashMap<u32, Vec<Element>>,
    vs_dcls: HashMap<u32, Vec<(u8, u8, u8)>>,
    palette: [[u8; 4]; 256],
    /// The screen's palette and the objects converted through it (Backend::set_screen_palette).
    screen_palette: [[u8; 4]; 256],
    screen: Vec<u32>,
    window: (u32, u32),
    /// The vertex stages' position fixup for the current viewport (apply_view, wgsl::FIXUP).
    posfix: [f32; 4],
    /// Owner -> (class, chunk index) of an arrayed texture, to free its layer.
    array_of: HashMap<u32, ((u32, u32, &'static str, u32), usize)>,
    /// 1x1 textures (by format) a presented frame's pixel is copied into to be read back
    /// (probe_present).
    probe: HashMap<&'static str, H>,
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

/// Render target formats with no alpha in Direct3D, which WebGPU may store in a format that has
/// one (X8R8G8B8 as bgra8unorm): blending reads their alpha as 1, whatever was written.
fn no_alpha_target(format: u32) -> bool {
    matches!(
        format,
        fmt::X8R8G8B8 | fmt::X8B8G8R8 | fmt::R8G8B8 | fmt::R5G6B5 | fmt::X1R5G5B5 | fmt::X4R4G4B4
    )
}

// provenance: wine-informed dlls/wined3d/context_vk.c vk_blend_factor_from_wined3d
/// A blend factor (D3DBLEND) as it is against a target whose alpha is 1: DESTALPHA is ONE,
/// INVDESTALPHA ZERO, SRCALPHASAT (min(As, 1 - Ad)) ZERO.
// Wine: dlls/wined3d/context_vk.c vk_blend_factor_from_wined3d (dst_format->alpha_size)
fn opaque_dst_factor(b: u32) -> u32 {
    match b {
        7 => 2,
        8 | 11 => 1,
        b => b,
    }
}

// provenance: wine-informed dlls/wined3d/stateblock.c wined3d_device_apply_stateblock
/// Target `i`'s blend (None: off) and write mask in a pipeline: Direct3D 9 has one blend state
/// for every target, a write mask per target (COLORWRITEENABLE1-3); a target the pixel stage
/// doesn't write gets mask 0 (WebGPU wants that), a 32-bit float target no blending (it needs a
/// feature; CheckDeviceFormat refuses QUERY_POSTPIXELSHADER_BLENDING for them), a target without
/// alpha DESTALPHA as ONE.
// Wine: dlls/wined3d/stateblock.c wined3d_device_apply_stateblock (desc.rt[i]),
// dlls/wined3d/context_vk.c wined3d_context_vk_update_blend_state
fn target_state(
    s: &PipelineKey,
    i: usize,
    format: &str,
    no_alpha: bool,
    outputs: u8,
) -> (Option<pipeline::Blend>, u32) {
    let mask = if outputs & (1 << i) != 0 {
        (s.color_mask >> (4 * i)) as u32 & 15
    } else {
        0
    };
    let blend = s.blend.filter(|_| blendable(format)).map(|mut b| {
        if no_alpha {
            for f in [&mut b.src, &mut b.dst, &mut b.src_alpha, &mut b.dst_alpha] {
                *f = opaque_dst_factor(*f);
            }
        }
        b
    });
    (blend, mask)
}

// provenance: wine-informed dlls/wined3d/stateblock.c wined3d_sampler_desc_from_sampler_states
/// A sampler's maximum anisotropy (1: none): D3DSAMP_MAXANISOTROPY (up to 16, MaxAnisotropy) when
/// a filter is D3DTEXF_ANISOTROPIC, on a filterable texture with linear mipmaps (WebGPU
/// requires every filter linear for anisotropy).
// Wine: dlls/wined3d/stateblock.c wined3d_sampler_desc_from_sampler_states (max_anisotropy)
fn anisotropy(s: &[u32; 14], levels: u32, filterable: bool) -> u32 {
    let asked = [ss::MAGFILTER, ss::MINFILTER, ss::MIPFILTER]
        .iter()
        .any(|&f| s[f] == 3);
    let linear_mips = levels > 1 && s[ss::MIPFILTER] >= 2;
    if asked && filterable && linear_mips {
        s[ss::MAXANISOTROPY].clamp(1, 16)
    } else {
        1
    }
}

// provenance: wine-informed dlls/wined3d/wined3d_private.h wined3d_viewport_get_z_range
/// A viewport's depth range (MinZ, MaxZ as float bits) as WebGPU takes it: inside [0, 1], and
/// MaxZ at least MinZ + 0.001 as in wined3d (from tests of Windows): WebGPU refuses a MinZ
/// above MaxZ, and a refused setViewport loses the frame.
// Wine: dlls/wined3d/wined3d_private.h wined3d_viewport_get_z_range
fn depth_range(minz: u32, maxz: u32) -> (f32, f32) {
    let finite = |v: f32| if v.is_nan() { 0.0 } else { v };
    let minz = finite(f32::from_bits(minz)).clamp(0.0, 1.0);
    let maxz = finite(f32::from_bits(maxz))
        .max(minz + 0.001)
        .clamp(minz, 1.0);
    (minz, maxz)
}

/// A part of a level to upload: the region (x, y, width, height) of the texture, and the
/// guest bytes from `offset` (`len` of them, `rows` rows or block rows at the level's pitch).
#[derive(Debug, PartialEq)]
pub(super) struct SubRect {
    pub(super) region: [u32; 4],
    pub(super) offset: u32,
    pub(super) len: u32,
    pub(super) rows: u32,
}

/// The upload of rectangle `r` (left, top, right, bottom) of a `size` level of `format` at
/// `pitch`; for BC blocks uploaded as they are (`blocks`), the region is in whole blocks (WebGPU
/// copies them so, up to the level's block-rounded size). None when the rectangle is empty or
/// is the whole level (the whole upload does).
pub(super) fn sub_rect(
    format: u32,
    size: (u32, u32),
    pitch: u32,
    r: [u32; 4],
    blocks: bool,
) -> Option<SubRect> {
    let (bw, bh, bytes) = super::format_block_dim(format);
    let [l, t, rr, b] = r;
    if l >= rr || t >= b || rr > size.0 || b > size.1 || (l, t, rr, b) == (0, 0, size.0, size.1) {
        return None;
    }
    // (From guest sizes and a locked rect: computed checked, an overflow uploading the level whole.)
    let (bl, bt) = (l.checked_div(bw)?, t.checked_div(bh)?);
    let (bw_cnt, bh_cnt) = (
        rr.div_ceil(bw).checked_sub(bl)?,
        b.div_ceil(bh).checked_sub(bt)?,
    );
    let offset = bt.checked_mul(pitch)?.checked_add(bl.checked_mul(bytes)?)?;
    let len = bh_cnt
        .checked_sub(1)?
        .checked_mul(pitch)?
        .checked_add(bw_cnt.checked_mul(bytes)?)?;
    let region = if blocks {
        [
            bl.checked_mul(bw)?,
            bt.checked_mul(bh)?,
            bw_cnt.checked_mul(bw)?,
            bh_cnt.checked_mul(bh)?,
        ]
    } else {
        [l, t, rr.checked_sub(l)?, b.checked_sub(t)?]
    };
    Some(SubRect {
        region,
        offset,
        len,
        rows: bh_cnt,
    })
}

/// Overlay `def cN` constants into the float-constant slice `base..base + n` of a uniform block,
/// ignoring any `def cN` with `N >= n` so adjacent `ints`/`bools` slots are never overwritten.
pub(super) fn overlay_defs(b: &mut [[u32; 4]], base: usize, n: usize, defs: &[(u16, [u32; 4])]) {
    for &(idx, bits) in defs {
        let idx = idx as usize;
        if idx < n
            && let Some(slot) = b.get_mut(base.saturating_add(idx))
        {
            *slot = bits;
        }
    }
}

/// The pipeline's vertex buffers as the page takes them: per slot its stride, attributes
/// (location, format, offset) and, for slots in `steps`, "step":"instance".
fn buffers_json(strides: &[u32], attrs: &[Attr], steps: u8) -> String {
    let mut bufs = String::new();
    for (slot, stride) in strides.iter().enumerate() {
        let mut a = String::new();
        for x in attrs.iter().filter(|x| x.1 as usize == slot) {
            if !a.is_empty() {
                a.push(',');
            }
            let _ = write!(a, r#"[{},"{}",{}]"#, x.0, x.2, x.3);
        }
        if !bufs.is_empty() {
            bufs.push(',');
        }
        let step = if steps & (1 << slot) != 0 {
            r#","step":"instance""#
        } else {
            ""
        };
        let _ = write!(bufs, r#"{{"stride":{stride},"attrs":[{a}]{step}}}"#);
    }
    bufs
}

/// A cube texture's child `i`: its (level, face). The children are each face's levels in turn,
/// `per_face` of them: the texture's levels, but for an AUTOGENMIPMAP texture's one (its
/// texture has the generated chain under it).
pub(super) fn child_place(i: u32, per_face: u32) -> (u32, u32) {
    let n = per_face.max(1);
    (i % n, i / n)
}

/// Whether an instanced draw of `n` instances fits the frame part's buffers: its `n` headers
/// after the `hd_len` there are, and its instance streams (padded `strides`) copied to scratch at
/// an offset of at least (the header index) × (the largest stride), after the `scratch_len` bytes
/// there are, with 1 MB to spare. `n` is the guest's instance count (up to 2^23) and a stride up
/// to 2^16, so the sizes are computed checked: one that overflows has no room.
fn inst_room(hd_len: usize, scratch_len: usize, n: u32, strides: &[u32]) -> bool {
    let fits = || -> Option<bool> {
        let hd = u64::try_from(hd_len).ok()?.checked_add(n as u64)?;
        let max = strides.iter().copied().max().unwrap_or(0) as u64;
        let sum = strides
            .iter()
            .try_fold(0u64, |a, &s| a.checked_add(s as u64))?;
        let back = hd.checked_mul(max)?;
        let copies = (n as u64).checked_mul(sum)?;
        let need = u64::try_from(scratch_len)
            .ok()?
            .max(back)
            .checked_add(copies)?
            .checked_add(1 << 20)?;
        Some(
            hd.checked_mul(16)?.checked_add(16)? <= HD_BYTES as u64 && need <= SCRATCH_BYTES as u64,
        )
    };
    fits().unwrap_or(false)
}

/// The blits that generate a `levels`-level chain of a `w`x`h` texture: per level from 1, the
/// level above's size and its own.
fn mip_chain(w: u32, h: u32, levels: u32) -> Vec<(u32, u32, u32, u32)> {
    (1..levels)
        .map(|l| {
            let s = |v: u32, l: u32| (v >> l).max(1);
            (s(w, l - 1), s(h, l - 1), s(w, l), s(h, l))
        })
        .collect()
}

// provenance: wine-informed dlls/wined3d/ffp_gl.c state_depthbias
/// A pipeline's depthBias and depthBiasSlopeScale from D3DRS_DEPTHBIAS and
/// D3DRS_SLOPESCALEDEPTHBIAS (`bias`, float bits): Direct3D's bias is in depth units of [0, 1],
/// WebGPU's in the depth format's r-steps (16777215 for 24-bit unorm, 65535 for 16-bit unorm;
/// unlike GL where `glPolygonOffset` varies by driver and is probed in `backend.rs`). Triangles
/// only (WebGPU refuses it for points and lines).
// Wine: dlls/wined3d/ffp_gl.c state_depthbias (the scale for the format's depth bits)
fn depth_bias(bias: Option<super::pipeline::DepthBias>, format: &str, tri: bool) -> (i32, f32) {
    match bias.filter(|_| tri) {
        // Direct3D's bias is in depth units; WebGPU's in the format's steps (a d3d8 ZBIAS
        // already is: DepthBias::steps_of).
        Some(b) => {
            let max = if format.starts_with("depth16") {
                65535.0
            } else {
                16777215.0
            };
            (b.steps_of(max).round() as i32, f32::from_bits(b.slope))
        }
        None => (0, 0.0),
    }
}

/// Whether a draw is DrawIndexedPrimitive(UP): the draws SetStreamSourceFreq instances.
fn indexed_draw(d: &Draw) -> bool {
    d.indexed.is_some() || d.up_indices.is_some()
}

/// The first vertex a direct draw reads: an indexed draw's base vertex `start` (which may be
/// negative) plus its lowest index `first`; a plain draw's `first`.
fn first_vertex(start: i32, first: u64, indexed: bool) -> u64 {
    if indexed {
        (start as i64 + first as i64).max(0) as u64
    } else {
        first
    }
}

/// A vertex stream's bytes re-strided to `to` bytes a vertex (WebGPU wants strides that are a
/// multiple of 4; Direct3D allows any, MaxStreamStride 255): each vertex's `from` bytes, then
/// zeros.
fn restride(bytes: &[u8], from: u32, to: u32) -> Vec<u8> {
    if from == 0 || from == to {
        return bytes.to_vec();
    }
    let mut out = Vec::with_capacity(bytes.len() / from as usize * to as usize + to as usize);
    for v in bytes.chunks(from as usize) {
        out.extend_from_slice(v);
        out.resize(out.len() + (to as usize - v.len()), 0);
    }
    out
}

/// A shader's sampler types from its dcls: 0 2D, 1 cube, 2 volume.
fn sampler_types(sh: &shader::Shader) -> [u8; 16] {
    let mut tex_types = [0; 16];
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
    tex_types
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
        #[cfg(target_family = "wasm")]
        let features = host::env_var("THESEUS_WEBGPU_FEATURES").unwrap_or_default();
        #[cfg(not(target_family = "wasm"))]
        let features = crate::webgpu::native::features().join(",");
        let instancing = features.split(',').any(|f| f == "theseus-instancing");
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
        let core = Core::new(w, h);
        let rec = &core.rec;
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
            core,
            instancing,
            bc,
            textures: HashMap::default(),
            att_views: HashMap::default(),
            depth_subst: HashMap::default(),
            samplers: HashMap::default(),
            buffers: HashMap::default(),
            modules: HashMap::default(),
            pipelines: HashMap::default(),
            dummies,
            decls: HashMap::default(),
            vs_dcls: HashMap::default(),
            palette: [[255; 4]; 256],
            screen_palette: [[255; 4]; 256],
            screen: Vec::new(),
            window: (w, h),
            posfix: [1.0, 1.0, 0.0, 0.0],
            array_of: HashMap::default(),
            probe: HashMap::default(),
        }
    }

    // ---- Textures.

    /// The WebGPU texture of `owner` (texture, cube, volume texture or standalone surface), made
    /// on first use, with the levels written since uploaded.
    fn texture(&mut self, ctx: &Context, st: &mut State, owner: u32) -> Option<&Tex> {
        let o = st.objects.get(&owner)?.clone();
        let sysmem = o.pool == super::D3DPOOL_SYSTEMMEM;
        if !self.textures.contains_key(&owner) {
            let t = self.make_texture(st, owner, &o)?;
            let is_depth = t.is_depth;
            self.textures.insert(owner, t);
            // Contents written before the texture existed. SYSTEMMEM tracks upload freshness via
            // data_gen/uploaded_gen so Object::dirty stays intact for UpdateTexture. Depth
            // textures cannot be uploaded via writeTexture; avoid falsely marking an unwritten
            // lockable depth buffer dirty on read_back.
            if !sysmem && !is_depth {
                let parts = if o.children.is_empty() {
                    vec![owner]
                } else {
                    o.children.clone()
                };
                for c in parts {
                    if let Some(co) = st.objects.get_mut(&c)
                        && co.data != 0
                    {
                        super::mark_dirty(co);
                    }
                }
            }
        }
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
        // (A cube's children: each face's levels in turn.)
        let per_face = if o.kind == Some(Kind::CubeTexture) {
            parts.len() as u32 / 6
        } else {
            parts.len() as u32
        };
        for (i, part) in parts.iter().enumerate() {
            let Some(po) = st.objects.get_mut(part) else {
                continue;
            };
            if po.data == 0 {
                continue;
            }
            let rect = if sysmem {
                let Some(t) = self.textures.get_mut(&owner) else {
                    continue;
                };
                if !super::sysmem_needs_upload(&mut t.uploaded_gen, i, po.data_gen) && !pal_changed
                {
                    continue;
                }
                None
            } else {
                if !po.dirty && !pal_changed {
                    continue;
                }
                // Note (H63): if `po.locks != 0` (draw interleaved between LockRect and UnlockRect),
                // we upload the current bytes as Wine does, and `unlock_rect_locked` / `unlock_box_locked`
                // re-marks `dirty` on unlock when locked for writing so later writes are never lost.
                po.dirty = false;
                let rect = po.dirty_rect.take();
                if pal_changed { None } else { rect }
            };
            let po = po.clone();
            self.upload_level(ctx, owner, i as u32, per_face, &po, rect);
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
        // AUTOGENMIPMAP: the generated chain under the one level the program sees.
        let levels = levels.max(o.gen_levels).max(1);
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
                    self.core
                        .warn_once(format!("format {:#x} has no WebGPU format", o.format));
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
        if self.core.texarray
            && ty == 0
            && o.kind == Some(Kind::Texture)
            && o.gen_levels == 0
            && !render
            && !is_depth
            && o.usage & 0x200 == 0
        {
            // (Not D3DUSAGE_DYNAMIC: rewritten often, a layer would cost an array's sync.)
            let class = (o.width.max(1), o.height.max(1), format, levels);
            let (h, view, base, chunk) = self.core.array_layer(class, usage, bpt, block);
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
                uploaded_gen: Vec::new(),
                uploaded_palette: None,
            });
        }
        let (dim, layers) = match ty {
            1 => ("2d", 6),
            2 => ("3d", o.depth.max(1)),
            _ => ("2d", 1),
        };
        let h = self.core.rec.create(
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
        let view = self.core.rec.create(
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
            uploaded_gen: Vec::new(),
            uploaded_palette: None,
        })
    }

    /// Upload part `i` of `owner` (a level, or a cube face's level) from guest memory.
    /// Upload level (or cube face level) `i` of `owner` from guest memory: all of it, or the
    /// rectangle LockRect handed out (`rect`, Object::dirty_rect; whole blocks for DXT).
    fn upload_level(
        &mut self,
        ctx: &Context,
        owner: u32,
        i: u32,
        per_face: u32,
        po: &Object,
        rect: Option<[u32; 4]>,
    ) {
        let t = &self.textures[&owner];
        let (h, upload, bpt, block, ty) = (t.h, t.upload, t.bpt, t.block, t.ty);
        if upload != Upload::None && self.core.used_tex.contains(&h) {
            if let Some(s) = self.core.stats.as_mut() {
                s.hazard_submits += 1;
            }
            self.core.submit();
        }
        let t = &self.textures[&owner];
        let (level, layer) = if ty == 1 {
            child_place(i, per_face)
        } else {
            (i, t.base)
        };
        let (pitch, slice) = super::image_size(po.format, po.width, po.height);
        let (w, hgt) = (po.width.max(1), po.height.max(1));
        let depth = if ty == 2 { po.depth.max(1) } else { 1 };
        let mem = &ctx.memory;
        // Part of a 2D level (a volume's upload is whole).
        if let Some(r) = rect.filter(|_| depth == 1 && upload != Upload::None)
            && let Some(sub) = sub_rect(po.format, (w, hgt), pitch, r, block)
        {
            // (Within the level's guest bytes, sub_rect's; else nothing is uploaded.)
            let Some(src) = po
                .data
                .checked_add(sub.offset)
                .and_then(|a| mem.bytes.get(a as usize..)?.get(..sub.len as usize))
            else {
                return;
            };
            let [x, y, sw, sh] = sub.region;
            match upload {
                Upload::Raw => {
                    self.core.emit_bytes(
                        Op::WriteTexture,
                        &[h, level, layer, x, y, sw, sh, 1, pitch, sub.rows],
                        src,
                    );
                    self.core.count_write(src.len());
                }
                Upload::Convert(f) => {
                    let px = format::convert(&f, src, pitch as usize, sw, sh, &self.palette);
                    let px = if f.internal == format::GL_RGB8 {
                        px.chunks_exact(3)
                            .flat_map(|p| [p[0], p[1], p[2], 255])
                            .collect()
                    } else {
                        px
                    };
                    self.core.emit_bytes(
                        Op::WriteTexture,
                        &[h, level, layer, x, y, sw, sh, 1, sw.saturating_mul(bpt), sh],
                        &px,
                    );
                    self.core.count_write(px.len());
                }
                Upload::None => {}
            }
            return;
        }
        match upload {
            Upload::None => super::note_depth_upload_skipped(po.format),
            Upload::Raw if block => {
                let Some(src) = crate::guest::bytes(mem, po.data, slice as usize) else {
                    // (The level's own heap block, sized by its format: a range outside the guest
                    // memory is a bug of ours; the level isn't uploaded.)
                    log::error!(
                        "d3d9: texture {owner:#x} part {i}: data {:#x} isn't guest memory",
                        po.data
                    );
                    return;
                };
                let (bw, bh) = (w.div_ceil(4), hgt.div_ceil(4));
                self.core.emit_bytes(
                    Op::WriteTexture,
                    &[h, level, layer, 0, 0, bw * 4, bh * 4, 1, pitch, bh],
                    src,
                );
                self.core.count_write(src.len());
            }
            Upload::Raw => {
                let Some(src) = crate::guest::bytes(mem, po.data, (slice * depth) as usize) else {
                    // (The level's own heap block, sized by its format: a range outside the guest
                    // memory is a bug of ours; the level isn't uploaded.)
                    log::error!(
                        "d3d9: texture {owner:#x} part {i}: data {:#x} isn't guest memory",
                        po.data
                    );
                    return;
                };
                self.core.emit_bytes(
                    Op::WriteTexture,
                    &[h, level, layer, 0, 0, w, hgt, depth, pitch, hgt],
                    src,
                );
                self.core.count_write(src.len());
            }
            Upload::Convert(f) => {
                let mut all = Vec::new();
                for z in 0..depth {
                    let Some(src) = crate::guest::bytes(mem, po.data + z * slice, slice as usize)
                    else {
                        // (The level's own heap block, sized by its format: a range outside the guest
                        // memory is a bug of ours; the level isn't uploaded.)
                        log::error!(
                            "d3d9: texture {owner:#x} part {i}: data {:#x} isn't guest memory",
                            po.data
                        );
                        return;
                    };
                    let palette = if self.screen.contains(&owner) {
                        &self.screen_palette
                    } else {
                        &self.palette
                    };
                    let px = format::convert(&f, src, pitch as usize, w, hgt, palette);
                    if f.internal == format::GL_RGB8 {
                        for p in px.chunks_exact(3) {
                            all.extend_from_slice(&[p[0], p[1], p[2], 255]);
                        }
                    } else {
                        all.extend_from_slice(&px);
                    }
                }
                self.core.emit_bytes(
                    Op::WriteTexture,
                    &[h, level, layer, 0, 0, w, hgt, depth, w * bpt, hgt],
                    &all,
                );
                self.core.count_write(all.len());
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
        self.core.used_tex.insert(th);
        if let Some(&v) = self.att_views.get(&(owner, level, layer)) {
            return Some((v, owner));
        }
        let aspect = "";
        let v = self.core.rec.create(
            K::View,
            &format!(r#"{{"tex":{th},"dim":"2d","mip":{level},"mips":1,"layer":{layer},"layers":1{aspect}}}"#),
        );
        self.att_views.insert((owner, level, layer), v);
        Some((v, owner))
    }

    /// A view of one level and layer of `owner`'s texture (attachment views, cached).
    fn level_view(&mut self, owner: u32, th: H, level: u32, layer: u32) -> H {
        if let Some(&v) = self.att_views.get(&(owner, level, layer)) {
            return v;
        }
        let v = self.core.rec.create(
            K::View,
            &format!(
                r#"{{"tex":{th},"dim":"2d","mip":{level},"mips":1,"layer":{layer},"layers":1}}"#
            ),
        );
        self.att_views.insert((owner, level, layer), v);
        v
    }

    // provenance: wine-informed dlls/wined3d/texture.c wined3d_texture_generate_mipmaps
    /// Generate an AUTOGENMIPMAP texture's levels 1.. from level 0: each level drawn from the
    /// one above through the linear blit (a 2x2 box filter at half size, as wined3d's
    /// D3DTEXF_LINEAR generation).
    // Wine: dlls/wined3d/texture.c wined3d_texture_generate_mipmaps (blitter, linear filter)
    fn gen_mips(&mut self, ctx: &Context, st: &mut State, tex: u32) {
        let faces = if st
            .objects
            .get(&tex)
            .is_some_and(|o| o.kind == Some(Kind::CubeTexture))
        {
            6
        } else {
            1
        };
        let Some(t) = self.texture(ctx, st, tex) else {
            return;
        };
        if t.levels < 2 || t.block || t.ty == 2 {
            return;
        }
        let (th, levels, base, w, h) = (t.h, t.levels, t.base, t.width, t.height);
        self.core.used_tex.insert(th);
        for face in 0..faces {
            for (l, &(sw, sh, dw, dh)) in mip_chain(w, h, levels).iter().enumerate() {
                let l = l as u32 + 1;
                let sv = self.level_view(tex, th, l - 1, base + face);
                let dv = self.level_view(tex, th, l, base + face);
                self.core
                    .emit(Op::Blit, &[sv, dv, 0, 0, sw, sh, 0, 0, dw, dh, 1]);
            }
        }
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
                            let t = self.core.rec.create(
                                K::Texture,
                                &format!(
                                    r#"{{"w":{},"h":{},"d":1,"levels":1,"format":"{f}","dim":"2d","usage":{},"label":"depth stand-in"}}"#,
                                    size.0,
                                    size.1,
                                    TEX_USAGE_RENDER
                                ),
                            );
                            let v = self.core.rec.create(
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
        if self.core.cur.targets != Some(key) {
            self.core.emit(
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
            self.core.cur.targets = Some(key);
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
        let (minz, maxz) = depth_range(minz, maxz);
        let vp = [
            (x as f32).to_bits(),
            (y as f32).to_bits(),
            (w as f32).to_bits(),
            (h as f32).to_bits(),
            minz.to_bits(),
            maxz.to_bits(),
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
        if self.core.cur.viewport != Some(vp) {
            self.core.emit(Op::Viewport, &vp);
            self.core.cur.viewport = Some(vp);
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
        if self.core.cur.scissor != Some(sc) {
            self.core.emit(Op::Scissor, &sc);
            self.core.cur.scissor = Some(sc);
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
                        samplers: t.samplers,
                        tex_types: sampler_types(&sh),
                        outputs: 0,
                        links: t.links,
                        inputs: t.inputs,
                        defs: t.defs,
                        clamp_consts: false,
                    },
                )
            }
            ModKey::Ps(obj, k) => {
                let sh = shader::parse(&shader::tokens(&st.objects.get(&obj)?.blob))
                    .map_err(|e| log::error!("d3d9: pixel shader {obj:#x}: {e}"))
                    .ok()?;
                let clamp_consts = sh.version.num() < 0x0200;
                let t = wgsl::pixel(&sh, k).ok()?;
                // Texture types as the translation saw them (shader model 2+: its dcls).
                let mut tex_types = k.tex_types;
                if tex_types == [0; 16] {
                    tex_types = sampler_types(&sh);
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
                        outputs: t.outputs,
                        links: [0; wgsl::LINKS],
                        inputs: Vec::new(),
                        defs: t.defs,
                        clamp_consts,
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
                        outputs: 0,
                        links: [0; wgsl::LINKS],
                        inputs: Vec::new(),
                        defs: Vec::new(),
                        clamp_consts: false,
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
                        size: ffp_wgsl::ps_size(&k),
                        layout: wgsl::Layout::default(),
                        samplers: ffp_wgsl::samplers(&k),
                        tex_types,
                        outputs: 1,
                        links: [0; wgsl::LINKS],
                        inputs: Vec::new(),
                        defs: Vec::new(),
                        clamp_consts: false,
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
        let h = self.core.rec.create(
            K::Shader,
            &format!(r#"{{"label":"{label}","code":{}}}"#, json_str(&code)),
        );
        self.modules.insert(key, Module { h, ..m });
        self.modules.get(&key)
    }

    fn pipeline(&mut self, k: PipeKey) -> H {
        if let Some(&p) = self.pipelines.get(&k) {
            return p;
        }
        let bufs = buffers_json(&k.strides, &k.attrs, k.steps);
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
                let (bias, slope) = depth_bias(s.bias, f, tri);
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
            let (blend, mask) = target_state(s, i, f, k.no_alpha & (1 << i) != 0, k.outputs);
            if blend.is_none() && s.blend.is_some() && mask != 0 {
                // CheckDeviceFormat refuses QUERY_POSTPIXELSHADER_BLENDING for these.
                crate::faked::faked!(
                    kind: "flag",
                    "d3d9",
                    "ALPHABLENDENABLE on a 32-bit float render target ignored"
                );
            }
            let blend = match blend {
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
            let _ = write!(
                targets,
                r#"{{"format":"{f}","blend":{blend},"mask":{mask}}}"#
            );
        }
        let json = format!(
            r#"{{"layout":{},"vs":{},"fs":{},"buffers":[{bufs}],"topology":"{topo}"{strip},"cull":"{cull}","depth":{depth},"targets":[{targets}]}}"#,
            k.layout, k.vs, k.ps
        );
        let p = self.core.rec.create(K::Pipeline, &json);
        self.pipelines.insert(k, p);
        p
    }

    fn sampler(&mut self, s: &[u32; 14], levels: u32, filterable: bool, lod: u32) -> H {
        let lin = |v: u32| filterable && v >= 2;
        let mip = if levels > 1 { s[ss::MIPFILTER] } else { 0 };
        let base = lod.min(levels.saturating_sub(1));
        let aniso = anisotropy(s, levels, filterable);
        if aniso == 1
            && filterable
            && [ss::MAGFILTER, ss::MINFILTER, ss::MIPFILTER]
                .iter()
                .any(|&f| s[f] == 3)
            && s[ss::MAXANISOTROPY] > 1
        {
            // WebGPU filters anisotropically only with linear mipmaps.
            crate::faked::faked!(
                kind: "flag",
                "d3d9",
                "D3DTEXF_ANISOTROPIC without a linear mip filter (or mipmaps) filtered without anisotropy"
            );
        }
        let lod_key = if mip == 0 {
            base << 16
        } else {
            s[ss::MAXMIPLEVEL].max(base).saturating_add(1) | (1 << 31)
        };
        let key = [
            (lin(s[ss::MAGFILTER]) || aniso > 1) as u32,
            (lin(s[ss::MINFILTER]) || aniso > 1) as u32,
            (filterable && mip >= 2) as u32,
            s[ss::ADDRESSU],
            s[ss::ADDRESSV],
            s[ss::ADDRESSW],
            lod_key,
            filterable as u32,
            aniso,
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
        // No mip filter: base level only. With mip filter: max(MAXMIPLEVEL, base)..end.
        let (lmin, lmax) = if mip == 0 {
            (base as f32, base as f32)
        } else {
            (s[ss::MAXMIPLEVEL].max(base) as f32, 32.0)
        };
        let h = self.core.rec.create(
            K::Sampler,
            &format!(
                r#"{{"mag":"{}","min":"{}","mip":"{}","u":"{}","v":"{}","w":"{}","lodMin":{lmin},"lodMax":{lmax},"aniso":{aniso}}}"#,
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
                    self.core.emit(Op::Discard, &[h]);
                    // A fresh buffer on the page: what earlier draws read is elsewhere, and it
                    // has to be bound again (the page binds buffers, not handles).
                    self.core.drawn.remove(&h);
                    for v in self.core.cur.vbs.iter_mut() {
                        if v.is_some_and(|v| v.0 == h) {
                            *v = None;
                        }
                    }
                    if self.core.cur.ib.is_some_and(|i| i.0 == h) {
                        self.core.cur.ib = None;
                    }
                }
                // Only upload what this draw reads (`need`) of the ranges locked since. While
                // the buffer stays mapped (`o.locks > 0`), keep `o.locked` intact so later draws
                // under the same Lock see newly written vertices (Wine: dlls/d3d9/tests/visual.c
                // test_draw_mapped_buffer).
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
                    writes.push((a, b));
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
                h
            }
            None => {
                let usage = BUF_COPY_DST | if index { BUF_INDEX } else { BUF_VERTEX };
                let h = self.core.rec.create(
                    K::Buffer,
                    &format!(r#"{{"size":{size4},"usage":{usage},"label":"d3d9 {obj:#x}"}}"#),
                );
                if o.locks == 0 {
                    o.locked.clear();
                }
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
            && let Some(r) = self.core.drawn.get(&h)
            && writes
                .iter()
                .any(|&(a, b)| r.iter().any(|&(x, y)| a < y && x < b))
        {
            self.core.submit();
            if let Some(s) = self.core.stats.as_mut() {
                s.hazard_submits += 1;
            }
        }
        // What this draw reads.
        let (lo, hi) = (need.0.min(size4), need.0.saturating_add(need.1).min(size4));
        if lo < hi {
            let r = self.core.drawn.entry(h).or_default();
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
            // (Inside the buffer's own heap block: a range outside the guest memory is a bug of
            // ours, not written.)
            let Some(bytes) = crate::guest::bytes(&ctx.memory, data + a4, (b4 - a4) as usize)
            else {
                log::error!("d3d9: buffer at {data:#x} range {a4:#x}..{b4:#x} isn't guest memory");
                continue;
            };
            self.core.emit_bytes(Op::WriteBuffer, &[h, a4], bytes);
            if let Some(s) = self.core.stats.as_mut() {
                s.writes += 1;
                s.write_bytes += bytes.len() as u64;
            }
        }
        Some(h)
    }

    // ---- Draws.

    // provenance: wine-informed dlls/d3d9/device.c d3d9_device_DrawIndexedPrimitive
    fn draw(&mut self, ctx: &Context, st: &mut State, d: &Draw) {
        // Hardware instancing (SetStreamSourceFreq): an indexed draw draws stream 0's frequency
        // of instances, INSTANCEDATA streams stepping once per instance.
        // Wine: dlls/d3d9/device.c d3d9_device_DrawIndexedPrimitive (streams[0].frequency),
        // dlls/wined3d/context.c (INSTANCEDATA: divisor 1)
        let asked = if indexed_draw(d) {
            (st.stream_freq[0] & 0x7f_ffff).max(1)
        } else {
            1
        };
        // The instance streams bound (padded strides): what the instances' copies may take.
        let inst_strides: Vec<u32> = (1..16u32)
            .filter(|&s| {
                d.up.is_none()
                    && st
                        .stream_freq
                        .get(s as usize)
                        .is_some_and(|f| f & super::STREAMSOURCE_INSTANCEDATA != 0)
            })
            .filter_map(|s| st.streams.get(&s).map(|v| v.2.saturating_add(3) & !3))
            .collect();
        let mut instances = if self.instancing { asked } else { 1 };
        let inst_room =
            |core: &Core, n: u32| inst_room(core.hd.len(), core.scratch.len(), n, &inst_strides);
        // Room for this draw's blocks, headers and scratch, or submit first (before anything of
        // the draw is recorded: a submit forgets what the frame part's draws use).
        if self.core.data.len() * 16 + 16384 > DATA_BYTES as usize
            || self.core.hd.len() * 16 + 16 > HD_BYTES as usize
            || self.core.scratch.len() + (1 << 20) > SCRATCH_BYTES as usize
            || !inst_room(&self.core, instances)
        {
            self.core.submit();
        }
        while instances > 1 && !inst_room(&self.core, instances) {
            instances /= 2;
        }
        if instances < asked && self.instancing {
            crate::faked::faked!(
                "d3d9",
                "instanced draw beyond the frame's buffers: fewer instances drawn"
            );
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
        // User clip planes enabled (D3DRS_CLIPPING and D3DRS_CLIPPLANEENABLE).
        // Wine: dlls/wined3d/stateblock.c wined3d_device_apply_stateblock (WINED3D_RS_CLIPPING)
        let clip_mask = if st.render_states[rs::CLIPPING] != 0 {
            (st.render_states[rs::CLIPPLANEENABLE] & 0x3f) as u8
        } else {
            0
        };
        let vs_obj = gl::vertex_shader_in_use(st, &elems);
        let ps_obj = st
            .objects
            .get(&st.pixel_shader)
            .filter(|o| o.kind == Some(Kind::PixelShader) && !o.blob.is_empty())
            .map(|_| st.pixel_shader);
        // Attribute locations: (location, element).
        let (mut vs_key, locations): (ModKey, Vec<(u32, Element)>) = match vs_obj {
            Some(obj) => {
                let dcls = self
                    .vs_dcls
                    .entry(obj)
                    .or_insert_with(|| {
                        st.objects
                            .get(&obj)
                            .map_or(Vec::new(), |o| gl::vs_input_dcls(&o.blob))
                    })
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
                // Vertex texture samplers (D3DVERTEXTEXTURESAMPLER0-3 at 16-19).
                for n in 0..4 {
                    key.fixups[n] = self.stage_fixup(st, wgsl::VERTEX_SAMPLER_SLOT as usize + n);
                }
                key.clip = clip_mask;
                (ModKey::Vs(obj, key), locs)
            }
            None => {
                let mut k = gl::Backend::ffp_vs_key(st, &elems);
                // Pretransformed vertices aren't clipped by user planes.
                k.clip = if k.rhw { 0 } else { clip_mask };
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
        let mut ps_sm3 = false;
        let (common, ver) = frag_state(st, ps_obj, vertex_fog);
        let ps_key = match ps_obj {
            Some(obj) => {
                let mut key = glsl::PsKey {
                    common,
                    ..Default::default()
                };
                ps_sm3 = ver >= 0x0300;
                for i in 0..16 {
                    if let Some((ty, _)) = gl::Backend::stage_texture(st, i) {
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
                k.common = common;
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
        let fog_vs = FogVs {
            shader: matches!(vs_key, ModKey::Vs(..)),
            rhw_flat_z: matches!(vs_key, ModKey::FfpVs(k, _) if k.rhw_flat_z),
        };
        note_table_fog(st, common.fog, fog_vs);
        let Some(vm) = self.module(st, vs_key) else {
            return;
        };
        // The extra interpolators: a vs_3_0's links and the clip distances share LINKS
        // locations; past them, the clip planes are left out.
        if let ModKey::Vs(o, mut k) = vs_key
            && k.clip != 0
            && vm.links.iter().filter(|&&c| c != 0).count() + wgsl::clip_vec4s(k.clip) > wgsl::LINKS
        {
            crate::faked::faked!(
                "d3d9",
                "user clip planes with a vs_3_0 using every extra interpolator: not clipped"
            );
            k.clip = 0;
            vs_key = ModKey::Vs(o, k);
        }
        let Some(vm) = self.module(st, vs_key) else {
            return;
        };
        // The clip distance interpolators the pixel stage tests.
        let clip = match vs_key {
            ModKey::Vs(_, k) => wgsl::clip_vec4s(k.clip) as u8,
            ModKey::FfpVs(k, _) => wgsl::clip_vec4s(k.clip) as u8,
            _ => 0,
        };
        let ps_key = match ps_key {
            ModKey::Ps(o, mut k) => {
                k.clip = clip;
                ModKey::Ps(o, k)
            }
            ModKey::FfpPs(mut k) => {
                k.clip = clip;
                ModKey::FfpPs(k)
            }
            k => k,
        };
        let (vs_h, vs_size, vs_layout, vs_samplers, vs_tex_types, vs_links) = (
            vm.h,
            vm.size,
            vm.layout,
            vm.samplers,
            vm.tex_types,
            vm.links,
        );
        // A ps_3_0 finds the vertex shader's extra interpolators by semantic (wgsl::LINKS).
        let ps_key = match ps_key {
            ModKey::Ps(o, mut k) if ps_sm3 => {
                k.links = vs_links;
                ModKey::Ps(o, k)
            }
            k => k,
        };
        let Some(pm) = self.module(st, ps_key) else {
            return;
        };
        let (ps_h, ps_size, ps_layout, samplers, tex_types, outputs) = (
            pm.h,
            pm.size,
            pm.layout,
            pm.samplers,
            pm.tex_types,
            pm.outputs,
        );

        // Textures: the signature, views and samplers.
        let mut sig: Sig = Vec::new();
        let mut entries: Vec<(H, H)> = Vec::new();
        let dump = keydump(st.frames);
        let mut tex_info = String::new();
        // The pixel stage's samplers (slots 0-15), then the vertex stage's (vertex texture
        // fetch: D3DVERTEXTEXTURESAMPLER0-3, slots 16-19, never arrayed).
        let pixel = (0..16usize).filter(|&n| samplers & (1 << n) != 0);
        let vertex = (0..4usize)
            .filter(|&n| vs_samplers & (1 << n) != 0)
            .map(|n| wgsl::VERTEX_SAMPLER_SLOT as usize + n);
        for n in pixel.chain(vertex).collect::<Vec<_>>() {
            let ty = if n >= 16 {
                vs_tex_types[n - 16]
            } else {
                tex_types[n]
            };
            let want_arr = n < 16 && arr_mask & (1 << n) != 0;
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
                    let lod = st.objects.get(&t).map_or(0, |o| o.lod);
                    self.core.used_tex.insert(th);
                    let smp = self.sampler(&sstate, levels, filt, lod);
                    chosen = Some((view, smp, filt));
                } else if n >= 16 && self.textures.get(&t).is_some_and(|x| x.arrayed) {
                    crate::faked::faked!(
                        "d3d9",
                        "vertex texture fetch from a texture array layer (THESEUS_D3D9_TEXARRAY) \
                         sampled as a blank texture"
                    );
                }
            }
            let (view, smp, filt) = chosen.unwrap_or_else(|| {
                let smp = self.sampler(&st.sampler_states[n], 1, true, 0);
                (self.dummies[dim as usize % 4], smp, true)
            });
            sig.push((n as u8, dim, filt));
            entries.push((view, smp));
        }
        let (bgl, layout) = self.core.layout(&sig);
        let bg1 = if bgl == 0 {
            0
        } else {
            let k = (bgl, entries);
            match self.core.bind_groups.get(&k) {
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
                    let b = self.core.rec.create(
                        K::BindGroup,
                        &format!(r#"{{"layout":{bgl},"entries":[{e}]}}"#),
                    );
                    self.core.bind_groups.insert(k, b);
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
            self.core.warn_once("more than 8 vertex streams".into());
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
        // Streams whose stride isn't a multiple of 4 go through the scratch buffer re-strided
        // (`restride`); the pipeline reads them at the padded stride.
        let restrided = strides.iter().any(|s| s % 4 != 0);
        // (A guest stride: rounded up saturating, as one past u32 is no real stride.)
        let pad = |s: u32| s.saturating_add(3) & !3;
        // The instance streams among the draw's (bit per slot).
        let mut steps = 0u8;
        if d.up.is_none() && indexed_draw(d) {
            for (slot, &s) in streams.iter().enumerate() {
                let f = st.stream_freq.get(s as usize).copied().unwrap_or(1);
                if f & super::STREAMSOURCE_INSTANCEDATA != 0 {
                    steps |= 1 << slot;
                }
            }
        }
        if (asked > 1 || steps != 0) && !self.instancing {
            crate::faked::faked!(
                "d3d9",
                "SetStreamSourceFreq instancing drawn once (the page doesn't step vertex buffers per instance)"
            );
            steps = 0;
        }
        let mut attrs: Vec<Attr> = Vec::new();
        for &(loc, e) in &locations {
            let slot = streams.iter().position(|&s| s == e.stream).unwrap() as u8;
            let (f, _) = vertex_format(e.ty).unwrap();
            if e.offset % 4 != 0 && !f.contains("8x4") {
                self.core
                    .warn_once(format!("vertex element offset {} unaligned", e.offset));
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
            && !restrided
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
            let lo = first_vertex(d.start, first, d.indexed.is_some());
            for (slot, &s) in streams.iter().enumerate() {
                if steps & (1 << slot) != 0 {
                    continue;
                }
                let (vb, off, stride) = st.streams[&s];
                // (Guest values: saturating, past u32 being clamped below anyway.)
                let start = (off as u64).saturating_add(lo.saturating_mul(stride as u64));
                let len = num.saturating_mul(stride as u64).min(u32::MAX as u64);
                let Some(h) = self.sync_buffer(
                    ctx,
                    st,
                    vb,
                    false,
                    (start.min(u32::MAX as u64) as u32, len as u32),
                ) else {
                    return;
                };
                self.core.set_vb(slot, h, off);
            }
            if let Some((start_index, _, _)) = d.indexed {
                let ib = st.indices;
                wide = st.objects[&ib].format == fmt::INDEX32;
                let isz = if wide { 4 } else { 2 };
                let Some(h) = self.sync_buffer(ctx, st, ib, true, (start_index * isz, verts * isz))
                else {
                    return;
                };
                self.core.set_ib(h, wide, 0);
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
            let idx: Option<Vec<u32>> = match index_addr {
                None => None,
                Some(a) => {
                    let n = if fan { d.count + 2 } else { verts };
                    // Wine: dlls/d3d9/device.c d3d9_device_DrawIndexedPrimitive doesn't check
                    // the index range (wined3d draws what is there), and the UP draw copies from
                    // the program's pointer, faulting past the memory; a range past the guest
                    // memory skips the draw instead of slicing past it.
                    let Some(bytes) =
                        crate::guest::bytes(&ctx.memory, a + start_index * isz, (n * isz) as usize)
                    else {
                        log::warn!(
                            "d3d9: draw skipped: indices from {start_index} aren't guest memory"
                        );
                        return;
                    };
                    Some(
                        bytes
                            .chunks_exact(isz as usize)
                            .map(|c| {
                                if iwide {
                                    u32::from_le_bytes(c.try_into().unwrap())
                                } else {
                                    u16::from_le_bytes(c.try_into().unwrap()) as u32
                                }
                            })
                            .collect(),
                    )
                }
            };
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
                if steps & (1 << slot) != 0 {
                    continue;
                }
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
                // The guest's vertices, or nothing drawn if they aren't all in its memory.
                let range = (addr as u64 + first as u64 * stride as u64) as usize;
                let len = (num as u64 * stride as u64) as usize;
                let Some(src) = ctx.memory.bytes.get(range..).and_then(|m| m.get(..len)) else {
                    return;
                };
                // (More than the scratch buffer holds can't be drawn from it.)
                if src.len() > SCRATCH_BYTES as usize {
                    return;
                }
                let bytes = restride(src, stride, pad(stride));
                let Some(at) = self.core.scratch(&bytes, 4) else {
                    return;
                };
                let sh = self.core.scratch_buf;
                self.core.set_vb(slot, sh, at);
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
                let Some(at) = self.core.scratch(&bytes, 4) else {
                    return;
                };
                let sh = self.core.scratch_buf;
                wide = true;
                self.core.set_ib(sh, true, at);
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
            strides: strides.iter().map(|&s| pad(s)).collect(),
            attrs,
            steps,
            topology,
            strip_index: if is_indexed { strip_index } else { 0 },
            state,
            colors,
            no_alpha: (0..4).fold(0u8, |m, i| {
                let na = owners[i] != 0
                    && st
                        .objects
                        .get(&owners[i])
                        .is_some_and(|o| no_alpha_target(o.format));
                m | (na as u8) << i
            }),
            outputs,
            depth: dformat,
            layout,
        };
        let p = self.pipeline(pk);
        if self.core.cur.pipeline != p {
            self.core.emit(Op::SetPipeline, &[p]);
            self.core.cur.pipeline = p;
            if let Some(s) = self.core.stats.as_mut() {
                s.pipelines += 1;
            }
        }
        if bg1 != 0 && self.core.cur.bg1 != bg1 {
            self.core.emit(Op::SetBindGroup, &[1, bg1]);
            self.core.cur.bg1 = bg1;
            if let Some(s) = self.core.stats.as_mut() {
                s.bind_groups += 1;
            }
        }
        if self.core.cur.bg1 == 0 && bg1 == 0 && self.core.cur.pipeline == p {
            // (group 1 unused by this layout.)
        }
        // Pass state.
        let full = pipeline::pipeline_key(st);
        if let Some(stc) = full.stencil
            && dformat.is_some_and(|f| f.contains("stencil"))
            && self.core.cur.stencil_ref != Some(stc.reference & 0xff)
        {
            self.core.emit(Op::StencilRef, &[stc.reference & 0xff]);
            self.core.cur.stencil_ref = Some(stc.reference & 0xff);
        }
        if let Some(b) = full.blend
            && matches!(b.src, 14 | 15) | matches!(b.dst, 14 | 15)
            && self.core.cur.blend != Some(b.factor)
        {
            let c = gl::color(b.factor);
            self.core.emit(
                Op::BlendConstant,
                &[
                    c[0].to_bits(),
                    c[1].to_bits(),
                    c[2].to_bits(),
                    c[3].to_bits(),
                ],
            );
            self.core.cur.blend = Some(b.factor);
        }

        // Constants.
        let vb = self.vs_block(st, vs_key, vs_size, &vs_layout);
        let pb = self.ps_block(st, ps_key, ps_size, &ps_layout);
        let vbase = self.core.block(vb, true);
        let pbase = self.core.block(pb, false);
        let did = self.core.hd.len() as u32;
        // One header per instance (the instance index is the header's index): all the same.
        for _ in 0..instances {
            self.core.hd.push([vbase, pbase, 0, 0]);
        }
        // Instance streams: copied to the scratch buffer at an offset of at least
        // did * stride and bound did records earlier, so that instance i (firstInstance + i)
        // reads record i.
        for (slot, &s) in streams.iter().enumerate() {
            if steps & (1 << slot) == 0 {
                continue;
            }
            let Some(&(vb, off, stride)) = st.streams.get(&s) else {
                return;
            };
            let Some(o) = st.objects.get(&vb).filter(|o| o.data != 0) else {
                return;
            };
            // (inst_room made room for these: a range that doesn't fit usize draws nothing.)
            let start = (o.data as u64).checked_add(off as u64).map(usize::try_from);
            let len = (instances as u64)
                .checked_mul(stride as u64)
                .map(usize::try_from);
            let (Some(Ok(start)), Some(Ok(len))) = (start, len) else {
                return;
            };
            let Some(src) = ctx.memory.bytes.get(start..).and_then(|m| m.get(..len)) else {
                return;
            };
            let ps = pad(stride);
            if src.len() > SCRATCH_BYTES as usize {
                return;
            }
            let bytes = restride(src, stride, ps);
            let Some(Ok(back)) = (did as u64).checked_mul(ps as u64).map(usize::try_from) else {
                return;
            };
            let Some(at) = self.core.scratch_from(&bytes, back) else {
                return;
            };
            let Some(base) = u32::try_from(back).ok().and_then(|b| at.checked_sub(b)) else {
                return;
            };
            let sh = self.core.scratch_buf;
            self.core.set_vb(slot, sh, base);
        }

        if dump {
            let t = self.core.cur.targets.unwrap_or_default();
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
                self.core
                    .cur
                    .vbs
                    .iter()
                    .flatten()
                    .map(|v| v.0)
                    .collect::<Vec<_>>(),
                self.core.cur.ib.map(|i| i.0),
                self.core
                    .bind_groups
                    .iter()
                    .find(|(_, b)| **b == bg1)
                    .map(|(k, _)| k.1.iter().map(|e| e.1).collect::<Vec<_>>())
                    .unwrap_or_default(),
                full.blend.is_some(),
                full.depth.func.is_some(),
            );
        }
        if let Some(s) = self.core.stats.as_mut() {
            s.draws += 1;
        }
        let mergeable = self.core.merge
            && instances == 1
            && steps == 0
            && direct
            && topology == 3
            && d.indexed.is_some_and(|(_, _, num)| num != 0)
            && base_vertex >= 0;
        if mergeable {
            // This draw's indices, absolute (the guest may rewrite them before the run is drawn).
            let ib = &st.objects[&st.indices];
            let isz = if wide { 4 } else { 2 };
            // (As the direct path's: indices past the guest memory skip the draw.)
            let Some(src) = crate::guest::bytes(
                &ctx.memory,
                ib.data + first_index * isz,
                (count * isz) as usize,
            ) else {
                log::warn!("d3d9: draw skipped: indices from {first_index} aren't guest memory");
                return;
            };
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
            self.core
                .queue_indexed(&abs, count, first_index, base_vertex, did);
            return;
        }
        if is_indexed {
            self.core
                .draw_instances(true, count, instances, first_index, base_vertex, did);
        } else {
            let first = if direct { d.start.max(0) as u32 } else { 0 };
            self.core.draw_now(false, count, first, 0, did);
        }
        let _ = wide;
    }

    /// Whether stage `i`'s texture is a layer of an array (THESEUS_D3D9_TEXARRAY).
    fn arrayed_stage(&mut self, ctx: &Context, st: &mut State, i: usize) -> bool {
        if !self.core.texarray {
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

    // provenance: wine-informed dlls/wined3d/stateblock.c wined3d_device_apply_stateblock
    fn vs_block(&self, st: &State, key: ModKey, size: u32, l: &wgsl::Layout) -> Vec<[u32; 4]> {
        let mut b = vec![[0u32; 4]; size as usize];
        let [vx, vy, vw, vh, _, _] = st.viewport;
        let f4 = |v: [f32; 4]| v.map(f32::to_bits);
        b[0] = f4(self.posfix);
        let r = &st.render_states;
        match key {
            ModKey::Vs(_, k) => {
                // User clip planes, as they are (clip space), after the position fixup.
                if k.clip != 0 {
                    for (n, p) in st
                        .clip_planes
                        .iter()
                        .take(super::MAX_CLIP_PLANES)
                        .enumerate()
                    {
                        if let Some(d) = b.get_mut(1 + n) {
                            *d = *p;
                        }
                    }
                }
                let n = (l.consts as usize).min(st.vs_const_f.len());
                for (k, c) in st.vs_const_f[..n].iter().enumerate() {
                    b[l.c as usize + k] = c.map(f32::to_bits);
                }
                if let Some(m) = self.modules.get(&key) {
                    overlay_defs(&mut b, l.c as usize, n, &m.defs);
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
                if k.uses_normal() && k.vertex_blends == 0 {
                    let nm = gl::normal_matrix(&wv, k.legacy_lighting);
                    for c in 0..3 {
                        b[(vs::NORMAL + c) as usize] = f4([
                            nm[c as usize * 3],
                            nm[c as usize * 3 + 1],
                            nm[c as usize * 3 + 2],
                            0.0,
                        ]);
                    }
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
                // User clip planes in eye space: (V⁻¹)ᵀ c, so that dot(c', V M p) = dot(c, M p).
                // Wine: dlls/wined3d/stateblock.c wined3d_device_apply_stateblock (clip planes
                // of the fixed-function pipeline)
                if k.clip != 0 && size >= vs::CLIP_SIZE {
                    let it = transpose(&invert(&view).unwrap_or(ident));
                    for (n, p) in st
                        .clip_planes
                        .iter()
                        .take(super::MAX_CLIP_PLANES)
                        .enumerate()
                    {
                        if let Some(d) = b.get_mut((vs::CLIP as usize).saturating_add(n)) {
                            *d = f4(transform4(&it, p.map(f32::from_bits)));
                        }
                    }
                }
                if k.vertex_blends > 0 && size >= vs::BLEND_SIZE {
                    for i in 1..=3u32 {
                        let w = st
                            .transforms
                            .get(&256u32.wrapping_add(i))
                            .copied()
                            .unwrap_or(ident);
                        let wv_i = gl::mat_mul(&w, &view);
                        mat(
                            &mut b,
                            vs::WV_BLEND.wrapping_add(i.saturating_sub(1).wrapping_mul(4)),
                            &wv_i,
                        );
                    }
                }
                b[vs::POINTSIZE as usize] = [
                    r[rs::POINTSIZE],
                    r[rs::POINTSIZE_MIN],
                    r[rs::POINTSIZE_MAX],
                    0,
                ];
                if !k.rhw && k.texmat_mask != 0 {
                    for i in 0..8u32 {
                        if k.texmat_mask & (1 << i) != 0 {
                            let t = gl::Backend::stage_texture_matrix(st, &k, i as usize);
                            mat(&mut b, vs::TEXMAT + 4 * i, &t);
                        }
                    }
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
            && self.core.texarray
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
                let clamp = self.modules.get(&key).is_some_and(|m| m.clamp_consts);
                let n = (l.consts as usize).min(st.ps_const_f.len());
                for (k, c) in st.ps_const_f[..n].iter().enumerate() {
                    b[l.c as usize + k] = if clamp {
                        c.map(|v| v.max(-1.0).min(1.0).to_bits())
                    } else {
                        c.map(f32::to_bits)
                    };
                }
                if let Some(m) = self.modules.get(&key) {
                    overlay_defs(&mut b, l.c as usize, n, &m.defs);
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
            ModKey::FfpPs(k) => {
                use ffp_wgsl::ps;
                if k.color_key {
                    let ck = st.color_key.unwrap_or_default();
                    let at = ps::COLORKEY as usize;
                    if let Some([lo, hi, ..]) = b.get_mut(at..) {
                        *lo = f4([ck[0], ck[1], ck[2], ck[3]]);
                        *hi = f4([ck[4], ck[5], ck[6], ck[7]]);
                    }
                }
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
}

/// THESEUS_D3D9_KEYDUMP=<frame>: log every draw's run key (targets, pipeline, bind group, buffers,
/// textures and samplers) of that frame, for working out how draws would merge.
fn keydump(frame: u64) -> bool {
    static AT: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    AT.get_or_init(|| host::env_var("THESEUS_D3D9_KEYDUMP").and_then(|v| v.parse().ok()))
        .is_some_and(|f| f == frame)
}

impl Gpu {
    fn clear_with(
        &mut self,
        ctx: &Context,
        st: &mut State,
        rects: &[[i32; 4]],
        flags: u32,
        c: u32,
        z: f32,
        s: u32,
    ) {
        let emit_pass = |g: &mut Gpu,
                         st: &mut State,
                         colors: [u32; 4],
                         depth: u32,
                         pass_flags: u32,
                         pass_color: u32| {
            let Some((size, _, dformat, _)) = g.targets(ctx, st, colors, depth) else {
                return;
            };
            let [vx, vy, vw, vh, _, _] = st.viewport;
            let (mut a0, mut a1, mut a2, mut a3) = (
                vx as i32,
                vy as i32,
                vx.saturating_add(vw) as i32,
                vy.saturating_add(vh) as i32,
            );
            if st
                .render_states
                .get(rs::SCISSORTESTENABLE)
                .copied()
                .unwrap_or(0)
                != 0
            {
                let [s0, s1, s2, s3] = st.scissor;
                (a0, a1, a2, a3) = (a0.max(s0), a1.max(s1), a2.min(s2), a3.min(s3));
            }
            (a0, a1, a2, a3) = (
                a0.max(0),
                a1.max(0),
                a2.min(size.0 as i32),
                a3.min(size.1 as i32),
            );
            let mut f = pass_flags & 7;
            match dformat {
                None => f &= 1,
                Some(df) if !df.contains("stencil") => f &= 3,
                _ => {}
            }
            if f == 0 {
                return;
            }
            // D3DRS_SRGBWRITEENABLE is intentionally not applied to Clear until draws encode sRGB
            // writes as well (clear and draws must encode identically; tracked as a ticket).
            let [c0, c1, c2, c3] = gl::color(pass_color);
            let whole = [[a0, a1, a2, a3]];
            let list: &[[i32; 4]] = if rects.is_empty() { &whole } else { rects };
            for &[r0, r1, r2, r3] in list {
                let l = r0.max(a0);
                let t = r1.max(a1);
                let rr = r2.min(a2);
                let b = r3.min(a3);
                if rr <= l || b <= t {
                    continue;
                }
                let all = l == 0 && t == 0 && rr == size.0 as i32 && b == size.1 as i32;
                let (x, y, w, h) = if all {
                    (0, 0, 0, 0)
                } else {
                    (
                        l as u32,
                        t as u32,
                        rr.saturating_sub(l) as u32,
                        b.saturating_sub(t) as u32,
                    )
                };
                g.core.emit(
                    Op::Clear,
                    &[
                        f,
                        c0.to_bits(),
                        c1.to_bits(),
                        c2.to_bits(),
                        c3.to_bits(),
                        z.max(0.0).min(1.0).to_bits(),
                        s & 0xff,
                        x,
                        y,
                        w,
                        h,
                    ],
                );
            }
        };

        let flags = if st.depth_stencil == 0 {
            flags & 1
        } else {
            flags & 7
        };
        if flags == 0 {
            return;
        }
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

        // When all bound targets share one size (the common case), keep the draws' exact target
        // set even for depth-only or color-only clears so mid-frame clears stay in the open
        // WebGPU render pass without emitting Op::Targets.
        if first_rt.is_some() && same_rts && (st.depth_stencil == 0 || first_rt == ds_size) {
            emit_pass(self, st, st.render_targets, st.depth_stencil, flags, c);
            return;
        }
        if first_rt.is_none() {
            if flags & 6 != 0 && st.depth_stencil != 0 {
                emit_pass(self, st, [0; 4], st.depth_stencil, flags & 6, c);
            }
            return;
        }
        // Mismatched sizes (e.g. a small RTT paired with a larger screen depth buffer, or MRT
        // with differing target sizes):
        // 1. If clearing depth/stencil and DS differs from RT0, clear the real depth buffer first
        //    so a later full-size RT attaching the same DS sees the cleared depth
        //    (Wine: dlls/d3d9/tests/visual.c test_clear_different_size_surfaces).
        if flags & 6 != 0 && st.depth_stencil != 0 && first_rt != ds_size {
            emit_pass(self, st, [0; 4], st.depth_stencil, flags & 6, c);
        }
        // 2. Also clear through the draws' target set so WebGPU's size-matched stand-in depth
        //    buffer (`depth_subst`) is cleared with the same depth/stencil values that subsequent
        //    draws will test against, leaving `cur.targets` ready for those draws.
        if same_rts {
            emit_pass(self, st, st.render_targets, st.depth_stencil, flags, c);
        } else {
            if flags & 1 != 0 {
                for rt in st.render_targets {
                    if rt != 0 {
                        emit_pass(self, st, [rt, 0, 0, 0], 0, 1, c);
                    }
                }
            }
            if flags & 6 != 0 && st.depth_stencil != 0 {
                emit_pass(self, st, st.render_targets, st.depth_stencil, flags & 6, c);
            }
        }
    }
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

impl Gpu {
    // provenance: wine-port dlls/wined3d/swapchain.c wined3d_swapchain_gl_rotate (LGPL-2.1-or-later)
    fn rotate_surfaces_inner(&mut self, ctx: &Context, st: &mut State, surfaces: &[u32]) {
        if surfaces.len() < 2 {
            return;
        }
        for &s in surfaces {
            let _ = self.attachment(ctx, st, s);
        }
        if !surfaces.iter().all(|s| self.textures.contains_key(s)) {
            return;
        }
        // Wine: dlls/wined3d/swapchain.c wined3d_swapchain_gl_rotate
        let Some(&first_id) = surfaces.first() else {
            return;
        };
        let Some(first) = self.textures.remove(&first_id) else {
            return;
        };
        let first_view = self.att_views.remove(&(first_id, 0, 0));
        for pair in surfaces.windows(2) {
            if let [dst, src] = *pair {
                if let Some(next) = self.textures.remove(&src) {
                    self.textures.insert(dst, next);
                }
                match self.att_views.remove(&(src, 0, 0)) {
                    Some(v) => {
                        self.att_views.insert((dst, 0, 0), v);
                    }
                    None => {
                        self.att_views.remove(&(dst, 0, 0));
                    }
                }
            }
        }
        if let Some(&last_id) = surfaces.last() {
            self.textures.insert(last_id, first);
            if let Some(v) = first_view {
                self.att_views.insert((last_id, 0, 0), v);
            } else {
                self.att_views.remove(&(last_id, 0, 0));
            }
        }
        self.core.cur.targets = None;
    }

    fn present_inner(&mut self, ctx: &Context, st: &mut State, backbuffer: u32) -> bool {
        let Some((v, owner)) = self.attachment(ctx, st, backbuffer) else {
            return false;
        };
        let Some(t) = self.textures.get(&owner) else {
            return false;
        };
        let (w, h) = (t.width, t.height);
        self.core.flush_data();
        self.core.emit(Op::Present, &[v, w, h]);
        self.core.drawn.clear();
        self.core.count_frame();
        self.core.flush_run();
        true
    }
}

impl Backend for WebGpu {
    fn init(_thread: u32, width: u32, height: u32) {
        let mut g = GPU.lock().unwrap();
        if g.is_none() {
            let (w, h) = crate::user32::host_window_size().unwrap_or((width, height));
            *g = Some(Gpu::new(w, h));
        }
    }

    /// The page's new device has none of the old one's objects (web/gpuloss.ts made a new player
    /// for it): a new recorder, numbering them from the start, and every texture and buffer
    /// filled from its guest copy when it's made again.
    fn recreate(thread: u32, width: u32, height: u32) {
        if let Ok(mut g) = GPU.lock() {
            g.take();
        }
        Self::init(thread, width, height);
    }

    fn wait_idle() {
        crate::webgpu::rec::wait_idle();
    }

    fn forget(this: u32) {
        with(|g| {
            if let Some((h, _)) = g.buffers.remove(&this) {
                g.core.emit(Op::Destroy, &[h]);
            }
            g.decls.remove(&this);
            g.vs_dcls.remove(&this);
            if let Some(t) = g.textures.remove(&this) {
                if t.arrayed {
                    // A layer of a shared array: free it (the array and its view stay).
                    if let Some((class, i)) = g.array_of.remove(&this)
                        && let Some(c) = g.core.arrays.get_mut(&class)
                    {
                        c.chunks[i].3.push(t.base);
                        g.core.array_bytes.1 -=
                            level_bytes(t.width, t.height, t.levels, t.bpt, t.block);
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
                        g.core.emit(Op::Destroy, &[v]);
                    }
                    g.core.cur.targets = None;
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
                for b in g.core.bind_groups.forget_views(&dead) {
                    if g.core.cur.bg1 == b {
                        g.core.cur.bg1 = 0;
                    }
                    g.core.emit(Op::Destroy, &[b]);
                }
                let subst: Vec<_> = g
                    .depth_subst
                    .keys()
                    .filter(|k| k.0 == this)
                    .copied()
                    .collect();
                for k in subst {
                    if let Some((t, v)) = g.depth_subst.remove(&k) {
                        g.core.emit(Op::Destroy, &[v]);
                        g.core.emit(Op::Destroy, &[t]);
                    }
                }
                for v in dead {
                    g.core.emit(Op::Destroy, &[v]);
                }
                g.core.emit(Op::Destroy, &[t.h]);
                // Its views may have been the targets: they're named anew when used.
                g.core.cur.targets = None;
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
        with(|g| g.clear_with(ctx, st, rects, flags, c, z, s));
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
                g.core.emit(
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

    fn gen_mips(ctx: &Context, st: &mut State, tex: u32) {
        with(|g| g.gen_mips(ctx, st, tex));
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
                g.core
                    .warn_once("StretchRect of depth surfaces skipped".into());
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
                g.core.emit(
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
                g.core.emit(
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
        let Texels::Read(mut px, fmt_) = read_texels(ctx, st, surface) else {
            return None;
        };
        match fmt_ {
            "bgra8unorm" => {
                for p in px.chunks_exact_mut(4) {
                    p.swap(0, 2);
                }
            }
            "rgba8unorm" => {}
            // (Raw float/10-bit texels aren't RGBA8: read_back takes those.)
            _ => return None,
        }
        Some(px)
    }

    // Wine: dlls/wined3d/texture.c wined3d_texture_download_data (the target read in its own
    // format, then in the destination's: dlls/d3d9/device.c d3d9_device_GetRenderTargetData)
    fn read_back(ctx: &mut Context, st: &mut State, surface: u32, into: u32) {
        let (px, src) = match read_texels(ctx, st, surface) {
            Texels::Read(px, src) => (px, src),
            Texels::Unread => return,
            Texels::NotFourBytes => {
                crate::faked::faked!(
                    "d3d9",
                    "GetRenderTargetData/LockRect of a render target (WebGPU backend): a target other than 32 bits a texel leaves the destination unwritten"
                );
                return;
            }
        };
        let (Some(o), Some(dst)) = (st.objects.get(&surface), st.objects.get(&into)) else {
            return;
        };
        if dst.data == 0 {
            return;
        }
        let Some(how) = read_back_layout(src, dst.format) else {
            crate::faked::faked!(
                "d3d9",
                "GetRenderTargetData/LockRect of a render target (WebGPU backend): a destination format other than the target's (or its R/B-swapped twin) leaves the destination unwritten"
            );
            return;
        };
        let (pitch, _) = super::image_size(dst.format, dst.width, dst.height);
        let dst_format = dst.format;
        for y in 0..o.height.min(dst.height) {
            for x in 0..o.width.min(dst.width) {
                let Some(i) = y
                    .checked_mul(o.width)
                    .and_then(|i| i.checked_add(x))
                    .and_then(|i| i.checked_mul(4))
                else {
                    return;
                };
                let Some(&[b0, b1, b2, b3]) = px
                    .get(i as usize..(i as usize).saturating_add(4))
                    .and_then(|s| <&[u8; 4]>::try_from(s).ok())
                else {
                    return;
                };
                let Some(v) = raw_texel(how, dst_format, [b0, b1, b2, b3]) else {
                    return;
                };
                let at = dst
                    .data
                    .wrapping_add(y.wrapping_mul(pitch))
                    .wrapping_add(x.wrapping_mul(4));
                ctx.memory.write::<[u8; 4]>(at, v);
            }
        }
    }

    fn present(ctx: &mut Context, st: &mut State, backbuffer: u32) -> Frame {
        // A scripted wait for a pixel (THESEUS_INPUT until:/tapuntil:) looks at presented frames:
        // in the browser none comes back to the window, so the frame's pixel is read here, while
        // a wait is on (issue 2204). Natively the window's copy feeds it too; the same pixel.
        crate::user32::script::probe_present(|x, y| pixel_of(ctx, st, backbuffer, x, y));
        // Whether a frame went out: not with no GPU or no back buffer to show (issue 2557).
        let presented = with(|g| {
            let ok = g.present_inner(ctx, st, backbuffer);
            if ok {
                g.core.rec.send(true);
            }
            ok
        })
        .unwrap_or(false);
        // In the browser the page shows the frame; natively `show` reads it back. A present
        // that sent no frame showed nothing, and counts nothing.
        if presented && crate::user32::shown_by_page() {
            Frame::Shown
        } else {
            Frame::None
        }
    }

    fn rotate_surfaces(ctx: &Context, st: &mut State, surfaces: &[u32]) {
        if surfaces.len() < 2 {
            return;
        }
        with(|g| g.rotate_surfaces_inner(ctx, st, surfaces));
    }

    fn show(_ctx: &mut Context, frame: Frame) {
        if let Frame::Shown = frame {
            crate::user32::present_shown();
        } else if !crate::user32::shown_by_page() {
            // Natively the player read the frame back at Present (webgpu/native.rs).
            #[cfg(not(target_family = "wasm"))]
            crate::webgpu::native::show(_ctx);
        }
    }

    fn set_palette(entries: &[[u8; 4]; 256]) {
        with(|g| g.palette = *entries);
    }

    fn set_screen_palette(entries: &[[u8; 4]; 256], screen: &[u32]) {
        with(|g| {
            g.screen_palette = *entries;
            g.screen = screen.to_vec();
        });
    }

    fn dump_surface(_ctx: &Context, _st: &mut State, _surface: u32, _label: &str) {}

    fn dump_unlocked(ctx: &Context, st: &State, surface: u32) {
        gl::dump_unlocked(ctx, st, surface)
    }
}

#[cfg(test)]
pub(super) fn palette_for_test() -> Option<[[u8; 4]; 256]> {
    GPU.lock()
        .ok()
        .and_then(|g| g.as_ref().map(|gpu| gpu.palette))
}

/// `surface`'s color (0xRRGGBB) at its pixel (x, y) from the top left, for a scripted wait
/// (probe_present): the texel copied into a 1x1 texture and that read back (the page waits for
/// it), not the whole frame. WebGPU's texel coordinates count rows from the top, as
/// Direct3D's surfaces do (WebGPU spec, texture coordinates: the origin is the top left
/// texel); bgra8unorm's bytes are B, G, R, A and rgba8unorm's R, G, B, A (WebGPU spec, texture
/// formats). None outside the surface, or for a target in another format (faked!).
// provenance: clean (WebGPU spec copyTextureToTexture and texture formats)
fn pixel_of(ctx: &Context, st: &mut State, surface: u32, x: u32, y: u32) -> Option<u32> {
    let o = st.objects.get(&surface)?;
    if x >= o.width || y >= o.height {
        return None;
    }
    let mut px = [0u8; 4];
    let format = with(|g| {
        let (owner, target, level) = gl::surface_place(st, surface)?;
        let t = g.texture(ctx, st, owner)?;
        let (th, format, base) = (t.h, t.format, t.base);
        if !matches!(format, "bgra8unorm" | "rgba8unorm") {
            return Some(None);
        }
        let layer = target.checked_sub(0x8515).unwrap_or(0).wrapping_add(base);
        let one = match g.probe.get(format) {
            Some(&h) => h,
            None => {
                let h = g.core.rec.create(
                    K::Texture,
                    &format!(
                        r#"{{"w":1,"h":1,"d":1,"levels":1,"format":"{format}","dim":"2d","usage":{},"label":"until probe"}}"#,
                        TEX_USAGE_COPY_DST | TEX_USAGE_COPY_SRC
                    ),
                );
                g.probe.insert(format, h);
                h
            }
        };
        // The frame's draws and their staged data go first (as read_texels'); ReadTexture
        // submits the copy (web/webgpu.ts readTexture, webgpu/native.rs op 52).
        g.core.submit();
        g.core
            .emit(Op::CopyTexture, &[th, level, layer, x, y, one, 0, 0, 0, 0, 1, 1]);
        let at = g.core.rec.read_ptr(px.as_mut_ptr());
        g.core.emit(Op::ReadTexture, &[one, 0, 0, 1, 1, 4, at]);
        g.core.flush_run();
        g.core.rec.sync();
        Some(Some(format))
    })
    .flatten();
    let [p0, p1, p2, _] = px;
    let [r, g, b] = match format? {
        Some("bgra8unorm") => [p2, p1, p0],
        Some(_) => [p0, p1, p2],
        None => {
            crate::faked::faked!(
                "d3d9",
                "THESEUS_INPUT until: on the WebGPU backend: a frame not 8 bits a channel (bgra8unorm/rgba8unorm) isn't read, so the wait doesn't end"
            );
            return None;
        }
    };
    Some(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b))
}

/// A render target's texels read back: raw, `bpt` 4 (its WebGPU format named), or why not.
enum Texels {
    Read(Vec<u8>, &'static str),
    /// No such surface, or the read failed.
    Unread,
    /// A target not 32 bits a texel (or block-compressed): not read.
    NotFourBytes,
}

/// `surface`'s level as stored (WebGPU's ReadTexture copies the texels' raw bytes).
fn read_texels(ctx: &Context, st: &mut State, surface: u32) -> Texels {
    let Some(o) = st.objects.get(&surface).cloned() else {
        return Texels::Unread;
    };
    let Some(len) = (o.width as usize)
        .checked_mul(o.height as usize)
        .and_then(|n| n.checked_mul(4))
    else {
        return Texels::Unread;
    };
    let mut px = vec![0u8; len];
    let read = with(|g| {
        let (owner, target, level) = gl::surface_place(st, surface)?;
        let t = g.texture(ctx, st, owner)?;
        if t.bpt != 4 || t.block {
            return Some(None);
        }
        let (h, f) = (t.h, t.format);
        let layer = target.checked_sub(0x8515).unwrap_or(0).wrapping_add(t.base);
        g.core.submit();
        g.core.emit(
            Op::ReadTexture,
            &[
                h,
                level,
                layer,
                o.width,
                o.height,
                4,
                g.core.rec.read_ptr(px.as_mut_ptr()),
            ],
        );
        g.core.flush_run();
        g.core.rec.sync();
        Some(Some(f))
    })
    .flatten();
    match read {
        Some(Some(f)) => Texels::Read(px, f),
        Some(None) => Texels::NotFourBytes,
        None => Texels::Unread,
    }
}

/// How a raw texel of a WebGPU target becomes a destination's 4 bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Layout {
    /// The same layout: copied.
    Same,
    /// 8-bit RGBA one way, BGRA the other: bytes 0 and 2 swapped.
    SwapRB8,
    /// rgb10a2unorm (A2B10G10R10's layout) into 10-bit D3D formats (gl::rgb10a2_texel).
    Ten,
}

/// The way texels of WebGPU format `src` read back into D3D format `dst` (by the formats'
/// layouts, MS docs D3DFORMAT and the WebGPU spec's texture formats: bgra8unorm is
/// A8R8G8B8/X8R8G8B8's bytes, rgba8unorm A8B8G8R8/X8B8G8R8's, r32float R32F's, rg16float
/// G16R16F's, rgb10a2unorm A2B10G10R10's), None where they differ in more than R/B order.
// provenance: clean (MS docs D3DFORMAT; WebGPU spec texture formats)
fn read_back_layout(src: &str, dst: u32) -> Option<Layout> {
    let rgba8 = matches!(dst, fmt::A8B8G8R8 | fmt::X8B8G8R8);
    let bgra8 = matches!(dst, fmt::A8R8G8B8 | fmt::X8R8G8B8);
    Some(match src {
        "bgra8unorm" if bgra8 => Layout::Same,
        "rgba8unorm" if rgba8 => Layout::Same,
        "bgra8unorm" | "rgba8unorm" if rgba8 || bgra8 => Layout::SwapRB8,
        "r32float" if dst == fmt::R32F => Layout::Same,
        "rg16float" if dst == fmt::G16R16F => Layout::Same,
        "rgb10a2unorm" if matches!(dst, fmt::A2B10G10R10 | fmt::A2R10G10B10) => Layout::Ten,
        _ => return None,
    })
}

/// One raw texel `b` read back in `dst`'s bytes, by `how` (read_back_layout).
fn raw_texel(how: Layout, dst: u32, b: [u8; 4]) -> Option<[u8; 4]> {
    Some(match how {
        Layout::Same => b,
        Layout::SwapRB8 => [b[2], b[1], b[0], b[3]],
        Layout::Ten => gl::rgb10a2_texel(dst, u32::from_le_bytes(b))?.to_le_bytes(),
    })
}

/// A pixel shader's version (0x0300 for ps_3_0) from its token stream's first dword.
fn ps_version(st: &State, obj: u32) -> u32 {
    st.objects
        .get(&obj)
        .and_then(|o| o.blob.first_chunk::<4>())
        .map_or(0, |b| u32::from_le_bytes(*b) & 0xffff)
}

/// A draw's fragment state and its pixel shader's version (ps_version; 0 without one). The
/// fog (glsl::FragCommon::fog: 1..=3 table fog LINEAR, EXP, EXP2, 4 the vertex fog factor) is
/// none behind a ps_3_0, which does its own fog, as on GL.
fn frag_state(st: &State, ps_obj: Option<u32>, vertex_fog: bool) -> (glsl::FragCommon, u32) {
    let ver = ps_obj.map_or(0, |obj| ps_version(st, obj));
    let mut common = gl::Backend::frag_common(st, vertex_fog);
    if ver >= 0x0300 {
        common.fog = 0;
    }
    (common, ver)
}

/// The fog a draw's pixel stage applies (frag_state).
pub(super) fn frag_fog(st: &State, ps_obj: Option<u32>, vertex_fog: bool) -> u8 {
    frag_state(st, ps_obj, vertex_fog).0.fog
}

/// What a draw's vertex stage adds to `table_fog_differs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct FogVs {
    /// A vertex shader is bound (ModKey::Vs): its oPos.w is unknown on the CPU.
    pub shader: bool,
    /// XYZRHW vertices without a depth test (ffp.rs VsKey::rhw_flat_z): z clamped into 0..w.
    pub rhw_flat_z: bool,
}

/// Where a draw's table fog here differs from GL's (`table_fog_differs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TableFogDiff {
    /// A perspective projection: the window z, not w.
    Perspective,
    /// An orthogonal projection: the window z adds DEPTHBIAS (with a depth attachment) or the
    /// viewport's depth range.
    OrthoShifted,
    /// A vertex shader under an orthogonal projection: the window z is oPos.z / oPos.w, GL's
    /// fog coordinate oPos.z, and oPos.w is unknown on the CPU.
    VertexShaderW,
    /// XYZRHW vertices without a depth test (FogVs::rhw_flat_z) under an orthogonal projection:
    /// the window z is clamped into 0..1, GL's fog coordinate the vertex's own z.
    RhwFlatZ,
}

/// How a draw whose pixel stage applies the fog `fog` (frag_fog) fogs differently here.
pub(super) fn table_fog_differs(st: &State, fog: u8, vs: FogVs) -> Option<TableFogDiff> {
    if !(1..=3).contains(&fog) {
        return None;
    }
    let proj = st.transforms.get(&3).copied().unwrap_or(super::IDENTITY);
    if glsl::fog_coord(&proj) == 2 {
        return Some(TableFogDiff::Perspective);
    }
    if vs.shader {
        return Some(TableFogDiff::VertexShaderW);
    }
    if vs.rhw_flat_z {
        return Some(TableFogDiff::RhwFlatZ);
    }
    let r = &st.render_states;
    // A pipeline's depthBias is in its depth-stencil state (WebGpu::pipeline): only a draw with
    // a depth attachment has one.
    let bias =
        |i: usize| st.depth_stencil != 0 && r.get(i).is_some_and(|&v| f32::from_bits(v) != 0.0);
    let [.., minz, maxz] = st.viewport;
    let shifted = bias(rs::DEPTHBIAS)
        || bias(rs::SLOPESCALEDEPTHBIAS)
        || depth_range(minz, maxz) != (0.0, 1.0);
    shifted.then_some(TableFogDiff::OrthoShifted)
}

// provenance: wine-informed dlls/wined3d/glsl_shader.c shader_glsl_generate_ffp_vertex_shader
/// Reports a draw's table fog where it differs from GL's (table_fog_differs; issues 2053, 2111).
/// Here table fog goes by the fragment's window z, which includes DEPTHBIAS (wgsl.rs
/// frag_epilogue, ffp_wgsl.rs fog 5). Under a perspective projection GL goes by w (1 / rhw for
/// XYZRHW: glsl::fog_coord), as d3d9 visual.c test_fog expects from Windows, and the caps carry
/// WFOG; here they leave it out (raster_caps), and the program sees the difference in readback
/// and in the caps, hence "faked". (Wine 12.0-rc1 fogs a pre-3.0 vertex shader by w,
/// fixed-function vertices by abs(ec_pos.z) and XYZRHW ones by ec_pos.z: glsl_shader.c:8146,
/// 9432, 9436, the todo_wine_if at visual.c:28755.) Under an orthogonal projection GL and Wine
/// fog fixed-function vertices by gl_Position.z (glsl_shader.c:9425), which is the window z
/// here only for w = 1 and z within 0..1. Each other case is a soft "differs": DEPTHBIAS or
/// SLOPESCALEDEPTHBIAS with a depth attachment, or a viewport depth range other than 0..1, shift
/// it by a bias-sized fraction of the fog range; a vertex shader may output oPos.w != 1 (its own
/// perspective), and the window z is then oPos.z / oPos.w while GL fogs by oPos.z, with w unknown
/// on the CPU; XYZRHW vertices without a depth test (rhw_flat_z) have z clamped into 0..1
/// while GL fogs by their own z (ffp.rs a_pos.z).
pub(super) fn note_table_fog(st: &State, fog: u8, vs: FogVs) {
    match table_fog_differs(st, fog, vs) {
        Some(TableFogDiff::Perspective) => crate::faked::faked!(
            kind: "faked",
            "d3d9",
            "WebGPU table fog goes by the fragment's window z (DEPTHBIAS included), not w (1 / rhw for XYZRHW) as on GL and in Windows; WFOG not reported"
        ),
        Some(TableFogDiff::OrthoShifted) => crate::faked::faked!(
            kind: "differs",
            "d3d9",
            "WebGPU orthogonal table fog goes by the fragment's window z, which adds DEPTHBIAS and the viewport's MinZ..MaxZ to the vertex z GL fogs by"
        ),
        Some(TableFogDiff::VertexShaderW) => crate::faked::faked!(
            kind: "differs",
            "d3d9",
            "WebGPU table fog behind a vertex shader under an orthogonal projection goes by the window z oPos.z / oPos.w, GL by oPos.z (oPos.w unknown on the CPU)"
        ),
        Some(TableFogDiff::RhwFlatZ) => crate::faked::faked!(
            kind: "differs",
            "d3d9",
            "WebGPU table fog of XYZRHW vertices without a depth test goes by the window z clamped into 0..1, GL by the vertex's own z"
        ),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(color_mask: u16, blend: bool) -> PipelineKey {
        PipelineKey {
            depth: pipeline::Depth {
                func: None,
                write: false,
            },
            blend: blend.then_some(pipeline::Blend {
                src: 7,
                dst: 8,
                src_alpha: 5,
                dst_alpha: 6,
                op: 1,
                op_alpha: 1,
                factor: 0,
            }),
            cull: 1,
            color_mask,
            stencil: None,
            bias: None,
        }
    }

    /// Each target takes its own COLORWRITEENABLE(n) mask; a target the pixel stage doesn't
    /// write gets 0; every target shares the one blend state, but for float targets (none) and
    /// targets without alpha (DESTALPHA as ONE).
    #[test]
    fn mrt_target_state() {
        let k = key(0x8_3_1_f, true);
        assert_eq!(target_state(&k, 0, "bgra8unorm", false, 0b1111).1, 0xf);
        assert_eq!(target_state(&k, 1, "bgra8unorm", false, 0b1111).1, 0x1);
        assert_eq!(target_state(&k, 2, "bgra8unorm", false, 0b1111).1, 0x3);
        assert_eq!(target_state(&k, 3, "bgra8unorm", false, 0b1111).1, 0x8);
        // Location 2 not written: masked.
        assert_eq!(target_state(&k, 2, "bgra8unorm", false, 0b1011).1, 0);
        let b = target_state(&k, 1, "rgba16float", false, 0b11).0.unwrap();
        assert_eq!((b.src, b.dst), (7, 8));
        let b = target_state(&k, 1, "bgra8unorm", true, 0b11).0.unwrap();
        assert_eq!((b.src, b.dst, b.src_alpha, b.dst_alpha), (2, 1, 5, 6));
        assert!(target_state(&k, 2, "r32float", false, 0b111).0.is_none());
        assert!(
            target_state(&key(0xffff, false), 0, "bgra8unorm", false, 1)
                .0
                .is_none()
        );
    }

    /// D3DTEXF_ANISOTROPIC filters with MAXANISOTROPY (clamped to 16) on filterable textures
    /// with linear mipmaps, as WebGPU allows; otherwise 1.
    #[test]
    fn sampler_anisotropy() {
        let mut s = [0u32; 14];
        s[ss::MAGFILTER] = 2;
        s[ss::MINFILTER] = 3;
        s[ss::MIPFILTER] = 2;
        s[ss::MAXANISOTROPY] = 8;
        assert_eq!(anisotropy(&s, 10, true), 8);
        s[ss::MAXANISOTROPY] = 64;
        assert_eq!(anisotropy(&s, 10, true), 16);
        s[ss::MAXANISOTROPY] = 0;
        assert_eq!(anisotropy(&s, 10, true), 1);
        s[ss::MAXANISOTROPY] = 8;
        assert_eq!(anisotropy(&s, 10, false), 1);
        assert_eq!(anisotropy(&s, 1, true), 1);
        s[ss::MIPFILTER] = 1;
        assert_eq!(anisotropy(&s, 10, true), 1);
        s[ss::MIPFILTER] = 2;
        s[ss::MINFILTER] = 2;
        assert_eq!(anisotropy(&s, 10, true), 1);
    }

    /// MinZ above MaxZ (or equal) gives MaxZ = MinZ + 0.001, as wined3d; both stay in [0, 1].
    #[test]
    fn viewport_depth_range() {
        let r = |a: f32, b: f32| depth_range(a.to_bits(), b.to_bits());
        assert_eq!(r(0.0, 1.0), (0.0, 1.0));
        assert_eq!(r(0.25, 0.5), (0.25, 0.5));
        let (lo, hi) = r(0.75, 0.25);
        assert!(lo == 0.75 && (hi - 0.751).abs() < 1e-6);
        assert_eq!(r(1.0, 0.0), (1.0, 1.0));
        assert_eq!(r(-1.0, 2.0), (0.0, 1.0));
        let (lo, hi) = r(f32::NAN, f32::NAN);
        assert!(lo <= hi && (0.0..=1.0).contains(&lo) && (0.0..=1.0).contains(&hi));
    }

    /// Fixed-function clip planes go to eye space by the inverse transpose of the view: the
    /// distance of an eye-space point to the moved plane is the world-space one.
    #[test]
    fn clip_plane_to_eye_space() {
        // A view that translates by (0, 0, 5) and scales x by 2.
        let mut view = [0.0f32; 16];
        (view[0], view[5], view[10], view[15]) = (2.0, 1.0, 1.0, 1.0);
        view[14] = 5.0;
        let inv = invert(&view).unwrap();
        let id = super::super::IDENTITY;
        let prod = super::gl::mat_mul(&view, &inv);
        for i in 0..16 {
            assert!((prod[i] - id[i]).abs() < 1e-6, "{prod:?}");
        }
        assert!(invert(&[0.0; 16]).is_none());
        let plane = [1.0, 2.0, 3.0, -4.0];
        let world = [0.5, -1.0, 2.0, 1.0];
        let eye = transform4(&view, world);
        let eplane = transform4(&transpose(&inv), plane);
        let dot = |a: [f32; 4], b: [f32; 4]| (0..4).map(|i| a[i] * b[i]).sum::<f32>();
        assert!((dot(eplane, eye) - dot(plane, world)).abs() < 1e-5);
    }

    /// A locked rectangle's upload: the region, and the guest bytes from its first texel to its
    /// last at the level's pitch; BC levels in whole blocks; the whole level or an empty
    /// rectangle isn't a part.
    #[test]
    fn sub_rect_upload() {
        // 64x32 A8R8G8B8 (pitch 256): (8, 4)-(24, 6).
        let s = sub_rect(fmt::A8R8G8B8, (64, 32), 256, [8, 4, 24, 6], false).unwrap();
        assert_eq!(
            s,
            SubRect {
                region: [8, 4, 16, 2],
                offset: 4 * 256 + 32,
                len: 256 + 64,
                rows: 2
            }
        );
        // DXT5 (16-byte blocks) 64x32, pitch 256: (4, 8)-(12, 16) is 2x2 blocks.
        let s = sub_rect(fmt::DXT5, (64, 32), 256, [4, 8, 12, 16], true).unwrap();
        assert_eq!(s.region, [4, 8, 8, 8]);
        assert_eq!((s.offset, s.len, s.rows), (2 * 256 + 16, 256 + 32, 2));
        // A 6x6 DXT1 level: the last partial block is copied whole.
        let s = sub_rect(fmt::DXT1, (6, 6), 16, [4, 4, 6, 6], true).unwrap();
        assert_eq!(s.region, [4, 4, 4, 4]);
        assert!(sub_rect(fmt::A8R8G8B8, (64, 32), 256, [0, 0, 64, 32], false).is_none());
        assert!(sub_rect(fmt::A8R8G8B8, (64, 32), 256, [8, 4, 8, 6], false).is_none());
        assert!(sub_rect(fmt::A8R8G8B8, (64, 32), 256, [8, 4, 65, 6], false).is_none());
    }

    /// A cube's children map to (level, face) by the levels the program sees, not the texture's
    /// (an AUTOGENMIPMAP cube: one child per face, its texture with a whole chain).
    #[test]
    fn cube_child_place() {
        assert_eq!(child_place(1, 1), (0, 1));
        assert_eq!(child_place(5, 1), (0, 5));
        assert_eq!(child_place(4, 3), (1, 1));
        assert_eq!(child_place(2, 3), (2, 0));
    }

    /// The instancing room check with the guest's largest instance count (0x7fffff) and stride
    /// (65536): no room, whatever the word size (it overflowed 32 bits on wasm32, issue 0807);
    /// small draws fit; a frame part near its header or scratch limit doesn't.
    #[test]
    fn inst_room_largest() {
        assert!(!inst_room(0, 0, 0x7f_ffff, &[65536]));
        assert!(!inst_room(0, 0, 0x7f_ffff, &[65536; 15]));
        assert!(!inst_room(usize::MAX, 0, 1, &[16]));
        assert!(!inst_room(0, usize::MAX, 1, &[16]));
        assert!(inst_room(0, 0, 1000, &[64]));
        assert!(inst_room(10, 1 << 16, 2, &[16, 32]));
        let headers = HD_BYTES as usize / 16;
        assert!(!inst_room(headers - 1, 0, 2, &[16]));
        assert!(!inst_room(0, SCRATCH_BYTES as usize - (1 << 20), 1, &[16]));
    }

    /// The generated chain's blits: each level from the one above, halved down to 1x1.
    #[test]
    fn mip_chain_sizes() {
        assert_eq!(
            mip_chain(8, 2, 4),
            vec![(8, 2, 4, 1), (4, 1, 2, 1), (2, 1, 1, 1)]
        );
        assert!(mip_chain(8, 8, 1).is_empty());
    }

    /// D3DRS_DEPTHBIAS and SLOPESCALEDEPTHBIAS reach the pipeline key and the WebGPU pipeline's
    /// depthBias (in the format's steps) and depthBiasSlopeScale; 0 and -0.0 don't bias.
    #[test]
    fn depth_bias_reaches_pipeline() {
        let mut st = super::super::State::default();
        super::super::reset_states(&mut st, true, 64, 64);
        assert_eq!(super::super::pipeline::pipeline_key(&st).bias, None);
        st.render_states[rs::SLOPESCALEDEPTHBIAS] = (-0.0f32).to_bits();
        assert_eq!(super::super::pipeline::pipeline_key(&st).bias, None);
        let b = 2.0f32.powi(-20);
        st.render_states[rs::DEPTHBIAS] = b.to_bits();
        st.render_states[rs::SLOPESCALEDEPTHBIAS] = 1.5f32.to_bits();
        let k = super::super::pipeline::pipeline_key(&st).bias;
        assert_eq!(
            k,
            Some(super::super::pipeline::DepthBias {
                bias: b.to_bits(),
                slope: 1.5f32.to_bits(),
                steps: false,
            })
        );
        assert_eq!(depth_bias(k, "depth24plus-stencil8", true), (16, 1.5));
        assert_eq!(depth_bias(k, "depth16unorm", true), (0, 1.5));
        assert_eq!(depth_bias(k, "depth32float", false), (0, 0.0));
    }

    /// An INSTANCEDATA stream's buffer steps per instance in the pipeline's JSON; others don't.
    #[test]
    fn instance_step_json() {
        let attrs: Vec<Attr> = vec![(0, 0, "float32x3", 0), (4, 1, "float32x4", 16)];
        assert_eq!(
            buffers_json(&[12, 64], &attrs, 0b10),
            r#"{"stride":12,"attrs":[[0,"float32x3",0]]},{"stride":64,"attrs":[[4,"float32x4",16]],"step":"instance"}"#
        );
        assert!(!buffers_json(&[12, 64], &attrs, 0).contains("step"));
    }

    /// A negative base vertex reads from base + lowest index, not from the lowest index alone.
    #[test]
    fn negative_base_vertex_range() {
        assert_eq!(first_vertex(-100, 150, true), 50);
        assert_eq!(first_vertex(-100, 50, true), 0);
        assert_eq!(first_vertex(20, 5, true), 25);
        assert_eq!(first_vertex(0, 7, false), 7);
    }

    /// A stream of stride 6 is re-strided to 8: each vertex's bytes, then zeros.
    #[test]
    fn restride_pads_vertices() {
        let v: Vec<u8> = (1..=12).collect();
        assert_eq!(
            restride(&v, 6, 8),
            [1, 2, 3, 4, 5, 6, 0, 0, 7, 8, 9, 10, 11, 12, 0, 0]
        );
        assert_eq!(restride(&v, 4, 4), v);
        assert_eq!(restride(&v, 0, 0), v);
    }

    /// Against an X8R8G8B8 target, the destination's alpha is 1: DESTALPHA blends as ONE,
    /// INVDESTALPHA and SRCALPHASAT as ZERO; other factors don't change, nor do targets with
    /// alpha.
    #[test]
    fn x8r8g8b8_target_alpha_reads_one() {
        assert!(no_alpha_target(fmt::X8R8G8B8));
        assert!(!no_alpha_target(fmt::A8R8G8B8));
        assert!(!no_alpha_target(fmt::A16B16G16R16F));
        assert_eq!(opaque_dst_factor(7), 2);
        assert_eq!(opaque_dst_factor(8), 1);
        assert_eq!(opaque_dst_factor(11), 1);
        for b in [1, 2, 3, 4, 5, 6, 9, 10, 12, 13, 14, 15] {
            assert_eq!(opaque_dst_factor(b), b);
        }
    }

    /// WebGPU read-backs into D3D formats by layout (MS docs D3DFORMAT; WebGPU spec formats):
    /// bgra8unorm is A8R8G8B8's bytes, rgba8unorm A8B8G8R8's; r32float, rg16float and
    /// rgb10a2unorm are R32F's, G16R16F's and A2B10G10R10's; A2R10G10B10 swaps R and B (B in
    /// bits 0-9); anything else isn't written.
    #[test]
    fn read_back_layouts() {
        use Layout::*;
        assert_eq!(read_back_layout("bgra8unorm", fmt::A8R8G8B8), Some(Same));
        assert_eq!(read_back_layout("bgra8unorm", fmt::X8R8G8B8), Some(Same));
        assert_eq!(read_back_layout("rgba8unorm", fmt::A8B8G8R8), Some(Same));
        assert_eq!(read_back_layout("rgba8unorm", fmt::A8R8G8B8), Some(SwapRB8));
        assert_eq!(read_back_layout("bgra8unorm", fmt::X8B8G8R8), Some(SwapRB8));
        assert_eq!(read_back_layout("r32float", fmt::R32F), Some(Same));
        assert_eq!(read_back_layout("rg16float", fmt::G16R16F), Some(Same));
        assert_eq!(
            read_back_layout("rgb10a2unorm", fmt::A2B10G10R10),
            Some(Ten)
        );
        assert_eq!(
            read_back_layout("rgb10a2unorm", fmt::A2R10G10B10),
            Some(Ten)
        );
        assert_eq!(read_back_layout("r32float", fmt::A8R8G8B8), None);
        assert_eq!(read_back_layout("bgra8unorm", fmt::R32F), None);
        assert_eq!(read_back_layout("rg16float", fmt::R32F), None);
        // 1.0 as an R32F texel stays 0x3f800000; G16R16F (R 1.0, G -2.0) stays as stored.
        let one = 1.0f32.to_bits().to_le_bytes();
        assert_eq!(raw_texel(Same, fmt::R32F, one), Some(one));
        assert_eq!(
            raw_texel(Same, fmt::G16R16F, [0x00, 0x3c, 0x00, 0xc0]),
            Some([0x00, 0x3c, 0x00, 0xc0])
        );
        assert_eq!(
            raw_texel(SwapRB8, fmt::A8R8G8B8, [1, 2, 3, 4]),
            Some([3, 2, 1, 4])
        );
        // R 0x3ff, G 0x155, B 1, A 3.
        let v: u32 = 3 << 30 | 1 << 20 | 0x155 << 10 | 0x3ff;
        assert_eq!(
            raw_texel(Ten, fmt::A2R10G10B10, v.to_le_bytes()),
            Some((3u32 << 30 | 0x3ff << 20 | 0x155 << 10 | 1).to_le_bytes())
        );
        assert_eq!(
            raw_texel(Ten, fmt::A2B10G10R10, v.to_le_bytes()),
            Some(v.to_le_bytes())
        );
    }

    /// Decode `(Op::Targets args, Op::Clear args)` events recorded after `start_word`.
    #[derive(Debug, PartialEq, Eq)]
    enum ClearCmd {
        Targets([u32; 7]),
        Clear {
            flags: u32,
            r: u32,
            g: u32,
            b: u32,
            z: u32,
        },
    }

    fn decode_clear_cmds(words: &[u32]) -> Vec<ClearCmd> {
        let mut out = Vec::new();
        let mut i = 0usize;
        while i < words.len() {
            match words[i] {
                1 => {
                    // Op::Create(handle, kind, byte_len, bytes...)
                    let blen = words.get(i + 3).copied().unwrap_or(0) as usize;
                    i = i.saturating_add(4 + blen.div_ceil(4));
                }
                2 => i = i.saturating_add(2),
                30 => {
                    // Op::Targets(w, h, c0, c1, c2, c3, depth)
                    out.push(ClearCmd::Targets([
                        words[i + 1],
                        words[i + 2],
                        words[i + 3],
                        words[i + 4],
                        words[i + 5],
                        words[i + 6],
                        words[i + 7],
                    ]));
                    i = i.saturating_add(8);
                }
                31 => {
                    // Op::Clear(flags, r, g, b, a, z, s, x, y, w, h)
                    out.push(ClearCmd::Clear {
                        flags: words[i + 1],
                        r: words[i + 2],
                        g: words[i + 3],
                        b: words[i + 4],
                        z: words[i + 6],
                    });
                    i = i.saturating_add(12);
                }
                op => panic!("unexpected op {op} in clear command stream"),
            }
        }
        out
    }

    /// Z1: Clearing a small render target paired with a larger depth buffer clears the stand-in
    /// depth buffer (`depth_subst`) that subsequent draws actually use, and leaves `cur.targets`
    /// pointing at `(rt, depth_subst)`.
    #[test]
    fn clear_mismatched_sizes_clears_standin_depth_buffer() {
        let ctx = crate::test_util::context();
        let mut g = Gpu::new(64, 64);
        let mut st = State::default();
        super::super::reset_states(&mut st, true, 32, 32);
        let (rt, ds) = (0x9500_0001, 0x9500_0002);
        st.objects.insert(
            rt,
            super::super::surface(
                32,
                32,
                fmt::A8R8G8B8,
                super::super::D3DUSAGE_RENDERTARGET,
                0,
                0,
            ),
        );
        st.objects.insert(
            ds,
            super::super::surface(
                64,
                64,
                fmt::D24S8,
                super::super::D3DUSAGE_DEPTHSTENCIL,
                0,
                0,
            ),
        );
        st.render_targets = [rt, 0, 0, 0];
        st.depth_stencil = ds;
        st.viewport = [0, 0, 32, 32, 0, 1.0f32.to_bits()];

        let start = g.core.rec.recorded().len();
        g.clear_with(&ctx, &mut st, &[], 3, 0xff11_2233, 1.0, 0);
        let cmds = decode_clear_cmds(&g.core.rec.recorded()[start..]);
        let subst_view = g
            .depth_subst
            .get(&(ds, 32, 32))
            .map(|&(_, v)| v)
            .expect("clear must create/use the 32x32 stand-in depth buffer");
        let rt_view = *g.att_views.get(&(rt, 0, 0)).expect("rt view");

        // Must bind `(32x32, rt_view, ..., subst_view)` and clear both color and depth on it.
        assert!(
            cmds.windows(2).any(|w| {
                w[0] == ClearCmd::Targets([32, 32, rt_view, 0, 0, 0, subst_view])
                    && matches!(w[1], ClearCmd::Clear { flags: 3, z, .. } if z == 1.0f32.to_bits())
            }),
            "expected stand-in depth buffer clear in {cmds:?}"
        );
        assert_eq!(g.core.cur.targets.unwrap().depth, subst_view);
    }

    /// Z4 + Z3: Mid-frame depth-only and color-only clears with equal-sized RT and DS emit no
    /// `Op::Targets` (staying in the open render pass), and `D3DRS_SRGBWRITEENABLE` does not
    /// encode the clear color (matching draws).
    #[test]
    fn clear_equal_sizes_stays_in_open_pass_and_skips_srgb_encode() {
        let ctx = crate::test_util::context();
        let mut g = Gpu::new(64, 64);
        let mut st = State::default();
        super::super::reset_states(&mut st, true, 64, 64);
        let (rt, ds) = (0x9500_0010, 0x9500_0011);
        st.objects.insert(
            rt,
            super::super::surface(
                64,
                64,
                fmt::A8R8G8B8,
                super::super::D3DUSAGE_RENDERTARGET,
                0,
                0,
            ),
        );
        st.objects.insert(
            ds,
            super::super::surface(
                64,
                64,
                fmt::D24S8,
                super::super::D3DUSAGE_DEPTHSTENCIL,
                0,
                0,
            ),
        );
        st.render_targets = [rt, 0, 0, 0];
        st.depth_stencil = ds;
        st.viewport = [0, 0, 64, 64, 0, 1.0f32.to_bits()];
        st.render_states[rs::SRGBWRITEENABLE] = 1;

        // Simulate an already-open pass targeting (rt, ds) from an earlier draw.
        let rts = st.render_targets;
        g.targets(&ctx, &mut st, rts, ds).expect("targets");
        let start = g.core.rec.recorded().len();

        g.clear_with(&ctx, &mut st, &[], 2, 0, 1.0, 0); // depth-only mid-frame Clear
        g.clear_with(&ctx, &mut st, &[], 1, 0x7f7f_7f7f, 1.0, 0); // color-only Clear
        let cmds = decode_clear_cmds(&g.core.rec.recorded()[start..]);
        let expected_ch = (0x7f as f32 / 255.0).to_bits();
        assert_eq!(
            cmds,
            vec![
                ClearCmd::Clear {
                    flags: 2,
                    r: 0.0f32.to_bits(),
                    g: 0.0f32.to_bits(),
                    b: 0.0f32.to_bits(),
                    z: 1.0f32.to_bits(),
                },
                ClearCmd::Clear {
                    flags: 1,
                    r: expected_ch,
                    g: expected_ch,
                    b: expected_ch,
                    z: 1.0f32.to_bits(),
                },
            ],
            "equal-size clears must not emit Op::Targets and must not sRGB-encode clear color"
        );
    }

    /// Z5: Two palettised (P8) textures drawn with two palettes upload once each, do not
    /// re-upload when switching palettes between frames, and only the texture whose palette
    /// entries actually change re-uploads on palette animation.
    #[test]
    fn paletted_textures_upload_only_when_own_palette_changes() {
        let mut ctx = crate::test_util::context_of(4 << 20);
        let mut g = Gpu::new(64, 64);
        let mut st = State::default();
        super::super::reset_states(&mut st, true, 64, 64);

        let count_writes = |words: &[u32]| -> usize {
            let mut n = 0usize;
            let mut i = 0usize;
            while i < words.len() {
                match words[i] {
                    1 => {
                        let blen = words.get(i + 3).copied().unwrap_or(0) as usize;
                        i = i.saturating_add(4 + blen.div_ceil(4));
                    }
                    21 => {
                        // Op::WriteTexture(tex, mip, layer, x, y, w, h, d, bpr, rpi, byte_len, bytes...)
                        n += 1;
                        let blen = words.get(i + 11).copied().unwrap_or(0) as usize;
                        i = i.saturating_add(12 + blen.div_ceil(4));
                    }
                    _ => break,
                }
            }
            n
        };

        let (t0, t1) = (0x9500_0100, 0x9500_0101);
        for (h, addr) in [(t0, 0x10_0000u32), (t1, 0x10_1000u32)] {
            ctx.memory.write::<[u8; 16]>(addr, [1u8; 16]);
            let mut obj = super::super::surface(4, 4, fmt::P8, 0, super::super::D3DPOOL_MANAGED, 0);
            obj.kind = Some(Kind::Texture);
            obj.data = addr;
            obj.dirty = true;
            st.objects.insert(h, obj);
        }

        let pal0 = [[255, 0, 0, 255]; 256];
        let pal1 = [[0, 255, 0, 255]; 256];
        st.palettes.insert(0, pal0);
        st.palette_versions.insert(0, 1);
        st.palettes.insert(1, pal1);
        st.palette_versions.insert(1, 1);

        // Frame 1: draw t0 with palette 0 (1 upload), draw t1 with palette 1 (1 upload).
        st.current_palette = 0;
        g.palette = pal0;
        let s0 = g.core.rec.recorded().len();
        g.texture(&ctx, &mut st, t0).expect("t0");
        assert_eq!(count_writes(&g.core.rec.recorded()[s0..]), 1);

        st.current_palette = 1;
        g.palette = pal1;
        let s1 = g.core.rec.recorded().len();
        g.texture(&ctx, &mut st, t1).expect("t1");
        assert_eq!(count_writes(&g.core.rec.recorded()[s1..]), 1);

        // Frame 2: switching back to palette 0 for t0 and palette 1 for t1 uploads ZERO times!
        st.current_palette = 0;
        g.palette = pal0;
        let s2 = g.core.rec.recorded().len();
        g.texture(&ctx, &mut st, t0).expect("t0 repeat");
        assert_eq!(count_writes(&g.core.rec.recorded()[s2..]), 0);

        st.current_palette = 1;
        g.palette = pal1;
        let s3 = g.core.rec.recorded().len();
        g.texture(&ctx, &mut st, t1).expect("t1 repeat");
        assert_eq!(count_writes(&g.core.rec.recorded()[s3..]), 0);

        // Palette animation on palette 0 only: t0 re-uploads once, t1 stays at 0 uploads.
        let pal0_v2 = [[0, 0, 255, 255]; 256];
        st.palettes.insert(0, pal0_v2);
        st.palette_versions.insert(0, 2);
        st.current_palette = 0;
        g.palette = pal0_v2;
        let s4 = g.core.rec.recorded().len();
        g.texture(&ctx, &mut st, t0).expect("t0 animated");
        assert_eq!(count_writes(&g.core.rec.recorded()[s4..]), 1);

        st.current_palette = 1;
        g.palette = pal1;
        let s5 = g.core.rec.recorded().len();
        g.texture(&ctx, &mut st, t1).expect("t1 unaffected");
        assert_eq!(count_writes(&g.core.rec.recorded()[s5..]), 0);
    }

    /// Z7 + Z22: Partial lock on a D3DPOOL_DEFAULT buffer uploads only the locked range,
    /// not the entire buffer, and triggers no hazard submit when an earlier draw read a
    /// disjoint range.
    #[test]
    fn partial_lock_default_buffer_uploads_only_locked_range() {
        let mut ctx = crate::test_util::context_of(4 << 20);
        let mut g = Gpu::new(64, 64);
        let mut st = State::default();
        super::super::reset_states(&mut st, true, 64, 64);

        let vb = 0x9500_0200;
        let addr = 0x10_2000u32;
        ctx.memory.write::<[u8; 64]>(addr, [0x55u8; 64]);
        st.objects.insert(
            vb,
            super::super::Object {
                kind: Some(Kind::VertexBuffer),
                pool: super::super::D3DPOOL_DEFAULT,
                size: 64,
                data: addr,
                ..Default::default()
            },
        );

        // First sync creates buffer and uploads 0..64; record draw reading 0..16.
        let h = g
            .sync_buffer(&ctx, &mut st, vb, false, (0, 16))
            .expect("vb");
        g.core.flush_data();
        assert_eq!(
            g.core.drawn.get(&h).map(Vec::as_slice),
            Some(&[(0, 16)][..])
        );

        // Simulate a partial lock at offset 32, len 16 (flags = 0), then unlock.
        {
            let o = st.objects.get_mut(&vb).unwrap();
            o.locked.push((32, 16));
        }
        let start = g.core.rec.recorded().len();
        g.sync_buffer(&ctx, &mut st, vb, false, (0, 64))
            .expect("vb partial");
        g.core.flush_data();
        let words = g.core.rec.recorded()[start..].to_vec();

        // Expect exactly one Op::WriteBuffer (20) at offset 32, byte length 16, and no Submit (32).
        let mut wb = Vec::new();
        let mut submits = 0usize;
        let mut i = 0usize;
        while i < words.len() {
            match words[i] {
                20 => {
                    // Op::WriteBuffer(buf, off, len, bytes...)
                    let buf = words[i + 1];
                    let off = words[i + 2];
                    let blen = words[i + 3];
                    wb.push((buf, off, blen));
                    i = i.saturating_add(4 + (blen as usize).div_ceil(4));
                }
                32 => {
                    submits += 1;
                    i += 1;
                }
                other => panic!("unexpected opcode {other} in partial buffer upload"),
            }
        }
        assert_eq!(wb, vec![(h, 32, 16)]);
        assert_eq!(submits, 0);
    }

    /// Z22: Rotating swapchain surfaces swaps both texture storage and attachment views so
    /// subsequent Present shows the rotated surface handle and invalidates cached targets.
    #[test]
    fn rotate_surfaces_presents_rotated_backbuffer_view() {
        let ctx = crate::test_util::context_of(4 << 20);
        let mut g = Gpu::new(64, 64);
        let mut st = State::default();
        super::super::reset_states(&mut st, true, 64, 64);

        let (bb0, bb1) = (0x9500_0210, 0x9500_0211);
        for h in [bb0, bb1] {
            let mut s = super::super::surface(
                64,
                64,
                fmt::A8R8G8B8,
                super::super::D3DUSAGE_RENDERTARGET,
                super::super::D3DPOOL_DEFAULT,
                0,
            );
            s.kind = Some(Kind::Surface);
            st.objects.insert(h, s);
        }

        let (v0_before, _) = g.attachment(&ctx, &mut st, bb0).expect("bb0");
        let (v1_before, _) = g.attachment(&ctx, &mut st, bb1).expect("bb1");
        assert_ne!(v0_before, v1_before);

        // Present before rotate -> emits Op::Present with v0_before.
        let s0 = g.core.rec.recorded().len();
        assert!(g.present_inner(&ctx, &mut st, bb0));
        let rec0 = g.core.rec.recorded()[s0..].to_vec();
        assert_eq!(rec0, vec![Op::Present as u32, v0_before, 64, 64]);

        // Rotate [bb0, bb1] -> bb0 now owns v1_before's texture/view, cur.targets cleared.
        g.targets(&ctx, &mut st, [bb0, 0, 0, 0], 0);
        assert!(g.core.cur.targets.is_some());
        g.rotate_surfaces_inner(&ctx, &mut st, &[bb0, bb1]);
        assert!(g.core.cur.targets.is_none());

        // Present bb0 after rotate -> emits Op::Present with v1_before!
        let s1 = g.core.rec.recorded().len();
        assert!(g.present_inner(&ctx, &mut st, bb0));
        let rec1 = g.core.rec.recorded()[s1..].to_vec();
        assert_eq!(rec1, vec![Op::Present as u32, v1_before, 64, 64]);
    }

    /// Z10: WebGPU `ps_block` clamps `st.ps_const_f` once at upload for `ps_1_x` modules
    /// and leaves `ps_2_0+` modules unclamped.
    #[test]
    fn ps_block_clamps_uniform_constants_only_for_ps_1_x() {
        use super::super::shader::{asm::*, op, reg};

        let mut g = Gpu::new(64, 64);
        let mut st = State::default();
        super::super::reset_states(&mut st, true, 64, 64);
        st.ps_const_f[0] = [2.5, -3.0, 0.25, 1.0];

        let words_to_bytes =
            |w: &[u32]| -> Vec<u8> { w.iter().flat_map(|v| v.to_le_bytes()).collect() };
        let ps14_h = 0x9500_0301;
        let ps20_h = 0x9500_0302;
        st.objects.insert(
            ps14_h,
            super::super::Object {
                kind: Some(Kind::PixelShader),
                blob: words_to_bytes(&[
                    ps(1, 4),
                    ins(op::MOV),
                    dst(reg::TEMP, 0, 0xf),
                    src(reg::CONST, 0, "xyzw", 0),
                    END,
                ]),
                ..Default::default()
            },
        );
        st.objects.insert(
            ps20_h,
            super::super::Object {
                kind: Some(Kind::PixelShader),
                blob: words_to_bytes(&[
                    ps(2, 0),
                    ins(op::MOV) | (2 << 24),
                    dst(reg::COLOROUT, 0, 0xf),
                    src(reg::CONST, 0, "xyzw", 0),
                    END,
                ]),
                ..Default::default()
            },
        );

        let k14 = ModKey::Ps(ps14_h, glsl::PsKey::default());
        let (size14, l14) = {
            let m = g.module(&st, k14).expect("ps14 module");
            assert!(m.clamp_consts);
            (m.size, m.layout)
        };
        let b14 = g.ps_block(&st, k14, size14, &l14);
        assert_eq!(
            b14[l14.c as usize].map(f32::from_bits),
            [1.0, -1.0, 0.25, 1.0]
        );

        let k20 = ModKey::Ps(ps20_h, glsl::PsKey::default());
        let (size20, l20) = {
            let m = g.module(&st, k20).expect("ps20 module");
            assert!(!m.clamp_consts);
            (m.size, m.layout)
        };
        let b20 = g.ps_block(&st, k20, size20, &l20);
        assert_eq!(
            b20[l20.c as usize].map(f32::from_bits),
            [2.5, -3.0, 0.25, 1.0]
        );
    }
}
