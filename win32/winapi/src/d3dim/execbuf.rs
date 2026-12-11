// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/ddraw/executebuffer.c d3d_execute_buffer_execute (the opcode interpreter) and d3d_execute_buffer_* (vertex processing: vertex.rs) (LGPL-2.1-or-later)
// A port of Wine 12.0-rc1 code (see NOTICE and doc/LICENSING.md):
// dlls/ddraw/executebuffer.c:
//   Copyright (c) 1998-2004 Lionel ULMER
//   Copyright (c) 2002-2004 Christian Costa
//   Copyright (c) 2006      Stefan Dösinger
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.

//! IDirect3DExecuteBuffer and its execution (Wine: dlls/ddraw/executebuffer.c,
//! d3d_execute_buffer_execute), with D3DOP_PROCESSVERTICES' software transform and lighting as
//! wined3d's (dlls/wined3d/device.c process_vertices_strided, init_transformed_lights,
//! compute_light, update_fog_factor).

use super::*;
use crate::com::com_methods;

/// D3DEXECUTEBUFFERDESC flags.
const D3DDEB_BUFSIZE: u32 = 1;
const D3DDEB_LPDATA: u32 = 4;

// D3DOPCODEs.
const OP_POINT: u8 = 1;
const OP_LINE: u8 = 2;
const OP_TRIANGLE: u8 = 3;
const OP_MATRIXLOAD: u8 = 4;
const OP_MATRIXMULTIPLY: u8 = 5;
const OP_STATETRANSFORM: u8 = 6;
const OP_STATELIGHT: u8 = 7;
const OP_STATERENDER: u8 = 8;
const OP_PROCESSVERTICES: u8 = 9;
const OP_TEXTURELOAD: u8 = 10;
const OP_EXIT: u8 = 11;
const OP_BRANCHFORWARD: u8 = 12;
const OP_SPAN: u8 = 13;
const OP_SETSTATUS: u8 = 14;

// D3DPROCESSVERTICES_ ops and flags.
const PV_OPMASK: u32 = 7;
pub(super) const PV_TRANSFORMLIGHT: u32 = 0;
pub(super) const PV_TRANSFORM: u32 = 1;
pub(super) const PV_COPY: u32 = 2;
const PV_UPDATEEXTENTS: u32 = 8;
const PV_NOCOLOR: u32 = 0x10;

/// sizeof(D3DVERTEX) == sizeof(D3DLVERTEX) == sizeof(D3DTLVERTEX).
pub(super) const VSIZE: u32 = 32;

// provenance: wine-port dlls/ddraw/ddraw_private.h struct d3d_execute_buffer (LGPL-2.1-or-later)
/// An execute buffer (Wine: struct d3d_execute_buffer).
#[derive(Debug, Clone, Default)]
pub struct ExecBuffer {
    pub refs: u32,
    pub device: u32,
    /// D3DEXECUTEBUFFERDESC { dwSize, dwFlags, dwCaps, dwBufferSize, lpData }.
    pub desc: [u32; 5],
    /// lpData was allocated here (freed with the buffer).
    pub own_data: bool,
    /// D3DEXECUTEDATA { dwSize, dwVertexOffset, dwVertexCount, dwInstructionOffset,
    /// dwInstructionLength, dwHVertexOffset, dsStatus { dwFlags, dwStatus, drExtent[4] } }.
    pub data: [u32; 12],
    /// The processed (D3DTLVERTEX) vertices (Wine: dst_vertex_buffer), in guest memory so draws
    /// read them in place, and its capacity in vertices.
    pub dst: u32,
    pub dst_cap: u32,
}

pub fn is_buffer(this: u32) -> bool {
    matches!(obj(this), Some(Obj::ExecuteBuffer(_)))
}

// provenance: wine-port dlls/ddraw/executebuffer.c d3d_execute_buffer_init (LGPL-2.1-or-later)
/// Wine: d3d_execute_buffer_init: dwSize bytes of the description; lpData and dwBufferSize kept
/// only with their flags; a buffer allocated when none was given; D3DDEB_LPDATA set.
pub fn create(ctx: &mut Context, device: u32, desc: u32) -> Result<u32, u32> {
    let size = rd(ctx, desc).ok_or(DDERR_INVALIDPARAMS)?;
    let mut d = [0u32; 5];
    for (i, w) in d.iter_mut().enumerate().take((size >> 2).min(5) as usize) {
        *w = rd(ctx, desc.wrapping_add((i as u32).wrapping_mul(4))).unwrap_or(0);
    }
    if d[1] & D3DDEB_LPDATA == 0 {
        d[4] = 0;
    }
    if d[1] & D3DDEB_BUFSIZE == 0 {
        d[3] = 0;
    }
    let mut own = false;
    if d[4] == 0 && d[3] != 0 {
        d[4] = heap_alloc(ctx, d[3]);
        own = true;
    }
    d[1] |= D3DDEB_LPDATA;
    let this = unsafe {
        new_iface(
            ctx,
            &mut *std::ptr::addr_of_mut!(IDirect3DExecuteBuffer::VTABLE),
            IDirect3DExecuteBuffer::EXPORTS,
        )
    };
    let Some(this) = this else {
        if own {
            heap_free(ctx, d[4]);
        }
        return Err(D3DERR_EXECUTE_CREATE_FAILED);
    };
    let mut st = lock();
    st.exec_buffers.insert(
        this,
        ExecBuffer {
            refs: 1,
            device,
            desc: d,
            own_data: own,
            ..Default::default()
        },
    );
    st.objs.insert(this, Obj::ExecuteBuffer(this));
    Ok(this)
}

fn buffer(this: u32) -> Option<ExecBuffer> {
    lock().exec_buffers.get(&this).cloned()
}

/// A word of the instruction stream (bounds-checked).
fn u16_at(ctx: &Context, at: u32) -> Option<u16> {
    let b = crate::guest::bytes(&ctx.memory, at, 2)?;
    Some(u16::from_le_bytes([*b.first()?, *b.get(1)?]))
}

fn u8_at(ctx: &Context, at: u32) -> Option<u8> {
    crate::guest::bytes(&ctx.memory, at, 1)?.first().copied()
}

/// Grow the processed-vertex buffer to `n` vertices (keeping its contents).
pub(super) fn ensure_dst(ctx: &mut Context, this: u32, n: u32) -> Option<u32> {
    let b = buffer(this)?;
    if b.dst != 0 && b.dst_cap >= n {
        return Some(b.dst);
    }
    let cap = n.max(b.dst_cap.saturating_mul(2)).max(16);
    let at = heap_alloc(ctx, cap.checked_mul(VSIZE)?);
    if b.dst != 0 {
        let old = crate::guest::bytes(&ctx.memory, b.dst, b.dst_cap.saturating_mul(VSIZE) as usize)
            .map(|x| x.to_vec());
        if let Some(old) = old {
            crate::guest::write_bytes(&mut ctx.memory, at, &old);
        }
        heap_free(ctx, b.dst);
    }
    if let Some(x) = lock().exec_buffers.get_mut(&this) {
        x.dst = at;
        x.dst_cap = cap;
    }
    Some(at)
}

// provenance: wine-port dlls/ddraw/executebuffer.c d3d_execute_buffer_execute (LGPL-2.1-or-later)
/// Wine: d3d_execute_buffer_execute.
pub fn execute(ctx: &mut Context, this: u32, device: u32) -> u32 {
    let Some(b) = buffer(this) else {
        return DDERR_INVALIDPARAMS;
    };
    let (base, buf_size) = (b.desc[4], b.desc[3]);
    if base == 0 {
        return D3D_OK;
    }
    let end = base.saturating_add(buf_size);
    // The vertex region, staged at execute time (Wine: d3d_execute_buffer_stage_vertices):
    // D3DVERTEX-sized records from dwVertexOffset to the end of the buffer.
    let vertex_offset = b.data[1];
    let src: Vec<u8> = if vertex_offset < buf_size {
        let n = buf_size
            .wrapping_sub(vertex_offset)
            .checked_div(VSIZE)
            .unwrap_or(0);
        crate::guest::bytes(
            &ctx.memory,
            base.wrapping_add(vertex_offset),
            n.wrapping_mul(VSIZE) as usize,
        )
        .map(|x| x.to_vec())
        .unwrap_or_default()
    } else {
        Vec::new()
    };
    let mut status = [
        b.data[6], b.data[7], b.data[8], b.data[9], b.data[10], b.data[11],
    ];
    let mut instr = base.wrapping_add(b.data[3]);
    loop {
        // D3DINSTRUCTION { bOpcode, bSize, wCount }.
        if instr.checked_add(4).is_none_or(|e| e > end) {
            log::warn!("d3dim: execute buffer {this:#x}: ran past its end without D3DOP_EXIT");
            break;
        }
        let current = instr;
        let (Some(op), Some(size), Some(count)) = (
            u8_at(ctx, instr),
            u8_at(ctx, instr.wrapping_add(1)),
            u16_at(ctx, instr.wrapping_add(2)),
        ) else {
            break;
        };
        let (size, count) = (size as u32, count as u32);
        instr = instr.wrapping_add(4);
        match op {
            OP_POINT => {
                // D3DPOINT { wCount, wFirst }: draws of the processed vertices.
                let dst = buffer(this).map_or(0, |x| x.dst);
                for i in 0..count {
                    let p = instr.wrapping_add(i.wrapping_mul(4));
                    let (Some(n), Some(first)) = (u16_at(ctx, p), u16_at(ctx, p.wrapping_add(2)))
                    else {
                        break;
                    };
                    if dst != 0 && n != 0 {
                        draw_dst(ctx, device, 1, dst, first as u32, n as u32);
                    }
                }
                instr = instr.wrapping_add(4u32.wrapping_mul(count));
            }
            OP_LINE | OP_TRIANGLE => {
                let per = if op == OP_LINE { 2 } else { 3 };
                if count == 0 {
                    continue;
                }
                let mut indices = Vec::with_capacity(count.wrapping_mul(per) as usize);
                for _ in 0..count {
                    // D3DLINE { v1, v2 }, D3DTRIANGLE { v1, v2, v3, wFlags }.
                    for k in 0..per {
                        indices
                            .push(u16_at(ctx, instr.wrapping_add(k.wrapping_mul(2))).unwrap_or(0));
                    }
                    instr = instr.wrapping_add(size);
                }
                let b = buffer(this).unwrap_or_default();
                if b.dst != 0 {
                    let prim = if op == OP_LINE { 2 } else { 4 };
                    let max = indices.iter().copied().max().unwrap_or(0) as u32;
                    draw_indexed(
                        ctx,
                        device,
                        prim,
                        b.dst,
                        max.saturating_add(1).min(b.dst_cap),
                        &indices,
                    );
                }
            }
            OP_MATRIXLOAD => {
                // Wine: "MATRIXLOAD-s" is only skipped.
                crate::faked::faked!("d3dim", "D3DOP_MATRIXLOAD: skipped (as Wine)");
                instr = instr.wrapping_add(count.wrapping_mul(size));
            }
            OP_MATRIXMULTIPLY => {
                for _ in 0..count {
                    // D3DMATRIXMULTIPLY { hDestMatrix, hSrcMatrix1, hSrcMatrix2 }.
                    if let Some([a, b1, c]) = rd_words::<3>(ctx, instr) {
                        match (
                            super::device::matrix(a),
                            super::device::matrix(b1),
                            super::device::matrix(c),
                        ) {
                            (Some(_), Some(mb), Some(mc)) => {
                                // Wine: multiply_matrix(a, c, b).
                                super::device::set_matrix(a, multiply_matrix(&mc, &mb));
                            }
                            _ => log::warn!(
                                "d3dim: D3DOP_MATRIXMULTIPLY: invalid matrix handle (Wine: ERR)"
                            ),
                        }
                    }
                    instr = instr.wrapping_add(size);
                }
            }
            OP_STATETRANSFORM => {
                for _ in 0..count {
                    // D3DSTATE { dtstTransformStateType, dwArg[0] }.
                    if let Some([ty, h]) = rd_words::<2>(ctx, instr) {
                        match super::device::matrix(h) {
                            Some(m) => {
                                set_transform_handle(ctx, device, ty, h, &m);
                            }
                            None => log::warn!(
                                "d3dim: D3DOP_STATETRANSFORM: invalid matrix handle {h:#x}"
                            ),
                        }
                    }
                    instr = instr.wrapping_add(size);
                }
            }
            OP_STATELIGHT => {
                for _ in 0..count {
                    if let Some([ty, v]) = rd_words::<2>(ctx, instr) {
                        if super::device::exec_set_light_state(ctx, device, ty, v) != D3D_OK {
                            log::warn!("d3dim: D3DOP_STATELIGHT {ty}: failed");
                        }
                    }
                    instr = instr.wrapping_add(size);
                }
            }
            OP_STATERENDER => {
                for _ in 0..count {
                    if let Some([ty, v]) = rd_words::<2>(ctx, instr) {
                        if super::device::exec_set_render_state(ctx, device, ty, v) != D3D_OK {
                            log::warn!("d3dim: D3DOP_STATERENDER {ty}: failed");
                        }
                    }
                    instr = instr.wrapping_add(size);
                }
            }
            OP_PROCESSVERTICES => {
                for _ in 0..count {
                    // D3DPROCESSVERTICES { dwFlags, wStart, wDest, dwCount, dwReserved }.
                    let flags = rd(ctx, instr).unwrap_or(0);
                    let start = u16_at(ctx, instr.wrapping_add(4)).unwrap_or(0) as u32;
                    let dest = u16_at(ctx, instr.wrapping_add(6)).unwrap_or(0) as u32;
                    let n = rd(ctx, instr.wrapping_add(8)).unwrap_or(0);
                    if flags & PV_UPDATEEXTENTS != 0 {
                        crate::faked::faked!(
                            "d3dim",
                            "D3DPROCESSVERTICES_UPDATEEXTENTS: not done (as Wine)"
                        );
                    }
                    if flags & PV_NOCOLOR != 0 {
                        crate::faked::faked!(
                            "d3dim",
                            "D3DPROCESSVERTICES_NOCOLOR: ignored (as Wine)"
                        );
                    }
                    super::vertex::process_vertices(
                        ctx,
                        this,
                        device,
                        flags & PV_OPMASK,
                        &src,
                        start,
                        dest,
                        n,
                    );
                    instr = instr.wrapping_add(size);
                }
            }
            OP_TEXTURELOAD => {
                for _ in 0..count {
                    // D3DTEXTURELOAD { hDestTexture, hSrcTexture }.
                    let words = rd_words::<2>(ctx, instr);
                    instr = instr.wrapping_add(size);
                    let Some([hd, hs]) = words else { continue };
                    let (Some(d), Some(s)) =
                        (super::texture::by_handle(hd), super::texture::by_handle(hs))
                    else {
                        log::warn!("d3dim: D3DOP_TEXTURELOAD: invalid texture handle");
                        continue;
                    };
                    super::texture::load_surfaces(ctx, d, s);
                }
            }
            OP_EXIT => break,
            OP_BRANCHFORWARD => {
                let mut jumped = false;
                for _ in 0..count {
                    // D3DBRANCH { dwMask, dwValue, bNegate, dwOffset }.
                    if let Some([mask, value, negate, offset]) = rd_words::<4>(ctx, instr) {
                        let hit = (status[1] & mask) == value;
                        if hit != (negate != 0) && offset != 0 {
                            instr = current.wrapping_add(offset);
                            jumped = true;
                            break;
                        }
                    }
                    instr = instr.wrapping_add(size);
                }
                let _ = jumped;
            }
            OP_SPAN => {
                crate::faked::faked!("d3dim", "D3DOP_SPAN: skipped (as Wine)");
                instr = instr.wrapping_add(count.wrapping_mul(size));
            }
            OP_SETSTATUS => {
                for _ in 0..count {
                    if let Some(s) = rd_words::<6>(ctx, instr) {
                        status = s;
                    }
                    instr = instr.wrapping_add(size);
                }
                if let Some(x) = lock().exec_buffers.get_mut(&this) {
                    for (o, v) in x.data.iter_mut().skip(6).zip(status) {
                        *o = v;
                    }
                }
            }
            other => {
                log::warn!(
                    "d3dim: execute buffer: unhandled opcode {other:#x} (Wine: ERR, skipped)"
                );
                instr = instr.wrapping_add(count.wrapping_mul(size));
            }
        }
    }
    D3D_OK
}

// provenance: wine-port dlls/ddraw/executebuffer.c d3d_execute_buffer_execute (LGPL-2.1-or-later)
/// D3DOP_STATETRANSFORM: the device follows the handle (Wine: device->world/view/proj, then
/// IDirect3DDevice3_SetTransform).
fn set_transform_handle(ctx: &mut Context, device: u32, ty: u32, h: u32, m: &[f32; 16]) {
    let _ = (ctx, m);
    super::device::exec_set_transform_handle(device, ty, h);
    if ty == 3 {
        // The projection goes through the legacy clip-space path, as SetTransform's.
        let mut st = lock();
        if let Some(d) = st.devices.get_mut(&device) {
            d.legacy_projection = *m;
            let proj = multiply_matrix(&d.legacy_clipspace, m);
            super::device::set_transform9(super::device::TS_PROJECTION, &proj);
        }
    }
}

fn draw_dst(ctx: &mut Context, device: u32, prim: u32, dst: u32, first: u32, n: u32) {
    super::device::draw_guest(
        ctx,
        device,
        prim,
        super::device::FVF_TLVERTEX,
        dst.wrapping_add(first.wrapping_mul(VSIZE)),
        n,
        None,
        0,
    );
}

fn draw_indexed(ctx: &mut Context, device: u32, prim: u32, dst: u32, nverts: u32, indices: &[u16]) {
    let at = heap_alloc(ctx, (indices.len() as u32).saturating_mul(2).max(4));
    let bytes: Vec<u8> = indices.iter().flat_map(|x| x.to_le_bytes()).collect();
    crate::guest::write_bytes(&mut ctx.memory, at, &bytes);
    super::device::draw_guest(
        ctx,
        device,
        prim,
        super::device::FVF_TLVERTEX,
        dst,
        nverts,
        Some((at, indices.len() as u32)),
        0,
    );
    heap_free(ctx, at);
}

/// IDirect3DExecuteBuffer: 10 methods.
pub mod IDirect3DExecuteBuffer {
    use super::*;

    com_methods!(
        "IDirect3DExecuteBuffer",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "Initialize",
            "Lock",
            "Unlock",
            "SetExecuteData",
            "GetExecuteData",
            "Validate",
            "Optimize",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    // provenance: wine-port dlls/ddraw/executebuffer.c d3d_execute_buffer_QueryInterface (LGPL-2.1-or-later)
    /// Wine: d3d_execute_buffer_QueryInterface: IDirect3DExecuteBuffer and IUnknown are itself.
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DExecuteBuffer::QueryInterface");
        match guid_name_at(ctx, riid) {
            Some("IID_IDirect3DExecuteBuffer" | "IID_IUnknown") if is_buffer(this) => {
                AddRef(ctx, this);
                out_ptr(ctx, ppvObject, this);
                D3D_OK
            }
            _ => {
                crate::faked::qi_refused(&ctx.memory, "d3dim", "IDirect3DExecuteBuffer", riid);
                out_ptr(ctx, ppvObject, 0);
                E_NOINTERFACE
            }
        }
    }

    /// Wine: dlls/ddraw/executebuffer.c d3d_execute_buffer_AddRef.
    #[win32_derive::dllexport]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DExecuteBuffer::AddRef");
        let mut st = lock();
        let Some(b) = st.exec_buffers.get_mut(&this) else {
            return 0;
        };
        b.refs = b.refs.saturating_add(1);
        b.refs
    }

    // provenance: wine-port dlls/ddraw/executebuffer.c d3d_execute_buffer_Release (LGPL-2.1-or-later)
    /// Wine: d3d_execute_buffer_Release: at 0 the data it allocated goes with it.
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DExecuteBuffer::Release");
        let gone = {
            let mut st = lock();
            let Some(b) = st.exec_buffers.get_mut(&this) else {
                return 0;
            };
            b.refs = b.refs.saturating_sub(1);
            if b.refs > 0 {
                return b.refs;
            }
            st.objs.remove(&this);
            st.exec_buffers.remove(&this)
        };
        if let Some(b) = gone {
            if b.own_data && b.desc[4] != 0 {
                heap_free(ctx, b.desc[4]);
            }
            if b.dst != 0 {
                heap_free(ctx, b.dst);
            }
        }
        heap_free(ctx, this);
        0
    }

    // provenance: wine-port dlls/ddraw/executebuffer.c d3d_execute_buffer_Initialize (LGPL-2.1-or-later)
    /// Wine: d3d_execute_buffer_Initialize: D3D_OK.
    #[win32_derive::dllexport]
    pub fn Initialize(_ctx: &mut Context, this: u32, _device: u32, _desc: u32) -> u32 {
        note("IDirect3DExecuteBuffer::Initialize");
        if !is_buffer(this) {
            return DDERR_INVALIDPARAMS;
        }
        D3D_OK
    }

    // provenance: wine-port dlls/ddraw/executebuffer.c d3d_execute_buffer_Lock (LGPL-2.1-or-later)
    /// Wine: d3d_execute_buffer_Lock: dwSize bytes of the description (lpData, the buffer).
    #[win32_derive::dllexport]
    pub fn Lock(ctx: &mut Context, this: u32, desc: u32) -> u32 {
        note("IDirect3DExecuteBuffer::Lock");
        let Some(b) = buffer(this) else {
            return DDERR_INVALIDPARAMS;
        };
        let Some(size) = rd(ctx, desc) else {
            crate::guest::bad_pointer("IDirect3DExecuteBuffer::Lock", desc);
            return DDERR_INVALIDPARAMS;
        };
        let mut d = b.desc;
        d[0] = size;
        wr_by_size(ctx, desc, &d, size);
        // dwSize stays the caller's (Wine's memcpy copies the stored one: the same value).
        D3D_OK
    }

    // provenance: wine-port dlls/ddraw/executebuffer.c d3d_execute_buffer_Unlock (LGPL-2.1-or-later)
    /// Wine: d3d_execute_buffer_Unlock: D3D_OK.
    #[win32_derive::dllexport]
    pub fn Unlock(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DExecuteBuffer::Unlock");
        if !is_buffer(this) {
            return DDERR_INVALIDPARAMS;
        }
        D3D_OK
    }

    // provenance: wine-port dlls/ddraw/executebuffer.c d3d_execute_buffer_SetExecuteData (LGPL-2.1-or-later)
    /// Wine: d3d_execute_buffer_SetExecuteData: a D3DEXECUTEDATA of exactly its size.
    #[win32_derive::dllexport]
    pub fn SetExecuteData(ctx: &mut Context, this: u32, data: u32) -> u32 {
        note("IDirect3DExecuteBuffer::SetExecuteData");
        let Some(d) = rd_words::<12>(ctx, data) else {
            crate::guest::bad_pointer("IDirect3DExecuteBuffer::SetExecuteData", data);
            return DDERR_INVALIDPARAMS;
        };
        if d[0] != 48 {
            return DDERR_INVALIDPARAMS;
        }
        match lock().exec_buffers.get_mut(&this) {
            Some(b) => {
                b.data = d;
                D3D_OK
            }
            None => DDERR_INVALIDPARAMS,
        }
    }

    // provenance: wine-port dlls/ddraw/executebuffer.c d3d_execute_buffer_GetExecuteData (LGPL-2.1-or-later)
    /// Wine: d3d_execute_buffer_GetExecuteData: the whole D3DEXECUTEDATA.
    #[win32_derive::dllexport]
    pub fn GetExecuteData(ctx: &mut Context, this: u32, data: u32) -> u32 {
        note("IDirect3DExecuteBuffer::GetExecuteData");
        let Some(b) = buffer(this) else {
            return DDERR_INVALIDPARAMS;
        };
        if !wr_words(ctx, data, &b.data) {
            crate::guest::bad_pointer("IDirect3DExecuteBuffer::GetExecuteData", data);
            return DDERR_INVALIDPARAMS;
        }
        D3D_OK
    }

    // provenance: wine-port dlls/ddraw/executebuffer.c d3d_execute_buffer_Validate (LGPL-2.1-or-later)
    /// Wine: d3d_execute_buffer_Validate: DDERR_UNSUPPORTED.
    #[win32_derive::dllexport]
    pub fn Validate(
        _ctx: &mut Context,
        this: u32,
        _offset: u32,
        _cb: u32,
        _context: u32,
        _reserved: u32,
    ) -> u32 {
        note("IDirect3DExecuteBuffer::Validate");
        let _ = is_buffer(this);
        DDERR_UNSUPPORTED
    }

    // provenance: wine-port dlls/ddraw/executebuffer.c d3d_execute_buffer_Optimize (LGPL-2.1-or-later)
    /// Wine: d3d_execute_buffer_Optimize: DDERR_UNSUPPORTED.
    #[win32_derive::dllexport]
    pub fn Optimize(_ctx: &mut Context, this: u32, _reserved: u32) -> u32 {
        note("IDirect3DExecuteBuffer::Optimize");
        let _ = is_buffer(this);
        DDERR_UNSUPPORTED
    }
}
