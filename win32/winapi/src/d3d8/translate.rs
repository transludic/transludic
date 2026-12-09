// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// register_usage, type_size, token_len, convert_declaration, stage_state, caps_8 follow Wine
// (found by the provenance review, issue 628 follow-up); the rest is this project's. See NOTICE
// and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/d3d8/vertexdeclaration.c:
//   Copyright 2007 Henri Verbeet
// Wine 12.0-rc1 dlls/d3d8/shader.c:
//   Copyright 2002-2003 Jason Edmeades
// Wine 12.0-rc1 dlls/d3d8/device.c:
//   Copyright 2002-2004 Jason Edmeades
//   Copyright 2004 Christian Costa
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! Direct3D 8 → 9 translation of values and token streams: pure functions, no device state (unit
//! tested here; d3d8/mod.rs applies them). Each follows Wine's d3d8 (dlls/d3d8, LGPL; read, not
//! linked), which translates d3d8 to wined3d the way d3d9 does.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use crate::d3d9::shader::{self, reg};

pub const D3DERR_INVALIDCALL: u32 = 0x8876_086C;

// D3DVSD token fields (include/d3d8types.h).
const TOKENTYPE_SHIFT: u32 = 29;
const TOKEN_NOP: u32 = 0;
const TOKEN_STREAM: u32 = 1;
const TOKEN_STREAMDATA: u32 = 2;
const TOKEN_TESSELLATOR: u32 = 3;
const TOKEN_CONSTMEM: u32 = 4;
const TOKEN_EXT: u32 = 5;
pub const D3DVSD_END: u32 = 0xFFFF_FFFF;
const STREAMNUMBER_MASK: u32 = 0xF;
const STREAMTESS_MASK: u32 = 1 << 28;
const DATALOADTYPE_MASK: u32 = 1 << 28;
const VERTEXREG_MASK: u32 = 0x1F;
const DATATYPE_SHIFT: u32 = 16;
const SKIPCOUNT_SHIFT: u32 = 16;
const CONSTCOUNT_SHIFT: u32 = 25;
const CONSTADDRESS_MASK: u32 = 0x7F;

/// The longest declaration read from guest memory (tokens): Wine stops at 127 elements; a stream
/// without an END token is the program's bug, not an endless read.
pub const MAX_DECL_TOKENS: usize = 4096;

/// D3DDECLUSAGE values (d3d9types.h).
pub mod usage {
    pub const POSITION: u8 = 0;
    pub const BLENDWEIGHT: u8 = 1;
    pub const BLENDINDICES: u8 = 2;
    pub const NORMAL: u8 = 3;
    pub const PSIZE: u8 = 4;
    pub const TEXCOORD: u8 = 5;
    pub const COLOR: u8 = 10;
}

// provenance: wine-data/fact dlls/d3d8/vertexdeclaration.c wined3d_usage_lookup[] (lines 214-235) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// D3DVSDE_* register → (D3DDECLUSAGE, usage index): the semantic each d3d8 input register
/// stands for. Wine: dlls/d3d8/vertexdeclaration.c wined3d_usage_lookup.
pub fn register_usage(reg: u32) -> Option<(u8, u8)> {
    use usage::*;
    Some(match reg {
        0 => (POSITION, 0),
        1 => (BLENDWEIGHT, 0),
        2 => (BLENDINDICES, 0),
        3 => (NORMAL, 0),
        4 => (PSIZE, 0),
        5 => (COLOR, 0),
        6 => (COLOR, 1),
        7..=14 => (TEXCOORD, reg.wrapping_sub(7) as u8),
        15 => (POSITION, 1),
        16 => (NORMAL, 1),
        _ => return None,
    })
}

// provenance: wine-data/fact dlls/d3d8/vertexdeclaration.c wined3d_type_sizes[] (lines 172-191, first 8 rows)
/// Bytes of a D3DVSDT_* type (the same numbers as D3DDECLTYPE FLOAT1..SHORT4).
/// Wine: dlls/d3d8/vertexdeclaration.c wined3d_type_sizes.
pub fn type_size(ty: u32) -> Option<u32> {
    Some(match ty {
        0 => 4,
        1 => 8,
        2 => 12,
        3 => 16,
        4 | 5 | 6 => 4,
        7 => 8,
        _ => return None,
    })
}

/// One D3DVERTEXELEMENT9 (Stream, Offset, Type, Method, Usage, UsageIndex).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Element {
    pub stream: u16,
    pub offset: u16,
    pub ty: u8,
    pub usage: u8,
    pub index: u8,
    /// The d3d8 input register (v#) the element feeds.
    pub reg: u8,
}

impl Element {
    pub fn bytes(&self) -> [u8; 8] {
        let s = self.stream.to_le_bytes();
        let o = self.offset.to_le_bytes();
        [s[0], s[1], o[0], o[1], self.ty, 0, self.usage, self.index]
    }
}

/// D3DDECL_END().
pub const ELEMENT_END: [u8; 8] = [0xff, 0, 0, 0, 17, 0, 0, 0];

/// A d3d8 vertex shader declaration (DWORD tokens), converted.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Declaration {
    pub elements: Vec<Element>,
    /// Bit per stream the declaration reads.
    pub stream_map: u32,
    /// D3DVSD_CONST tokens: (first constant, values as bits), loaded as the shader's own.
    pub constants: Vec<(u32, [u32; 4])>,
    /// The tokens up to and including D3DVSD_END (GetVertexShaderDeclaration's copy).
    pub tokens: Vec<u32>,
}

impl Declaration {
    /// The D3DVERTEXELEMENT9 array, D3DDECL_END-terminated.
    pub fn elements9(&self) -> Vec<u8> {
        let mut v = Vec::new();
        for e in &self.elements {
            v.extend_from_slice(&e.bytes());
        }
        v.extend_from_slice(&ELEMENT_END);
        v
    }
}

// provenance: wine-port dlls/d3d8/vertexdeclaration.c parse_token (lines 74-126, tokenlen computation) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// The length in tokens of the declaration token at `tokens[0]` (with its data).
/// Wine: dlls/d3d8/vertexdeclaration.c parse_token.
pub fn token_len(token: u32) -> usize {
    match token >> TOKENTYPE_SHIFT {
        TOKEN_CONSTMEM => ((token >> CONSTCOUNT_SHIFT) & 0xF)
            .wrapping_mul(4)
            .wrapping_add(1) as usize,
        TOKEN_EXT => ((token >> CONSTCOUNT_SHIFT) & 0xF).wrapping_add(1) as usize,
        _ => 1,
    }
}

// provenance: wine-port dlls/d3d8/vertexdeclaration.c convert_to_wined3d_declaration (lines 238-286) + load_local_constants (128-155); dlls/d3d8/shader.c d3d8_vertex_shader_init normal check (lines 85-109) (LGPL-2.1-or-later)
/// Convert a declaration's tokens (`tokens` may run past D3DVSD_END: reading stops there).
/// `fixed_function`: no shader byte code (a non-FLOAT3 normal is refused then).
/// Wine: dlls/d3d8/vertexdeclaration.c convert_to_wined3d_declaration, dlls/d3d8/shader.c
/// d3d8_vertex_shader_init (the normal check), load_local_constants.
pub fn convert_declaration(tokens: &[u32], fixed_function: bool) -> Result<Declaration, u32> {
    let mut d = Declaration::default();
    let mut stream: u16 = 0;
    let mut offset: u32 = 0;
    let mut i = 0;
    loop {
        let Some(&t) = tokens.get(i) else {
            // No D3DVSD_END within what was read.
            return Err(D3DERR_INVALIDCALL);
        };
        if t == D3DVSD_END {
            d.tokens = tokens.get(..=i).unwrap_or_default().to_vec();
            return Ok(d);
        }
        let len = token_len(t);
        match t >> TOKENTYPE_SHIFT {
            TOKEN_STREAM if t & STREAMTESS_MASK == 0 => {
                stream = (t & STREAMNUMBER_MASK) as u16;
                offset = 0;
            }
            TOKEN_STREAMDATA if t & DATALOADTYPE_MASK == 0 => {
                let ty = (t >> DATATYPE_SHIFT) & 0xF;
                let r = t & VERTEXREG_MASK;
                let (Some(size), Some((u, ui))) = (type_size(ty), register_usage(r)) else {
                    return Err(D3DERR_INVALIDCALL);
                };
                if fixed_function && r == 3 && ty != 2 {
                    // A non-FLOAT3 normal with the fixed-function pipeline.
                    return Err(D3DERR_INVALIDCALL);
                }
                d.elements.push(Element {
                    stream,
                    offset: offset as u16,
                    ty: ty as u8,
                    usage: u,
                    index: ui,
                    reg: r as u8,
                });
                d.stream_map |= 1 << stream;
                offset = offset.saturating_add(size);
                // Wine stops reading at 127 elements ("More than 127 elements?"): the
                // declaration is what was read, up to and including this token.
                if d.elements.len() >= 127 {
                    d.tokens = tokens.get(..=i).unwrap_or_default().to_vec();
                    return Ok(d);
                }
            }
            TOKEN_STREAMDATA => {
                // D3DVSD_SKIP(count): count DWORDs of the stream the shader doesn't read.
                offset = offset.saturating_add(((t >> SKIPCOUNT_SHIFT) & 0xF).wrapping_mul(4));
            }
            TOKEN_CONSTMEM => {
                let count = (t >> CONSTCOUNT_SHIFT) & 0xF;
                let first = t & CONSTADDRESS_MASK;
                for k in 0..count as usize {
                    let at = i.saturating_add(1).saturating_add(k.saturating_mul(4));
                    let Some(Ok(v)) = tokens
                        .get(at..at.saturating_add(4))
                        .map(<[u32; 4]>::try_from)
                    else {
                        return Err(D3DERR_INVALIDCALL);
                    };
                    d.constants.push((first.wrapping_add(k as u32), v));
                }
            }
            // Stream tessellation and the tessellator: N-patches, which nothing implements
            // (DrawRectPatch/DrawTriPatch are refused); EXT and NOP: skipped, as Wine does.
            // A type-7 token other than D3DVSD_END itself is skipped too (Wine's loop ends only
            // at D3DVSD_END()).
            TOKEN_STREAM | TOKEN_TESSELLATOR | TOKEN_EXT | TOKEN_NOP => {}
            _ => {}
        }
        i = i.saturating_add(len);
    }
}

/// How SetVertexShader's DWORD is read: an FVF up to VS_HIGHESTFIXEDFXF, a handle above it.
/// Wine: dlls/d3d8/device.c d3d8_device_SetVertexShader.
pub const VS_HIGHESTFIXEDFXF: u32 = 0xF000_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VertexShaderArg {
    Fvf(u32),
    /// The handle table index (handle - VS_HIGHESTFIXEDFXF - 1).
    Handle(u32),
}

pub fn vertex_shader_arg(v: u32) -> VertexShaderArg {
    if v <= VS_HIGHESTFIXEDFXF {
        VertexShaderArg::Fvf(v)
    } else {
        VertexShaderArg::Handle(v.wrapping_sub(VS_HIGHESTFIXEDFXF).wrapping_sub(1))
    }
}

/// The handle CreateVertexShader returns for table index `i`.
pub fn vertex_shader_handle(i: u32) -> u32 {
    i.wrapping_add(VS_HIGHESTFIXEDFXF + 1)
}

/// Shader versions d3d8 takes: vs 1.0 and 1.1, ps 1.0 to 1.4. Others are refused
/// (D3DERR_INVALIDCALL), as Windows' d3d8 does (Wine: wined3d_shader_create_vs/ps refuse what
/// the d3d8 caps don't claim: VertexShaderVersion 1.1, PixelShaderVersion 1.4).
pub fn shader_version_ok(vertex: bool, version_token: u32) -> bool {
    let (kind, major, minor) = (
        version_token >> 16,
        (version_token >> 8) & 0xff,
        version_token & 0xff,
    );
    if vertex {
        kind == 0xfffe && major == 1 && minor <= 1
    } else {
        kind == 0xffff && major == 1 && minor <= 4
    }
}

/// A d3d8 vertex shader's byte code as d3d9 takes it: d3d8 shaders have no dcl instructions,
/// their inputs are bound by register through the declaration (wined3d: element->output_slot =
/// the register). d3d9 binds by semantic (dcl), so a dcl with the register's semantic
/// (`register_usage`) is put in for every input register the declaration feeds (code that reads
/// one it doesn't feed is refused);
/// the declaration's D3DVSD_CONST values become def instructions (the shader's local constants,
/// which override SetVertexShaderConstant's, as wined3d_shader_set_local_constants_float does).
/// Wine: dlls/d3d8/shader.c d3d8_vertex_shader_init, vertexdeclaration.c.
pub fn vs_with_dcls(code: &[u32], decl: &Declaration) -> Result<Vec<u32>, u32> {
    let version = *code.first().ok_or(D3DERR_INVALIDCALL)?;
    if !shader_version_ok(true, version) {
        return Err(D3DERR_INVALIDCALL);
    }
    let parsed = shader::parse(code).map_err(|_| D3DERR_INVALIDCALL)?;
    let declared: Vec<u32> = decl.elements.iter().map(|e| e.reg as u32).collect();
    let mut regs = declared.clone();
    let mut have_dcl = Vec::new();
    for ins in &parsed.ins {
        if ins.op == shader::op::DCL
            && let Some(d) = ins.dst
        {
            have_dcl.push(d.reg.num as u32);
        }
        for s in &ins.src {
            if s.reg.ty == reg::INPUT {
                // Every input register the shader reads must be supplied by the declaration
                // (Wine: wined3d/vertexdeclaration.c vertex_declaration_supplies_shader_inputs;
                // tests/device.c test_shader: Pure Pinball depends on the refusal).
                if !declared.contains(&(s.reg.num as u32)) {
                    return Err(D3DERR_INVALIDCALL);
                }
                regs.push(s.reg.num as u32);
            }
        }
    }
    regs.sort_unstable();
    regs.dedup();
    let mut out = Vec::new();
    out.push(version);
    for r in regs {
        if have_dcl.contains(&r) {
            continue;
        }
        let Some((u, ui)) = register_usage(r) else {
            continue;
        };
        out.push(shader::op::DCL as u32);
        out.push(0x8000_0000 | u as u32 | (ui as u32) << 16);
        out.push(dst_token(reg::INPUT, r));
    }
    for (c, v) in &decl.constants {
        out.push(shader::op::DEF as u32);
        out.push(dst_token(reg::CONST, *c));
        out.extend_from_slice(v);
    }
    out.extend_from_slice(code.get(1..).unwrap_or_default());
    Ok(out)
}

/// A destination parameter token writing all four components of register `n` of type `ty`.
fn dst_token(ty: u8, n: u32) -> u32 {
    let t = ty as u32;
    0x8000_0000 | (t & 7) << 28 | (t & 0x18) << 8 | 0xf << 16 | (n & 0x7ff)
}

/// The tokens of a shader in guest memory, up to and including its end token (0x0000FFFF), read
/// a word at a time; None if there is no end within `max` tokens. Comments are skipped whole, so
/// a comment's data can't end the shader early.
pub fn shader_tokens(read: impl Fn(u32) -> u32, max: usize) -> Option<Vec<u32>> {
    let mut v = Vec::new();
    v.push(read(0));
    let mut i = 1usize;
    while i < max {
        let t = read(i as u32);
        v.push(t);
        i = i.saturating_add(1);
        if t == 0x0000_ffff {
            return Some(v);
        }
        if t & 0xffff == 0xfffe {
            let n = ((t >> 16) & 0x7fff) as usize;
            for _ in 0..n {
                if i >= max {
                    return None;
                }
                v.push(read(i as u32));
                i = i.saturating_add(1);
            }
        }
    }
    None
}

/// A d3d8 render state as d3d9 has it. Wine: dlls/d3d8/device.c wined3d_render_state_from_d3d
/// (ZBIAS is wined3d's DEPTHBIAS, read as an integer: the device is made with
/// WINED3D_LEGACY_DEPTH_BIAS; EDGEANTIALIAS is ANTIALIASEDLINEENABLE).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderState {
    /// The same slot in d3d9's render states.
    Same(u32),
    /// Another d3d9 slot.
    Moved(u32),
}

pub const D3DRS_ZBIAS: u32 = 47;
pub const D3DRS_EDGEANTIALIAS: u32 = 40;
pub const D3DRS_DEPTHBIAS: u32 = 195;
pub const D3DRS_ANTIALIASEDLINEENABLE: u32 = 176;

pub fn render_state(state: u32) -> RenderState {
    match state {
        D3DRS_ZBIAS => RenderState::Moved(D3DRS_DEPTHBIAS),
        D3DRS_EDGEANTIALIAS => RenderState::Moved(D3DRS_ANTIALIASEDLINEENABLE),
        s => RenderState::Same(s),
    }
}

/// d3d8 render states d3d9 doesn't have, which wined3d keeps (and Wine's d3d8 passes through):
/// (state, name, Wine's default). The backends don't apply them: a value other than the default
/// is a faked feature. Wine: dlls/wined3d/stateblock.c wined3d_stateblock_state_init.
pub fn d3d8_only_state(state: u32) -> Option<(&'static str, u32)> {
    Some(match state {
        10 => ("D3DRS_LINEPATTERN", 0),
        30 => ("D3DRS_ZVISIBLE", 0),
        40 => ("D3DRS_EDGEANTIALIAS", 0),
        47 => ("D3DRS_ZBIAS", 0),
        153 => ("D3DRS_SOFTWAREVERTEXPROCESSING", 0),
        164 => ("D3DRS_PATCHSEGMENTS", 1.0f32.to_bits()),
        _ => return None,
    })
}

/// A d3d8 texture stage state: d3d8 keeps the sampler states among them (d3d9 split them out).
/// Wine: dlls/d3d8/device.c tss_lookup (the same values: d3d8's filters are D3DTEXF_*, as d3d9's
/// sampler states, unlike DirectX 6's D3DTFG/D3DTFP that d3d6.rs converts).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageState {
    Texture(u32),
    Sampler(u32),
    /// Unused (0 and 12) or beyond D3DTSS_RESULTARG: Wine answers D3D_OK and does nothing.
    Invalid,
}

// provenance: wine-data/fact dlls/d3d8/device.c tss_lookup[] (lines 2334-2365) (borderline: see plans/PROVENANCE_INVENTORY.md)
pub fn stage_state(ty: u32) -> StageState {
    match ty {
        13 => StageState::Sampler(1),  // ADDRESSU
        14 => StageState::Sampler(2),  // ADDRESSV
        15 => StageState::Sampler(4),  // BORDERCOLOR
        16 => StageState::Sampler(5),  // MAGFILTER
        17 => StageState::Sampler(6),  // MINFILTER
        18 => StageState::Sampler(7),  // MIPFILTER
        19 => StageState::Sampler(8),  // MIPMAPLODBIAS
        20 => StageState::Sampler(9),  // MAXMIPLEVEL
        21 => StageState::Sampler(10), // MAXANISOTROPY
        25 => StageState::Sampler(3),  // ADDRESSW
        1..=11 | 22..=24 | 26..=28 => StageState::Texture(ty),
        _ => StageState::Invalid,
    }
}

/// D3DPRESENT_PARAMETERS (d3d8, 13 words) → d3d9's (14 words: MultiSampleQuality after
/// MultiSampleType; FullScreen_PresentationInterval is PresentationInterval).
pub fn present_params_9(p: &[u32; 13]) -> [u32; 14] {
    [
        p[0], p[1], p[2], p[3], p[4], 0, p[5], p[6], p[7], p[8], p[9], p[10], p[11], p[12],
    ]
}

/// What d3d8's CreateDevice, CreateAdditionalSwapChain and Reset write back into the program's
/// present parameters: not the swap chain's actual size and format (as d3d9 does) but what was
/// passed, with at least one back buffer; CreateDevice and CreateAdditionalSwapChain also keep
/// only D3DPRESENTFLAGS_MASK (0xfff) of the flags. Wine: dlls/d3d8/device.c
/// present_parameters_from_wined3d_swapchain_desc (the desc wined3d_swapchain_desc_from_d3d8
/// made), d3d8_device_Reset (BackBufferCount only).
pub fn present_params_written_back(p: &[u32; 13], reset: bool) -> [u32; 13] {
    let mut out = *p;
    out[3] = p[3].max(1);
    if !reset {
        out[10] = p[10] & 0xfff;
    }
    out
}

// provenance: wine-informed dlls/d3d8/device.c wined3d_swapchain_desc_from_d3d8 (validation part) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Wine's checks of d3d8 present parameters: a swap effect from DISCARD (1) to COPY_VSYNC (4);
/// at most 3 back buffers, 1 with COPY/COPY_VSYNC; a known presentation interval.
/// Wine: dlls/d3d8/device.c wined3d_swapchain_desc_from_d3d8.
pub fn present_params_valid(p: &[u32; 13]) -> bool {
    let (count, effect, interval) = (p[3], p[5], p[12]);
    if effect == 0 || effect > 4 {
        return false;
    }
    if count > 3 || ((effect == 3 || effect == 4) && count > 1) {
        return false;
    }
    // D3DPRESENT_INTERVAL_DEFAULT 0, ONE 1, TWO 2, THREE 4, FOUR 8, IMMEDIATE 0x80000000.
    matches!(interval, 0 | 1 | 2 | 4 | 8 | 0x8000_0000)
}

/// sizeof(D3DCAPS8) (include/d3d8caps.h, 53 words: MaxTextureWidth and MaxTextureHeight share
/// a line): D3DCAPS9 up to MaxPixelShaderValue (PixelShader1xMaxValue), the same fields in the
/// same order.
pub const CAPS8_SIZE: usize = 212;

/// Word indexes in D3DCAPS8 (and D3DCAPS9).
pub mod caps {
    pub const CAPS2: usize = 3;
    pub const CAPS3: usize = 4;
    pub const PRIMITIVE_MISC_CAPS: usize = 8;
    pub const RASTER_CAPS: usize = 9;
    pub const SRC_BLEND_CAPS: usize = 11;
    pub const DEST_BLEND_CAPS: usize = 12;
    pub const TEXTURE_CAPS: usize = 15;
    pub const TEXTURE_FILTER_CAPS: usize = 16;
    pub const CUBE_TEXTURE_FILTER_CAPS: usize = 17;
    pub const VOLUME_TEXTURE_FILTER_CAPS: usize = 18;
    pub const LINE_CAPS: usize = 21;
    pub const STENCIL_CAPS: usize = 34;
    pub const MAX_STREAM_STRIDE: usize = 48;
    pub const VERTEX_PROCESSING_CAPS: usize = 39;
    pub const VERTEX_SHADER_VERSION: usize = 49;
    pub const MAX_VERTEX_SHADER_CONST: usize = 50;
    pub const PIXEL_SHADER_VERSION: usize = 51;
    pub const MAX_PIXEL_SHADER_VALUE: usize = 52;
    /// Byte offsets of the shader versions (ValidateVertexShader/ValidatePixelShader's caps).
    pub const VERTEX_SHADER_VERSION_AT: u32 = 4 * VERTEX_SHADER_VERSION as u32;
    pub const PIXEL_SHADER_VERSION_AT: u32 = 4 * PIXEL_SHADER_VERSION as u32;
}
// provenance: wine-port dlls/d3d8/device.c d3dcaps_from_wined3dcaps (lines 322-447) (LGPL-2.1-or-later)

/// D3DCAPS9's bytes cut to D3DCAPS8, with Wine's d3d8 adjustments: each caps field keeps only
/// the flags d3d8 defines, DEPTHBIAS becomes ZBIAS, antialiased lines become ANTIALIASEDGES, no
/// two-sided stencil, shader versions clamped to vs 1.1 and ps 1.4, 256 vertex shader constants
/// at most. Wine: dlls/d3d8/device.c d3dcaps_from_wined3dcaps.
pub fn caps_8(caps9: &[u8]) -> Vec<u8> {
    use caps::*;
    let mut c: Vec<u32> = caps9
        .get(..CAPS8_SIZE)
        .unwrap_or_default()
        .chunks_exact(4)
        .map(|b| u32::from_le_bytes(<[u8; 4]>::try_from(b).unwrap_or_default()))
        .collect();
    c.resize(CAPS8_SIZE >> 2, 0);
    let and = |c: &mut Vec<u32>, i: usize, mask: u32| {
        if let Some(w) = c.get_mut(i) {
            *w &= mask;
        }
    };
    let rd = |c: &[u32], i: usize| c.get(i).copied().unwrap_or(0);
    let wr = |c: &mut Vec<u32>, i: usize, v: u32| {
        if let Some(w) = c.get_mut(i) {
            *w = v;
        }
    };
    // CANCALIBRATEGAMMA, CANRENDERWINDOWED, CANMANAGERESOURCE, DYNAMICTEXTURES, FULLSCREENGAMMA,
    // NO2DDURING3DSCENE, RESERVED.
    and(
        &mut c,
        CAPS2,
        0x0010_0000 | 0x0008_0000 | 0x1000_0000 | 0x2000_0000 | 0x0002_0000 | 0x2 | 0x0200_0000,
    );
    // ALPHA_FULLSCREEN_FLIP_OR_DISCARD, RESERVED.
    and(&mut c, CAPS3, 0x20 | 0x8000_001f);
    // MASKZ, LINEPATTERNREP, CULLNONE, CULLCW, CULLCCW, COLORWRITEENABLE, CLIPPLANESCALEDPOINTS,
    // CLIPTLVERTS, TSSARGTEMP, BLENDOP, NULLREFERENCE.
    and(&mut c, PRIMITIVE_MISC_CAPS, 0x1ff6);
    // DITHER, PAT, ZTEST, FOGVERTEX, FOGTABLE, ANTIALIASEDGES, MIPMAPLODBIAS, ZBUFFERLESSHSR,
    // FOGRANGE, ANISOTROPY, WBUFFER, WFOG, ZFOG, COLORPERSPECTIVE, STRETCHBLTMULTISAMPLE, and
    // wined3d's DEPTHBIAS (0x0400_0000), which becomes D3DPRASTERCAPS_ZBIAS (0x4000).
    and(
        &mut c,
        RASTER_CAPS,
        0x1 | 0x8
            | 0x10
            | 0x80
            | 0x100
            | 0x1000
            | 0x2000
            | 0x8000
            | 0x1_0000
            | 0x2_0000
            | 0x4_0000
            | 0x10_0000
            | 0x20_0000
            | 0x40_0000
            | 0x80_0000
            | 0x0400_0000,
    );
    let r = rd(&c, RASTER_CAPS);
    if r & 0x0400_0000 != 0 {
        wr(&mut c, RASTER_CAPS, (r | 0x4000) & !0x0400_0000);
    }
    // ZERO through BOTHINVSRCALPHA.
    and(&mut c, SRC_BLEND_CAPS, 0x1fff);
    and(&mut c, DEST_BLEND_CAPS, 0x1fff);
    // PERSPECTIVE, POW2, ALPHA, SQUAREONLY, TEXREPEATNOTSCALEDBYSIZE, ALPHAPALETTE,
    // NONPOW2CONDITIONAL, PROJECTED, CUBEMAP, VOLUMEMAP, MIPMAP, MIPVOLUMEMAP, MIPCUBEMAP,
    // CUBEMAP_POW2, VOLUMEMAP_POW2.
    and(&mut c, TEXTURE_CAPS, 0x7_ede7);
    // MINF POINT/LINEAR/ANISOTROPIC, MIPF POINT/LINEAR, MAGF POINT/LINEAR/ANISOTROPIC/
    // AFLATCUBIC/GAUSSIANCUBIC.
    for i in [
        TEXTURE_FILTER_CAPS,
        CUBE_TEXTURE_FILTER_CAPS,
        VOLUME_TEXTURE_FILTER_CAPS,
    ] {
        and(&mut c, i, 0x1f03_0700);
    }
    // wined3d's antialiased lines (WINED3DLINECAPS_ANTIALIAS 0x20) are D3DPRASTERCAPS_ANTIALIASEDGES.
    if rd(&c, LINE_CAPS) & 0x20 != 0 {
        let r = rd(&c, RASTER_CAPS);
        wr(&mut c, RASTER_CAPS, r | 0x1000);
    }
    and(&mut c, LINE_CAPS, !0x20);
    and(&mut c, STENCIL_CAPS, !0x100); // no D3DSTENCILCAPS_TWOSIDED
    // TEXGEN, MATERIALSOURCE7, DIRECTIONALLIGHTS, POSITIONALLIGHTS, LOCALVIEWER, TWEENING,
    // NO_VSDT_UBYTE4.
    and(&mut c, VERTEX_PROCESSING_CAPS, 0xfb);
    let vs = if rd(&c, VERTEX_SHADER_VERSION) != 0 {
        0xfffe_0101
    } else {
        0xfffe_0000
    };
    wr(&mut c, VERTEX_SHADER_VERSION, vs);
    let ps = if rd(&c, PIXEL_SHADER_VERSION) != 0 {
        0xffff_0104
    } else {
        0xffff_0000
    };
    wr(&mut c, PIXEL_SHADER_VERSION, ps);
    let n = rd(&c, MAX_VERTEX_SHADER_CONST).min(256); // D3D8_MAX_VERTEX_SHADER_CONSTANTF
    wr(&mut c, MAX_VERTEX_SHADER_CONST, n);
    c.iter().flat_map(|w| w.to_le_bytes()).collect()
}

/// D3DSURFACE_DESC (d3d9: Format, Type, Usage, Pool, MultiSampleType, MultiSampleQuality,
/// Width, Height) as d3d8's (Format, Type, Usage, Pool, Size, MultiSampleType, Width, Height).
pub fn surface_desc_8(d: &[u32; 8], size: u32) -> [u32; 8] {
    [d[0], d[1], d[2], d[3], size, d[4], d[6], d[7]]
}

/// D3DVOLUME_DESC: d3d8 has Size after Pool.
pub fn volume_desc_8(d: &[u32; 7], size: u32) -> [u32; 8] {
    [d[0], d[1], d[2], d[3], size, d[4], d[5], d[6]]
}

/// D3DADAPTER_IDENTIFIER9 → D3DADAPTER_IDENTIFIER8: the same without DeviceName[32] (after
/// Description[512]).
pub fn adapter_identifier_8(id9: &[u8]) -> Vec<u8> {
    let mut v = id9.get(..1024).unwrap_or_default().to_vec();
    v.extend_from_slice(id9.get(1056..1100).unwrap_or_default());
    v.resize(1068, 0);
    v
}

/// sizeof(D3DADAPTER_IDENTIFIER9).
pub const ADAPTER_IDENTIFIER9_SIZE: usize = 1100;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::d3d9::shader::asm::*;

    const fn stream(n: u32) -> u32 {
        TOKEN_STREAM << 29 | n
    }
    const fn reg_tok(r: u32, ty: u32) -> u32 {
        TOKEN_STREAMDATA << 29 | ty << 16 | r
    }
    const fn skip(n: u32) -> u32 {
        TOKEN_STREAMDATA << 29 | 1 << 28 | n << 16
    }
    const fn konst(addr: u32, count: u32) -> u32 {
        TOKEN_CONSTMEM << 29 | count << 25 | addr
    }

    /// Wine's convert_to_wined3d_declaration stops reading at 127 elements ("More than 127
    /// elements?"): the declaration is the tokens up to that element, and it is accepted. A
    /// type-7 token that isn't D3DVSD_END itself is skipped: only D3DVSD_END() ends the loop.
    #[test]
    fn declaration_limits_as_wine() {
        let mut toks = vec![stream(0)];
        toks.extend(std::iter::repeat_n(reg_tok(0, 2), 130));
        toks.push(D3DVSD_END);
        let d = convert_declaration(&toks, false).unwrap();
        assert_eq!(d.elements.len(), 127);
        assert_eq!(d.tokens.len(), 128, "the stream token and 127 elements");
        let toks = [stream(0), 7 << 29 | 1, reg_tok(0, 2), D3DVSD_END];
        let d = convert_declaration(&toks, false).unwrap();
        assert_eq!(d.elements.len(), 1);
    }

    /// A declaration of position, normal, diffuse on stream 0 and two texture coordinates on
    /// stream 1 with a skipped DWORD: offsets and semantics as Wine's
    /// convert_to_wined3d_declaration computes them.
    #[test]
    fn declaration_elements() {
        let toks = [
            stream(0),
            reg_tok(0, 2), // v0 FLOAT3
            reg_tok(3, 2), // v3 FLOAT3 normal
            reg_tok(5, 4), // v5 D3DCOLOR
            stream(1),
            skip(1),
            reg_tok(7, 1), // v7 FLOAT2
            reg_tok(8, 1), // v8 FLOAT2
            D3DVSD_END,
            0xdead_beef, // past the end: not read
        ];
        let d = convert_declaration(&toks, true).unwrap();
        let e: Vec<_> = d
            .elements
            .iter()
            .map(|e| (e.stream, e.offset, e.ty, e.usage, e.index, e.reg))
            .collect();
        assert_eq!(
            e,
            vec![
                (0, 0, 2, usage::POSITION, 0, 0),
                (0, 12, 2, usage::NORMAL, 0, 3),
                (0, 24, 4, usage::COLOR, 0, 5),
                (1, 4, 1, usage::TEXCOORD, 0, 7),
                (1, 12, 1, usage::TEXCOORD, 1, 8),
            ]
        );
        assert_eq!(d.stream_map, 0b11);
        assert_eq!(d.tokens.len(), 9);
        let b = d.elements9();
        assert_eq!(b.len(), 6 * 8);
        assert_eq!(&b[8..16], &[0, 0, 12, 0, 2, 0, usage::NORMAL, 0]);
        assert_eq!(&b[40..], &ELEMENT_END);
    }

    /// Wine's semantic table for every register: specular is COLOR1, v15 POSITION1, v16
    /// NORMAL1; there is no v17.
    #[test]
    fn register_semantics() {
        assert_eq!(register_usage(6), Some((usage::COLOR, 1)));
        assert_eq!(register_usage(14), Some((usage::TEXCOORD, 7)));
        assert_eq!(register_usage(15), Some((usage::POSITION, 1)));
        assert_eq!(register_usage(16), Some((usage::NORMAL, 1)));
        assert_eq!(register_usage(17), None);
        assert_eq!(register_usage(31), None);
    }

    /// A non-FLOAT3 normal is refused for the fixed-function pipeline only; an unknown type, a
    /// register beyond v16 or a missing END are refused.
    #[test]
    fn declaration_refusals() {
        let ushort_normal = [stream(0), reg_tok(3, 4), D3DVSD_END];
        assert_eq!(
            convert_declaration(&ushort_normal, true),
            Err(D3DERR_INVALIDCALL)
        );
        assert!(convert_declaration(&ushort_normal, false).is_ok());
        assert!(convert_declaration(&[stream(0), reg_tok(0, 9), D3DVSD_END], false).is_err());
        assert!(convert_declaration(&[stream(0), reg_tok(20, 0), D3DVSD_END], false).is_err());
        assert!(convert_declaration(&[stream(0), reg_tok(0, 2)], false).is_err());
        assert!(convert_declaration(&[], false).is_err());
    }

    /// D3DVSD_CONST: count 4-float groups from the address, their data skipped as tokens.
    #[test]
    fn declaration_constants() {
        let one = 1.0f32.to_bits();
        let toks = [
            konst(4, 2),
            one,
            0,
            0,
            0,
            0,
            one,
            0,
            0,
            stream(0),
            reg_tok(0, 3),
            D3DVSD_END,
        ];
        let d = convert_declaration(&toks, false).unwrap();
        assert_eq!(d.constants, vec![(4, [one, 0, 0, 0]), (5, [0, one, 0, 0])]);
        assert_eq!(d.elements.len(), 1);
        assert_eq!(token_len(konst(0, 3)), 13);
        // A truncated constant block.
        assert!(convert_declaration(&[konst(0, 2), one, D3DVSD_END], false).is_err());
    }

    /// SetVertexShader's argument: FVFs up to 0xF0000000, handles above; handles round-trip.
    #[test]
    fn fvf_or_handle() {
        assert_eq!(vertex_shader_arg(0), VertexShaderArg::Fvf(0));
        assert_eq!(vertex_shader_arg(0x142), VertexShaderArg::Fvf(0x142));
        assert_eq!(
            vertex_shader_arg(0xF000_0000),
            VertexShaderArg::Fvf(0xF000_0000)
        );
        assert_eq!(vertex_shader_arg(0xF000_0001), VertexShaderArg::Handle(0));
        for i in [0, 1, 63, 1000] {
            assert_eq!(
                vertex_shader_arg(vertex_shader_handle(i)),
                VertexShaderArg::Handle(i)
            );
        }
    }

    /// d3d8 takes vs 1.0-1.1 and ps 1.0-1.4 only.
    #[test]
    fn shader_versions() {
        assert!(shader_version_ok(true, vs(1, 0)));
        assert!(shader_version_ok(true, vs(1, 1)));
        assert!(!shader_version_ok(true, vs(2, 0)));
        assert!(!shader_version_ok(true, ps(1, 1)));
        for m in 0..=4 {
            assert!(shader_version_ok(false, ps(1, m)));
        }
        assert!(!shader_version_ok(false, ps(2, 0)));
        assert!(!shader_version_ok(false, vs(1, 1)));
    }

    /// A vs_1_1 without dcls (as d3d8 compiles them) gets a dcl per declared input register,
    /// with its d3d8 semantic, and the declaration's constants as defs; the result parses as d3d9
    /// shader model 1 and keeps every instruction. Reading a register the declaration doesn't
    /// supply is refused (Wine: vertex_declaration_supplies_shader_inputs).
    #[test]
    fn dcls_injected() {
        let code = vec![
            vs(1, 1),
            ins(shader::op::DP4),
            dst(reg::RASTOUT, 0, 0x1),
            src(reg::INPUT, 0, "xyzw", 0),
            src(reg::CONST, 0, "xyzw", 0),
            ins(shader::op::MOV),
            dst(reg::ATTROUT, 0, 0xf),
            src(reg::INPUT, 5, "xyzw", 0),
            ins(shader::op::MOV),
            dst(reg::TEXCRDOUT, 0, 0xf),
            src(reg::INPUT, 9, "xyzw", 0), // read, not declared
            0x0000_ffff,
        ];
        let mut code = code;
        let toks = [
            konst(1, 1),
            1,
            2,
            3,
            4,
            stream(0),
            reg_tok(0, 2),
            reg_tok(5, 4),
            reg_tok(7, 1), // declared, not read
            D3DVSD_END,
        ];
        let d = convert_declaration(&toks, false).unwrap();
        assert_eq!(vs_with_dcls(&code, &d), Err(D3DERR_INVALIDCALL));
        let v9 = code.len() - 2;
        code[v9] = src(reg::INPUT, 6, "xyzw", 0);
        assert_eq!(vs_with_dcls(&code, &d), Err(D3DERR_INVALIDCALL));
        code[v9] = src(reg::INPUT, 7, "xyzw", 0);
        let out = vs_with_dcls(&code, &d).unwrap();
        let sh = shader::parse(&out).unwrap();
        let dcls: Vec<_> = sh
            .ins
            .iter()
            .filter(|i| i.op == shader::op::DCL)
            .map(|i| {
                let dc = i.decl.unwrap();
                (i.dst.unwrap().reg.num, dc.usage, dc.index)
            })
            .collect();
        assert_eq!(
            dcls,
            vec![
                (0, usage::POSITION, 0),
                (5, usage::COLOR, 0),
                (7, usage::TEXCOORD, 0),
            ]
        );
        let def = sh.ins.iter().find(|i| i.op == shader::op::DEF).unwrap();
        assert_eq!(
            def.dst.unwrap().reg,
            shader::Reg {
                ty: reg::CONST,
                num: 1,
                rel: None
            }
        );
        assert_eq!(def.values, [1, 2, 3, 4]);
        let ops: Vec<_> = sh
            .ins
            .iter()
            .filter(|i| i.op != shader::op::DCL && i.op != shader::op::DEF)
            .map(|i| i.op)
            .collect();
        assert_eq!(ops, vec![shader::op::DP4, shader::op::MOV, shader::op::MOV]);
    }

    /// The injected byte code translates through both backends' translators (GLSL ES and WGSL):
    /// every input register the code reads has its attribute and the declaration's CONST values
    /// are def'd constants.
    #[test]
    fn injected_code_translates() {
        let one = 1.0f32.to_bits();
        let code = vec![
            vs(1, 1),
            ins(shader::op::DP4),
            dst(reg::RASTOUT, 0, 0xf),
            src(reg::INPUT, 0, "xyzw", 0),
            src(reg::CONST, 4, "xyzw", 0),
            ins(shader::op::MOV),
            dst(reg::ATTROUT, 0, 0xf),
            src(reg::INPUT, 5, "xyzw", 0),
            ins(shader::op::MOV),
            dst(reg::TEXCRDOUT, 0, 0xf),
            src(reg::INPUT, 9, "xyzw", 0),
            0x0000_ffff,
        ];
        let decl = [
            konst(4, 1),
            one,
            one,
            one,
            one,
            stream(0),
            reg_tok(0, 2),
            reg_tok(5, 4),
            reg_tok(9, 1),
            D3DVSD_END,
        ];
        let d = convert_declaration(&decl, false).unwrap();
        let sh = shader::parse(&vs_with_dcls(&code, &d).unwrap()).unwrap();
        let g = crate::d3d9::glsl::vertex(&sh, Default::default()).unwrap();
        let regs: Vec<u8> = g.inputs.iter().map(|i| i.0).collect();
        assert_eq!(regs, vec![0, 5, 9]);
        for n in [0, 5, 9] {
            assert!(
                g.glsl.contains(&format!("in vec4 vs_in{n};")),
                "v{n}:\n{}",
                g.glsl
            );
        }
        let w = crate::d3d9::wgsl::vertex(&sh, Default::default()).unwrap();
        assert_eq!(
            w.inputs.iter().map(|i| i.0).collect::<Vec<_>>(),
            vec![0, 5, 9]
        );
        assert!(!w.wgsl.is_empty());
    }

    /// A shader that already has a dcl for a register keeps it, without a second one; vs 2.0 and
    /// garbage are refused.
    #[test]
    fn dcls_not_doubled_and_refusals() {
        let code = vec![
            vs(1, 1),
            ins(shader::op::DCL),
            dcl(usage::POSITION as u32, 0),
            dst(reg::INPUT, 0, 0xf),
            ins(shader::op::MOV),
            dst(reg::RASTOUT, 0, 0xf),
            src(reg::INPUT, 0, "xyzw", 0),
            0x0000_ffff,
        ];
        let d = convert_declaration(&[stream(0), reg_tok(0, 2), D3DVSD_END], false).unwrap();
        let out = vs_with_dcls(&code, &d).unwrap();
        assert_eq!(out, code);
        let mut v2 = code.clone();
        v2[0] = vs(2, 0);
        assert_eq!(vs_with_dcls(&v2, &d), Err(D3DERR_INVALIDCALL));
        assert_eq!(vs_with_dcls(&[], &d), Err(D3DERR_INVALIDCALL));
        assert_eq!(
            vs_with_dcls(&[vs(1, 1), 0x1234], &d),
            Err(D3DERR_INVALIDCALL)
        );
    }

    /// Byte code is read to its end token, comments skipped whole.
    #[test]
    fn shader_token_reading() {
        let words = [vs(1, 1), 0x0002_fffe, 0x0000_ffff, 7, 0, 0x0000_ffff, 99];
        let read = |i: u32| words.get(i as usize).copied().unwrap_or(0);
        assert_eq!(shader_tokens(read, 64).unwrap().len(), 6);
        let no_end = |_| 0u32;
        assert_eq!(shader_tokens(no_end, 64), None);
    }

    /// ZBIAS is DEPTHBIAS, EDGEANTIALIAS ANTIALIASEDLINEENABLE; the others keep their numbers.
    #[test]
    fn render_state_map() {
        assert_eq!(render_state(47), RenderState::Moved(195));
        assert_eq!(render_state(40), RenderState::Moved(176));
        assert_eq!(render_state(7), RenderState::Same(7));
        assert_eq!(render_state(172), RenderState::Same(172));
        assert_eq!(
            d3d8_only_state(164),
            Some(("D3DRS_PATCHSEGMENTS", 0x3f80_0000))
        );
        assert_eq!(d3d8_only_state(7), None);
    }

    /// Wine's tss_lookup: 13-21 and 25 are sampler states, 0, 12 and >28 invalid.
    #[test]
    fn stage_state_map() {
        assert_eq!(stage_state(1), StageState::Texture(1));
        assert_eq!(stage_state(11), StageState::Texture(11));
        assert_eq!(stage_state(12), StageState::Invalid);
        assert_eq!(stage_state(0), StageState::Invalid);
        assert_eq!(stage_state(13), StageState::Sampler(1));
        assert_eq!(stage_state(16), StageState::Sampler(5));
        assert_eq!(stage_state(18), StageState::Sampler(7));
        assert_eq!(stage_state(21), StageState::Sampler(10));
        assert_eq!(stage_state(25), StageState::Sampler(3));
        assert_eq!(stage_state(24), StageState::Texture(24));
        assert_eq!(stage_state(28), StageState::Texture(28));
        assert_eq!(stage_state(29), StageState::Invalid);
        assert_eq!(stage_state(32), StageState::Invalid);
    }

    /// Present parameters through d3d9's layout and back; Wine's validity rules.
    #[test]
    fn present_params() {
        let with_count0 = |p: &[u32; 13]| {
            let mut p = *p;
            p[3] = 0;
            p
        };
        let p8 = [640, 480, 22, 1, 0, 1, 0x1234, 1, 1, 75, 0, 60, 0x8000_0000];
        let p9 = present_params_9(&p8);
        assert_eq!(p9[5], 0);
        assert_eq!(p9[6], 1);
        assert_eq!(p9[13], 0x8000_0000);
        // Written back: what was passed, with at least one back buffer; Reset leaves the flags.
        let mut passed = with_count0(&p8);
        passed[10] = 0x1_0234; // Flags
        let back = present_params_written_back(&passed, false);
        assert_eq!(back[3], 1);
        assert_eq!(back[10], 0x234);
        assert_eq!(back[0..3], p8[0..3]);
        assert_eq!(back[4..10], p8[4..10]);
        let back = present_params_written_back(&passed, true);
        assert_eq!((back[3], back[10]), (1, 0x1_0234));
        assert!(present_params_valid(&p8));
        let with = |i: usize, v: u32| {
            let mut p = p8;
            p[i] = v;
            p
        };
        assert!(!present_params_valid(&with(5, 0)));
        assert!(!present_params_valid(&with(5, 5)));
        assert!(!present_params_valid(&with(3, 4)));
        assert!(present_params_valid(&with(3, 3)));
        let copy = with(5, 3);
        assert!(present_params_valid(&copy));
        let mut copy2 = copy;
        copy2[3] = 2;
        assert!(!present_params_valid(&copy2));
        assert!(!present_params_valid(&with(12, 3)));
    }

    // provenance: wine-data dlls/d3d8/device.c d3dcaps_from_wined3dcaps masks (lines 377-446) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
    /// Caps: cut to D3DCAPS8 (53 words, include/d3d8caps.h) with Wine's d3dcaps_from_wined3dcaps
    /// masks, shader versions clamped to 1.1/1.4, ZBIAS for DEPTHBIAS, no two-sided stencil, 256
    /// vertex shader constants at most; the fields between are copied.
    #[test]
    fn caps_conversion() {
        use super::caps::*;
        let mut w9 = vec![0u32; 76];
        w9[5] = 0x8000_000f; // PresentationIntervals: copied
        w9[CAPS2] = 0xffff_ffff;
        w9[CAPS3] = 0x320;
        w9[PRIMITIVE_MISC_CAPS] = 0x000f_cef2;
        w9[RASTER_CAPS] = 0x0f73_2191; // d3d9's device_caps
        w9[SRC_BLEND_CAPS] = 0x3fff;
        w9[DEST_BLEND_CAPS] = 0x3fff;
        w9[TEXTURE_CAPS] = 0xffff_ffff;
        w9[TEXTURE_FILTER_CAPS] = 0xffff_ffff;
        w9[LINE_CAPS] = 0x3f;
        w9[STENCIL_CAPS] = 0x1ff;
        w9[MAX_STREAM_STRIDE] = 255;
        w9[VERTEX_PROCESSING_CAPS] = 0x17b;
        w9[VERTEX_SHADER_VERSION] = 0xfffe_0300;
        w9[MAX_VERTEX_SHADER_CONST] = 1024;
        w9[PIXEL_SHADER_VERSION] = 0xffff_0300;
        w9[MAX_PIXEL_SHADER_VALUE] = 65504f32.to_bits();
        w9[53] = 0x51; // DevCaps2: past D3DCAPS8
        let c9: Vec<u8> = w9.iter().flat_map(|w| w.to_le_bytes()).collect();
        let c8 = caps_8(&c9);
        let get = |i: usize| u32::from_le_bytes(c8[4 * i..4 * i + 4].try_into().unwrap());
        assert_eq!(c8.len(), CAPS8_SIZE);
        assert_eq!(CAPS8_SIZE, 4 * 53);
        assert_eq!(get(5), 0x8000_000f);
        assert_eq!(get(CAPS2), 0x321a_0002);
        assert_eq!(get(CAPS3), 0x20);
        assert_eq!(get(PRIMITIVE_MISC_CAPS), 0xef2);
        // DEPTHBIAS (0x0400_0000) is ZBIAS (0x4000); SCISSORTEST, SLOPESCALEDEPTHBIAS and
        // MULTISAMPLE_TOGGLE go; LineCaps' ANTIALIAS is ANTIALIASEDGES (0x1000).
        assert_eq!(get(RASTER_CAPS), 0x0073_7191);
        assert_eq!(get(LINE_CAPS), 0x1f);
        assert_eq!(get(SRC_BLEND_CAPS), 0x1fff);
        assert_eq!(get(DEST_BLEND_CAPS), 0x1fff);
        assert_eq!(get(TEXTURE_CAPS), 0x7_ede7);
        assert_eq!(get(TEXTURE_FILTER_CAPS), 0x1f03_0700);
        assert_eq!(get(STENCIL_CAPS), 0xff);
        assert_eq!(get(MAX_STREAM_STRIDE), 255);
        assert_eq!(get(VERTEX_PROCESSING_CAPS), 0x7b);
        assert_eq!(get(VERTEX_SHADER_VERSION), 0xfffe_0101);
        assert_eq!(get(MAX_VERTEX_SHADER_CONST), 256);
        assert_eq!(get(PIXEL_SHADER_VERSION), 0xffff_0104);
        assert_eq!(get(MAX_PIXEL_SHADER_VALUE), 65504f32.to_bits());
        // No shaders stays none.
        let c8 = caps_8(&vec![0u8; 304]);
        let get = |i: usize| u32::from_le_bytes(c8[4 * i..4 * i + 4].try_into().unwrap());
        assert_eq!(get(VERTEX_SHADER_VERSION), 0xfffe_0000);
        assert_eq!(get(PIXEL_SHADER_VERSION), 0xffff_0000);
        // A short input is padded, not a panic.
        assert_eq!(caps_8(&[]).len(), CAPS8_SIZE);
    }

    #[test]
    fn descs_and_identifier() {
        assert_eq!(
            surface_desc_8(&[21, 1, 1, 0, 2, 7, 64, 32], 8192),
            [21, 1, 1, 0, 8192, 2, 64, 32]
        );
        assert_eq!(
            volume_desc_8(&[21, 2, 0, 1, 8, 4, 2], 256),
            [21, 2, 0, 1, 256, 8, 4, 2]
        );
        let mut id9 = vec![0u8; ADAPTER_IDENTIFIER9_SIZE];
        id9[0] = b'D';
        id9[512] = b'N';
        id9[1024] = b'X'; // DeviceName: dropped
        id9[1056] = 7; // DriverVersion's first byte
        id9[1096] = 1; // WHQLLevel
        let id8 = adapter_identifier_8(&id9);
        assert_eq!(id8.len(), 1068);
        assert_eq!((id8[0], id8[512], id8[1024], id8[1064]), (b'D', b'N', 7, 1));
    }
}
