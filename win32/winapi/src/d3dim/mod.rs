// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/ddraw/main.c dlls/ddraw/utils.c include/d3d.h include/ddraw.h: the handle table, multiply_matrix, the HRESULT values (wine-data), the object structs (LGPL-2.1-or-later)
// A port of Wine 12.0-rc1 code (see NOTICE and doc/LICENSING.md):
// dlls/ddraw/main.c:
//   Copyright 1997-1999 Marcus Meissner
//   Copyright 1998 Lionel Ulmer
//   Copyright 2000-2001 TransGaming Technologies Inc.
//   Copyright 2006 Stefan Dösinger
//   Copyright 2008 Denver Gingerich
// dlls/ddraw/utils.c:
//   Copyright (c) 1997-2000 Marcus Meissner
//   Copyright (c) 1998 Lionel Ulmer
//   Copyright (c) 2000 TransGaming Technologies Inc.
//   Copyright (c) 2006 Stefan Dösinger
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.

//! Direct3D 3, 5 and 6 immediate mode: IDirect3D, IDirect3D2 and IDirect3D3, IDirect3DDevice
//! (execute buffers), IDirect3DDevice2 (DrawPrimitive) and IDirect3DDevice3 (FVF, texture
//! stages, vertex buffers), IDirect3DViewport,
//! IDirect3DMaterial(2), IDirect3DLight, IDirect3DTexture(2) and IDirect3DExecuteBuffer, on the
//! DirectDraw of `crate::ddraw` (the module games bind ddraw.dll to) and drawn by the Direct3D 9
//! device (`crate::d3d9`, GL natively and WebGL 2 in the browser) through the d3d6 front's
//! surface helpers.
//!
//! The model is Wine 12.0-rc1's dlls/ddraw (LGPL; read, not linked), function by function:
//! - ddraw.c: IDirect3D/IDirect3D2 are interfaces of the DirectDraw object (their references
//!   count on IDirectDraw), d3d1_/d3d2_ EnumDevices, FindDevice, CreateLight, CreateMaterial,
//!   CreateViewport, CreateDevice; ddraw_get_d3dcaps and ddraw_d3dcaps1_from_7 for the caps.
//! - device.c: one d3d_device with IDirect3DDevice, IDirect3DDevice2 and IDirect3DDevice3
//!   interfaces (the version's and the older ones); version 1 devices are aggregated by their
//!   surface (QueryInterface with IID_IDirect3DHALDevice or IID_IDirect3DRGBDevice on a surface
//!   makes one), version 2 ones are made by IDirect3D2::CreateDevice, version 3 ones by
//!   IDirect3D3::CreateDevice. The interfaces share the device's state, as Wine's do.
//! - viewport.c, material.c, light.c: one object each, the handle tables (ddraw_allocate_handle)
//!   for materials, matrices and textures as Wine keeps them (global, index + 1).
//! - surface.c: IDirect3DTexture/IDirect3DTexture2 are interfaces of the surface.
//! - executebuffer.c: d3d_execute_buffer_execute (execbuf.rs).
//!
//! Pixels: a ddraw surface keeps its pixels in guest memory (ddraw::Surface::pixels). A surface
//! Direct3D draws into, samples or depth-tests with gets a GPU copy (a d3d6 "mirror" surface, a
//! d3d9 object), and `bridge` keeps track of which copy is current, as wined3d's texture
//! locations do (WINED3D_LOCATION_SYSMEM / TEXTURE_RGB / DRAWABLE, dlls/wined3d/texture.c
//! wined3d_texture_load_location): GL is read back only when the program reads a surface GL drew
//! into, and the guest copy is uploaded only when the program wrote it since.
//!
//! The methods are dynamic exports of the pseudo-DLL "d3dim" (a layout opts in with "dynamic
//! d3dim"), so ddraw's and d3d6's importers keep their builtin numbering.

#![allow(non_snake_case)]

pub mod bridge;
mod caps;
mod d3d;
mod device;
mod devstate;
pub(crate) use caps::enum_z_formats;
#[cfg(test)]
pub(crate) use device::float_color_key;
pub mod execbuf;
mod light;
mod material;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_find_device3;
#[cfg(test)]
mod tests_material_handles;
#[cfg(test)]
mod tests_settexture_alphaop;
#[cfg(test)]
mod tests_vertex_buffer;
mod texture;
mod vertex;
mod viewport;

pub use d3d::{IDirect3D, IDirect3D2, IDirect3D3};
pub use device::{IDirect3DDevice, IDirect3DDevice2, IDirect3DDevice3};
pub use execbuf::IDirect3DExecuteBuffer;
pub use light::IDirect3DLight;
pub use material::{IDirect3DMaterial, IDirect3DMaterial2, IDirect3DMaterial3};
pub use texture::{IDirect3DTexture, IDirect3DTexture2};
pub use viewport::IDirect3DViewport3;

use std::collections::HashMap;

use runtime::Context;

use crate::locked_state::LockedState;

pub const DLL: &str = "d3dim";

// HRESULTs (Wine include/ddraw.h, d3d.h).
pub const D3D_OK: u32 = 0;
pub const DDERR_INVALIDPARAMS: u32 = 0x8007_0057;
pub const DDERR_INVALIDCAPS: u32 = 0x8876_0064;
pub const DDERR_INVALIDPIXELFORMAT: u32 = 0x8876_0091;
pub const DDERR_UNSUPPORTED: u32 = 0x8000_4001;
pub const DDERR_OUTOFMEMORY: u32 = 0x8007_000e;
pub const DDERR_NOTFOUND: u32 = 0x8876_00ff;
pub const DDERR_ALREADYINITIALIZED: u32 = 0x8876_0005;
pub const DDERR_NOPALETTEATTACHED: u32 = 0x8876_023c;
pub const DDERR_INVALIDOBJECT: u32 = 0x8876_0082;
pub const E_NOINTERFACE: u32 = 0x8000_4002;
pub const E_INVALIDARG: u32 = 0x8007_0057;
pub const CLASS_E_NOAGGREGATION: u32 = 0x8004_0110;
pub const D3DERR_VIEWPORTDATANOTSET: u32 = 0x8876_0305;
pub const D3DERR_VIEWPORTHASNODEVICE: u32 = 0x8876_0306;
pub const D3DERR_LIGHTHASVIEWPORT: u32 = 0x8876_02ef;
pub const D3DERR_SURFACENOTINVIDMEM: u32 = 0x8876_02eb;
/// D3DERR_VERTEXBUFFERLOCKED (MAKE_DDHRESULT(2062)).
pub const D3DERR_VERTEXBUFFERLOCKED: u32 = 0x8876_080e;
/// D3DERR_TOOMANYVERTICES (MAKE_DDHRESULT(2085)).
pub const D3DERR_TOOMANYVERTICES: u32 = 0x8876_0825;
pub const D3DERR_TEXTURE_LOAD_FAILED: u32 = 0x8876_02d5;
pub const D3DERR_SCENE_IN_SCENE: u32 = 0x8876_02f8;
pub const D3DERR_SCENE_NOT_IN_SCENE: u32 = 0x8876_02f9;
pub const D3DERR_INBEGIN: u32 = 0x8876_0302;
pub const D3DERR_NOTINBEGIN: u32 = 0x8876_0303;
pub const D3DERR_EXECUTE_LOCKED: u32 = 0x8876_02ca;
pub const D3DERR_EXECUTE_NOT_LOCKED: u32 = 0x8876_02cb;
pub const D3DERR_EXECUTE_CREATE_FAILED: u32 = 0x8876_02c6;
pub const D3DERR_NOCURRENTVIEWPORT: u32 = 0x8876_0307;
pub const D3DERR_INVALIDPRIMITIVETYPE: u32 = 0x8876_02e0;
pub const D3DERR_INVALIDVERTEXTYPE: u32 = 0x8876_02e1;
pub const D3DERR_MATRIX_CREATE_FAILED: u32 = 0x8876_02da;

/// D3DCOLORMODEL.
pub const D3DCOLOR_MONO: u32 = 1;
pub const D3DCOLOR_RGB: u32 = 2;

// DDSCAPS.
pub const DDSCAPS_TEXTURE: u32 = 0x1000;
pub const DDSCAPS_3DDEVICE: u32 = 0x2000;
pub const DDSCAPS_VIDEOMEMORY: u32 = 0x4000;
pub const DDSCAPS_ZBUFFER: u32 = 0x2_0000;
pub const DDSCAPS_MIPMAP: u32 = 0x40_0000;
pub const DDSCAPS_PRIMARYSURFACE: u32 = 0x200;
pub const DDSCAPS_ALLOCONLOAD: u32 = 0x400_0000;
pub const DDPF_PALETTEINDEXED8: u32 = 0x20;
pub const DDPF_FOURCC: u32 = 4;

// ---- Guest memory (every read and write goes through crate::guest) ----

pub(crate) fn rd(ctx: &Context, addr: u32) -> Option<u32> {
    let b = crate::guest::bytes(&ctx.memory, addr, 4)?;
    Some(u32::from_le_bytes(<[u8; 4]>::try_from(b).ok()?))
}

pub(crate) fn wr(ctx: &mut Context, addr: u32, v: u32) -> bool {
    crate::guest::write_bytes(&mut ctx.memory, addr, &v.to_le_bytes())
}

/// `N` dwords at `addr`.
pub(crate) fn rd_words<const N: usize>(ctx: &Context, addr: u32) -> Option<[u32; N]> {
    let b = crate::guest::bytes(&ctx.memory, addr, N.checked_mul(4)?)?;
    let mut out = [0u32; N];
    for (o, c) in out.iter_mut().zip(b.chunks_exact(4)) {
        *o = u32::from_le_bytes(c.try_into().unwrap_or_default());
    }
    Some(out)
}

pub(crate) fn wr_words(ctx: &mut Context, addr: u32, words: &[u32]) -> bool {
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    crate::guest::write_bytes(&mut ctx.memory, addr, &bytes)
}

/// Write the first `size` bytes of `words` to `addr` (Wine's memcpy(dst, src, dst->dwSize)).
pub(crate) fn wr_by_size(ctx: &mut Context, addr: u32, words: &[u32], size: u32) -> bool {
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let n = (size as usize).min(bytes.len());
    match bytes.get(..n) {
        Some(b) => crate::guest::write_bytes(&mut ctx.memory, addr, b),
        None => false,
    }
}

/// An out-pointer: *pp = v, when pp is not NULL.
pub(crate) fn out_ptr(ctx: &mut Context, pp: u32, v: u32) {
    if pp != 0 && !wr(ctx, pp, v) {
        crate::guest::bad_pointer("d3dim out pointer", pp);
    }
}

pub(crate) fn guid_at(ctx: &Context, riid: u32) -> Option<[u8; 16]> {
    if riid == 0 {
        return None;
    }
    crate::guest::bytes(&ctx.memory, riid, 16).and_then(|b| <[u8; 16]>::try_from(b).ok())
}

/// The name (iids.rs, Wine's include/ GUIDs) of the GUID at `riid`.
pub(crate) fn guid_name_at(ctx: &Context, riid: u32) -> Option<&'static str> {
    guid_at(ctx, riid).and_then(|g| crate::faked::guid_name(&g))
}

/// The GUID named `name` in iids.rs.
pub(crate) fn guid(name: &str) -> [u8; 16] {
    crate::iids::KNOWN
        .iter()
        .find(|(n, _, _)| *n == name)
        .map_or([0; 16], |(_, g, _)| *g)
}

/// IID_D3DDEVICE_WineD3D (Wine: dlls/ddraw/device.c), what FindDevice answers with.
pub const IID_D3DDEVICE_WINED3D: [u8; 16] = [
    0x43, 0x2d, 0xf7, 0xae, 0x9a, 0xb0, 0x7b, 0x4b, 0xb7, 0x98, 0xc6, 0x8a, 0x77, 0x2d, 0x72, 0x2a,
];

pub(crate) fn heap_alloc(ctx: &mut Context, size: u32) -> u32 {
    let a = crate::kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, size.max(4));
    if let Some(b) = crate::guest::bytes_mut(&mut ctx.memory, a, size.max(4) as usize) {
        b.fill(0);
    }
    a
}

/// `heap_alloc`, or None when the process heap can't give `size` bytes (a guest-sized request
/// that must not panic the host: draw_host's packed vertices and indices).
pub(crate) fn try_heap_alloc(ctx: &mut Context, size: u32) -> Option<u32> {
    let a = crate::kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, size.max(4))?;
    if let Some(b) = crate::guest::bytes_mut(&mut ctx.memory, a, size.max(4) as usize) {
        b.fill(0);
    }
    Some(a)
}

pub(crate) fn heap_free(ctx: &mut Context, addr: u32) {
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, addr);
}

pub(crate) fn note(name: &'static str) {
    crate::com::note(name);
}

/// A new COM object of interface `methods` (one of this module's), or None when the program's
/// layout has no "dynamic d3dim" (logged as a faked class by try_new_object).
pub(crate) fn new_iface(ctx: &mut Context, vtable: *mut u32, methods: &[&str]) -> Option<u32> {
    crate::com::try_new_object_ptr(ctx, DLL, vtable, methods).ok()
}

// ---- Objects ----

/// What an interface pointer of this module is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Obj {
    /// IDirect3D (1), IDirect3D2 (2) or IDirect3D3 (3) of the DirectDraw object whose
    /// IDirectDraw interface is the second field.
    D3d(u32, u32),
    /// A device (its id) through IDirect3DDevice (1), IDirect3DDevice2 (2) or IDirect3DDevice3 (3).
    Device(u32, u32),
    /// A viewport (its id; one interface serves IDirect3DViewport, 2 and 3 as in Wine).
    Viewport(u32),
    /// A material (its id) through IDirect3DMaterial (1), 2 or 3.
    Material(u32, u32),
    Light(u32),
    /// A ddraw surface (its creation interface, ddraw::Surface::addr) through IDirect3DTexture
    /// (1) or IDirect3DTexture2 (2).
    Texture(u32, u32),
    ExecuteBuffer(u32),
}

// provenance: wine-port dlls/ddraw/ddraw_private.h struct d3d_device (LGPL-2.1-or-later)
/// A device (Wine: struct d3d_device).
#[derive(Debug, Clone, Default)]
pub struct Device {
    pub version: u32,
    /// IDirect3DDevice, IDirect3DDevice2 and IDirect3DDevice3 interface pointers (0 when the
    /// version has none: Wine answers IDirect3DDevice2 for versions 2+, IDirect3DDevice3 for 3).
    pub iface1: u32,
    pub iface2: u32,
    pub iface3: u32,
    /// The inner object's references (Wine: device->ref).
    pub refs: u32,
    /// Version 1: the surface aggregating the device (Wine: outer_unknown), whose references
    /// AddRef/Release count on. 0: the device's own count.
    pub outer: u32,
    /// The IDirectDraw interface of the DirectDraw object whose IDirect3D made the device (0:
    /// a version 1 device, made by a surface: the live DirectDraw object's).
    pub ddraw: u32,
    /// The render target (ddraw::Surface::addr) and the interface it was given as (rt_iface,
    /// referenced for versions 2+).
    pub target: u32,
    pub rt_iface: u32,
    /// Its Z-buffer (attached to the render target), 0 without one.
    pub target_ds: u32,
    /// HAL device: its render target has to be in video memory.
    pub hardware: bool,
    /// The viewports added (Wine: viewport_list, list_add_head order) and the current one.
    pub viewports: Vec<u32>,
    pub current_viewport: u32,
    /// D3DLIGHTSTATE_MATERIAL's handle.
    pub material: u32,
    /// Wine: legacyTextureBlending, texture_map_blend.
    pub legacy_blending: bool,
    pub texture_map_blend: u32,
    /// The program's projection, and the viewport's clip-space transform applied on top of it
    /// (Wine: legacy_projection, legacy_clipspace; viewport.c update_clip_space).
    pub legacy_projection: [f32; 16],
    pub legacy_clipspace: [f32; 16],
    /// IDirect3DDevice's matrix handles for the world, view and projection transforms
    /// (D3DOP_STATETRANSFORM; Wine: device->world, view, proj).
    pub world: u32,
    pub view: u32,
    pub proj: u32,
    /// Between BeginScene and EndScene.
    pub in_scene: bool,
    /// Begin/BeginIndexed .. End: the primitive, vertex type, and what Vertex/Index gave.
    pub begin: Option<Begin>,
    /// The textures bound per stage (ddraw surface addr), for the bridge.
    pub textures: [u32; 8],
    /// D3DRENDERSTATE_TEXTUREHANDLE's value as set (GetRenderState answers the bound
    /// texture's handle, as Wine does).
    pub texture_handle: u32,
    /// The last D3DCLIPSTATUS set (SetClipStatus), returned by GetClipStatus with the extents.
    pub clip_status: [u32; 6],
}

// provenance: wine-port dlls/ddraw/ddraw_private.h struct d3d_device (primitive state) (LGPL-2.1-or-later)
/// An open Begin/End primitive (Wine: device->primitive_type, vertex_type, sysmem buffer).
#[derive(Debug, Clone, Default)]
pub struct Begin {
    pub prim: u32,
    pub vertex_type: u32,
    pub fvf: u32,
    pub stride: u32,
    pub flags: u32,
    pub vertices: Vec<u8>,
    pub indexed: bool,
    pub indices: Vec<u16>,
}

// provenance: wine-port dlls/ddraw/ddraw_private.h struct d3d_viewport (LGPL-2.1-or-later)
/// A viewport (Wine: struct d3d_viewport).
#[derive(Debug, Clone, Default)]
pub struct Viewport {
    pub refs: u32,
    pub active_device: u32,
    /// 0: none set, 1: D3DVIEWPORT, 2: D3DVIEWPORT2 (Wine: DDRAW_VIEWPORT_VERSION_*).
    pub version: u32,
    pub vp1: [u32; 11],
    pub vp2: [u32; 11],
    /// The background material (id), 0 for none.
    pub background: u32,
    /// The lights added (ids, in order), and the active light slots (Wine: map_lights).
    pub lights: Vec<u32>,
    pub map_lights: u32,
    pub active_lights_count: u32,
}

// provenance: wine-port dlls/ddraw/ddraw_private.h struct d3d_material (LGPL-2.1-or-later)
/// A material (Wine: struct d3d_material): D3DMATERIAL (20 dwords) and its handle.
#[derive(Debug, Clone, Default)]
pub struct Material {
    pub refs: u32,
    pub mat: [u32; 20],
    /// The first handle given out (GetBackground answers it).
    pub handle: u32,
    /// Every handle given out, one per device (device id, or the pointer GetHandle got when it
    /// names no d3dim device): Windows answers each device its own handle (ddraw1.c:16650,
    /// ddraw2.c:16883, todo_wine there: Wine keeps one handle per material).
    pub device_handles: Vec<(u32, u32)>,
    /// Its IDirect3DMaterial, 2 and 3 interface pointers.
    pub ifaces: [u32; 3],
}

// provenance: wine-port dlls/ddraw/ddraw_private.h struct d3d_light (LGPL-2.1-or-later)
/// A light (Wine: struct d3d_light): D3DLIGHT2 as set, and the D3DLIGHT7 it maps to.
#[derive(Debug, Clone, Default)]
pub struct Light {
    pub refs: u32,
    pub light: [u32; 20],
    pub light7: [u32; 26],
    pub active_viewport: u32,
    pub active_light_index: u32,
}

// provenance: wine-port dlls/ddraw/ddraw_private.h struct ddraw_handle_entry (LGPL-2.1-or-later)
/// What a handle (Wine: struct ddraw_handle_entry) refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handle {
    Free(u32),
    /// A texture: the ddraw surface (addr).
    Surface(u32),
    Material(u32),
    /// A matrix (index into State::matrices).
    Matrix(u32),
}

#[derive(Default)]
pub struct State {
    /// IDirect3D, IDirect3D2 and IDirect3D3 interface pointers of each DirectDraw object (by
    /// its IDirectDraw interface): Wine's are interfaces of the ddraw object, one set each.
    pub d3d_of: HashMap<u32, [u32; 3]>,
    pub objs: HashMap<u32, Obj>,
    pub devices: HashMap<u32, Device>,
    pub viewports: HashMap<u32, Viewport>,
    pub materials: HashMap<u32, Material>,
    pub lights: HashMap<u32, Light>,
    pub exec_buffers: HashMap<u32, execbuf::ExecBuffer>,
    /// Surfaces' IDirect3DTexture/2 interface pointers (by surface addr), and their handles.
    pub tex_ifaces: HashMap<u32, [u32; 2]>,
    pub tex_handles: HashMap<u32, u32>,
    /// Version 1 devices, by the surface aggregating them (Wine: surface->device1).
    pub surface_device: HashMap<u32, u32>,
    /// The global handle table (Wine: global_handle_table, ddraw_allocate_handle): handles are
    /// index + 1; freed entries are reused last-freed first.
    pub handles: Vec<Handle>,
    pub free_handle: Option<u32>,
    pub matrices: HashMap<u32, [f32; 16]>,
    pub next_matrix: u32,
    /// The device whose state the d3d9 device holds now (one d3d9 device serves every legacy
    /// device in the process, as d3d6's front does; issue 537 tracks per-device d3d9 state).
    pub applied: u32,
    /// The device whose render, stage and sampler states, transforms, material, lights and
    /// viewport the d3d9 device holds now, and every other device's, parked (devstate.rs; Wine
    /// keeps a state block per device).
    pub state_owner: u32,
    pub parked: HashMap<u32, devstate::DevState>,
}

static STATE: std::sync::Mutex<Option<State>> = std::sync::Mutex::new(None);

pub fn lock() -> LockedState<State> {
    LockedState::from_or_init_ranked(
        &STATE,
        crate::gil::lock_audit::D3DIM,
        "d3dim::STATE",
        Default::default,
    )
}

pub(crate) fn obj(this: u32) -> Option<Obj> {
    lock().objs.get(&this).copied()
}

// provenance: wine-port dlls/ddraw/main.c ddraw_allocate_handle (LGPL-2.1-or-later)
/// Wine: ddraw_allocate_handle (dlls/ddraw/main.c): reuse the last freed entry, else grow.
/// Returns the handle (index + 1).
pub(crate) fn alloc_handle(st: &mut State, h: Handle) -> u32 {
    if let Some(idx) = st.free_handle {
        let next = match st.handles.get(idx as usize) {
            Some(Handle::Free(n)) => *n,
            _ => 0,
        };
        st.free_handle = next.checked_sub(1);
        if let Some(e) = st.handles.get_mut(idx as usize) {
            *e = h;
        }
        return idx.saturating_add(1);
    }
    st.handles.push(h);
    st.handles.len() as u32
}

// provenance: wine-port dlls/ddraw/main.c ddraw_free_handle (LGPL-2.1-or-later)
/// Wine: ddraw_free_handle: the entry, if it is a live one of the same kind.
pub(crate) fn free_handle(
    st: &mut State,
    handle: u32,
    kind: fn(&Handle) -> bool,
) -> Option<Handle> {
    let idx = handle.checked_sub(1)?;
    let e = *st.handles.get(idx as usize)?;
    if !kind(&e) {
        return None;
    }
    // The free list links by index + 1 (0 ends it).
    let next = st.free_handle.map_or(0, |i| i.saturating_add(1));
    if let Some(slot) = st.handles.get_mut(idx as usize) {
        *slot = Handle::Free(next);
    }
    st.free_handle = Some(idx);
    Some(e)
}

// provenance: wine-port dlls/ddraw/main.c ddraw_get_object (LGPL-2.1-or-later)
/// Wine: ddraw_get_object.
pub(crate) fn get_handle(st: &State, handle: u32) -> Option<Handle> {
    let idx = handle.checked_sub(1)?;
    st.handles
        .get(idx as usize)
        .copied()
        .filter(|h| !matches!(h, Handle::Free(_)))
}

pub(crate) const IDENTITY: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

// provenance: wine-port dlls/ddraw/utils.c multiply_matrix (LGPL-2.1-or-later)
/// Wine: multiply_matrix (dlls/ddraw/utils.c), with its argument order: dst._ij = sum_k
/// Row `r`, column `c` of a 4x4 matrix (0-based) as an index of its 16 floats.
pub(crate) fn ix(r: usize, c: usize) -> usize {
    r.wrapping_mul(4).wrapping_add(c)
}

/// src1._kj * src2._ik, i.e. src2 x src1 in D3D's row-vector terms (so
/// multiply_matrix(view, world) is world x view).
pub(crate) fn multiply_matrix(src1: &[f32; 16], src2: &[f32; 16]) -> [f32; 16] {
    let mut out = [0f32; 16];
    let at = |m: &[f32; 16], r: usize, c: usize| m.get(ix(r, c)).copied().unwrap_or(0.0);
    for i in 0..4 {
        for j in 0..4 {
            let mut s = 0f32;
            for k in 0..4 {
                s += at(src2, i, k) * at(src1, k, j);
            }
            if let Some(o) = out.get_mut(ix(i, j)) {
                *o = s;
            }
        }
    }
    out
}

/// A D3DVALUE color as D3DCOLOR (Wine's D3DRGBA: each channel * 255, clamped by the cast).
pub(crate) fn d3drgba(r: f32, g: f32, b: f32, a: f32) -> u32 {
    let c = |v: f32| ((v * 255.0) as i32).clamp(0, 255) as u32;
    c(a) << 24 | c(r) << 16 | c(g) << 8 | c(b)
}
