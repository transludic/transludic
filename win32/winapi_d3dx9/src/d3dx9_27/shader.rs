// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance: wine-port dlls/d3dx9_36/shader.c (LGPL-2.1-or-later)
// A port of Wine's shader helpers (its ID3DXConstantTable is in ctab.rs). See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/d3dx9_36/shader.c:
//   Copyright 2008 Luis Busquets
//   Copyright 2009 Matteo Bruni
//   Copyright 2011 Travis Athougies
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.

//! D3DX's shader bytecode helpers: Wine's dlls/d3dx9_36/shader.c (wine-12.0-rc1), ported.
//! Its ID3DXConstantTable is ctab.rs, kept apart so each port can be replaced as a unit.
//!
//! The bytecode walks (comments, END, dcl tokens) read guest memory through guest::bytes and
//! stop where it ends, where Wine would read on. D3DXAssembleShader is refused: Wine forwards
//! it to d3dcompiler's D3DAssemble, vkd3d's preprocessor then Wine's own assembler
//! (dlls/d3dcompiler_43 asmshader.l/.y, asmparser.c, bytecodewriter.c: some 6500 lines), and
//! winapi has no assembler (issue 343).

use super::*;
use crate::faked::faked;
use crate::guest;

pub(super) const S_FALSE: u32 = 1;
pub(super) const E_NOINTERFACE: u32 = 0x8000_4002;
pub(super) const D3DSIO_COMMENT: u32 = 0xfffe;
pub(super) const D3DSIO_END: u32 = 0xffff;
pub(super) const D3DSIO_DCL: u32 = 0x1f;
pub(super) const D3DSIO_DEF: u32 = 0x51;
pub(super) const D3DSIO_DEFI: u32 = 0x30;
pub(super) const D3DSIO_DEFB: u32 = 0x2f;
pub(super) const D3DXCONSTTABLE_LARGEADDRESSAWARE: u32 = 0x20000;
pub(super) const CTAB: u32 = u32::from_le_bytes(*b"CTAB");

// D3DXREGISTER_SET, D3DXPARAMETER_CLASS, D3DXPARAMETER_TYPE.
pub(super) const RS_BOOL: u32 = 0;
pub(super) const RS_INT4: u32 = 1;
pub(super) const RS_FLOAT4: u32 = 2;
pub(super) const RS_SAMPLER: u32 = 3;
pub(super) const PC_SCALAR: u32 = 0;
pub(super) const PC_VECTOR: u32 = 1;
pub(super) const PC_MATRIX_ROWS: u32 = 2;
pub(super) const PC_MATRIX_COLUMNS: u32 = 3;
pub(super) const PC_STRUCT: u32 = 5;
pub(super) const PT_BOOL: u32 = 1;
pub(super) const PT_INT: u32 = 2;
pub(super) const PT_FLOAT: u32 = 3;

/// A little-endian dword from (the first 4 of) `b`.
pub(super) fn le32(b: &[u8]) -> u32 {
    b.get(..4)
        .and_then(|w| <[u8; 4]>::try_from(w).ok())
        .map_or(0, u32::from_le_bytes)
}

/// A dword of guest memory, if it is guest memory.
pub(super) fn word(ctx: &Context, addr: u32) -> Option<u32> {
    guest::bytes(&ctx.memory, addr, 4).map(le32)
}

pub(super) fn put(ctx: &mut Context, addr: u32, v: u32) -> bool {
    guest::write_bytes(&mut ctx.memory, addr, &v.to_le_bytes())
}

/// A NUL-terminated guest string (at most 64 KiB; None if it runs off guest memory).
pub(super) fn cstr(ctx: &Context, addr: u32) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for i in 0..0x1_0000u32 {
        let b = *guest::bytes(&ctx.memory, addr.wrapping_add(i), 1)?.first()?;
        if b == 0 {
            return Some(out);
        }
        out.push(b);
    }
    None
}

/// The guest address of a dword past `addr`.
pub(super) fn at(addr: u32, words: u32) -> u32 {
    addr.wrapping_add(words.wrapping_mul(4))
}

/// D3DXGetShaderVersion: the version token, 0 for NULL.
// Wine: dlls/d3dx9_36/shader.c D3DXGetShaderVersion
#[win32_derive::dllexport]
pub fn D3DXGetShaderVersion(ctx: &mut Context, byte_code: u32) -> u32 {
    note("D3DXGetShaderVersion");
    if byte_code == 0 {
        return 0;
    }
    word(ctx, byte_code).unwrap_or(0)
}

/// D3DXGetShaderSize: bytes up to and including the END token, comments skipped.
// Wine: dlls/d3dx9_36/shader.c D3DXGetShaderSize
#[win32_derive::dllexport]
pub fn D3DXGetShaderSize(ctx: &mut Context, byte_code: u32) -> u32 {
    note("D3DXGetShaderSize");
    if byte_code == 0 {
        return 0;
    }
    let mut i: u32 = 0;
    loop {
        i = i.wrapping_add(1);
        let Some(t) = word(ctx, at(byte_code, i)) else {
            return 0;
        };
        if t == D3DSIO_END {
            break;
        }
        if t & 0xffff == D3DSIO_COMMENT {
            i = i.wrapping_add((t & 0x7fff_0000) >> 16);
        }
    }
    i.wrapping_add(1).wrapping_mul(4)
}

/// Wine's D3DXFindShaderComment: Ok(Some((data, size))) for D3D_OK, Ok(None) for S_FALSE.
pub(super) fn find_comment(
    ctx: &Context,
    byte_code: u32,
    fourcc: u32,
) -> Result<Option<(u32, u32)>, u32> {
    if byte_code == 0 {
        return Err(D3DERR_INVALIDCALL);
    }
    let version = word(ctx, byte_code).ok_or(D3DXERR_INVALIDDATA)? >> 16;
    if !matches!(version, 0x4658 | 0x5458 | 0x7ffe | 0x7fff | 0xfffe | 0xffff) {
        return Err(D3DXERR_INVALIDDATA);
    }
    let mut p = byte_code;
    loop {
        p = at(p, 1);
        // Past guest memory: Wine would read on; here the comment isn't there.
        let Some(t) = word(ctx, p) else {
            return Ok(None);
        };
        if t == D3DSIO_END {
            return Ok(None);
        }
        if t & 0xffff == D3DSIO_COMMENT {
            let size = (t & 0x7fff_0000) >> 16;
            if word(ctx, at(p, 1)) == Some(fourcc) {
                return Ok(Some((at(p, 2), size.wrapping_sub(1).wrapping_mul(4))));
            }
            p = at(p, size);
        }
    }
}

/// HRESULT (const DWORD *byte_code; DWORD fourcc; const void **data; UINT *size)
// Wine: dlls/d3dx9_36/shader.c D3DXFindShaderComment
#[win32_derive::dllexport]
pub fn D3DXFindShaderComment(
    ctx: &mut Context,
    byte_code: u32,
    fourcc: u32,
    data: u32,
    size: u32,
) -> u32 {
    note("D3DXFindShaderComment");
    if data != 0 {
        put(ctx, data, 0);
    }
    if size != 0 {
        put(ctx, size, 0);
    }
    match find_comment(ctx, byte_code, fourcc) {
        Ok(Some((d, s))) => {
            if size != 0 {
                put(ctx, size, s);
            }
            if data != 0 {
                put(ctx, data, d);
            }
            S_OK
        }
        Ok(None) => S_FALSE,
        Err(hr) => hr,
    }
}

/// The profile names, allocated once in guest memory (Wine returns static strings).
static PROFILES: Mutex<Vec<(&'static str, u32)>> = Mutex::new(Vec::new());

fn profile_string(ctx: &mut Context, name: &'static str) -> u32 {
    let mut p = PROFILES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, addr)) = p.iter().find(|(n, _)| *n == name) {
        return *addr;
    }
    let addr = kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, (name.len() as u32).wrapping_add(1));
    let mut s = name.as_bytes().to_vec();
    s.push(0);
    if addr == 0 || !guest::write_bytes(&mut ctx.memory, addr, &s) {
        return 0;
    }
    p.push((name, addr));
    addr
}

/// Wine's D3DXGetPixelShaderProfile choice from D3DCAPS9's PixelShaderVersion and PS20Caps
/// (Caps, NumTemps).
// Wine: dlls/d3dx9_36/shader.c D3DXGetPixelShaderProfile
pub(super) fn pixel_profile(version: u32, ps20_caps: u32, ps20_temps: u32) -> Option<&'static str> {
    const ARBITRARYSWIZZLE: u32 = 1;
    const GRADIENTINSTRUCTIONS: u32 = 2;
    const PREDICATION: u32 = 4;
    const NODEPENDENTREADLIMIT: u32 = 8;
    const NOTEXINSTRUCTIONLIMIT: u32 = 16;
    let a = ARBITRARYSWIZZLE
        | GRADIENTINSTRUCTIONS
        | PREDICATION
        | NODEPENDENTREADLIMIT
        | NOTEXINSTRUCTIONLIMIT;
    Some(match version {
        0xffff_0101 => "ps_1_1",
        0xffff_0102 => "ps_1_2",
        0xffff_0103 => "ps_1_3",
        0xffff_0104 => "ps_1_4",
        0xffff_0200 if ps20_temps >= 22 && ps20_caps & a == a => "ps_2_a",
        0xffff_0200 if ps20_temps >= 32 && ps20_caps & NOTEXINSTRUCTIONLIMIT != 0 => "ps_2_b",
        0xffff_0200 => "ps_2_0",
        0xffff_0300 => "ps_3_0",
        _ => return None,
    })
}

/// Wine's D3DXGetVertexShaderProfile choice from VertexShaderVersion and VS20Caps (Caps,
/// DynamicFlowControlDepth, NumTemps). Wine tests VS20Caps.Caps against
/// D3DPS20CAPS_PREDICATION (4), not D3DVS20CAPS_PREDICATION (1); kept.
// Wine: dlls/d3dx9_36/shader.c D3DXGetVertexShaderProfile
pub(super) fn vertex_profile(
    version: u32,
    vs20_caps: u32,
    depth: u32,
    temps: u32,
) -> Option<&'static str> {
    Some(match version {
        0xfffe_0101 => "vs_1_1",
        0xfffe_0200 if temps >= 13 && depth == 24 && vs20_caps & 4 != 0 => "vs_2_a",
        0xfffe_0200 => "vs_2_0",
        0xfffe_0300 => "vs_3_0",
        _ => return None,
    })
}

fn device_caps(ctx: &mut Context, device: u32) -> [u32; 76] {
    let s = surface::Scratch::sized(ctx, 304);
    let hr = d3d9::IDirect3DDevice9::GetDeviceCaps(ctx, device, s.addr());
    let c: [u32; 76] = if hr == S_OK {
        guest::bytes(&ctx.memory, s.addr(), 304)
            .map(|b| {
                std::array::from_fn(|i| {
                    let o = i.wrapping_mul(4);
                    b.get(o..o.wrapping_add(4)).map_or(0, |w| le32(w))
                })
            })
            .unwrap_or([0; 76])
    } else {
        [0; 76]
    };
    s.done(ctx);
    c
}

/// const char * (IDirect3DDevice9 *device)
// Wine: dlls/d3dx9_36/shader.c D3DXGetPixelShaderProfile
#[win32_derive::dllexport]
pub fn D3DXGetPixelShaderProfile(ctx: &mut Context, device: u32) -> u32 {
    note("D3DXGetPixelShaderProfile");
    if device == 0 {
        return 0;
    }
    let c = device_caps(ctx, device);
    match pixel_profile(c[51], c[66], c[68]) {
        Some(p) => profile_string(ctx, p),
        None => 0,
    }
}

/// const char * (IDirect3DDevice9 *device)
// Wine: dlls/d3dx9_36/shader.c D3DXGetVertexShaderProfile
#[win32_derive::dllexport]
pub fn D3DXGetVertexShaderProfile(ctx: &mut Context, device: u32) -> u32 {
    note("D3DXGetVertexShaderProfile");
    if device == 0 {
        return 0;
    }
    let c = device_caps(ctx, device);
    match vertex_profile(c[49], c[62], c[63], c[64]) {
        Some(p) => profile_string(ctx, p),
        None => 0,
    }
}

/// Wine's get_instr_length: the instruction's parameter tokens (a comment's size).
fn instr_length(ctx: &Context, p: u32, major: u32) -> u32 {
    let Some(t) = word(ctx, p) else {
        return 0;
    };
    let opcode = t & 0xffff;
    if opcode == D3DSIO_COMMENT {
        return (t & 0x7fff_0000) >> 16;
    }
    if major > 1 {
        return (t & 0x0f00_0000) >> 24;
    }
    match opcode {
        D3DSIO_END => 0,
        D3DSIO_DEF | D3DSIO_DEFI => 5,
        D3DSIO_DEFB => 2,
        _ => {
            let mut len = 0u32;
            let mut q = at(p, 1);
            while word(ctx, q).is_some_and(|w| w & 0x8000_0000 != 0) {
                q = at(q, 1);
                len = len.wrapping_add(1);
            }
            len
        }
    }
}

/// Wine's get_shader_semantics: the (usage, usage index) pairs, or an HRESULT.
// Wine: dlls/d3dx9_36/shader.c get_shader_semantics
pub(super) fn shader_semantics(
    ctx: &Context,
    byte_code: u32,
    output: bool,
) -> Result<Vec<(u32, u32)>, u32> {
    const DECL_POSITION: u32 = 0;
    const DECL_PSIZE: u32 = 4;
    const DECL_TEXCOORD: u32 = 5;
    const DECL_FOG: u32 = 11;
    const DECL_DEPTH: u32 = 12;
    const DECL_COLOR: u32 = 10;
    const REGTYPE_USAGE: [u32; 10] = [
        DECL_COLOR,
        DECL_COLOR,
        0,
        DECL_TEXCOORD,
        0,
        DECL_COLOR,
        DECL_TEXCOORD,
        0,
        0,
        DECL_DEPTH,
    ];
    const RAST_USAGE: [u32; 3] = [DECL_POSITION, DECL_FOG, DECL_PSIZE];
    // D3DSPR_*.
    const TEMP: u32 = 0;
    const INPUT: u32 = 1;
    const TEXTURE: u32 = 3;
    const RASTOUT: u32 = 4;
    const ATTROUT: u32 = 5;
    const OUTPUT: u32 = 6;
    const DEPTHOUT: u32 = 9;
    let regtype = |r: u32| ((r & 0x7000_0000) >> 28) | ((r & 0x1800) >> 8);

    if byte_code == 0 {
        return Err(D3DERR_INVALIDCALL);
    }
    let version = word(ctx, byte_code).ok_or(D3DXERR_INVALIDDATA)?;
    if version & 0xffff_0000 != 0xfffe_0000 && version & 0xffff_0000 != 0xffff_0000 {
        return Err(D3DXERR_INVALIDDATA);
    }
    let major = version >> 8 & 0xff;
    let is_ps = version >> 16 == 0xffff;
    let has_dcl = (!is_ps && (!output || major == 3)) || (is_ps && !output && major >= 2);
    let mut out = Vec::new();
    let (mut colors, mut rastout, mut texcoords, mut depth) = (0u32, 0u32, 0u32, false);
    let mut p = at(byte_code, 1);
    loop {
        let Some(t) = word(ctx, p) else {
            break;
        };
        if t == D3DSIO_END {
            break;
        }
        if has_dcl && t & 0xffff == D3DSIO_DCL {
            let usage_token = word(ctx, at(p, 1)).unwrap_or(0);
            let reg = word(ctx, at(p, 2)).unwrap_or(0);
            let reg_type = regtype(reg);
            if is_ps && !output && major == 2 {
                // dcl with no explicit usage: from the register.
                let usage = REGTYPE_USAGE
                    .get(reg_type as usize)
                    .copied()
                    .unwrap_or(DECL_COLOR);
                out.push((usage, reg & 0x7ff));
            } else if (!output && reg_type == INPUT) || (output && reg_type == OUTPUT) {
                // D3DSP_DCL_USAGE_MASK 0xf, D3DSP_DCL_USAGEINDEX_MASK 0xf0000 (include/d3d9types.h).
                out.push((usage_token & 0xf, (usage_token & 0xf_0000) >> 16));
            }
            p = at(p, 3);
        } else if !has_dcl {
            let len = instr_length(ctx, p, major).wrapping_add(1);
            match t & 0xffff {
                D3DSIO_COMMENT | D3DSIO_DEF | D3DSIO_DEFB | D3DSIO_DEFI => p = at(p, len),
                _ => {
                    p = at(p, 1);
                    while let Some(r) = word(ctx, p).filter(|r| r & 0x8000_0000 != 0) {
                        let reg_type = regtype(r);
                        let index = r & 0x7ff;
                        if (reg_type == TEMP && is_ps && major == 1)
                            || (reg_type == INPUT && is_ps)
                            || (reg_type == TEXTURE && is_ps && !output)
                            || reg_type == RASTOUT
                            || reg_type == ATTROUT
                            || reg_type == OUTPUT
                            || reg_type == DEPTHOUT
                        {
                            // Wine's BYTE/WORD masks: an index past them sets nothing.
                            let bit = 1u32.checked_shl(index).unwrap_or(0);
                            if reg_type == RASTOUT {
                                rastout |= bit & 0xff;
                            } else if reg_type == DEPTHOUT {
                                depth = true;
                            } else if reg_type == TEXTURE || reg_type == OUTPUT {
                                texcoords |= bit & 0xffff;
                            } else {
                                colors |= bit & 0xff;
                            }
                        }
                        p = at(p, 1);
                    }
                }
            }
        } else {
            p = at(p, instr_length(ctx, p, major).wrapping_add(1));
        }
    }
    if !has_dcl {
        for j in 0..16u32 {
            if texcoords >> j & 1 != 0 {
                out.push((DECL_TEXCOORD, j));
            }
        }
        for j in 0..8u32 {
            if colors >> j & 1 != 0 {
                out.push((DECL_COLOR, j));
            }
        }
        for j in 0..8u32 {
            if rastout >> j & 1 != 0 {
                out.push((RAST_USAGE.get(j as usize).copied().unwrap_or(0), 0));
            }
        }
        if depth {
            out.push((DECL_DEPTH, 0));
        }
    }
    Ok(out)
}

fn semantics_export(
    ctx: &mut Context,
    byte_code: u32,
    semantics: u32,
    count: u32,
    output: bool,
) -> u32 {
    match shader_semantics(ctx, byte_code, output) {
        Ok(list) => {
            if semantics != 0 {
                for (i, (usage, index)) in list.iter().enumerate() {
                    let a = semantics.wrapping_add((i as u32).wrapping_mul(8));
                    put(ctx, a, *usage);
                    put(ctx, a.wrapping_add(4), *index);
                }
            }
            if count != 0 {
                put(ctx, count, list.len() as u32);
            }
            S_OK
        }
        Err(hr) => hr,
    }
}

/// HRESULT (const DWORD *byte_code; D3DXSEMANTIC *semantics; UINT *count)
// Wine: dlls/d3dx9_36/shader.c D3DXGetShaderInputSemantics
#[win32_derive::dllexport]
pub fn D3DXGetShaderInputSemantics(
    ctx: &mut Context,
    byte_code: u32,
    semantics: u32,
    count: u32,
) -> u32 {
    note("D3DXGetShaderInputSemantics");
    semantics_export(ctx, byte_code, semantics, count, false)
}

/// HRESULT (const DWORD *byte_code; D3DXSEMANTIC *semantics; UINT *count)
// Wine: dlls/d3dx9_36/shader.c D3DXGetShaderOutputSemantics
#[win32_derive::dllexport]
pub fn D3DXGetShaderOutputSemantics(
    ctx: &mut Context,
    byte_code: u32,
    semantics: u32,
    count: u32,
) -> u32 {
    note("D3DXGetShaderOutputSemantics");
    semantics_export(ctx, byte_code, semantics, count, true)
}

fn refuse_assembler(ctx: &mut Context, shader: u32, error_messages: u32) -> u32 {
    faked!(
        "d3dx9",
        "D3DXAssembleShader: no shader assembler (Wine: d3dcompiler_43 D3DAssemble): D3DXERR_INVALIDDATA, Wine's answer to source it can't assemble"
    );
    for p in [shader, error_messages] {
        if p != 0 {
            put(ctx, p, 0);
        }
    }
    D3DXERR_INVALIDDATA
}

/// HRESULT (const char *data; UINT data_len; const D3DXMACRO *defines; ID3DXInclude *include;
/// DWORD flags; ID3DXBuffer **shader; ID3DXBuffer **error_messages)
///
/// Wine forwards to d3dcompiler's D3DAssemble, whose assemble_shader answers
/// D3DXERR_INVALIDDATA (with its parser's messages, if any, in error_messages) for source it
/// can't assemble; winapi has no assembler, so every source fails that way, with no shader and
/// no messages.
// Wine: dlls/d3dx9_36/shader.c D3DXAssembleShader
#[win32_derive::dllexport]
#[allow(clippy::too_many_arguments)]
pub fn D3DXAssembleShader(
    ctx: &mut Context,
    _data: u32,
    _data_len: u32,
    _defines: u32,
    _include: u32,
    _flags: u32,
    shader: u32,
    error_messages: u32,
) -> u32 {
    note("D3DXAssembleShader");
    refuse_assembler(ctx, shader, error_messages)
}

/// HRESULT (const char *filename; const D3DXMACRO *defines; ID3DXInclude *include; DWORD flags;
/// ID3DXBuffer **shader; ID3DXBuffer **error_messages)
///
/// Wine: NULL or an unreadable file is D3DXERR_INVALIDDATA; a readable one is assembled, which
/// here fails as D3DXAssembleShader does, with the same answer.
// Wine: dlls/d3dx9_36/shader.c D3DXAssembleShaderFromFileA
#[win32_derive::dllexport]
pub fn D3DXAssembleShaderFromFileA(
    ctx: &mut Context,
    filename: u32,
    _defines: u32,
    _include: u32,
    _flags: u32,
    shader: u32,
    error_messages: u32,
) -> u32 {
    note("D3DXAssembleShaderFromFileA");
    if filename == 0 {
        return D3DXERR_INVALIDDATA;
    }
    refuse_assembler(ctx, shader, error_messages)
}
