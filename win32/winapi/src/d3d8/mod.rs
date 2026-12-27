// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// ValidateVertexShader and ValidatePixelShader follow Wine's, with its message strings; the rest
// is this project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/d3d8/d3d8_main.c:
//   Copyright 2005 Oliver Stieber
// Wine 12.0-rc1 dlls/d3d8/surface.c:
//   Copyright 2005 Oliver Stieber
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

//! Direct3D 8 (IDirect3D8, IDirect3DDevice8 and their resources) as a front end on the Direct3D 9
//! device (d3d9/): one object model and one renderer for both, as Wine shares wined3d between its
//! d3d8 and d3d9. Semantics follow Wine's d3d8 (dlls/d3d8, LGPL; read, not linked), cited at
//! each method.
//!
//! - **One object, two interfaces.** A d3d8 object is a d3d9 object (d3d9::State's `objects`,
//!   keyed by its interface pointer) whose vtable is d3d8's: while the device is a d3d8 one
//!   (`State::d3d8`), d3d9's `create` gives the objects d3d8 hands out (the device, its swap
//!   chain, surfaces, volumes, buffers, textures and their levels) d3d8's interfaces
//!   (`new_object`). The d3d8 methods (ifaces.rs) convert their arguments and call the d3d9
//!   method on the same object, so reference counts, private data, locks, uploads and drawing
//!   are d3d9's. Vertex declarations, shaders and state blocks stay d3d9 objects: d3d8 names
//!   them by DWORD handles (`Handles`, Wine's handle table).
//! - **What d3d8 does differently** (translate.rs, unit tested): vertex shader declarations are
//!   DWORD token streams bound to input registers, not D3DVERTEXELEMENT9 (converted, and the
//!   vs 1.x byte code gets the dcls d3d9 binds attributes by); SetVertexShader takes an FVF or a
//!   handle; ZBIAS and EDGEANTIALIAS are other render states; the sampler states are texture
//!   stage states; D3DPRESENT_PARAMETERS, D3DCAPS8, the surface and volume descriptions and the
//!   adapter identifier have other layouts; SetIndices carries the base vertex index; CopyRects
//!   and GetFrontBuffer are d3d8's copies.
//! - What d3d8 offers and this doesn't do is refused or answered as Wine does and registered in
//!   faked.rs (N-patches, GetInfo, RESZ, the d3d8-only render states the backends don't apply).
//!
//! Programs reach the methods through the "d3d8" dynamic exports (lib.rs DYNAMIC_EXPORTS); one
//! that loads d3d8.dll by name opts in with "dynamic d3d8" in its layout.

#![allow(non_snake_case)]

#[cfg(test)]
mod edge_tests;
#[cfg(test)]
mod edge_tests_gdi_window;
#[cfg(test)]
mod edge_tests_multisample;
mod ifaces;
#[cfg(test)]
mod nolock_d3d8_tests;
#[cfg(test)]
mod tests_copy_rects_raw;
#[cfg(test)]
mod tests_copy_rects_same;
#[cfg(test)]
mod tests_device_conformance;
#[cfg(test)]
mod tests_device_refcount;
#[cfg(test)]
mod tests_legacy_lighting_cleared;
#[cfg(test)]
mod tests_validate_device;
pub mod translate;

pub use ifaces::*;

use std::sync::Mutex;

use runtime::Context;

use crate::{
    com::note,
    d3d9::{self, Kind, Object},
    kernel32,
};

pub const DLL: &str = "d3d8";

pub const S_OK: u32 = 0;
pub const S_FALSE: u32 = 1;
pub const E_FAIL: u32 = 0x8000_4005;
pub const D3DERR_INVALIDCALL: u32 = 0x8876_086C;
pub const D3DERR_NOTFOUND: u32 = 0x8876_0866;

const D3DUSAGE_RENDERTARGET: u32 = 1;
const D3DUSAGE_DEPTHSTENCIL: u32 = 2;
const D3DUSAGE_WRITEONLY: u32 = 8;
const D3DPOOL_MANAGED: u32 = 1;
const D3DPOOL_SYSTEMMEM: u32 = 2;
const D3DPOOL_SCRATCH: u32 = 3;
const D3DLOCK_READONLY: u32 = 0x10;
const D3DFMT_X8R8G8B8: u32 = 22;
const D3DFMT_R5G6B5: u32 = 23;
const D3DTEXF_POINT: u32 = 1;

/// The formats whose display modes d3d8 lists (it has no format argument).
const MODE_FORMATS: &[u32] = &[D3DFMT_X8R8G8B8, D3DFMT_R5G6B5];

/// The interface pointer of a d3d8 object of `kind`, while the device is a d3d8 one; None for a
/// d3d9 device, and for the kinds d3d8 never hands out (they keep d3d9's interfaces). The
/// IDirect3D8 object is Direct3DCreate8's alone: d3d9's create() of Kind::D3D is
/// Direct3DCreate9's, which must stay an IDirect3D9 after a d3d8 device (its CreateDevice is
/// what makes the device a d3d9 one again).
pub(crate) fn new_object(ctx: &mut Context, kind: Kind) -> Option<u32> {
    if !d3d9::lock().d3d8 {
        return None;
    }
    Some(match kind {
        Kind::Device => IDirect3DDevice8::new(ctx),
        Kind::SwapChain => IDirect3DSwapChain8::new(ctx),
        Kind::Surface => IDirect3DSurface8::new(ctx),
        Kind::Volume => IDirect3DVolume8::new(ctx),
        Kind::VertexBuffer => IDirect3DVertexBuffer8::new(ctx),
        Kind::IndexBuffer => IDirect3DIndexBuffer8::new(ctx),
        Kind::Texture => IDirect3DTexture8::new(ctx),
        Kind::CubeTexture => IDirect3DCubeTexture8::new(ctx),
        Kind::VolumeTexture => IDirect3DVolumeTexture8::new(ctx),
        Kind::D3D
        | Kind::VertexDeclaration
        | Kind::VertexShader
        | Kind::PixelShader
        | Kind::StateBlock
        | Kind::Query => return None,
    })
}

// ---- the handle table ----

/// A vertex shader handle's objects: its d3d9 declaration and shader (0 for a fixed-function
/// declaration), the program's declaration tokens and byte code as given.
#[derive(Debug, Clone, Default)]
struct VertexShader {
    decl: u32,
    shader: u32,
    tokens: Vec<u32>,
    code: Vec<u32>,
}

#[derive(Debug, Clone)]
enum Entry {
    Free,
    Vs(VertexShader),
    /// A pixel shader: its d3d9 shader and byte code.
    Ps(u32, Vec<u32>),
    /// A state block: its d3d9 state block.
    Sb(u32),
}

/// Wine: dlls/d3d8/device.c d3d8_handle_table: one table of vertex shaders, pixel shaders and
/// state blocks; a freed entry is the next one handed out (last freed first).
#[derive(Default)]
struct Handles {
    entries: Vec<Entry>,
    free: Vec<u32>,
    /// The device the table is for, and the IDirect3D8 it holds (Wine: device_init's
    /// IDirect3D8_AddRef; d3d8_device_Release drops both the table and that reference).
    device: u32,
    parent: u32,
}

impl Handles {
    fn alloc(&mut self, e: Entry) -> u32 {
        if let Some(i) = self.free.pop()
            && let Some(slot) = self.entries.get_mut(i as usize)
        {
            *slot = e;
            return i;
        }
        let i = self.entries.len() as u32;
        self.entries.push(e);
        i
    }

    fn get(&self, i: u32) -> Option<&Entry> {
        self.entries.get(i as usize)
    }

    /// Free entry `i` if `is` accepts it (its type); what it held.
    fn take(&mut self, i: u32, is: impl Fn(&Entry) -> bool) -> Option<Entry> {
        let slot = self.entries.get_mut(i as usize)?;
        if !is(slot) {
            return None;
        }
        self.free.push(i);
        Some(std::mem::replace(slot, Entry::Free))
    }
}

static HANDLES: Mutex<Option<Handles>> = Mutex::new(None);

fn with_handles<R>(f: impl FnOnce(&mut Handles) -> R) -> R {
    let _audit = crate::gil::lock_audit::push(crate::gil::lock_audit::D3D6_D3D8, "d3d8::HANDLES");
    let mut g = HANDLES.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Default::default))
}

// ---- guest memory ----

/// A block of guest memory for a d3d9 call's in/out structure, freed after.
struct Scratch {
    addr: u32,
}

impl Scratch {
    fn new(ctx: &mut Context, size: u32) -> Scratch {
        let addr = kernel32::lock()
            .process_heap
            .alloc(&mut ctx.memory, size.max(4));
        for i in 0..size.div_ceil(4) {
            ctx.memory
                .write::<u32>(addr.wrapping_add(i.wrapping_mul(4)), 0);
        }
        Scratch { addr }
    }

    fn read(&self, ctx: &Context, n: usize) -> Vec<u8> {
        read_bytes(ctx, self.addr, n)
    }

    fn free(self, ctx: &mut Context) {
        kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, self.addr);
    }
}

fn read_bytes(ctx: &Context, addr: u32, n: usize) -> Vec<u8> {
    (0..n as u32)
        .map(|i| ctx.memory.read::<u8>(addr.wrapping_add(i)))
        .collect()
}

fn write_bytes(ctx: &mut Context, addr: u32, bytes: &[u8]) {
    for (i, &b) in bytes.iter().enumerate() {
        ctx.memory.write::<u8>(addr.wrapping_add(i as u32), b);
    }
}

fn write_words(ctx: &mut Context, addr: u32, words: &[u32]) {
    for (i, &w) in words.iter().enumerate() {
        ctx.memory
            .write::<u32>(addr.wrapping_add((i as u32).wrapping_mul(4)), w);
    }
}

/// Copy `n` bytes between guest addresses (a word at a time, then the tail).
fn copy_guest(ctx: &mut Context, dst: u32, src: u32, n: u32) {
    if !crate::guest::copy(&mut ctx.memory, dst, src, n as usize) {
        log::error!("d3d8: copy_guest: {src:#x} -> {dst:#x} (+{n:#x}) isn't guest memory");
    }
}

/// A declaration's tokens from guest memory up to and including D3DVSD_END, each token's data
/// (D3DVSD_CONST's values) taken whole so a value can't end it; None without an end.
fn read_declaration(ctx: &Context, addr: u32) -> Option<Vec<u32>> {
    let mut v = Vec::new();
    let mut at = addr;
    while v.len() < translate::MAX_DECL_TOKENS {
        let t = ctx.memory.read::<u32>(at);
        v.push(t);
        at = at.wrapping_add(4);
        if t == translate::D3DVSD_END {
            return Some(v);
        }
        for _ in 1..translate::token_len(t) {
            v.push(ctx.memory.read::<u32>(at));
            at = at.wrapping_add(4);
        }
    }
    None
}

/// Shader byte code from guest memory, to its end token.
fn read_code(ctx: &Context, addr: u32) -> Option<Vec<u32>> {
    translate::shader_tokens(
        |i| ctx.memory.read::<u32>(addr.wrapping_add(i.wrapping_mul(4))),
        1 << 16,
    )
}

// ---- IUnknown ----

/// QueryInterface: the object itself (as d3d9's: an IID it doesn't have is a faked "qi").
/// Wine: dlls/d3d8 d3d8_*_QueryInterface answer their interface, its bases and IUnknown.
fn qi(ctx: &mut Context, this: u32, riid: u32, ppv: u32, iface: &str, has: &[&str]) -> u32 {
    if ppv == 0 {
        return D3DERR_INVALIDCALL;
    }
    crate::faked::qi_any(&ctx.memory, "d3d8", iface, riid, has);
    d3d9::addref(this);
    ctx.memory.write::<u32>(ppv, this);
    S_OK
}

/// Known D3D8 interface IIDs (d3d8.h), mapped to their interface names for GetContainer checks.
fn d3d8_iid_name(g: &[u8; 16]) -> Option<&'static str> {
    // Little-endian GUID bytes: Data1 (u32), Data2 (u16), Data3 (u16), Data4 ([u8; 8]).
    const fn guid(d1: u32, d2: u16, d3: u16, d4: [u8; 8]) -> [u8; 16] {
        let a = d1.to_le_bytes();
        let b = d2.to_le_bytes();
        let c = d3.to_le_bytes();
        [
            a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d4[0], d4[1], d4[2], d4[3], d4[4],
            d4[5], d4[6], d4[7],
        ]
    }
    const IIDS: &[([u8; 16], &str)] = &[
        (
            guid(
                0x1DD9E8DA,
                0x1C77,
                0x4D40,
                [0xB0, 0xCF, 0x98, 0xFE, 0xFD, 0xFF, 0x95, 0x12],
            ),
            "IDirect3D8",
        ),
        (
            guid(
                0x7385E5DF,
                0x8FE8,
                0x41D5,
                [0x86, 0xB6, 0xD7, 0xB4, 0x85, 0x47, 0xB6, 0xCF],
            ),
            "IDirect3DDevice8",
        ),
        (
            guid(
                0x1B36BB7B,
                0x09B7,
                0x410A,
                [0xB4, 0x45, 0x7D, 0x14, 0x30, 0xD7, 0xB3, 0x3F],
            ),
            "IDirect3DResource8",
        ),
        (
            guid(
                0x8AEEEAC7,
                0x05F9,
                0x44D4,
                [0xB5, 0x91, 0x00, 0x0B, 0x0D, 0xF1, 0xCB, 0x95],
            ),
            "IDirect3DVertexBuffer8",
        ),
        (
            guid(
                0xBD7349F5,
                0x14F1,
                0x42E4,
                [0x9C, 0x79, 0x97, 0x23, 0x80, 0xDB, 0x40, 0xC0],
            ),
            "IDirect3DVolume8",
        ),
        (
            guid(
                0x928C088B,
                0x76B9,
                0x4C6B,
                [0xA5, 0x36, 0xA5, 0x90, 0x85, 0x38, 0x76, 0xCD],
            ),
            "IDirect3DSwapChain8",
        ),
        (
            guid(
                0xB96EEBCA,
                0xB326,
                0x4EA5,
                [0x88, 0x2F, 0x2F, 0xF5, 0xBA, 0xE0, 0x21, 0xDD],
            ),
            "IDirect3DSurface8",
        ),
        (
            guid(
                0x0E689C9A,
                0x053D,
                0x44A0,
                [0x9D, 0x92, 0xDB, 0x0E, 0x3D, 0x75, 0x0F, 0x86],
            ),
            "IDirect3DIndexBuffer8",
        ),
        (
            guid(
                0xB4211CFA,
                0x51B9,
                0x4A9F,
                [0xAB, 0x78, 0xDB, 0x99, 0xB2, 0xBB, 0x67, 0x8E],
            ),
            "IDirect3DBaseTexture8",
        ),
        (
            guid(
                0xE4CDD575,
                0x2866,
                0x4F01,
                [0xB1, 0x2E, 0x7E, 0xEC, 0xE1, 0xEC, 0x93, 0x58],
            ),
            "IDirect3DTexture8",
        ),
        (
            guid(
                0x3EE5B968,
                0x2ACA,
                0x4C34,
                [0x8B, 0xB5, 0x7E, 0x0C, 0x3D, 0x19, 0xB7, 0x50],
            ),
            "IDirect3DCubeTexture8",
        ),
        (
            guid(
                0x4B8AAAFA,
                0x140F,
                0x42BA,
                [0x91, 0x31, 0x59, 0x7E, 0xAF, 0xAA, 0x2E, 0xAD],
            ),
            "IDirect3DVolumeTexture8",
        ),
    ];
    IIDS.iter().find(|(id, _)| id == g).map(|(_, name)| *name)
}

/// GetContainer of a d3d8 surface or volume: the texture of a level, else the device, through
/// d3d8's QueryInterface (d3d9's knows only Direct3D 9 IIDs).
// Wine: dlls/d3d8/surface.c d3d8_surface_GetContainer, volume.c d3d8_volume_GetContainer
pub(crate) fn get_container(ctx: &mut Context, this: u32, riid: u32, pp: u32) -> u32 {
    if pp == 0 {
        return D3DERR_INVALIDCALL;
    }
    let (parent, device) = {
        let st = d3d9::lock();
        (st.objects.get(&this).map_or(0, |o| o.parent), st.device)
    };
    let container = if parent != 0 { parent } else { device };
    const TEX: &[&str] = &["IDirect3DBaseTexture8", "IDirect3DResource8"];
    let (iface, has) = match d3d9::lock().objects.get(&container).and_then(|o| o.kind) {
        Some(Kind::Texture) => ("IDirect3DTexture8", TEX),
        Some(Kind::CubeTexture) => ("IDirect3DCubeTexture8", TEX),
        Some(Kind::VolumeTexture) => ("IDirect3DVolumeTexture8", TEX),
        _ => ("IDirect3DDevice8", &[][..]),
    };
    // Wine: dlls/d3d8/tests/device.c test_get_container: asking for a known D3D8 interface the
    // container does not implement (e.g. IID_IDirect3DSurface8 / IID_IDirect3DVolume8) returns
    // E_NOINTERFACE and writes NULL without AddRef'ing the container.
    if riid != 0 {
        let g = ctx.memory.read::<[u8; 16]>(riid);
        if let Some(name) = d3d8_iid_name(&g)
            && name != iface
            && !has.contains(&name)
        {
            ctx.memory.write::<u32>(pp, 0);
            return 0x8000_4002; // E_NOINTERFACE
        }
    }
    qi(ctx, container, riid, pp, iface, has)
}

// ---- factories ----

/// Direct3DCreate8: the IDirect3D8 object. Wine: dlls/d3d8/d3d8_main.c Direct3DCreate8 (no
/// version check).
#[win32_derive::dllexport]
pub fn Direct3DCreate8(ctx: &mut Context, SDKVersion: u32) -> u32 {
    note("Direct3DCreate8");
    log::info!("d3d8: Direct3DCreate8({SDKVersion:#x})");
    let d3d = IDirect3D8::new(ctx);
    // Not the device's IDirect3D (State::d3d) until it makes one: a program that only probes
    // d3d8 keeps its d3d9 device's.
    d3d9::lock().objects.insert(
        d3d,
        Object {
            refs: 1,
            kind: Some(Kind::D3D),
            ..Default::default()
        },
    );
    d3d
}

/// DebugSetMute: there is no debug runtime to mute. Wine: dlls/d3d8/d3d8_main.c DebugSetMute
/// ("nothing to do").
#[win32_derive::dllexport]
pub fn DebugSetMute(_ctx: &mut Context) {}

/// D3D8GetSWInfo: Wine's is a FIXME returning NULL; so is this.
/// Wine: dlls/d3d8/d3d8_main.c D3D8GetSWInfo.
#[win32_derive::dllexport]
pub fn D3D8GetSWInfo(_ctx: &mut Context) -> u32 {
    crate::faked::faked!("d3d8", "D3D8GetSWInfo: NULL (as Wine)");
    0
}

// provenance: wine-port dlls/d3d8/d3d8_main.c ValidateVertexShader/ValidatePixelShader done: label (lines 92-99, 137-144) (LGPL-2.1-or-later)
/// The error text ValidateVertexShader/ValidatePixelShader hand back: a process heap string
/// (empty unless the caller asked for errors), as Wine's HeapAlloc.
fn validation_message(ctx: &mut Context, return_error: u32, errors: u32, message: &str) {
    if errors == 0 {
        return;
    }
    let message = if return_error != 0 { message } else { "" };
    let n = (message.len() as u32).saturating_add(1);
    let addr = kernel32::lock().process_heap.alloc(&mut ctx.memory, n);
    write_bytes(ctx, addr, message.as_bytes());
    ctx.memory
        .write::<u8>(addr.wrapping_add(message.len() as u32), 0);
    ctx.memory.write::<u32>(errors, addr);
}

// provenance: wine-port dlls/d3d8/d3d8_main.c [ValidateVertexShader] (LGPL-2.1-or-later)
/// ValidateVertexShader: the version only (vs 1.0 or 1.1, not past the caps'), as Wine's.
/// Wine: dlls/d3d8/d3d8_main.c ValidateVertexShader (a FIXME: no validation beyond it).
#[win32_derive::dllexport]
pub fn ValidateVertexShader(
    ctx: &mut Context,
    vs_code: u32,
    declaration: u32,
    caps: u32,
    return_error: u32,
    errors: u32,
) -> u32 {
    let (hr, message) = if vs_code == 0 {
        (E_FAIL, "Invalid code pointer.\n")
    } else {
        let v = ctx.memory.read::<u32>(vs_code);
        if v != 0xfffe_0101 && v != 0xfffe_0100 {
            (E_FAIL, "Unsupported shader version.\n")
        } else if caps != 0
            && v > ctx
                .memory
                .read::<u32>(caps.wrapping_add(translate::caps::VERTEX_SHADER_VERSION_AT))
        {
            (E_FAIL, "Shader version not supported by caps.\n")
        } else if declaration != 0 || caps != 0 {
            // Wine: dlls/d3d8/tests/device.c test_validate_vs: validate declared input registers
            // against shader v# reads and shader c# constant reads against caps.MaxVertexShaderConst.
            let mut result = (S_OK, "");
            if let Some(tokens) = read_code(ctx, vs_code)
                && let Ok(parsed) = d3d9::shader::parse(&tokens)
            {
                if declaration != 0 {
                    let declared_regs: Option<Vec<u16>> = read_declaration(ctx, declaration)
                        .and_then(|d| translate::convert_declaration(&d, false).ok())
                        .map(|d| d.elements.iter().map(|e| u16::from(e.reg)).collect());
                    match declared_regs {
                        None => result = (E_FAIL, "Invalid vertex shader declaration.\n"),
                        Some(regs) => {
                            let missing = parsed.ins.iter().any(|ins| {
                                ins.src.iter().any(|s| {
                                    s.reg.ty == d3d9::shader::reg::INPUT
                                        && !regs.contains(&s.reg.num)
                                })
                            });
                            if missing {
                                result =
                                    (E_FAIL, "Shader reads undeclared vertex input register.\n");
                            }
                        }
                    }
                }
                if result.0 == S_OK && caps != 0 {
                    let max_const = ctx.memory.read::<u32>(caps.wrapping_add(
                        (translate::caps::MAX_VERTEX_SHADER_CONST as u32).wrapping_mul(4),
                    ));
                    let oob = parsed.ins.iter().any(|ins| {
                        ins.src.iter().any(|s| {
                            s.reg.ty == d3d9::shader::reg::CONST
                                && u32::from(s.reg.num) >= max_const
                        })
                    });
                    if oob {
                        result = (E_FAIL, "Constant register exceeds MaxVertexShaderConst.\n");
                    }
                }
            }
            result
        } else {
            (S_OK, "")
        }
    };
    validation_message(ctx, return_error, errors, message);
    hr
}

// provenance: wine-port dlls/d3d8/d3d8_main.c [ValidatePixelShader] (LGPL-2.1-or-later)
/// ValidatePixelShader: the version only (ps 1.0 to 1.4, not past the caps'), as Wine's.
/// Wine: dlls/d3d8/d3d8_main.c ValidatePixelShader.
#[win32_derive::dllexport]
pub fn ValidatePixelShader(
    ctx: &mut Context,
    ps_code: u32,
    caps: u32,
    return_error: u32,
    errors: u32,
) -> u32 {
    if ps_code == 0 {
        return E_FAIL;
    }
    let v = ctx.memory.read::<u32>(ps_code);
    let (hr, message) = if !(0xffff_0100..=0xffff_0104).contains(&v) {
        (E_FAIL, "Unsupported shader version.\n")
    } else if caps != 0
        && v > ctx
            .memory
            .read::<u32>(caps.wrapping_add(translate::caps::PIXEL_SHADER_VERSION_AT))
    {
        (E_FAIL, "Shader version not supported by caps.\n")
    } else {
        (S_OK, "")
    };
    validation_message(ctx, return_error, errors, message);
    hr
}

// ---- the device ----

/// IDirect3D8::CreateDevice: d3d9's device, made with d3d8's interfaces.
/// Wine: dlls/d3d8/device.c device_init (one adapter; the present parameters checked by
/// wined3d_swapchain_desc_from_d3d8 and written back; POINTSIZE_MIN 0).
#[allow(clippy::too_many_arguments)]
fn create_device(
    ctx: &mut Context,
    this: u32,
    adapter: u32,
    device_type: u32,
    focus_window: u32,
    flags: u32,
    pp: u32,
    out: u32,
) -> u32 {
    if pp == 0 || out == 0 {
        return D3DERR_INVALIDCALL;
    }
    ctx.memory.write::<u32>(out, 0);
    let p: [u32; 13] = ctx.memory.read(pp);
    if adapter != 0 || !translate::present_params_valid(&p) {
        return D3DERR_INVALIDCALL;
    }
    // D3DCREATE_MULTITHREADED (4): every d3d8 call holds the unified ddraw/d3d API lock
    // (`ddraw::API_LOCK`), serializing state, targets, textures, and draws atomically.
    d3d9::lock().d3d8 = true;
    let hr = with_present_params(ctx, pp, false, |ctx, pp9| {
        d3d9::IDirect3D9::create_device(ctx, adapter, device_type, focus_window, flags, pp9, out)
    });
    if hr != S_OK {
        d3d9::lock().d3d8 = false;
        return hr;
    }
    d3d8_defaults();
    // The device holds its IDirect3D8 (Wine: dlls/d3d8/device.c device_init IDirect3D8_AddRef).
    let device = ctx.memory.read::<u32>(out);
    {
        let mut st = d3d9::lock();
        st.d3d = this;
        if let Some(o) = st.objects.get_mut(&device) {
            o.owner = this;
        }
    }
    d3d9::addref(this);
    // A new device: the old one's handles are gone with it, and their d3d9 objects.
    let old = with_handles(|h| {
        std::mem::replace(
            h,
            Handles {
                device,
                parent: this,
                ..Default::default()
            },
        )
    });
    drop_handles(ctx, old.entries);
    S_OK
}

/// Called from `d3d9::drain_com_releases` after `d3d9::STATE` is unlocked when a device reaches 0
/// references and is destroyed: frees d3d8's handle table (Wine: dlls/d3d8/device.c
/// d3d8_device_Release).
pub(crate) fn on_device_freed(ctx: &mut Context, this: u32) {
    let entries = with_handles(|h| {
        if h.device == this {
            std::mem::take(h).entries
        } else {
            Vec::new()
        }
    });
    drop_handles(ctx, entries);
}

/// Release the d3d9 objects behind handle table entries.
fn drop_handles(ctx: &mut Context, entries: Vec<Entry>) {
    for e in entries {
        match e {
            Entry::Vs(vs) => {
                for o in [vs.shader, vs.decl] {
                    if o != 0 {
                        d3d9::release(ctx, o);
                    }
                }
            }
            Entry::Ps(o, _) | Entry::Sb(o) => {
                d3d9::release(ctx, o);
            }
            Entry::Free => {}
        }
    }
}

/// IDirect3DDevice8::Release: the last reference frees the device, drops its reference on
/// IDirect3D8 (`o.owner`), and frees the handle table (`on_device_freed` via
/// `d3d9::drain_com_releases` after `d3d9::STATE` is unlocked).
// Wine: dlls/d3d8/device.c d3d8_device_Release
fn release_device(ctx: &mut Context, this: u32) -> u32 {
    d3d9::release(ctx, this)
}

/// Run a d3d9 call with d3d9's present parameters converted from the d3d8 ones at `pp`, and
/// write back what it filled in (sizes, formats).
fn with_present_params(
    ctx: &mut Context,
    pp: u32,
    reset: bool,
    f: impl FnOnce(&mut Context, u32) -> u32,
) -> u32 {
    let p8: [u32; 13] = ctx.memory.read(pp);
    let s = Scratch::new(ctx, 4 * 14);
    ctx.memory
        .write::<[u32; 14]>(s.addr, translate::present_params_9(&p8));
    let hr = f(ctx, s.addr);
    if hr == S_OK {
        ctx.memory
            .write(pp, translate::present_params_written_back(&p8, reset));
    }
    s.free(ctx);
    hr
}

/// What a d3d8 device starts (and resets) with that a d3d9 one doesn't: POINTSIZE_MIN 0 (Wine:
/// device_init and d3d8_device_Reset), and the d3d8-only states at wined3d's defaults.
fn d3d8_defaults() {
    let mut st = d3d9::lock();
    for state in [10u32, 30, 40, 47, 153, 164] {
        if let Some((_, default)) = translate::d3d8_only_state(state)
            && let Some(slot) = st.render_states.get_mut(state as usize)
        {
            *slot = default;
        }
    }
    if let Some(slot) = st.render_states.get_mut(155) {
        *slot = 0; // D3DRS_POINTSIZE_MIN
    }
}

/// D3DCAPS8 from a d3d9 GetDeviceCaps into scratch memory.
fn device_caps(ctx: &mut Context, caps: u32, f: impl FnOnce(&mut Context, u32) -> u32) -> u32 {
    const CAPS9_SIZE: u32 = 304;
    let s = Scratch::new(ctx, CAPS9_SIZE);
    let hr = f(ctx, s.addr);
    if hr == S_OK {
        let c9 = s.read(ctx, CAPS9_SIZE as usize);
        write_bytes(ctx, caps, &translate::caps_8(&c9));
    }
    s.free(ctx);
    hr
}

/// SetRenderState. Wine: dlls/d3d8/device.c d3d8_device_SetRenderState,
/// wined3d_render_state_from_d3d.
fn set_render_state(ctx: &mut Context, this: u32, state: u32, value: u32) -> u32 {
    const D3DRS_POINTSIZE: u32 = 154;
    const RESZ_CODE: u32 = 0x7fa0_5000;
    if state == D3DRS_POINTSIZE && value == RESZ_CODE {
        // Wine resolves the depth buffer into texture 0 (resolve_depth_buffer), a driver hack.
        crate::faked::faked!(
            "d3d8",
            "SetRenderState POINTSIZE RESZ: depth buffer not resolved"
        );
    }
    if let Some((name, default)) = translate::d3d8_only_state(state)
        && value != default
    {
        static SITES: crate::faked::Sites<256> = crate::faked::Sites::new();
        SITES.hit(state as usize, "flag", "d3d8", || {
            format!("SetRenderState {name} (non-default values) ignored")
        });
    }
    let s = match translate::render_state(state) {
        translate::RenderState::Same(s) | translate::RenderState::Moved(s) => s,
    };
    d3d9::IDirect3DDevice9::SetRenderState(ctx, this, s, value)
}

/// The size of a surface or volume (format, width, height, depth): the bytes of its image.
fn image_bytes(o: &Object) -> u32 {
    d3d9::image_size(o.format, o.width, o.height)
        .1
        .saturating_mul(o.depth.max(1))
}

/// IDirect3DSurface8::GetDesc (and a texture level's): d3d9's with Size.
/// Wine: dlls/d3d8/surface.c d3d8_surface_GetDesc.
fn surface_desc(ctx: &mut Context, surface: u32, desc: u32) -> u32 {
    if desc == 0 {
        return D3DERR_INVALIDCALL;
    }
    let Some(size) = d3d9::lock()
        .objects
        .get(&surface)
        .map(|o| d3d9::image_size(o.format, o.width, o.height).1)
    else {
        return D3DERR_INVALIDCALL;
    };
    let s = Scratch::new(ctx, 32);
    let hr = d3d9::IDirect3DSurface9::GetDesc(ctx, surface, s.addr);
    if hr == S_OK {
        let d: [u32; 8] = ctx.memory.read(s.addr);
        ctx.memory.write(desc, translate::surface_desc_8(&d, size));
    }
    s.free(ctx);
    hr
}

/// IDirect3DVolume8::GetDesc (and a volume texture level's): d3d9's with Size.
/// Wine: dlls/d3d8/volume.c d3d8_volume_GetDesc.
fn volume_desc(ctx: &mut Context, volume: u32, desc: u32) -> u32 {
    if desc == 0 {
        return D3DERR_INVALIDCALL;
    }
    let Some(size) = d3d9::lock().objects.get(&volume).map(image_bytes) else {
        return D3DERR_INVALIDCALL;
    };
    let s = Scratch::new(ctx, 28);
    let hr = d3d9::IDirect3DVolume9::GetDesc(ctx, volume, s.addr);
    if hr == S_OK {
        let d: [u32; 7] = ctx.memory.read(s.addr);
        ctx.memory.write(desc, translate::volume_desc_8(&d, size));
    }
    s.free(ctx);
    hr
}

/// IDirect3DSurface8::LockRect (and IDirect3DCubeTexture8::LockRect): standalone surfaces and
/// cube texture faces validate rectangles against surface bounds and clear `locked` to (0, 0) on
/// failure; 2D texture levels neither validate nor clear `locked` on failure
/// (Wine: dlls/d3d8/surface.c d3d8_surface_LockRect, dlls/d3d8/tests/device.c test_lockrect_invalid).
// provenance: wine-port dlls/d3d8/surface.c d3d8_surface_LockRect (LGPL-2.1-or-later)
fn lock_rect(ctx: &mut Context, surface: u32, locked: u32, rect: u32, flags: u32) -> u32 {
    if locked == 0 {
        return D3DERR_INVALIDCALL;
    }
    let Some((w, h, validate_and_clear)) = ({
        let st = d3d9::lock();
        st.objects.get(&surface).map(|o| {
            let is_2d_level = o.parent != 0
                && st
                    .objects
                    .get(&o.parent)
                    .is_some_and(|p| p.kind == Some(Kind::Texture));
            (o.width as i32, o.height as i32, !is_2d_level)
        })
    }) else {
        ctx.memory.write::<[u32; 2]>(locked, [0, 0]);
        return D3DERR_INVALIDCALL;
    };
    if rect != 0 && validate_and_clear {
        let [l, t, r, b]: [i32; 4] = ctx.memory.read(rect);
        if l < 0 || t < 0 || l >= r || t >= b || r > w || b > h {
            ctx.memory.write::<[u32; 2]>(locked, [0, 0]);
            return D3DERR_INVALIDCALL;
        }
    }
    let hr = d3d9::IDirect3DSurface9::LockRect(ctx, surface, locked, rect, flags);
    if hr != S_OK && validate_and_clear {
        ctx.memory.write::<[u32; 2]>(locked, [0, 0]);
    }
    hr
}

/// A surface's size, format and usage.
fn surface_info(surface: u32) -> Option<(u32, u32, u32, u32)> {
    d3d9::lock()
        .objects
        .get(&surface)
        .filter(|o| o.kind == Some(Kind::Surface))
        .map(|o| (o.width, o.height, o.format, o.usage))
}

/// Whether GL holds a surface's contents (render targets and depth buffers; d3d9's gl_backed).
fn in_gl(usage: u32) -> bool {
    usage & (D3DUSAGE_RENDERTARGET | D3DUSAGE_DEPTHSTENCIL) != 0
}

// provenance: wine-informed dlls/d3d8/device.c d3d8_device_CopyRects (lines 1395-1480) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// IDirect3DDevice8::CopyRects: rectangles of one surface copied to points of another of the
/// same format, without stretching. Wine: dlls/d3d8/device.c d3d8_device_CopyRects (no depth
/// stencil surfaces; the formats must match; no rects and no points copy the whole source; rects
/// without points go to the destination's origin). A rectangle outside either surface is
/// skipped: Wine's wined3d_device_context_blt fails on it, its result is ignored, and CopyRects
/// answers D3D_OK.
fn copy_rects(
    ctx: &mut Context,
    src: u32,
    src_rects: u32,
    count: u32,
    dst: u32,
    dst_points: u32,
) -> u32 {
    let (Some((sw, sh, sf, su)), Some((dw, dh, df, du))) = (surface_info(src), surface_info(dst))
    else {
        return D3DERR_INVALIDCALL;
    };
    if su & D3DUSAGE_DEPTHSTENCIL != 0 || du & D3DUSAGE_DEPTHSTENCIL != 0 || sf != df {
        return D3DERR_INVALIDCALL;
    }
    let mut copies: Vec<([u32; 4], [u32; 2])> = Vec::new();
    if count == 0 && src_rects == 0 && dst_points == 0 {
        copies.push(([0, 0, sw, sh], [0, 0]));
    } else {
        if src_rects == 0 {
            return D3DERR_INVALIDCALL;
        }
        for i in 0..count.min(1 << 16) {
            let r: [i32; 4] = ctx.memory.read(src_rects.wrapping_add(i.wrapping_mul(16)));
            let p: [i32; 2] = if dst_points != 0 {
                ctx.memory.read(dst_points.wrapping_add(i.wrapping_mul(8)))
            } else {
                [0, 0]
            };
            let ok = r[0] >= 0 && r[1] >= 0 && r[0] < r[2] && r[1] < r[3] && p[0] >= 0 && p[1] >= 0;
            if !ok {
                continue;
            }
            let r = r.map(|v| v as u32);
            copies.push((r, [p[0] as u32, p[1] as u32]));
        }
    }
    copies.retain(|&(r, p)| {
        let (w, h) = (r[2].saturating_sub(r[0]), r[3].saturating_sub(r[1]));
        r[2] <= sw && r[3] <= sh && p[0].saturating_add(w) <= dw && p[1].saturating_add(h) <= dh
    });
    if in_gl(du) {
        // GL holds the destination: d3d9's raw StretchRect copies on the GPU (a guest source is
        // uploaded first), point filtered at the same size, without D3D9 pool restrictions.
        for &(r, p) in &copies {
            let sr = [r[0] as i32, r[1] as i32, r[2] as i32, r[3] as i32];
            let dr = [
                p[0] as i32,
                p[1] as i32,
                p[0].saturating_add(r[2].saturating_sub(r[0])) as i32,
                p[1].saturating_add(r[3].saturating_sub(r[1])) as i32,
            ];
            d3d9::stretch_rect_raw(ctx, src, Some(sr), dst, Some(dr), D3DTEXF_POINT);
        }
        return S_OK;
    }
    // The destination is in guest memory: the source's bytes (read back from GL if it is a
    // render target) copied row by row, in the format's blocks. CopyRects reads/writes
    // regardless of whether the surfaces are CPU-lockable; when src == dst,
    // lock once and copy bottom-up if shifting downward so overlapping rows stay intact.
    // Wine: dlls/d3d8/device.c d3d8_device_CopyRects
    let (sp, sbits, dp, dbits) = if src == dst {
        let (p, bits) = match d3d9::lock_bits_raw(ctx, src, 0, 0) {
            Ok(v) => v,
            Err(hr) => return hr,
        };
        (p, bits, p, bits)
    } else {
        let (sp, sbits) = match d3d9::lock_bits_raw(ctx, src, 0, D3DLOCK_READONLY) {
            Ok(v) => v,
            Err(hr) => return hr,
        };
        let (dp, dbits) = match d3d9::lock_bits_raw(ctx, dst, 0, 0) {
            Ok(v) => v,
            Err(hr) => {
                d3d9::unlock_rect_raw(src);
                return hr;
            }
        };
        (sp, sbits, dp, dbits)
    };
    let (bw, bh, bytes) = d3d9::format_block_dim(sf);
    let (bw, bh) = (bw.max(1), bh.max(1));
    for &(r, p) in &copies {
        let bx = |v: u32| v.checked_div(bw).unwrap_or(0);
        let by = |v: u32| v.checked_div(bh).unwrap_or(0);
        let row_bytes = r[2].saturating_sub(r[0]).div_ceil(bw).saturating_mul(bytes);
        let rows = r[3].saturating_sub(r[1]).div_ceil(bh);
        let reverse = src == dst && by(p[1]) > by(r[1]);
        for i in 0..rows {
            let y = if reverse {
                rows.saturating_sub(1).saturating_sub(i)
            } else {
                i
            };
            let s = sbits
                .wrapping_add(by(r[1]).wrapping_add(y).wrapping_mul(sp))
                .wrapping_add(bx(r[0]).wrapping_mul(bytes));
            let d = dbits
                .wrapping_add(by(p[1]).wrapping_add(y).wrapping_mul(dp))
                .wrapping_add(bx(p[0]).wrapping_mul(bytes));
            copy_guest(ctx, d, s, row_bytes);
        }
    }
    if src == dst {
        d3d9::unlock_rect_raw(src);
    } else {
        d3d9::unlock_rect_raw(dst);
        d3d9::unlock_rect_raw(src);
    }
    S_OK
}

/// IDirect3DDevice8::GetFrontBuffer: the back buffer read back into the surface. Wine copies
/// the front buffer, the last presented frame (wined3d_swapchain_get_front_buffer_data); the
/// back buffer is that frame until the program draws the next one: faked.
/// Wine: dlls/d3d8/device.c d3d8_device_GetFrontBuffer (no surface is D3DERR_INVALIDCALL).
fn get_front_buffer(ctx: &mut Context, dest: u32) -> u32 {
    if dest == 0 {
        return D3DERR_INVALIDCALL;
    }
    let bb = d3d9::lock().backbuffer;
    let (Some((bw, bh, _, _)), Some((dw, dh, _, _))) = (surface_info(bb), surface_info(dest))
    else {
        return D3DERR_INVALIDCALL;
    };
    if dw < bw || dh < bh {
        return D3DERR_INVALIDCALL;
    }
    crate::faked::faked!(
        "d3d8",
        "GetFrontBuffer: the back buffer is read, not the last presented frame"
    );
    d3d9::IDirect3DDevice9::GetRenderTargetData(ctx, 0, bb, dest)
}

/// IDirect3DDevice8::SetRenderTarget: the depth stencil always, the render target when given.
/// Wine: dlls/d3d8/device.c d3d8_device_SetRenderTarget (a depth stencil smaller than the
/// render target, or than the current one when none is given, is D3DERR_INVALIDCALL; no
/// current one, D3DERR_NOTFOUND).
fn set_render_target(ctx: &mut Context, this: u32, rt: u32, ds: u32) -> u32 {
    if rt != 0 {
        let Some((_, _, _, ru)) = surface_info(rt) else {
            return D3DERR_INVALIDCALL;
        };
        if ru & D3DUSAGE_RENDERTARGET == 0 {
            return D3DERR_INVALIDCALL;
        }
    }
    if ds != 0 {
        let target = if rt != 0 {
            rt
        } else {
            d3d9::lock().render_targets[0]
        };
        if target == 0 {
            return D3DERR_NOTFOUND;
        }
        let (Some((rw, rh, _, _)), Some((dw, dh, _, du))) =
            (surface_info(target), surface_info(ds))
        else {
            return D3DERR_INVALIDCALL;
        };
        if dw < rw || dh < rh || du & D3DUSAGE_DEPTHSTENCIL == 0 {
            return D3DERR_INVALIDCALL;
        }
    }
    let hr = d3d9::IDirect3DDevice9::SetDepthStencilSurface(ctx, this, ds);
    if hr != S_OK || rt == 0 {
        return hr;
    }
    d3d9::IDirect3DDevice9::SetRenderTarget(ctx, this, 0, rt)
}

/// IDirect3DDevice8::SetViewport: inside the render target. Wine: dlls/d3d8/device.c
/// d3d8_device_SetViewport (no render target is D3DERR_NOTFOUND).
fn set_viewport(ctx: &mut Context, this: u32, viewport: u32) -> u32 {
    if viewport == 0 {
        return D3DERR_INVALIDCALL;
    }
    let rt = d3d9::lock().render_targets[0];
    let Some((w, h, _, _)) = surface_info(rt) else {
        return D3DERR_NOTFOUND;
    };
    let [x, y, vw, vh]: [u32; 4] = ctx.memory.read(viewport);
    if x > w || vw > w.saturating_sub(x) || y > h || vh > h.saturating_sub(y) {
        return D3DERR_INVALIDCALL;
    }
    d3d9::IDirect3DDevice9::SetViewport(ctx, this, viewport)
}

// ---- state blocks (Wine: dlls/d3d8/device.c, tokens in the handle table) ----

fn recording() -> bool {
    d3d9::lock().recording.is_some()
}

/// A d3d9 state block made by `f` (into scratch memory), given a token (its index + 1).
fn state_block_token(
    ctx: &mut Context,
    token: u32,
    f: impl FnOnce(&mut Context, u32) -> u32,
) -> u32 {
    let s = Scratch::new(ctx, 4);
    let hr = f(ctx, s.addr);
    let sb = ctx.memory.read::<u32>(s.addr);
    s.free(ctx);
    if hr != S_OK {
        return hr;
    }
    // A d3d8 state block is a handle, not a COM object: it holds no reference on the device
    // (Wine: d3d8_device_CreateStateBlock/EndStateBlock keep a wined3d_stateblock), unlike d3d9's
    // IDirect3DStateBlock9.
    let device = d3d9::lock()
        .stateblocks
        .get_mut(&sb)
        .map_or(0, |b| std::mem::take(&mut b.device));
    if device != 0 {
        d3d9::release(ctx, device);
    }
    let i = with_handles(|h| h.alloc(Entry::Sb(sb)));
    ctx.memory.write::<u32>(token, i.wrapping_add(1));
    S_OK
}

/// Wine: d3d8_device_CreateStateBlock: D3DSBT_ALL, PIXELSTATE or VERTEXSTATE; not while
/// recording.
fn create_state_block(ctx: &mut Context, this: u32, ty: u32, token: u32) -> u32 {
    if token == 0 || !(1..=3).contains(&ty) || recording() {
        return D3DERR_INVALIDCALL;
    }
    state_block_token(ctx, token, |ctx, out| {
        d3d9::IDirect3DDevice9::CreateStateBlock(ctx, this, ty, out)
    })
}

/// Wine: d3d8_device_BeginStateBlock (d3d9's: D3DERR_INVALIDCALL while recording).
fn begin_state_block(ctx: &mut Context, this: u32) -> u32 {
    d3d9::IDirect3DDevice9::BeginStateBlock(ctx, this)
}

/// Wine: d3d8_device_EndStateBlock.
fn end_state_block(ctx: &mut Context, this: u32, token: u32) -> u32 {
    if token == 0 {
        return D3DERR_INVALIDCALL;
    }
    state_block_token(ctx, token, |ctx, out| {
        d3d9::IDirect3DDevice9::EndStateBlock(ctx, this, out)
    })
}

/// Wine: d3d8_device_ApplyStateBlock (token 0: D3D_OK, nothing applied) and
/// d3d8_device_CaptureStateBlock; neither while recording.
fn apply_state_block(ctx: &mut Context, token: u32, capture: bool) -> u32 {
    if token == 0 && !capture {
        return S_OK;
    }
    if recording() {
        return D3DERR_INVALIDCALL;
    }
    let sb = with_handles(|h| match h.get(token.wrapping_sub(1)) {
        Some(Entry::Sb(sb)) => Some(*sb),
        _ => None,
    });
    let Some(sb) = sb else {
        return D3DERR_INVALIDCALL;
    };
    if capture {
        d3d9::IDirect3DStateBlock9::Capture(ctx, sb)
    } else {
        d3d9::IDirect3DStateBlock9::Apply(ctx, sb)
    }
}

/// Wine: d3d8_device_DeleteStateBlock.
fn delete_state_block(ctx: &mut Context, token: u32) -> u32 {
    let e = with_handles(|h| h.take(token.wrapping_sub(1), |e| matches!(e, Entry::Sb(_))));
    let Some(Entry::Sb(sb)) = e else {
        return D3DERR_INVALIDCALL;
    };
    d3d9::release(ctx, sb);
    S_OK
}

// ---- shaders (Wine: dlls/d3d8/device.c, shader.c, vertexdeclaration.c) ----

/// Put `words` in scratch memory, run `f` on it with a scratch out pointer: the object it made.
fn make_object(
    ctx: &mut Context,
    words: &[u32],
    f: impl FnOnce(&mut Context, u32, u32) -> u32,
) -> Result<u32, u32> {
    let bytes = (words.len() as u32).saturating_mul(4);
    let s = Scratch::new(ctx, bytes.saturating_add(4));
    write_words(ctx, s.addr, words);
    let out = s.addr.wrapping_add(bytes);
    let hr = f(ctx, s.addr, out);
    let obj = ctx.memory.read::<u32>(out);
    s.free(ctx);
    if hr == S_OK { Ok(obj) } else { Err(hr) }
}

// provenance: wine-informed dlls/d3d8/shader.c d3d8_vertex_shader_init; dlls/d3d8/device.c d3d8_device_CreateVertexShader (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Wine: d3d8_device_CreateVertexShader, d3d8_vertex_shader_init: the declaration converted (a
/// d3d9 declaration), the byte code given its inputs' dcls (a d3d9 shader); a handle above
/// VS_HIGHESTFIXEDFXF. Failures write a zero handle.
fn create_vertex_shader(
    ctx: &mut Context,
    this: u32,
    declaration: u32,
    byte_code: u32,
    shader: u32,
    usage: u32,
) -> u32 {
    if shader == 0 {
        return D3DERR_INVALIDCALL;
    }
    ctx.memory.write::<u32>(shader, 0);
    if declaration == 0 {
        return D3DERR_INVALIDCALL;
    }
    let Some(tokens) = read_declaration(ctx, declaration) else {
        return D3DERR_INVALIDCALL;
    };
    let decl = match translate::convert_declaration(&tokens, byte_code == 0) {
        Ok(d) => d,
        Err(hr) => return hr,
    };
    if usage != 0 {
        // D3DUSAGE_SOFTWAREPROCESSING: Wine's FIXME "Usage not implemented"; vertices are
        // processed the one way there is.
        crate::faked::faked!(kind: "flag", "d3d8", "CreateVertexShader usage ignored");
    }
    let mut vs = VertexShader {
        tokens: decl.tokens.clone(),
        ..Default::default()
    };
    if byte_code != 0 {
        let Some(code) = read_code(ctx, byte_code) else {
            return D3DERR_INVALIDCALL;
        };
        let code9 = match translate::vs_with_dcls(&code, &decl) {
            Ok(c) => c,
            Err(hr) => return hr,
        };
        vs.shader = match make_object(ctx, &code9, |ctx, c, out| {
            d3d9::IDirect3DDevice9::CreateVertexShader(ctx, this, c, out)
        }) {
            Ok(s) => s,
            Err(hr) => return hr,
        };
        vs.code = code;
    }
    let elements: Vec<u32> = decl
        .elements9()
        .chunks(4)
        .map(|c| c.iter().rev().fold(0u32, |w, &b| w << 8 | b as u32))
        .collect();
    vs.decl = match make_object(ctx, &elements, |ctx, e, out| {
        d3d9::IDirect3DDevice9::CreateVertexDeclaration(ctx, this, e, out)
    }) {
        Ok(d) => d,
        Err(hr) => {
            if vs.shader != 0 {
                d3d9::release(ctx, vs.shader);
            }
            return hr;
        }
    };
    let i = with_handles(|h| h.alloc(Entry::Vs(vs)));
    ctx.memory
        .write::<u32>(shader, translate::vertex_shader_handle(i));
    S_OK
}

fn vertex_shader(handle: u32) -> Option<VertexShader> {
    let translate::VertexShaderArg::Handle(i) = translate::vertex_shader_arg(handle) else {
        return None;
    };
    with_handles(|h| match h.get(i) {
        Some(Entry::Vs(vs)) => Some(vs.clone()),
        _ => None,
    })
}

/// Wine: d3d8_device_SetVertexShader: an FVF (no shader) or a handle's declaration and shader.
fn set_vertex_shader(ctx: &mut Context, this: u32, handle: u32) -> u32 {
    match translate::vertex_shader_arg(handle) {
        translate::VertexShaderArg::Fvf(fvf) => {
            // Wine binds the FVF's declaration, FVF 0's (empty) one too: GetVertexShader then
            // answers 0, and a state block captures and restores it (d3d9's SetFVF(0) binds
            // nothing, and a null declaration isn't applied).
            d3d9::set_fvf(ctx, fvf);
            d3d9::IDirect3DDevice9::SetVertexShader(ctx, this, 0)
        }
        translate::VertexShaderArg::Handle(_) => {
            let Some(vs) = vertex_shader(handle) else {
                return D3DERR_INVALIDCALL;
            };
            d3d9::IDirect3DDevice9::SetVertexDeclaration(ctx, this, vs.decl);
            d3d9::IDirect3DDevice9::SetVertexShader(ctx, this, vs.shader)
        }
    }
}

/// The bound vertex shader's handle, or FVF: from the bound declaration, as Wine's
/// d3d8_device_GetVertexShader (a declaration's shader_handle).
fn bound_vertex_shader() -> u32 {
    let (decl, fvf) = {
        let st = d3d9::lock();
        let fvf = st
            .fvf_decls
            .iter()
            .find(|&(_, &d)| d == st.vertex_declaration)
            .map(|(&f, _)| f);
        (st.vertex_declaration, fvf)
    };
    if decl == 0 {
        return 0;
    }
    let handle = with_handles(|h| {
        h.entries.iter().enumerate().find_map(|(i, e)| match e {
            Entry::Vs(vs) if vs.decl == decl => Some(translate::vertex_shader_handle(i as u32)),
            _ => None,
        })
    });
    handle.or(fvf).unwrap_or(0)
}

/// Wine: d3d8_device_DeleteVertexShader: a bound shader is unbound first (SetVertexShader(0)).
fn delete_vertex_shader(ctx: &mut Context, this: u32, handle: u32) -> u32 {
    let translate::VertexShaderArg::Handle(i) = translate::vertex_shader_arg(handle) else {
        return D3DERR_INVALIDCALL;
    };
    let Some(Entry::Vs(vs)) = with_handles(|h| h.take(i, |e| matches!(e, Entry::Vs(_)))) else {
        return D3DERR_INVALIDCALL;
    };
    if vs.shader != 0 && d3d9::lock().vertex_shader == vs.shader {
        set_vertex_shader(ctx, this, 0);
    }
    if vs.shader != 0 {
        d3d9::release(ctx, vs.shader);
    }
    d3d9::release(ctx, vs.decl);
    S_OK
}

/// Copy `words` out as Wine's GetVertexShaderDeclaration and wined3d_shader_get_byte_code do:
/// no buffer answers the size; a smaller one is D3DERR_INVALIDCALL.
fn out_words(ctx: &mut Context, words: &[u32], data: u32, size: u32) -> u32 {
    if size == 0 {
        return D3DERR_INVALIDCALL;
    }
    let bytes = (words.len() as u32).saturating_mul(4);
    if data == 0 {
        ctx.memory.write::<u32>(size, bytes);
        return S_OK;
    }
    if ctx.memory.read::<u32>(size) < bytes {
        return D3DERR_INVALIDCALL;
    }
    write_words(ctx, data, words);
    S_OK
}

/// Wine: d3d8_device_GetVertexShaderDeclaration.
fn vertex_shader_declaration(ctx: &mut Context, handle: u32, data: u32, size: u32) -> u32 {
    let Some(vs) = vertex_shader(handle) else {
        return D3DERR_INVALIDCALL;
    };
    out_words(ctx, &vs.tokens, data, size)
}

/// Wine: d3d8_device_GetVertexShaderFunction (no byte code: size 0) and
/// d3d8_device_GetPixelShaderFunction: the byte code as the program gave it.
fn shader_function(ctx: &mut Context, handle: u32, data: u32, size: u32, vertex: bool) -> u32 {
    let code = if vertex {
        vertex_shader(handle).map(|vs| vs.code)
    } else {
        pixel_shader(handle).map(|(_, code)| code)
    };
    let Some(code) = code else {
        return D3DERR_INVALIDCALL;
    };
    if vertex && code.is_empty() {
        if size != 0 {
            ctx.memory.write::<u32>(size, 0);
        }
        return S_OK;
    }
    out_words(ctx, &code, data, size)
}

fn pixel_shader(handle: u32) -> Option<(u32, Vec<u32>)> {
    let translate::VertexShaderArg::Handle(i) = translate::vertex_shader_arg(handle) else {
        return None;
    };
    with_handles(|h| match h.get(i) {
        Some(Entry::Ps(ps, code)) => Some((*ps, code.clone())),
        _ => None,
    })
}

/// Wine: d3d8_device_CreatePixelShader: ps 1.0 to 1.4 (d3d8's caps), a handle as a vertex
/// shader's.
fn create_pixel_shader(ctx: &mut Context, this: u32, byte_code: u32, shader: u32) -> u32 {
    if shader == 0 {
        return D3DERR_INVALIDCALL;
    }
    ctx.memory.write::<u32>(shader, 0);
    if byte_code == 0 {
        return D3DERR_INVALIDCALL;
    }
    let Some(code) = read_code(ctx, byte_code) else {
        return D3DERR_INVALIDCALL;
    };
    if !code
        .first()
        .is_some_and(|&v| translate::shader_version_ok(false, v))
    {
        return D3DERR_INVALIDCALL;
    }
    let ps = match make_object(ctx, &code, |ctx, c, out| {
        d3d9::IDirect3DDevice9::CreatePixelShader(ctx, this, c, out)
    }) {
        Ok(ps) => ps,
        Err(hr) => return hr,
    };
    let i = with_handles(|h| h.alloc(Entry::Ps(ps, code)));
    ctx.memory
        .write::<u32>(shader, translate::vertex_shader_handle(i));
    S_OK
}

/// Wine: d3d8_device_SetPixelShader (0 unbinds).
fn set_pixel_shader(ctx: &mut Context, this: u32, handle: u32) -> u32 {
    if handle == 0 {
        return d3d9::IDirect3DDevice9::SetPixelShader(ctx, this, 0);
    }
    let Some((ps, _)) = pixel_shader(handle) else {
        return D3DERR_INVALIDCALL;
    };
    d3d9::IDirect3DDevice9::SetPixelShader(ctx, this, ps)
}

/// Wine: d3d8_device_GetPixelShader: the bound shader's handle.
fn bound_pixel_shader() -> u32 {
    let ps = d3d9::lock().pixel_shader;
    if ps == 0 {
        return 0;
    }
    with_handles(|h| {
        h.entries.iter().enumerate().find_map(|(i, e)| match e {
            Entry::Ps(p, _) if *p == ps => Some(translate::vertex_shader_handle(i as u32)),
            _ => None,
        })
    })
    .unwrap_or(0)
}

/// Wine: d3d8_device_DeletePixelShader: a bound shader is unbound first.
fn delete_pixel_shader(ctx: &mut Context, this: u32, handle: u32) -> u32 {
    let translate::VertexShaderArg::Handle(i) = translate::vertex_shader_arg(handle) else {
        return D3DERR_INVALIDCALL;
    };
    let Some(Entry::Ps(ps, _)) = with_handles(|h| h.take(i, |e| matches!(e, Entry::Ps(..)))) else {
        return D3DERR_INVALIDCALL;
    };
    if d3d9::lock().pixel_shader == ps {
        d3d9::IDirect3DDevice9::SetPixelShader(ctx, this, 0);
    }
    d3d9::release(ctx, ps);
    S_OK
}

/// IDirect3DDevice8::SetIndices: the base vertex index (recorded with the index buffer while
/// a state block is recorded), then d3d9's SetIndices.
/// Wine: d3d8_device_SetIndices (wined3d_stateblock_set_base_vertex_index, then
/// wined3d_stateblock_set_index_buffer).
fn set_indices(ctx: &mut Context, this: u32, ib: u32, base: u32) -> u32 {
    {
        let mut st = d3d9::lock();
        match st.recording.as_mut() {
            Some(b) => b.record_base_vertex_index(base),
            None => st.base_vertex_index = base,
        }
    }
    d3d9::IDirect3DDevice9::SetIndices(ctx, this, ib)
}

/// Buffers locked with D3DLOCK_DISCARD since the last draw (Wine: d3d8_vertexbuffer->discarded,
/// d3d8_indexbuffer->discarded).
static DISCARDED: Mutex<std::collections::BTreeSet<u32>> =
    Mutex::new(std::collections::BTreeSet::new());

/// A d3d8 buffer Lock's flags: a second D3DLOCK_DISCARD before the buffer is drawn becomes
/// D3DLOCK_NOOVERWRITE, so what the first lock wrote stays. Wine: dlls/d3d8/buffer.c
/// d3d8_vertexbuffer_Lock and d3d8_indexbuffer_Lock ("Filtering out redundant discard").
fn filter_discard(buffer: u32, flags: u32) -> u32 {
    const D3DLOCK_DISCARD: u32 = 0x2000;
    const D3DLOCK_NOOVERWRITE: u32 = 0x1000;
    let mut discarded = DISCARDED.lock().unwrap_or_else(|e| e.into_inner());
    let flags = if discarded.contains(&buffer) {
        (flags & !D3DLOCK_DISCARD) | D3DLOCK_NOOVERWRITE
    } else {
        flags
    };
    if flags & D3DLOCK_DISCARD != 0 {
        discarded.insert(buffer);
    }
    flags
}

/// A vertex or index buffer's Release: on the last one it is gone, and so is its "discarded"
/// mark (a buffer made later at the same address starts without it, as Wine's new object).
pub fn release_buffer(ctx: &mut Context, this: u32) -> u32 {
    let n = crate::d3d9::release(ctx, this);
    if n == 0 {
        DISCARDED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&this);
    }
    n
}

/// After DrawPrimitive (and DrawIndexedPrimitive, `indexed`): the bound streams' vertex buffers
/// (and the index buffer) may be discarded again. Wine: dlls/d3d8/device.c
/// d3d8_device_DrawPrimitive, d3d8_device_DrawIndexedPrimitive.
fn draw_done(indexed: bool) {
    let (streams, indices): (Vec<u32>, u32) = {
        let st = crate::d3d9::lock();
        (st.streams.values().map(|s| s.0).collect(), st.indices)
    };
    let mut discarded = DISCARDED.lock().unwrap_or_else(|e| e.into_inner());
    for b in streams {
        discarded.remove(&b);
    }
    if indexed {
        discarded.remove(&indices);
    }
}
