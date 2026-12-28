// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// The functions vdecl_convert_fvf and clip_and_viewport_vertex (plus reset_states,
// get_private_data, out_blob, Query::GetData) follow Wine; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/d3d9/vertexdeclaration.c:
//   Copyright 2002-2003 Raphael Junqueira
// Wine 12.0-rc1 dlls/wined3d/device.c:
//   Copyright 2002 Lionel Ulmer
//   Copyright 2002-2005 Jason Edmeades
//   Copyright 2003-2004 Raphael Junqueira
//   Copyright 2004 Christian Costa
//   Copyright 2005 Oliver Stieber
//   Copyright 2006-2008 Stefan Dösinger for CodeWeavers
//   Copyright 2006-2008 Henri Verbeet
//   Copyright 2007 Andrew Riedi
//   Copyright 2009-2011 Henri Verbeet for CodeWeavers
//   Copyright 2016, 2018 Józef Kucia for CodeWeavers
//   Copyright 2020 Zebediah Figura
// The parts derived from Wine are under the GNU Lesser General Public License,
// version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

//! Direct3D 9: the device front end. It keeps Direct3D's state and resources and hands
//! drawing to the GL backend (backend.rs: GLES 3 natively, WebGL2 in the browser, on
//! opengl32's renderer). Semantics follow Wine's d3d9/wined3d (LGPL; read, not linked).
//!
//! - Interface layouts and argument counts are generated from Wine's include/d3d9.h
//!   (deusex-web hitmanbm/gen_com.py); methods written by hand are the ones a game was seen to
//!   need. The rest log their calls and return S_OK (state setters) or E_NOTIMPL.
//! - Resources are real objects: textures have their levels as surfaces, and Lock/LockRect hand
//!   out guest memory of the right size and pitch (allocated on first lock); a lock marks the
//!   surface for upload at its next use. Render targets and depth buffers live in GL (a lock
//!   reads them back).
//! - State (render, sampler and texture stage states, transforms, constants, lights) starts at
//!   Direct3D's defaults and is read by the backend at each draw.
//! - Fixed-function drawing becomes generated GLSL (ffp.rs); vs/ps bytecode is translated
//!   (shader.rs parses, glsl.rs writes GLSL ES 3.00).
//! - Every method call is counted (`com::note`). THESEUS_D3D9_TRACE=<frame> logs two frames'
//!   calls (<from>-<to>: frames from..=to); with THESEUS_D3D9_RTDUMP=<dir> each of their
//!   operations' target is saved;
//!   THESEUS_D3D9_DUMP=<dir> saves shader bytecode, THESEUS_D3D9_TEXDUMP=<dir> uploaded textures.
//!
//! Programs reach the methods through the "d3d9" dynamic exports (lib.rs DYNAMIC_EXPORTS).

// `backend` dispatches to the GL backend (backend.rs) or the WebGPU one (wgpu/): gfx.rs.
#[path = "gfx.rs"]
pub(crate) mod backend;
mod ffp;
mod ffp_wgsl;
#[allow(dead_code)]
pub(crate) mod format;
pub(crate) use format::fmt;
pub(crate) mod cs;
#[path = "backend.rs"]
mod glbackend;
pub mod pacing;
pub(crate) mod replica;
// glsl, shader, wgsl and gltest are pub for win32/winapi_d3dx9's tests of d3dx9 effects' shaders
// (its d3d9_effect_tests.rs; deusex-web traces/winsplit/DESIGN.md).
pub mod glsl;
#[cfg(all(any(test, feature = "test-util"), not(target_family = "wasm")))]
// (Its helpers for the core's own tests are unused in the test-util build.)
#[cfg_attr(not(test), allow(dead_code, unused_imports))]
pub mod gltest;
#[cfg(all(test, not(target_family = "wasm")))]
mod gltest_color_key;
mod pipeline;
#[allow(dead_code)]
pub mod shader;
pub mod stateblock;
pub(crate) mod timing;
use stateblock::StateBlock;
#[cfg(test)]
mod tests_trace_on;
pub mod trace_on;
mod wgpu;
pub mod wgsl;

use crate::fxhash::FxHashMap as HashMap;
use std::sync::Mutex;

use runtime::Context;

use crate::{
    com::{self, com_methods, note},
    kernel32,
    locked_state::LockedState,
};

const DLL: &str = "d3d9";

pub const S_OK: u32 = 0;
pub const S_FALSE: u32 = 1;
pub const E_NOTIMPL: u32 = 0x8000_4001;
pub const E_NOINTERFACE: u32 = 0x8000_4002;
pub const D3DERR_NOTFOUND: u32 = 0x8876_0866;
pub const D3DERR_NOTAVAILABLE: u32 = 0x8876_086A;
pub const D3DERR_INVALIDCALL: u32 = 0x8876_086C;
pub const D3DERR_DEVICELOST: u32 = 0x8876_0868;
pub const D3DERR_DEVICENOTRESET: u32 = 0x8876_0869;

// D3DFORMAT values used here (d3d9types.h).
pub const D3DFMT_UNKNOWN: u32 = 0;
pub const D3DFMT_A8R8G8B8: u32 = 21;
pub const D3DFMT_X8R8G8B8: u32 = 22;
pub const D3DFMT_R5G6B5: u32 = 23;
pub const D3DFMT_D24S8: u32 = 75;
const fn fourcc(s: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*s)
}
const D3DFMT_DXT1: u32 = fourcc(b"DXT1");
const D3DFMT_DXT2: u32 = fourcc(b"DXT2");
const D3DFMT_DXT3: u32 = fourcc(b"DXT3");
const D3DFMT_DXT4: u32 = fourcc(b"DXT4");
const D3DFMT_DXT5: u32 = fourcc(b"DXT5");

// D3DRESOURCETYPE.
const D3DRTYPE_SURFACE: u32 = 1;
const D3DRTYPE_VOLUME: u32 = 2;
const D3DRTYPE_TEXTURE: u32 = 3;
const D3DRTYPE_VOLUMETEXTURE: u32 = 4;
const D3DRTYPE_CUBETEXTURE: u32 = 5;
const D3DRTYPE_VERTEXBUFFER: u32 = 6;
const D3DRTYPE_INDEXBUFFER: u32 = 7;

/// D3DUSAGE_DEPTHSTENCIL / D3DUSAGE_RENDERTARGET / D3DUSAGE_DYNAMIC.
const D3DUSAGE_RENDERTARGET: u32 = 1;
const D3DUSAGE_DEPTHSTENCIL: u32 = 2;
const D3DUSAGE_DYNAMIC: u32 = 0x200;
/// D3DPRESENTFLAG_LOCKABLE_BACKBUFFER.
const D3DPRESENTFLAG_LOCKABLE_BACKBUFFER: u32 = 1;
/// D3DPOOL_DEFAULT.
const D3DPOOL_DEFAULT: u32 = 0;
/// D3DPOOL_MANAGED.
const D3DPOOL_MANAGED: u32 = 1;
/// D3DPOOL_SYSTEMMEM.
const D3DPOOL_SYSTEMMEM: u32 = 2;
/// D3DPOOL_SCRATCH.
const D3DPOOL_SCRATCH: u32 = 3;

/// The display modes reported for the one adapter (all D3DFMT_X8R8G8B8, 60 Hz).
pub(crate) const MODES: [(u32, u32); 6] = [
    (640, 480),
    (800, 600),
    (1024, 768),
    (1280, 720),
    (1280, 1024),
    (1920, 1080),
];
/// A back buffer width or height of 0 (D3DPRESENT_PARAMETERS words 0 and 1): windowed, the
/// target window's client area (falling back to the host window, or 640x480 before there is a
/// window); full screen, 1280x720. Halo resets to 0x0 when its mode list has nothing to pick
/// (an empty entry): the back buffer then stays the window's size instead of becoming one the
/// window doesn't have.
// Wine: dlls/wined3d/swapchain.c wined3d_swapchain_init (GetClientRect on device/focus window)
fn default_size(pp: &mut [u32; 14]) {
    default_size_for(pp, 0);
}

fn default_size_for(pp: &mut [u32; 14], focus_window: u32) {
    if pp[0] != 0 && pp[1] != 0 {
        return;
    }
    if pp[8] == 0 {
        (pp[0], pp[1]) = (1280, 720);
        return;
    }
    let win = if pp[7] != 0 { pp[7] } else { focus_window };
    let (w, h) = if win != 0 {
        let r = crate::user32::client_rect_of(crate::user32::HWND::from_raw(win));
        let cw = r.right.saturating_sub(r.left);
        let ch = r.bottom.saturating_sub(r.top);
        if cw > 0 && ch > 0 {
            (cw as u32, ch as u32)
        } else {
            crate::user32::host_window_size().unwrap_or((640, 480))
        }
    } else {
        crate::user32::host_window_size().unwrap_or((640, 480))
    };
    if pp[0] == 0 {
        pp[0] = w;
    }
    if pp[1] == 0 {
        pp[1] = h;
    }
}

/// The desktop mode (GetAdapterDisplayMode): the desktop window's size (user32).
const DESKTOP: (u32, u32) = crate::user32::DESKTOP_SIZE;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Kind {
    D3D,
    Device,
    SwapChain,
    Surface,
    Volume,
    VertexBuffer,
    IndexBuffer,
    Texture,
    CubeTexture,
    VolumeTexture,
    VertexDeclaration,
    VertexShader,
    PixelShader,
    StateBlock,
    Query,
}

impl Kind {
    fn rtype(self) -> u32 {
        match self {
            Kind::Surface => D3DRTYPE_SURFACE,
            Kind::Volume => D3DRTYPE_VOLUME,
            Kind::Texture => D3DRTYPE_TEXTURE,
            Kind::VolumeTexture => D3DRTYPE_VOLUMETEXTURE,
            Kind::CubeTexture => D3DRTYPE_CUBETEXTURE,
            Kind::VertexBuffer => D3DRTYPE_VERTEXBUFFER,
            Kind::IndexBuffer => D3DRTYPE_INDEXBUFFER,
            _ => 0,
        }
    }
}

/// One COM object of this DLL, keyed by its interface pointer.
#[derive(Debug, Default, Clone)]
pub struct Object {
    /// The program's references: what AddRef and Release return.
    pub refs: u32,
    /// The device's own references: bindings (SetTexture, SetIndices, ...) and state blocks'
    /// captures. They keep the object alive but aren't counted in `refs`, as Direct3D 9's
    /// bindings hold the wined3d object, not the d3d9 one (Wine: d3d9/device.c
    /// d3d9_device_SetIndices -> wined3d_device_set_index_buffer, which increfs the wined3d
    /// buffer; tests/device.c test_refcount "SetTexture should not increase refcounts",
    /// tests/visual.c release_buffer_test: releasing a bound index buffer returns 0).
    pub binds: u32,
    pub kind: Option<Kind>,
    /// Surfaces and volumes: their size and format. Buffers: `size` bytes, and the FVF (vertex)
    /// or index format in `format`. Queries: the query type in `format`.
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub format: u32,
    pub usage: u32,
    pub pool: u32,
    /// Textures and buffers in D3DPOOL_MANAGED: SetPriority's value (wined3d resource priority).
    pub priority: u32,
    /// Textures in D3DPOOL_MANAGED: SetLOD's base mip level (Wine: wined3d_texture_set_lod).
    pub lod: u32,
    pub size: u32,
    /// Guest memory behind Lock, allocated on the first lock (0 until then).
    pub data: u32,
    /// Raw guest-heap pointer backing `data` (or a texture's `slab_base`) when aligned
    /// inside a padded allocation; `0` when `data` itself is the heap block.
    pub alloc_base: u32,
    /// 2D and cube textures: byte size and aligned base address of the contiguous miptree slab
    /// shared by `children` (0 until first child lock).
    pub slab_size: u32,
    pub slab_base: u32,
    /// Surface level whose `data` points into its parent texture's contiguous miptree slab
    /// at `slab_offset` (not individually freed by `heap_free`).
    pub slab_backed: bool,
    pub slab_offset: u32,
    /// Managed texture level uploaded to GL (for whole-slab `drop_copies` eligibility).
    pub uploaded_ok: bool,
    /// A texture's level surfaces (a cube texture's: face-major), a swap chain's back buffer.
    pub children: Vec<u32>,
    /// A level surface's texture.
    pub parent: u32,
    /// Shader bytecode, vertex declaration elements.
    pub blob: Vec<u8>,
    /// Pixel shaders (shader model 2+): samplers dcl'd as volumes, and as 2D (or untyped).
    pub sampler_dcls: (u16, u16),
    /// Owned by the device (see `addref`).
    pub implicit: bool,
    /// A swap chain's back buffer that outlived its chain (`detach_held`): not counted as a
    /// standalone surface by GetAvailableTextureMem (Wine's swap chain textures carry no
    /// WINED3DUSAGE_VIDMEM_ACCOUNTING).
    pub detached: bool,
    /// Wine's parent_device: the d3d9 device this object holds a reference on while the program
    /// holds it (`refs` above 0: taken at creation or when `refs` goes from 0 to 1, given back
    /// when it reaches 0; Wine: d3d9/surface.c, swapchain.c, texture.c, buffer.c, shader.c,
    /// vertexdeclaration.c, query.c AddRef/Release). For a device, its IDirect3D9, held for the
    /// device's life (Wine: d3d9/device.c device_init, d3d9_device_Release). 0: none (a d3d8
    /// device's objects, which d3d8/mod.rs counts its own way; d3d6's; the IDirect3D9).
    pub owner: u32,
    /// Monotonic device generation at creation (`State::device_gen`), distinguishing resources
    /// created on an earlier destroyed device whose COM pointer was later reused by the heap.
    pub owner_gen: u64,
    /// Surfaces and volumes: written in guest memory since the GL backend last uploaded them.
    pub dirty: bool,
    /// Monotonic counter bumped on every non-read-only CPU write to this surface/volume so
    /// D3DPOOL_SYSTEMMEM textures can skip redundant GPU re-uploads without clearing `dirty`
    /// (which UpdateTexture depends on).
    pub data_gen: u32,
    /// With `dirty`: only these rows (first, last) were written (d3d6's Unlock compares a render
    /// target's rows with what Lock handed out), so only they are uploaded. None: all of it.
    pub dirty_rows: Option<(u32, u32)>,
    /// With `dirty`: the union (left, top, right, bottom) of the rectangles LockRect handed out
    /// since the WebGPU backend's upload, which uploads only it. None: all of it (any other
    /// write goes through `mark_dirty`).
    pub dirty_rect: Option<[u32; 4]>,
    /// Vertex and index buffers: the byte ranges (offset, length) handed out by Lock since the
    /// GL backend last uploaded the buffer (it keeps a copy in a GL buffer).
    pub locked: Vec<(u32, u32)>,
    /// Locked with D3DLOCK_DISCARD since the last upload: the GL backend gives the buffer fresh
    /// storage (orphaning) rather than write into storage queued draws may still read, which
    /// would wait for the GPU.
    pub discarded: bool,
    /// Surfaces: LockRect calls not yet matched by UnlockRect (the program may be writing).
    pub locks: u32,
    /// Lock calls so far (wrapping): a new value is a new lock. The command stream sends a
    /// locked level a draw samples once per lock (replica.rs Mirror::sent_held, issue 2387).
    pub lock_gen: u32,
    /// True while a surface/volume lock was opened for writing without `D3DLOCK_NO_DIRTY_UPDATE`:
    /// UnlockRect/UnlockBox re-marks `dirty` with `lock_dirty_rect` so writes made after an
    /// interleaved draw are never lost (H63).
    pub lock_write: bool,
    /// True while a surface/volume lock was opened for writing (not `D3DLOCK_READONLY`, including
    /// `D3DLOCK_NO_DIRTY_UPDATE`): UnlockRect/UnlockBox bumps `data_gen` so `D3DPOOL_SYSTEMMEM`
    /// uploads do not skip writes made after an interleaved draw (H144).
    pub lock_data_write: bool,
    /// Dirty rectangle of the active write lock (`None`: whole surface/volume).
    pub lock_dirty_rect: Option<[u32; 4]>,
    /// A managed texture's level whose guest copy was freed after its upload (`drop_copies`):
    /// its contents are in GL only, read back if the program locks it again.
    pub dropped: bool,
    /// Locked again after an upload: it keeps its guest copy from then on.
    pub keep: bool,
    /// Surfaces and volumes: LockRect/LockBox/GetDC is refused (non-dynamic DEFAULT textures,
    /// non-lockable render targets, non-lockable depth stencils, back buffers without
    /// D3DPRESENTFLAG_LOCKABLE_BACKBUFFER).
    pub unlockable: bool,
    /// D3DUSAGE_AUTOGENMIPMAP textures: the levels of the backends' texture, generated from
    /// level 0 (the only one the program sees); 0 for others.
    pub gen_levels: u32,
    /// 2D and cube textures: SetAutoGenFilterType's filter (None: the default by usage).
    pub autogen_filter: Option<u32>,
    /// D3DPOOL_DEFAULT offscreen-plain surface whose latest contents were written in GL by
    /// StretchRect (Wine: dlls/d3d9/tests/visual.c stretchrect_test).
    pub gl_written: bool,
    /// Lockable depth surface (`D16_LOCKABLE`, `D32F_LOCKABLE`, `D32_LOCKABLE`) whose GPU
    /// contents are newer than its guest copy (set by Clear/Draw/StretchRect, cleared on
    /// read-back or CPU write so a second Lock without GPU writes preserves CPU edits).
    pub depth_gpu_dirty: bool,
}

const D3DTEXF_NONE: u32 = 0;
const D3DTEXF_LINEAR: u32 = 2;

// provenance: wine-informed dlls/d3d9/texture.c d3d9_texture_init (LGPL-2.1-or-later)
/// GetAutoGenFilterType of a 2D or cube texture. Wine: dlls/d3d9/texture.c d3d9_texture_init
/// starts it at D3DTEXF_LINEAR with D3DUSAGE_AUTOGENMIPMAP, else D3DTEXF_NONE;
/// d3d9_texture_2d/cube_GetAutoGenFilterType return it.
fn autogen_filter(this: u32) -> u32 {
    lock().objects.get(&this).map_or(D3DTEXF_NONE, |o| {
        o.autogen_filter
            .unwrap_or(if o.usage & D3DUSAGE_AUTOGENMIPMAP != 0 {
                D3DTEXF_LINEAR
            } else {
                D3DTEXF_NONE
            })
    })
}

// provenance: wine-informed dlls/d3d9/texture.c d3d9_texture_2d_SetAutoGenFilterType (LGPL-2.1-or-later)
/// SetAutoGenFilterType of a 2D or cube texture. Wine: dlls/d3d9/texture.c
/// d3d9_texture_2d/cube_SetAutoGenFilterType: D3DTEXF_NONE is D3DERR_INVALIDCALL; any other is
/// kept (with or without AUTOGENMIPMAP, a WARN there), D3D_OK.
fn set_autogen_filter(this: u32, filter: u32) -> u32 {
    if filter == D3DTEXF_NONE {
        return D3DERR_INVALIDCALL;
    }
    if let Some(o) = lock().objects.get_mut(&this) {
        // Generation is linear whatever the filter (d3d9_texture_gen_auto_mipmap's blitter, as
        // Wine's FIXME for another filter): a faked flag.
        if o.usage & D3DUSAGE_AUTOGENMIPMAP != 0 && filter != D3DTEXF_LINEAR {
            crate::faked::faked!(
                kind: "flag",
                "d3d9",
                "SetAutoGenFilterType other than D3DTEXF_LINEAR: mipmaps generated linear"
            );
        }
        o.autogen_filter = Some(filter);
    }
    S_OK
}

#[derive(Default)]
pub struct State {
    pub objects: replica::Objects,
    pub d3d: u32,
    pub device: u32,
    /// Monotonic generation incremented on every `CreateDevice`.
    pub device_gen: u64,
    pub swapchain: u32,
    /// The D3DPRESENT_PARAMETERS the device was created (or last Reset) with.
    pub present_params: [u32; 14],
    pub creation: [u32; 4],
    pub backbuffer: u32,
    pub depth_stencil: u32,
    /// Between BeginScene and EndScene (wined3d's device->inScene).
    pub in_scene: bool,
    /// Issued queries: (draw count at BEGIN, sample count at BEGIN, result once END is issued).
    pub queries: HashMap<u32, (u64, u64, Option<u64>)>,
    pub render_targets: [u32; 4],
    /// Direct3D immediate mode's colour key for the next draws (d3dim sets it per draw:
    /// D3DRENDERSTATE_COLORKEYENABLE with a stage-0 texture that has a source colour key): the
    /// low and high RGBA bounds the stage-0 texel is discarded between (low <= texel < high;
    /// Wine: wined3d_format_get_float_color_key). None: no colour keying (Direct3D 9 has none).
    pub color_key: Option<[f32; 8]>,
    /// Render states by D3DRENDERSTATETYPE, texture stage states by stage and type, sampler
    /// states by sampler (`sampler_index`) and type: Wine's defaults from CreateDevice/Reset.
    pub render_states: replica::Synced<Vec<u32>>,
    pub stage_states: replica::Synced<Vec<[u32; 33]>>,
    pub sampler_states: replica::Synced<Vec<[u32; 14]>>,
    pub transforms: replica::Synced<HashMap<u32, [f32; 16]>>,
    /// Shader constants (float, int, bool) of the vertex and pixel stages.
    pub vs_const_f: replica::Synced<Vec<[f32; 4]>>,
    pub ps_const_f: replica::Synced<Vec<[f32; 4]>>,
    pub vs_const_i: replica::Synced<Vec<[i32; 4]>>,
    pub ps_const_i: replica::Synced<Vec<[i32; 4]>>,
    pub vs_const_b: replica::Synced<Vec<u32>>,
    pub ps_const_b: replica::Synced<Vec<u32>>,
    /// D3DMATERIAL9, and D3DLIGHT9s with their enable flags.
    pub material: [f32; 17],
    /// AUTOGENMIPMAP textures whose level 0 was written since their mipmaps were generated:
    /// generated when next bound for a draw (`flag_autogen`).
    pub autogen_dirty: replica::Synced<std::collections::HashSet<u32>>,
    pub lights: replica::Synced<HashMap<u32, ([u32; 26], bool)>>,
    pub scissor: [i32; 4],
    /// User clip planes (Wine stores WINED3D_MAX_CLIP_DISTANCES; caps report 6), the floats'
    /// bits: world space for fixed function, clip space for vertex shaders. The WebGPU backend
    /// clips by the first MAX_CLIP_PLANES of them; the GL backend doesn't (a faked site).
    pub clip_planes: stateblock::ClipPlanes,
    /// ShowCursor's state: whether the device's cursor is shown (hidden on a new device), and
    /// whether SetCursorProperties gave it an image (until then ShowCursor changes nothing).
    pub cursor_visible: bool,
    pub cursor_set: bool,
    /// State blocks by their interface pointer (stateblock.rs).
    pub stateblocks: HashMap<u32, StateBlock>,
    /// The block BeginStateBlock is recording: the Set* methods record into it instead of
    /// setting the device's state (Wine: device->recording, device->update_state).
    pub recording: Option<Box<StateBlock>>,
    pub palettes: replica::Synced<HashMap<u32, [[u8; 4]; 256]>>,
    /// Per-palette monotonic write version (incremented on SetPaletteEntries) so backends
    /// re-upload a palettised texture only when drawn with a changed palette index or version.
    pub palette_versions: replica::Synced<HashMap<u32, u64>>,
    /// ddraw's screen palette (opaque) and the objects converted through it, as handed to the
    /// backend (backend::set_screen_palette; issue 503).
    pub screen_palette: replica::Synced<Option<([[u8; 4]; 256], Vec<u32>)>>,
    pub current_palette: u32,
    /// The last of SetFVF / SetVertexDeclaration was the declaration.
    pub use_decl: bool,
    /// The device is DirectDraw's (DirectX 6 and before; crate::d3d6): legacy lighting
    /// (ffp::VsKey::legacy_lighting).
    pub legacy_lighting: bool,
    /// The automatic depth stencil surface (0 for none).
    pub auto_depth: u32,
    /// Additional swap chains presented since the device last did.
    pub chain_presents: u32,
    pub textures: replica::Synced<HashMap<u32, u32>>,
    pub streams: replica::Synced<HashMap<u32, (u32, u32, u32)>>,
    /// SetStreamSourceFreq per stream: D3DSTREAMSOURCE_INDEXEDDATA / INSTANCEDATA | frequency
    /// (`stream_freq`); 1 by default.
    pub stream_freq: [u32; 16],
    pub indices: u32,
    /// SetSoftwareVertexProcessing's flag, which GetSoftwareVertexProcessing returns (Wine:
    /// dlls/wined3d/device.c wined3d_device_set_software_vertex_processing stores it, a FIXME
    /// stub; a new device starts FALSE, and Reset keeps it). Vertex processing itself is the
    /// same either way: TRUE is a faked feature (SetSoftwareVertexProcessing).
    pub software_vp: bool,
    /// The base vertex index of d3d8's SetIndices, which d3d8's DrawIndexedPrimitive draws with
    /// (d3d9 passes it to DrawIndexedPrimitive instead; d3d9 never sets it).
    pub base_vertex_index: u32,
    /// Objects are made with d3d8's interfaces (vtables): a d3d8 device is the device
    /// (d3d8::create_device sets it, d3d9's CreateDevice clears it).
    pub d3d8: bool,
    pub vertex_declaration: u32,
    pub fvf: u32,
    /// The declarations SetFVF made (FVF -> declaration), kept for the device's life and shared
    /// by every SetFVF of that FVF, as Wine's `fvf_decls`. Device-owned (`implicit`): binding
    /// one holds no reference, so GetVertexDeclaration's are the program's only ones.
    pub fvf_decls: replica::Synced<HashMap<u32, u32>>,
    /// SetPrivateData's entries: (resource, GUID) -> whether it holds an IUnknown, its bytes.
    pub private_data: HashMap<(u32, [u8; 16]), (bool, Vec<u8>)>,
    pub vertex_shader: u32,
    pub pixel_shader: u32,
    pub viewport: [u32; 6],
    pub frames: u64,
    pub draws: u64,
    /// Cumulative viewport/RT pixel area drawn, used by D3DQUERYTYPE_OCCLUSION.
    pub draw_samples: u64,
    /// Managed texture levels uploaded as they are (exactly readable back), with the frame of
    /// the upload: their guest copies are freed once they stay unlocked a while (`drop_copies`).
    pub uploaded: Vec<(u32, u64)>,
    /// Guest copies freed (levels, bytes) and read back for a lock since (levels).
    pub copies_dropped: (u64, u64),
    pub copies_restored: u64,
    /// Surfaces with a DC out (GetDC until ReleaseDC): (surface, its texture or itself, DC).
    /// Kept inside `State` so DC checks and surface lock counts update atomically under one lock.
    pub surface_dcs: Vec<(u32, u32, u32)>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// MaxUserClipPlanes on the WebGPU backend (wgpu: interpolated distances and a discard).
pub const MAX_CLIP_PLANES: usize = 6;

/// THESEUS_D3D9_TRACE=<frame>: log every device call (with its arguments) of that frame and
/// the next. THESEUS_D3D9_TRACE=<from>-<to>: of frames from..=to (inclusive), for an event
/// whose frame moves between runs (issue 2170's death view moves by ~300 frames). Frame n is
/// the calls after the n-th Present.
static TRACE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn tracing() -> bool {
    TRACE.load(std::sync::atomic::Ordering::Relaxed)
}

/// The frames THESEUS_D3D9_TRACE names, inclusive: `<frame>` is that frame and the next,
/// `<from>-<to>` is from..=to. None for anything else (a reversed range included).
fn trace_frames(spec: &str) -> Option<std::ops::RangeInclusive<u64>> {
    let spec = spec.trim();
    match spec.split_once('-') {
        Some((from, to)) => {
            let (from, to): (u64, u64) = (from.trim().parse().ok()?, to.trim().parse().ok()?);
            (from <= to).then_some(from..=to)
        }
        None => {
            let at: u64 = spec.parse().ok()?;
            Some(at..=at.saturating_add(1))
        }
    }
}

fn trace_frame(frame: u64) {
    static AT: std::sync::OnceLock<Option<std::ops::RangeInclusive<u64>>> =
        std::sync::OnceLock::new();
    let frames = AT.get_or_init(|| {
        let spec = host::env_var("THESEUS_D3D9_TRACE")?;
        let frames = trace_frames(&spec);
        if frames.is_none() {
            log::warn!(
                "THESEUS_D3D9_TRACE={spec:?}: not <frame> or <from>-<to> (from <= to); ignored"
            );
        }
        frames
    });
    // THESEUS_D3D9_TRACE_ON's window (trace_on.rs), beside the fixed frames.
    let armed = trace_on::at_frame(frame);
    if frames.is_some() || armed.is_some() {
        let fixed = frames.as_ref().is_some_and(|f| f.contains(&frame));
        TRACE.store(
            fixed || armed == Some(true),
            std::sync::atomic::Ordering::Relaxed,
        );
    }
}

/// THESEUS_D3D9_DUMP=<dir>: write each shader's bytecode there (vs-<object>.bin, ps-...).
fn dump_shader(kind: &str, this: u32, blob: &[u8]) {
    let Some(dir) = host::env_var("THESEUS_D3D9_DUMP") else {
        return;
    };
    let _ = std::fs::write(format!("{dir}/{kind}-{this:x}.bin"), blob);
}
type Lock = LockedState<State>;

/// The device's state after the browser lost its GPU device or WebGL context (a GPU process
/// crash, a driver reset), kept as Wine keeps it for a deactivated window (dlls/d3d9/d3d9_private.h
/// D3D9_DEVICE_STATE_*, set in device.c device_parent_activate):
/// - DEVICE_LOST: stored by the page (web/gpuloss.ts) when it sees the loss. TestCooperativeLevel
///   and Present answer D3DERR_DEVICELOST, Reset too; the page drops every command buffer sent.
/// - DEVICE_NOT_RESET: the page has a new device (or the context back). TestCooperativeLevel
///   answers D3DERR_DEVICENOTRESET: the program releases its D3DPOOL_DEFAULT resources and calls
///   Reset (as after an alt-tab), which makes the backend again (`rebuild_backend`) and stores
///   DEVICE_OK.
/// The state is the word's low byte. Above it (`POLL`), while DEVICE_NOT_RESET, the program's
/// TestCooperativeLevel and Present calls since the page stored it (`note_poll`): the page reloads
/// only a program that keeps polling without calling Reset, never one that is merely idle.
/// The page finds the word through Host::word ("d3d9Device", registered at CreateDevice); one
/// that never registers it (no Direct3D 9 device) is reloaded instead. Natively it stays OK.
pub(crate) static DEVICE_STATE: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(DEVICE_OK);
pub(crate) const DEVICE_OK: u32 = 0;
pub(crate) const DEVICE_LOST: u32 = 1;
pub(crate) const DEVICE_NOT_RESET: u32 = 2;
/// One poll in DEVICE_STATE (the count is the word's upper 24 bits).
pub(crate) const POLL: u32 = 1 << 8;

fn device_state() -> u32 {
    DEVICE_STATE.load(std::sync::atomic::Ordering::Acquire) & 0xff
}

/// The program asked whether its device is back (TestCooperativeLevel, Present): counted while
/// it waits to be reset (web/gpuloss.ts), up to the count's maximum.
fn note_poll() {
    use std::sync::atomic::Ordering;
    let _ = DEVICE_STATE.fetch_update(Ordering::AcqRel, Ordering::Acquire, |v| {
        if v & 0xff == DEVICE_NOT_RESET {
            v.checked_add(POLL)
        } else {
            None
        }
    });
}

/// Present on a lost device: D3DERR_DEVICELOST (Wine: device.c d3d9_device_Present, swapchain.c
/// d3d9_swapchain_Present; not a D3D9Ex device, which would get S_PRESENT_OCCLUDED). Nothing is
/// drawn, so the program's frame loop would spin: it waits a little, as a frame would.
fn present_lost(ctx: &mut Context) -> Option<u32> {
    if device_state() == DEVICE_OK {
        return None;
    }
    note_poll();
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
        log::warn!("d3d9: the device is lost: Present answers D3DERR_DEVICELOST until Reset");
    }
    crate::ddraw::without_api_lock(|| kernel32::Sleep(ctx, 10));
    Some(D3DERR_DEVICELOST)
}

/// Reset once the page has a new device (DEVICE_NOT_RESET): make the backend again on it. Every
/// buffer sent on the lost device was dropped by the page; nothing of the old backend (its GL or
/// WebGPU objects, its state caches) stands for anything now. Resources come back from their
/// guest copies: the backends fill a texture or buffer from its guest copy when they make it at
/// its next use (managed and system-memory resources, and default-pool ones the program wrote
/// through Lock); render targets and depth buffers come back cleared, as Direct3D leaves
/// D3DPOOL_DEFAULT contents after a lost device. False if the device was lost again meanwhile.
fn rebuild_backend(ctx: &mut Context, width: u32, height: u32) -> bool {
    use std::sync::atomic::Ordering;
    crate::ddraw::without_api_lock(backend::wait_idle);
    // (Whatever the poll count: the state byte decides.)
    if DEVICE_STATE
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |v| {
            (v & 0xff == DEVICE_NOT_RESET).then_some(DEVICE_OK)
        })
        .is_err()
    {
        return false;
    }
    backend::recreate(ctx.thread_id, width, height);
    let mut st = lock();
    // The new backend starts without ddraw's screen palette (issue 503): hand it again.
    if let Some((entries, objs)) = (*st.screen_palette).clone() {
        backend::set_screen_palette(&entries, &objs);
    }
    // Hand the current texture palette back too: SetCurrentTexturePalette early-returns
    // when the palette index is unchanged, so P8 textures would otherwise upload white.
    if let Some(entries) = st.palettes.get(&st.current_palette) {
        backend::set_palette(entries);
    }
    // Levels whose guest copy was freed (THESEUS_D3D9_COPIES=drop) have nothing to come back from.
    st.uploaded.clear();
    let gone = st.objects.values().filter(|o| o.dropped).count();
    for o in st.objects.values_mut() {
        o.dropped = false;
    }
    let n = st.objects.len();
    drop(st);
    if gone != 0 {
        log::error!(
            "d3d9: device rebuilt: {gone} texture levels had no guest copy (THESEUS_D3D9_COPIES=drop): they come back empty"
        );
    }
    log::warn!(
        "d3d9: the device was lost: rebuilt at Reset, {n} objects to upload again from their guest copies"
    );
    true
}

// provenance: wine-informed dlls/d3d9/device.c reset_enum_callback (LGPL-2.1-or-later)
/// The resources that would make Wine fail a Reset (D3DERR_INVALIDCALL): alive D3DPOOL_DEFAULT
/// textures, program-made surfaces and buffers (not the device's own: back buffers, the automatic
/// depth buffer; not a texture's levels, counted with their texture). Wine also refuses while
/// the program holds a reference to a back buffer (tests/device.c test_reset); that isn't told
/// apart here (the device's own references aren't counted separately).
/// Wine: dlls/d3d9/device.c:1055-1100 reset_enum_callback (CPU-accessible and managed resources
/// don't block; d3d9's default pool has no CPU access, wined3daccess_from_d3dpool).
fn reset_blockers(st: &State) -> usize {
    st.objects
        .values()
        .filter(|o| {
            o.refs > 0
                && !o.implicit
                && o.pool == D3DPOOL_DEFAULT
                && o.parent == 0
                && matches!(
                    o.kind,
                    Some(
                        Kind::Surface
                            | Kind::Volume
                            | Kind::VertexBuffer
                            | Kind::IndexBuffer
                            | Kind::Texture
                            | Kind::CubeTexture
                            | Kind::VolumeTexture
                    )
                )
        })
        .count()
}

/// A fullscreen device (Windowed FALSE) sets the display mode to its back buffer's on Windows
/// (Wine: dlls/wined3d/swapchain.c wined3d_swapchain_state_set_fullscreen, through
/// wined3d_output_set_display_mode). Here the mode stays user32's (user32::display_mode, as
/// DirectDraw's SetDisplayMode sets it): Direct3D 8 and 9 titles keep today's canvas.
fn note_fullscreen_mode(windowed: u32) {
    if windowed == 0 {
        crate::faked::faked!(
            kind: "differs",
            "d3d9",
            "a fullscreen CreateDevice/Reset doesn't change user32's display mode (Wine: wined3d_swapchain_state_set_fullscreen sets it)"
        );
    }
}

/// Reset with resources Wine's Reset refuses (`reset_blockers`): it goes on here (they are made
/// again from their guest copies or empty); logged as a divergence from Wine's D3DERR_INVALIDCALL.
fn note_reset_blockers(st: &State) {
    let n = reset_blockers(st);
    if n != 0 {
        log::warn!(
            "d3d9: Reset with {n} live D3DPOOL_DEFAULT resources: done (Wine: D3DERR_INVALIDCALL)"
        );
        crate::faked::faked!(
            kind: "differs",
            "d3d9",
            "Reset with live D3DPOOL_DEFAULT resources succeeds (Wine: D3DERR_INVALIDCALL, device.c reset_enum_callback)"
        );
    }
}

/// A frame was presented: count it, trace, and pump host input.
pub(crate) fn frame_done(ctx: &mut Context) {
    let mut state = lock();
    state.frames += 1;
    let (frames, draws) = (state.frames, state.draws);
    drop(state);
    drop_copies(ctx);
    trace_frame(frames);
    timing::frame_done(frames);
    if tracing() {
        log::info!("trace Present frame {frames} thread {}", ctx.thread_id);
    }
    if frames.is_power_of_two() || frames % 600 == 0 {
        log::info!("d3d9: Present: frame {frames}, {draws} draws so far");
        com::report();
    }
    // Host input is the main thread's (the host's window state is single-threaded); the game
    // also presents from a loading thread (Hitman: Blood Money, loading a mission).
    if ctx.thread_id == 1 {
        crate::user32::pump_host_input();
    }
}

/// The identity matrix: every transform's default.
/// `a` times `b`, row-major D3DMATRIX: (a b)[r][c] = sum over k of a[r][k] b[k][c].
/// Wine: dlls/wined3d/utils.c multiply_matrix(dst, src1 = b, src2 = a).
pub(crate) fn multiply_matrix(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    std::array::from_fn(|i| {
        let (r, c) = (i >> 2, i & 3);
        (0..4).fold(0.0, |s, k| {
            s + a.get(r << 2 | k).copied().unwrap_or(0.0)
                * b.get(k << 2 | c).copied().unwrap_or(0.0)
        })
    })
}

pub const IDENTITY: [f32; 16] = [
    1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
];

// provenance: wine-informed dlls/d3d9/device.c d3d9_device_SetTexture
/// Samplers 0-15 of the pixel stage, then D3DVERTEXTEXTURESAMPLER0-3 (257-260) at 16-19; None
/// for others (D3DDMAPSAMPLER, 256, among them), which are ignored. Indices 16-19 are the vertex
/// samplers too, as in wined3d.
// Wine: dlls/d3d9/device.c d3d9_device_SetTexture, wined3d_stateblock_set_texture ("Ignoring
// invalid stage")
pub fn sampler_index(s: u32) -> Option<usize> {
    match s {
        0..=19 => Some(s as usize),
        257..=260 => Some((s - 241) as usize),
        _ => None,
    }
}

/// Direct3D 9's initial device state (wined3d's stateblock defaults), for CreateDevice and
/// Reset.
/// Every object bound to the device (each binding holds a reference; see `rebind`).
fn bindings(st: &State) -> Vec<u32> {
    let mut v: Vec<u32> = st.textures.values().copied().collect();
    v.extend(st.streams.values().map(|s| s.0));
    v.extend(st.render_targets);
    v.extend([
        st.depth_stencil,
        st.indices,
        st.vertex_declaration,
        st.vertex_shader,
        st.pixel_shader,
    ]);
    v.retain(|&o| o != 0 && fvf_of_decl(st, o).is_none());
    v
}

/// Whether the device's bindings (or a block being recorded) hold anything besides its own
/// back buffer and automatic depth buffer: a device going (free) or replaced (create_device)
/// leaves them bound, alive and counted by GetAvailableTextureMem.
// Wine: a d3d9 texture or buffer holds a reference on its device (dlls/d3d9/texture.c:35/66,
// buffer.c:58/78/342: AddRef/Release take and drop it with the first/last reference), so the device
// lives until they're released and then lets go of its bindings (device.c d3d9_device_Release,
// wined3d_stateblock_state_cleanup). Resources here hold no device reference (issue 1968).
fn holds_resources(st: &State) -> bool {
    bindings(st)
        .into_iter()
        .any(|o| o != st.backbuffer && o != st.auto_depth)
        || st.recording.as_ref().is_some_and(|b| !b.held().is_empty())
}

/// The FVF a declaration was made from by SetFVF, or None (one the program created).
/// The FVF Windows reports (GetFVF) for a program's declaration `blob` (D3DVERTEXELEMENT9s through
/// D3DDECL_END) of one stream-0, offset-0, method-0, index-0 position element: D3DFVF_XYZ for
/// POSITION FLOAT3, D3DFVF_XYZRHW for POSITIONT FLOAT4 (Wine: dlls/d3d9/tests/device.c
/// test_fvf_decl_conversion's todo_wine rows); None for anything else (0 there).
fn lone_position_fvf(blob: &[u8]) -> Option<u32> {
    const END: [u8; 8] = [0xff, 0, 0, 0, 0x11, 0, 0, 0]; // D3DDECL_END(): stream 0xff, type UNUSED
    let (first, rest) = (blob.get(..8)?, blob.get(8..16)?);
    if rest != END {
        return None;
    }
    // Stream 0, offset 0; type, method, usage, usage index.
    match first {
        [0, 0, 0, 0, 2, 0, 0, 0] => Some(0x2), // FLOAT3 POSITION: D3DFVF_XYZ
        [0, 0, 0, 0, 3, 0, 9, 0] => Some(0x4), // FLOAT4 POSITIONT: D3DFVF_XYZRHW
        _ => None,
    }
}

/// The FVF whose own declaration (fvf_declaration: SetFVF's) `decl` is; None for a program's.
fn fvf_of_decl(st: &State, decl: u32) -> Option<u32> {
    st.fvf_decls
        .iter()
        .find_map(|(&fvf, &d)| (d == decl).then_some(fvf))
}

// provenance: wine-port dlls/d3d9/vertexdeclaration.c [vdecl_convert_fvf] (LGPL-2.1-or-later)
/// D3DVERTEXELEMENT9s (8 bytes each, through D3DDECL_END) for an FVF.
// Wine: dlls/d3d9/vertexdeclaration.c vdecl_convert_fvf
fn vdecl_convert_fvf(fvf: u32) -> Vec<u8> {
    const XYZRHW: u32 = 0x4;
    const XYZW: u32 = 0x4002;
    const XYZB1: u32 = 0x6;
    const XYZB2: u32 = 0x8;
    const XYZB5: u32 = 0xe;
    const LASTBETA_UBYTE4: u32 = 0x1000;
    const LASTBETA_D3DCOLOR: u32 = 0x8000;
    // D3DDECLTYPE: FLOAT1..FLOAT4 0..3, D3DCOLOR 4, UBYTE4 5.
    const FLOAT1: u8 = 0;
    const D3DCOLOR: u8 = 4;
    const UBYTE4: u8 = 5;
    // D3DDECLUSAGE.
    const POSITION: u8 = 0;
    const BLENDWEIGHT: u8 = 1;
    const BLENDINDICES: u8 = 2;
    const NORMAL: u8 = 3;
    const PSIZE: u8 = 4;
    const TEXCOORD: u8 = 5;
    const POSITIONT: u8 = 9;
    const COLOR: u8 = 10;
    let blend_bits = fvf & XYZB5;
    let has_pos = fvf & 0x400e != 0;
    let has_blend = blend_bits > XYZRHW;
    let has_blend_idx =
        has_blend && (blend_bits == XYZB5 || fvf & (LASTBETA_D3DCOLOR | LASTBETA_UBYTE4) != 0);
    let mut num_blends = if has_blend {
        (blend_bits.saturating_sub(XYZB1) >> 1).saturating_add(1)
    } else {
        0
    };
    if has_blend_idx {
        num_blends = num_blends.saturating_sub(1);
    }
    // (type, usage, usage index)
    let mut elements: Vec<(u8, u8, u8)> = Vec::new();
    if has_pos {
        elements.push(if !has_blend && fvf & XYZRHW != 0 {
            (3, POSITIONT, 0)
        } else if !has_blend && fvf & XYZW == XYZW {
            (3, POSITION, 0)
        } else {
            (2, POSITION, 0)
        });
    }
    let b2_color = blend_bits == XYZB2 && fvf & LASTBETA_D3DCOLOR != 0;
    if has_blend && num_blends > 0 {
        let ty = if b2_color {
            D3DCOLOR
        } else {
            // 1..=4 weights: FLOAT1..FLOAT4.
            u8::try_from(num_blends.saturating_sub(1).min(3)).unwrap_or(FLOAT1)
        };
        elements.push((ty, BLENDWEIGHT, 0));
    }
    if has_blend_idx {
        let ty = if fvf & LASTBETA_UBYTE4 != 0 || b2_color {
            UBYTE4
        } else if fvf & LASTBETA_D3DCOLOR != 0 {
            D3DCOLOR
        } else {
            FLOAT1
        };
        elements.push((ty, BLENDINDICES, 0));
    }
    if fvf & 0x10 != 0 {
        elements.push((2, NORMAL, 0));
    }
    if fvf & 0x20 != 0 {
        elements.push((FLOAT1, PSIZE, 0));
    }
    if fvf & 0x40 != 0 {
        elements.push((D3DCOLOR, COLOR, 0));
    }
    if fvf & 0x80 != 0 {
        elements.push((D3DCOLOR, COLOR, 1));
    }
    let textures = (fvf & 0xf00) >> 8;
    for i in 0..textures {
        // D3DFVF_TEXTUREFORMAT1..4 are 3, 0, 1, 2: FLOAT1..FLOAT4.
        let ty = match fvf.wrapping_shr(16u32.saturating_add(i.saturating_mul(2))) & 3 {
            3 => 0,
            0 => 1,
            1 => 2,
            _ => 3,
        };
        elements.push((ty, TEXCOORD, u8::try_from(i).unwrap_or(u8::MAX)));
    }
    let mut out = Vec::new();
    let mut offset: u16 = 0;
    for (ty, usage, index) in elements {
        // Stream 0, Offset, Type, Method DEFAULT, Usage, UsageIndex.
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        out.extend_from_slice(&[ty, 0, usage, index]);
        let size: u16 = match ty {
            0..=3 => 4u16.saturating_mul(u16::from(ty).saturating_add(1)),
            _ => 4,
        };
        offset = offset.saturating_add(size);
    }
    // D3DDECL_END: Stream 0xff, Offset 0, Type UNUSED (17).
    out.extend_from_slice(&[0xff, 0, 0, 0, 17, 0, 0, 0]);
    out
}

/// `rebind` for the vertex declaration: SetFVF's declarations are the device's own, so binding
/// them holds no reference.
fn rebind_decl_locked(
    ctx: &mut Context,
    st: &mut State,
    old: u32,
    new: u32,
    deferred: &mut Deferred,
) {
    let own = |o: u32| if fvf_of_decl(st, o).is_some() { 0 } else { o };
    let (old, new) = (own(old), own(new));
    rebind_locked(ctx, st, old, new, deferred);
}

/// Bind `fvf`'s declaration (SetFVF; d3d8's SetVertexShader with an FVF, 0 included: Wine's
/// d3d8_device_SetVertexShader binds d3d8_device_get_fvf_declaration's for any FVF).
pub(crate) fn set_fvf(ctx: &mut Context, fvf: u32) -> u32 {
    let decl = fvf_declaration(ctx, fvf);
    let mut deferred = Deferred::default();
    {
        let mut st = lock();
        if let Some(b) = st.recording.as_mut() {
            // Recording: the FVF's own declaration, as SetFVF binds it (conformance-fixes).
            b.record_vdecl((decl, fvf, false));
            return S_OK;
        }
        st.fvf = fvf;
        st.use_decl = false;
        let old = std::mem::replace(&mut st.vertex_declaration, decl);
        rebind_decl_locked(ctx, &mut st, old, decl, &mut deferred);
    }
    drain_com_releases(ctx, deferred);
    S_OK
}

/// SetFVF's declaration for `fvf`: the one made before, or a new device-owned one.
// Wine: dlls/d3d9/device.c device_get_fvf_declaration
fn fvf_declaration(ctx: &mut Context, fvf: u32) -> u32 {
    {
        let st = lock();
        if let Some(&d) = st.fvf_decls.get(&fvf)
            && st
                .objects
                .get(&d)
                .is_some_and(|o| o.kind == Some(Kind::VertexDeclaration))
        {
            return d;
        }
    }
    let d = create(
        ctx,
        Kind::VertexDeclaration,
        Object {
            blob: vdecl_convert_fvf(fvf),
            ..Default::default()
        },
    );
    let mut deferred = Deferred::default();
    let chosen = {
        let mut st = lock();
        if let Some(&existing) = st.fvf_decls.get(&fvf)
            && st
                .objects
                .get(&existing)
                .is_some_and(|o| o.kind == Some(Kind::VertexDeclaration))
        {
            disown(&mut st, d);
            free_locked(ctx, &mut st, d, &mut deferred);
            existing
        } else {
            // Wine's d3d9 object drops to no references once wined3d holds its declaration, and
            // with them its device reference (Wine: d3d9/device.c d3d9_device_get_fvf_declaration
            // releases the d3d9 declaration it made).
            disown(&mut st, d);
            st.fvf_decls.insert(fvf, d);
            d
        }
    };
    drain_com_releases(ctx, deferred);
    chosen
}

/// A D3DSHADE_FLAT draw of more than D3DCAPS9.MaxPrimitiveCount primitives: refused with
/// D3DERR_INVALIDCALL (the GL backend's flat copies are sized by the count; a Gouraud draw keeps
/// Wine's unchecked behaviour, its range checked against guest memory when drawn).
fn flat_count_refused(count: u32) -> bool {
    count > glsl::MAX_PRIMITIVE_COUNT && lock().render_states.get(9) == Some(&1)
}

/// A render state the backends store but don't apply, with its default (reset_states): setting
/// another value is a faked feature (faked.rs).
fn ignored_render_state(state: u32) -> Option<(&'static str, u32)> {
    Some(match state {
        8 => ("D3DRS_FILLMODE", 3),
        // Applied by the GL backend (flat varyings), not by WebGPU.
        9 if backend::webgpu() => ("D3DRS_SHADEMODE", 2),
        128..=135 | 198..=205 => ("D3DRS_WRAPn", 0),
        // Applied by the GL backend (gl_PointSize/gl_PointCoord), not by WebGPU (1px points).
        156 if backend::webgpu() => ("D3DRS_POINTSPRITEENABLE", 0),
        157 if backend::webgpu() => ("D3DRS_POINTSCALEENABLE", 0),
        163 => ("D3DRS_PATCHEDGESTYLE", 0),
        167 => ("D3DRS_INDEXEDVERTEXBLENDENABLE", 0),
        184 => ("D3DRS_ENABLEADAPTIVETESSELLATION", 0),
        190 if !backend::webgpu() => ("D3DRS_COLORWRITEENABLE1", 0xf),
        191 if !backend::webgpu() => ("D3DRS_COLORWRITEENABLE2", 0xf),
        192 if !backend::webgpu() => ("D3DRS_COLORWRITEENABLE3", 0xf),
        194 => ("D3DRS_SRGBWRITEENABLE", 0),
        _ => return None,
    })
}

/// A render state set to `value` (SetRenderState, a state block's Apply): a value the backends
/// ignore is a faked feature.
fn flag_render_state(state: u32, value: u32) {
    if let Some((name, default)) = ignored_render_state(state)
        && value != default
    {
        static SITES: crate::faked::Sites<256> = crate::faked::Sites::new();
        SITES.hit(state as usize, "flag", "d3d9", || {
            format!("SetRenderState {name} (non-default values) ignored")
        });
    }
}

// provenance: wine-data/fact dlls/wined3d/stateblock.c init_default_render_states (2178-2316), init_default_texture_state (2318-2337), init_default_sampler_states (2339-2365) (borderline: see plans/PROVENANCE_INVENTORY.md)
pub fn reset_states(st: &mut State, auto_depth: bool, width: u32, height: u32) {
    // Wine: dlls/wined3d/device.c wined3d_device_reset ends a scene in progress.
    // provenance: wine-informed dlls/wined3d/device.c wined3d_device_reset
    st.in_scene = false;
    st.color_key = None;
    let f = |v: f32| v.to_bits();
    let mut r = vec![0u32; 256];
    let set = |r: &mut Vec<u32>, k: usize, v: u32| r[k] = v;
    set(&mut r, 7, auto_depth as u32); // ZENABLE
    set(&mut r, 8, 3); // FILLMODE solid
    set(&mut r, 9, 2); // SHADEMODE gouraud
    set(&mut r, 14, 1); // ZWRITEENABLE
    set(&mut r, 16, 1); // LASTPIXEL
    set(&mut r, 19, 2); // SRCBLEND one
    set(&mut r, 20, 1); // DESTBLEND zero
    set(&mut r, 22, 3); // CULLMODE ccw
    set(&mut r, 23, 4); // ZFUNC lessequal
    set(&mut r, 25, 8); // ALPHAFUNC always
    set(&mut r, 37, f(1.0)); // FOGEND
    set(&mut r, 38, f(1.0)); // FOGDENSITY
    for k in 53..=55 {
        set(&mut r, k, 1); // STENCIL ops keep
    }
    set(&mut r, 56, 8); // STENCILFUNC always
    set(&mut r, 58, 0xffff_ffff);
    set(&mut r, 59, 0xffff_ffff);
    set(&mut r, 60, 0xffff_ffff); // TEXTUREFACTOR
    set(&mut r, 136, 1); // CLIPPING
    set(&mut r, 137, 1); // LIGHTING
    set(&mut r, 141, 1); // COLORVERTEX
    set(&mut r, 142, 1); // LOCALVIEWER
    set(&mut r, 145, 1); // DIFFUSEMATERIALSOURCE color1
    set(&mut r, 146, 2); // SPECULARMATERIALSOURCE color2
    set(&mut r, 154, f(1.0)); // POINTSIZE
    set(&mut r, 155, f(1.0)); // POINTSIZE_MIN
    set(&mut r, 158, f(1.0)); // POINTSCALE_A
    set(&mut r, 161, 1); // MULTISAMPLEANTIALIAS
    set(&mut r, 162, 0xffff_ffff); // MULTISAMPLEMASK
    set(&mut r, 166, f(64.0)); // POINTSIZE_MAX
    set(&mut r, 168, 0xf); // COLORWRITEENABLE
    set(&mut r, 171, 1); // BLENDOP add
    set(&mut r, 172, 3); // POSITIONDEGREE cubic
    set(&mut r, 173, 1); // NORMALDEGREE linear
    set(&mut r, 178, f(1.0)); // MINTESSELLATIONLEVEL
    set(&mut r, 179, f(1.0)); // MAXTESSELLATIONLEVEL
    // Wine: wined3d/stateblock.c init_default_render_states: ADAPTIVETESS_Z 1.0, X, Y and W 0.
    set(&mut r, 182, f(1.0)); // ADAPTIVETESS_Z
    for k in 186..=188 {
        set(&mut r, k, 1); // CCW_STENCIL ops keep
    }
    set(&mut r, 189, 8); // CCW_STENCILFUNC always
    for k in 190..=192 {
        set(&mut r, k, 0xf); // COLORWRITEENABLE1-3
    }
    set(&mut r, 193, 0xffff_ffff); // BLENDFACTOR
    set(&mut r, 207, 2); // SRCBLENDALPHA one
    set(&mut r, 208, 1); // DESTBLENDALPHA zero
    set(&mut r, 209, 1); // BLENDOPALPHA add
    *st.render_states = r;
    // Wine: wined3d_stateblock_reset zeroes it with the rest of the state.
    st.base_vertex_index = 0;
    st.stage_states = (0..8)
        .map(|i| {
            let mut t = [0u32; 33];
            t[1] = if i == 0 { 4 } else { 1 }; // COLOROP modulate / disable
            t[2] = 2; // COLORARG1 texture
            t[3] = 1; // COLORARG2 current
            t[4] = if i == 0 { 2 } else { 1 }; // ALPHAOP selectarg1 / disable
            t[5] = 2;
            t[6] = 1;
            t[11] = i; // TEXCOORDINDEX
            t[26] = 1; // COLORARG0 current
            t[27] = 1;
            t[28] = 1; // RESULTARG current
            t
        })
        .collect::<Vec<_>>()
        .into();
    st.sampler_states = (0..20)
        .map(|_| {
            let mut t = [0u32; 14];
            t[1] = 1; // ADDRESSU wrap
            t[2] = 1;
            t[3] = 1;
            t[5] = 1; // MAGFILTER point
            t[6] = 1; // MINFILTER point
            t[10] = 1; // MAXANISOTROPY
            t
        })
        .collect::<Vec<_>>()
        .into();
    st.transforms.clear();
    *st.vs_const_f = vec![[0.0; 4]; 256];
    *st.ps_const_f = vec![[0.0; 4]; 224];
    *st.vs_const_i = vec![[0; 4]; 16];
    *st.ps_const_i = vec![[0; 4]; 16];
    *st.vs_const_b = vec![0; 16];
    *st.ps_const_b = vec![0; 16];
    st.material = [0.0; 17];
    st.lights.clear();
    st.scissor = [0, 0, width as i32, height as i32];
    st.clip_planes = Default::default();
    st.viewport = [0, 0, width, height, 0, 1.0f32.to_bits()];
    st.textures.clear();
    st.streams.clear();
    st.stream_freq = [1; 16];
    st.indices = 0;
    st.vertex_declaration = 0;
    st.fvf = 0;
    st.use_decl = false;
    st.vertex_shader = 0;
    st.pixel_shader = 0;
}

/// Whether a surface lives in GL (render targets, depth buffers, back buffers, or offscreen-plain
/// surfaces written in GL by StretchRect) rather than only in guest memory.
fn gl_backed(st: &State, surface: u32) -> bool {
    st.objects.get(&surface).is_some_and(|o| {
        o.usage & (D3DUSAGE_RENDERTARGET | D3DUSAGE_DEPTHSTENCIL) != 0 || o.gl_written
    })
}

/// Before a Present takes the device's lock: wait for the page to finish the frames sent, with
/// the turn given up (wgpu/rec.rs `wait_idle`).
fn wait_page() {
    // THESEUS_PRESENT_WAIT=1 turns this on; off, the frame's send waits with the turn held, as
    // before (it changes every d3d9 game's Present timing, so it starts off until measured).
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| host::env_var("THESEUS_PRESENT_WAIT").as_deref() == Some("1")) {
        return;
    }
    crate::ddraw::without_api_lock(|| {
        wgpu::wait_idle();
        #[cfg(target_family = "wasm")]
        crate::opengl32::remote::wait_idle();
    });
}

/// MaxUserClipPlanes in the caps (device_caps) on both GL and WebGPU backends.
const MAX_USER_CLIP_PLANES: u32 = 6;

/// MaxUserClipPlanes as the caps report it (6 on both GL and WebGPU backends).
fn max_user_clip_planes() -> u32 {
    MAX_USER_CLIP_PLANES
}

/// The slot Set/GetClipPlane use for `index`: Wine's d3d9 min(index, max_user_clip_planes - 1),
/// unsigned, so with no planes in the caps every index has its own (device.c test_clip_planes_limits:
/// 2 * D3DMAXUSERCLIPPLANES of them read back as set); kept within the state's slots.
// provenance: wine-informed dlls/d3d9/device.c d3d9_device_SetClipPlane
fn clip_plane_slot(index: u32) -> usize {
    (index.min(max_user_clip_planes().wrapping_sub(1)) as usize).min(stateblock::CLIP_PLANES - 1)
}

/// A state block object for `b` (CreateStateBlock with its type, EndStateBlock with 0): it holds
/// a reference on the device (Wine: d3d9/stateblock.c stateblock_init).
fn new_stateblock(ctx: &mut Context, mut b: StateBlock, ty: u32) -> u32 {
    let device = lock().device;
    b.device = device;
    let sb = create(
        ctx,
        Kind::StateBlock,
        Object {
            format: ty,
            ..Default::default()
        },
    );
    // A d3d9 device's block holds its device through `owner` (create), given back on its last
    // Release; d3d8's keeps it in `device` (d3d8/mod.rs takes it: d3d8's state blocks are
    // handles that hold none).
    let mut st = lock();
    let owned = st.objects.get(&sb).is_some_and(|o| o.owner != 0);
    if owned {
        b.device = 0;
    }
    st.stateblocks.insert(sb, b);
    if device != 0 && !owned {
        addref_locked(&mut st, device);
    }
    sb
}

pub fn lock() -> Lock {
    LockedState::from_or_init_ranked(
        &STATE,
        crate::gil::lock_audit::D3D_GDI_AUDIO,
        "d3d9::STATE",
        Default::default,
    )
}

fn heap_alloc(ctx: &mut Context, size: u32) -> u32 {
    kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, size.max(4))
}

fn heap_free(ctx: &mut Context, addr: u32) {
    kernel32::lock().process_heap.free(&mut ctx.memory, addr);
}

/// A new object of `kind`: its interface pointer (vtable from the interface's exports).
pub fn create(ctx: &mut Context, kind: Kind, mut obj: Object) -> u32 {
    // On a d3d8 device the objects d3d8 hands out get d3d8's interfaces (d3d8/mod.rs).
    let this = match crate::d3d8::new_object(ctx, kind) {
        Some(this) => this,
        None => create_d3d9(ctx, kind),
    };
    obj.refs = 1;
    obj.kind = Some(kind);
    let mut st = lock();
    // A d3d9/d3d8 device's COM resources hold a reference on it (Wine: d3d9/d3d8 texture.c,
    // buffer.c, surface.c, swapchain.c, volume.c: AddRef on parent device). In d3d8, shaders
    // and state blocks are DWORD handles rather than COM objects, so they hold no device ref.
    // A texture's levels hold none: their AddRef/Release forward to their container.
    let device = st.device;
    let holds_device = !matches!(kind, Kind::D3D | Kind::Device)
        && (!st.d3d8
            || !matches!(
                kind,
                Kind::VertexDeclaration | Kind::VertexShader | Kind::PixelShader | Kind::StateBlock
            ));
    if holds_device
        && obj.parent == 0
        && st
            .objects
            .get(&device)
            .is_some_and(|d| d.kind == Some(Kind::Device))
    {
        obj.owner = device;
        obj.owner_gen = st.device_gen;
        if let Some(d) = st.objects.get_mut(&device) {
            d.refs = d.refs.saturating_add(1);
        }
    }
    st.objects.insert(this, obj);
    this
}

/// `this` becomes device-owned with no program references (create_implicit, SetFVF's
/// declarations): the device reference `create` took for it is given back. Call with the state
/// locked; nothing is freed.
fn disown(st: &mut State, this: u32) {
    let Some(o) = st.objects.get_mut(&this) else {
        return;
    };
    o.refs = 0;
    o.implicit = true;
    let owner = o.owner;
    if let Some(d) = st.objects.get_mut(&owner) {
        d.refs = d.refs.saturating_sub(1);
    }
}

fn create_d3d9(ctx: &mut Context, kind: Kind) -> u32 {
    match kind {
        Kind::D3D => IDirect3D9::new(ctx),
        Kind::Device => IDirect3DDevice9::new(ctx),
        Kind::SwapChain => IDirect3DSwapChain9::new(ctx),
        Kind::Surface => IDirect3DSurface9::new(ctx),
        Kind::Volume => IDirect3DVolume9::new(ctx),
        Kind::VertexBuffer => IDirect3DVertexBuffer9::new(ctx),
        Kind::IndexBuffer => IDirect3DIndexBuffer9::new(ctx),
        Kind::Texture => IDirect3DTexture9::new(ctx),
        Kind::CubeTexture => IDirect3DCubeTexture9::new(ctx),
        Kind::VolumeTexture => IDirect3DVolumeTexture9::new(ctx),
        Kind::VertexDeclaration => IDirect3DVertexDeclaration9::new(ctx),
        Kind::VertexShader => IDirect3DVertexShader9::new(ctx),
        Kind::PixelShader => IDirect3DPixelShader9::new(ctx),
        Kind::StateBlock => IDirect3DStateBlock9::new(ctx),
        Kind::Query => IDirect3DQuery9::new(ctx),
    }
}

/// Work deferred out of `free_locked` until `d3d9::STATE` (rank 33) is unlocked:
/// - `freed_devices`: `Kind::Device` addresses needing `d3d8::on_device_freed` (which acquires
///   `d3d8::HANDLES`, rank 31, and re-enters `d3d9::release`, rank 33) followed by `heap_free`
///   so the device address cannot be reused before `d3d8` clears its handle table.
/// - `com_releases`: guest `IUnknown::Release` callbacks collected from `private_data` (guest
///   code cannot run under locks).
#[derive(Default)]
struct Deferred {
    freed_devices: Vec<u32>,
    com_releases: Vec<u32>,
}

/// Run deferred `d3d8::on_device_freed` cleanups and guest `IUnknown::Release` callbacks collected
/// during `free_locked`. Always called with `d3d9::STATE` unlocked.
fn drain_com_releases(ctx: &mut Context, deferred: Deferred) {
    for dev in deferred.freed_devices {
        crate::d3d8::on_device_freed(ctx, dev);
        heap_free(ctx, dev);
    }
    for obj in deferred.com_releases {
        com_release(ctx, obj);
    }
}

/// Follow `parent` links (a texture's level counts on its texture) under `st`.
fn root_object(st: &State, mut this: u32) -> u32 {
    while let Some(o) = st.objects.get(&this) {
        if o.parent == 0 {
            break;
        }
        this = o.parent;
    }
    this
}

/// Reference counts follow Wine's d3d9: a texture's level surfaces count on their texture
/// (AddRef/Release of a level is the texture's); the device's own objects (implicit swap chain,
/// back buffer, automatic depth stencil) start at 0 references and are never freed here, so a
/// game's GetBackBuffer + Release pair returns to 0 (games check Release's result: Hitman clears
/// its pointer only when Release returns 0, and asserts on a stale one).
fn addref_locked(st: &mut State, this: u32) -> u32 {
    let target = root_object(st, this);
    let Some(o) = st.objects.get_mut(&target) else {
        return 0;
    };
    o.refs = o.refs.saturating_add(1);
    let refs = o.refs;
    // The first reference takes one on the device (Wine: d3d9/surface.c d3d9_surface_AddRef,
    // swapchain.c d3d9_swapchain_AddRef, texture.c d3d9_texture_2d_AddRef: `if (refcount == 1)
    // IDirect3DDevice9Ex_AddRef(parent_device)`): a device's own back buffer, depth stencil and
    // swap chain start with none, so GetBackBuffer counts on the device.
    let owner = if refs == 1 && o.kind != Some(Kind::Device) {
        o.owner
    } else {
        0
    };
    if owner != 0 {
        addref_locked(st, owner);
    }
    refs
}

pub fn addref(this: u32) -> u32 {
    addref_locked(&mut lock(), this)
}

/// A binding changed from `old` to `new` under `st`: the device takes `new`'s bind reference
/// and releases `old`'s in the same locked section as the binding update (H54), matching Wine's
/// single `wined3d_mutex_lock` (dlls/d3d9/device.c:2839-2852). Any guest `IUnknown::Release`
/// callbacks from destroyed objects' private data are appended to `deferred` to run after unlock.
fn rebind_locked(ctx: &mut Context, st: &mut State, old: u32, new: u32, deferred: &mut Deferred) {
    if old == new {
        return;
    }
    if new != 0 {
        bind_ref_locked(st, new);
    }
    if old != 0 {
        bind_unref_locked(ctx, st, old, deferred);
    }
}

/// The device takes a reference of its own on `this` (a binding): it stays alive, but the
/// program's count (AddRef/Release) doesn't change.
fn bind_ref_locked(st: &mut State, this: u32) {
    let target = root_object(st, this);
    if let Some(o) = st.objects.get_mut(&target) {
        o.binds = o.binds.saturating_add(1);
    }
}

pub(crate) fn bind_ref(this: u32) {
    bind_ref_locked(&mut lock(), this);
}

/// The device lets go of a reference `bind_ref` took; the object goes once neither the
/// program nor the device holds it.
fn bind_unref_locked(ctx: &mut Context, st: &mut State, this: u32, deferred: &mut Deferred) {
    let target = root_object(st, this);
    let Some(o) = st.objects.get_mut(&target) else {
        return;
    };
    o.binds = o.binds.saturating_sub(1);
    if o.refs > 0 || o.binds > 0 || o.implicit {
        return;
    }
    free_locked(ctx, st, target, deferred);
}

pub(crate) fn bind_unref(ctx: &mut Context, this: u32) {
    let mut deferred = Deferred::default();
    {
        let mut st = lock();
        bind_unref_locked(ctx, &mut st, this, &mut deferred);
    }
    drain_com_releases(ctx, deferred);
}

fn release_locked(ctx: &mut Context, st: &mut State, this: u32, deferred: &mut Deferred) -> u32 {
    let target = root_object(st, this);
    let Some(o) = st.objects.get_mut(&target) else {
        return 0;
    };
    // Wine: d3d9/surface.c d3d9_surface_Release, swapchain.c d3d9_swapchain_Release: an object
    // with no references stays at 0 (a device's own surfaces and swap chain).
    let Some(refs) = o.refs.checked_sub(1) else {
        return 0;
    };
    o.refs = refs;
    // The last reference gives back the device's (taken in `create` or `addref`), after the
    // object goes, "as it may cause the device to be destroyed" (Wine: d3d9_surface_Release).
    let owner = if refs == 0 && o.kind != Some(Kind::Device) {
        o.owner
    } else {
        0
    };
    let keep = refs > 0 || o.binds > 0 || o.implicit;
    if !keep {
        free_locked(ctx, st, target, deferred);
    }
    if owner != 0 {
        release_locked(ctx, st, owner, deferred);
    }
    refs
}

pub fn release(ctx: &mut Context, this: u32) -> u32 {
    let mut deferred = Deferred::default();
    let refs = {
        let mut st = lock();
        release_locked(ctx, &mut st, this, &mut deferred)
    };
    drain_com_releases(ctx, deferred);
    refs
}

/// Free an object, its memory and its children (a texture's levels) under `st`. Guest
/// `IUnknown::Release` calls from `private_data` are appended to `deferred` so they run after
/// `d3d9::STATE` is unlocked. Lock ranks strictly ascend: `d3d9::STATE` (33) -> `user32::STATE`
/// (35) -> `gdi32::STATE` (36) -> `kernel32::STATE` (40) -> `HEAP_SHELL` (50).
fn free_locked(ctx: &mut Context, st: &mut State, this: u32, deferred: &mut Deferred) {
    // Wine: d3d9 resource cleanup (wined3d_private_store_cleanup): the private data goes, and
    // the references it held.
    let keys: Vec<_> = st
        .private_data
        .keys()
        .filter(|k| k.0 == this)
        .copied()
        .collect();
    for k in keys {
        if let Some((true, bytes)) = st.private_data.remove(&k) {
            deferred.com_releases.push(private_object(&bytes));
        }
    }
    drop_surface_dcs_locked(st, this);
    let Some(o) = st.objects.remove(&this) else {
        return;
    };
    // A later object may get the same address: it isn't this level's upload.
    st.uploaded.retain(|&(s, _)| s != this);
    st.queries.remove(&this);
    let block = st.stateblocks.remove(&this);
    // A state block lets go of what it holds, and of the device (Wine: d3d9/stateblock.c
    // d3d9_stateblock_Release: wined3d_stateblock_decref, IDirect3DDevice9Ex_Release).
    if let Some(b) = block {
        for held in b.held() {
            bind_unref_locked(ctx, st, held, deferred);
        }
        if b.device != 0 {
            release_locked(ctx, st, b.device, deferred);
        }
    }
    backend::forget(this);
    // The device gone, its window's GDI pixels show again (a program back to GDI after its
    // device) unless another live device presents there.
    if o.kind == Some(Kind::Device) {
        // The device lets go of its IDirect3D8/IDirect3D9 (Wine: d3d8_device_Release,
        // d3d9_device_Release).
        if o.owner != 0 {
            release_locked(ctx, st, o.owner, deferred);
        }
        // Defer `d3d8::on_device_freed` (rank 31 `d3d8::HANDLES` + re-entrant `d3d9::release`)
        // and `heap_free(this)` until `d3d9::STATE` (rank 33) is unlocked.
        deferred.freed_devices.push(this);
        crate::user32::set_device_window(this, None);
        if st.device == this {
            if holds_resources(st) {
                crate::faked::faked!(
                    "d3d9",
                    "IDirect3DDevice9::Release: what the program released while bound outlives the device (its bindings aren't let go of; issue 1968)"
                );
            }
            st.device = 0;
        }
    }
    if !o.slab_backed {
        let ptr = if o.alloc_base != 0 {
            o.alloc_base
        } else {
            o.data
        };
        if ptr != 0 {
            heap_free(ctx, ptr);
        }
    }
    let chain = o.kind == Some(Kind::SwapChain);
    for child in o.children {
        // A swap chain's back buffer that the program or a binding still holds outlives the
        // chain, as in Wine (d3d9/surface.c d3d9_surface_AddRef/Release incref/decref
        // surface->swapchain, so the wined3d chain and its back buffers stay until the
        // surface's last Release): it is no longer the device's own (`implicit`), so its last
        // Release or unbind frees it and gives back its device reference. A texture's levels
        // count on the texture and go with it.
        if chain && detach_held_locked(st, child) {
            continue;
        }
        free_locked(ctx, st, child, deferred);
    }
    if o.kind != Some(Kind::Device) {
        heap_free(ctx, this);
    }
}

pub(crate) fn free(ctx: &mut Context, this: u32) {
    let mut deferred = Deferred::default();
    {
        let mut st = lock();
        free_locked(ctx, &mut st, this, &mut deferred);
    }
    drain_com_releases(ctx, deferred);
}

/// A freed swap chain's back buffer `this`: if it is still held (program references or
/// bindings), it stops being device-owned and stays; true then.
fn detach_held_locked(st: &mut State, this: u32) -> bool {
    let Some(o) = st.objects.get_mut(&this) else {
        return false;
    };
    if o.refs == 0 && o.binds == 0 {
        return false;
    }
    o.implicit = false;
    o.detached = true;
    true
}

/// The video memory the adapter reports (D3D9's GetAvailableTextureMem before anything is made).
pub(crate) const VIDMEM_BYTES: u32 = 256 << 20;

/// GetAvailableTextureMem: the adapter's memory less what D3DPOOL_DEFAULT surfaces, volumes and
/// buffers take (Wine: dlls/wined3d/device.c wined3d_device_get_available_texture_mem;
/// resource.c wined3d_resource_init/resource_cleanup count resources with no CPU access, which
/// d3d9 gives its default pool: d3d9_private.h wined3daccess_from_d3dpool; tests/device.c
/// test_vidmem_accounting). Wine marks textures, buffers and, of the standalone surfaces, only
/// CreateOffscreenPlainSurface's for accounting (WINED3DUSAGE_VIDMEM_ACCOUNTING: d3d9/texture.c,
/// buffer.c, device.c d3d9_device_CreateOffscreenPlainSurface); CreateRenderTarget and
/// CreateDepthStencilSurface surfaces are counted here too, which differs from Wine and is
/// unverified against Windows (logged with faked!). Unlike Wine, a creation past the total isn't
/// refused with D3DERR_OUTOFVIDEOMEMORY (the browser's GPU memory isn't this number); it
/// reports 0.
fn available_texture_mem(st: &State) -> u32 {
    let mut standalone_target = false;
    let used = st
        .objects
        .iter()
        .filter(|(h, o)| {
            // Only count resources belonging to the current device so objects left bound on a
            // previously destroyed device don't permanently drain a new device's video memory
            // (Wine: dlls/d3d9/tests/device.c test_vidmem_accounting).
            let same_device = st.device == 0
                || (object_device(st, **h) == st.device
                    && (st.device_gen == 0 || object_device_gen(st, **h) == st.device_gen));
            standalone_target |= same_device
                && !o.implicit
                && !o.detached
                && o.pool == D3DPOOL_DEFAULT
                && o.kind == Some(Kind::Surface)
                && o.parent == 0
                && o.usage & (D3DUSAGE_RENDERTARGET | D3DUSAGE_DEPTHSTENCIL) != 0;
            // A device's own surfaces (back buffers, the automatic depth buffer: implicit) aren't
            // counted, as in Wine (dlls/wined3d/swapchain.c swapchain_create_texture makes them
            // with usage 0, no WINED3DUSAGE_VIDMEM_ACCOUNTING).
            same_device
                && !o.implicit
                && !o.detached
                && o.pool == D3DPOOL_DEFAULT
                && matches!(
                    o.kind,
                    Some(Kind::Surface | Kind::Volume | Kind::VertexBuffer | Kind::IndexBuffer)
                )
        })
        .fold(0u64, |n, (_, o)| n.saturating_add(u64::from(o.size)));
    if standalone_target {
        crate::faked::faked!(
            kind: "differs",
            "d3d9",
            "GetAvailableTextureMem: CreateRenderTarget/CreateDepthStencilSurface surfaces are counted (Wine doesn't count them; Windows unverified)"
        );
    }
    if used > u64::from(VIDMEM_BYTES) {
        crate::faked::faked!(
            "d3d9",
            "GetAvailableTextureMem: default-pool resources past the reported video memory aren't refused (Wine: D3DERR_OUTOFVIDEOMEMORY); 0 reported"
        );
    }
    u32::try_from(u64::from(VIDMEM_BYTES).saturating_sub(used)).unwrap_or(0)
}

/// Whether a vertex or index buffer may be made with this usage and pool.
// Wine: dlls/d3d9/buffer.c vertexbuffer_init, indexbuffer_init.
fn buffer_args_valid(usage: u32, pool: u32) -> bool {
    pool != D3DPOOL_SCRATCH && usage & (D3DUSAGE_RENDERTARGET | D3DUSAGE_DEPTHSTENCIL) == 0
}

/// A device-owned object: no references until the game takes one.
fn create_implicit(ctx: &mut Context, kind: Kind, obj: Object) -> u32 {
    let this = create(ctx, kind, obj);
    disown(&mut lock(), this);
    this
}

/// QueryInterface for any interface of this object: the object itself (the game asks for
/// interfaces the object has, IUnknown or a base interface), with the IID logged.
// provenance: wine-informed dlls/d3d9/*.c d3d9_*_QueryInterface
fn query_interface_locked(
    ctx: &mut Context,
    st: &mut State,
    this: u32,
    riid: u32,
    ppv: u32,
) -> u32 {
    const E_POINTER: u32 = 0x8000_4003;
    if riid == 0 || ppv == 0 {
        return E_POINTER;
    }
    let iid: [u8; 16] = ctx.memory.read(riid);
    log::debug!("d3d9: QueryInterface({this:#x}, {iid:02x?})");
    // The object's own interface, those it derives from and IUnknown; anything else is
    // E_NOINTERFACE with a null pointer (d3d9ex.c: no IDirect3D9Ex/IDirect3DDevice9Ex/
    // IDirect3DSwapChain9Ex from the plain objects; device.c: a volume isn't a resource, a
    // volume's GetContainer(IID_IDirect3DVolume9) fails).
    let kind = st.objects.get(&this).and_then(|o| o.kind);
    let (iface, has): (&str, &[&str]) = match kind {
        Some(Kind::D3D) => ("IDirect3D9", &[]),
        Some(Kind::Device) => ("IDirect3DDevice9", &[]),
        Some(Kind::SwapChain) => ("IDirect3DSwapChain9", &[]),
        Some(Kind::Surface) => ("IDirect3DSurface9", &["IDirect3DResource9"]),
        Some(Kind::Volume) => ("IDirect3DVolume9", &[]),
        Some(Kind::VertexBuffer) => ("IDirect3DVertexBuffer9", &["IDirect3DResource9"]),
        Some(Kind::IndexBuffer) => ("IDirect3DIndexBuffer9", &["IDirect3DResource9"]),
        Some(Kind::Texture) => (
            "IDirect3DTexture9",
            &["IDirect3DBaseTexture9", "IDirect3DResource9"],
        ),
        Some(Kind::CubeTexture) => (
            "IDirect3DCubeTexture9",
            &["IDirect3DBaseTexture9", "IDirect3DResource9"],
        ),
        Some(Kind::VolumeTexture) => (
            "IDirect3DVolumeTexture9",
            &["IDirect3DBaseTexture9", "IDirect3DResource9"],
        ),
        Some(Kind::VertexDeclaration) => ("IDirect3DVertexDeclaration9", &[]),
        Some(Kind::VertexShader) => ("IDirect3DVertexShader9", &[]),
        Some(Kind::PixelShader) => ("IDirect3DPixelShader9", &[]),
        Some(Kind::StateBlock) => ("IDirect3DStateBlock9", &[]),
        Some(Kind::Query) => ("IDirect3DQuery9", &[]),
        None => ("IDirect3D9 object", &[]),
    };
    let name = crate::faked::guid_name(&iid).map(|n| n.strip_prefix("IID_").unwrap_or(n));
    if !name.is_some_and(|n| n == "IUnknown" || n == iface || has.contains(&n)) {
        ctx.memory.write::<u32>(ppv, 0);
        return E_NOINTERFACE;
    }
    addref_locked(st, this);
    ctx.memory.write::<u32>(ppv, this);
    S_OK
}

fn query_interface(ctx: &mut Context, this: u32, riid: u32, ppv: u32) -> u32 {
    query_interface_locked(ctx, &mut lock(), this, riid, ppv)
}

/// (block width, block height, bytes per block) of a format:
/// - DXT1: 4x4 = 8 bytes; DXT2..5: 4x4 = 16 bytes
/// - YUY2 / UYVY / R8G8_B8G8 / G8R8_G8B8: 2x1 = 4 bytes
/// - All other formats: 1x1 = bpp bytes.
// Wine: dlls/wined3d/utils.c format_block_info
pub fn format_block_dim(format: u32) -> (u32, u32, u32) {
    const D3DFMT_UYVY: u32 = u32::from_le_bytes(*b"UYVY");
    const D3DFMT_YUY2: u32 = u32::from_le_bytes(*b"YUY2");
    const D3DFMT_R8G8_B8G8: u32 = u32::from_le_bytes(*b"RGBG");
    const D3DFMT_G8R8_G8B8: u32 = u32::from_le_bytes(*b"GRGB");
    match format {
        D3DFMT_DXT1 => (4, 4, 8),
        D3DFMT_DXT2 | D3DFMT_DXT3 | D3DFMT_DXT4 | D3DFMT_DXT5 => (4, 4, 16),
        D3DFMT_UYVY | D3DFMT_YUY2 | D3DFMT_R8G8_B8G8 | D3DFMT_G8R8_G8B8 => (2, 1, 4),
        20 => (1, 1, 3),
        21 | 22 | 31 | 32 | 33 | 34 | 35 | 62 | 63 | 64 | 67 | 71 | 75 | 77 | 79 | 82 | 83 | 84
        | 102 | 112 | 114 => (1, 1, 4),
        23..=27 | 29 | 30 | 40 | 51 | 60 | 61 | 70 | 73 | 80 | 81 | 101 | 111 => (1, 1, 2),
        28 | 41 | 50 | 52 => (1, 1, 1),
        36 | 110 | 113 | 115 => (1, 1, 8),
        116 => (1, 1, 16),
        _ => {
            log::warn!("d3d9: unknown format {format:#x}, taken as 4 bytes per pixel");
            (1, 1, 4)
        }
    }
}

/// (block width in pixels, bytes per block) of a format.
pub fn format_block(format: u32) -> (u32, u32) {
    let (bw, _, bytes) = format_block_dim(format);
    (bw, bytes)
}

/// (pitch, bytes) of a `width` x `height` image of `format`.
/// Uncompressed formats align row pitch to 4 bytes (Wine: dlls/wined3d/resource.c
/// wined3d_format_calculate_pitch). Saturating: a size image_fits refuses is never made.
pub fn image_size(format: u32, width: u32, height: u32) -> (u32, u32) {
    let (bw, bh, bytes) = format_block_dim(format);
    let raw_pitch = width.div_ceil(bw).max(1).saturating_mul(bytes);
    let pitch = if bw == 1 && bh == 1 {
        raw_pitch.saturating_add(3) & !3
    } else {
        raw_pitch
    };
    (pitch, pitch.saturating_mul(height.div_ceil(bh).max(1)))
}

/// wined3d's WINEDDERR_INVALIDRECT (MAKE_WINED3DHRESULT(150), DDERR_INVALIDRECT's value).
const WINEDDERR_INVALIDRECT: u32 = 0x8876_0096;

/// Whether an image of this size has a size in bytes at all (image_size doesn't overflow), with
/// `depth` slices: a guest asking for a 100000x100000 surface gets D3DERR_INVALIDCALL, as from a
/// driver, not a size that wrapped (a small buffer the program then writes far past) or, with
/// overflow checks, a panic.
pub(crate) fn image_fits(format: u32, width: u32, height: u32, depth: u32) -> bool {
    let (bw, bh, bytes) = format_block_dim(format);
    let align = |p: u32| -> Option<u32> {
        if bw == 1 && bh == 1 {
            p.checked_add(3).map(|v| v & !3)
        } else {
            Some(p)
        }
    };
    width
        .div_ceil(bw)
        .max(1)
        .checked_mul(bytes)
        .and_then(align)
        .and_then(|pitch| pitch.checked_mul(height.div_ceil(bh).max(1)))
        .and_then(|slice| slice.checked_mul(depth.max(1)))
        .is_some()
}

/// Whether a swap chain's back buffer and, with EnableAutoDepthStencil, its depth surface have
/// a size in bytes (image_fits): one too large for memory is D3DERR_INVALIDCALL, as for any
/// surface (issue 1046), not a size that wrapped. Wine: dlls/wined3d/swapchain.c
/// swapchain_create_texture makes the back buffers and the auto depth stencil as textures,
/// whose creation fails on such a size, and the swap chain with them.
fn swapchain_fits(pp: &[u32; 14]) -> bool {
    let max_se = if lock().d3d8 { 4 } else { 3 };
    let (count, effect, interval) = (pp[3], pp[6], pp[13]);
    // Wine: dlls/d3d9/swapchain.c wined3d_swapchain_desc_from_d3d9: valid swap effect, at most
    // 3 back buffers (1 for COPY/COPY_VSYNC), and a valid presentation interval.
    if effect == 0 || effect > max_se {
        return false;
    }
    if count > 3 || ((effect == 3 || effect == 4) && count > 1) {
        return false;
    }
    if !matches!(interval, 0 | 1 | 2 | 4 | 8 | 0x8000_0000) {
        return false;
    }
    if pp[4] != 0 {
        crate::faked::faked!(
            "d3d9",
            "CreateDevice/Reset/CreateAdditionalSwapChain with a multisample type: D3DERR_INVALIDCALL (no multisample type is available)"
        );
        return false;
    }
    let fits =
        image_fits(pp[2], pp[0], pp[1], 1) && (pp[9] == 0 || image_fits(pp[10], pp[0], pp[1], 1));
    if !fits {
        log::warn!(
            "d3d9: a {}x{} back buffer (format {}, depth {} format {}): beyond memory",
            pp[0],
            pp[1],
            pp[2],
            pp[9],
            pp[10]
        );
    }
    fits
}

/// Convert an IEEE 754 f32 to IEEE 754 binary16 (round-to-nearest-even).
pub(crate) fn f32_to_f16(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32;
    let frac = bits & 0x007f_ffff;
    if exp == 0xff {
        // Inf or NaN.
        return sign
            | 0x7c00
            | if frac != 0 {
                0x0200 | ((frac >> 13) as u16)
            } else {
                0
            };
    }
    let unbiased = exp.wrapping_sub(127);
    if unbiased > 15 {
        return sign | 0x7c00;
    }
    if unbiased < -24 {
        return sign;
    }
    if unbiased < -14 {
        // Subnormal f16.
        let mant = frac | 0x0080_0000;
        let shift = (-14i32)
            .wrapping_sub(unbiased)
            .cast_unsigned()
            .wrapping_add(13);
        let half = 1u32.checked_shl(shift.saturating_sub(1)).unwrap_or(0);
        let mask = 1u32.checked_shl(shift).unwrap_or(0).wrapping_sub(1);
        let rem = mant & mask;
        let mut out = mant.checked_shr(shift).unwrap_or(0);
        if rem > half || (rem == half && (out & 1) != 0) {
            out = out.wrapping_add(1);
        }
        return sign | (out as u16);
    }
    let h_exp = unbiased.wrapping_add(15).cast_unsigned();
    let mut h_frac = frac >> 13;
    let rem = frac & 0x1fff;
    if rem > 0x1000 || (rem == 0x1000 && (h_frac & 1) != 0) {
        h_frac = h_frac.wrapping_add(1);
        if h_frac == 0x0400 {
            let next_exp = h_exp.wrapping_add(1);
            if next_exp >= 31 {
                return sign | 0x7c00;
            }
            return sign | ((next_exp as u16) << 10);
        }
    }
    sign | ((h_exp as u16) << 10) | (h_frac as u16)
}

// provenance: wine-informed dlls/wined3d/utils.c wined3d_format_convert_from_float
/// D3DCOLOR `color` packed in `format`: (bytes per pixel, the pixel's little-endian bytes), for
/// normalised integer and float colour formats (integer channels rounded to their bits as Wine's
/// wined3d_format_convert_from_float: c / 255 * max + 0.5); None for unsupported formats.
// Wine: dlls/d3d9/tests/visual.c test_color_fill (integer and float format packing)
pub(crate) fn fill_value(format: u32, color: u32) -> Option<(u32, [u8; 16])> {
    use format::fmt;
    // D3DCOLOR: A8R8G8B8.
    let c = [
        (color >> 16) & 0xff,
        (color >> 8) & 0xff,
        color & 0xff,
        color >> 24,
    ];
    let [r, g, b, a] = c.map(|v| v as f32 / 255.0);
    match format {
        fmt::R16F => {
            let [r0, r1] = f32_to_f16(r).to_le_bytes();
            return Some((2, [r0, r1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        }
        fmt::G16R16F => {
            let [r0, r1] = f32_to_f16(r).to_le_bytes();
            let [g0, g1] = f32_to_f16(g).to_le_bytes();
            return Some((4, [r0, r1, g0, g1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        }
        fmt::A16B16G16R16F => {
            let [r0, r1] = f32_to_f16(r).to_le_bytes();
            let [g0, g1] = f32_to_f16(g).to_le_bytes();
            let [b0, b1] = f32_to_f16(b).to_le_bytes();
            let [a0, a1] = f32_to_f16(a).to_le_bytes();
            return Some((8, [r0, r1, g0, g1, b0, b1, a0, a1, 0, 0, 0, 0, 0, 0, 0, 0]));
        }
        fmt::R32F => {
            let [r0, r1, r2, r3] = r.to_le_bytes();
            return Some((4, [r0, r1, r2, r3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        }
        fmt::G32R32F => {
            let [r0, r1, r2, r3] = r.to_le_bytes();
            let [g0, g1, g2, g3] = g.to_le_bytes();
            return Some((8, [r0, r1, r2, r3, g0, g1, g2, g3, 0, 0, 0, 0, 0, 0, 0, 0]));
        }
        fmt::A32B32G32R32F => {
            let [r0, r1, r2, r3] = r.to_le_bytes();
            let [g0, g1, g2, g3] = g.to_le_bytes();
            let [b0, b1, b2, b3] = b.to_le_bytes();
            let [a0, a1, a2, a3] = a.to_le_bytes();
            return Some((
                16,
                [
                    r0, r1, r2, r3, g0, g1, g2, g3, b0, b1, b2, b3, a0, a1, a2, a3,
                ],
            ));
        }
        _ => {}
    }
    // (bytes, [(offset, bits) of red, green, blue, alpha]); bits 0: no such channel.
    let (bytes, ch): (u32, [(u32, u32); 4]) = match format {
        fmt::R8G8B8 => (3, [(16, 8), (8, 8), (0, 8), (0, 0)]),
        fmt::A8R8G8B8 => (4, [(16, 8), (8, 8), (0, 8), (24, 8)]),
        fmt::X8R8G8B8 => (4, [(16, 8), (8, 8), (0, 8), (0, 0)]),
        fmt::R5G6B5 => (2, [(11, 5), (5, 6), (0, 5), (0, 0)]),
        fmt::X1R5G5B5 => (2, [(10, 5), (5, 5), (0, 5), (0, 0)]),
        fmt::A1R5G5B5 => (2, [(10, 5), (5, 5), (0, 5), (15, 1)]),
        fmt::A4R4G4B4 => (2, [(8, 4), (4, 4), (0, 4), (12, 4)]),
        fmt::X4R4G4B4 => (2, [(8, 4), (4, 4), (0, 4), (0, 0)]),
        fmt::R3G3B2 => (1, [(5, 3), (2, 3), (0, 2), (0, 0)]),
        fmt::A8 => (1, [(0, 0), (0, 0), (0, 0), (0, 8)]),
        fmt::A8R3G3B2 => (2, [(5, 3), (2, 3), (0, 2), (8, 8)]),
        fmt::A2B10G10R10 => (4, [(0, 10), (10, 10), (20, 10), (30, 2)]),
        fmt::A8B8G8R8 => (4, [(0, 8), (8, 8), (16, 8), (24, 8)]),
        fmt::X8B8G8R8 => (4, [(0, 8), (8, 8), (16, 8), (0, 0)]),
        fmt::G16R16 => (4, [(0, 16), (16, 16), (0, 0), (0, 0)]),
        fmt::A2R10G10B10 => (4, [(20, 10), (10, 10), (0, 10), (30, 2)]),
        fmt::A16B16G16R16 => (8, [(0, 16), (16, 16), (32, 16), (48, 16)]),
        // Luminance formats: wined3d stores luminance as red.
        fmt::L8 => (1, [(0, 8), (0, 0), (0, 0), (0, 0)]),
        fmt::A8L8 => (2, [(0, 8), (0, 0), (0, 0), (8, 8)]),
        fmt::A4L4 => (1, [(0, 4), (0, 0), (0, 0), (4, 4)]),
        fmt::L16 => (2, [(0, 16), (0, 0), (0, 0), (0, 0)]),
        _ => return None,
    };
    let mut v = 0u64;
    for (&c, &(offset, bits)) in c.iter().zip(&ch) {
        if bits != 0 {
            let max = 1u64.checked_shl(bits).unwrap_or(0).wrapping_sub(1) as f32;
            let q = (c as f32 / 255.0 * max + 0.5) as u64;
            v |= q.checked_shl(offset).unwrap_or(0);
        }
    }
    let [b0, b1, b2, b3, b4, b5, b6, b7] = v.to_le_bytes();
    Some((
        bytes,
        [b0, b1, b2, b3, b4, b5, b6, b7, 0, 0, 0, 0, 0, 0, 0, 0],
    ))
}

/// The number of levels of a full mip chain down to 1x1.
fn full_chain(width: u32, height: u32, depth: u32) -> u32 {
    32 - width.max(height).max(depth).max(1).leading_zeros()
}

pub fn surface(width: u32, height: u32, format: u32, usage: u32, pool: u32, parent: u32) -> Object {
    let (_, size) = image_size(format, width, height);
    Object {
        width,
        height,
        depth: 1,
        format,
        usage,
        pool,
        size,
        parent,
        dirty: pool == D3DPOOL_SYSTEMMEM || pool == D3DPOOL_MANAGED,
        data_gen: 1,
        ..Default::default()
    }
}

/// Whether a depth-stencil format can be locked directly (D16_LOCKABLE, D32F_LOCKABLE,
/// D32_LOCKABLE).
// Wine: dlls/d3d9/device.c d3d9_device_create_surface, dlls/wined3d/utils.c
fn depth_format_lockable(format: u32) -> bool {
    const D3DFMT_D32_LOCKABLE: u32 = 84;
    matches!(
        format,
        format::fmt::D16_LOCKABLE | format::fmt::D32F_LOCKABLE | D3DFMT_D32_LOCKABLE
    )
}

/// Report that CPU writes to a lockable depth-stencil surface are not uploaded to the GPU
/// (GLES 3/WebGL2 and WebGPU do not support uploading CPU bytes directly to depth textures).
pub(crate) fn note_depth_upload_skipped(format: u32) {
    if depth_format_lockable(format) {
        crate::faked::faked!(
            "d3d9",
            "lockable depth surface CPU writes (D16_LOCKABLE/D32F_LOCKABLE) are not uploaded to the GPU"
        );
    }
}

fn object_device(st: &State, handle: u32) -> u32 {
    let Some(o) = st.objects.get(&handle) else {
        return 0;
    };
    if o.parent != 0 {
        st.objects.get(&o.parent).map_or(0, |p| p.owner)
    } else {
        o.owner
    }
}

fn object_device_gen(st: &State, handle: u32) -> u64 {
    let Some(o) = st.objects.get(&handle) else {
        return 0;
    };
    if o.parent != 0 {
        st.objects.get(&o.parent).map_or(0, |p| p.owner_gen)
    } else {
        o.owner_gen
    }
}

/// Whether `format` and `(width, height)` are valid for creating a texture or offscreen plain
/// surface of `rtype` in `pool` with `usage`.
// Wine: dlls/d3d9/texture.c d3d9_texture_init, dlls/wined3d/texture.c wined3d_texture_init
fn texture_format_valid(
    rtype: u32,
    width: u32,
    height: u32,
    usage: u32,
    format: u32,
    pool: u32,
) -> bool {
    if format == D3DFMT_UNKNOWN {
        return false;
    }
    if usage & D3DUSAGE_DYNAMIC != 0 && matches!(pool, D3DPOOL_MANAGED | D3DPOOL_SCRATCH) {
        return false;
    }
    if matches!(
        format,
        D3DFMT_DXT1 | D3DFMT_DXT2 | D3DFMT_DXT3 | D3DFMT_DXT4 | D3DFMT_DXT5
    ) && (width & 3 != 0 || height & 3 != 0)
    {
        return false;
    }
    let webgpu = backend::webgpu();
    if format_caps(format, webgpu).is_some_and(|c| c.depth_stencil) {
        if rtype == D3DRTYPE_SURFACE {
            if usage & D3DUSAGE_DEPTHSTENCIL == 0 {
                return false;
            }
        } else {
            // Games create D3DPOOL_DEFAULT 2D and cube depth textures (e.g. D24S8, D16) with
            // D3DUSAGE_DEPTHSTENCIL, usage 0, or D3DUSAGE_DYNAMIC without probing CheckDeviceFormat
            // first (which refuses depth formats as textures because hardware shadow-map comparison
            // isn't implemented). Allow valid DEFAULT 2D/cube depth textures as main does while
            // still refusing volume depth textures, non-DEFAULT pools, RENDERTARGET, and
            // DYNAMIC | DEPTHSTENCIL.
            // Wine: dlls/d3d9/tests/device.c test_resource_access, dlls/wined3d/resource.c resource_init
            return matches!(rtype, D3DRTYPE_TEXTURE | D3DRTYPE_CUBETEXTURE)
                && pool == D3DPOOL_DEFAULT
                && usage & D3DUSAGE_RENDERTARGET == 0
                && (usage & D3DUSAGE_DEPTHSTENCIL == 0 || usage & D3DUSAGE_DYNAMIC == 0);
        }
    }
    if pool != D3DPOOL_SCRATCH {
        let bind = usage & (D3DUSAGE_RENDERTARGET | D3DUSAGE_DEPTHSTENCIL);
        if check_format(0, D3DFMT_X8R8G8B8, bind, rtype, format, webgpu) != S_OK {
            return false;
        }
    }
    true
}

/// Whether a 2D or cube texture's entire contiguous miptree slab (+ 15 bytes for 16-byte
/// alignment) fits in `u32` bytes without overflowing.
// Wine: dlls/wined3d/texture.c wined3d_texture_init / dlls/d3d9/tests/device.c test_miptree_layout
pub(crate) fn miptree_fits(
    format: u32,
    width: u32,
    height: u32,
    levels: u32,
    usage: u32,
    faces: u32,
) -> bool {
    if !image_fits(format, width, height, 1) {
        return false;
    }
    let (levels, _) = texture_levels(width, height, 1, levels, usage, format);
    let mut total = 0u32;
    for _ in 0..faces {
        for level in 0..levels {
            let w = (width >> level).max(1);
            let h = (height >> level).max(1);
            if !image_fits(format, w, h, 1) {
                return false;
            }
            let (_, bytes) = image_size(format, w, h);
            let Some(next) = total.checked_add(bytes) else {
                return false;
            };
            total = next;
        }
        if faces > 1 {
            let Some(aligned) = total.checked_add(15).map(|v| v & !15) else {
                return false;
            };
            total = aligned;
        }
    }
    total.max(1).checked_add(15).is_some()
}

/// A texture of `faces` x `levels` surfaces (or volumes when depth > 1).
/// 2D and cube textures lay out their mip levels (and cube faces, 16-byte aligned between faces)
/// in a single contiguous slab allocated lazily on first lock, matching Wine's `test_miptree_layout`.
#[allow(clippy::too_many_arguments)]
fn create_texture(
    ctx: &mut Context,
    kind: Kind,
    width: u32,
    height: u32,
    depth: u32,
    levels: u32,
    usage: u32,
    format: u32,
    pool: u32,
    faces: u32,
) -> u32 {
    let (levels, gen_levels) = texture_levels(width, height, depth, levels, usage, format);
    let unlockable = pool == D3DPOOL_DEFAULT && usage & D3DUSAGE_DYNAMIC == 0;
    let use_slab = matches!(kind, Kind::Texture | Kind::CubeTexture);
    let tex = create(
        ctx,
        kind,
        Object {
            width,
            height,
            depth,
            format,
            usage,
            pool,
            gen_levels,
            ..Default::default()
        },
    );
    let mut children = Vec::new();
    let mut slab_offset = 0u32;
    for _face in 0..faces {
        for level in 0..levels {
            let (w, h, d) = (
                (width >> level).max(1),
                (height >> level).max(1),
                (depth >> level).max(1),
            );
            let child = if kind == Kind::VolumeTexture {
                let mut o = surface(w, h, format, usage, pool, tex);
                o.depth = d;
                o.size = o.size.saturating_mul(d);
                o.unlockable = unlockable;
                create(ctx, Kind::Volume, o)
            } else {
                let mut o = surface(w, h, format, usage, pool, tex);
                o.unlockable = unlockable;
                if use_slab {
                    o.slab_backed = true;
                    o.slab_offset = slab_offset;
                    slab_offset = slab_offset.saturating_add(o.size);
                }
                create(ctx, Kind::Surface, o)
            };
            children.push(child);
        }
        if use_slab && faces > 1 {
            // Wine: dlls/d3d9/tests/device.c test_miptree_layout (16-byte alignment between cube faces).
            slab_offset = slab_offset.saturating_add(15) & !15;
        }
    }
    if let Some(t) = lock().objects.get_mut(&tex) {
        t.children = children;
        if use_slab {
            t.slab_size = slab_offset;
        }
    }
    tex
}

/// A shader model 2+ pixel shader's sampler dcls: (samplers dcl'd as volumes, samplers dcl'd as
/// 2D or untyped), for the draw key's mismatched-sampler bits (glsl::dcl_sampler_type).
// provenance: clean (Direct3D 9 shader token format: dcl, its D3DSAMPLER_TEXTURE_TYPE, a sampler dst)
pub(crate) fn sampler_dcls(blob: &[u8]) -> (u16, u16) {
    let t: Vec<u32> = blob
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap_or_default()))
        .collect();
    let (mut vol, mut two_d) = (0u16, 0u16);
    if t.first().is_none_or(|v| v & 0xffff < 0x0200) {
        return (0, 0);
    }
    let mut i = 1usize;
    while let Some(&tok) = t.get(i) {
        if tok == 0x0000_ffff {
            break;
        }
        let op = tok & 0xffff;
        let len = if op == 0xfffe {
            (tok >> 16) & 0x7fff
        } else {
            (tok >> 24) & 0xf
        } as usize;
        if op == 0x1f
            && let (Some(&d), Some(&r)) = (t.get(i.saturating_add(1)), t.get(i.saturating_add(2)))
            && ((r >> 28) & 7) | ((r >> 8) & 0x18) == 10
        {
            let bit = 1u16 << (r & 15);
            match (d >> 27) & 0xf {
                4 => vol |= bit,
                3 => {}
                _ => two_d |= bit,
            }
        }
        i = i.saturating_add(1).saturating_add(len);
    }
    (vol, two_d)
}

/// A ps_3_0 that declares an input register with usage POSITION, index 0: Wine refuses it
/// (D3DERR_INVALIDCALL; tests/visual.c test_position_index's ps_code_bad).
// provenance: wine-informed dlls/wined3d/shader.c shader_get_registers_used
pub(crate) fn ps3_position0_input(blob: &[u8]) -> bool {
    let t: Vec<u32> = blob
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes(c.try_into().unwrap_or_default()))
        .collect();
    if t.first()
        .is_none_or(|&v| v >> 16 != 0xffff || (v >> 8) & 0xff != 3)
    {
        return false;
    }
    let mut i = 1usize;
    while let Some(&tok) = t.get(i) {
        if tok == 0x0000_ffff {
            break;
        }
        let op = tok & 0xffff;
        let len = if op == 0xfffe {
            (tok >> 16) & 0x7fff
        } else {
            (tok >> 24) & 0xf
        } as usize;
        // dcl: its usage token (usage bits 0-3, index bits 16-19), then an input (v#) register.
        if op == 0x1f
            && let (Some(&d), Some(&r)) = (t.get(i.saturating_add(1)), t.get(i.saturating_add(2)))
            && ((r >> 28) & 7) | ((r >> 8) & 0x18) == 1
            && d & 0xf == 0
            && (d >> 16) & 0xf == 0
        {
            return true;
        }
        i = i.saturating_add(1).saturating_add(len);
    }
    false
}

/// Back buffer `index` of swap chain `chain`: each back buffer in the chain has its own surface
/// handle so multi-backbuffer Present rotation (`test_flip`) preserves distinct contents per
/// buffer (Wine: dlls/wined3d/swapchain.c wined3d_swapchain_get_back_buffer).
// provenance: wine-informed dlls/wined3d/swapchain.c wined3d_swapchain_get_back_buffer
fn chain_back_buffer_locked(state: &State, chain: u32, index: u32) -> Option<u32> {
    if let Some(o) = state.objects.get(&chain)
        && !o.children.is_empty()
    {
        return o.children.get(index as usize).copied();
    }
    let count = state.present_params[3];
    (index < count.max(1)).then_some(state.backbuffer)
}

/// Allocate a 16-byte-aligned guest buffer of `size` bytes, zero-filled.
/// Returns `(raw_heap_ptr, aligned_ptr)`. Uses 32-bit guest virtual addresses only (no host
/// page-size assumptions; safe on x86-64, ARM 16 KiB pages, and wasm32).
fn alloc_aligned_16(ctx: &mut Context, size: u32) -> Option<(u32, u32)> {
    let alloc_len = size.max(1).checked_add(15)?;
    let raw = heap_alloc(ctx, alloc_len);
    if raw == 0 {
        return None;
    }
    let aligned = raw.checked_add(15).map(|v| v & !15)?;
    if !crate::guest::fill(&mut ctx.memory, aligned, size as usize, 0) {
        log::error!("d3d9: aligned data {aligned:#x}+{size:#x} isn't guest memory");
        heap_free(ctx, raw);
        return None;
    }
    Some((raw, aligned))
}

/// The guest memory behind a surface, volume or buffer (allocated on first use) under `st`.
/// 2D/cube texture mip levels share one contiguous 16-byte-aligned slab owned by the parent
/// texture (Wine: `test_miptree_layout`); vertex buffers are 16-byte aligned
/// (Wine: `test_vertex_buffer_alignment`).
/// Holding `d3d9::STATE` across `heap_alloc` (rank 33 -> 40 -> 50 -> 60) guarantees no second
/// thread allocates a duplicate block or releases `this` in between (H53).
fn object_data_locked(ctx: &mut Context, st: &mut State, this: u32) -> Option<(u32, Object)> {
    let o = st.objects.get(&this)?.clone();
    if o.data != 0 {
        return Some((o.data, o));
    }
    if o.slab_backed && o.parent != 0 {
        let p = st.objects.get(&o.parent)?;
        let (slab_base, slab_size, children) = (p.slab_base, p.slab_size, p.children.clone());
        if slab_base == 0 {
            let (raw, base) = alloc_aligned_16(ctx, slab_size)?;
            let Some(p) = st.objects.get_mut(&o.parent) else {
                heap_free(ctx, raw);
                return None;
            };
            p.alloc_base = raw;
            p.slab_base = base;
            // Only restore the locked level now; dropped siblings keep `data = 0, dropped = true`
            // and are fetched lazily into `slab_base + slab_offset` if/when locked later.
            let mut restore_this = None;
            for child in children {
                if let Some(c) = st.objects.get_mut(&child) {
                    let cdata = base.wrapping_add(c.slab_offset);
                    if child == this {
                        c.data = cdata;
                        if c.dropped {
                            restore_this = Some((c.clone(), cdata));
                        }
                    } else if !c.dropped {
                        c.data = cdata;
                    }
                }
            }
            if let Some((co, cdata)) = restore_this {
                restore_copy(ctx, st, this, &co, cdata);
            }
            let so = st.objects.get(&this)?;
            return Some((so.data, so.clone()));
        }
        let data = slab_base.wrapping_add(o.slab_offset);
        if o.dropped {
            restore_copy(ctx, st, this, &o, data);
        }
        let so = st.objects.get_mut(&this)?;
        so.data = data;
        return Some((data, so.clone()));
    }
    if o.kind == Some(Kind::VertexBuffer) {
        let (raw, aligned) = alloc_aligned_16(ctx, o.size)?;
        let so = st.objects.get_mut(&this)?;
        so.alloc_base = raw;
        so.data = aligned;
        return Some((aligned, so.clone()));
    }
    let data = heap_alloc(ctx, o.size);
    // (The heap's block is guest memory: a range outside it is a heap bug; no data then.)
    if !crate::guest::fill(&mut ctx.memory, data, o.size as usize, 0) {
        log::error!(
            "d3d9: object {this:#x}'s data {data:#x}+{:#x} isn't guest memory",
            o.size
        );
        heap_free(ctx, data);
        return None;
    }
    if o.dropped {
        restore_copy(ctx, st, this, &o, data);
    }
    let Some(so) = st.objects.get_mut(&this) else {
        heap_free(ctx, data);
        return None;
    };
    if so.data != 0 {
        heap_free(ctx, data);
        return Some((so.data, so.clone()));
    }
    so.data = data;
    Some((data, so.clone()))
}

/// The guest memory behind a surface, volume or buffer (allocated on first use).
pub fn object_data(ctx: &mut Context, this: u32) -> Option<(u32, Object)> {
    object_data_locked(ctx, &mut lock(), this)
}

/// Guest copies of managed textures (THESEUS_D3D9_COPIES: copies_mode). Direct3D 9 keeps a
/// system-memory copy of every managed resource, for Lock and to restore it on a lost device:
/// here that was 136 MB of Hitman: Blood Money's process heap in M00 (each texture held twice
/// once drawn: the copy and GL's). A level uploaded as it is (A8R8G8B8, A8B8G8R8, and L8, A8
/// and A8L8 kept as R8/RG8: formats GL holds exactly and a framebuffer can read back) frees
/// its copy once it has stayed unlocked for COPY_FRAMES frames; locked again, it is read back
/// from GL (restore_copy) and keeps its copy from then on. DXT levels (S3TC blocks can't be
/// read back), dynamic textures, render targets, volumes and buffers keep theirs.
///
/// In the browser every copy is kept unless THESEUS_D3D9_COPIES=drop: the browser can lose the
/// GPU device (a GPU process crash), and the copies are what the rebuilt device is filled from
/// (rebuild_backend); a level freed here would come back empty. Natively they're freed.
const COPY_FRAMES: u64 = 120;

fn keep_copies() -> bool {
    match copies_mode() {
        Some("keep") => true,
        Some(_) => false,
        None => cfg!(target_family = "wasm"),
    }
}

/// THESEUS_D3D9_COPIES: "keep" (free none: the browser's default), "drop" (free them: the
/// default natively), or "verify" (free none, but read each level back when it would be freed
/// and log any that doesn't match its copy; THESEUS_MEMSTAT then counts the levels checked as
/// freed and the mismatches as read back).
fn copies_mode() -> Option<&'static str> {
    static MODE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    MODE.get_or_init(|| host::env_var("THESEUS_D3D9_COPIES"))
        .as_deref()
}

/// Free the guest copies of uploaded managed texture levels unlocked for COPY_FRAMES frames
/// (see COPY_FRAMES); called once a frame.
fn drop_copies(ctx: &mut Context) {
    if cs::on() {
        // The backend's `uploaded` list is the render thread's replica's (cs.rs, replica.rs), so
        // nothing reaches this one: the guest copies are all kept (Direct3D's own behaviour
        // for MANAGED textures; dropping them is a memory saving of ours).
        crate::faked::faked!(
            kind: "flag",
            "d3d9",
            "THESEUS_D3D9_CS: managed texture copies aren't dropped (the uploads are the render thread's)"
        );
        return;
    }
    let mut freed = Vec::new();
    {
        let mut st = lock();
        let frame = st.frames;
        if st.uploaded.is_empty() || st.uploaded[0].1 + COPY_FRAMES > frame {
            return;
        }
        let ready = st
            .uploaded
            .partition_point(|&(_, f)| f + COPY_FRAMES <= frame);
        let due: Vec<(u32, u64)> = st.uploaded.drain(..ready).collect();
        for (surface, _) in due {
            let Some(slab_parent) = st.objects.get(&surface).map(|o| {
                if o.slab_backed && o.parent != 0 {
                    Some(o.parent)
                } else {
                    None
                }
            }) else {
                continue;
            };
            if let Some(parent) = slab_parent {
                let (slab_base, alloc_base, children) = match st.objects.get(&parent) {
                    Some(p) if p.slab_base != 0 => (p.slab_base, p.alloc_base, p.children.clone()),
                    _ => continue,
                };
                // Only drop a contiguous miptree slab when every level has been uploaded and is
                // clean, unlocked, and not marked `keep`.
                let all_ready = !children.is_empty()
                    && children.iter().all(|c| {
                        st.objects.get(c).is_some_and(|co| {
                            co.data != 0 && co.uploaded_ok && !co.dirty && co.locks == 0 && !co.keep
                        })
                    });
                if !all_ready {
                    continue;
                }
                if copies_mode() == Some("verify") {
                    for child in children {
                        let Some(co) = st.objects.get(&child).cloned() else {
                            continue;
                        };
                        let ok = read_level(ctx, &mut st, child, &co).is_some_and(|b| {
                            crate::guest::bytes(&ctx.memory, co.data, co.size as usize)
                                == Some(&b[..])
                        });
                        st.copies_dropped.0 = st.copies_dropped.0.saturating_add(1);
                        if !ok {
                            st.copies_restored = st.copies_restored.saturating_add(1);
                            log::error!(
                                "d3d9: texture level {child:#x} ({}x{}, format {:#x}) reads back differently",
                                co.width,
                                co.height,
                                co.format
                            );
                        }
                    }
                    continue;
                }
                let ptr = if alloc_base != 0 {
                    alloc_base
                } else {
                    slab_base
                };
                freed.push(ptr);
                if let Some(p) = st.objects.get_mut(&parent) {
                    p.alloc_base = 0;
                    p.slab_base = 0;
                }
                for child in children {
                    if let Some(co) = st.objects.get_mut(&child) {
                        co.data = 0;
                        co.dropped = true;
                        co.uploaded_ok = false;
                        let size = co.size as u64;
                        st.copies_dropped.0 = st.copies_dropped.0.saturating_add(1);
                        st.copies_dropped.1 = st.copies_dropped.1.saturating_add(size);
                    }
                }
                continue;
            }
            let Some(o) = st.objects.get_mut(&surface) else {
                continue;
            };
            // Locked or written since the upload, or locked again after one: keep it.
            if o.data == 0 || o.dirty || o.locks != 0 || o.keep {
                continue;
            }
            if copies_mode() == Some("verify") {
                let o = o.clone();
                let ok = read_level(ctx, &mut st, surface, &o).is_some_and(|b| {
                    crate::guest::bytes(&ctx.memory, o.data, o.size as usize) == Some(&b[..])
                });
                st.copies_dropped.0 += 1;
                if !ok {
                    st.copies_restored += 1;
                    log::error!(
                        "d3d9: texture level {surface:#x} ({}x{}, format {:#x}) reads back differently",
                        o.width,
                        o.height,
                        o.format
                    );
                }
                continue;
            }
            let ptr = if o.alloc_base != 0 {
                o.alloc_base
            } else {
                o.data
            };
            freed.push(ptr);
            o.data = 0;
            o.alloc_base = 0;
            o.dropped = true;
            o.uploaded_ok = false;
            let size = o.size as u64;
            st.copies_dropped.0 += 1;
            st.copies_dropped.1 += size;
        }
    }
    for data in freed {
        heap_free(ctx, data);
    }
}

/// A dropped level's contents, read back from its GL texture into `data` in Direct3D's layout.
fn restore_copy(ctx: &mut Context, st: &mut State, surface: u32, o: &Object, data: u32) {
    st.copies_restored += 1;
    if let Some(so) = st.objects.get_mut(&surface) {
        so.dropped = false;
        so.keep = true;
    }
    match read_level(ctx, st, surface, o) {
        Some(bytes) if crate::guest::write_bytes(&mut ctx.memory, data, &bytes) => {}
        _ => log::error!("d3d9: couldn't read back texture level {surface:#x}"),
    }
}

/// Pack tightly-packed RGBA8 texels (`width * height * 4` bytes, as returned by
/// `backend::read_rgba`) into Direct3D's level layout using `image_size`'s 4-byte-aligned row
/// pitch so non-4-byte-multiple `L8`, `A8`, and `A8L8` levels match their guest memory stride.
// Wine: dlls/wined3d/resource.c wined3d_format_calculate_pitch
fn pack_level_from_rgba(format: u32, width: u32, height: u32, px: &[u8]) -> Option<Vec<u8>> {
    let (pitch, size) = image_size(format, width, height);
    let pitch = pitch as usize;
    let w = width as usize;
    let h = height as usize;
    let src_row_bytes = w.checked_mul(4)?;
    let total_src = src_row_bytes.checked_mul(h)?;
    if px.len() < total_src {
        return None;
    }
    let mut out = vec![0u8; size as usize];
    use format::fmt;
    match format {
        fmt::A8R8G8B8 => {
            let dst_row_bytes = w.checked_mul(4)?;
            for y in 0..h {
                let s0 = y.checked_mul(src_row_bytes)?;
                let d0 = y.checked_mul(pitch)?;
                let srow = px.get(s0..s0.checked_add(src_row_bytes)?)?;
                let drow = out.get_mut(d0..d0.checked_add(dst_row_bytes)?)?;
                for (d, s) in drow.chunks_exact_mut(4).zip(srow.chunks_exact(4)) {
                    if let ([b0, b1, b2, b3], [r, g, b, a]) = (d, s) {
                        (*b0, *b1, *b2, *b3) = (*b, *g, *r, *a);
                    }
                }
            }
        }
        fmt::A8B8G8R8 => {
            let dst_row_bytes = w.checked_mul(4)?;
            for y in 0..h {
                let s0 = y.checked_mul(src_row_bytes)?;
                let d0 = y.checked_mul(pitch)?;
                let srow = px.get(s0..s0.checked_add(src_row_bytes)?)?;
                let drow = out.get_mut(d0..d0.checked_add(dst_row_bytes)?)?;
                for (d, &s) in drow.iter_mut().zip(srow) {
                    *d = s;
                }
            }
        }
        fmt::L8 | fmt::A8 => {
            for y in 0..h {
                let s0 = y.checked_mul(src_row_bytes)?;
                let d0 = y.checked_mul(pitch)?;
                let srow = px.get(s0..s0.checked_add(src_row_bytes)?)?;
                let drow = out.get_mut(d0..d0.checked_add(w)?)?;
                for (d, s) in drow.iter_mut().zip(srow.chunks_exact(4)) {
                    if let [r, _, _, _] = *s {
                        *d = r;
                    }
                }
            }
        }
        fmt::A8L8 => {
            let dst_row_bytes = w.checked_mul(2)?;
            for y in 0..h {
                let s0 = y.checked_mul(src_row_bytes)?;
                let d0 = y.checked_mul(pitch)?;
                let srow = px.get(s0..s0.checked_add(src_row_bytes)?)?;
                let drow = out.get_mut(d0..d0.checked_add(dst_row_bytes)?)?;
                for (d, s) in drow.chunks_exact_mut(2).zip(srow.chunks_exact(4)) {
                    if let ([b0, b1], [r, g, _, _]) = (d, s) {
                        (*b0, *b1) = (*r, *g);
                    }
                }
            }
        }
        _ => return None,
    }
    Some(out)
}

/// A texture level of one of the formats `backend::copy_droppable` admits, read from its GL
/// texture and laid out as Direct3D does (`o.size` bytes).
fn read_level(ctx: &Context, st: &mut State, surface: u32, o: &Object) -> Option<Vec<u8>> {
    let px = backend::read_rgba(ctx, st, surface)?;
    let out = pack_level_from_rgba(o.format, o.width, o.height, &px);
    if out.is_none() {
        log::error!(
            "d3d9: texture level {surface:#x} of format {:#x} can't be read back",
            o.format
        );
    }
    out
}

/// A buffer's Unlock: one map fewer (note_locked). Still D3D_OK without a Lock, as d3d9's
/// d3d9_vertexbuffer_Unlock returns D3D_OK whatever wined3d_resource_unmap says (Wine:
/// dlls/d3d9/buffer.c). The write marks the buffer for the command stream's next delta.
fn unlock_buffer(this: u32) {
    unlock_buffer_locked(&mut lock(), this);
}

fn unlock_buffer_locked(st: &mut State, this: u32) {
    if let Some(o) = st.objects.get_mut(&this) {
        o.locks = o.locks.saturating_sub(1);
    }
}

/// A buffer's range was handed out by Lock (`size` 0: to the end): the GL backend uploads it
/// before the next draw. Games stream geometry through dynamic buffers used as rings (Hitman:
/// Blood Money draws everything so, ~340 locks a frame): D3DLOCK_NOOVERWRITE appends, and
/// D3DLOCK_DISCARD starts over, which declares the old contents dead.
fn note_locked_locked(st: &mut State, this: u32, offset: u32, size: u32, flags: u32) {
    const D3DLOCK_DISCARD: u32 = 0x2000;
    const D3DUSAGE_DYNAMIC: u32 = 0x200;
    if let Some(o) = st.objects.get_mut(&this) {
        // Held until Unlock (unlock_buffer): the command stream sends a buffer's bytes only once
        // it is unlocked (replica.rs), as wined3d counts a resource's maps (resource.map_count).
        o.locks = o.locks.saturating_add(1);
        o.lock_gen = o.lock_gen.wrapping_add(1);
        // Only a dynamic buffer can be discarded (wined3d ignores the flag otherwise).
        if flags & D3DLOCK_DISCARD != 0 && o.usage & D3DUSAGE_DYNAMIC != 0 {
            o.discarded = true;
            o.locked.clear();
        }
        // Only the locked [offset, offset + size) range is uploaded on draw (matching main's
        // upload budget; uploading whole buffers on partial locks causes extra GPU writes and
        // WebGPU hazard submits). Writes outside the locked range (Wine:
        // dlls/d3d9/tests/visual.c test_map_partial_range) are tracked as a separate ticket.
        let size = if size == 0 {
            o.size.saturating_sub(offset)
        } else {
            size.min(o.size.saturating_sub(offset))
        };
        if size == 0 {
            return;
        }
        // Kept sorted and disjoint: what overlaps or touches merges, and past a few ranges
        // the whole buffer counts (a dynamic buffer filled in many parts).
        o.locked.push((offset, size));
        o.locked.sort_unstable();
        let mut merged: Vec<(u32, u32)> = Vec::with_capacity(o.locked.len());
        for &(off, len) in &o.locked {
            match merged.last_mut() {
                Some(last) if off <= last.0 + last.1 => {
                    last.1 = (last.0 + last.1).max(off + len) - last.0;
                }
                _ => merged.push((off, len)),
            }
        }
        o.locked = if merged.len() > 16 {
            vec![(0, o.size)]
        } else {
            merged
        };
    }
}

/// Surfaces locked again (THESEUS_MEMSTAT): before their last lock was uploaded, and after.
static RELOCKS: [std::sync::atomic::AtomicU64; 2] = [
    std::sync::atomic::AtomicU64::new(0),
    std::sync::atomic::AtomicU64::new(0),
];

/// THESEUS_MEMSTAT (memstat.rs): the guest memory resources hold, by kind, pool and format.
pub fn memstat() -> Vec<String> {
    let st = lock();
    let mut by: std::collections::BTreeMap<(String, u32, u32), (u32, u64, u32)> =
        Default::default();
    let mut total = (0u32, 0u64);
    for o in st.objects.values() {
        if o.data == 0 {
            continue;
        }
        let parent = st.objects.get(&o.parent).and_then(|p| p.kind);
        let kind = match (o.kind, parent) {
            (Some(k), Some(p)) => format!("{k:?}<{p:?}"),
            (Some(k), None) => format!("{k:?}"),
            _ => "?".into(),
        };
        let pool = st.objects.get(&o.parent).map_or(o.pool, |p| p.pool);
        let e = by.entry((kind, pool, o.format)).or_default();
        e.0 += 1;
        e.1 += o.size as u64;
        if !o.dirty {
            e.2 += 1;
        }
        total.0 += 1;
        total.1 += o.size as u64;
    }
    let mut lines = vec![format!(
        "guest data: {} objects, {:.1} MB; surfaces locked again: {} before upload, {} after; managed copies freed {} ({:.1} MB), read back {}",
        total.0,
        total.1 as f64 / (1 << 20) as f64,
        RELOCKS[0].load(std::sync::atomic::Ordering::Relaxed),
        RELOCKS[1].load(std::sync::atomic::Ordering::Relaxed),
        st.copies_dropped.0,
        st.copies_dropped.1 as f64 / (1 << 20) as f64,
        st.copies_restored,
    )];
    let mut v: Vec<_> = by.into_iter().collect();
    v.sort_by_key(|(_, (_, b, _))| std::cmp::Reverse(*b));
    for ((kind, pool, format), (n, bytes, clean)) in v.into_iter().take(16) {
        let f = if format > 0xffff {
            String::from_utf8_lossy(&format.to_le_bytes()).into_owned()
        } else {
            format.to_string()
        };
        lines.push(format!(
            "  {kind:<26} pool {pool} format {f:<6} x{n:<5} {:7.1} MB ({clean} uploaded)",
            bytes as f64 / (1 << 20) as f64
        ));
    }
    lines
}

const D3DLOCK_READONLY: u32 = 0x10;
const D3DLOCK_NO_DIRTY_UPDATE: u32 = 0x8000;

/// Wine: dlls/wined3d/resource.c wined3d_resource_check_box_dimensions for a rectangle
/// (left, top, right, bottom) of a `width` x `height` surface with `(bw, bh)`-pixel blocks.
fn box_fits(r: [i32; 4], (width, height): (u32, u32), (bw, bh): (u32, u32)) -> bool {
    let [l, t, rr, b] = r.map(|v| u32::try_from(v).unwrap_or(u32::MAX));
    let off = |v: u32, blk: u32| v.checked_rem(blk).unwrap_or(0) != 0;
    l < rr
        && rr <= width
        && t < b
        && b <= height
        && !off(l, bw)
        && !off(t, bh)
        && (!off(rr, bw) || rr == width)
        && (!off(b, bh) || b == height)
}

#[cfg(test)]
static TEST_AFTER_LOCK_DATA: std::sync::Mutex<Option<Box<dyn Fn() + Send + Sync>>> =
    std::sync::Mutex::new(None);

/// LockRect of a surface under `st`: fills D3DLOCKED_RECT { Pitch, pBits } (pBits at `rect`'s
/// corner). Holding `d3d9::STATE` across the DC check, already-locked check, `object_data_locked`
/// and `o.locks += 1` closes H52 (drop_copies race) and H65 (concurrent double-lock race).
/// A D3DLOCK_READONLY lock leaves what GL has as it is: Halo reads two textures so 16 times a
/// frame on the CPU (a 512x256 R5G6B5 and a 256x256 DXT3), and each lock re-uploaded them.
fn lock_rect_locked(
    ctx: &mut Context,
    st: &mut State,
    surface: u32,
    locked: u32,
    rect: u32,
    flags: u32,
) -> u32 {
    // A surface whose texture has a DC out can't be locked (Wine: wined3d/texture.c
    // wined3d_texture_sub_resource_map, WINED3D_TEXTURE_DC_IN_USE).
    if dc_out_on(st, surface) {
        return D3DERR_INVALIDCALL;
    }
    match lock_bits_locked(ctx, st, surface, rect, flags) {
        Ok((pitch, bits)) => {
            ctx.memory.write::<[u32; 2]>(locked, [pitch, bits]);
            S_OK
        }
        Err(hr) => hr,
    }
}

fn lock_rect(ctx: &mut Context, surface: u32, locked: u32, rect: u32, flags: u32) -> u32 {
    let mut st = lock();
    lock_rect_locked(ctx, &mut st, surface, locked, rect, flags)
}

/// Internal lock_bits for d3d8::CopyRects and d3dx9::lock_surface, which read/write surfaces
/// regardless of lockability (e.g., non-lockable backbuffers or D3DPOOL_DEFAULT textures).
pub fn lock_bits_raw(
    ctx: &mut Context,
    surface: u32,
    rect: u32,
    flags: u32,
) -> Result<(u32, u32), u32> {
    let mut st = lock();
    lock_bits_inner_locked(ctx, &mut st, surface, rect, flags, true)
}

/// Internal unlock_rect for d3d8::CopyRects.
pub(crate) fn unlock_rect_raw(surface: u32) {
    let _ = unlock_rect_locked(&mut lock(), surface);
}

/// Read a lockable depth surface (`D16_LOCKABLE`, `D32F_LOCKABLE`, `D32_LOCKABLE`) back from
/// GL into its guest memory buffer (Wine: dlls/d3d9/tests/visual.c test_clear_different_size_surfaces).
fn read_back_depth_surface(ctx: &mut Context, st: &mut State, surface: u32) {
    const D3DFMT_D32_LOCKABLE: u32 = 84;
    let Some(o) = st.objects.get(&surface).cloned() else {
        return;
    };
    if o.data == 0 {
        return;
    }
    let Some(depth) = backend::read_depth(ctx, st, surface) else {
        return;
    };
    let (pitch, _) = image_size(o.format, o.width, o.height);
    let w = o.width as usize;
    let h = o.height as usize;
    for y in 0..h {
        let row_at = o.data.wrapping_add((y as u32).wrapping_mul(pitch));
        for x in 0..w {
            let Some(&z24) = depth.get(y.saturating_mul(w).saturating_add(x)) else {
                break;
            };
            match o.format {
                format::fmt::D16_LOCKABLE => {
                    let v = u64::from(z24)
                        .saturating_mul(65_535)
                        .saturating_add(0x7f_ffff)
                        .checked_div(0xff_ffff)
                        .unwrap_or(0) as u16;
                    let at = row_at.wrapping_add((x as u32).wrapping_mul(2));
                    let _ = crate::guest::write_bytes(&mut ctx.memory, at, &v.to_le_bytes());
                }
                format::fmt::D32F_LOCKABLE => {
                    let v = (z24 as f32 / 16_777_215.0).to_bits();
                    let at = row_at.wrapping_add((x as u32).wrapping_mul(4));
                    let _ = crate::guest::write_bytes(&mut ctx.memory, at, &v.to_le_bytes());
                }
                D3DFMT_D32_LOCKABLE => {
                    let v = (z24 << 8) | (z24 >> 16);
                    let at = row_at.wrapping_add((x as u32).wrapping_mul(4));
                    let _ = crate::guest::write_bytes(&mut ctx.memory, at, &v.to_le_bytes());
                }
                _ => {}
            }
        }
    }
}

/// Internal StretchRect for d3d8::CopyRects, bypassing D3D9 pool/type restrictions.
pub(crate) fn stretch_rect_raw(
    ctx: &Context,
    src: u32,
    sr: Option<[i32; 4]>,
    dst: u32,
    dr: Option<[i32; 4]>,
    filter: u32,
) {
    let mut st = lock();
    backend::stretch_rect(ctx, &mut st, src, sr, dst, dr, filter);
    if let Some(o) = st.objects.get_mut(&dst) {
        o.gl_written = true;
        if o.usage & D3DUSAGE_DEPTHSTENCIL != 0 {
            o.depth_gpu_dirty = true;
        }
        o.dirty = false;
    }
    flag_autogen(&mut st, dst);
}

/// lock_rect's work under `st`: the surface's memory made current (read back from GL for a render
/// target), its lock counted, and its pitch and the address of `rect`'s corner.
fn lock_bits_locked(
    ctx: &mut Context,
    st: &mut State,
    surface: u32,
    rect: u32,
    flags: u32,
) -> Result<(u32, u32), u32> {
    lock_bits_inner_locked(ctx, st, surface, rect, flags, false)
}

fn lock_bits_inner_locked(
    ctx: &mut Context,
    st: &mut State,
    surface: u32,
    rect: u32,
    flags: u32,
    bypass_lockable: bool,
) -> Result<(u32, u32), u32> {
    let read_only = flags & D3DLOCK_READONLY != 0;
    // Wine: dlls/wined3d/texture.c texture_resource_sub_resource_map: non-lockable resource or
    // already mapped -> WINED3DERR_INVALIDCALL, the D3DLOCKED_RECT left as it was (issue 1044);
    // before anything else happens to the surface (a read back, its memory made).
    // Windows rejects CopyRects on an already-locked surface (Wine: d3d8/tests/device.c:8433);
    // `bypass_lockable` skips only `unlockable`, while `src == dst` locks once in d3d8::CopyRects.
    if st
        .objects
        .get(&surface)
        .is_some_and(|o| (!bypass_lockable && o.unlockable) || o.locks != 0)
    {
        return Err(D3DERR_INVALIDCALL);
    }
    // A rectangle outside the surface or off its blocks: mapped anyway for a 2D resource
    // (below), except a block-compressed one without CPU access (the DEFAULT pool), which Wine
    // refuses (dlls/wined3d/device.c wined3d_device_context_map, resource.c
    // wined3d_resource_check_box_dimensions), before the surface is touched.
    if rect != 0 {
        let r: [i32; 4] = ctx.memory.read(rect);
        let refused = st.objects.get(&surface).is_some_and(|o| {
            let (bw, bh, _) = format_block_dim(o.format);
            (bw > 1 || bh > 1)
                && o.pool == D3DPOOL_DEFAULT
                && !box_fits(r, (o.width, o.height), (bw, bh))
        });
        if refused {
            return Err(D3DERR_INVALIDCALL);
        }
    }
    if let Some(o) = st.objects.get(&surface)
        && o.data != 0
    {
        let i = if o.dirty { 0 } else { 1 };
        if let Some(n) = RELOCKS.get(i) {
            n.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let relock = st
        .objects
        .get(&surface)
        .is_some_and(|o| o.dropped || (o.data != 0 && !o.dirty));
    let Some((data, o)) = object_data_locked(ctx, st, surface) else {
        return Err(D3DERR_INVALIDCALL);
    };
    #[cfg(test)]
    if let Some(f) = TEST_AFTER_LOCK_DATA
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
    {
        f();
    }
    if gl_backed(st, surface) {
        // GL holds a render target's, depth surface's, or StretchRect-written plain
        // surface's contents.
        let is_ds = o.usage & D3DUSAGE_DEPTHSTENCIL != 0;
        let is_rt = o.usage & D3DUSAGE_RENDERTARGET != 0;
        if is_ds {
            if o.depth_gpu_dirty {
                read_back_depth_surface(ctx, st, surface);
            }
        } else {
            backend::read_back(ctx, st, surface, surface);
        }
        if let Some(o) = st.objects.get_mut(&surface) {
            if is_ds {
                o.depth_gpu_dirty = false;
            } else if !is_rt {
                // Plain surface written by StretchRect: guest copy is now current, so a
                // subsequent Lock without another StretchRect does not read back again.
                o.gl_written = false;
            }
            o.locks = o.locks.saturating_add(1);
            o.lock_gen = o.lock_gen.wrapping_add(1);
            // Wine: dlls/wined3d/texture.c texture_resource_sub_resource_map:
            // CPU writes to a lockable render target (or d3dx9 staging write) must be uploaded
            // before StretchRect/use.
            if !read_only {
                note_depth_upload_skipped(o.format);
                bump_data_gen(o);
                let r = (rect != 0).then(|| ctx.memory.read::<[i32; 4]>(rect));
                let ext = r.map(|r| lock_extent(o.format, o.width, o.height, r));
                let was = o.dirty;
                o.dirty = true;
                o.dirty_rect = union_rect(if was { o.dirty_rect } else { Some([0; 4]) }, ext);
                o.lock_write = true;
                o.lock_data_write = true;
                o.lock_dirty_rect = ext;
            } else {
                o.lock_write = false;
                o.lock_data_write = false;
                o.lock_dirty_rect = None;
            }
        }
    } else if let Some(o) = st.objects.get_mut(&surface) {
        o.locks = o.locks.saturating_add(1);
        o.lock_gen = o.lock_gen.wrapping_add(1);
        // Wine: dlls/wined3d/texture.c texture_resource_sub_resource_map:
        // D3DLOCK_NO_DIRTY_UPDATE suppresses dirty marking for MANAGED and SYSTEMMEM
        // textures, but is ignored for D3DPOOL_DEFAULT (DYNAMIC) textures.
        if !read_only {
            note_depth_upload_skipped(o.format);
            bump_data_gen(o);
            o.lock_data_write = true;
        } else {
            o.lock_data_write = false;
        }
        let no_dirty =
            read_only || (o.pool != D3DPOOL_DEFAULT && flags & D3DLOCK_NO_DIRTY_UPDATE != 0);
        let mut propagate_mip_dirty: Option<(u32, Option<[i32; 4]>)> = None;
        if !no_dirty {
            let r = (rect != 0).then(|| ctx.memory.read::<[i32; 4]>(rect));
            let ext = r.map(|r| lock_extent(o.format, o.width, o.height, r));
            let was = o.dirty;
            o.dirty = true;
            o.dirty_rect = union_rect(if was { o.dirty_rect } else { Some([0; 4]) }, ext);
            o.lock_write = true;
            o.lock_dirty_rect = ext;
            o.keep |= relock;
            if o.parent != 0 && o.pool != D3DPOOL_DEFAULT {
                propagate_mip_dirty = Some((o.parent, r));
            }
        } else {
            o.lock_write = false;
            o.lock_dirty_rect = None;
        }
        if let Some((parent, r)) = propagate_mip_dirty {
            propagate_level0_dirty_rect(st, parent, surface, r);
        }
    }
    let (pitch, _) = image_size(o.format, o.width, o.height);
    let mut bits = data;
    if rect != 0 {
        // A rectangle outside the surface is mapped anyway, as Windows XP and Wine do for 2D
        // resources (dlls/wined3d/device.c wined3d_device_context_map; d3d9 tests
        // test_lockrect_invalid: C&C3 depends on it). The offset is Wine's unsigned 32-bit
        // math (texture.c texture_resource_sub_resource_map), so it wraps rather than panics.
        let [left, top, _, _]: [u32; 4] = ctx.memory.read(rect);
        let (bw, bh, bytes) = format_block_dim(o.format);
        bits = bits
            .wrapping_add(top.checked_div(bh).unwrap_or(0).wrapping_mul(pitch))
            .wrapping_add(left.checked_div(bw).unwrap_or(0).wrapping_mul(bytes));
    }
    Ok((pitch, bits))
}

// provenance: wine-informed dlls/wined3d/device.c wined3d_device_context_copy_sub_resource_region
/// The rows UpdateSurface copies, as (source offset, destination offset, bytes), from the
/// source rectangle `rect` (left, top, right, bottom; None: the whole source, which must fit) to
/// `point` in the destination (None: the origin), between surfaces of `format` and these
/// sizes; None when the rectangle is empty, outside either surface or not on block edges.
// Wine: dlls/wined3d/device.c wined3d_device_context_copy_sub_resource_region,
// dlls/wined3d/resource.c wined3d_resource_check_box_dimensions
fn surface_copy(
    format: u32,
    src: (u32, u32),
    dst: (u32, u32),
    rect: Option<[i32; 4]>,
    point: Option<[i32; 2]>,
) -> Option<Vec<(u32, u32, u32)>> {
    let (bw, bh, bytes) = format_block_dim(format);
    let [dx, dy] = point.unwrap_or([0, 0]);
    let (dx, dy) = (u32::try_from(dx).ok()?, u32::try_from(dy).ok()?);
    let [l, t, r, b] = match rect {
        Some(rc) => rc.map(|v| u32::try_from(v).unwrap_or(u32::MAX)),
        // No rectangle: the whole source, which must fit at the point (Wine:
        // d3d9_device_UpdateSurface's src_box; visual.c test_updatesurface_blocks' level 0 into
        // level 1 is D3DERR_INVALIDCALL).
        None => [0, 0, src.0, src.1],
    };
    // A box inside its surface, its edges on blocks (but for the surface's own edge).
    let inside = |l: u32, t: u32, r: u32, b: u32, (w, h): (u32, u32)| {
        l < r
            && t < b
            && r <= w
            && b <= h
            && l.checked_rem(bw) == Some(0)
            && t.checked_rem(bh) == Some(0)
            && (r.checked_rem(bw) == Some(0) || r == w)
            && (b.checked_rem(bh) == Some(0) || b == h)
    };
    let (w, h) = (r.checked_sub(l)?, b.checked_sub(t)?);
    if !inside(l, t, r, b, src) || !inside(dx, dy, dx.checked_add(w)?, dy.checked_add(h)?, dst) {
        return None;
    }
    let (sp, _) = image_size(format, src.0, src.1);
    let (dp, _) = image_size(format, dst.0, dst.1);
    // Offsets in the surfaces' bytes, from guest sizes: computed checked (an overflow copies
    // nothing).
    let row = w.div_ceil(bw).checked_mul(bytes)?;
    let at = |row: u32, pitch: u32, x: u32| -> Option<u32> {
        row.checked_mul(pitch)?
            .checked_add(x.checked_div(bw)?.checked_mul(bytes)?)
    };
    (0..h.div_ceil(bh))
        .map(|y| {
            Some((
                at(t.checked_div(bh)?.checked_add(y)?, sp, l)?,
                at(dy.checked_div(bh)?.checked_add(y)?, dp, dx)?,
                row,
            ))
        })
        .collect()
}

/// D3DSTREAMSOURCE_INDEXEDDATA: the stream's frequency is the draw's instance count.
pub const STREAMSOURCE_INDEXEDDATA: u32 = 1 << 30;
/// D3DSTREAMSOURCE_INSTANCEDATA: the stream steps once per instance.
pub const STREAMSOURCE_INSTANCEDATA: u32 = 2 << 30;

// provenance: wine-informed dlls/wined3d/stateblock.c wined3d_stateblock_set_stream_source_freq
/// SetStreamSourceFreq's stored value for stream `stream` and `divider` (flags | frequency),
/// None for what Wine refuses: both flags, INSTANCEDATA on stream 0, a zero divider; and a
/// stream past MaxStreams (16).
// Wine: dlls/wined3d/stateblock.c wined3d_stateblock_set_stream_source_freq
pub(crate) fn stream_freq(stream: u32, divider: u32) -> Option<u32> {
    let flags = divider & (STREAMSOURCE_INDEXEDDATA | STREAMSOURCE_INSTANCEDATA);
    if stream >= 16
        || flags == STREAMSOURCE_INDEXEDDATA | STREAMSOURCE_INSTANCEDATA
        || (flags == STREAMSOURCE_INSTANCEDATA && stream == 0)
        || divider == 0
    {
        return None;
    }
    Some(flags | (divider & 0x7f_ffff))
}

/// D3DUSAGE_AUTOGENMIPMAP.
pub(crate) const D3DUSAGE_AUTOGENMIPMAP: u32 = 0x400;

/// Whether mipmaps are generated for a format: the backends render a level from the one above
/// with linear filtering, so the format must be a render target and filterable (CheckDeviceFormat
/// answers D3DOK_NOAUTOGEN for the others, and their textures have one level, as in Wine).
pub(crate) fn autogen_supported(format: u32) -> bool {
    format_caps(format, backend::webgpu()).is_some_and(|c| c.render_target && c.filter)
}

// provenance: wine-informed dlls/d3d9/texture.c d3d9_texture_init
/// A new texture's levels: those the program sees, and the generated chain's (0 if none).
/// AUTOGENMIPMAP: one level the program sees; the backends' texture has the whole chain,
/// generated, where the format allows (else one level, as Wine).
// Wine: dlls/d3d9/texture.c d3d9_texture_init
fn texture_levels(
    width: u32,
    height: u32,
    depth: u32,
    levels: u32,
    usage: u32,
    format: u32,
) -> (u32, u32) {
    let full = full_chain(width, height, depth);
    if usage & D3DUSAGE_AUTOGENMIPMAP != 0 {
        (1, if autogen_supported(format) { full } else { 0 })
    } else if levels == 0 {
        (full, 0)
    } else {
        (levels.min(full), 0)
    }
}

// provenance: wine-informed dlls/d3d9/texture.c d3d9_texture_init
/// CreateTexture's usage checks: never D3DUSAGE_WRITEONLY (device.c test_lockrect_invalid:
/// a cube texture with it is D3DERR_INVALIDCALL); D3DUSAGE_AUTOGENMIPMAP not for volumes or
/// system memory, and with 0 or 1 levels.
// Wine: dlls/d3d9/texture.c d3d9_texture_init
fn autogen_check(volume: bool, levels: u32, usage: u32, pool: u32) -> bool {
    const D3DUSAGE_WRITEONLY: u32 = 8;
    usage & D3DUSAGE_WRITEONLY == 0
        && (usage & D3DUSAGE_AUTOGENMIPMAP == 0 || (!volume && pool != 2 && levels <= 1))
}

// provenance: wine-informed dlls/wined3d/resource.c wined3d_resource_init
/// The checks every resource creation shares, as wined3d makes them for d3d8 and d3d9 alike:
/// a render target or depth stencil only in D3DPOOL_DEFAULT (its other pools have CPU access,
/// d3d9_private.h wined3daccess_from_d3dpool) and never DYNAMIC (wined3d/resource.c
/// wined3d_resource_init); and no multisample type the adapter doesn't offer
/// (wined3d/texture.c wined3d_texture_init: WINED3DERR_NOTAVAILABLE, which d3d9's
/// d3d9_device_create_surface makes D3DERR_INVALIDCALL). All are D3DERR_INVALIDCALL.
pub(crate) fn resource_refused(usage: u32, pool: u32, multisample: u32) -> bool {
    const BIND: u32 = D3DUSAGE_RENDERTARGET | D3DUSAGE_DEPTHSTENCIL;
    const D3DUSAGE_DYNAMIC: u32 = 0x200;
    if usage & BIND != 0 && (pool != 0 || usage & D3DUSAGE_DYNAMIC != 0) {
        return true;
    }
    if multisample != 0 {
        // CheckDeviceMultiSampleType offers none (its faked! line): the quality isn't
        // looked at, as Wine doesn't for a type it refuses.
        crate::faked::faked!(
            "d3d9",
            "Create* with a multisample type: D3DERR_INVALIDCALL (no multisample type is available)"
        );
        return true;
    }
    false
}

// provenance: wine-informed dlls/d3d9/texture.c d3d9_texture_flag_auto_gen_mipmap
/// Level 0 of an AUTOGENMIPMAP texture was written (by a lock, a copy, a fill, a clear or a
/// draw into `surface`, or `surface` is the texture): its mipmaps are generated anew when it is
/// next bound for a draw.
// Wine: dlls/d3d9/texture.c d3d9_texture_flag_auto_gen_mipmap, dlls/d3d9/device.c
// d3d9_rts_flag_auto_gen_mipmap and d3d9_generate_auto_mipmaps
pub(crate) fn flag_autogen(st: &mut State, surface: u32) {
    let Some(o) = st.objects.get(&surface) else {
        return;
    };
    let tex = if o.parent != 0 { o.parent } else { surface };
    if st.objects.get(&tex).is_some_and(|t| t.gen_levels > 1) {
        st.autogen_dirty.insert(tex);
    }
}

// provenance: wine-informed dlls/d3d9/texture.c d3d9_texture_gen_auto_mipmap
/// Generate the mipmaps of `tex` if level 0 changed since they were.
// Wine: dlls/d3d9/texture.c d3d9_texture_gen_auto_mipmap
pub(crate) fn gen_auto_mipmap(ctx: &Context, st: &mut State, tex: u32) {
    if st.autogen_dirty.remove(&tex) {
        backend::gen_mips(ctx, st, tex);
    }
}

// provenance: wine-informed dlls/d3d9/device.c d3d9_generate_auto_mipmaps
/// Before a draw: the mipmaps of the bound AUTOGENMIPMAP textures whose level 0 changed.
// Wine: dlls/d3d9/device.c d3d9_generate_auto_mipmaps
fn gen_auto_mipmaps(ctx: &Context, st: &mut State) {
    if st.autogen_dirty.is_empty() {
        return;
    }
    let bound: Vec<u32> = st.textures.values().copied().collect();
    for t in bound {
        gen_auto_mipmap(ctx, st, t);
    }
}

/// flag_autogen of the render targets (after a draw or a clear).
fn flag_autogen_rts(st: &mut State) {
    for rt in st.render_targets {
        if rt != 0 {
            flag_autogen(st, rt);
        }
    }
}

/// Rotate a multi-backbuffer swapchain's backing surfaces on Present (bb[0] <- bb[1] <- ...
/// <- bb[n-1] <- bb[0]) while keeping all COM surface handles intact
/// (Wine: dlls/wined3d/swapchain.c wined3d_swapchain_gl_rotate; dlls/d3d9/tests/visual.c test_flip).
fn rotate_swapchain(ctx: &Context, st: &mut State, chain: u32) {
    let Some(bbs) = st.objects.get(&chain).map(|o| o.children.clone()) else {
        return;
    };
    if bbs.len() > 1 {
        backend::rotate_surfaces(ctx, st, &bbs);
    }
}

/// Whether a palettised texture (P8/A8P8, not a screen-palette surface) needs re-conversion
/// because the active `(current_palette, palette_ver)` differs from its last upload, updating
/// `uploaded` when it does (Wine: dlls/d3d8/tests/visual.c p8_texture_test).
pub(crate) fn palette_needs_upload(
    uploaded: &mut Option<(u32, u64)>,
    format: u32,
    is_screen: bool,
    current_palette: u32,
    palette_ver: u64,
) -> bool {
    if !matches!(format, fmt::P8 | fmt::A8P8) || is_screen {
        return false;
    }
    let cur = (current_palette, palette_ver);
    if *uploaded == Some(cur) {
        return false;
    }
    *uploaded = Some(cur);
    true
}

/// Bump the CPU-write generation for a surface/volume (never landing on 0, which backends use
/// as "not yet uploaded").
pub(crate) fn bump_data_gen(o: &mut Object) {
    o.data_gen = o.data_gen.wrapping_add(1);
    if o.data_gen == 0 {
        o.data_gen = 1;
    }
}

/// Whether a D3DPOOL_SYSTEMMEM subresource at `idx` needs GPU re-upload for `data_gen`,
/// recording `data_gen` when it does. Keeping this separate from `Object::dirty` preserves
/// `UpdateTexture`'s dirty tracking while avoiding full re-uploads on every draw.
pub(crate) fn sysmem_needs_upload(uploaded: &mut Vec<u32>, idx: usize, data_gen: u32) -> bool {
    let cur = if data_gen == 0 { 1 } else { data_gen };
    if uploaded.get(idx).copied().unwrap_or(0) == cur {
        return false;
    }
    if idx >= uploaded.len() {
        uploaded.resize(idx.saturating_add(1), 0);
    }
    if let Some(slot) = uploaded.get_mut(idx) {
        *slot = cur;
    }
    true
}

/// Mark a surface written in guest memory, all of it (LockRect marks only its rectangle).
pub(crate) fn mark_dirty(o: &mut Object) {
    o.dirty = true;
    o.dirty_rect = None;
    bump_data_gen(o);
}

/// A locked rectangle (left, top, right, bottom) inside a `width` x `height` surface of
/// `format`, out to whole blocks (DXT) but within the surface.
fn lock_extent(format: u32, width: u32, height: u32, r: [i32; 4]) -> [u32; 4] {
    let (bw, bh, _) = format_block_dim(format);
    let c = |v: i32, max: u32| (v.max(0) as u32).min(max);
    let (l, t) = (c(r[0], width), c(r[1], height));
    let (rr, b) = (c(r[2], width).max(l), c(r[3], height).max(t));
    [
        l.checked_div(bw).unwrap_or(0).saturating_mul(bw),
        t.checked_div(bh).unwrap_or(0).saturating_mul(bh),
        rr.div_ceil(bw).saturating_mul(bw).min(width),
        b.div_ceil(bh).saturating_mul(bh).min(height),
    ]
}

/// The dirty rectangle after another lock: `prev` the one so far (Some([0; 4]): nothing yet;
/// None: all), `next` the lock's (None: all).
pub(crate) fn union_rect(prev: Option<[u32; 4]>, next: Option<[u32; 4]>) -> Option<[u32; 4]> {
    match (prev, next) {
        (Some([0, 0, 0, 0]), n) => n,
        (Some(a), Some(b)) => Some([
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]),
        _ => None,
    }
}

// provenance: wine-informed dlls/d3d9/surface.c d3d9_surface_UnlockRect
/// UnlockRect of a surface (or a texture's level) under `st`.
/// Whether the surface was locked (Wine's unmap of an unmapped one: WINEDDERR_NOTLOCKED).
/// When the lock was writable (`o.lock_write`), marks `o.dirty` again so CPU writes made after
/// an interleaved draw (which uploaded and cleared `o.dirty` while locked) are not lost (H63).
fn unlock_rect_locked(st: &mut State, surface: u32) -> bool {
    let mut was = false;
    if let Some(o) = st.objects.get_mut(&surface) {
        was = o.locks != 0;
        o.locks = o.locks.saturating_sub(1);
        if was && o.locks == 0 {
            let lock_write = std::mem::take(&mut o.lock_write);
            let lock_data_write = std::mem::take(&mut o.lock_data_write);
            let rect = o.lock_dirty_rect.take();
            if lock_data_write {
                // H144: bump `data_gen` on unlock so SYSTEMMEM textures (including
                // `D3DLOCK_NO_DIRTY_UPDATE`) upload writes made after an interleaved draw.
                bump_data_gen(o);
            }
            if lock_write {
                let was_dirty = o.dirty;
                o.dirty = true;
                o.dirty_rect = union_rect(
                    if was_dirty {
                        o.dirty_rect
                    } else {
                        Some([0; 4])
                    },
                    rect,
                );
            }
        }
    }
    // Wine: dlls/d3d9/surface.c d3d9_surface_UnlockRect: d3d9_texture_flag_auto_gen_mipmap
    // only when the unmap succeeded.
    if was {
        flag_autogen(st, surface);
    }
    was
}

// provenance: wine-informed dlls/d3d9/surface.c d3d9_surface_UnlockRect,
// dlls/wined3d/texture.c texture_resource_sub_resource_unmap
/// UnlockRect's answer under `st`: D3D_OK, or for a surface that wasn't locked:
/// - D3D_OK if the surface's texture currently has a DC out (WINED3D_TEXTURE_DC_IN_USE:
///   unmapping another face/level of the same texture succeeds without releasing the DC);
/// - D3D_OK if it is a 2D texture's level;
/// - D3DERR_INVALIDCALL otherwise (cube face, standalone surface; Wine: WINEDDERR_NOTLOCKED).
fn unlock_rect_hr_locked(st: &mut State, surface: u32) -> u32 {
    if unlock_rect_locked(st, surface) {
        return S_OK;
    }
    if dc_out_on(st, surface) {
        flag_autogen(st, surface);
        return S_OK;
    }
    let (parent, unlockable) = st
        .objects
        .get(&surface)
        .map_or((0, true), |o| (o.parent, o.unlockable));
    // Wine: dlls/d3d9/tests/device.c test_resource_access: UnlockRect on a non-lockable 2D
    // texture surface (D3DPOOL_DEFAULT without D3DUSAGE_DYNAMIC) returns D3DERR_INVALIDCALL.
    let texture = !unlockable
        && st
            .objects
            .get(&parent)
            .is_some_and(|p| p.kind == Some(Kind::Texture));
    if texture { S_OK } else { D3DERR_INVALIDCALL }
}

fn unlock_rect_hr(surface: u32) -> u32 {
    unlock_rect_hr_locked(&mut lock(), surface)
}

#[cfg(test)]
fn unlock_rect(surface: u32) -> bool {
    unlock_rect_locked(&mut lock(), surface)
}

/// A DC still out on a freed surface (or texture) goes with it: wined3d frees a texture's DC
/// with the texture (texture.c wined3d_texture_destroy_dc). Called under `d3d9::STATE` (rank 33);
/// releasing into `gdi32` (rank 36) strictly ascends lock rank.
fn drop_surface_dcs_locked(st: &mut State, this: u32) {
    let stale: Vec<u32> = st
        .surface_dcs
        .iter()
        .filter(|&&(s, r, _)| s == this || r == this)
        .map(|&(_, _, d)| d)
        .collect();
    st.surface_dcs.retain(|&(s, r, _)| s != this && r != this);
    for hdc in stale {
        crate::gdi32::lock().release_dc(crate::gdi32::HDC::from_raw(hdc));
    }
}

/// The resource a surface's DC and locks count against: its texture, or the surface itself
/// (Wine counts maps and the DC per wined3d texture: a cube's faces share one).
fn dc_resource(st: &State, surface: u32) -> u32 {
    match st.objects.get(&surface) {
        Some(o) if o.parent != 0 && st.objects.contains_key(&o.parent) => o.parent,
        _ => surface,
    }
}

fn dc_out_on(st: &State, surface: u32) -> bool {
    let r = dc_resource(st, surface);
    st.surface_dcs.iter().any(|&(_, res, _)| res == r)
}

/// A bitmap over a surface's memory for a DC, as win32u/dib.c NtGdiDdDDICreateDCFromMemory
/// makes one for wined3d's texture_create_dc: the formats with a D3DDDI format (wined3d/utils.c's
/// ddi_format list), top-down, 16-bit with the format's masks. None: no DC for this format, or a
/// pitch that isn't the bitmap's row size (our surfaces aren't padded to 4 bytes as wined3d's
/// are: an odd-width 16-bit or a 24-bit one).
pub(crate) fn dc_bitmap(
    format: u32,
    width: u32,
    height: u32,
    pitch: u32,
    bits: u32,
    palette: Option<&[[u8; 4]; 256]>,
) -> Option<crate::gdi32::Bitmap> {
    let (bit_count, masks): (u8, [u32; 3]) = match format {
        20 => (24, crate::bitmap_format::MASKS_555),
        21 | 22 => (32, crate::bitmap_format::MASKS_555),
        23 => (16, [0xf800, 0x07e0, 0x001f]),
        24 | 25 => (16, [0x7c00, 0x03e0, 0x001f]),
        26 | 30 => (16, [0x0f00, 0x00f0, 0x000f]),
        41 => (8, crate::bitmap_format::MASKS_555),
        _ => return None,
    };
    let mut bmp = crate::gdi32::Bitmap::new_simple(width, height, bits);
    bmp.bit_count = bit_count;
    bmp.masks = masks;
    bmp.bgrx = true;
    bmp.dib = true;
    // Surface DC bits belong to the surface, not a standalone CreateDIBSection (Wine:
    // dlls/win32u/dib.c NtGdiDdDDICreateDCFromMemory: biSizeImage == 0, all 16-bit formats
    // report BI_BITFIELDS with their RGB masks, and DeleteObject does not free the bits).
    bmp.foreign_bits = true;
    if bit_count == 8 {
        bmp.palette = palette
            .map(|p| {
                p.iter()
                    .map(|&[r, g, b, _]| crate::gdi32::COLORREF::from_rgb(r, g, b))
                    .collect()
            })
            .unwrap_or_default();
    }
    if bmp.stride() != pitch {
        crate::faked::faked!(
            "d3d9",
            "GetDC of a surface whose pitch isn't 4-byte aligned (odd-width 16-bit, 24-bit): refused"
        );
        return None;
    }
    Some(bmp)
}

/// Wine's d3d9 is_gdi_compat_wined3dformat (d3d9/device.c): the formats a d3d9 surface makes a
/// DC for (B8G8R8A8, B8G8R8X8, B5G6R5, B5G5R5X1, B5G5R5A1, B8G8R8).
fn d3d9_gdi_compat(format: u32) -> bool {
    matches!(
        format,
        D3DFMT_A8R8G8B8 | D3DFMT_X8R8G8B8 | D3DFMT_R5G6B5 | 20 | 24 | 25
    )
}

/// IDirect3DSurface9::GetDC. Wine: d3d9/surface.c d3d9_surface_GetDC, wined3d/texture.c
/// wined3d_texture_get_dc: a format without GET_DC, a texture with a DC out or any of its
/// surfaces locked, is D3DERR_INVALIDCALL with *phdc untouched; else the surface is mapped
/// (counted as a lock) for the DC's life. Holds `d3d9::STATE` across the whole call (H65;
/// rank 33 -> gdi32 rank 36 strictly ascends).
fn surface_get_dc(ctx: &mut Context, this: u32, phdc: u32) -> u32 {
    let mut st = lock();
    let Some(o) = st.objects.get(&this) else {
        return D3DERR_INVALIDCALL;
    };
    if !d3d9_gdi_compat(o.format) {
        return D3DERR_INVALIDCALL;
    }
    let (format, width, height) = (o.format, o.width, o.height);
    let r = dc_resource(&st, this);
    let mapped = |s: &u32| st.objects.get(s).is_some_and(|o| o.locks > 0);
    let busy = if r == this {
        mapped(&this)
    } else {
        st.objects
            .get(&r)
            .is_some_and(|t| t.children.iter().any(mapped))
    };
    if busy || dc_out_on(&st, this) {
        return D3DERR_INVALIDCALL;
    }
    let render_target = gl_backed(&st, this);
    let (pitch, _) = image_size(format, width, height);
    // Checked before the lock, so a refusal leaves the surface as it was.
    if dc_bitmap(format, width, height, pitch, 0, None).is_none() {
        return D3DERR_INVALIDCALL;
    }
    let (pitch, bits) = match lock_bits_locked(ctx, &mut st, this, 0, 0) {
        Ok(v) => v,
        Err(hr) => return hr,
    };
    let Some(bmp) = dc_bitmap(format, width, height, pitch, bits, None) else {
        unlock_rect_locked(&mut st, this);
        return D3DERR_INVALIDCALL;
    };
    let _ = render_target;
    let hdc = crate::gdi32::lock().new_memory_dc(bmp).to_raw();
    st.surface_dcs.push((this, r, hdc));
    ctx.memory.write::<u32>(phdc, hdc);
    S_OK
}

/// IDirect3DSurface9::ReleaseDC. Wine: wined3d/texture.c wined3d_texture_release_dc: no DC out
/// on this surface, or another DC, is D3DERR_INVALIDCALL; else the map ends (what GDI drew is in
/// the surface's memory, uploaded as after UnlockRect). (Wine also flags an AUTOGENMIPMAP
/// texture's levels for regeneration; mipmaps are generated on upload here.)
fn surface_release_dc(this: u32, hdc: u32) -> u32 {
    let mut st = lock();
    let Some(at) = st
        .surface_dcs
        .iter()
        .position(|&(s, _, d)| s == this && d == hdc)
    else {
        return D3DERR_INVALIDCALL;
    };
    st.surface_dcs.remove(at);
    crate::gdi32::lock().release_dc(crate::gdi32::HDC::from_raw(hdc));
    unlock_rect_locked(&mut st, this);
    S_OK
}

/// LockBox of a volume under `st`: D3DLOCKED_BOX { RowPitch, SlicePitch, pBits }.
fn lock_box_locked(
    ctx: &mut Context,
    st: &mut State,
    volume: u32,
    locked: u32,
    bx: u32,
    flags: u32,
) -> u32 {
    // A failed lock still writes the D3DLOCKED_BOX, with pBits NULL (Wine: dlls/d3d9/volume.c
    // d3d9_volume_LockBox; d3d9 tests test_volume_locking).
    let fail = |ctx: &mut Context, o: Option<&Object>| {
        let (pitch, slice) = o.map_or((0, 0), |o| image_size(o.format, o.width, o.height));
        ctx.memory.write::<[u32; 3]>(locked, [pitch, slice, 0]);
        D3DERR_INVALIDCALL
    };
    // Wine: dlls/wined3d/texture.c texture_resource_sub_resource_map: non-lockable or already
    // mapped -> WINED3DERR_INVALIDCALL (d3d9 tests test_volume_locking, test_lockbox_invalid),
    // before anything else.
    if let Some(o) = st
        .objects
        .get(&volume)
        .filter(|o| o.unlockable || o.locks != 0)
        .cloned()
    {
        return fail(ctx, Some(&o));
    }
    let Some((data, o)) = object_data_locked(ctx, st, volume) else {
        return fail(ctx, None);
    };
    let (bw, bh, bytes) = format_block_dim(o.format);
    let bx = (bx != 0).then(|| ctx.memory.read::<[u32; 6]>(bx));
    // Wine: dlls/wined3d/resource.c wined3d_resource_check_box_dimensions; for a volume
    // (not a 2D resource) wined3d_device_context_map refuses a box outside it or off its
    // blocks (d3d9 tests test_lockbox_invalid; issue 1045).
    if let Some([l, t, r, b, f, k]) = bx {
        let off = |v: u32, blk: u32| v.checked_rem(blk).unwrap_or(0) != 0;
        let off_block = |v: u32, end: u32, blk: u32| off(v, blk) && v != end;
        if l >= r
            || r > o.width
            || t >= b
            || b > o.height
            || f >= k
            || k > o.depth.max(1)
            || off(l, bw)
            || off(t, bh)
            || off_block(r, o.width, bw)
            || off_block(b, o.height, bh)
        {
            return fail(ctx, Some(&o));
        }
    }
    let read_only = flags & D3DLOCK_READONLY != 0;
    if let Some(o) = st.objects.get_mut(&volume) {
        o.locks = o.locks.saturating_add(1);
        o.lock_gen = o.lock_gen.wrapping_add(1);
        if !read_only {
            bump_data_gen(o);
            o.lock_data_write = true;
        } else {
            o.lock_data_write = false;
        }
        let no_dirty =
            read_only || (o.pool != D3DPOOL_DEFAULT && flags & D3DLOCK_NO_DIRTY_UPDATE != 0);
        if !no_dirty {
            mark_dirty(o);
            o.lock_write = true;
            o.lock_dirty_rect = None;
        } else {
            o.lock_write = false;
            o.lock_dirty_rect = None;
        }
    }
    let (pitch, slice) = image_size(o.format, o.width, o.height);
    let mut bits = data;
    if let Some([left, top, _, _, front, _]) = bx {
        bits = bits
            .wrapping_add(front.wrapping_mul(slice))
            .wrapping_add(top.checked_div(bh).unwrap_or(0).wrapping_mul(pitch))
            .wrapping_add(left.checked_div(bw).unwrap_or(0).wrapping_mul(bytes));
    }
    ctx.memory.write::<[u32; 3]>(locked, [pitch, slice, bits]);
    S_OK
}

fn lock_box(ctx: &mut Context, volume: u32, locked: u32, bx: u32, flags: u32) -> u32 {
    lock_box_locked(ctx, &mut lock(), volume, locked, bx, flags)
}

// provenance: wine-informed dlls/d3d9/volume.c d3d9_volume_UnlockBox
/// UnlockBox of a volume (or a volume texture's level) under `st`. Wine: dlls/wined3d/texture.c
/// texture_resource_sub_resource_unmap: not mapped -> WINEDDERR_NOTLOCKED, which d3d9 returns
/// as D3DERR_INVALIDCALL (d3d9 tests test_lockbox_invalid).
fn unlock_box_locked(st: &mut State, volume: u32) -> u32 {
    match st.objects.get_mut(&volume) {
        Some(o) if o.locks != 0 => {
            o.locks = o.locks.saturating_sub(1);
            if o.locks == 0 {
                let lock_write = std::mem::take(&mut o.lock_write);
                let lock_data_write = std::mem::take(&mut o.lock_data_write);
                o.lock_dirty_rect = None;
                if lock_write {
                    mark_dirty(o);
                } else if lock_data_write {
                    // H144: bump `data_gen` for `D3DLOCK_NO_DIRTY_UPDATE` without re-marking dirty.
                    bump_data_gen(o);
                }
            }
            S_OK
        }
        _ => D3DERR_INVALIDCALL,
    }
}

fn unlock_box(volume: u32) -> u32 {
    unlock_box_locked(&mut lock(), volume)
}

/// D3DSURFACE_DESC { Format, Type, Usage, Pool, MultiSampleType, MultiSampleQuality, Width,
/// Height } (D3DVOLUME_DESC: Format, Type, Usage, Pool, Width, Height, Depth).
fn surface_desc_locked(ctx: &mut Context, st: &State, this: u32, desc: u32) -> u32 {
    let Some(o) = st.objects.get(&this) else {
        return D3DERR_INVALIDCALL;
    };
    if o.kind == Some(Kind::Volume) {
        ctx.memory.write::<[u32; 7]>(
            desc,
            [
                o.format,
                D3DRTYPE_VOLUME,
                o.usage,
                o.pool,
                o.width,
                o.height,
                o.depth,
            ],
        );
    } else {
        ctx.memory.write::<[u32; 8]>(
            desc,
            [
                o.format,
                D3DRTYPE_SURFACE,
                o.usage,
                o.pool,
                0,
                0,
                o.width,
                o.height,
            ],
        );
    }
    S_OK
}

fn surface_desc(ctx: &mut Context, this: u32, desc: u32) -> u32 {
    surface_desc_locked(ctx, &lock(), this, desc)
}

/// A texture's level `level` of face `face` (surface or volume) under `st`, if it exists.
fn level_locked(state: &State, this: u32, face: u32, level: u32) -> Option<u32> {
    let o = state.objects.get(&this)?;
    let faces = if o.kind == Some(Kind::CubeTexture) {
        6
    } else {
        1
    };
    let levels = o.children.len() as u32 / faces;
    if face >= faces || level >= levels {
        return None;
    }
    o.children.get((face * levels + level) as usize).copied()
}

/// A texture's level `level` of face `face` (surface or volume), if it exists.
pub(crate) fn level(this: u32, face: u32, level: u32) -> Option<u32> {
    level_locked(&lock(), this, face, level)
}

fn level_count(this: u32) -> u32 {
    let state = lock();
    let Some(o) = state.objects.get(&this) else {
        return 0;
    };
    let faces = if o.kind == Some(Kind::CubeTexture) {
        6
    } else {
        1
    };
    o.children.len() as u32 / faces
}

// Wine: dlls/wined3d/texture.c wined3d_texture_set_lod
fn set_lod(this: u32, lod_new: u32) -> u32 {
    let mut state = lock();
    let Some(o) = state.objects.get_mut(&this) else {
        return 0;
    };
    if o.pool != D3DPOOL_MANAGED {
        return 0;
    }
    let faces = if o.kind == Some(Kind::CubeTexture) {
        6usize
    } else {
        1usize
    };
    let levels = o.children.len().checked_div(faces).unwrap_or(0).max(1) as u32;
    let old = o.lod;
    o.lod = lod_new.min(levels.saturating_sub(1));
    old
}

// Wine: dlls/wined3d/texture.c wined3d_texture_get_lod
fn get_lod(this: u32) -> u32 {
    let state = lock();
    state
        .objects
        .get(&this)
        .filter(|o| o.pool == D3DPOOL_MANAGED)
        .map_or(0, |o| o.lod)
}

/// Mark mip level `lvl` of a 2D/cube face dirty with `r` scaled down from level 0.
fn mark_scaled_dirty_rect(co: &mut Object, r: [i32; 4], lvl: u32, bump_gen: bool) {
    let shift = lvl.min(31);
    let mask = (1u32 << shift).saturating_sub(1);
    let ceil_shift = |v: i32| -> u32 { (v.max(0) as u32).saturating_add(mask).wrapping_shr(shift) };
    let l = (r[0].max(0) as u32)
        .wrapping_shr(shift)
        .min(co.width.saturating_sub(1));
    let t = (r[1].max(0) as u32)
        .wrapping_shr(shift)
        .min(co.height.saturating_sub(1));
    let rr = ceil_shift(r[2])
        .max(l.saturating_add(1).min(co.width))
        .min(co.width);
    let b = ceil_shift(r[3])
        .max(t.saturating_add(1).min(co.height))
        .min(co.height);
    let u = lock_extent(
        co.format,
        co.width,
        co.height,
        [l as i32, t as i32, rr as i32, b as i32],
    );
    let was = co.dirty;
    co.dirty = true;
    co.dirty_rect = union_rect(if was { co.dirty_rect } else { Some([0; 4]) }, Some(u));
    if bump_gen {
        bump_data_gen(co);
    }
}

/// Wine: dlls/wined3d/texture.c texture_resource_sub_resource_map &
/// dlls/wined3d/device.c wined3d_device_update_texture: a write lock of level 0 of a 2D or cube
/// texture marks every lower mip level of that face with the scaled rectangle so UpdateTexture
/// copies every level (R20).
fn propagate_level0_dirty_rect(
    state: &mut State,
    parent: u32,
    surface: u32,
    rect: Option<[i32; 4]>,
) {
    let Some(po) = state.objects.get(&parent).cloned() else {
        return;
    };
    let faces = match po.kind {
        Some(Kind::Texture) => 1usize,
        Some(Kind::CubeTexture) => 6usize,
        _ => return,
    };
    let levels = po.children.len().checked_div(faces).unwrap_or(0);
    if levels <= 1 {
        return;
    }
    let Some(pos) = po.children.iter().position(|&c| c == surface) else {
        return;
    };
    if pos.checked_rem(levels) != Some(0) {
        return;
    }
    let lower = po
        .children
        .get(pos.saturating_add(1)..pos.saturating_add(levels))
        .unwrap_or(&[]);
    match rect {
        None => {
            for &c in lower {
                if let Some(co) = state.objects.get_mut(&c) {
                    co.dirty = true;
                    co.dirty_rect = None;
                }
            }
        }
        Some(r) => {
            for (idx, &c) in lower.iter().enumerate() {
                if let Some(co) = state.objects.get_mut(&c) {
                    mark_scaled_dirty_rect(co, r, idx.saturating_add(1) as u32, false);
                }
            }
        }
    }
}

// Wine: dlls/wined3d/texture.c wined3d_texture_add_dirty_region
fn add_dirty_rect(ctx: &Context, this: u32, face: u32, dirty_rect: u32) -> u32 {
    let rect = (dirty_rect != 0).then(|| ctx.memory.read::<[i32; 4]>(dirty_rect));
    let mut state = lock();
    let Some(o) = state.objects.get(&this).cloned() else {
        return D3DERR_INVALIDCALL;
    };
    let faces = if o.kind == Some(Kind::CubeTexture) {
        6u32
    } else {
        1u32
    };
    if face >= faces {
        return D3DERR_INVALIDCALL;
    }
    if let Some(r) = rect {
        let (bw, bh, _) = format_block_dim(o.format);
        if !box_fits(r, (o.width, o.height), (bw, bh)) {
            return D3DERR_INVALIDCALL;
        }
    }
    if o.pool == D3DPOOL_DEFAULT {
        return S_OK;
    }
    let levels = o.children.len().checked_div(faces as usize).unwrap_or(0);
    let start = (face as usize).saturating_mul(levels);
    match rect {
        None => {
            for &c in o
                .children
                .get(start..start.saturating_add(levels))
                .unwrap_or(&[])
            {
                if let Some(co) = state.objects.get_mut(&c) {
                    mark_dirty(co);
                }
            }
        }
        Some(r) => {
            // Wine: dlls/wined3d/texture.c wined3d_texture_add_dirty_region &
            // dlls/wined3d/device.c wined3d_device_update_texture: a dirty rect on level 0
            // marks every lower mip level of that face with the rect scaled down.
            for (lvl, &c) in o
                .children
                .get(start..start.saturating_add(levels))
                .unwrap_or(&[])
                .iter()
                .enumerate()
            {
                let Some(co) = state.objects.get_mut(&c) else {
                    continue;
                };
                mark_scaled_dirty_rect(co, r, lvl as u32, true);
            }
        }
    }
    S_OK
}

// Wine: dlls/wined3d/texture.c wined3d_texture_add_dirty_region (3D volume)
fn add_dirty_box(ctx: &Context, this: u32, dirty_box: u32) -> u32 {
    let bx = (dirty_box != 0).then(|| ctx.memory.read::<[i32; 6]>(dirty_box));
    let mut state = lock();
    let Some(o) = state.objects.get(&this).cloned() else {
        return D3DERR_INVALIDCALL;
    };
    if let Some([l, t, r, b, f, k]) = bx {
        let (bw, bh, _) = format_block_dim(o.format);
        let depth_ok = f >= 0 && k > f && (k as u32) <= o.depth.max(1);
        if !depth_ok || !box_fits([l, t, r, b], (o.width, o.height), (bw, bh)) {
            return D3DERR_INVALIDCALL;
        }
    }
    if o.pool == D3DPOOL_DEFAULT {
        return S_OK;
    }
    for &c in &o.children {
        if let Some(co) = state.objects.get_mut(&c) {
            mark_dirty(co);
        }
    }
    S_OK
}

// Wine: include/d3d9.h D3DERR_MOREDATA, MAKE_D3DHRESULT(2151) (d3d8.h's is the same).
const D3DERR_MOREDATA: u32 = 0x8876_0867;
/// D3DSPD_IUNKNOWN: the data is an IUnknown pointer, held with a reference.
const D3DSPD_IUNKNOWN: u32 = 1;

/// An IUnknown entry's pointer.
fn private_object(bytes: &[u8]) -> u32 {
    bytes
        .get(..4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map_or(0, u32::from_le_bytes)
}

/// IUnknown::AddRef (`release` false) or Release of a COM object: one of ours directly, else
/// through the object's vtable (guest code).
fn com_call(ctx: &mut Context, obj: u32, release: bool) {
    if obj == 0 {
        return;
    }
    if lock().objects.contains_key(&obj) {
        if release {
            self::release(ctx, obj);
        } else {
            addref(obj);
        }
        return;
    }
    let vtable: u32 = ctx.memory.read(obj);
    let slot = if release { 8 } else { 4 };
    let method: u32 = ctx.memory.read(vtable.wrapping_add(slot));
    let f = ctx.indirect32(method);
    crate::ddraw::without_api_lock(|| {
        ctx.call_guest(f, &[obj]);
    });
}

fn com_addref(ctx: &mut Context, obj: u32) {
    com_call(ctx, obj, false);
}

fn com_release(ctx: &mut Context, obj: u32) {
    com_call(ctx, obj, true);
}

// provenance: wine-informed include/wine/wined3d.h wined3d_private_store_set_private_data (lines 2710-2740) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// SetPrivateData of any resource: `data_size` bytes from `data` under the GUID, or with
/// D3DSPD_IUNKNOWN the pointer `data` itself, holding a reference to it. A failing call leaves
/// what was there.
// Wine: include/wine/wined3d.h wined3d_private_store_set_private_data
fn set_private_data(
    ctx: &mut Context,
    this: u32,
    guid: u32,
    data: u32,
    data_size: u32,
    flags: u32,
) -> u32 {
    if guid == 0 {
        return D3DERR_INVALIDCALL;
    }
    let key = (this, ctx.memory.read::<[u8; 16]>(guid));
    let unk = flags & D3DSPD_IUNKNOWN != 0;
    let bytes = if unk {
        if data_size != 4 {
            return D3DERR_INVALIDCALL;
        }
        data.to_le_bytes().to_vec()
    } else {
        let (Ok(start), Ok(len)) = (usize::try_from(data), usize::try_from(data_size)) else {
            return D3DERR_INVALIDCALL;
        };
        let range = start..start.saturating_add(len);
        match ctx.memory.bytes.get(range) {
            Some(b) if data != 0 || data_size == 0 => b.to_vec(),
            _ => return D3DERR_INVALIDCALL,
        }
    };
    if unk {
        com_addref(ctx, data);
    }
    let old = lock().private_data.insert(key, (unk, bytes));
    if let Some((true, old)) = old {
        com_release(ctx, private_object(&old));
    }
    S_OK
}

/// SetPriority of a texture or buffer: a managed resource keeps the new priority and answers the
/// previous one; any other pool ignores it and answers 0.
// provenance: wine-informed dlls/wined3d/resource.c wined3d_resource_set_priority
// Wine: dlls/wined3d/resource.c wined3d_resource_set_priority (d3d9/texture.c, buffer.c);
// checks: dlls/d3d9/tests/device.c test_resource_priority.
fn set_priority(this: u32, priority: u32) -> u32 {
    const D3DPOOL_MANAGED: u32 = 1;
    match lock().objects.get_mut(&this) {
        Some(o) if o.pool == D3DPOOL_MANAGED => std::mem::replace(&mut o.priority, priority),
        _ => 0,
    }
}

/// GetPriority of a texture or buffer.
// provenance: wine-informed dlls/wined3d/resource.c wined3d_resource_get_priority
// Wine: dlls/wined3d/resource.c wined3d_resource_get_priority
fn get_priority(this: u32) -> u32 {
    lock().objects.get(&this).map_or(0, |o| o.priority)
}

// provenance: wine-port dlls/d3d9/d3d9_main.c d3d9_resource_get_private_data (lines 307-343) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// GetPrivateData: the entry's size through `size`; its bytes too when `data` isn't null and
/// they fit (D3DERR_MOREDATA if not), an IUnknown with one more reference.
// Wine: dlls/d3d9/d3d9_main.c d3d9_resource_get_private_data
fn get_private_data(ctx: &mut Context, this: u32, guid: u32, data: u32, size: u32) -> u32 {
    if guid == 0 {
        return D3DERR_NOTFOUND;
    }
    let key = (this, ctx.memory.read::<[u8; 16]>(guid));
    let Some((unk, bytes)) = lock().private_data.get(&key).cloned() else {
        return D3DERR_NOTFOUND;
    };
    if size == 0 {
        // Windows faults here (Wine's test_private_data says so); an error instead.
        return D3DERR_INVALIDCALL;
    }
    let size_in: u32 = ctx.memory.read(size);
    let stored = u32::try_from(bytes.len()).unwrap_or(u32::MAX);
    ctx.memory.write::<u32>(size, stored);
    if data == 0 {
        return S_OK;
    }
    if size_in < stored {
        return D3DERR_MOREDATA;
    }
    let Ok(start) = usize::try_from(data) else {
        return D3DERR_INVALIDCALL;
    };
    let Some(out) = ctx
        .memory
        .bytes
        .get_mut(start..start.saturating_add(bytes.len()))
    else {
        return D3DERR_INVALIDCALL;
    };
    for (o, b) in out.iter_mut().zip(&bytes) {
        *o = *b;
    }
    if unk {
        com_addref(ctx, private_object(&bytes));
    }
    S_OK
}

/// FreePrivateData: the entry goes, with the reference an IUnknown entry held.
// Wine: dlls/d3d9/d3d9_main.c d3d9_resource_free_private_data
fn free_private_data(ctx: &mut Context, this: u32, guid: u32) -> u32 {
    if guid == 0 {
        return D3DERR_NOTFOUND;
    }
    let key = (this, ctx.memory.read::<[u8; 16]>(guid));
    let Some((unk, bytes)) = lock().private_data.remove(&key) else {
        return D3DERR_NOTFOUND;
    };
    if unk {
        com_release(ctx, private_object(&bytes));
    }
    S_OK
}

/// Write `obj` (with a new reference) through `pp` under `st`; D3DERR_NOTFOUND for none.
fn out_ref_locked(ctx: &mut Context, st: &mut State, pp: u32, obj: u32) -> u32 {
    if pp == 0 {
        return D3DERR_INVALIDCALL;
    }
    if obj == 0 || addref_locked(st, obj) == 0 {
        ctx.memory.write::<u32>(pp, 0);
        return D3DERR_NOTFOUND;
    }
    ctx.memory.write::<u32>(pp, obj);
    S_OK
}

/// Copy a vertex declaration (D3DVERTEXELEMENT9 entries of 8 bytes up to D3DDECL_END, whose
/// Stream is 0xff) or shader bytecode (dwords up to the end token 0x0000ffff) out of guest
/// memory.
fn read_decl(ctx: &Context, addr: u32) -> Vec<u8> {
    let mut v = Vec::new();
    for i in 0..256u32 {
        let e: [u8; 8] = ctx.memory.read(addr + 8 * i);
        v.extend_from_slice(&e);
        if e[0] == 0xff && e[1] == 0 {
            break;
        }
    }
    v
}

/// A vertex or pixel shader from bytecode (for D3DX effects, which create their shaders from
/// data of their own): the shader object, as Create{Vertex,Pixel}Shader would make.
pub fn create_shader(ctx: &mut Context, vertex: bool, blob: Vec<u8>) -> u32 {
    let dumped = blob.clone();
    let kind = if vertex {
        Kind::VertexShader
    } else {
        Kind::PixelShader
    };
    let s = create(
        ctx,
        kind,
        Object {
            blob,
            ..Default::default()
        },
    );
    dump_shader(if vertex { "vs" } else { "ps" }, s, &dumped);
    s
}

/// The shader's byte code at `addr`; None if it isn't all guest memory (Windows faults reading
/// it: the callers fail with guest::bad_pointer).
fn read_shader(ctx: &Context, addr: u32) -> Option<Vec<u8>> {
    // Comments (CTAB and others) and, from shader model 2, instructions carry their lengths:
    // skip over them, so that a 0x0000ffff inside one doesn't end the shader. (Shader model 1
    // operand tokens have bit 31 set, so they can't be the end token.)
    let n = shader_words(|i| {
        crate::Ptr::<u32>::new(addr.wrapping_add(i.wrapping_mul(4)))
            .read(&ctx.memory)
            .unwrap_or(0x0000_ffff)
    });
    crate::guest::user_bytes(&ctx.memory, addr, 4 * n as usize).map(|b| b.to_vec())
}

/// A shader's length in dwords, end token included; `read(i)` is dword i.
fn shader_words(read: impl Fn(u32) -> u32) -> u32 {
    let major = (read(0) >> 8) & 0xff;
    let mut i = 1u32;
    while i < 1 << 16 {
        let t = read(i);
        i += 1;
        if t == 0x0000_ffff {
            break;
        }
        if t & 0xffff == 0xfffe {
            i += (t >> 16) & 0x7fff;
        } else if major >= 2 && t & 0x8000_0000 == 0 {
            i += (t >> 24) & 0xf;
        }
    }
    i.min(1 << 16)
}

#[cfg(test)]
mod read_shader_tests {
    #[test]
    fn end_token_inside_a_comment() {
        let words = [
            0xffff_0200u32,
            0x0002_fffe,
            0x0000_ffff,
            0x1234,
            0x0200_0001,
            0x800f_0800,
            0x80e4_0000,
            0x0000_ffff,
            0xdead,
        ];
        assert_eq!(super::shader_words(|i| words[i as usize]), 8);
    }
}

// provenance: wine-informed dlls/wined3d/shader.c wined3d_shader_get_byte_code (LGPL-2.1-or-later)
/// A shader's bytecode out (GetFunction). Wine: dlls/wined3d/shader.c
/// wined3d_shader_get_byte_code: NULL `data` answers the size in *size; a *size smaller than
/// the bytecode is D3DERR_INVALIDCALL with nothing written (not D3DERR_MOREDATA, despite MSDN);
/// else the bytecode is copied and *size left as it was. (A NULL `size` crashes in Wine:
/// D3DERR_INVALIDCALL here.)
fn out_bytecode(ctx: &mut Context, blob: &[u8], data: u32, size: u32) -> u32 {
    if size == 0 {
        return D3DERR_INVALIDCALL;
    }
    let len = blob.len() as u32;
    if data == 0 {
        if !crate::guest::write_bytes(&mut ctx.memory, size, &len.to_le_bytes()) {
            return D3DERR_INVALIDCALL;
        }
        return S_OK;
    }
    let have = crate::guest::bytes(&ctx.memory, size, 4)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes);
    match have {
        Some(have) if have >= len => {
            if crate::guest::write_bytes(&mut ctx.memory, data, blob) {
                S_OK
            } else {
                crate::guest::bad_pointer("GetFunction", data);
                D3DERR_INVALIDCALL
            }
        }
        _ => D3DERR_INVALIDCALL,
    }
}

// provenance: wine-informed dlls/d3d9/vertexdeclaration.c d3d9_vertex_declaration_GetDeclaration (LGPL-2.1-or-later)
/// A vertex declaration's elements out (GetDeclaration). Wine: dlls/d3d9/vertexdeclaration.c
/// d3d9_vertex_declaration_GetDeclaration: *count is always written; the elements are copied
/// when `elements` isn't NULL (no size check, as Wine's).
fn out_elements(ctx: &mut Context, blob: &[u8], elements: u32, count: u32) -> u32 {
    let n = (blob.len() >> 3) as u32; // 8-byte D3DVERTEXELEMENT9s
    if count == 0 || !crate::guest::write_bytes(&mut ctx.memory, count, &n.to_le_bytes()) {
        return D3DERR_INVALIDCALL;
    }
    if elements != 0 && !crate::guest::write_bytes(&mut ctx.memory, elements, blob) {
        crate::guest::bad_pointer("GetDeclaration", elements);
        return D3DERR_INVALIDCALL;
    }
    S_OK
}

/// D3DOK_NOAUTOGEN: the format is usable, but mipmaps aren't generated for it.
pub const D3DOK_NOAUTOGEN: u32 = 0x0876_086F;

/// D3DUSAGE_* bits CheckDeviceFormat looks at.
mod usage_bits {
    pub const RENDERTARGET: u32 = 0x1;
    pub const DEPTHSTENCIL: u32 = 0x2;
    pub const SOFTWAREPROCESSING: u32 = 0x10;
    pub const DYNAMIC: u32 = 0x200;
    pub const AUTOGENMIPMAP: u32 = 0x400;
    pub const QUERY_LEGACYBUMPMAP: u32 = 0x8000;
    pub const QUERY_SRGBREAD: u32 = 0x1_0000;
    pub const QUERY_FILTER: u32 = 0x2_0000;
    pub const QUERY_SRGBWRITE: u32 = 0x4_0000;
    pub const QUERY_POSTPIXELSHADER_BLENDING: u32 = 0x8_0000;
    pub const QUERY_VERTEXTEXTURE: u32 = 0x10_0000;
    pub const QUERY_WRAPANDMIP: u32 = 0x20_0000;
    /// wined3d's WINED3DUSAGE_MASK | WINED3DUSAGE_QUERY_MASK: the bits d3d9 passes on (the
    /// render target and depth bits become bind flags).
    pub const CHECKED: u32 = 0x1000_7bf0 | 0x003f_8400;
}

/// What the device does with a format, as CheckDeviceFormat reports it: what our backends
/// implement, not what a period card did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FormatCaps {
    /// Sampled as a texture.
    texture: bool,
    render_target: bool,
    depth_stencil: bool,
    /// Linear filtering (32-bit floats need a WebGPU feature D3D9-era cards lacked anyway).
    filter: bool,
    /// Blending as a render target (32-bit floats: as filtering).
    blend: bool,
    /// Sampled by a vertex shader (the WebGPU backend's texldl; the GL backend has none).
    vertex_texture: bool,
    /// D3DUSAGE_QUERY_LEGACYBUMPMAP: a signed format for texbem / BUMPENVMAP.
    bump: bool,
}

/// FormatCaps of `format`; None for formats the device doesn't know (vendor FOURCCs among them:
/// INTZ, DF16/DF24, NULL, ATI1/2, RESZ; refusing them selects the games' portable paths).
fn format_caps(format: u32, webgpu: bool) -> Option<FormatCaps> {
    use format::fmt::*;
    if matches!(format, INTZ | NULL) {
        return None;
    }
    let glf = format::gl_format(format)?;
    let float32 = matches!(format, R32F | G32R32F | A32B32G32R32F);
    // Render targets: the formats the backends store at their own precision and render to.
    // Not R8G8B8 (no D3D9 card renders to it), the 8-bit, luminance, alpha, palette and bump
    // formats (stored expanded or converted: what a draw writes isn't what Direct3D would
    // keep), G16R16 and A16B16G16R16 (stored as 8 bits: their precision would be lost), DXT.
    let render_target = matches!(
        format,
        A8R8G8B8
            | X8R8G8B8
            | A8B8G8R8
            | X8B8G8R8
            | R5G6B5
            | X1R5G5B5
            | A1R5G5B5
            | A4R4G4B4
            | X4R4G4B4
            | A2B10G10R10
            | A2R10G10B10
            | R16F
            | G16R16F
            | A16B16G16R16F
            | R32F
            | G32R32F
            | A32B32G32R32F
    );
    Some(FormatCaps {
        // Depth formats aren't sampled as Direct3D samples them (NVIDIA's hardware shadow maps
        // compare; we'd return the depth), so they aren't textures (as on ATI cards).
        texture: !glf.depth,
        render_target,
        depth_stencil: glf.depth,
        filter: !glf.depth && !float32,
        // Native OpenGL supports blending on 32-bit float render targets; WebGL2 requires
        // `EXT_float_blend` (not yet queried from the page) and WebGPU requires the optional
        // `float32-blendable` feature (Wine: dlls/d3d9/tests/visual.c
        // test_post_pixelshader_blending).
        blend: render_target && (!float32 || (!webgpu && !cfg!(target_family = "wasm"))),
        vertex_texture: webgpu && !glf.depth,
        bump: matches!(format, V8U8 | L6V5U5 | X8L8V8U8 | Q8W8V8U8 | V16U16),
    })
}

// provenance: wine-informed dlls/d3d9/directx.c d3d9_CheckDeviceFormat
/// IDirect3D9::CheckDeviceFormat: whether `format` serves as a resource of type `rtype` (a
/// D3DRESOURCETYPE) with `usage`, on adapter `adapter` in display format `adapter_format`.
// Wine: dlls/d3d9/directx.c d3d9_CheckDeviceFormat, dlls/wined3d/directx.c
// wined3d_check_device_format (the order of the checks and the usage each type allows)
fn check_format(
    adapter: u32,
    adapter_format: u32,
    usage: u32,
    rtype: u32,
    format: u32,
    webgpu: bool,
) -> u32 {
    use usage_bits::*;
    if adapter != 0 {
        return D3DERR_INVALIDCALL;
    }
    if !matches!(adapter_format, D3DFMT_X8R8G8B8 | 23 | 24) {
        // Display formats: X8R8G8B8, R5G6B5, X1R5G5B5.
        return if adapter_format == 0 {
            D3DERR_INVALIDCALL
        } else {
            D3DERR_NOTAVAILABLE
        };
    }
    let (rt, ds) = (usage & RENDERTARGET != 0, usage & DEPTHSTENCIL != 0);
    let usage = usage & CHECKED;
    const SURFACE: u32 = 1;
    const VOLUME: u32 = 2;
    const TEXTURE: u32 = 3;
    const VOLUMETEXTURE: u32 = 4;
    const CUBETEXTURE: u32 = 5;
    const VERTEXBUFFER: u32 = 6;
    const INDEXBUFFER: u32 = 7;
    let (sampled, cube) = match rtype {
        SURFACE => (false, false),
        TEXTURE => (true, false),
        CUBETEXTURE => (true, true),
        VOLUME | VOLUMETEXTURE => {
            // Volumes: never render targets or depth buffers.
            let allowed = DYNAMIC
                | SOFTWAREPROCESSING
                | QUERY_FILTER
                | QUERY_POSTPIXELSHADER_BLENDING
                | QUERY_SRGBREAD
                | QUERY_SRGBWRITE
                | QUERY_VERTEXTEXTURE
                | QUERY_WRAPANDMIP;
            if rt || ds || usage & !allowed != 0 {
                return D3DERR_NOTAVAILABLE;
            }
            (true, false)
        }
        VERTEXBUFFER | INDEXBUFFER => {
            // Wine: dlls/d3d9/tests/device.c test_check_device_format: Windows rejects
            // D3DRTYPE_VERTEXBUFFER and D3DRTYPE_INDEXBUFFER with D3DERR_INVALIDCALL.
            return D3DERR_INVALIDCALL;
        }
        _ => return D3DERR_INVALIDCALL,
    };
    if rtype == SURFACE || rtype == TEXTURE || rtype == CUBETEXTURE {
        let mut allowed = QUERY_POSTPIXELSHADER_BLENDING;
        if rt {
            allowed |= QUERY_SRGBWRITE;
        }
        if sampled {
            allowed |= DYNAMIC
                | SOFTWAREPROCESSING
                | QUERY_FILTER
                | AUTOGENMIPMAP
                | QUERY_LEGACYBUMPMAP
                | QUERY_SRGBREAD
                | QUERY_SRGBWRITE
                | QUERY_VERTEXTEXTURE
                | QUERY_WRAPANDMIP;
            if cube {
                allowed &= !QUERY_LEGACYBUMPMAP;
            }
        }
        if usage & !allowed != 0 || (cube && ds) {
            return D3DERR_NOTAVAILABLE;
        }
    }
    let Some(c) = format_caps(format, webgpu) else {
        return D3DERR_NOTAVAILABLE;
    };
    // Depth-stencil formats are not supported as plain surfaces without D3DUSAGE_DEPTHSTENCIL
    // (Wine: dlls/d3d9/tests/device.c & dlls/d3d8/tests/device.c test_resource_format).
    if rtype == SURFACE && !ds && c.depth_stencil {
        return D3DERR_NOTAVAILABLE;
    }
    // A plain surface (no usage) only needs to be blittable: any non-depth known format.
    let need = [
        (sampled, c.texture),
        (rt, c.render_target),
        (ds, c.depth_stencil),
        (usage & QUERY_FILTER != 0, c.filter),
        (usage & QUERY_POSTPIXELSHADER_BLENDING != 0, c.blend),
        (usage & QUERY_VERTEXTEXTURE != 0, c.vertex_texture),
        (usage & QUERY_LEGACYBUMPMAP != 0, c.bump),
        // sRGB reads and writes aren't implemented.
        (usage & (QUERY_SRGBREAD | QUERY_SRGBWRITE) != 0, false),
    ];
    if need.iter().any(|&(asked, has)| asked && !has) {
        // Refusals where Wine (on a period card) says yes and we can't do the work: logged
        // (issue 1284; Wine's visual.c srgbtexture_test, volume_srgb_test,
        // srgbwrite_format_test and shadow_test skip on them).
        if usage & (QUERY_SRGBREAD | QUERY_SRGBWRITE) != 0 {
            crate::faked::faked!(
                "d3d9",
                "CheckDeviceFormat: D3DUSAGE_QUERY_SRGBREAD/SRGBWRITE refused (sRGB reads and writes aren't implemented; Wine: supported)"
            );
        } else if sampled && c.depth_stencil {
            crate::faked::faked!(
                "d3d9",
                "CheckDeviceFormat: a depth format as a texture refused (sampling it doesn't compare as a hardware shadow map; Wine: supported)"
            );
        } else if rt
            && !c.render_target
            && matches!(
                format,
                format::fmt::L8 | format::fmt::G16R16 | format::fmt::A16B16G16R16
            )
        {
            crate::faked::faked!(
                "d3d9",
                "CheckDeviceFormat: L8/G16R16/A16B16G16R16 render targets refused (stored expanded or at 8 bits, so a draw wouldn't keep what Direct3D keeps; Wine: supported)"
            );
        } else if usage & (QUERY_FILTER | QUERY_POSTPIXELSHADER_BLENDING) != 0
            && matches!(
                format,
                format::fmt::R32F | format::fmt::G32R32F | format::fmt::A32B32G32R32F
            )
        {
            crate::faked::faked!(
                "d3d9",
                "CheckDeviceFormat: filtering or blending a 32-bit float format refused (not implemented for them; Wine: supported on a card that does)"
            );
        }
        return D3DERR_NOTAVAILABLE;
    }
    // Mipmaps are generated for render target formats that filter (autogen_supported);
    // others: wined3d's answer when it can't.
    if usage & AUTOGENMIPMAP != 0 && !(c.render_target && c.filter) {
        return D3DOK_NOAUTOGEN;
    }
    S_OK
}

/// IDirect3D9::CheckDeviceFormatConversion: same-format conversion succeeds; cross-format
/// conversion follows Wine's rule (refuse depth sources, sources without blit support, and
/// destinations without a red channel), plus the `R32F -> R16F` exception checked by Wine's
/// `dlls/d3d9/tests/visual.c test_format_conversion`.
// Wine: dlls/d3d9/directx.c d3d9_CheckDeviceFormatConversion,
// dlls/wined3d/directx.c wined3d_check_device_format_conversion,
// dlls/d3d9/tests/visual.c test_format_conversion
fn check_format_conversion(adapter: u32, src_format: u32, dst_format: u32) -> u32 {
    use format::fmt::*;
    if adapter != 0 {
        return D3DERR_INVALIDCALL;
    }
    if src_format == dst_format {
        return S_OK;
    }
    // Wine: dlls/d3d9/tests/visual.c test_format_conversion expects R32F -> R16F refused.
    if src_format == R32F && dst_format == R16F {
        return D3DERR_NOTAVAILABLE;
    }
    const YUY2: u32 = fourcc(b"YUY2");
    const UYVY: u32 = fourcc(b"UYVY");
    const R8G8_B8G8: u32 = fourcc(b"RGBG");
    const G8R8_G8B8: u32 = fourcc(b"GRGB");
    let src_ok = matches!(src_format, YUY2 | UYVY | R8G8_B8G8 | G8R8_G8B8)
        || format::gl_format(src_format).is_some_and(|f| !f.depth);
    let dst_ok = matches!(
        dst_format,
        R8G8B8
            | A8R8G8B8
            | X8R8G8B8
            | R5G6B5
            | X1R5G5B5
            | A1R5G5B5
            | A4R4G4B4
            | R3G3B2
            | A8R3G3B2
            | X4R4G4B4
            | A2B10G10R10
            | A8B8G8R8
            | X8B8G8R8
            | G16R16
            | A2R10G10B10
            | A16B16G16R16
            | R16F
            | G16R16F
            | A16B16G16R16F
            | R32F
            | G32R32F
            | A32B32G32R32F
    );
    if src_ok && dst_ok {
        S_OK
    } else {
        D3DERR_NOTAVAILABLE
    }
}

/// D3DPRASTERCAPS_WFOG.
pub(crate) const RASTERCAPS_WFOG: u32 = 0x0010_0000;

// provenance: wine-informed dlls/wined3d/directx.c wined3d_get_device_caps
/// D3DCAPS9 RasterCaps: DITHER, ZTEST, FOGVERTEX, FOGTABLE, MIPMAPLODBIAS, FOGRANGE, ANISOTROPY,
/// ZFOG, COLORPERSPECTIVE, SCISSORTEST, (SLOPESCALE)DEPTHBIAS, MULTISAMPLE_TOGGLE, and on GL
/// WFOG, as Wine 12.0-rc1 reports (directx.c:2459-2460: WINED3DPRASTERCAPS_WFOG |
/// WINED3DPRASTERCAPS_ZFOG). GL's table fog goes by w (1 / rhw for XYZRHW) under a perspective
/// projection (glsl::fog_coord), as d3d9 visual.c test_fog expects from Windows. Wine fogs a
/// pre-3.0 vertex shader by w too (shader.c:2716 VS_FOG_W, glsl_shader.c:8146-8148) but
/// fixed-function vertices by abs(ec_pos.z) and XYZRHW ones by ec_pos.z, the vertex's own z
/// (glsl_shader.c:9432, 9436): the todo_wine_if at visual.c:28755. WebGPU's goes by the
/// fragment's window z (wgsl.rs frag_epilogue; a "faked" report per draw, wgpu note_table_fog),
/// where a game told WFOG would set FOGSTART/FOGEND in eye units and get almost no fog.
pub(crate) fn raster_caps(webgpu: bool) -> u32 {
    0x0f63_2191 | if webgpu { 0 } else { RASTERCAPS_WFOG }
}

// provenance: wine-informed dlls/wined3d/directx.c wined3d_get_device_caps
/// D3DCAPS9 (304 bytes) of a shader model 3 card, written at `caps`.
pub(crate) fn device_caps(ctx: &mut Context, caps: u32) {
    let mut c = [0u32; 76];
    let f = |v: f32| v.to_bits();
    c[0] = 1; // DeviceType: D3DDEVTYPE_HAL
    c[2] = 0x0002_0000; // Caps: D3DCAPS_READ_SCANLINE
    c[3] = 0x2002_0000; // Caps2: DYNAMICTEXTURES | FULLSCREENGAMMA
    c[4] = 0x320; // Caps3: ALPHA_FULLSCREEN_FLIP_OR_DISCARD | COPY_TO_VIDMEM | COPY_TO_SYSTEMMEM
    c[5] = 0x8000_000f; // PresentationIntervals: IMMEDIATE | ONE..FOUR
    c[7] = 0x0019_aff0; // DevCaps: EXECUTE*, TLVERTEX*, TEXTURE*, DRAWPRIMITIVES2(EX), HWTNL, HWRASTERIZATION, PUREDEVICE
    c[8] = 0x000f_cef2; // PrimitiveMiscCaps: MASKZ, CULL*, COLORWRITEENABLE, CLIPTLVERTS, TSSARGTEMP, BLENDOP, INDEPENDENTWRITEMASKS, PERSTAGECONSTANT, FOGANDSPECULARALPHA, SEPARATEALPHABLEND, MRT*
    c[9] = raster_caps(backend::webgpu());
    c[10] = 0xff; // ZCmpCaps: all
    c[11] = 0x3fff; // SrcBlendCaps
    c[12] = 0x3fff; // DestBlendCaps
    c[13] = 0xff; // AlphaCmpCaps
    c[14] = 0x8_4208; // ShadeCaps: COLOR/SPECULAR/ALPHAGOURAUD, FOGGOURAUD
    c[15] = 0x0001_ec45; // TextureCaps: PERSPECTIVE, ALPHA, TEXREPEATNOTSCALEDBYSIZE, PROJECTED, CUBEMAP, VOLUMEMAP, MIPMAP, MIPVOLUMEMAP, MIPCUBEMAP
    c[16] = 0x0703_0700; // TextureFilterCaps: MIN/MAG point, linear, anisotropic; MIP point, linear
    c[17] = 0x0703_0700;
    c[18] = 0x0303_0300;
    c[19] = 0x3f; // TextureAddressCaps: all
    c[20] = 0x3f;
    c[21] = 0x1f; // LineCaps
    c[22] = 8192; // MaxTextureWidth
    c[23] = 8192; // MaxTextureHeight
    c[24] = 2048; // MaxVolumeExtent
    c[25] = 8192; // MaxTextureRepeat
    c[26] = 8192; // MaxTextureAspectRatio
    c[27] = 16; // MaxAnisotropy
    c[28] = f(1e10); // MaxVertexW
    c[29] = f(-1e8); // GuardBand
    c[30] = f(-1e8);
    c[31] = f(1e8);
    c[32] = f(1e8);
    c[34] = 0x1ff; // StencilCaps: all, TWOSIDED
    c[35] = 0x0010_0008; // FVFCaps: PSIZE, 8 texcoords
    c[36] = 0x03ff_ffff; // TextureOpCaps: all
    c[37] = 8; // MaxTextureBlendStages
    c[38] = 8; // MaxSimultaneousTextures
    c[39] = 0x17b; // VertexProcessingCaps: TEXGEN, MATERIALSOURCE7, DIRECTIONAL/POSITIONALLIGHTS, LOCALVIEWER, TWEENING, TEXGEN_SPHEREMAP
    c[40] = 8; // MaxActiveLights
    // User clip planes: the WebGPU backend's (wgpu, wgsl.rs CLIP); the GL backend has none.
    c[41] = max_user_clip_planes(); // MaxUserClipPlanes
    c[42] = 4; // MaxVertexBlendMatrices
    c[43] = 0; // MaxVertexBlendMatrixIndex
    c[44] = f(64.0); // MaxPointSize
    c[45] = 0x00ff_ffff; // MaxPrimitiveCount
    c[46] = 0x00ff_ffff; // MaxVertexIndex
    c[47] = 16; // MaxStreams
    c[48] = 255; // MaxStreamStride
    // THESEUS_D3D9_SM=1 or 2: report a shader model 1.1 or 2 card (games then take those
    // paths).
    let sm = match host::env_var("THESEUS_D3D9_SM").as_deref() {
        Some("1") => 0x0101,
        Some("2") => 0x0200,
        _ => 0x0300,
    };
    c[49] = 0xfffe_0000 | sm; // VertexShaderVersion: vs_3_0
    c[50] = 256; // MaxVertexShaderConst
    c[51] = 0xffff_0000 | sm; // PixelShaderVersion: ps_3_0
    c[52] = f(65504.0); // PixelShader1xMaxValue
    c[53] = 0x51; // DevCaps2: STREAMOFFSET, CAN_STRETCHRECT_FROM_TEXTURES, VERTEXELEMENTSCANSHARESTREAMOFFSET
    c[58] = 1; // NumberOfAdaptersInGroup
    // Not UDEC3 or DEC3N (0x40, 0x80): no vertex format for them (wgpu vertex_format), as in
    // Wine, which reports neither.
    // Wine: dlls/wined3d/directx.c wined3d_get_device_caps (DeclTypes)
    c[59] = 0x33f; // DeclTypes: UBYTE4(N), SHORT2N/4N, USHORT2N/4N, FLOAT16_2/4
    // Multiple render targets: the WebGPU backend's pixel shaders write oC0-oC3; the GL
    // backend's one colour output.
    // (Wine reports 4; issue 1284: Wine's visual.c multiple_rendertargets_test skips on GL.)
    c[60] = if backend::webgpu() {
        4
    } else {
        crate::faked::faked!(
            "d3d9",
            "D3DCAPS9.NumSimultaneousRTs 1 on the GL backend (its pixel shaders have one colour output; Wine: 4)"
        );
        1
    }; // NumSimultaneousRTs
    c[61] = 0x0303_0000; // StretchRectFilterCaps: MIN/MAG point, linear
    // VS20Caps { Caps, DynamicFlowControlDepth, NumTemps, StaticFlowControlDepth }
    c[62..66].copy_from_slice(&[1, 24, 32, 4]);
    // PS20Caps { Caps, DynamicFlowControlDepth, NumTemps, StaticFlowControlDepth, NumInstructionSlots }
    c[66..71].copy_from_slice(&[0x1f, 24, 32, 4, 512]);
    c[71] = 0x0303_0000; // VertexTextureFilterCaps
    c[72] = 65535; // MaxVShaderInstructionsExecuted
    c[73] = 65535; // MaxPShaderInstructionsExecuted
    c[74] = 32768; // MaxVertexShader30InstructionSlots
    c[75] = 32768; // MaxPixelShader30InstructionSlots
    ctx.memory.write(caps, c);
}

/// D3DADAPTER_IDENTIFIER9 (1100 bytes): Driver[512], Description[512], DeviceName[32],
/// DriverVersion (8), VendorId, DeviceId, SubSysId, Revision, DeviceIdentifier (GUID), WHQLLevel.
fn adapter_identifier(ctx: &mut Context, id: u32) -> bool {
    let mut b = [0u8; 1100];
    let mut put = |at: usize, s: &[u8]| {
        for (d, s) in b.iter_mut().skip(at).zip(s) {
            *d = *s;
        }
    };
    put(0, b"theseus_d3d9.dll");
    put(512, b"Theseus Direct3D 9");
    put(1024, b"\\\\.\\DISPLAY1");
    // DriverVersion 6.14.10.6000 (low dword 10.6000, high 6.14).
    // VendorId, DeviceId: an NVIDIA GeForce 7800 GTX, a card of the game's era.
    let words: [(usize, u32); 11] = [
        (1056, (10 << 16) | 6000),
        (1060, (6 << 16) | 14),
        (1064, 0x10de),
        (1068, 0x0091),
        (1072, 0),
        (1076, 0),
        (1080, 0x5448_4553),
        (1084, 0x5553),
        (1088, 0xd3d9),
        (1092, 0x1),
        (1096, 1),
    ];
    for (at, v) in words {
        put(at, &v.to_le_bytes());
    }
    crate::guest::write_user(&mut ctx.memory, id, &b)
}

// Wine: dlls/d3d9/d3d9_main.c Direct3DCreate9
#[win32_derive::dllexport(nolock)]
pub fn Direct3DCreate9(ctx: &mut Context, SDKVersion: u32) -> u32 {
    note("Direct3DCreate9");
    log::info!("d3d9: Direct3DCreate9({SDKVersion:#x})");
    let d3d = create(ctx, Kind::D3D, Object::default());
    lock().d3d = d3d;
    d3d
}

/// DebugSetMute: silences the debug runtime's output; there is none, so nothing to do, as in
/// Wine. (A no-op by design, not a stub: Wine's does exactly this.)
// Wine: dlls/d3d9/d3d9_main.c DebugSetMute ("nothing to do")
#[win32_derive::dllexport(nolock)]
pub fn DebugSetMute(_ctx: &mut Context) {}

/// Direct3DCreate9Ex: no IDirect3D9Ex (its device, swap chain and Ex methods aren't
/// implemented), so the factory answers as Windows and Wine do where Direct3D 9Ex isn't
/// available: D3DERR_NOTAVAILABLE and no object. Programs (and Wine's d3d9ex tests) then fall
/// back to Direct3DCreate9. A deliberate divergence from Wine, which implements it: faked.
// Wine: dlls/d3d9/d3d9_main.c Direct3DCreate9Ex (D3DERR_NOTAVAILABLE when d3d9_init fails)
#[win32_derive::dllexport(nolock)]
pub fn Direct3DCreate9Ex(ctx: &mut Context, SDKVersion: u32, ppD3D: u32) -> u32 {
    const D3DERR_NOTAVAILABLE: u32 = 0x8876_086a;
    log::info!("d3d9: Direct3DCreate9Ex({SDKVersion:#x}): not available");
    crate::faked::faked!(
        "d3d9",
        "Direct3DCreate9Ex: D3DERR_NOTAVAILABLE (no IDirect3D9Ex)"
    );
    if ppD3D != 0 {
        ctx.memory.write::<u32>(ppD3D, 0);
    }
    D3DERR_NOTAVAILABLE
}

/// D3DPERF_BeginEvent/EndEvent nesting depth (Wine: dlls/d3d9/d3d9_main.c D3DPERF_event_level).
static PERF_EVENT_LEVEL: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(0);

/// D3DPERF_*: the profiler (PIX) markers. With no profiler attached, as here, Windows records
/// nothing: BeginEvent returns the nesting level before the call, EndEvent the level after,
/// GetStatus 0 and QueryRepeatFrame FALSE; SetMarker, SetRegion and SetOptions do nothing.
// Wine: dlls/d3d9/d3d9_main.c D3DPERF_BeginEvent .. D3DPERF_SetRegion
#[win32_derive::dllexport(nolock)]
pub fn D3DPERF_BeginEvent(_ctx: &mut Context, _col: u32, _wszName: u32) -> i32 {
    note("D3DPERF_BeginEvent");
    PERF_EVENT_LEVEL.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// See D3DPERF_BeginEvent.
// Wine: dlls/d3d9/d3d9_main.c D3DPERF_EndEvent
#[win32_derive::dllexport(nolock)]
pub fn D3DPERF_EndEvent(_ctx: &mut Context) -> i32 {
    note("D3DPERF_EndEvent");
    PERF_EVENT_LEVEL
        .fetch_sub(1, std::sync::atomic::Ordering::Relaxed)
        .wrapping_sub(1)
}

/// See D3DPERF_BeginEvent.
// Wine: dlls/d3d9/d3d9_main.c D3DPERF_GetStatus
#[win32_derive::dllexport(nolock)]
pub fn D3DPERF_GetStatus(_ctx: &mut Context) -> u32 {
    note("D3DPERF_GetStatus");
    0
}

/// See D3DPERF_BeginEvent.
// Wine: dlls/d3d9/d3d9_main.c D3DPERF_QueryRepeatFrame
#[win32_derive::dllexport(nolock)]
pub fn D3DPERF_QueryRepeatFrame(_ctx: &mut Context) -> u32 {
    note("D3DPERF_QueryRepeatFrame");
    0
}

/// See D3DPERF_BeginEvent.
// Wine: dlls/d3d9/d3d9_main.c D3DPERF_SetMarker
#[win32_derive::dllexport(nolock)]
pub fn D3DPERF_SetMarker(_ctx: &mut Context, _col: u32, _wszName: u32) {
    note("D3DPERF_SetMarker");
}

/// See D3DPERF_BeginEvent.
// Wine: dlls/d3d9/d3d9_main.c D3DPERF_SetRegion
#[win32_derive::dllexport(nolock)]
pub fn D3DPERF_SetRegion(_ctx: &mut Context, _col: u32, _wszName: u32) {
    note("D3DPERF_SetRegion");
}

/// See D3DPERF_BeginEvent.
// Wine: dlls/d3d9/d3d9_main.c D3DPERF_SetOptions
#[win32_derive::dllexport(nolock)]
pub fn D3DPERF_SetOptions(_ctx: &mut Context, _dwOptions: u32) {
    note("D3DPERF_SetOptions");
}

/// Direct3DShaderValidatorCreate9: Wine's stub validator, one static object whose Begin,
/// Instruction and End accept everything (S_OK) without validating; its QueryInterface refuses
/// every interface, AddRef answers 2 and Release 1. A program translated whole has the methods
/// only with "dynamic d3d9_validator" in its layout; without them, NULL (logged).
// Wine: dlls/d3d9/d3d9_main.c Direct3DShaderValidatorCreate9, shader_validator_*
// Self-locked via its static `VALIDATOR` mutex.
#[win32_derive::dllexport]
pub fn Direct3DShaderValidatorCreate9(ctx: &mut Context) -> u32 {
    crate::faked::faked!(
        "d3d9",
        "Direct3DShaderValidatorCreate9: a validator that validates nothing (as Wine's stub)"
    );
    static VALIDATOR: std::sync::Mutex<u32> = std::sync::Mutex::new(0);
    let mut v = VALIDATOR.lock().unwrap_or_else(|e| e.into_inner());
    if *v == 0 {
        let all = crate::d3d9_validator::IDirect3DShaderValidator9::EXPORTS
            .iter()
            .all(|m| crate::kernel32::lookup_export(crate::d3d9_validator::DLL, m).is_some());
        if !all {
            // A program translated without "dynamic d3d9_validator" (ingest adds it to new
            // layouts): no validator, said.
            crate::faked::faked!(
                "d3d9",
                "Direct3DShaderValidatorCreate9: NULL (layout lacks \"dynamic d3d9_validator\")"
            );
            return 0;
        }
        *v = crate::d3d9_validator::IDirect3DShaderValidator9::new(ctx);
    }
    *v
}

// Interfaces: generated by deusex-web hitmanbm/gen_com.py from Wine's include/d3d9.h, then
// written by hand where a game needs more than the default.

/// IDirect3D9: 17 methods.
pub mod IDirect3D9 {
    use super::*;

    com_methods!(
        "IDirect3D9",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "RegisterSoftwareDevice",
            "GetAdapterCount",
            "GetAdapterIdentifier",
            "GetAdapterModeCount",
            "EnumAdapterModes",
            "GetAdapterDisplayMode",
            "CheckDeviceType",
            "CheckDeviceFormat",
            "CheckDeviceMultiSampleType",
            "CheckDepthStencilMatch",
            "CheckDeviceFormatConversion",
            "GetDeviceCaps",
            "GetAdapterMonitor",
            "CreateDevice",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d9/directx.c d3d9_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3D9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/directx.c d3d9_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3D9::AddRef");
        addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/directx.c d3d9_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3D9::Release");
        release(ctx, this)
    }

    /// HRESULT (void* pInitializeFunction)
    #[win32_derive::dllexport(nolock)]
    pub fn RegisterSoftwareDevice(
        _ctx: &mut Context,
        _this: u32,
        _pInitializeFunction: u32,
    ) -> u32 {
        // Wine: dlls/d3d9/directx.c d3d9_RegisterSoftwareDevice ->
        // wined3d_register_software_device, a stub returning WINED3D_OK; the device is unused.
        note("IDirect3D9::RegisterSoftwareDevice");
        crate::faked::faked!(
            "d3d9",
            "IDirect3D9::RegisterSoftwareDevice accepted and unused (as Wine's stub)"
        );
        S_OK
    }

    /// UINT ()
    // Wine: dlls/d3d9/directx.c d3d9_GetAdapterCount
    #[win32_derive::dllexport(nolock)]
    pub fn GetAdapterCount(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3D9::GetAdapterCount");
        1
    }

    /// HRESULT (UINT Adapter; DWORD Flags; D3DADAPTER_IDENTIFIER9* pIdentifier)
    #[win32_derive::dllexport(nolock)]
    pub fn GetAdapterIdentifier(
        ctx: &mut Context,
        _this: u32,
        Adapter: u32,
        _Flags: u32,
        pIdentifier: u32,
    ) -> u32 {
        note("IDirect3D9::GetAdapterIdentifier");
        if Adapter != 0 {
            return D3DERR_INVALIDCALL;
        }
        // Wine: dlls/d3d9/directx.c d3d9_GetAdapterIdentifier stores into the caller's
        // structure, which faults outside the memory (guest::bad_pointer, D3DERR_INVALIDCALL).
        if !adapter_identifier(ctx, pIdentifier) {
            crate::guest::bad_pointer("IDirect3D9::GetAdapterIdentifier", pIdentifier);
            return D3DERR_INVALIDCALL;
        }
        S_OK
    }

    /// UINT (UINT Adapter; D3DFORMAT Format)
    // Wine: dlls/d3d9/directx.c d3d9_GetAdapterModeCount
    #[win32_derive::dllexport(nolock)]
    pub fn GetAdapterModeCount(_ctx: &mut Context, _this: u32, Adapter: u32, Format: u32) -> u32 {
        note("IDirect3D9::GetAdapterModeCount");
        mode_count(Adapter, Format)
    }

    /// The display modes of an adapter in a format: MODES, in the two display formats.
    pub(super) fn mode_count(Adapter: u32, Format: u32) -> u32 {
        match Format {
            D3DFMT_X8R8G8B8 | D3DFMT_R5G6B5 if Adapter == 0 => MODES.len() as u32,
            _ => 0,
        }
    }

    /// HRESULT (UINT Adapter; D3DFORMAT Format; UINT Mode; D3DDISPLAYMODE* pMode)
    #[win32_derive::dllexport(nolock)]
    pub fn EnumAdapterModes(
        ctx: &mut Context,
        _this: u32,
        Adapter: u32,
        Format: u32,
        Mode: u32,
        pMode: u32,
    ) -> u32 {
        note("IDirect3D9::EnumAdapterModes");
        // D3DDISPLAYMODE { Width, Height, RefreshRate, Format }. The modes GetAdapterModeCount
        // counts for this format, no others (as Wine: D3DERR_INVALIDCALL past the count, and for
        // a format without modes), never a zeroed mode.
        if mode_count(Adapter, Format) <= Mode {
            return D3DERR_INVALIDCALL;
        }
        match MODES.get(Mode as usize) {
            Some(&(w, h)) if Adapter == 0 => {
                ctx.memory.write::<[u32; 4]>(pMode, [w, h, 60, Format]);
                S_OK
            }
            _ => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (UINT Adapter; D3DDISPLAYMODE* pMode)
    // Wine: dlls/d3d9/directx.c d3d9_GetAdapterDisplayMode
    #[win32_derive::dllexport(nolock)]
    pub fn GetAdapterDisplayMode(ctx: &mut Context, _this: u32, _Adapter: u32, pMode: u32) -> u32 {
        note("IDirect3D9::GetAdapterDisplayMode");
        ctx.memory
            .write::<[u32; 4]>(pMode, [DESKTOP.0, DESKTOP.1, 60, D3DFMT_X8R8G8B8]);
        S_OK
    }

    /// HRESULT (UINT iAdapter; D3DDEVTYPE DevType; D3DFORMAT DisplayFormat; D3DFORMAT BackBufferFormat; BOOL bWindowed)
    #[win32_derive::dllexport(nolock)]
    // provenance: wine-informed dlls/d3d9/directx.c d3d9_CheckDeviceType, dlls/wined3d/directx.c wined3d_check_device_type
    pub fn CheckDeviceType(
        _ctx: &mut Context,
        _this: u32,
        iAdapter: u32,
        _DevType: u32,
        DisplayFormat: u32,
        BackBufferFormat: u32,
        bWindowed: u32,
    ) -> u32 {
        note("IDirect3D9::CheckDeviceType");
        const D3DFMT_X1R5G5B5: u32 = 24;
        const D3DFMT_A8R8G8B8: u32 = 21;
        const RENDERTARGET: u32 = 1; // D3DUSAGE_RENDERTARGET
        const SURFACE: u32 = 1; // D3DRTYPE_SURFACE
        if iAdapter != 0 {
            return D3DERR_INVALIDCALL;
        }
        let windowed = bWindowed != 0;
        // Wine: dlls/d3d9/directx.c d3d9_CheckDeviceType: fullscreen, only X8R8G8B8 and R5G6B5
        // displays (with modes: wined3d_check_device_type), and the back buffer the display
        // format, or it with alpha.
        let backbuffer = if windowed {
            // Wine: dlls/wined3d/directx.c wined3d_check_device_type: windowed, any of the
            // display formats (X8R8G8B8, R5G6B5, X1R5G5B5) presents with a conversion from a
            // back buffer of any render target format (CheckDeviceFormatConversion: all are
            // allowed here); UNKNOWN is the display format.
            if !matches!(
                DisplayFormat,
                D3DFMT_X8R8G8B8 | D3DFMT_R5G6B5 | D3DFMT_X1R5G5B5
            ) {
                return D3DERR_NOTAVAILABLE;
            }
            if BackBufferFormat == 0 {
                DisplayFormat
            } else {
                BackBufferFormat
            }
        } else {
            let pairs = match DisplayFormat {
                D3DFMT_X8R8G8B8 => {
                    BackBufferFormat == D3DFMT_X8R8G8B8 || BackBufferFormat == D3DFMT_A8R8G8B8
                }
                D3DFMT_R5G6B5 => BackBufferFormat == D3DFMT_R5G6B5,
                _ => return D3DERR_NOTAVAILABLE,
            };
            if !pairs || mode_count(iAdapter, DisplayFormat) == 0 {
                return D3DERR_NOTAVAILABLE;
            }
            BackBufferFormat
        };
        // The back buffer must be a render target format.
        if check_format(
            iAdapter,
            DisplayFormat,
            RENDERTARGET,
            SURFACE,
            backbuffer,
            backend::webgpu(),
        ) != S_OK
        {
            return D3DERR_NOTAVAILABLE;
        }
        S_OK
    }

    /// HRESULT (UINT Adapter; D3DDEVTYPE DeviceType; D3DFORMAT AdapterFormat; DWORD Usage; D3DRESOURCETYPE RType; D3DFORMAT CheckFormat)
    // provenance: wine-informed dlls/d3d9/directx.c d3d9_CheckDeviceFormat
    // Wine: dlls/d3d9/directx.c d3d9_CheckDeviceFormat
    #[win32_derive::dllexport(nolock)]
    pub fn CheckDeviceFormat(
        _ctx: &mut Context,
        _this: u32,
        Adapter: u32,
        _DeviceType: u32,
        AdapterFormat: u32,
        Usage: u32,
        RType: u32,
        CheckFormat: u32,
    ) -> u32 {
        note("IDirect3D9::CheckDeviceFormat");
        let hr = check_format(
            Adapter,
            AdapterFormat,
            Usage,
            RType,
            CheckFormat,
            backend::webgpu(),
        );
        log::debug!(
            "d3d9: CheckDeviceFormat(usage {Usage:#x}, rtype {RType}, {CheckFormat:#x}) -> {hr:#x}"
        );
        hr
    }

    /// HRESULT (UINT Adapter; D3DDEVTYPE DeviceType; D3DFORMAT SurfaceFormat; BOOL Windowed; D3DMULTISAMPLE_TYPE MultiSampleType; DWORD* pQualityLevels)
    #[win32_derive::dllexport(nolock)]
    pub fn CheckDeviceMultiSampleType(
        ctx: &mut Context,
        _this: u32,
        Adapter: u32,
        _DeviceType: u32,
        SurfaceFormat: u32,
        _Windowed: u32,
        MultiSampleType: u32,
        pQualityLevels: u32,
    ) -> u32 {
        note("IDirect3D9::CheckDeviceMultiSampleType");
        // Wine: dlls/d3d9/directx.c d3d9_CheckDeviceMultiSampleType and dlls/wined3d/directx.c
        // wined3d_check_device_multisample_type: an adapter past the last, a type past
        // D3DMULTISAMPLE_16_SAMPLES or D3DFMT_UNKNOWN is D3DERR_INVALIDCALL.
        // provenance: wine-informed dlls/d3d9/directx.c d3d9_CheckDeviceMultiSampleType
        if Adapter != 0 || MultiSampleType > 16 || SurfaceFormat == 0 {
            return D3DERR_INVALIDCALL;
        }
        // No multisampling (D3DMULTISAMPLE_NONE only). Wine answers D3D_OK for the types its GL
        // driver can resolve (issue 0828: the wtrace oracle's llvmpipe has 4x); this device
        // renders without multisampling, so it says so rather than accept a type it would
        // ignore.
        if MultiSampleType != 0 {
            crate::faked::faked!(
                "d3d9",
                "IDirect3D9::CheckDeviceMultiSampleType: no multisample type is available (Wine has those its GL driver resolves)"
            );
        }
        if pQualityLevels != 0 {
            ctx.memory.write::<u32>(pQualityLevels, 1);
        }
        if MultiSampleType == 0 {
            S_OK
        } else {
            D3DERR_NOTAVAILABLE
        }
    }

    /// HRESULT (UINT Adapter; D3DDEVTYPE DeviceType; D3DFORMAT AdapterFormat; D3DFORMAT RenderTargetFormat; D3DFORMAT DepthStencilFormat)
    // Wine: dlls/d3d9/directx.c d3d9_CheckDepthStencilMatch, dlls/wined3d/directx.c
    // wined3d_check_depth_stencil_match
    #[win32_derive::dllexport(nolock)]
    pub fn CheckDepthStencilMatch(
        _ctx: &mut Context,
        _this: u32,
        Adapter: u32,
        _DeviceType: u32,
        AdapterFormat: u32,
        RenderTargetFormat: u32,
        DepthStencilFormat: u32,
    ) -> u32 {
        note("IDirect3D9::CheckDepthStencilMatch");
        if Adapter != 0
            || AdapterFormat == D3DFMT_UNKNOWN
            || RenderTargetFormat == D3DFMT_UNKNOWN
            || DepthStencilFormat == D3DFMT_UNKNOWN
        {
            return D3DERR_INVALIDCALL;
        }
        // D3DFMT_D32 (71) is not offered as a matched hardware depth-stencil format (Wine:
        // d3d9/tests/device.c:12685,12690, d3d8/tests/device.c:9008,9013).
        if DepthStencilFormat == format::fmt::D32 {
            return D3DERR_NOTAVAILABLE;
        }
        let webgpu = backend::webgpu();
        let rt_ok = check_format(
            Adapter,
            AdapterFormat,
            usage_bits::RENDERTARGET,
            D3DRTYPE_SURFACE,
            RenderTargetFormat,
            webgpu,
        ) == S_OK
            || matches!(RenderTargetFormat, format::fmt::R8G8B8 | format::fmt::A8);
        if !rt_ok
            || check_format(
                Adapter,
                AdapterFormat,
                usage_bits::DEPTHSTENCIL,
                D3DRTYPE_SURFACE,
                DepthStencilFormat,
                webgpu,
            ) != S_OK
        {
            return D3DERR_NOTAVAILABLE;
        }
        S_OK
    }

    /// HRESULT (UINT Adapter; D3DDEVTYPE DeviceType; D3DFORMAT SourceFormat; D3DFORMAT TargetFormat)
    // Wine: dlls/d3d9/directx.c d3d9_CheckDeviceFormatConversion,
    // dlls/wined3d/directx.c wined3d_check_device_format_conversion
    #[win32_derive::dllexport(nolock)]
    pub fn CheckDeviceFormatConversion(
        _ctx: &mut Context,
        _this: u32,
        Adapter: u32,
        _DeviceType: u32,
        SourceFormat: u32,
        TargetFormat: u32,
    ) -> u32 {
        note("IDirect3D9::CheckDeviceFormatConversion");
        check_format_conversion(Adapter, SourceFormat, TargetFormat)
    }

    /// HRESULT (UINT Adapter; D3DDEVTYPE DeviceType; D3DCAPS9* pCaps)
    // Wine: dlls/d3d9/directx.c d3d9_GetDeviceCaps
    #[win32_derive::dllexport(nolock)]
    pub fn GetDeviceCaps(
        ctx: &mut Context,
        _this: u32,
        _Adapter: u32,
        _DeviceType: u32,
        pCaps: u32,
    ) -> u32 {
        note("IDirect3D9::GetDeviceCaps");
        device_caps(ctx, pCaps);
        S_OK
    }

    /// HMONITOR (UINT Adapter)
    // Wine: dlls/d3d9/directx.c d3d9_GetAdapterMonitor
    #[win32_derive::dllexport(nolock)]
    pub fn GetAdapterMonitor(_ctx: &mut Context, _this: u32, _Adapter: u32) -> u32 {
        note("IDirect3D9::GetAdapterMonitor");
        1
    }

    /// HRESULT (UINT Adapter; D3DDEVTYPE DeviceType; HWND hFocusWindow; DWORD BehaviorFlags; D3DPRESENT_PARAMETERS* pPresentationParameters; struct IDirect3DDevice9** ppReturnedDeviceInterface)
    // Wine: dlls/d3d9/directx.c d3d9_CreateDevice
    #[win32_derive::dllexport(nolock)]
    pub fn CreateDevice(
        ctx: &mut Context,
        _this: u32,
        Adapter: u32,
        DeviceType: u32,
        hFocusWindow: u32,
        BehaviorFlags: u32,
        pPresentationParameters: u32,
        ppReturnedDeviceInterface: u32,
    ) -> u32 {
        note("IDirect3D9::CreateDevice");
        // A d3d9 device: its objects get d3d9's interfaces (a d3d8 device made before is gone).
        lock().d3d8 = false;
        let hr = create_device(
            ctx,
            Adapter,
            DeviceType,
            hFocusWindow,
            BehaviorFlags,
            pPresentationParameters,
            ppReturnedDeviceInterface,
        );
        if hr == S_OK {
            // The device holds its IDirect3D9 until it goes (Wine: d3d9/device.c device_init
            // IDirect3D9Ex_AddRef(&parent->IDirect3D9Ex_iface); tests/device.c test_refcount).
            let device = ctx.memory.read::<u32>(ppReturnedDeviceInterface);
            if let Some(o) = lock().objects.get_mut(&device) {
                o.owner = _this;
            }
            addref(_this);
        }
        hr
    }

    /// CreateDevice's work, shared with d3d8's (d3d8::create_device), which sets `State::d3d8`
    /// first and passes d3d9's present parameters.
    pub(crate) fn create_device(
        ctx: &mut Context,
        Adapter: u32,
        DeviceType: u32,
        hFocusWindow: u32,
        BehaviorFlags: u32,
        pPresentationParameters: u32,
        ppReturnedDeviceInterface: u32,
    ) -> u32 {
        // D3DPRESENT_PARAMETERS: BackBufferWidth, BackBufferHeight, BackBufferFormat,
        // BackBufferCount, MultiSampleType, MultiSampleQuality, SwapEffect, hDeviceWindow, Windowed,
        // EnableAutoDepthStencil, AutoDepthStencilFormat, Flags, FullScreen_RefreshRateInHz,
        // PresentationInterval. A zero size takes the window's (default_size), a zero format
        // X8R8G8B8.
        let mut pp: [u32; 14] = ctx.memory.read(pPresentationParameters);
        default_size_for(&mut pp, hFocusWindow);
        if pp[2] == D3DFMT_UNKNOWN {
            pp[2] = D3DFMT_X8R8G8B8;
        }
        if !swapchain_fits(&pp) {
            return D3DERR_INVALIDCALL;
        }
        pp[3] = pp[3].max(1);
        ctx.memory.write(pPresentationParameters, pp);
        log::info!(
            "d3d9: CreateDevice(adapter {Adapter}, type {DeviceType}, hwnd {hFocusWindow:#x}, flags {BehaviorFlags:#x}): {}x{} format {}, windowed {}, depth {} format {}",
            pp[0],
            pp[1],
            pp[2],
            pp[8],
            pp[9],
            pp[10]
        );
        note_fullscreen_mode(pp[8]);
        let device = create(ctx, Kind::Device, Object::default());
        let mut backbuffers = Vec::with_capacity(pp[3] as usize);
        for _ in 0..pp[3] {
            let mut bb = surface(
                pp[0],
                pp[1],
                pp[2],
                D3DUSAGE_RENDERTARGET,
                D3DPOOL_DEFAULT,
                0,
            );
            bb.unlockable = pp[11] & D3DPRESENTFLAG_LOCKABLE_BACKBUFFER == 0;
            backbuffers.push(create_implicit(ctx, Kind::Surface, bb));
        }
        let backbuffer = backbuffers.first().copied().unwrap_or(0);
        let depth = if pp[9] != 0 {
            let mut ds = surface(
                pp[0],
                pp[1],
                pp[10],
                D3DUSAGE_DEPTHSTENCIL,
                D3DPOOL_DEFAULT,
                0,
            );
            ds.unlockable = !depth_format_lockable(pp[10]);
            create_implicit(ctx, Kind::Surface, ds)
        } else {
            0
        };
        let swapchain = create_implicit(
            ctx,
            Kind::SwapChain,
            Object {
                children: backbuffers.clone(),
                ..Default::default()
            },
        );
        let mut state = lock();
        // A live previous d3d9/d3d8 device's bindings stay in place (d3d6 and d3dim fill these
        // slots without bind_ref, their objects' references are their own).
        let previous = state.device;
        if state
            .objects
            .get(&previous)
            .is_some_and(|o| o.kind == Some(Kind::Device))
        {
            crate::faked::faked!(
                "d3d9",
                "IDirect3D9::CreateDevice: multiple live devices share one global device state (render targets, depth stencil, viewport, scissor, back buffer)"
            );
            if holds_resources(&state) {
                crate::faked::faked!(
                    "d3d9",
                    "IDirect3D9::CreateDevice: resources bound to a previous live device stay alive (no device reference held by resources; issue 1968)"
                );
            }
        }
        // Wine: a new device starts with software vertex processing FALSE (its wined3d_device is
        // calloc'd: dlls/wined3d/adapter_gl.c adapter_gl_create_device; softwareVertexProcessing).
        state.software_vp = false;
        state.device = device;
        state.device_gen = state.device_gen.wrapping_add(1);
        let dev_gen = state.device_gen;
        state.legacy_lighting = false; // a d3d8/d3d9 device (d3d6 and d3dim set their own)
        state.present_params = pp;
        state.creation = [Adapter, DeviceType, hFocusWindow, BehaviorFlags];
        state.backbuffer = backbuffer;
        state.depth_stencil = depth;
        state.auto_depth = depth;
        state.render_targets = [backbuffer, 0, 0, 0];
        state.swapchain = swapchain;
        // Its own back buffer, depth stencil and swap chain count on it once the program holds
        // them (`addref`; Wine: d3d8/d3d9 surface.c, swapchain.c). Made before `device` was set,
        // `create` gave them the previous device, whose reference `create_implicit` gave back.
        for o in backbuffers.into_iter().chain([depth, swapchain]) {
            if let Some(o) = state.objects.get_mut(&o) {
                o.owner = device;
                o.owner_gen = dev_gen;
            }
        }
        state.cursor_visible = false;
        state.cursor_set = false;
        reset_states(&mut state, pp[9] != 0, pp[0], pp[1]);
        drop(state);
        backend::init(ctx.thread_id, pp[0], pp[1]);
        // Its frames are its window's client area: GDI's pixels aren't shown over them. The
        // device window is hDeviceWindow, else the focus window (Wine: dlls/wined3d/swapchain.c
        // wined3d_swapchain_init, desc->device_window ? : create_parms.focus_window).
        let window = if pp[7] != 0 { pp[7] } else { hFocusWindow };
        crate::user32::set_device_window(device, Some(window));
        // A fullscreen device: the canvas is the screen (user32 canvas_origin, issue 1697).
        crate::user32::set_device_fullscreen(device, pp[8] == 0);
        // The page can now tell this program of a lost device (DEVICE_STATE). Wine:
        // dlls/d3d9/directx.c d3d9_CreateDevice: the device is calloc'd, so it starts in
        // D3D9_DEVICE_STATE_OK (0, d3d9_private.h), as DEVICE_STATE does.
        host::host().word("d3d9Device", &DEVICE_STATE);
        ctx.memory.write::<u32>(ppReturnedDeviceInterface, device);
        S_OK
    }
}

/// IDirect3DDevice9: 119 methods.
pub mod IDirect3DDevice9 {
    use super::*;

    com_methods!(
        "IDirect3DDevice9",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "TestCooperativeLevel",
            "GetAvailableTextureMem",
            "EvictManagedResources",
            "GetDirect3D",
            "GetDeviceCaps",
            "GetDisplayMode",
            "GetCreationParameters",
            "SetCursorProperties",
            "SetCursorPosition",
            "ShowCursor",
            "CreateAdditionalSwapChain",
            "GetSwapChain",
            "GetNumberOfSwapChains",
            "Reset",
            "Present",
            "GetBackBuffer",
            "GetRasterStatus",
            "SetDialogBoxMode",
            "SetGammaRamp",
            "GetGammaRamp",
            "CreateTexture",
            "CreateVolumeTexture",
            "CreateCubeTexture",
            "CreateVertexBuffer",
            "CreateIndexBuffer",
            "CreateRenderTarget",
            "CreateDepthStencilSurface",
            "UpdateSurface",
            "UpdateTexture",
            "GetRenderTargetData",
            "GetFrontBufferData",
            "StretchRect",
            "ColorFill",
            "CreateOffscreenPlainSurface",
            "SetRenderTarget",
            "GetRenderTarget",
            "SetDepthStencilSurface",
            "GetDepthStencilSurface",
            "BeginScene",
            "EndScene",
            "Clear",
            "SetTransform",
            "GetTransform",
            "MultiplyTransform",
            "SetViewport",
            "GetViewport",
            "SetMaterial",
            "GetMaterial",
            "SetLight",
            "GetLight",
            "LightEnable",
            "GetLightEnable",
            "SetClipPlane",
            "GetClipPlane",
            "SetRenderState",
            "GetRenderState",
            "CreateStateBlock",
            "BeginStateBlock",
            "EndStateBlock",
            "SetClipStatus",
            "GetClipStatus",
            "GetTexture",
            "SetTexture",
            "GetTextureStageState",
            "SetTextureStageState",
            "GetSamplerState",
            "SetSamplerState",
            "ValidateDevice",
            "SetPaletteEntries",
            "GetPaletteEntries",
            "SetCurrentTexturePalette",
            "GetCurrentTexturePalette",
            "SetScissorRect",
            "GetScissorRect",
            "SetSoftwareVertexProcessing",
            "GetSoftwareVertexProcessing",
            "SetNPatchMode",
            "GetNPatchMode",
            "DrawPrimitive",
            "DrawIndexedPrimitive",
            "DrawPrimitiveUP",
            "DrawIndexedPrimitiveUP",
            "ProcessVertices",
            "CreateVertexDeclaration",
            "SetVertexDeclaration",
            "GetVertexDeclaration",
            "SetFVF",
            "GetFVF",
            "CreateVertexShader",
            "SetVertexShader",
            "GetVertexShader",
            "SetVertexShaderConstantF",
            "GetVertexShaderConstantF",
            "SetVertexShaderConstantI",
            "GetVertexShaderConstantI",
            "SetVertexShaderConstantB",
            "GetVertexShaderConstantB",
            "SetStreamSource",
            "GetStreamSource",
            "SetStreamSourceFreq",
            "GetStreamSourceFreq",
            "SetIndices",
            "GetIndices",
            "CreatePixelShader",
            "SetPixelShader",
            "GetPixelShader",
            "SetPixelShaderConstantF",
            "GetPixelShaderConstantF",
            "SetPixelShaderConstantI",
            "GetPixelShaderConstantI",
            "SetPixelShaderConstantB",
            "GetPixelShaderConstantB",
            "DrawRectPatch",
            "DrawTriPatch",
            "DeletePatch",
            "CreateQuery",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d9/device.c d3d9_device_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DDevice9::QueryInterface");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::QueryInterface riid={:#x} ppvObject={:#x}",
                riid,
                ppvObject
            );
        }
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/device.c d3d9_device_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice9::AddRef");
        if super::tracing() {
            log::info!("trace IDirect3DDevice9::AddRef ");
        }
        addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/device.c d3d9_device_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice9::Release");
        if super::tracing() {
            log::info!("trace IDirect3DDevice9::Release ");
        }
        release(ctx, this)
    }

    /// HRESULT ()
    #[win32_derive::dllexport(nolock)]
    pub fn TestCooperativeLevel(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DDevice9::TestCooperativeLevel");
        if super::tracing() {
            log::info!("trace IDirect3DDevice9::TestCooperativeLevel ");
        }
        // Wine: device.c d3d9_device_TestCooperativeLevel (not a D3D9Ex device: always the state).
        match device_state() {
            DEVICE_LOST => D3DERR_DEVICELOST,
            DEVICE_NOT_RESET => {
                note_poll();
                D3DERR_DEVICENOTRESET
            }
            _ => S_OK,
        }
    }

    /// UINT ()
    #[win32_derive::dllexport(nolock)]
    pub fn GetAvailableTextureMem(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DDevice9::GetAvailableTextureMem");
        if super::tracing() {
            log::info!("trace IDirect3DDevice9::GetAvailableTextureMem ");
        }
        // Wine: dlls/d3d9/device.c d3d9_device_GetAvailableTextureMem
        available_texture_mem(&lock())
    }

    /// HRESULT ()
    // Wine: dlls/d3d9/device.c d3d9_device_EvictManagedResources
    #[win32_derive::dllexport(nolock)]
    pub fn EvictManagedResources(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DDevice9::EvictManagedResources");
        if super::tracing() {
            log::info!("trace IDirect3DDevice9::EvictManagedResources ");
        }
        let mut st = lock();
        for o in st.objects.values_mut() {
            if o.pool == D3DPOOL_MANAGED && matches!(o.kind, Some(Kind::Surface | Kind::Volume)) {
                mark_dirty(o);
            }
        }
        S_OK
    }

    /// HRESULT (IDirect3D9** ppD3D9)
    // Wine: dlls/d3d9/device.c d3d9_device_GetDirect3D
    #[win32_derive::dllexport(nolock)]
    pub fn GetDirect3D(ctx: &mut Context, _this: u32, ppD3D9: u32) -> u32 {
        note("IDirect3DDevice9::GetDirect3D");
        if super::tracing() {
            log::info!("trace IDirect3DDevice9::GetDirect3D ppD3D9={:#x}", ppD3D9);
        }
        let mut st = lock();
        let d3d = st.d3d;
        out_ref_locked(ctx, &mut st, ppD3D9, d3d)
    }

    /// HRESULT (D3DCAPS9* pCaps)
    // Wine: dlls/d3d9/device.c d3d9_device_GetDeviceCaps
    #[win32_derive::dllexport(nolock)]
    pub fn GetDeviceCaps(ctx: &mut Context, _this: u32, pCaps: u32) -> u32 {
        note("IDirect3DDevice9::GetDeviceCaps");
        if super::tracing() {
            log::info!("trace IDirect3DDevice9::GetDeviceCaps pCaps={:#x}", pCaps);
        }
        device_caps(ctx, pCaps);
        S_OK
    }

    /// HRESULT (UINT iSwapChain; D3DDISPLAYMODE* pMode)
    // Wine: dlls/d3d9/device.c d3d9_device_GetDisplayMode
    #[win32_derive::dllexport(nolock)]
    pub fn GetDisplayMode(ctx: &mut Context, _this: u32, _iSwapChain: u32, pMode: u32) -> u32 {
        note("IDirect3DDevice9::GetDisplayMode");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::GetDisplayMode iSwapChain={:#x} pMode={:#x}",
                _iSwapChain,
                pMode
            );
        }
        let pp = lock().present_params;
        let (w, h) = if pp[8] != 0 { DESKTOP } else { (pp[0], pp[1]) };
        ctx.memory
            .write::<[u32; 4]>(pMode, [w, h, 60, D3DFMT_X8R8G8B8]);
        S_OK
    }

    /// HRESULT (D3DDEVICE_CREATION_PARAMETERS *pParameters)
    // Wine: dlls/d3d9/device.c d3d9_device_GetCreationParameters
    #[win32_derive::dllexport(nolock)]
    pub fn GetCreationParameters(ctx: &mut Context, _this: u32, pParameters: u32) -> u32 {
        note("IDirect3DDevice9::GetCreationParameters");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::GetCreationParameters pParameters={:#x}",
                pParameters
            );
        }
        let c = lock().creation;
        ctx.memory.write(pParameters, c);
        S_OK
    }

    /// HRESULT (UINT XHotSpot; UINT YHotSpot; IDirect3DSurface9* pCursorBitmap)
    // Wine: dlls/d3d9/device.c d3d9_device_SetCursorProperties (wined3d/device.c
    // wined3d_device_set_cursor_properties)
    #[win32_derive::dllexport(nolock)]
    pub fn SetCursorProperties(
        _ctx: &mut Context,
        _this: u32,
        _XHotSpot: u32,
        _YHotSpot: u32,
        _pCursorBitmap: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetCursorProperties");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::SetCursorProperties XHotSpot={:#x} YHotSpot={:#x} pCursorBitmap={:#x}",
                _XHotSpot,
                _YHotSpot,
                _pCursorBitmap
            );
        }
        // Wine: d3d9_device_SetCursorProperties / wined3d_device_set_cursor_properties:
        // NULL bitmap, non-power-of-two dimensions, dimensions exceeding the display mode, or
        // non-A8R8G8B8 format is D3DERR_INVALIDCALL; a valid cursor lets ShowCursor change the
        // cursor's state. The image isn't drawn: the host's cursor stays.
        if _pCursorBitmap == 0 {
            return D3DERR_INVALIDCALL;
        }
        let mut st = lock();
        // Compare against GetAdapterDisplayMode's mode (DESKTOP, since fullscreen doesn't
        // resize the adapter mode; Wine: dlls/d3d9/tests/device.c test_cursor).
        let (mode_w, mode_h) = DESKTOP;
        let valid = st.objects.get(&_pCursorBitmap).is_some_and(|o| {
            o.format == D3DFMT_A8R8G8B8
                && o.width.is_power_of_two()
                && o.height.is_power_of_two()
                && o.width <= mode_w
                && o.height <= mode_h
        });
        if !valid {
            return D3DERR_INVALIDCALL;
        }
        st.cursor_set = true;
        drop(st);
        crate::faked::faked!(
            "d3d9",
            "SetCursorProperties: the cursor bitmap isn't drawn; the host's cursor stays"
        );
        S_OK
    }

    /// void (int X; int Y; DWORD Flags)
    #[win32_derive::dllexport(nolock)]
    pub fn SetCursorPosition(_ctx: &mut Context, _this: u32, _X: u32, _Y: u32, _Flags: u32) -> u32 {
        note("IDirect3DDevice9::SetCursorPosition");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::SetCursorPosition X={:#x} Y={:#x} Flags={:#x}",
                _X,
                _Y,
                _Flags
            );
        }
        crate::faked::faked!(
            "d3d9",
            "SetCursorPosition: the device cursor isn't drawn, so nothing moves; the host's cursor stays where the player has it"
        );
        0
    }

    // provenance: wine-informed dlls/wined3d/device.c wined3d_device_show_cursor
    /// BOOL (BOOL bShow)
    // Wine: dlls/d3d9/device.c d3d9_device_ShowCursor (wined3d/device.c wined3d_device_show_cursor)
    #[win32_derive::dllexport(nolock)]
    pub fn ShowCursor(_ctx: &mut Context, _this: u32, bShow: u32) -> u32 {
        note("IDirect3DDevice9::ShowCursor");
        if super::tracing() {
            log::info!("trace IDirect3DDevice9::ShowCursor bShow={bShow:#x}");
        }
        // The previous state, hidden on a new device; it changes only once SetCursorProperties
        // has set a cursor (device.c test_cursor: TRUE twice before it returns FALSE, after it
        // FALSE then TRUE). The cursor drawn is still the host's.
        let mut st = lock();
        let was = st.cursor_visible;
        if st.cursor_set {
            st.cursor_visible = bShow != 0;
            crate::faked::faked!(
                "d3d9",
                "ShowCursor: the device cursor is neither drawn nor hidden; the host's cursor stays"
            );
        }
        u32::from(was)
    }

    /// HRESULT (D3DPRESENT_PARAMETERS* pPresentationParameters; IDirect3DSwapChain9** pSwapChain)
    #[win32_derive::dllexport(nolock)]
    pub fn CreateAdditionalSwapChain(
        ctx: &mut Context,
        _this: u32,
        pPresentationParameters: u32,
        pSwapChain: u32,
    ) -> u32 {
        note("IDirect3DDevice9::CreateAdditionalSwapChain");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::CreateAdditionalSwapChain pPresentationParameters={:#x} pSwapChain={:#x}",
                pPresentationParameters,
                pSwapChain
            );
        }
        // A windowed game presents through one of these (Hitman: Blood Money does): its own
        // back buffer, sized by the parameters or the device's.
        let mut pp: [u32; 14] = ctx.memory.read(pPresentationParameters);
        let (dev, focus) = {
            let st = lock();
            (st.present_params, st.creation[2])
        };
        // Wine: d3d9/device.c d3d9_device_CreateAdditionalSwapChain: a fullscreen chain, or any
        // while a chain of the device is fullscreen (its own is the only one that can be), is
        // D3DERR_INVALIDCALL.
        if pp[8] == 0 || dev[8] == 0 {
            return D3DERR_INVALIDCALL;
        }
        default_size_for(&mut pp, focus);
        if pp[2] == D3DFMT_UNKNOWN {
            pp[2] = dev[2];
        }
        // Swap chains share the device's depth surface: one is made (so its size checked) only
        // when the device has none (Wine: dlls/wined3d/swapchain.c wined3d_swapchain_init).
        let mut fits = pp;
        if lock().auto_depth != 0 {
            fits[9] = 0;
        }
        if !swapchain_fits(&fits) {
            return D3DERR_INVALIDCALL;
        }
        pp[3] = pp[3].max(1);
        ctx.memory.write(pPresentationParameters, pp);
        log::info!(
            "d3d9: CreateAdditionalSwapChain: {}x{} format {}",
            pp[0],
            pp[1],
            pp[2]
        );
        let mut backbuffers = Vec::with_capacity(pp[3] as usize);
        for _ in 0..pp[3] {
            let mut bb = surface(
                pp[0],
                pp[1],
                pp[2],
                D3DUSAGE_RENDERTARGET,
                D3DPOOL_DEFAULT,
                0,
            );
            bb.unlockable = pp[11] & D3DPRESENTFLAG_LOCKABLE_BACKBUFFER == 0;
            backbuffers.push(create_implicit(ctx, Kind::Surface, bb));
        }
        // Its frames go to the host window's canvas, whatever its hDeviceWindow (Wine presents
        // to that window), and its window doesn't hide GDI as the device's does.
        crate::faked::faked!(
            "d3d9",
            "CreateAdditionalSwapChain: the chain's hDeviceWindow isn't its own (frames go to the host window's canvas; GDI hiding follows the device's window)"
        );
        let blob = pp.iter().flat_map(|v| v.to_le_bytes()).collect();
        let sc = create(
            ctx,
            Kind::SwapChain,
            Object {
                children: backbuffers,
                blob,
                ..Default::default()
            },
        );
        ctx.memory.write::<u32>(pSwapChain, sc);
        S_OK
    }

    /// HRESULT (UINT iSwapChain; IDirect3DSwapChain9** pSwapChain)
    #[win32_derive::dllexport(nolock)]
    pub fn GetSwapChain(ctx: &mut Context, _this: u32, iSwapChain: u32, pSwapChain: u32) -> u32 {
        note("IDirect3DDevice9::GetSwapChain");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::GetSwapChain iSwapChain={:#x} pSwapChain={:#x}",
                iSwapChain,
                pSwapChain
            );
        }
        // Wine: dlls/d3d9/device.c d3d9_device_GetSwapChain clears *swapchain = NULL first.
        if pSwapChain != 0 {
            ctx.memory.write::<u32>(pSwapChain, 0);
        }
        if iSwapChain != 0 {
            return D3DERR_INVALIDCALL;
        }
        let mut st = lock();
        let sc = st.swapchain;
        out_ref_locked(ctx, &mut st, pSwapChain, sc)
    }

    /// UINT ()
    // Wine: dlls/d3d9/device.c d3d9_device_GetNumberOfSwapChains
    #[win32_derive::dllexport(nolock)]
    pub fn GetNumberOfSwapChains(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DDevice9::GetNumberOfSwapChains");
        if super::tracing() {
            log::info!("trace IDirect3DDevice9::GetNumberOfSwapChains ");
        }
        1
    }

    /// HRESULT (D3DPRESENT_PARAMETERS* pPresentationParameters)
    // Self-locked via d3d9::lock() / user32::lock(); reads host_window_size, recreates backend,
    // updates user32::set_device_window.
    #[win32_derive::dllexport(nolock)]
    pub fn Reset(ctx: &mut Context, this: u32, pPresentationParameters: u32) -> u32 {
        note("IDirect3DDevice9::Reset");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::Reset pPresentationParameters={:#x}",
                pPresentationParameters
            );
        }
        // Wine: device.c d3d9_device_reset: still lost, D3DERR_DEVICELOST (a D3D9Ex device would
        // go on).
        let lost = device_state();
        if lost == DEVICE_LOST {
            return D3DERR_DEVICELOST;
        }
        let mut pp: [u32; 14] = ctx.memory.read(pPresentationParameters);
        let focus = lock().creation[2];
        default_size_for(&mut pp, focus);
        if pp[2] == D3DFMT_UNKNOWN {
            pp[2] = D3DFMT_X8R8G8B8;
        }
        if !swapchain_fits(&pp) {
            // Wine: dlls/d3d9/device.c d3d9_device_reset leaves a failed Reset's device not
            // reset (TestCooperativeLevel D3DERR_DEVICENOTRESET, dlls/d3d9/tests/device.c
            // test_reset); here it stays as it was.
            crate::faked::faked!(
                kind: "differs",
                "d3d9",
                "Reset: a refused Reset leaves the device as it was, not D3DERR_DEVICENOTRESET"
            );
            return D3DERR_INVALIDCALL;
        }
        pp[3] = pp[3].max(1);
        // After a lost device the backend is made again. Wine fails the Reset
        // (D3DERR_INVALIDCALL, device.c reset_enum_callback) while a D3DPOOL_DEFAULT resource
        // other than a buffer with a system-memory copy is still alive; here none blocks it (as
        // no Reset here did before): what's left is made again empty, which is more than Wine
        // does, never less. A divergence all the same: logged (faked.rs, "differs").
        note_reset_blockers(&lock());
        if lost == DEVICE_NOT_RESET && !rebuild_backend(ctx, pp[0], pp[1]) {
            return D3DERR_DEVICELOST;
        }
        log::info!(
            "d3d9: Reset: {}x{} format {}, windowed {}",
            pp[0],
            pp[1],
            pp[2],
            pp[8]
        );
        note_fullscreen_mode(pp[8]);
        ctx.memory.write(pPresentationParameters, pp);
        // Wine: dlls/wined3d/device.c wined3d_device_reset lets go of the automatic depth
        // buffer and makes one when EnableAutoDepthStencil is set, of AutoDepthStencilFormat at
        // the new size: here a device without one gets one, one it has takes the new size
        // below, and one a Reset without EnableAutoDepthStencil drops is let go.
        let need_depth = pp[9] != 0 && lock().auto_depth == 0;
        if need_depth {
            let mut ds = surface(
                pp[0],
                pp[1],
                pp[10],
                D3DUSAGE_DEPTHSTENCIL,
                D3DPOOL_DEFAULT,
                0,
            );
            ds.unlockable = !depth_format_lockable(pp[10]);
            let depth = create_implicit(ctx, Kind::Surface, ds);
            lock().auto_depth = depth;
        }
        let need_bbs = {
            let st = lock();
            st.objects
                .get(&st.swapchain)
                .map_or(0, |o| (pp[3] as usize).saturating_sub(o.children.len()))
        };
        let mut added_bbs = Vec::with_capacity(need_bbs);
        for _ in 0..need_bbs {
            let mut bb = surface(
                pp[0],
                pp[1],
                pp[2],
                D3DUSAGE_RENDERTARGET,
                D3DPOOL_DEFAULT,
                0,
            );
            bb.unlockable = pp[11] & D3DPRESENTFLAG_LOCKABLE_BACKBUFFER == 0;
            added_bbs.push(create_implicit(ctx, Kind::Surface, bb));
        }
        // The device window: the new hDeviceWindow, else the focus window (Wine:
        // dlls/wined3d/device.c wined3d_device_reset, device_window ? : focus_window).
        let focus = lock().creation[2];
        let window = if pp[7] != 0 { pp[7] } else { focus };
        if window != 0 {
            crate::user32::set_device_window(this, Some(window));
        }
        crate::user32::set_device_fullscreen(this, pp[8] == 0);
        let mut state = lock();
        let dev = state.device;
        let dev_gen = state.device_gen;
        for &bb in &added_bbs {
            if let Some(o) = state.objects.get_mut(&bb) {
                o.owner = dev;
                o.owner_gen = dev_gen;
            }
        }
        let mut dropped_bbs = Vec::new();
        let swapchain = state.swapchain;
        if let Some(sc) = state.objects.get_mut(&swapchain) {
            sc.children.extend_from_slice(&added_bbs);
            while sc.children.len() > pp[3] as usize {
                if let Some(extra) = sc.children.pop() {
                    dropped_bbs.push(extra);
                }
            }
        }
        for &extra in &dropped_bbs {
            if let Some(o) = state.objects.get_mut(&extra) {
                o.implicit = false;
                o.detached = true;
            }
        }
        state.present_params = pp;
        // Wine: device.c d3d9_device_reset: a block being recorded is dropped (state blocks the
        // program holds are kept, with what they hold; a lost device leaves them as they are:
        // they hold objects and values, nothing of the backend's).
        let recording = state.recording.take();
        // Reset unbinds everything, then binds the back buffer and the automatic depth buffer.
        let unbound = bindings(&state);
        reset_states(&mut state, pp[9] != 0, pp[0], pp[1]);
        state.render_targets = [state.backbuffer, 0, 0, 0];
        state.depth_stencil = if pp[9] != 0 { state.auto_depth } else { 0 };
        // Without EnableAutoDepthStencil the device lets go of its automatic depth buffer
        // (Wine: wined3d_device_reset decrefs auto_depth_stencil_view): one the program still
        // holds stays, as a back buffer outliving its chain (detach_held), else it goes once
        // unbound. Its AutoDepthStencilFormat at the new size was never checked (swapchain_fits).
        let dropped_depth = if pp[9] == 0 {
            std::mem::take(&mut state.auto_depth)
        } else {
            0
        };
        if let Some(o) = state.objects.get_mut(&dropped_depth) {
            o.implicit = false;
            o.detached = true;
        }
        let bound = bindings(&state);
        // All back buffers and the automatic depth buffer take the new size: their GL storage
        // is made again at next use, their guest memory at next lock.
        let mut old = Vec::new();
        let bbs: Vec<u32> = state
            .objects
            .get(&swapchain)
            .map(|o| o.children.clone())
            .unwrap_or_else(|| vec![state.backbuffer]);
        let bb_unlockable = pp[11] & D3DPRESENTFLAG_LOCKABLE_BACKBUFFER == 0;
        for (surface, format, unlockable) in bbs
            .into_iter()
            .map(|bb| (bb, pp[2], bb_unlockable))
            .chain(std::iter::once((
                state.auto_depth,
                pp[10],
                !depth_format_lockable(pp[10]),
            )))
        {
            if let Some(o) = state.objects.get_mut(&surface) {
                o.width = pp[0];
                o.height = pp[1];
                o.format = format;
                o.size = image_size(format, pp[0], pp[1]).1;
                o.unlockable = unlockable;
                o.locks = 0;
                if o.data != 0 {
                    old.push(o.data);
                    o.data = 0;
                }
            }
            backend::forget(surface);
        }
        let mut deferred = Deferred::default();
        for data in old.into_iter().filter(|&d| d != 0) {
            heap_free(ctx, data);
        }
        for o in bound {
            bind_ref_locked(&mut state, o);
        }
        for o in unbound {
            bind_unref_locked(ctx, &mut state, o, &mut deferred);
        }
        for o in recording.map(|b| b.held()).unwrap_or_default() {
            bind_unref_locked(ctx, &mut state, o, &mut deferred);
        }
        for dropped in dropped_bbs
            .into_iter()
            .chain(std::iter::once(dropped_depth))
        {
            let unheld = state
                .objects
                .get(&dropped)
                .is_some_and(|o| o.refs == 0 && o.binds == 0);
            if unheld {
                free_locked(ctx, &mut state, dropped, &mut deferred);
            }
        }
        drop(state);
        drain_com_releases(ctx, deferred);
        S_OK
    }

    /// HRESULT (const RECT *src_rect; const RECT *dst_rect; HWND dst_window_override; const RGNDATA *dirty_region)
    #[win32_derive::dllexport(nolock)]
    pub fn Present(
        ctx: &mut Context,
        _this: u32,
        _src_rect: u32,
        _dst_rect: u32,
        _dst_window_override: u32,
        _dirty_region: u32,
    ) -> u32 {
        note("IDirect3DDevice9::Present");
        crate::memstat::tick(ctx);
        // Wine: dlls/wined3d/swapchain.c wined3d_swapchain_present presents to the override
        // window; here frames always go to the host's canvas.
        if _dst_window_override != 0 {
            crate::faked::faked!(
                "d3d9",
                "Present: hDestWindowOverride ignored (frames go to the host window's canvas)"
            );
        }
        // Wine: dlls/d3d9/device.c d3d9_device_Present: D3DERR_DEVICELOST unless the device state is OK.
        if let Some(hr) = present_lost(ctx) {
            return hr;
        }
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::Present src_rect={:#x} dst_rect={:#x} dst_window_override={:#x} dirty_region={:#x}",
                _src_rect,
                _dst_rect,
                _dst_window_override,
                _dirty_region
            );
        }
        super::wait_page();
        let mut st = lock();
        // A game that presents through an additional swap chain shows that chain's back
        // buffer; the device's own is shown when no chain presented since the last frame.
        let chained = st.chain_presents != 0;
        st.chain_presents = 0;
        if !chained {
            let bb = st.backbuffer;
            let chain = st.swapchain;
            let frame = backend::present(ctx, &mut st, bb);
            rotate_swapchain(ctx, &mut st, chain);
            let (device, interval, hz) = (st.device, st.present_params[13], st.present_params[12]);
            drop(st);
            pacing::before_show(ctx, device, interval, hz);
            backend::show(ctx, frame);
            pacing::after_show();
            frame_done(ctx);
        }
        S_OK
    }

    /// HRESULT (UINT iSwapChain; UINT iBackBuffer; D3DBACKBUFFER_TYPE Type; IDirect3DSurface9** ppBackBuffer)
    #[win32_derive::dllexport(nolock)]
    pub fn GetBackBuffer(
        ctx: &mut Context,
        _this: u32,
        iSwapChain: u32,
        iBackBuffer: u32,
        _Type: u32,
        ppBackBuffer: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetBackBuffer");
        // Wine: d3d9/device.c d3d9_device_GetBackBuffer: *backbuffer = NULL first (a NULL
        // pointer crashes there); only the implicit chain (0); the type is ignored; then
        // the chain's GetBackBuffer (an index past its back buffers is D3DERR_INVALIDCALL).
        ctx.memory.write::<u32>(ppBackBuffer, 0);
        if iSwapChain != 0 {
            return D3DERR_INVALIDCALL;
        }
        let mut st = lock();
        let sc = st.swapchain;
        let Some(bb) = chain_back_buffer_locked(&st, sc, iBackBuffer) else {
            return D3DERR_INVALIDCALL;
        };
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::GetBackBuffer iSwapChain={:#x} iBackBuffer={:#x} Type={:#x} ppBackBuffer={:#x}",
                iSwapChain,
                iBackBuffer,
                _Type,
                ppBackBuffer
            );
        }
        out_ref_locked(ctx, &mut st, ppBackBuffer, bb)
    }

    /// HRESULT (UINT iSwapChain; D3DRASTER_STATUS* pRasterStatus)
    // Wine: dlls/d3d9/device.c d3d9_device_GetRasterStatus
    #[win32_derive::dllexport(nolock)]
    pub fn GetRasterStatus(
        ctx: &mut Context,
        _this: u32,
        _iSwapChain: u32,
        pRasterStatus: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetRasterStatus");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::GetRasterStatus iSwapChain={:#x} pRasterStatus={:#x}",
                _iSwapChain,
                pRasterStatus
            );
        }
        ctx.memory.write::<[u32; 2]>(pRasterStatus, [1, 0]);
        S_OK
    }

    /// HRESULT (BOOL bEnableDialogs)
    // Wine: dlls/d3d9/device.c d3d9_device_SetDialogBoxMode
    #[win32_derive::dllexport(nolock)]
    pub fn SetDialogBoxMode(_ctx: &mut Context, _this: u32, _bEnableDialogs: u32) -> u32 {
        note("IDirect3DDevice9::SetDialogBoxMode");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::SetDialogBoxMode bEnableDialogs={:#x}",
                _bEnableDialogs
            );
        }
        S_OK
    }

    /// void (UINT iSwapChain; DWORD Flags; const D3DGAMMARAMP *pRamp)
    ///
    /// The ramp takes effect at once ("without waiting for vsync") while the device is
    /// full-screen, and is kept until it is otherwise (user32/gamma.rs). No return value: nothing tells
    /// the program of a ramp that can't be used.
    /// https://learn.microsoft.com/en-us/windows/win32/api/d3d9/nf-d3d9-idirect3ddevice9-setgammaramp
    // Wine: include/d3d9.h IDirect3DDevice9_SetGammaRamp (the public header)
    // provenance: clean (Microsoft: IDirect3DDevice9::SetGammaRamp)
    #[win32_derive::dllexport(nolock)]
    pub fn SetGammaRamp(
        ctx: &mut Context,
        this: u32,
        iSwapChain: u32,
        Flags: u32,
        pRamp: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetGammaRamp");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::SetGammaRamp iSwapChain={iSwapChain:#x} Flags={Flags:#x} pRamp={pRamp:#x}"
            );
        }
        if iSwapChain != 0 {
            crate::faked::faked!(
                "d3d9",
                "SetGammaRamp of a swap chain other than the device's own is ignored: there is one screen"
            );
            return 0;
        }
        match crate::user32::gamma::read(&ctx.memory, pRamp) {
            Some(ramp) => {
                crate::user32::gamma::set(crate::user32::gamma::Owner::Direct3d(this), ramp)
            }
            None => crate::guest::bad_pointer("IDirect3DDevice9::SetGammaRamp", pRamp),
        }
        0
    }

    /// void (UINT iSwapChain; D3DGAMMARAMP* pRamp)
    ///
    /// The device's own ramp: what it last set, else the identity.
    /// https://learn.microsoft.com/en-us/windows/win32/api/d3d9/nf-d3d9-idirect3ddevice9-getgammaramp
    // Wine: include/d3d9.h IDirect3DDevice9_GetGammaRamp (the public header)
    // provenance: clean (Microsoft: IDirect3DDevice9::GetGammaRamp)
    #[win32_derive::dllexport(nolock)]
    pub fn GetGammaRamp(ctx: &mut Context, this: u32, iSwapChain: u32, pRamp: u32) -> u32 {
        note("IDirect3DDevice9::GetGammaRamp");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::GetGammaRamp iSwapChain={iSwapChain:#x} pRamp={pRamp:#x}"
            );
        }
        let ramp = crate::user32::gamma::get(crate::user32::gamma::Owner::Direct3d(this));
        if !crate::user32::gamma::write(&mut ctx.memory, pRamp, &ramp) {
            crate::guest::bad_pointer("IDirect3DDevice9::GetGammaRamp", pRamp);
        }
        0
    }

    /// HRESULT (UINT Width; UINT Height; UINT Levels; DWORD Usage; D3DFORMAT Format; D3DPOOL Pool; IDirect3DTexture9** ppTexture; HANDLE* pSharedHandle)
    // provenance: wine-informed dlls/d3d9/texture.c d3d9_texture_init
    // Wine: dlls/d3d9/texture.c d3d9_texture_init (AUTOGENMIPMAP checks)
    #[win32_derive::dllexport(nolock)]
    pub fn CreateTexture(
        ctx: &mut Context,
        _this: u32,
        Width: u32,
        Height: u32,
        Levels: u32,
        Usage: u32,
        Format: u32,
        Pool: u32,
        ppTexture: u32,
        pSharedHandle: u32,
    ) -> u32 {
        note("IDirect3DDevice9::CreateTexture");
        // Wine: dlls/d3d9/device.c d3d9_device_CreateTexture: *texture = NULL; shared handles
        // return E_NOTIMPL on non-Ex devices.
        if ppTexture != 0 {
            ctx.memory.write::<u32>(ppTexture, 0);
        }
        if pSharedHandle != 0 {
            return E_NOTIMPL;
        }
        if !autogen_check(false, Levels, Usage, Pool)
            || resource_refused(Usage, Pool, 0)
            || !texture_format_valid(D3DRTYPE_TEXTURE, Width, Height, Usage, Format, Pool)
        {
            return D3DERR_INVALIDCALL;
        }
        if !miptree_fits(Format, Width, Height, Levels, Usage, 1) {
            log::warn!("d3d9: CreateTexture: a size beyond memory");
            return D3DERR_INVALIDCALL;
        }
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::CreateTexture Width={:#x} Height={:#x} Levels={:#x} Usage={:#x} Format={:#x} Pool={:#x} ppTexture={:#x} pSharedHandle={:#x}",
                Width,
                Height,
                Levels,
                Usage,
                Format,
                Pool,
                ppTexture,
                pSharedHandle
            );
        }
        let t = create_texture(
            ctx,
            Kind::Texture,
            Width,
            Height,
            1,
            Levels,
            Usage,
            Format,
            Pool,
            1,
        );
        log::debug!(
            "d3d9: CreateTexture({Width}x{Height}, {Levels} levels, usage {Usage:#x}, format {Format:#x}, pool {Pool}) = {t:#x}"
        );
        ctx.memory.write::<u32>(ppTexture, t);
        S_OK
    }

    /// HRESULT (UINT Width; UINT Height; UINT Depth; UINT Levels; DWORD Usage; D3DFORMAT Format; D3DPOOL Pool; IDirect3DVolumeTexture9** ppVolumeTexture; HANDLE* pSharedHandle)
    // provenance: wine-informed dlls/d3d9/texture.c d3d9_texture_init
    // Wine: dlls/d3d9/texture.c d3d9_texture_init (no AUTOGENMIPMAP volumes)
    #[win32_derive::dllexport(nolock)]
    pub fn CreateVolumeTexture(
        ctx: &mut Context,
        _this: u32,
        Width: u32,
        Height: u32,
        Depth: u32,
        Levels: u32,
        Usage: u32,
        Format: u32,
        Pool: u32,
        ppVolumeTexture: u32,
        pSharedHandle: u32,
    ) -> u32 {
        note("IDirect3DDevice9::CreateVolumeTexture");
        // Wine: dlls/d3d9/device.c d3d9_device_CreateVolumeTexture
        if ppVolumeTexture != 0 {
            ctx.memory.write::<u32>(ppVolumeTexture, 0);
        }
        if pSharedHandle != 0 {
            return E_NOTIMPL;
        }
        // Wine: d3d9/texture.c d3d9_texture_3d_init: no render target or depth stencil volumes.
        if !autogen_check(true, Levels, Usage, Pool)
            || Usage & (D3DUSAGE_RENDERTARGET | D3DUSAGE_DEPTHSTENCIL) != 0
            || resource_refused(Usage, Pool, 0)
            || !texture_format_valid(D3DRTYPE_VOLUMETEXTURE, Width, Height, Usage, Format, Pool)
        {
            return D3DERR_INVALIDCALL;
        }
        if !image_fits(Format, Width, Height, Depth) {
            log::warn!("d3d9: CreateVolumeTexture: a size beyond memory");
            return D3DERR_INVALIDCALL;
        }
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::CreateVolumeTexture Width={:#x} Height={:#x} Depth={:#x} Levels={:#x} Usage={:#x} Format={:#x} Pool={:#x} ppVolumeTexture={:#x} pSharedHandle={:#x}",
                Width,
                Height,
                Depth,
                Levels,
                Usage,
                Format,
                Pool,
                ppVolumeTexture,
                pSharedHandle
            );
        }
        let t = create_texture(
            ctx,
            Kind::VolumeTexture,
            Width,
            Height,
            Depth,
            Levels,
            Usage,
            Format,
            Pool,
            1,
        );
        ctx.memory.write::<u32>(ppVolumeTexture, t);
        S_OK
    }

    /// HRESULT (UINT EdgeLength; UINT Levels; DWORD Usage; D3DFORMAT Format; D3DPOOL Pool; IDirect3DCubeTexture9** ppCubeTexture; HANDLE* pSharedHandle)
    // provenance: wine-informed dlls/d3d9/texture.c d3d9_texture_init
    // Wine: dlls/d3d9/texture.c d3d9_texture_init (AUTOGENMIPMAP checks)
    #[win32_derive::dllexport(nolock)]
    pub fn CreateCubeTexture(
        ctx: &mut Context,
        _this: u32,
        EdgeLength: u32,
        Levels: u32,
        Usage: u32,
        Format: u32,
        Pool: u32,
        ppCubeTexture: u32,
        pSharedHandle: u32,
    ) -> u32 {
        note("IDirect3DDevice9::CreateCubeTexture");
        // Wine: dlls/d3d9/device.c d3d9_device_CreateCubeTexture
        if ppCubeTexture != 0 {
            ctx.memory.write::<u32>(ppCubeTexture, 0);
        }
        if pSharedHandle != 0 {
            return E_NOTIMPL;
        }
        if !autogen_check(false, Levels, Usage, Pool)
            || resource_refused(Usage, Pool, 0)
            || !texture_format_valid(
                D3DRTYPE_CUBETEXTURE,
                EdgeLength,
                EdgeLength,
                Usage,
                Format,
                Pool,
            )
        {
            return D3DERR_INVALIDCALL;
        }
        if !miptree_fits(Format, EdgeLength, EdgeLength, Levels, Usage, 6) {
            log::warn!("d3d9: CreateCubeTexture: a size beyond memory");
            return D3DERR_INVALIDCALL;
        }
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::CreateCubeTexture EdgeLength={:#x} Levels={:#x} Usage={:#x} Format={:#x} Pool={:#x} ppCubeTexture={:#x} pSharedHandle={:#x}",
                EdgeLength,
                Levels,
                Usage,
                Format,
                Pool,
                ppCubeTexture,
                pSharedHandle
            );
        }
        let t = create_texture(
            ctx,
            Kind::CubeTexture,
            EdgeLength,
            EdgeLength,
            1,
            Levels,
            Usage,
            Format,
            Pool,
            6,
        );
        ctx.memory.write::<u32>(ppCubeTexture, t);
        S_OK
    }

    /// HRESULT (UINT Length; DWORD Usage; DWORD FVF; D3DPOOL Pool; IDirect3DVertexBuffer9** ppVertexBuffer; HANDLE* pSharedHandle)
    #[win32_derive::dllexport(nolock)]
    pub fn CreateVertexBuffer(
        ctx: &mut Context,
        _this: u32,
        Length: u32,
        Usage: u32,
        FVF: u32,
        Pool: u32,
        ppVertexBuffer: u32,
        pSharedHandle: u32,
    ) -> u32 {
        note("IDirect3DDevice9::CreateVertexBuffer");
        // Wine: dlls/d3d9/device.c d3d9_device_CreateVertexBuffer (leaves *ppVertexBuffer
        // untouched on failure).
        if pSharedHandle != 0 {
            return E_NOTIMPL;
        }
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::CreateVertexBuffer Length={:#x} Usage={:#x} FVF={:#x} Pool={:#x} ppVertexBuffer={:#x} pSharedHandle={:#x}",
                Length,
                Usage,
                FVF,
                Pool,
                ppVertexBuffer,
                pSharedHandle
            );
        }
        // Wine: dlls/d3d9/buffer.c vertexbuffer_init: no scratch buffers, and a buffer is never
        // a render target or depth stencil (tests/device.c test_resource_access).
        if !buffer_args_valid(Usage, Pool) {
            return D3DERR_INVALIDCALL;
        }
        let b = create(
            ctx,
            Kind::VertexBuffer,
            Object {
                size: Length,
                usage: Usage,
                format: FVF,
                pool: Pool,
                ..Default::default()
            },
        );
        ctx.memory.write::<u32>(ppVertexBuffer, b);
        S_OK
    }

    /// HRESULT (UINT Length; DWORD Usage; D3DFORMAT Format; D3DPOOL Pool; IDirect3DIndexBuffer9** ppIndexBuffer; HANDLE* pSharedHandle)
    #[win32_derive::dllexport(nolock)]
    pub fn CreateIndexBuffer(
        ctx: &mut Context,
        _this: u32,
        Length: u32,
        Usage: u32,
        Format: u32,
        Pool: u32,
        ppIndexBuffer: u32,
        pSharedHandle: u32,
    ) -> u32 {
        note("IDirect3DDevice9::CreateIndexBuffer");
        // Wine: dlls/d3d9/device.c d3d9_device_CreateIndexBuffer (leaves *ppIndexBuffer
        // untouched on failure).
        if pSharedHandle != 0 {
            return E_NOTIMPL;
        }
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::CreateIndexBuffer Length={:#x} Usage={:#x} Format={:#x} Pool={:#x} ppIndexBuffer={:#x} pSharedHandle={:#x}",
                Length,
                Usage,
                Format,
                Pool,
                ppIndexBuffer,
                pSharedHandle
            );
        }
        // Wine: dlls/d3d9/buffer.c indexbuffer_init (as vertexbuffer_init).
        if !buffer_args_valid(Usage, Pool) {
            return D3DERR_INVALIDCALL;
        }
        let b = create(
            ctx,
            Kind::IndexBuffer,
            Object {
                size: Length,
                usage: Usage,
                format: Format,
                pool: Pool,
                ..Default::default()
            },
        );
        ctx.memory.write::<u32>(ppIndexBuffer, b);
        S_OK
    }

    /// HRESULT (UINT Width; UINT Height; D3DFORMAT Format; D3DMULTISAMPLE_TYPE MultiSample; DWORD MultisampleQuality; BOOL Lockable; IDirect3DSurface9** ppSurface; HANDLE* pSharedHandle)
    #[win32_derive::dllexport(nolock)]
    pub fn CreateRenderTarget(
        ctx: &mut Context,
        _this: u32,
        Width: u32,
        Height: u32,
        Format: u32,
        MultiSample: u32,
        _MultisampleQuality: u32,
        Lockable: u32,
        ppSurface: u32,
        pSharedHandle: u32,
    ) -> u32 {
        note("IDirect3DDevice9::CreateRenderTarget");
        // Wine: d3d9/device.c d3d9_device_CreateRenderTarget: *surface = NULL first.
        if ppSurface != 0 {
            ctx.memory.write::<u32>(ppSurface, 0);
        }
        if pSharedHandle != 0 {
            return E_NOTIMPL;
        }
        if resource_refused(D3DUSAGE_RENDERTARGET, D3DPOOL_DEFAULT, MultiSample) {
            return D3DERR_INVALIDCALL;
        }
        // Wine: dlls/wined3d/texture.c wined3d_texture_init: no surface of D3DFMT_UNKNOWN
        // (D3DERR_INVALIDCALL from d3d9_device_create_surface).
        if Format == 0 {
            return D3DERR_INVALIDCALL;
        }
        // Nor of a depth format or a FOURCC one (ATI2, DXTn) that can't be a render target
        // (Wine: wined3d_texture_init, a render target bind on a format without
        // WINED3D_FORMAT_CAP_RENDERTARGET: D3DERR_INVALIDCALL; dlls/d3d9/tests/device.c
        // test_resource_access's SURFACE_RT rows).
        {
            const SURFACE: u32 = 1; // D3DRTYPE_SURFACE
            let webgpu = backend::webgpu();
            let ok =
                |usage| check_format(0, D3DFMT_X8R8G8B8, usage, SURFACE, Format, webgpu) == S_OK;
            if ok(usage_bits::DEPTHSTENCIL) || (Format > 0xff && !ok(usage_bits::RENDERTARGET)) {
                if matches!(Format, format::fmt::NULL | format::fmt::INTZ) {
                    // Wine's wined3d offers these FOURCCs (NULL as a render target with no
                    // storage, INTZ as a sampled depth format): refused here.
                    crate::faked::faked!(
                        "d3d9",
                        "CreateRenderTarget: NULL/INTZ FOURCC render target refused (D3DERR_INVALIDCALL)"
                    );
                }
                log::warn!(
                    "d3d9: CreateRenderTarget({Width}x{Height}, format {Format:#x}): not a render target format, D3DERR_INVALIDCALL"
                );
                return D3DERR_INVALIDCALL;
            }
        }
        if !image_fits(Format, Width, Height, 1) {
            log::warn!("d3d9: CreateRenderTarget: a size beyond memory");
            return D3DERR_INVALIDCALL;
        }
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::CreateRenderTarget Width={:#x} Height={:#x} Format={:#x} MultiSample={:#x} MultisampleQuality={:#x} Lockable={:#x} ppSurface={:#x} pSharedHandle={:#x}",
                Width,
                Height,
                Format,
                MultiSample,
                _MultisampleQuality,
                Lockable,
                ppSurface,
                pSharedHandle
            );
        }
        let mut o = surface(
            Width,
            Height,
            Format,
            D3DUSAGE_RENDERTARGET,
            D3DPOOL_DEFAULT,
            0,
        );
        o.unlockable = Lockable == 0;
        let s = create(ctx, Kind::Surface, o);
        ctx.memory.write::<u32>(ppSurface, s);
        S_OK
    }

    /// HRESULT (UINT Width; UINT Height; D3DFORMAT Format; D3DMULTISAMPLE_TYPE MultiSample; DWORD MultisampleQuality; BOOL Discard; IDirect3DSurface9** ppSurface; HANDLE* pSharedHandle)
    #[win32_derive::dllexport(nolock)]
    pub fn CreateDepthStencilSurface(
        ctx: &mut Context,
        _this: u32,
        Width: u32,
        Height: u32,
        Format: u32,
        MultiSample: u32,
        _MultisampleQuality: u32,
        _Discard: u32,
        ppSurface: u32,
        pSharedHandle: u32,
    ) -> u32 {
        note("IDirect3DDevice9::CreateDepthStencilSurface");
        // Wine: d3d9/device.c d3d9_device_CreateDepthStencilSurface: *surface = NULL first.
        if ppSurface != 0 {
            ctx.memory.write::<u32>(ppSurface, 0);
        }
        if pSharedHandle != 0 {
            return E_NOTIMPL;
        }
        if resource_refused(D3DUSAGE_DEPTHSTENCIL, D3DPOOL_DEFAULT, MultiSample) {
            return D3DERR_INVALIDCALL;
        }
        // Wine: dlls/wined3d/texture.c wined3d_texture_init: no surface of D3DFMT_UNKNOWN or a
        // non-depth format (D3DERR_INVALIDCALL from d3d9_device_create_surface).
        if Format == 0
            || check_format(
                0,
                D3DFMT_X8R8G8B8,
                usage_bits::DEPTHSTENCIL,
                D3DRTYPE_SURFACE,
                Format,
                backend::webgpu(),
            ) != S_OK
        {
            return D3DERR_INVALIDCALL;
        }
        if !image_fits(Format, Width, Height, 1) {
            log::warn!("d3d9: CreateDepthStencilSurface: a size beyond memory");
            return D3DERR_INVALIDCALL;
        }
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::CreateDepthStencilSurface Width={:#x} Height={:#x} Format={:#x} MultiSample={:#x} MultisampleQuality={:#x} Discard={:#x} ppSurface={:#x} pSharedHandle={:#x}",
                Width,
                Height,
                Format,
                MultiSample,
                _MultisampleQuality,
                _Discard,
                ppSurface,
                pSharedHandle
            );
        }
        let mut o = surface(
            Width,
            Height,
            Format,
            D3DUSAGE_DEPTHSTENCIL,
            D3DPOOL_DEFAULT,
            0,
        );
        o.unlockable = !depth_format_lockable(Format);
        let s = create(ctx, Kind::Surface, o);
        ctx.memory.write::<u32>(ppSurface, s);
        S_OK
    }

    // provenance: wine-informed dlls/d3d9/device.c d3d9_device_UpdateSurface
    /// HRESULT (IDirect3DSurface9 *src_surface; const RECT *src_rect; IDirect3DSurface9 *dst_surface; const POINT *dst_point)
    #[win32_derive::dllexport(nolock)]
    pub fn UpdateSurface(
        ctx: &mut Context,
        _this: u32,
        src_surface: u32,
        src_rect: u32,
        dst_surface: u32,
        dst_point: u32,
    ) -> u32 {
        note("IDirect3DDevice9::UpdateSurface");
        // Wine: dlls/d3d9/device.c d3d9_device_UpdateSurface,
        // dlls/wined3d/device.c wined3d_device_context_copy_sub_resource_region
        if src_surface == dst_surface {
            return D3DERR_INVALIDCALL;
        }
        let mut st = lock();
        let (Some((s, so)), Some((d, dobj))) = (
            object_data_locked(ctx, &mut st, src_surface),
            object_data_locked(ctx, &mut st, dst_surface),
        ) else {
            return D3DERR_INVALIDCALL;
        };
        if so.format != dobj.format || so.locks != 0 || dobj.locks != 0 {
            return D3DERR_INVALIDCALL;
        }
        let rect = (src_rect != 0).then(|| ctx.memory.read::<[i32; 4]>(src_rect));
        let point = (dst_point != 0).then(|| ctx.memory.read::<[i32; 2]>(dst_point));
        let Some(copy) = surface_copy(
            so.format,
            (so.width, so.height),
            (dobj.width, dobj.height),
            rect,
            point,
        ) else {
            return D3DERR_INVALIDCALL;
        };
        // If a prior StretchRect wrote to `dst_surface` on the GPU and this is a partial
        // update, read back first so untouched pixels keep the StretchRect contents.
        let full_overwrite =
            rect.is_none() && point.is_none() && so.width == dobj.width && so.height == dobj.height;
        if dobj.gl_written && !full_overwrite {
            backend::read_back(ctx, &mut st, dst_surface, dst_surface);
            if let Some(o) = st.objects.get_mut(&dst_surface) {
                o.gl_written = false;
            }
        }
        // (Rows within the surfaces' own heap blocks: a range outside the guest memory is a bug
        // of ours, failed as Wine fails a copy it can't make.)
        for (src_off, dst_off, len) in copy {
            let (Some(to), Some(from)) = (d.checked_add(dst_off), s.checked_add(src_off)) else {
                return D3DERR_INVALIDCALL;
            };
            if !crate::guest::copy(&mut ctx.memory, to, from, len as usize) {
                log::error!("d3d9: UpdateSurface: {s:#x} or {d:#x} rows aren't guest memory");
                return D3DERR_INVALIDCALL;
            }
        }
        if let Some(o) = st.objects.get_mut(&dst_surface) {
            o.gl_written = false;
            mark_dirty(o);
        }
        flag_autogen(&mut st, dst_surface);
        S_OK
    }

    // provenance: wine-informed dlls/d3d9/device.c d3d9_device_UpdateTexture, dlls/wined3d/device.c wined3d_device_update_texture
    /// HRESULT (IDirect3DBaseTexture9* pSourceTexture; IDirect3DBaseTexture9* pDestinationTexture)
    // Wine: dlls/d3d9/device.c d3d9_device_UpdateTexture (wined3d/device.c
    // wined3d_device_update_texture: source levels larger than the destination are skipped)
    #[win32_derive::dllexport(nolock)]
    pub fn UpdateTexture(
        ctx: &mut Context,
        _this: u32,
        pSourceTexture: u32,
        pDestinationTexture: u32,
    ) -> u32 {
        note("IDirect3DDevice9::UpdateTexture");
        // A system-memory source and a default-pool destination of the same type (wined3d and
        // Windows: device.c test_update_texture_pool). The source level the destination's size
        // starts at is wined3d's src_skip_levels (halve the source's largest dimension down to
        // the destination's): destination level i of each face takes source level i + skip
        // (visual.c test_updatetexture cases 5 and 10: an 8x4 source into a 4x2 destination).
        // Formats and sizes that don't match succeed, as on Windows (device.c
        // test_update_volumetexture's note; visual.c test_updatetexture cases 9 and 12-15;
        // wined3d's refusal is todo_wine). A8R8G8B8 and X8R8G8B8 share their bytes; other
        // format pairs (case 14: converted on AMD, left alone on Nvidia) and levels of different
        // sizes (case 9) are copied as memory here, which is faked.
        let mut st = lock();
        let plan = {
            let (Some(so), Some(dobj)) = (
                st.objects.get(&pSourceTexture),
                st.objects.get(&pDestinationTexture),
            ) else {
                return D3DERR_INVALIDCALL;
            };
            let faces = |o: &Object| -> usize {
                if o.kind == Some(Kind::CubeTexture) {
                    6
                } else {
                    1
                }
            };
            if so.pool != D3DPOOL_SYSTEMMEM || dobj.pool != D3DPOOL_DEFAULT || so.kind != dobj.kind
            {
                return D3DERR_INVALIDCALL;
            }
            let dims = |o: &Object| [o.width.max(1), o.height.max(1), o.depth.max(1)];
            let (mut size, dsize) = (
                dims(so).into_iter().fold(1, u32::max),
                dims(dobj).into_iter().fold(1, u32::max),
            );
            let mut skip = 0usize;
            while size > dsize {
                size >>= 1;
                skip = skip.saturating_add(1);
            }
            let (sl, dl) = (
                so.children.len().checked_div(faces(so)).unwrap_or(0),
                dobj.children.len().checked_div(faces(dobj)).unwrap_or(0),
            );
            let mut pairs = Vec::new();
            for face in 0..faces(so) {
                for i in 0..sl.min(dl).min(sl.saturating_sub(skip)) {
                    let src_at = face
                        .saturating_mul(sl)
                        .saturating_add(i)
                        .saturating_add(skip);
                    let dst_at = face.saturating_mul(dl).saturating_add(i);
                    if let (Some(s), Some(d)) = (so.children.get(src_at), dobj.children.get(dst_at))
                    {
                        pairs.push((*s, *d));
                    }
                }
            }
            pairs
        };
        let mut copied_any = false;
        for (s, d) in plan {
            let (s_dirty, s_rect) = st
                .objects
                .get(&s)
                .map_or((false, None), |o| (o.dirty, o.dirty_rect));
            if !s_dirty {
                continue;
            }
            let (Some((sa, so)), Some((da, dobj))) = (
                object_data_locked(ctx, &mut st, s),
                object_data_locked(ctx, &mut st, d),
            ) else {
                continue;
            };
            let alpha_x = |f: u32| match f {
                fmt::X8R8G8B8 => fmt::A8R8G8B8,
                fmt::X1R5G5B5 => fmt::A1R5G5B5,
                fmt::X4R4G4B4 => fmt::A4R4G4B4,
                fmt::X8B8G8R8 => fmt::A8B8G8R8,
                f => f,
            };
            if alpha_x(so.format) != alpha_x(dobj.format) {
                crate::faked::faked!(
                    "d3d9",
                    "UpdateTexture between different formats: copied as memory (Windows drivers convert or skip)"
                );
            }
            if (so.width, so.height, so.depth) != (dobj.width, dobj.height, dobj.depth) {
                crate::faked::faked!(
                    "d3d9",
                    "UpdateTexture between different level sizes: copied as memory, rows unaligned"
                );
            }
            let partial = s_rect.filter(|&r| {
                so.depth <= 1
                    && dobj.depth <= 1
                    && (so.width, so.height) == (dobj.width, dobj.height)
                    && alpha_x(so.format) == alpha_x(dobj.format)
                    && r != [0, 0, so.width, so.height]
            });
            if let Some(r) = partial
                && let Some(rows) = surface_copy(
                    so.format,
                    (so.width, so.height),
                    (dobj.width, dobj.height),
                    Some([r[0] as i32, r[1] as i32, r[2] as i32, r[3] as i32]),
                    Some([r[0] as i32, r[1] as i32]),
                )
            {
                for (soff, doff, len) in rows {
                    if !crate::guest::copy(
                        &mut ctx.memory,
                        da.wrapping_add(doff),
                        sa.wrapping_add(soff),
                        len as usize,
                    ) {
                        log::error!(
                            "d3d9: UpdateTexture partial: {sa:#x}+{soff:#x} or {da:#x}+{doff:#x} isn't guest memory"
                        );
                        return D3DERR_INVALIDCALL;
                    }
                }
                if let Some(o) = st.objects.get_mut(&d) {
                    let was = o.dirty;
                    o.dirty = true;
                    o.dirty_rect =
                        union_rect(if was { o.dirty_rect } else { Some([0; 4]) }, Some(r));
                    bump_data_gen(o);
                }
            } else {
                let n = so.size.min(dobj.size) as usize;
                // (The levels' own heap blocks: a range outside the guest memory is a bug of ours.)
                if !crate::guest::copy(&mut ctx.memory, da, sa, n) {
                    log::error!(
                        "d3d9: UpdateTexture: {sa:#x} or {da:#x} (+{n:#x}) isn't guest memory"
                    );
                    return D3DERR_INVALIDCALL;
                }
                if let Some(o) = st.objects.get_mut(&d) {
                    mark_dirty(o);
                }
            }
            copied_any = true;
        }
        // Clear dirty state on all source levels after UpdateTexture.
        // Wine: dlls/wined3d/device.c wined3d_device_update_texture
        let src_children = st
            .objects
            .get(&pSourceTexture)
            .map(|o| o.children.clone())
            .unwrap_or_default();
        for c in src_children {
            if let Some(co) = st.objects.get_mut(&c) {
                co.dirty = false;
                co.dirty_rect = None;
            }
        }
        if copied_any {
            // Wine: dlls/d3d9/device.c d3d9_device_UpdateTexture (d3d9_texture_flag_auto_gen_mipmap)
            flag_autogen(&mut st, pDestinationTexture);
        }
        S_OK
    }

    /// HRESULT (IDirect3DSurface9* pRenderTarget; IDirect3DSurface9* pDestSurface)
    // Wine: dlls/d3d9/device.c d3d9_device_GetRenderTargetData
    #[win32_derive::dllexport(nolock)]
    pub fn GetRenderTargetData(
        ctx: &mut Context,
        _this: u32,
        pRenderTarget: u32,
        pDestSurface: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetRenderTargetData");
        if pRenderTarget == 0 || pDestSurface == 0 {
            return D3DERR_INVALIDCALL;
        }
        let mut st = lock();
        if !st.objects.contains_key(&pRenderTarget) {
            return D3DERR_INVALIDCALL;
        }
        if object_data_locked(ctx, &mut st, pDestSurface).is_none() {
            return D3DERR_INVALIDCALL;
        }
        backend::read_back(ctx, &mut st, pRenderTarget, pDestSurface);
        if let Some(o) = st.objects.get_mut(&pDestSurface) {
            mark_dirty(o);
        }
        S_OK
    }

    /// HRESULT (UINT iSwapChain; IDirect3DSurface9* pDestSurface)
    #[win32_derive::dllexport(nolock)]
    pub fn GetFrontBufferData(
        _ctx: &mut Context,
        _this: u32,
        _iSwapChain: u32,
        _pDestSurface: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetFrontBufferData");
        // The destination is left as it is (issue 236). Wine:
        // wined3d_swapchain_get_front_buffer_data copies the front buffer into it.
        crate::faked::faked!(
            "d3d9",
            "GetFrontBufferData: destination not written (no front-buffer read-back)"
        );
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::GetFrontBufferData iSwapChain={:#x} pDestSurface={:#x}",
                _iSwapChain,
                _pDestSurface
            );
        }
        S_OK
    }

    /// HRESULT (IDirect3DSurface9 *src_surface; const RECT *src_rect; IDirect3DSurface9 *dst_surface; const RECT *dst_rect; D3DTEXTUREFILTERTYPE filter)
    // provenance: wine-informed dlls/d3d9/device.c d3d9_device_StretchRect
    // Wine: dlls/d3d9/device.c d3d9_device_StretchRect (d3d9_texture_flag_auto_gen_mipmap)
    #[win32_derive::dllexport(nolock)]
    pub fn StretchRect(
        ctx: &mut Context,
        _this: u32,
        src_surface: u32,
        src_rect: u32,
        dst_surface: u32,
        dst_rect: u32,
        filter: u32,
    ) -> u32 {
        note("IDirect3DDevice9::StretchRect");
        let sr = (src_rect != 0).then(|| ctx.memory.read::<[i32; 4]>(src_rect));
        let dr = (dst_rect != 0).then(|| ctx.memory.read::<[i32; 4]>(dst_rect));
        if tracing() {
            log::info!(
                "trace StretchRect {src_surface:#x} {sr:?} -> {dst_surface:#x} {dr:?} filter {filter}"
            );
        }
        let mut st = lock();
        // Wine: dlls/d3d9/device.c d3d9_device_StretchRect, dlls/d3d9/tests/visual.c
        // stretchrect_test: filter must be NONE/POINT/LINEAR; rects must be non-empty and
        // within bounds (no flipped rects); both surfaces must be in D3DPOOL_DEFAULT; allowed
        // (src, dst) combinations are RT->RT, same-size Plain->Plain, Plain->RT, Texture->RT,
        // and whole-surface DS->DS outside BeginScene/EndScene.
        let valid = if !matches!(filter, 0 | 1 | 2) {
            false
        } else {
            let rect_ok = |r: Option<[i32; 4]>, w: u32, h: u32| {
                r.is_none_or(|[l, t, rr, b]| {
                    l >= 0 && t >= 0 && l < rr && t < b && rr <= w as i32 && b <= h as i32
                })
            };
            let rect_size = |r: Option<[i32; 4]>, w: u32, h: u32| match r {
                Some([l, t, rr, b]) => (rr.saturating_sub(l), b.saturating_sub(t)),
                None => (w as i32, h as i32),
            };
            let classify = |o: &Object| -> u8 {
                if o.usage & D3DUSAGE_RENDERTARGET != 0 {
                    1
                } else if o.usage & D3DUSAGE_DEPTHSTENCIL != 0 {
                    2
                } else if o.parent != 0 {
                    3
                } else {
                    4
                }
            };
            match (st.objects.get(&src_surface), st.objects.get(&dst_surface)) {
                (Some(so), Some(dobj))
                    if so.pool == D3DPOOL_DEFAULT
                        && dobj.pool == D3DPOOL_DEFAULT
                        && rect_ok(sr, so.width, so.height)
                        && rect_ok(dr, dobj.width, dobj.height) =>
                {
                    match (classify(so), classify(dobj)) {
                        (1, 1) | (4, 1) | (3, 1) => true,
                        (4, 4) => {
                            rect_size(sr, so.width, so.height)
                                == rect_size(dr, dobj.width, dobj.height)
                        }
                        (2, 2) => {
                            let full = |r: Option<[i32; 4]>, w: u32, h: u32| {
                                r.is_none_or(|[l, t, rr, b]| {
                                    l == 0 && t == 0 && rr == w as i32 && b == h as i32
                                })
                            };
                            !st.in_scene
                                && so.format == dobj.format
                                && so.width == dobj.width
                                && so.height == dobj.height
                                && full(sr, so.width, so.height)
                                && full(dr, dobj.width, dobj.height)
                        }
                        _ => false,
                    }
                }
                _ => false,
            }
        };
        if !valid {
            return D3DERR_INVALIDCALL;
        }
        backend::stretch_rect(ctx, &mut st, src_surface, sr, dst_surface, dr, filter);
        if let Some(o) = st.objects.get_mut(&dst_surface) {
            o.gl_written = true;
            if o.usage & D3DUSAGE_DEPTHSTENCIL != 0 {
                o.depth_gpu_dirty = true;
            }
            o.dirty = false;
        }
        flag_autogen(&mut st, dst_surface);
        backend::dump_surface(ctx, &mut st, dst_surface, "stretch");
        S_OK
    }

    /// HRESULT (IDirect3DSurface9 *surface; const RECT *rect; D3DCOLOR color)
    // provenance: wine-informed dlls/d3d9/device.c d3d9_device_ColorFill
    // Wine: dlls/d3d9/device.c d3d9_device_ColorFill (d3d9_texture_flag_auto_gen_mipmap)
    #[win32_derive::dllexport(nolock)]
    pub fn ColorFill(ctx: &mut Context, _this: u32, surface: u32, rect: u32, color: u32) -> u32 {
        note("IDirect3DDevice9::ColorFill");
        let r = (rect != 0).then(|| ctx.memory.read::<[i32; 4]>(rect));
        let mut st = lock();
        // Wine: dlls/d3d9/device.c d3d9_device_ColorFill: refused on a surface the CPU can
        // access (not D3DPOOL_DEFAULT), a texture level that isn't a render target, and a depth
        // stencil (issue 1049).
        let Some(o) = st.objects.get(&surface) else {
            return D3DERR_INVALIDCALL;
        };
        let texture_level = st
            .objects
            .get(&o.parent)
            .is_some_and(|p| matches!(p.kind, Some(Kind::Texture | Kind::CubeTexture)));
        if o.pool != D3DPOOL_DEFAULT
            || o.usage & D3DUSAGE_DEPTHSTENCIL != 0
            || (texture_level && o.usage & D3DUSAGE_RENDERTARGET == 0)
        {
            return D3DERR_INVALIDCALL;
        }
        // Wine: dlls/wined3d/resource.c wined3d_resource_check_box_dimensions: an empty or
        // out-of-bounds rect (taken unsigned) is WINEDDERR_INVALIDRECT, one off a block
        // format's block boundaries D3DERR_INVALIDCALL (Windows: d3d9/tests/visual.c).
        if let Some([l, t, rr, b]) = r.map(|r| r.map(|v| v as u32)) {
            if l >= rr || rr > o.width || t >= b || b > o.height {
                return WINEDDERR_INVALIDRECT;
            }
            let (bw, bh, _) = format_block_dim(o.format);
            let (mw, mh) = (bw.saturating_sub(1), bh.saturating_sub(1));
            if l & mw != 0
                || t & mh != 0
                || (rr & mw != 0 && rr != o.width)
                || (b & mh != 0 && b != o.height)
            {
                return D3DERR_INVALIDCALL;
            }
        }
        if !gl_backed(&st, surface) {
            // A surface in guest memory (an offscreen plain one): fill it there, the colour
            // packed in its format.
            if let Some((data, o)) = object_data_locked(ctx, &mut st, surface) {
                match fill_value(o.format, color) {
                    Some((bytes, le)) => {
                        let (pitch, _) = image_size(o.format, o.width, o.height);
                        let px = le.get(..bytes as usize).unwrap_or(&le);
                        let [l, t, rr, b] = r.unwrap_or([0, 0, o.width as i32, o.height as i32]);
                        let (x0, x1) = (l.max(0) as u32, (rr.max(0) as u32).min(o.width));
                        let row = px.repeat(x1.saturating_sub(x0) as usize);
                        for y in t.max(0) as u32..(b.max(0) as u32).min(o.height) {
                            let at = data
                                .wrapping_add(y.wrapping_mul(pitch))
                                .wrapping_add(x0.wrapping_mul(bytes));
                            if !crate::guest::write_bytes(&mut ctx.memory, at, &row) {
                                log::warn!("d3d9: ColorFill: row {y} at {at:#x} not writable");
                                break;
                            }
                        }
                    }
                    None => crate::faked::faked!(
                        "d3d9",
                        "ColorFill: an offscreen surface of this format (block or depth) left unfilled"
                    ),
                }
                if let Some(o) = st.objects.get_mut(&surface) {
                    mark_dirty(o);
                }
            }
            flag_autogen(&mut st, surface);
            return S_OK;
        }
        backend::color_fill(ctx, &mut st, surface, r, color);
        flag_autogen(&mut st, surface);
        backend::dump_surface(ctx, &mut st, surface, "fill");
        S_OK
    }

    /// HRESULT (UINT Width; UINT Height; D3DFORMAT Format; D3DPOOL Pool; IDirect3DSurface9** ppSurface; HANDLE* pSharedHandle)
    #[win32_derive::dllexport(nolock)]
    pub fn CreateOffscreenPlainSurface(
        ctx: &mut Context,
        _this: u32,
        Width: u32,
        Height: u32,
        Format: u32,
        Pool: u32,
        ppSurface: u32,
        pSharedHandle: u32,
    ) -> u32 {
        note("IDirect3DDevice9::CreateOffscreenPlainSurface");
        // Wine: dlls/d3d9/device.c d3d9_device_CreateOffscreenPlainSurface
        if ppSurface != 0 {
            ctx.memory.write::<u32>(ppSurface, 0);
        }
        if pSharedHandle != 0 {
            return E_NOTIMPL;
        }
        if Width == 0
            || Height == 0
            || Pool == D3DPOOL_MANAGED
            || !texture_format_valid(D3DRTYPE_SURFACE, Width, Height, 0, Format, Pool)
        {
            return D3DERR_INVALIDCALL;
        }
        if !image_fits(Format, Width, Height, 1) {
            log::warn!("d3d9: CreateOffscreenPlainSurface: a size beyond memory");
            return D3DERR_INVALIDCALL;
        }
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::CreateOffscreenPlainSurface Width={:#x} Height={:#x} Format={:#x} Pool={:#x} ppSurface={:#x} pSharedHandle={:#x}",
                Width,
                Height,
                Format,
                Pool,
                ppSurface,
                pSharedHandle
            );
        }
        let s = create(
            ctx,
            Kind::Surface,
            surface(Width, Height, Format, 0, Pool, 0),
        );
        ctx.memory.write::<u32>(ppSurface, s);
        S_OK
    }

    /// HRESULT (DWORD RenderTargetIndex; IDirect3DSurface9* pRenderTarget)
    // Wine: dlls/d3d9/device.c d3d9_device_SetRenderTarget
    #[win32_derive::dllexport(nolock)]
    pub fn SetRenderTarget(
        ctx: &mut Context,
        _this: u32,
        RenderTargetIndex: u32,
        pRenderTarget: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetRenderTarget");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::SetRenderTarget RenderTargetIndex={:#x} pRenderTarget={:#x}",
                RenderTargetIndex,
                pRenderTarget
            );
        }
        if RenderTargetIndex >= 4 || (RenderTargetIndex == 0 && pRenderTarget == 0) {
            return D3DERR_INVALIDCALL;
        }
        let mut deferred = Deferred::default();
        {
            let mut st = lock();
            if pRenderTarget != 0 {
                let Some(o) = st.objects.get(&pRenderTarget) else {
                    return D3DERR_INVALIDCALL;
                };
                if o.usage & D3DUSAGE_RENDERTARGET == 0 {
                    return D3DERR_INVALIDCALL;
                }
            }
            // Render target 0 resets the viewport and the scissor rect to the whole surface
            // (Direct3D 9, as Wine's d3d9): games set a smaller target and then read the
            // viewport back to size their full-screen quads.
            if RenderTargetIndex == 0
                && let Some(o) = st.objects.get(&pRenderTarget)
            {
                let (w, h) = (o.width, o.height);
                st.viewport = [0, 0, w, h, 0f32.to_bits(), 1f32.to_bits()];
                st.scissor = [0, 0, w as i32, h as i32];
            }
            let idx = RenderTargetIndex as usize;
            let old = st
                .render_targets
                .get_mut(idx)
                .map_or(0, |slot| std::mem::replace(slot, pRenderTarget));
            rebind_locked(ctx, &mut st, old, pRenderTarget, &mut deferred);
        }
        drain_com_releases(ctx, deferred);
        S_OK
    }

    /// HRESULT (DWORD RenderTargetIndex; IDirect3DSurface9** ppRenderTarget)
    // Wine: dlls/d3d9/device.c d3d9_device_GetRenderTarget
    #[win32_derive::dllexport(nolock)]
    pub fn GetRenderTarget(
        ctx: &mut Context,
        _this: u32,
        RenderTargetIndex: u32,
        ppRenderTarget: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetRenderTarget");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::GetRenderTarget RenderTargetIndex={:#x} ppRenderTarget={:#x}",
                RenderTargetIndex,
                ppRenderTarget
            );
        }
        if RenderTargetIndex >= 4 {
            return D3DERR_INVALIDCALL;
        }
        let mut st = lock();
        let rt = st
            .render_targets
            .get(RenderTargetIndex as usize)
            .copied()
            .unwrap_or(0);
        out_ref_locked(ctx, &mut st, ppRenderTarget, rt)
    }

    /// HRESULT (IDirect3DSurface9* pNewZStencil)
    // Wine: dlls/d3d9/device.c d3d9_device_SetDepthStencilSurface
    #[win32_derive::dllexport(nolock)]
    pub fn SetDepthStencilSurface(ctx: &mut Context, _this: u32, pNewZStencil: u32) -> u32 {
        note("IDirect3DDevice9::SetDepthStencilSurface");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::SetDepthStencilSurface pNewZStencil={:#x}",
                pNewZStencil
            );
        }
        let mut deferred = Deferred::default();
        {
            let mut st = lock();
            if pNewZStencil != 0 {
                let Some(o) = st.objects.get(&pNewZStencil) else {
                    return D3DERR_INVALIDCALL;
                };
                if o.usage & D3DUSAGE_DEPTHSTENCIL == 0 {
                    return D3DERR_INVALIDCALL;
                }
            }
            let old = std::mem::replace(&mut st.depth_stencil, pNewZStencil);
            rebind_locked(ctx, &mut st, old, pNewZStencil, &mut deferred);
        }
        drain_com_releases(ctx, deferred);
        S_OK
    }

    /// HRESULT (IDirect3DSurface9** ppZStencilSurface)
    // Wine: dlls/d3d9/device.c d3d9_device_GetDepthStencilSurface
    #[win32_derive::dllexport(nolock)]
    pub fn GetDepthStencilSurface(ctx: &mut Context, _this: u32, ppZStencilSurface: u32) -> u32 {
        note("IDirect3DDevice9::GetDepthStencilSurface");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::GetDepthStencilSurface ppZStencilSurface={:#x}",
                ppZStencilSurface
            );
        }
        let mut st = lock();
        let ds = st.depth_stencil;
        out_ref_locked(ctx, &mut st, ppZStencilSurface, ds)
    }

    /// HRESULT ()
    #[win32_derive::dllexport(nolock)]
    // Wine: dlls/wined3d/device.c wined3d_device_begin_scene: already in a scene is
    // D3DERR_INVALIDCALL (issue 0829).
    // provenance: wine-informed dlls/wined3d/device.c wined3d_device_begin_scene
    pub fn BeginScene(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DDevice9::BeginScene");
        if super::tracing() {
            log::info!("trace IDirect3DDevice9::BeginScene ");
        }
        let mut st = lock();
        if st.in_scene {
            return D3DERR_INVALIDCALL;
        }
        st.in_scene = true;
        S_OK
    }

    /// HRESULT ()
    #[win32_derive::dllexport(nolock)]
    // Wine: dlls/wined3d/device.c wined3d_device_end_scene: not in a scene is
    // D3DERR_INVALIDCALL (issue 0829).
    // provenance: wine-informed dlls/wined3d/device.c wined3d_device_end_scene
    pub fn EndScene(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DDevice9::EndScene");
        if super::tracing() {
            log::info!("trace IDirect3DDevice9::EndScene ");
        }
        let mut st = lock();
        if !st.in_scene {
            return D3DERR_INVALIDCALL;
        }
        st.in_scene = false;
        S_OK
    }

    /// HRESULT (DWORD rect_count; const D3DRECT *rects; DWORD flags; D3DCOLOR color; float z; DWORD stencil)
    // provenance: wine-informed dlls/d3d9/device.c d3d9_device_Clear
    // Wine: dlls/d3d9/device.c d3d9_device_Clear (d3d9_rts_flag_auto_gen_mipmap)
    #[win32_derive::dllexport(nolock)]
    pub fn Clear(
        ctx: &mut Context,
        _this: u32,
        rect_count: u32,
        rects: u32,
        flags: u32,
        color: u32,
        z: f32,
        stencil: u32,
    ) -> u32 {
        note("IDirect3DDevice9::Clear");
        if tracing() {
            log::info!("trace Clear {rect_count} {flags:#x} {color:#x} {z} {stencil}");
        }
        // Wine: dlls/wined3d/device.c wined3d_device_clear: rects with a zero count clear
        // nothing (D3D_OK); D3DCLEAR_ZBUFFER or D3DCLEAR_STENCIL with no depth-stencil set is
        // D3DERR_INVALIDCALL, and nothing is cleared (issue 0829).
        // provenance: wine-informed dlls/wined3d/device.c wined3d_device_clear
        const D3DCLEAR_ZBUFFER: u32 = 2;
        const D3DCLEAR_STENCIL: u32 = 4;
        if rect_count == 0 && rects != 0 {
            return S_OK;
        }
        // Only the rects that are in guest memory (issue 1037: a count from the program was
        // collected whole, however large; Windows would fault reading past the memory).
        let r: Vec<[i32; 4]> =
            (0..crate::guest::rect_count_in_memory(&ctx.memory, rects, rect_count))
                .map(|i| {
                    ctx.memory
                        .read::<[i32; 4]>(rects.wrapping_add(i.wrapping_mul(16)))
                })
                .collect();
        let mut st = lock();
        if flags & (D3DCLEAR_ZBUFFER | D3DCLEAR_STENCIL) != 0 && st.depth_stencil == 0 {
            return D3DERR_INVALIDCALL;
        }
        backend::clear(ctx, &mut st, &r, flags, color, z, stencil);
        if flags & (D3DCLEAR_ZBUFFER | D3DCLEAR_STENCIL) != 0 {
            let ds = st.depth_stencil;
            if st.objects.get(&ds).is_some_and(|o| !o.depth_gpu_dirty)
                && let Some(o) = st.objects.get_mut(&ds)
            {
                o.depth_gpu_dirty = true;
            }
        }
        flag_autogen_rts(&mut st);
        let rt = st.render_targets[0];
        backend::dump_surface(ctx, &mut st, rt, "clear");
        S_OK
    }

    /// HRESULT (D3DTRANSFORMSTATETYPE state; const D3DMATRIX *matrix)
    // Wine: dlls/d3d9/device.c d3d9_device_SetTransform
    #[win32_derive::dllexport(nolock)]
    pub fn SetTransform(ctx: &mut Context, _this: u32, state: u32, matrix: u32) -> u32 {
        note("IDirect3DDevice9::SetTransform");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::SetTransform state={:#x} matrix={:#x}",
                state,
                matrix
            );
        }
        let m: [f32; 16] = ctx.memory.read(matrix);
        let mut st = lock();
        match st.recording.as_mut() {
            Some(b) => b.record_transform(state, m),
            None => {
                st.transforms.insert(state, m);
            }
        }
        S_OK
    }

    /// HRESULT (D3DTRANSFORMSTATETYPE State; D3DMATRIX* pMatrix)
    // Wine: dlls/d3d9/device.c d3d9_device_GetTransform
    #[win32_derive::dllexport(nolock)]
    pub fn GetTransform(ctx: &mut Context, _this: u32, State: u32, pMatrix: u32) -> u32 {
        note("IDirect3DDevice9::GetTransform");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::GetTransform State={:#x} pMatrix={:#x}",
                State,
                pMatrix
            );
        }
        let m = lock().transforms.get(&State).copied().unwrap_or(IDENTITY);
        ctx.memory.write(pMatrix, m);
        S_OK
    }

    /// HRESULT (D3DTRANSFORMSTATETYPE state; const D3DMATRIX *matrix)
    #[win32_derive::dllexport(nolock)]
    // Wine: dlls/d3d9/device.c d3d9_device_MultiplyTransform, dlls/wined3d/stateblock.c
    // wined3d_stateblock_multiply_transform (multiply_matrix(mat, mat, matrix): the argument
    // times the current matrix), on device->state: never recorded into a state block, even
    // while one is being recorded (tests/device.c test_multiply_transform: "goes directly into
    // the primary stateblock").
    pub fn MultiplyTransform(ctx: &mut Context, _this: u32, state: u32, matrix: u32) -> u32 {
        note("IDirect3DDevice9::MultiplyTransform");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::MultiplyTransform state={:#x} matrix={:#x}",
                state,
                matrix
            );
        }
        let m: [f32; 16] = ctx.memory.read(matrix);
        let mut st = lock();
        let cur = st.transforms.get(&state).copied().unwrap_or(IDENTITY);
        st.transforms.insert(state, multiply_matrix(&m, &cur));
        S_OK
    }

    /// HRESULT (const D3DVIEWPORT9 *viewport)
    // Wine: dlls/d3d9/device.c d3d9_device_SetViewport
    #[win32_derive::dllexport(nolock)]
    pub fn SetViewport(ctx: &mut Context, _this: u32, viewport: u32) -> u32 {
        note("IDirect3DDevice9::SetViewport");
        let v: [u32; 6] = ctx.memory.read(viewport);
        if tracing() {
            log::info!(
                "trace SetViewport {:?} z {} {}",
                &v[..4],
                f32::from_bits(v[4]),
                f32::from_bits(v[5])
            );
        }
        let mut st = lock();
        match st.recording.as_mut() {
            Some(b) => b.record_viewport(v),
            None => st.viewport = v,
        }
        S_OK
    }

    /// HRESULT (D3DVIEWPORT9* pViewport)
    // Wine: dlls/d3d9/device.c d3d9_device_GetViewport
    #[win32_derive::dllexport(nolock)]
    pub fn GetViewport(ctx: &mut Context, _this: u32, pViewport: u32) -> u32 {
        note("IDirect3DDevice9::GetViewport");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::GetViewport pViewport={:#x}",
                pViewport
            );
        }
        let v = lock().viewport;
        ctx.memory.write(pViewport, v);
        S_OK
    }

    /// HRESULT (const D3DMATERIAL9 *material)
    // Wine: dlls/d3d9/device.c d3d9_device_SetMaterial
    #[win32_derive::dllexport(nolock)]
    pub fn SetMaterial(ctx: &mut Context, _this: u32, material: u32) -> u32 {
        note("IDirect3DDevice9::SetMaterial");
        let m: [f32; 17] = ctx.memory.read(material);
        let mut st = lock();
        match st.recording.as_mut() {
            Some(b) => b.record_material(m),
            None => st.material = m,
        }
        S_OK
    }

    /// HRESULT (D3DMATERIAL9* pMaterial)
    // Wine: dlls/d3d9/device.c d3d9_device_GetMaterial
    #[win32_derive::dllexport(nolock)]
    pub fn GetMaterial(ctx: &mut Context, _this: u32, pMaterial: u32) -> u32 {
        note("IDirect3DDevice9::GetMaterial");
        let m = lock().material;
        ctx.memory.write(pMaterial, m);
        S_OK
    }
    // provenance: wine-informed dlls/wined3d/stateblock.c wined3d_stateblock_set_light (lines 2090-2125) (borderline: see plans/PROVENANCE_INVENTORY.md)

    /// HRESULT (DWORD index; const D3DLIGHT9 *light)
    #[win32_derive::dllexport(nolock)]
    pub fn SetLight(ctx: &mut Context, _this: u32, index: u32, light: u32) -> u32 {
        note("IDirect3DDevice9::SetLight");
        if light == 0 {
            return D3DERR_INVALIDCALL;
        }
        let l: [u32; 26] = ctx.memory.read(light);
        // Wine: wined3d/stateblock.c wined3d_stateblock_set_light: a type out of range, or a
        // point or spot light with a negative attenuation, is D3DERR_INVALIDCALL.
        // (Types: POINT 1, SPOT 2, DIRECTIONAL 3, and wined3d's PARALLELPOINT 4 and GLSPOT 5;
        // the attenuations are D3DLIGHT9's words 21-23.)
        let [kind, .., a0, a1, a2, _, _] = l;
        let negative = [a0, a1, a2].iter().any(|&a| f32::from_bits(a) < 0.0);
        match kind {
            1 | 2 | 5 if negative => return D3DERR_INVALIDCALL,
            1..=5 => {}
            _ => return D3DERR_INVALIDCALL,
        }
        let mut st = lock();
        if let Some(b) = st.recording.as_mut() {
            b.record_light(index, l);
            return S_OK;
        }
        let e = st.lights.entry(index).or_insert(([0; 26], false));
        e.0 = l;
        S_OK
    }

    /// HRESULT (DWORD Index; D3DLIGHT9*)
    // Wine: dlls/d3d9/device.c d3d9_device_GetLight
    #[win32_derive::dllexport(nolock)]
    pub fn GetLight(ctx: &mut Context, _this: u32, Index: u32, a1: u32) -> u32 {
        note("IDirect3DDevice9::GetLight");
        let Some(l) = lock().lights.get(&Index).map(|l| l.0) else {
            return D3DERR_INVALIDCALL;
        };
        ctx.memory.write(a1, l);
        S_OK
    }

    /// HRESULT (DWORD Index; BOOL Enable)
    // Wine: dlls/d3d9/device.c d3d9_device_LightEnable
    #[win32_derive::dllexport(nolock)]
    pub fn LightEnable(_ctx: &mut Context, _this: u32, Index: u32, Enable: u32) -> u32 {
        note("IDirect3DDevice9::LightEnable");
        let mut st = lock();
        if let Some(b) = st.recording.as_mut() {
            b.record_light_enable(Index, Enable != 0);
            return S_OK;
        }
        // A light enabled before it is set is the default light: white, directional, (0, 0, 1).
        let e = st
            .lights
            .entry(Index)
            .or_insert_with(|| (stateblock::default_light(), false));
        e.1 = Enable != 0;
        S_OK
    }

    /// HRESULT (DWORD Index; BOOL* pEnable)
    // Wine: dlls/d3d9/device.c d3d9_device_GetLightEnable
    #[win32_derive::dllexport(nolock)]
    pub fn GetLightEnable(ctx: &mut Context, _this: u32, Index: u32, pEnable: u32) -> u32 {
        note("IDirect3DDevice9::GetLightEnable");
        let Some(on) = lock().lights.get(&Index).map(|l| l.1) else {
            return D3DERR_INVALIDCALL;
        };
        // Direct3D 9 returns 128 (TRUE in its own terms) for an enabled light.
        ctx.memory.write::<u32>(pEnable, if on { 128 } else { 0 });
        S_OK
    }

    // provenance: wine-informed dlls/d3d9/device.c d3d9_device_SetClipPlane
    /// HRESULT (DWORD index; const float *plane)
    #[win32_derive::dllexport(nolock)]
    pub fn SetClipPlane(ctx: &mut Context, _this: u32, index: u32, plane: u32) -> u32 {
        note("IDirect3DDevice9::SetClipPlane");
        if super::tracing() {
            log::info!("trace IDirect3DDevice9::SetClipPlane index={index:#x} plane={plane:#x}");
        }
        // (A null pointer, which Wine would read through: D3DERR_INVALIDCALL.)
        if plane == 0 {
            return D3DERR_INVALIDCALL;
        }
        // Wine: dlls/d3d9/device.c d3d9_device_SetClipPlane: the index is clamped to the caps'
        // MaxUserClipPlanes; recorded into a state block being recorded.
        let p: [u32; 4] = ctx.memory.read(plane);
        let i = clip_plane_slot(index);
        let mut st = lock();
        match st.recording.as_mut() {
            Some(b) => b.record_clip_plane(i, p),
            None => {
                if let Some(d) = st.clip_planes.get_mut(i) {
                    *d = p;
                }
            }
        }
        S_OK
    }

    // provenance: wine-informed dlls/d3d9/device.c d3d9_device_GetClipPlane
    /// HRESULT (DWORD Index; float* pPlane)
    #[win32_derive::dllexport(nolock)]
    pub fn GetClipPlane(ctx: &mut Context, _this: u32, Index: u32, pPlane: u32) -> u32 {
        note("IDirect3DDevice9::GetClipPlane");
        if super::tracing() {
            log::info!("trace IDirect3DDevice9::GetClipPlane Index={Index:#x} pPlane={pPlane:#x}");
        }
        if pPlane == 0 {
            return D3DERR_INVALIDCALL;
        }
        // Wine: dlls/d3d9/device.c d3d9_device_GetClipPlane (the index clamped as SetClipPlane's).
        let i = clip_plane_slot(Index);
        let p = lock().clip_planes.get(i).copied().unwrap_or_default();
        ctx.memory.write(pPlane, p);
        S_OK
    }

    /// HRESULT (D3DRENDERSTATETYPE State; DWORD Value)
    // Wine: dlls/d3d9/device.c d3d9_device_SetRenderState
    #[win32_derive::dllexport(nolock)]
    pub fn SetRenderState(_ctx: &mut Context, _this: u32, State: u32, Value: u32) -> u32 {
        note("IDirect3DDevice9::SetRenderState");
        if tracing() {
            log::info!("trace SetRenderState {State} {Value:#x}");
        }
        let mut st = lock();
        if let Some(b) = st.recording.as_mut() {
            b.record_render_state(State, Value);
            return S_OK;
        }
        if let Some(v) = st.render_states.get_mut(State as usize) {
            *v = Value;
        }
        drop(st);
        flag_render_state(State, Value);
        S_OK
    }

    /// HRESULT (D3DRENDERSTATETYPE State; DWORD* pValue)
    // Wine: dlls/d3d9/device.c d3d9_device_GetRenderState
    #[win32_derive::dllexport(nolock)]
    pub fn GetRenderState(ctx: &mut Context, _this: u32, State: u32, pValue: u32) -> u32 {
        note("IDirect3DDevice9::GetRenderState");
        let v = lock()
            .render_states
            .get(State as usize)
            .copied()
            .unwrap_or(0);
        ctx.memory.write::<u32>(pValue, v);
        S_OK
    }

    /// HRESULT (D3DSTATEBLOCKTYPE Type; IDirect3DStateBlock9** ppSB)
    #[win32_derive::dllexport(nolock)]
    pub fn CreateStateBlock(ctx: &mut Context, _this: u32, Type: u32, ppSB: u32) -> u32 {
        note("IDirect3DDevice9::CreateStateBlock");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::CreateStateBlock Type={:#x} ppSB={:#x}",
                Type,
                ppSB
            );
        }
        // Wine: d3d9/device.c d3d9_device_CreateStateBlock: another type, or a call while
        // recording, is D3DERR_INVALIDCALL.
        use stateblock::{D3DSBT_ALL, D3DSBT_PIXELSTATE, D3DSBT_VERTEXSTATE};
        if !matches!(Type, D3DSBT_ALL | D3DSBT_PIXELSTATE | D3DSBT_VERTEXSTATE) {
            return D3DERR_INVALIDCALL;
        }
        let mut deferred = Deferred::default();
        let b = {
            let mut st = lock();
            if st.recording.is_some() {
                return D3DERR_INVALIDCALL;
            }
            let mut refs = Vec::new();
            let Some(b) = StateBlock::of_type(Type, &st, &mut refs) else {
                return D3DERR_INVALIDCALL;
            };
            for (old, new) in refs {
                rebind_locked(ctx, &mut st, old, new, &mut deferred);
            }
            b
        };
        drain_com_releases(ctx, deferred);
        let sb = new_stateblock(ctx, b, Type);
        ctx.memory.write::<u32>(ppSB, sb);
        S_OK
    }

    /// HRESULT ()
    #[win32_derive::dllexport(nolock)]
    pub fn BeginStateBlock(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DDevice9::BeginStateBlock");
        if super::tracing() {
            log::info!("trace IDirect3DDevice9::BeginStateBlock {this:#x}");
        }
        // Wine: d3d9_device_BeginStateBlock: D3DERR_INVALIDCALL while already recording.
        let mut st = lock();
        if st.recording.is_some() {
            return D3DERR_INVALIDCALL;
        }
        st.recording = Some(Box::new(StateBlock::recording()));
        S_OK
    }

    /// HRESULT (IDirect3DStateBlock9** ppSB)
    #[win32_derive::dllexport(nolock)]
    pub fn EndStateBlock(ctx: &mut Context, _this: u32, ppSB: u32) -> u32 {
        note("IDirect3DDevice9::EndStateBlock");
        if super::tracing() {
            log::info!("trace IDirect3DDevice9::EndStateBlock ppSB={:#x}", ppSB);
        }
        // Wine: d3d9_device_EndStateBlock: D3DERR_INVALIDCALL when not recording.
        let Some(b) = lock().recording.take() else {
            return D3DERR_INVALIDCALL;
        };
        let sb = new_stateblock(ctx, *b, 0);
        ctx.memory.write::<u32>(ppSB, sb);
        S_OK
    }

    /// HRESULT (const D3DCLIPSTATUS9 *clip_status)
    #[win32_derive::dllexport(nolock)]
    pub fn SetClipStatus(_ctx: &mut Context, _this: u32, clip_status: u32) -> u32 {
        note("IDirect3DDevice9::SetClipStatus");
        if super::tracing() {
            log::info!("trace IDirect3DDevice9::SetClipStatus clip_status={clip_status:#x}");
        }
        // Wine: dlls/wined3d/device.c wined3d_device_set_clip_status (a FIXME stub: null is
        // D3DERR_INVALIDCALL, anything else D3D_OK and ignored).
        if clip_status == 0 {
            return D3DERR_INVALIDCALL;
        }
        crate::faked::faked!(
            "d3d9",
            "SetClipStatus: clip status ignored (a stub, as Wine)"
        );
        S_OK
    }

    /// HRESULT (D3DCLIPSTATUS9* pClipStatus)
    #[win32_derive::dllexport(nolock)]
    pub fn GetClipStatus(_ctx: &mut Context, _this: u32, pClipStatus: u32) -> u32 {
        note("IDirect3DDevice9::GetClipStatus");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::GetClipStatus pClipStatus={:#x}",
                pClipStatus
            );
        }
        // Wine: dlls/wined3d/device.c wined3d_device_get_clip_status (a FIXME stub: null is
        // D3DERR_INVALIDCALL, else D3D_OK with the structure untouched), as here.
        if pClipStatus == 0 {
            return D3DERR_INVALIDCALL;
        }
        crate::faked::faked!(
            "d3d9",
            "GetClipStatus: D3DCLIPSTATUS9 left untouched (a stub, as Wine)"
        );
        S_OK
    }

    // provenance: wine-informed dlls/d3d9/device.c d3d9_device_GetTexture
    /// HRESULT (DWORD Stage; IDirect3DBaseTexture9** ppTexture)
    #[win32_derive::dllexport(nolock)]
    pub fn GetTexture(ctx: &mut Context, _this: u32, Stage: u32, ppTexture: u32) -> u32 {
        note("IDirect3DDevice9::GetTexture");
        // Wine: dlls/d3d9/device.c d3d9_device_GetTexture (an invalid stage reads null)
        let mut st = lock();
        let t = sampler_index(Stage)
            .and_then(|i| st.textures.get(&(i as u32)).copied())
            .unwrap_or(0);
        // No texture is a null pointer and success.
        out_ref_locked(ctx, &mut st, ppTexture, t);
        S_OK
    }

    // provenance: wine-informed dlls/d3d9/device.c d3d9_device_SetTexture
    /// HRESULT (DWORD Stage; IDirect3DBaseTexture9* pTexture)
    // Wine: dlls/d3d9/device.c d3d9_device_SetTexture
    #[win32_derive::dllexport(nolock)]
    pub fn SetTexture(ctx: &mut Context, _this: u32, Stage: u32, pTexture: u32) -> u32 {
        note("IDirect3DDevice9::SetTexture");
        if tracing() {
            log::info!("trace SetTexture {Stage} {pTexture:#x}");
        }
        // Wine: dlls/d3d9/device.c d3d9_device_SetTexture (an invalid stage is ignored)
        let Some(i) = sampler_index(Stage) else {
            log::warn!("d3d9: SetTexture: stage {Stage} ignored");
            return S_OK;
        };
        let mut deferred = Deferred::default();
        {
            let mut st = lock();
            let old = match st.recording.as_mut() {
                Some(b) => b.record_texture(i, pTexture),
                None => st.textures.insert(i as u32, pTexture).unwrap_or(0),
            };
            rebind_locked(ctx, &mut st, old, pTexture, &mut deferred);
        }
        drain_com_releases(ctx, deferred);
        S_OK
    }

    /// HRESULT (DWORD Stage; D3DTEXTURESTAGESTATETYPE Type; DWORD* pValue)
    // Wine: dlls/d3d9/device.c d3d9_device_GetTextureStageState
    #[win32_derive::dllexport(nolock)]
    pub fn GetTextureStageState(
        ctx: &mut Context,
        _this: u32,
        Stage: u32,
        Type: u32,
        pValue: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetTextureStageState");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::GetTextureStageState Stage={:#x} Type={:#x} pValue={:#x}",
                Stage,
                Type,
                pValue
            );
        }
        let v = lock()
            .stage_states
            .get(Stage as usize)
            .and_then(|t| t.get(Type as usize))
            .copied()
            .unwrap_or(0);
        ctx.memory.write::<u32>(pValue, v);
        S_OK
    }

    /// HRESULT (DWORD Stage; D3DTEXTURESTAGESTATETYPE Type; DWORD Value)
    // Wine: dlls/d3d9/device.c d3d9_device_SetTextureStageState
    #[win32_derive::dllexport(nolock)]
    pub fn SetTextureStageState(
        _ctx: &mut Context,
        _this: u32,
        Stage: u32,
        Type: u32,
        Value: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetTextureStageState");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::SetTextureStageState Stage={:#x} Type={:#x} Value={:#x}",
                Stage,
                Type,
                Value
            );
        }
        if tracing() {
            log::info!("trace SetTextureStageState {Stage} {Type} {Value:#x}");
        }
        let mut st = lock();
        if let Some(b) = st.recording.as_mut() {
            b.record_stage_state(Stage, Type, Value);
            return S_OK;
        }
        if let Some(v) = st
            .stage_states
            .get_mut(Stage as usize)
            .and_then(|t| t.get_mut(Type as usize))
        {
            *v = Value;
        }
        S_OK
    }

    // provenance: wine-informed dlls/d3d9/device.c d3d9_device_GetSamplerState
    /// HRESULT (DWORD Sampler; D3DSAMPLERSTATETYPE Type; DWORD* pValue)
    #[win32_derive::dllexport(nolock)]
    pub fn GetSamplerState(
        ctx: &mut Context,
        _this: u32,
        Sampler: u32,
        Type: u32,
        pValue: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetSamplerState");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::GetSamplerState Sampler={:#x} Type={:#x} pValue={:#x}",
                Sampler,
                Type,
                pValue
            );
        }
        // Wine: dlls/d3d9/device.c d3d9_device_GetSamplerState (an invalid sampler reads 0)
        let v = lock()
            .sampler_states
            .get(sampler_index(Sampler).unwrap_or(usize::MAX))
            .and_then(|t| t.get(Type as usize))
            .copied()
            .unwrap_or(0);
        ctx.memory.write::<u32>(pValue, v);
        S_OK
    }

    // provenance: wine-informed dlls/wined3d/stateblock.c wined3d_stateblock_set_sampler_state
    /// HRESULT (DWORD Sampler; D3DSAMPLERSTATETYPE Type; DWORD Value)
    // Wine: dlls/d3d9/device.c d3d9_device_SetSamplerState
    #[win32_derive::dllexport(nolock)]
    pub fn SetSamplerState(
        _ctx: &mut Context,
        _this: u32,
        Sampler: u32,
        Type: u32,
        Value: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetSamplerState");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::SetSamplerState Sampler={:#x} Type={:#x} Value={:#x}",
                Sampler,
                Type,
                Value
            );
        }
        // Wine: dlls/wined3d/stateblock.c wined3d_stateblock_set_sampler_state (an invalid
        // sampler is ignored)
        let Some(i) = sampler_index(Sampler) else {
            return S_OK;
        };
        let mut st = lock();
        if let Some(b) = st.recording.as_mut() {
            b.record_sampler_state(i, Type, Value);
            return S_OK;
        }
        if let Some(v) = st
            .sampler_states
            .get_mut(i)
            .and_then(|t| t.get_mut(Type as usize))
        {
            *v = Value;
        }
        S_OK
    }

    /// HRESULT (DWORD* pNumPasses): as Wine's, D3DERR_UNSUPPORTEDTEXTUREFILTER while any
    /// sampler's MINFILTER or MAGFILTER is D3DTEXF_NONE, D3DERR_CONFLICTINGRENDERSTATE when depth
    /// or stencil is on and the depth-stencil surface is smaller than render target 0; else one
    /// pass. A failure leaves *pNumPasses as it was (Wine's test_filter checks both). E_FAIL for
    /// a bound texture that can't be filtered with a filter other than point.
    // provenance: wine-informed dlls/wined3d/device.c wined3d_device_validate_device
    // Wine: dlls/wined3d/device.c wined3d_device_validate_device (d3d9/device.c
    // d3d9_device_ValidateDevice); checks: dlls/d3d9/tests/device.c test_filter.
    #[win32_derive::dllexport(nolock)]
    pub fn ValidateDevice(ctx: &mut Context, _this: u32, pNumPasses: u32) -> u32 {
        const D3DERR_UNSUPPORTEDTEXTUREFILTER: u32 = 0x8876_0822;
        const D3DERR_CONFLICTINGRENDERSTATE: u32 = 0x8876_0821;
        const D3DTEXF_NONE: u32 = 0;
        const D3DSAMP_MAGFILTER: usize = 5;
        const D3DSAMP_MINFILTER: usize = 6;
        note("IDirect3DDevice9::ValidateDevice");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::ValidateDevice pNumPasses={:#x}",
                pNumPasses
            );
        }
        let st = lock();
        if st.sampler_states.iter().any(|t| {
            t.get(D3DSAMP_MINFILTER) == Some(&D3DTEXF_NONE)
                || t.get(D3DSAMP_MAGFILTER) == Some(&D3DTEXF_NONE)
        }) {
            return D3DERR_UNSUPPORTEDTEXTUREFILTER;
        }
        // A bound texture whose format is sampled but can't be filtered (format_caps: texture
        // without filter, A32B32G32R32F on the GL backend) samples with point filters only:
        // E_FAIL otherwise (Wine: wined3d_device_validate_device, after the D3DTEXF_NONE checks,
        // sampler by sampler; here those come first for every sampler). Formats format_caps
        // doesn't describe (depth textures such as D24S8 or INTZ for shadow maps) aren't refused.
        const E_FAIL: u32 = 0x8000_4005;
        const D3DTEXF_POINT: u32 = 1;
        const D3DSAMP_MIPFILTER: usize = 7;
        let webgpu = backend::webgpu();
        for (&stage, &tex) in st.textures.iter() {
            let Some(o) = st.objects.get(&tex) else {
                continue;
            };
            let unfilterable =
                format_caps(o.format, webgpu).is_some_and(|c| c.texture && !c.filter);
            if !unfilterable {
                continue;
            }
            let Some(t) = sampler_index(stage).and_then(|i| st.sampler_states.get(i)) else {
                continue;
            };
            let f = |i: usize| t.get(i).copied().unwrap_or(D3DTEXF_POINT);
            if f(D3DSAMP_MAGFILTER) != D3DTEXF_POINT
                || f(D3DSAMP_MINFILTER) != D3DTEXF_POINT
                || !matches!(f(D3DSAMP_MIPFILTER), D3DTEXF_NONE | D3DTEXF_POINT)
            {
                return E_FAIL;
            }
        }
        let rs = |i: usize| st.render_states.get(i).copied().unwrap_or(0);
        // D3DRS_ZENABLE 7, D3DRS_ZWRITEENABLE 14, D3DRS_STENCILENABLE 52.
        if rs(7) != 0 || rs(14) != 0 || rs(52) != 0 {
            let size = |h: u32| st.objects.get(&h).map(|o| (o.width, o.height));
            if let (Some((dw, dh)), Some((rw, rh))) =
                (size(st.depth_stencil), size(st.render_targets[0]))
                && (dw < rw || dh < rh)
            {
                return D3DERR_CONFLICTINGRENDERSTATE;
            }
        }
        drop(st);
        if pNumPasses != 0 {
            ctx.memory.write::<u32>(pNumPasses, 1);
        }
        S_OK
    }

    /// HRESULT (UINT palette_idx; const PALETTEENTRY *entries)
    // Wine: dlls/d3d9/device.c d3d9_device_SetPaletteEntries
    #[win32_derive::dllexport(nolock)]
    pub fn SetPaletteEntries(ctx: &mut Context, _this: u32, palette_idx: u32, entries: u32) -> u32 {
        note("IDirect3DDevice9::SetPaletteEntries");
        let e: [[u8; 4]; 256] = ctx.memory.read(entries);
        // Windows: without D3DPTEXTURECAPS_ALPHAPALETTE (not in device_caps' TextureCaps) a
        // palette's peFlags must all be 0xff, D3DERR_INVALIDCALL otherwise (Wine:
        // dlls/d3d9/tests/device.c test_set_palette; Wine's d3d9_device_SetPaletteEntries
        // accepts any, a todo there).
        if e.iter().any(|p| p[3] != 0xff) {
            log::warn!(
                "d3d9: SetPaletteEntries({palette_idx}): peFlags other than 0xff without D3DPTEXTURECAPS_ALPHAPALETTE, D3DERR_INVALIDCALL"
            );
            return D3DERR_INVALIDCALL;
        }
        let mut st = lock();
        st.palettes.insert(palette_idx, e);
        let next_ver = st
            .palette_versions
            .get(&palette_idx)
            .copied()
            .unwrap_or(0)
            .wrapping_add(1)
            .max(1);
        st.palette_versions.insert(palette_idx, next_ver);
        if st.current_palette == palette_idx {
            backend::set_palette(&e);
        }
        S_OK
    }

    /// HRESULT (UINT PaletteNumber; PALETTEENTRY* pEntries)
    // Wine: dlls/d3d9/device.c d3d9_device_GetPaletteEntries (a FIXME stub: D3DERR_INVALIDCALL)
    #[win32_derive::dllexport(nolock)]
    pub fn GetPaletteEntries(
        _ctx: &mut Context,
        _this: u32,
        _PaletteNumber: u32,
        _pEntries: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetPaletteEntries");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::GetPaletteEntries PaletteNumber={:#x} pEntries={:#x}",
                _PaletteNumber,
                _pEntries
            );
        }
        crate::faked::faked!(
            "d3d9",
            "GetPaletteEntries: D3DERR_INVALIDCALL, unimplemented (as Wine)"
        );
        D3DERR_INVALIDCALL
    }

    /// HRESULT (UINT PaletteNumber)
    // Wine: dlls/d3d9/device.c d3d9_device_SetCurrentTexturePalette
    #[win32_derive::dllexport(nolock)]
    pub fn SetCurrentTexturePalette(_ctx: &mut Context, _this: u32, PaletteNumber: u32) -> u32 {
        note("IDirect3DDevice9::SetCurrentTexturePalette");
        let mut st = lock();
        if st.current_palette == PaletteNumber {
            return S_OK;
        }
        st.current_palette = PaletteNumber;
        if let Some(e) = st.palettes.get(&PaletteNumber) {
            backend::set_palette(e);
        }
        S_OK
    }

    /// HRESULT (UINT *PaletteNumber)
    // Wine: dlls/d3d9/device.c d3d9_device_GetCurrentTexturePalette (a FIXME stub: D3DERR_INVALIDCALL)
    #[win32_derive::dllexport(nolock)]
    pub fn GetCurrentTexturePalette(_ctx: &mut Context, _this: u32, _PaletteNumber: u32) -> u32 {
        note("IDirect3DDevice9::GetCurrentTexturePalette");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::GetCurrentTexturePalette PaletteNumber={:#x}",
                _PaletteNumber
            );
        }
        crate::faked::faked!(
            "d3d9",
            "GetCurrentTexturePalette: D3DERR_INVALIDCALL, unimplemented (as Wine)"
        );
        D3DERR_INVALIDCALL
    }

    /// HRESULT (const RECT *rect)
    // Wine: dlls/d3d9/device.c d3d9_device_SetScissorRect
    #[win32_derive::dllexport(nolock)]
    pub fn SetScissorRect(ctx: &mut Context, _this: u32, rect: u32) -> u32 {
        note("IDirect3DDevice9::SetScissorRect");
        let r: [i32; 4] = ctx.memory.read(rect);
        let mut st = lock();
        match st.recording.as_mut() {
            Some(b) => b.record_scissor(r),
            None => st.scissor = r,
        }
        S_OK
    }

    /// HRESULT (RECT* pRect)
    // Wine: dlls/d3d9/device.c d3d9_device_GetScissorRect
    #[win32_derive::dllexport(nolock)]
    pub fn GetScissorRect(ctx: &mut Context, _this: u32, pRect: u32) -> u32 {
        note("IDirect3DDevice9::GetScissorRect");
        let r = lock().scissor;
        ctx.memory.write::<[i32; 4]>(pRect, r);
        S_OK
    }

    /// HRESULT (BOOL bSoftware)
    #[win32_derive::dllexport(nolock)]
    pub fn SetSoftwareVertexProcessing(_ctx: &mut Context, _this: u32, bSoftware: u32) -> u32 {
        note("IDirect3DDevice9::SetSoftwareVertexProcessing");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::SetSoftwareVertexProcessing bSoftware={:#x}",
                bSoftware
            );
        }
        // Wine: dlls/d3d9/device.c d3d9_device_SetSoftwareVertexProcessing: stored, D3D_OK;
        // wined3d_device_set_software_vertex_processing FIXMEs it as a stub. Here too vertices
        // are processed as before (no software-only constant range: SetVertexShaderConstantF
        // still refuses registers past 255).
        if bSoftware != 0 {
            crate::faked::faked!(
                "d3d9",
                "SetSoftwareVertexProcessing(TRUE): stored, vertex processing unchanged (as Wine's stub)"
            );
        }
        lock().software_vp = bSoftware != 0;
        S_OK
    }

    /// BOOL ()
    #[win32_derive::dllexport(nolock)]
    pub fn GetSoftwareVertexProcessing(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DDevice9::GetSoftwareVertexProcessing");
        if super::tracing() {
            log::info!("trace IDirect3DDevice9::GetSoftwareVertexProcessing ");
        }
        // Wine: dlls/d3d9/device.c d3d9_device_GetSoftwareVertexProcessing.
        u32::from(lock().software_vp)
    }

    /// HRESULT (float nSegments)
    #[win32_derive::dllexport(nolock)]
    pub fn SetNPatchMode(_ctx: &mut Context, _this: u32, nSegments: f32) -> u32 {
        note("IDirect3DDevice9::SetNPatchMode");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::SetNPatchMode nSegments={:?}",
                nSegments
            );
        }
        // Wine: dlls/wined3d/device.c wined3d_device_set_npatch_mode: accepted, not tessellated.
        if nSegments != 0.0 {
            crate::faked::faked!(
                "d3d9",
                "SetNPatchMode: N-patches aren't tessellated (as Wine's stub)"
            );
        }
        S_OK
    }

    /// float ()
    #[win32_derive::dllexport(nolock)]
    pub fn GetNPatchMode(_ctx: &mut Context, _this: u32) -> f32 {
        note("IDirect3DDevice9::GetNPatchMode");
        if super::tracing() {
            log::info!("trace IDirect3DDevice9::GetNPatchMode ");
        }
        // A float, returned in ST0 (it was 0 in EAX, leaving the FPU stack short).
        // Wine: dlls/wined3d/device.c wined3d_device_get_npatch_mode: always 0.0.
        0.0
    }

    /// Whether no vertex declaration (or FVF) is currently bound on the device.
    // Wine: dlls/d3d9/device.c d3d9_device_DrawPrimitive*
    fn missing_vdecl(st: &State) -> bool {
        if st.use_decl {
            st.vertex_declaration == 0
        } else {
            st.fvf == 0 && st.vertex_declaration == 0
        }
    }

    /// Clear stream 0's vertex buffer and offset. On a succeeded UP draw, Direct3D also zeroes
    /// stream 0's stride; on a failed UP draw (missing vdecl), stride is preserved
    /// (Wine: dlls/d3d9/tests/device.c test_null_stream_source).
    fn clear_stream0_vb(st: &mut State, clear_stride: bool) -> u32 {
        if let Some(s) = st.streams.get_mut(&0) {
            let old = s.0;
            s.0 = 0;
            s.1 = 0;
            if clear_stride {
                s.2 = 0;
            }
            old
        } else {
            0
        }
    }

    fn record_draw(st: &mut State) {
        st.draws = st.draws.saturating_add(1);
        let ds = st.depth_stencil;
        if ds != 0
            && st.objects.get(&ds).is_some_and(|o| !o.depth_gpu_dirty)
            && let Some(o) = st.objects.get_mut(&ds)
        {
            o.depth_gpu_dirty = true;
        }
        // Synthetic occlusion sample estimate (real GPU occlusion queries are tracked as a
        // separate ticket).
        let (w, h) = if st.viewport[2] != 0 && st.viewport[3] != 0 {
            (st.viewport[2], st.viewport[3])
        } else if let Some(rt) = st.objects.get(&st.render_targets[0]) {
            (rt.width, rt.height)
        } else {
            DESKTOP
        };
        st.draw_samples = st
            .draw_samples
            .saturating_add(u64::from(w).saturating_mul(u64::from(h)));
    }

    /// Validate shader stage, version, and constant register bounds for CreateVertexShader and
    /// CreatePixelShader.
    // Wine: dlls/wined3d/shader.c shader_set_limits, dlls/d3d9/tests/device.c test_shader_version
    fn validate_shader_blob(blob: &[u8], expected: shader::Stage) -> bool {
        let tokens = shader::tokens(blob);
        let Some(&vt) = tokens.first() else {
            return false;
        };
        let stage = match vt >> 16 {
            0xfffe => shader::Stage::Vertex,
            0xffff => shader::Stage::Pixel,
            _ => return false,
        };
        if stage != expected {
            return false;
        }
        let major = ((vt >> 8) & 0xff) as u8;
        let minor = (vt & 0xff) as u8;
        let version_ok = match expected {
            shader::Stage::Vertex => matches!((major, minor), (1, 0..=1) | (2, 0..=1) | (3, 0)),
            shader::Stage::Pixel => matches!((major, minor), (1, 0..=4) | (2, 0..=1) | (3, 0)),
        };
        if !version_ok {
            return false;
        }
        let swvp = lock().creation[3] & (0x20 | 0x80) != 0;
        let (max_f, max_i, max_b): (u16, u16, u16) = match expected {
            shader::Stage::Vertex => (if swvp { 8192 } else { 256 }, 16, 16),
            shader::Stage::Pixel => match (major, minor) {
                (1, _) => (8, 0, 0),
                (2, 0) => (32, 0, 0),
                (2, _) => (32, 16, 16),
                _ => (224, 16, 16),
            },
        };
        if let Ok(parsed) = shader::parse(&tokens) {
            for ins in &parsed.ins {
                let regs = ins
                    .dst
                    .iter()
                    .map(|d| &d.reg)
                    .chain(ins.src.iter().map(|s| &s.reg));
                for r in regs {
                    let f_idx = match r.ty {
                        shader::reg::CONST => Some(r.num),
                        shader::reg::CONST2 => Some(r.num.saturating_add(2048)),
                        shader::reg::CONST3 => Some(r.num.saturating_add(4096)),
                        shader::reg::CONST4 => Some(r.num.saturating_add(6144)),
                        _ => None,
                    };
                    if let Some(idx) = f_idx
                        && idx >= max_f
                    {
                        return false;
                    }
                    if r.ty == shader::reg::CONSTINT && r.num >= max_i {
                        return false;
                    }
                    if r.ty == shader::reg::CONSTBOOL && r.num >= max_b {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// HRESULT (D3DPRIMITIVETYPE PrimitiveType; UINT StartVertex; UINT PrimitiveCount)
    // provenance: wine-informed dlls/d3d9/device.c d3d9_device_DrawPrimitive
    // Wine: dlls/d3d9/device.c d3d9_device_DrawPrimitive (d3d9_generate_auto_mipmaps)
    #[win32_derive::dllexport(nolock)]
    pub fn DrawPrimitive(
        ctx: &mut Context,
        _this: u32,
        PrimitiveType: u32,
        StartVertex: u32,
        PrimitiveCount: u32,
    ) -> u32 {
        note("IDirect3DDevice9::DrawPrimitive");
        if flat_count_refused(PrimitiveCount) {
            return D3DERR_INVALIDCALL;
        }
        if tracing() {
            log::info!("trace DrawPrimitive {PrimitiveType} {StartVertex} {PrimitiveCount}");
        }
        let mut st = lock();
        if missing_vdecl(&st) {
            return D3DERR_INVALIDCALL;
        }
        record_draw(&mut st);
        let d = backend::Draw {
            prim: PrimitiveType,
            count: PrimitiveCount,
            start: StartVertex as i32,
            indexed: None,
            up: None,
            up_indices: None,
        };
        gen_auto_mipmaps(ctx, &mut st);
        backend::draw(ctx, &mut st, &d);
        flag_autogen_rts(&mut st);
        let rt = st.render_targets[0];
        backend::dump_surface(ctx, &mut st, rt, "draw");
        S_OK
    }

    /// HRESULT (D3DPRIMITIVETYPE; INT BaseVertexIndex; UINT MinVertexIndex; UINT NumVertices; UINT startIndex; UINT primCount)
    // provenance: wine-informed dlls/d3d9/device.c d3d9_device_DrawIndexedPrimitive
    // Wine: dlls/d3d9/device.c d3d9_device_DrawIndexedPrimitive (d3d9_generate_auto_mipmaps)
    #[win32_derive::dllexport(nolock)]
    pub fn DrawIndexedPrimitive(
        ctx: &mut Context,
        _this: u32,
        PrimitiveType: u32,
        BaseVertexIndex: u32,
        MinVertexIndex: u32,
        NumVertices: u32,
        startIndex: u32,
        primCount: u32,
    ) -> u32 {
        note("IDirect3DDevice9::DrawIndexedPrimitive");
        if flat_count_refused(primCount) {
            return D3DERR_INVALIDCALL;
        }
        let mut st = lock();
        if missing_vdecl(&st) {
            return D3DERR_INVALIDCALL;
        }
        // Wine: dlls/d3d9/tests/device.c test_null_stream_source: with a valid vertex declaration
        // and a NULL index buffer, DrawIndexedPrimitive succeeds as a no-op on Windows.
        if st.indices == 0 {
            return S_OK;
        }
        record_draw(&mut st);
        let d = backend::Draw {
            prim: PrimitiveType,
            count: primCount,
            start: BaseVertexIndex as i32,
            indexed: Some((startIndex, MinVertexIndex, NumVertices)),
            up: None,
            up_indices: None,
        };
        gen_auto_mipmaps(ctx, &mut st);
        backend::draw(ctx, &mut st, &d);
        flag_autogen_rts(&mut st);
        let rt = st.render_targets[0];
        backend::dump_surface(ctx, &mut st, rt, "draw");
        S_OK
    }

    /// HRESULT (D3DPRIMITIVETYPE primitive_type; UINT primitive_count; const void *data; UINT stride)
    // provenance: wine-informed dlls/d3d9/device.c d3d9_device_DrawPrimitiveUP
    // Wine: dlls/d3d9/device.c d3d9_device_DrawPrimitiveUP (d3d9_generate_auto_mipmaps)
    #[win32_derive::dllexport(nolock)]
    pub fn DrawPrimitiveUP(
        ctx: &mut Context,
        _this: u32,
        primitive_type: u32,
        primitive_count: u32,
        data: u32,
        stride: u32,
    ) -> u32 {
        note("IDirect3DDevice9::DrawPrimitiveUP");
        if flat_count_refused(primitive_count) {
            return D3DERR_INVALIDCALL;
        }
        let mut st = lock();
        if missing_vdecl(&st) {
            let mut deferred = Deferred::default();
            let old = clear_stream0_vb(&mut st, false);
            rebind_locked(ctx, &mut st, old, 0, &mut deferred);
            drop(st);
            drain_com_releases(ctx, deferred);
            return D3DERR_INVALIDCALL;
        }
        record_draw(&mut st);
        let d = backend::Draw {
            prim: primitive_type,
            count: primitive_count,
            start: 0,
            indexed: None,
            up: Some((data, stride)),
            up_indices: None,
        };
        gen_auto_mipmaps(ctx, &mut st);
        backend::draw(ctx, &mut st, &d);
        flag_autogen_rts(&mut st);
        let rt = st.render_targets[0];
        backend::dump_surface(ctx, &mut st, rt, "draw");
        // On a succeeded UP draw, Direct3D unbinds stream 0's VB and zeroes its offset & stride.
        let mut deferred = Deferred::default();
        let old = clear_stream0_vb(&mut st, true);
        rebind_locked(ctx, &mut st, old, 0, &mut deferred);
        drop(st);
        drain_com_releases(ctx, deferred);
        S_OK
    }

    /// HRESULT (D3DPRIMITIVETYPE primitive_type; UINT min_vertex_idx; UINT vertex_count; UINT primitive_count; const void *index_data; D3DFORMAT index_format; const void *data; UINT stride)
    // provenance: wine-informed dlls/d3d9/device.c d3d9_device_DrawIndexedPrimitiveUP
    // Wine: dlls/d3d9/device.c d3d9_device_DrawIndexedPrimitiveUP (d3d9_generate_auto_mipmaps)
    #[win32_derive::dllexport(nolock)]
    pub fn DrawIndexedPrimitiveUP(
        ctx: &mut Context,
        _this: u32,
        primitive_type: u32,
        min_vertex_idx: u32,
        vertex_count: u32,
        primitive_count: u32,
        index_data: u32,
        index_format: u32,
        data: u32,
        stride: u32,
    ) -> u32 {
        note("IDirect3DDevice9::DrawIndexedPrimitiveUP");
        if flat_count_refused(primitive_count) {
            return D3DERR_INVALIDCALL;
        }
        let mut st = lock();
        if missing_vdecl(&st) {
            let mut deferred = Deferred::default();
            let old = [
                clear_stream0_vb(&mut st, false),
                std::mem::take(&mut st.indices),
            ];
            for o in old {
                rebind_locked(ctx, &mut st, o, 0, &mut deferred);
            }
            drop(st);
            drain_com_releases(ctx, deferred);
            return D3DERR_INVALIDCALL;
        }
        record_draw(&mut st);
        let d = backend::Draw {
            prim: primitive_type,
            count: primitive_count,
            start: 0,
            indexed: Some((0, min_vertex_idx, vertex_count)),
            up: Some((data, stride)),
            up_indices: Some((index_data, index_format)),
        };
        gen_auto_mipmaps(ctx, &mut st);
        backend::draw(ctx, &mut st, &d);
        flag_autogen_rts(&mut st);
        let rt = st.render_targets[0];
        backend::dump_surface(ctx, &mut st, rt, "draw");
        let mut deferred = Deferred::default();
        let old = [
            clear_stream0_vb(&mut st, true),
            std::mem::take(&mut st.indices),
        ];
        for o in old {
            rebind_locked(ctx, &mut st, o, 0, &mut deferred);
        }
        drop(st);
        drain_com_releases(ctx, deferred);
        S_OK
    }

    /// HRESULT (UINT SrcStartIndex; UINT DestIndex; UINT VertexCount; IDirect3DVertexBuffer9* pDestBuffer; IDirect3DVertexDeclaration9* pVertexDecl; DWORD Flags)
    // Wine: dlls/d3d9/device.c d3d9_device_ProcessVertices, dlls/wined3d/device.c
    // wined3d_device_process_vertices / process_vertices_strided
    #[win32_derive::dllexport(nolock)]
    pub fn ProcessVertices(
        ctx: &mut Context,
        _this: u32,
        SrcStartIndex: u32,
        DestIndex: u32,
        VertexCount: u32,
        pDestBuffer: u32,
        pVertexDecl: u32,
        Flags: u32,
    ) -> u32 {
        note("IDirect3DDevice9::ProcessVertices");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::ProcessVertices SrcStartIndex={:#x} DestIndex={:#x} VertexCount={:#x} pDestBuffer={:#x} pVertexDecl={:#x} Flags={:#x}",
                SrcStartIndex,
                DestIndex,
                VertexCount,
                pDestBuffer,
                pVertexDecl,
                Flags
            );
        }
        process_vertices(
            ctx,
            SrcStartIndex,
            DestIndex,
            VertexCount,
            pDestBuffer,
            pVertexDecl,
            Flags,
        )
    }

    /// HRESULT (const D3DVERTEXELEMENT9 *elements; IDirect3DVertexDeclaration9 **declaration)
    #[win32_derive::dllexport(nolock)]
    pub fn CreateVertexDeclaration(
        ctx: &mut Context,
        _this: u32,
        elements: u32,
        declaration: u32,
    ) -> u32 {
        note("IDirect3DDevice9::CreateVertexDeclaration");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::CreateVertexDeclaration elements={:#x} declaration={:#x}",
                elements,
                declaration
            );
        }
        let blob = read_decl(ctx, elements);
        // A type past D3DDECLTYPE_UNUSED (17), UNUSED on a real stream (below 16; the
        // tessellation pseudo streams are skipped), or a non-DWORD-aligned offset is E_FAIL
        // (Wine: d3d9/vertexdeclaration.c convert_to_wined3d_declaration,
        // wined3d/vertexdeclaration.c vertexdeclaration_init; tests/device.c
        // test_vertex_declaration_alignment).
        let refused = blob
            .chunks_exact(8)
            .take_while(|e| !matches!(e, [0xff, 0, ..]))
            .any(|e| match *e {
                [s0, s1, o0, o1, ty, ..] => {
                    let stream = u16::from_le_bytes([s0, s1]);
                    let offset = u16::from_le_bytes([o0, o1]);
                    ty > 17 || (ty == 17 && stream < 16) || (ty != 17 && offset & 3 != 0)
                }
                _ => false,
            });
        if refused {
            const E_FAIL: u32 = 0x8000_4005;
            return E_FAIL;
        }
        let d = create(
            ctx,
            Kind::VertexDeclaration,
            Object {
                blob,
                ..Default::default()
            },
        );
        ctx.memory.write::<u32>(declaration, d);
        S_OK
    }

    /// HRESULT (IDirect3DVertexDeclaration9* pDecl)
    // Wine: dlls/d3d9/device.c d3d9_device_SetVertexDeclaration
    #[win32_derive::dllexport(nolock)]
    pub fn SetVertexDeclaration(ctx: &mut Context, _this: u32, pDecl: u32) -> u32 {
        note("IDirect3DDevice9::SetVertexDeclaration");
        let mut deferred = Deferred::default();
        {
            let mut st = lock();
            let old = match st.recording.as_mut() {
                // (The FVF stays, as the device's: SetFVF's and this make one binding in Wine.)
                Some(b) => b.record_vdecl((pDecl, b.v.vdecl.1, true)),
                None => {
                    st.use_decl = true;
                    std::mem::replace(&mut st.vertex_declaration, pDecl)
                }
            };
            rebind_decl_locked(ctx, &mut st, old, pDecl, &mut deferred);
        }
        drain_com_releases(ctx, deferred);
        S_OK
    }

    /// HRESULT (IDirect3DVertexDeclaration9** ppDecl)
    // Wine: dlls/d3d9/device.c d3d9_device_GetVertexDeclaration
    #[win32_derive::dllexport(nolock)]
    pub fn GetVertexDeclaration(ctx: &mut Context, _this: u32, ppDecl: u32) -> u32 {
        note("IDirect3DDevice9::GetVertexDeclaration");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::GetVertexDeclaration ppDecl={:#x}",
                ppDecl
            );
        }
        let mut st = lock();
        let d = st.vertex_declaration;
        out_ref_locked(ctx, &mut st, ppDecl, d);
        S_OK
    }

    /// HRESULT (DWORD FVF)
    ///
    /// Binds the FVF's declaration as well (GetVertexDeclaration returns it), one shared per
    /// FVF; FVF 0 changes nothing. Draws still read the layout from the FVF (`use_decl`).
    // Wine: dlls/d3d9/device.c d3d9_device_SetFVF
    #[win32_derive::dllexport(nolock)]
    pub fn SetFVF(ctx: &mut Context, _this: u32, FVF: u32) -> u32 {
        note("IDirect3DDevice9::SetFVF");
        if tracing() {
            log::info!("trace SetFVF {FVF:#x}");
        }
        // Wine: d3d9_device_SetFVF: FVF 0 is "not a valid FVF", D3D_OK and nothing bound.
        if FVF == 0 {
            return S_OK;
        }
        super::set_fvf(ctx, FVF)
    }

    /// HRESULT (DWORD* pFVF)
    #[win32_derive::dllexport(nolock)]
    pub fn GetFVF(ctx: &mut Context, _this: u32, pFVF: u32) -> u32 {
        note("IDirect3DDevice9::GetFVF");
        if super::tracing() {
            log::info!("trace IDirect3DDevice9::GetFVF pFVF={:#x}", pFVF);
        }
        // Wine: dlls/d3d9/device.c d3d9_device_GetFVF: the bound declaration's FVF, 0 for one
        // the program created or none; except that Windows maps a program's declaration of a
        // lone position to its FVF (Wine's device.c test_fvf_decl_conversion, the todo_wine
        // rows: POSITION FLOAT3 is D3DFVF_XYZ, POSITIONT FLOAT4 D3DFVF_XYZRHW).
        let f = {
            let st = lock();
            let d = st.vertex_declaration;
            fvf_of_decl(&st, d)
                .or_else(|| st.objects.get(&d).and_then(|o| lone_position_fvf(&o.blob)))
                .unwrap_or(0)
        };
        ctx.memory.write::<u32>(pFVF, f);
        S_OK
    }

    /// HRESULT (const DWORD *byte_code; IDirect3DVertexShader9 **shader)
    #[win32_derive::dllexport(nolock)]
    pub fn CreateVertexShader(ctx: &mut Context, _this: u32, byte_code: u32, shader: u32) -> u32 {
        note("IDirect3DDevice9::CreateVertexShader");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::CreateVertexShader byte_code={:#x} shader={:#x}",
                byte_code,
                shader
            );
        }
        // Wine: d3d9 reads the byte code (wined3d_shader_create_*): one outside the memory
        // faults (guest::bad_pointer, D3DERR_INVALIDCALL).
        let Some(blob) = read_shader(ctx, byte_code) else {
            crate::guest::bad_pointer("IDirect3DDevice9::CreateVertexShader", byte_code);
            return D3DERR_INVALIDCALL;
        };
        log::debug!(
            "d3d9: CreateVertexShader: {} bytes, version {:#x}",
            blob.len(),
            u32::from_le_bytes(blob[..4].try_into().unwrap())
        );
        if !validate_shader_blob(&blob, shader::Stage::Vertex) {
            return D3DERR_INVALIDCALL;
        }
        let dumped = blob.clone();
        let s = create(
            ctx,
            Kind::VertexShader,
            Object {
                blob,
                ..Default::default()
            },
        );
        dump_shader("vs", s, &dumped);
        ctx.memory.write::<u32>(shader, s);
        S_OK
    }

    /// HRESULT (IDirect3DVertexShader9* pShader)
    // Wine: dlls/d3d9/device.c d3d9_device_SetVertexShader
    #[win32_derive::dllexport(nolock)]
    pub fn SetVertexShader(ctx: &mut Context, _this: u32, pShader: u32) -> u32 {
        note("IDirect3DDevice9::SetVertexShader");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::SetVertexShader pShader={:#x}",
                pShader
            );
        }
        let mut deferred = Deferred::default();
        {
            let mut st = lock();
            let old = match st.recording.as_mut() {
                Some(b) => b.record_vs(pShader),
                None => std::mem::replace(&mut st.vertex_shader, pShader),
            };
            rebind_locked(ctx, &mut st, old, pShader, &mut deferred);
        }
        drain_com_releases(ctx, deferred);
        S_OK
    }

    /// HRESULT (IDirect3DVertexShader9** ppShader)
    // Wine: dlls/d3d9/device.c d3d9_device_GetVertexShader
    #[win32_derive::dllexport(nolock)]
    pub fn GetVertexShader(ctx: &mut Context, _this: u32, ppShader: u32) -> u32 {
        note("IDirect3DDevice9::GetVertexShader");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::GetVertexShader ppShader={:#x}",
                ppShader
            );
        }
        let mut st = lock();
        let s = st.vertex_shader;
        out_ref_locked(ctx, &mut st, ppShader, s);
        S_OK
    }

    /// HRESULT (UINT reg_idx; const float *data; UINT count)
    // Wine: dlls/d3d9/device.c d3d9_device_SetVertexShaderConstantF
    #[win32_derive::dllexport(nolock)]
    pub fn SetVertexShaderConstantF(
        ctx: &mut Context,
        _this: u32,
        reg_idx: u32,
        data: u32,
        count: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetVertexShaderConstantF");
        let mut st = lock();
        let len = st.vs_const_f.len() as u32;
        if reg_idx.saturating_add(count) > len {
            return D3DERR_INVALIDCALL;
        }
        if let Some(b) = st.recording.as_mut() {
            let vals: Vec<[f32; 4]> = (0..count)
                .map(|i| ctx.memory.read(data.wrapping_add(i.wrapping_mul(16))))
                .collect();
            b.record_const_f(false, reg_idx as usize, &vals);
            return S_OK;
        }
        for i in 0..count {
            st.vs_const_f[(reg_idx + i) as usize] = ctx.memory.read::<[f32; 4]>(data + 16 * i);
        }
        S_OK
    }

    /// HRESULT (UINT StartRegister; float* pConstantData; UINT Vector4fCount)
    // Wine: dlls/d3d9/device.c d3d9_device_GetVertexShaderConstantF
    #[win32_derive::dllexport(nolock)]
    pub fn GetVertexShaderConstantF(
        ctx: &mut Context,
        _this: u32,
        StartRegister: u32,
        pConstantData: u32,
        Count: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetVertexShaderConstantF");
        let st = lock();
        let len = st.vs_const_f.len() as u32;
        if StartRegister.saturating_add(Count) > len {
            return D3DERR_INVALIDCALL;
        }
        for i in 0..Count {
            ctx.memory.write::<[f32; 4]>(
                pConstantData + 16 * i,
                st.vs_const_f[(StartRegister + i) as usize],
            );
        }
        S_OK
    }

    /// HRESULT (UINT reg_idx; const int *data; UINT count)
    // Wine: dlls/d3d9/device.c d3d9_device_SetVertexShaderConstantI
    #[win32_derive::dllexport(nolock)]
    pub fn SetVertexShaderConstantI(
        ctx: &mut Context,
        _this: u32,
        reg_idx: u32,
        data: u32,
        count: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetVertexShaderConstantI");
        let mut st = lock();
        let len = st.vs_const_i.len() as u32;
        // provenance: wine-informed dlls/wined3d/stateblock.c wined3d_stateblock_set_vs_consts_i
        // Wine: dlls/wined3d/stateblock.c wined3d_stateblock_set_vs_consts_i: NULL or a first
        // register past the end is D3DERR_INVALIDCALL; a count running past the end is clamped.
        if data == 0 || reg_idx >= len {
            return D3DERR_INVALIDCALL;
        }
        let count = count.min(len.saturating_sub(reg_idx));
        if let Some(b) = st.recording.as_mut() {
            let vals: Vec<[i32; 4]> = (0..count)
                .map(|i| ctx.memory.read(data.wrapping_add(i.wrapping_mul(16))))
                .collect();
            b.record_const_i(false, reg_idx as usize, &vals);
            return S_OK;
        }
        for i in 0..count {
            st.vs_const_i[(reg_idx + i) as usize] = ctx.memory.read::<[i32; 4]>(data + 16 * i);
        }
        S_OK
    }

    /// HRESULT (UINT StartRegister; int* pConstantData; UINT Vector4iCount)
    #[win32_derive::dllexport(nolock)]
    pub fn GetVertexShaderConstantI(
        ctx: &mut Context,
        _this: u32,
        StartRegister: u32,
        pConstantData: u32,
        Count: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetVertexShaderConstantI");
        let st = lock();
        let len = st.vs_const_i.len() as u32;
        // provenance: wine-informed dlls/wined3d/stateblock.c wined3d_stateblock_get_vs_consts_i
        // Wine: dlls/wined3d/stateblock.c wined3d_stateblock_get_vs_consts_i: NULL or a first
        // register past the end is D3DERR_INVALIDCALL; a count running past the end is clamped.
        if pConstantData == 0 || StartRegister >= len {
            return D3DERR_INVALIDCALL;
        }
        let Count = Count.min(len.saturating_sub(StartRegister));
        for i in 0..Count {
            ctx.memory.write::<[i32; 4]>(
                pConstantData + 16 * i,
                st.vs_const_i[(StartRegister + i) as usize],
            );
        }
        S_OK
    }

    /// HRESULT (UINT reg_idx; const BOOL *data; UINT count)
    // Wine: dlls/d3d9/device.c d3d9_device_SetVertexShaderConstantB
    #[win32_derive::dllexport(nolock)]
    pub fn SetVertexShaderConstantB(
        ctx: &mut Context,
        _this: u32,
        reg_idx: u32,
        data: u32,
        count: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetVertexShaderConstantB");
        let mut st = lock();
        let len = st.vs_const_b.len() as u32;
        // provenance: wine-informed dlls/wined3d/stateblock.c wined3d_stateblock_set_vs_consts_b
        // Wine: dlls/wined3d/stateblock.c wined3d_stateblock_set_vs_consts_b: NULL or a first
        // register past the end is D3DERR_INVALIDCALL; a count running past the end is clamped.
        if data == 0 || reg_idx >= len {
            return D3DERR_INVALIDCALL;
        }
        let count = count.min(len.saturating_sub(reg_idx));
        if let Some(b) = st.recording.as_mut() {
            let vals: Vec<u32> = (0..count)
                .map(|i| ctx.memory.read(data.wrapping_add(i.wrapping_mul(4))))
                .collect();
            b.record_const_b(false, reg_idx as usize, &vals);
            return S_OK;
        }
        for i in 0..count {
            st.vs_const_b[(reg_idx + i) as usize] = ctx.memory.read::<u32>(data + 4 * i);
        }
        S_OK
    }

    /// HRESULT (UINT StartRegister; BOOL* pConstantData; UINT BoolCount)
    #[win32_derive::dllexport(nolock)]
    pub fn GetVertexShaderConstantB(
        ctx: &mut Context,
        _this: u32,
        StartRegister: u32,
        pConstantData: u32,
        Count: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetVertexShaderConstantB");
        let st = lock();
        let len = st.vs_const_b.len() as u32;
        // provenance: wine-informed dlls/wined3d/stateblock.c wined3d_stateblock_get_vs_consts_b
        // Wine: dlls/wined3d/stateblock.c wined3d_stateblock_get_vs_consts_b: NULL or a first
        // register past the end is D3DERR_INVALIDCALL; a count running past the end is clamped.
        if pConstantData == 0 || StartRegister >= len {
            return D3DERR_INVALIDCALL;
        }
        let Count = Count.min(len.saturating_sub(StartRegister));
        for i in 0..Count {
            ctx.memory.write::<u32>(
                pConstantData + 4 * i,
                st.vs_const_b[(StartRegister + i) as usize],
            );
        }
        S_OK
    }

    /// HRESULT (UINT StreamNumber; IDirect3DVertexBuffer9* pStreamData; UINT OffsetInBytes; UINT Stride)
    #[win32_derive::dllexport(nolock)]
    pub fn SetStreamSource(
        ctx: &mut Context,
        _this: u32,
        StreamNumber: u32,
        pStreamData: u32,
        OffsetInBytes: u32,
        Stride: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetStreamSource");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::SetStreamSource StreamNumber={:#x} pStreamData={:#x} OffsetInBytes={:#x} Stride={:#x}",
                StreamNumber,
                pStreamData,
                OffsetInBytes,
                Stride
            );
        }
        // Wine: dlls/wined3d/stateblock.c wined3d_stateblock_set_stream_source: past
        // WINED3D_MAX_STREAMS, D3DERR_INVALIDCALL, recording or not.
        if StreamNumber as usize >= super::stateblock::STREAMS {
            return D3DERR_INVALIDCALL;
        }
        let mut deferred = Deferred::default();
        {
            let mut st = lock();
            // Wine: dlls/d3d9/device.c d3d9_device_SetStreamSource: unbinding (a NULL buffer) keeps
            // the stream's offset and stride, the caller's are ignored (tests/device.c
            // test_refcount and test_set_stream_source: GetStreamSource after SetStreamSource(NULL,
            // 0, 0) gives the old offset and stride); a stream never set keeps the default 0 and 0.
            let s = if pStreamData == 0 {
                let (_, offset, stride) =
                    st.streams.get(&StreamNumber).copied().unwrap_or_default();
                (0, offset, stride)
            } else {
                (pStreamData, OffsetInBytes, Stride)
            };
            let old = match st.recording.as_mut() {
                Some(b) => match b.record_stream(StreamNumber, s) {
                    Some(old) => old,
                    None => return D3DERR_INVALIDCALL,
                },
                None => st.streams.insert(StreamNumber, s).map_or(0, |s| s.0),
            };
            rebind_locked(ctx, &mut st, old, pStreamData, &mut deferred);
        }
        drain_com_releases(ctx, deferred);
        S_OK
    }

    /// HRESULT (UINT StreamNumber; IDirect3DVertexBuffer9** ppStreamData; UINT* OffsetInBytes; UINT* pStride)
    // Wine: dlls/d3d9/device.c d3d9_device_GetStreamSource
    #[win32_derive::dllexport(nolock)]
    pub fn GetStreamSource(
        ctx: &mut Context,
        _this: u32,
        StreamNumber: u32,
        ppStreamData: u32,
        OffsetInBytes: u32,
        pStride: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetStreamSource");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::GetStreamSource StreamNumber={:#x} ppStreamData={:#x} OffsetInBytes={:#x} pStride={:#x}",
                StreamNumber,
                ppStreamData,
                OffsetInBytes,
                pStride
            );
        }
        let mut st = lock();
        let (vb, offset, stride) = st.streams.get(&StreamNumber).copied().unwrap_or_default();
        out_ref_locked(ctx, &mut st, ppStreamData, vb);
        drop(st);
        ctx.memory.write::<u32>(OffsetInBytes, offset);
        ctx.memory.write::<u32>(pStride, stride);
        S_OK
    }

    /// HRESULT (UINT StreamNumber; UINT Divider)
    #[win32_derive::dllexport(nolock)]
    pub fn SetStreamSourceFreq(
        _ctx: &mut Context,
        _this: u32,
        StreamNumber: u32,
        Divider: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetStreamSourceFreq");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::SetStreamSourceFreq StreamNumber={StreamNumber:#x} Divider={Divider:#x}"
            );
        }
        let Some(v) = stream_freq(StreamNumber, Divider) else {
            return D3DERR_INVALIDCALL;
        };
        let mut st = lock();
        // Wine records it into a state block being recorded (changed.streamFreq); our blocks
        // don't hold stream frequencies: while recording, it's left out (stateblock.rs).
        if st.recording.is_some() {
            crate::faked::faked!(
                kind: "flag",
                "d3d9",
                "SetStreamSourceFreq while recording a state block: not recorded"
            );
            return S_OK;
        }
        if let Some(f) = st.stream_freq.get_mut(StreamNumber as usize) {
            *f = v;
        }
        S_OK
    }

    // provenance: wine-informed dlls/d3d9/device.c d3d9_device_GetStreamSourceFreq
    /// HRESULT (UINT StreamNumber; UINT* Divider)
    #[win32_derive::dllexport(nolock)]
    pub fn GetStreamSourceFreq(
        ctx: &mut Context,
        _this: u32,
        StreamNumber: u32,
        Divider: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetStreamSourceFreq");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::GetStreamSourceFreq StreamNumber={StreamNumber:#x} Divider={Divider:#x}"
            );
        }
        // Wine: dlls/d3d9/device.c d3d9_device_GetStreamSourceFreq (flags | frequency); a
        // stream past MaxStreams, which Wine would read past its array, or a null pointer:
        // D3DERR_INVALIDCALL.
        let Some(&v) = lock().stream_freq.get(StreamNumber as usize) else {
            return D3DERR_INVALIDCALL;
        };
        if Divider == 0 {
            return D3DERR_INVALIDCALL;
        }
        ctx.memory.write::<u32>(Divider, v);
        S_OK
    }

    /// HRESULT (IDirect3DIndexBuffer9* pIndexData)
    // Wine: dlls/d3d9/device.c d3d9_device_SetIndices
    #[win32_derive::dllexport(nolock)]
    pub fn SetIndices(ctx: &mut Context, _this: u32, pIndexData: u32) -> u32 {
        note("IDirect3DDevice9::SetIndices");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::SetIndices pIndexData={:#x}",
                pIndexData
            );
        }
        let mut deferred = Deferred::default();
        {
            let mut st = lock();
            let old = match st.recording.as_mut() {
                Some(b) => b.record_indices(pIndexData),
                None => std::mem::replace(&mut st.indices, pIndexData),
            };
            rebind_locked(ctx, &mut st, old, pIndexData, &mut deferred);
        }
        drain_com_releases(ctx, deferred);
        S_OK
    }

    /// HRESULT (IDirect3DIndexBuffer9** ppIndexData)
    // Wine: dlls/d3d9/device.c d3d9_device_GetIndices
    #[win32_derive::dllexport(nolock)]
    pub fn GetIndices(ctx: &mut Context, _this: u32, ppIndexData: u32) -> u32 {
        note("IDirect3DDevice9::GetIndices");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::GetIndices ppIndexData={:#x}",
                ppIndexData
            );
        }
        let mut st = lock();
        let ib = st.indices;
        out_ref_locked(ctx, &mut st, ppIndexData, ib);
        S_OK
    }

    /// HRESULT (const DWORD *byte_code; IDirect3DPixelShader9 **shader)
    #[win32_derive::dllexport(nolock)]
    pub fn CreatePixelShader(ctx: &mut Context, _this: u32, byte_code: u32, shader: u32) -> u32 {
        note("IDirect3DDevice9::CreatePixelShader");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::CreatePixelShader byte_code={:#x} shader={:#x}",
                byte_code,
                shader
            );
        }
        // Wine: d3d9 reads the byte code (wined3d_shader_create_*): one outside the memory
        // faults (guest::bad_pointer, D3DERR_INVALIDCALL).
        let Some(blob) = read_shader(ctx, byte_code) else {
            crate::guest::bad_pointer("IDirect3DDevice9::CreatePixelShader", byte_code);
            return D3DERR_INVALIDCALL;
        };
        log::debug!(
            "d3d9: CreatePixelShader: {} bytes, version {:#x}",
            blob.len(),
            u32::from_le_bytes(blob[..4].try_into().unwrap())
        );
        if !validate_shader_blob(&blob, shader::Stage::Pixel) || ps3_position0_input(&blob) {
            return D3DERR_INVALIDCALL;
        }
        let dumped = blob.clone();
        let sampler_dcls = sampler_dcls(&blob);
        let s = create(
            ctx,
            Kind::PixelShader,
            Object {
                blob,
                sampler_dcls,
                ..Default::default()
            },
        );
        dump_shader("ps", s, &dumped);
        ctx.memory.write::<u32>(shader, s);
        S_OK
    }

    /// HRESULT (IDirect3DPixelShader9* pShader)
    // Wine: dlls/d3d9/device.c d3d9_device_SetPixelShader
    #[win32_derive::dllexport(nolock)]
    pub fn SetPixelShader(ctx: &mut Context, _this: u32, pShader: u32) -> u32 {
        note("IDirect3DDevice9::SetPixelShader");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::SetPixelShader pShader={:#x}",
                pShader
            );
        }
        let mut deferred = Deferred::default();
        {
            let mut st = lock();
            let old = match st.recording.as_mut() {
                Some(b) => b.record_ps(pShader),
                None => std::mem::replace(&mut st.pixel_shader, pShader),
            };
            rebind_locked(ctx, &mut st, old, pShader, &mut deferred);
        }
        drain_com_releases(ctx, deferred);
        S_OK
    }

    /// HRESULT (IDirect3DPixelShader9** ppShader)
    // Wine: dlls/d3d9/device.c d3d9_device_GetPixelShader
    #[win32_derive::dllexport(nolock)]
    pub fn GetPixelShader(ctx: &mut Context, _this: u32, ppShader: u32) -> u32 {
        note("IDirect3DDevice9::GetPixelShader");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::GetPixelShader ppShader={:#x}",
                ppShader
            );
        }
        let mut st = lock();
        let s = st.pixel_shader;
        out_ref_locked(ctx, &mut st, ppShader, s);
        S_OK
    }

    /// HRESULT (UINT reg_idx; const float *data; UINT count)
    // Wine: dlls/d3d9/device.c d3d9_device_SetPixelShaderConstantF
    #[win32_derive::dllexport(nolock)]
    pub fn SetPixelShaderConstantF(
        ctx: &mut Context,
        _this: u32,
        reg_idx: u32,
        data: u32,
        count: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetPixelShaderConstantF");
        let mut st = lock();
        let len = st.ps_const_f.len() as u32;
        if reg_idx.saturating_add(count) > len {
            return D3DERR_INVALIDCALL;
        }
        if let Some(b) = st.recording.as_mut() {
            let vals: Vec<[f32; 4]> = (0..count)
                .map(|i| ctx.memory.read(data.wrapping_add(i.wrapping_mul(16))))
                .collect();
            b.record_const_f(true, reg_idx as usize, &vals);
            return S_OK;
        }
        for i in 0..count {
            st.ps_const_f[(reg_idx + i) as usize] = ctx.memory.read::<[f32; 4]>(data + 16 * i);
        }
        S_OK
    }

    /// HRESULT (UINT StartRegister; float* pConstantData; UINT Vector4fCount)
    // Wine: dlls/d3d9/device.c d3d9_device_GetPixelShaderConstantF
    #[win32_derive::dllexport(nolock)]
    pub fn GetPixelShaderConstantF(
        ctx: &mut Context,
        _this: u32,
        StartRegister: u32,
        pConstantData: u32,
        Count: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetPixelShaderConstantF");
        let st = lock();
        let len = st.ps_const_f.len() as u32;
        if StartRegister.saturating_add(Count) > len {
            return D3DERR_INVALIDCALL;
        }
        for i in 0..Count {
            ctx.memory.write::<[f32; 4]>(
                pConstantData + 16 * i,
                st.ps_const_f[(StartRegister + i) as usize],
            );
        }
        S_OK
    }

    /// HRESULT (UINT reg_idx; const int *data; UINT count)
    // Wine: dlls/d3d9/device.c d3d9_device_SetPixelShaderConstantI
    #[win32_derive::dllexport(nolock)]
    pub fn SetPixelShaderConstantI(
        ctx: &mut Context,
        _this: u32,
        reg_idx: u32,
        data: u32,
        count: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetPixelShaderConstantI");
        let mut st = lock();
        let len = st.ps_const_i.len() as u32;
        // provenance: wine-informed dlls/wined3d/stateblock.c wined3d_stateblock_set_ps_consts_i
        // Wine: dlls/wined3d/stateblock.c wined3d_stateblock_set_ps_consts_i: NULL or a first
        // register past the end is D3DERR_INVALIDCALL; a count running past the end is clamped.
        if data == 0 || reg_idx >= len {
            return D3DERR_INVALIDCALL;
        }
        let count = count.min(len.saturating_sub(reg_idx));
        if let Some(b) = st.recording.as_mut() {
            let vals: Vec<[i32; 4]> = (0..count)
                .map(|i| ctx.memory.read(data.wrapping_add(i.wrapping_mul(16))))
                .collect();
            b.record_const_i(true, reg_idx as usize, &vals);
            return S_OK;
        }
        for i in 0..count {
            st.ps_const_i[(reg_idx + i) as usize] = ctx.memory.read::<[i32; 4]>(data + 16 * i);
        }
        S_OK
    }

    /// HRESULT (UINT StartRegister; int* pConstantData; UINT Vector4iCount)
    #[win32_derive::dllexport(nolock)]
    pub fn GetPixelShaderConstantI(
        ctx: &mut Context,
        _this: u32,
        StartRegister: u32,
        pConstantData: u32,
        Count: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetPixelShaderConstantI");
        let st = lock();
        let len = st.ps_const_i.len() as u32;
        // provenance: wine-informed dlls/wined3d/stateblock.c wined3d_stateblock_get_ps_consts_i
        // Wine: dlls/wined3d/stateblock.c wined3d_stateblock_get_ps_consts_i: NULL or a first
        // register past the end is D3DERR_INVALIDCALL; a count running past the end is clamped.
        if pConstantData == 0 || StartRegister >= len {
            return D3DERR_INVALIDCALL;
        }
        let Count = Count.min(len.saturating_sub(StartRegister));
        for i in 0..Count {
            ctx.memory.write::<[i32; 4]>(
                pConstantData + 16 * i,
                st.ps_const_i[(StartRegister + i) as usize],
            );
        }
        S_OK
    }

    /// HRESULT (UINT reg_idx; const BOOL *data; UINT count)
    // Wine: dlls/d3d9/device.c d3d9_device_SetPixelShaderConstantB
    #[win32_derive::dllexport(nolock)]
    pub fn SetPixelShaderConstantB(
        ctx: &mut Context,
        _this: u32,
        reg_idx: u32,
        data: u32,
        count: u32,
    ) -> u32 {
        note("IDirect3DDevice9::SetPixelShaderConstantB");
        let mut st = lock();
        let len = st.ps_const_b.len() as u32;
        // provenance: wine-informed dlls/wined3d/stateblock.c wined3d_stateblock_set_ps_consts_b
        // Wine: dlls/wined3d/stateblock.c wined3d_stateblock_set_ps_consts_b: NULL or a first
        // register past the end is D3DERR_INVALIDCALL; a count running past the end is clamped.
        if data == 0 || reg_idx >= len {
            return D3DERR_INVALIDCALL;
        }
        let count = count.min(len.saturating_sub(reg_idx));
        if let Some(b) = st.recording.as_mut() {
            let vals: Vec<u32> = (0..count)
                .map(|i| ctx.memory.read(data.wrapping_add(i.wrapping_mul(4))))
                .collect();
            b.record_const_b(true, reg_idx as usize, &vals);
            return S_OK;
        }
        for i in 0..count {
            st.ps_const_b[(reg_idx + i) as usize] = ctx.memory.read::<u32>(data + 4 * i);
        }
        S_OK
    }

    /// HRESULT (UINT StartRegister; BOOL* pConstantData; UINT BoolCount)
    #[win32_derive::dllexport(nolock)]
    pub fn GetPixelShaderConstantB(
        ctx: &mut Context,
        _this: u32,
        StartRegister: u32,
        pConstantData: u32,
        Count: u32,
    ) -> u32 {
        note("IDirect3DDevice9::GetPixelShaderConstantB");
        let st = lock();
        let len = st.ps_const_b.len() as u32;
        // provenance: wine-informed dlls/wined3d/stateblock.c wined3d_stateblock_get_ps_consts_b
        // Wine: dlls/wined3d/stateblock.c wined3d_stateblock_get_ps_consts_b: NULL or a first
        // register past the end is D3DERR_INVALIDCALL; a count running past the end is clamped.
        if pConstantData == 0 || StartRegister >= len {
            return D3DERR_INVALIDCALL;
        }
        let Count = Count.min(len.saturating_sub(StartRegister));
        for i in 0..Count {
            ctx.memory.write::<u32>(
                pConstantData + 4 * i,
                st.ps_const_b[(StartRegister + i) as usize],
            );
        }
        S_OK
    }

    /// HRESULT (UINT handle; const float *segment_count; const D3DRECTPATCH_INFO *patch_info)
    #[win32_derive::dllexport(nolock)]
    pub fn DrawRectPatch(
        _ctx: &mut Context,
        _this: u32,
        _handle: u32,
        _segment_count: u32,
        _patch_info: u32,
    ) -> u32 {
        note("IDirect3DDevice9::DrawRectPatch");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::DrawRectPatch handle={:#x} segment_count={:#x} patch_info={:#x}",
                _handle,
                _segment_count,
                _patch_info
            );
        }
        // Wine: dlls/d3d9/device.c d3d9_device_DrawRectPatch (a FIXME stub: D3D_OK, nothing drawn).
        crate::faked::faked!(
            "d3d9",
            "DrawRectPatch: nothing drawn, D3D_OK (a stub, as Wine)"
        );
        S_OK
    }

    /// HRESULT (UINT handle; const float *segment_count; const D3DTRIPATCH_INFO *patch_info)
    #[win32_derive::dllexport(nolock)]
    pub fn DrawTriPatch(
        _ctx: &mut Context,
        _this: u32,
        _handle: u32,
        _segment_count: u32,
        _patch_info: u32,
    ) -> u32 {
        note("IDirect3DDevice9::DrawTriPatch");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::DrawTriPatch handle={:#x} segment_count={:#x} patch_info={:#x}",
                _handle,
                _segment_count,
                _patch_info
            );
        }
        // Wine: dlls/d3d9/device.c d3d9_device_DrawTriPatch (a FIXME stub: D3D_OK, nothing drawn).
        crate::faked::faked!(
            "d3d9",
            "DrawTriPatch: nothing drawn, D3D_OK (a stub, as Wine)"
        );
        S_OK
    }

    /// HRESULT (UINT Handle)
    // Wine: dlls/d3d9/device.c d3d9_device_DeletePatch (a FIXME stub: D3DERR_INVALIDCALL)
    #[win32_derive::dllexport(nolock)]
    pub fn DeletePatch(_ctx: &mut Context, _this: u32, _Handle: u32) -> u32 {
        note("IDirect3DDevice9::DeletePatch");
        if super::tracing() {
            log::info!("trace IDirect3DDevice9::DeletePatch Handle={:#x}", _Handle);
        }
        crate::faked::faked!(
            "d3d9",
            "DeletePatch: D3DERR_INVALIDCALL, unimplemented (as Wine)"
        );
        D3DERR_INVALIDCALL
    }

    /// HRESULT (D3DQUERYTYPE Type; IDirect3DQuery9** ppQuery)
    // Wine: dlls/d3d9/query.c query_init
    #[win32_derive::dllexport(nolock)]
    pub fn CreateQuery(ctx: &mut Context, _this: u32, Type: u32, ppQuery: u32) -> u32 {
        note("IDirect3DDevice9::CreateQuery");
        if super::tracing() {
            log::info!(
                "trace IDirect3DDevice9::CreateQuery Type={:#x} ppQuery={:#x}",
                Type,
                ppQuery
            );
        }
        // D3DQUERYTYPE_VCACHE (4)..=D3DQUERYTYPE_MEMORYPRESSURE (19); anything else returns
        // D3DERR_NOTAVAILABLE without touching *ppQuery.
        if !(4..=19).contains(&Type) {
            return D3DERR_NOTAVAILABLE;
        }
        // A null ppQuery only asks whether the query type is supported.
        if ppQuery != 0 {
            let q = create(
                ctx,
                Kind::Query,
                Object {
                    format: Type,
                    ..Default::default()
                },
            );
            ctx.memory.write::<u32>(ppQuery, q);
        }
        S_OK
    }
}

/// IDirect3DSwapChain9: 10 methods.
pub mod IDirect3DSwapChain9 {
    use super::*;

    com_methods!(
        "IDirect3DSwapChain9",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "Present",
            "GetFrontBufferData",
            "GetBackBuffer",
            "GetRasterStatus",
            "GetDisplayMode",
            "GetDevice",
            "GetPresentParameters",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    /// HRESULT (REFIID riid; void **ppvObject)
    // Wine: dlls/d3d9/swapchain.c d3d9_swapchain_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DSwapChain9::QueryInterface");
        if super::tracing() {
            log::info!(
                "trace IDirect3DSwapChain9::QueryInterface riid={:#x} ppvObject={:#x}",
                riid,
                ppvObject
            );
        }
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/swapchain.c d3d9_swapchain_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DSwapChain9::AddRef");
        if super::tracing() {
            log::info!("trace IDirect3DSwapChain9::AddRef ");
        }
        addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/swapchain.c d3d9_swapchain_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DSwapChain9::Release");
        if super::tracing() {
            log::info!("trace IDirect3DSwapChain9::Release ");
        }
        release(ctx, this)
    }

    /// HRESULT (const RECT *src_rect; const RECT *dst_rect; HWND dst_window_override; const RGNDATA *dirty_region; DWORD flags)
    #[win32_derive::dllexport(nolock)]
    pub fn Present(
        ctx: &mut Context,
        this: u32,
        _src_rect: u32,
        _dst_rect: u32,
        _dst_window_override: u32,
        _dirty_region: u32,
        _flags: u32,
    ) -> u32 {
        note("IDirect3DSwapChain9::Present");
        crate::memstat::tick(ctx);
        if _dst_window_override != 0 {
            crate::faked::faked!(
                "d3d9",
                "IDirect3DSwapChain9::Present: hDestWindowOverride ignored (frames go to the host window's canvas)"
            );
        }
        // Wine: dlls/d3d9/swapchain.c d3d9_swapchain_Present: D3DERR_DEVICELOST unless the device state is OK.
        if let Some(hr) = present_lost(ctx) {
            return hr;
        }
        if super::tracing() {
            log::info!(
                "trace IDirect3DSwapChain9::Present src_rect={:#x} dst_rect={:#x} dst_window_override={:#x} dirty_region={:#x} flags={:#x}",
                _src_rect,
                _dst_rect,
                _dst_window_override,
                _dirty_region,
                _flags
            );
        }
        super::wait_page();
        let mut st = lock();
        let Some(bb) = st
            .objects
            .get(&this)
            .and_then(|o| o.children.first().copied())
        else {
            return D3DERR_INVALIDCALL;
        };
        st.chain_presents = 1;
        let frame = backend::present(ctx, &mut st, bb);
        rotate_swapchain(ctx, &mut st, this);
        let (device, interval, hz) = (st.device, st.present_params[13], st.present_params[12]);
        drop(st);
        pacing::before_show(ctx, device, interval, hz);
        backend::show(ctx, frame);
        pacing::after_show();
        frame_done(ctx);
        S_OK
    }

    /// HRESULT (struct IDirect3DSurface9 *pDestSurface)
    #[win32_derive::dllexport(nolock)]
    pub fn GetFrontBufferData(_ctx: &mut Context, _this: u32, _pDestSurface: u32) -> u32 {
        note("IDirect3DSwapChain9::GetFrontBufferData");
        if super::tracing() {
            log::info!(
                "trace IDirect3DSwapChain9::GetFrontBufferData pDestSurface={:#x}",
                _pDestSurface
            );
        }
        // As the device's GetFrontBufferData (issue 236). Wine: dlls/d3d9/swapchain.c
        // d3d9_swapchain_GetFrontBufferData, wined3d_swapchain_get_front_buffer_data copies the
        // front buffer into the destination.
        crate::faked::faked!(
            "d3d9",
            "IDirect3DSwapChain9::GetFrontBufferData: destination not written (no front-buffer read-back)"
        );
        S_OK
    }

    /// HRESULT (UINT iBackBuffer; D3DBACKBUFFER_TYPE Type; struct IDirect3DSurface9 **ppBackBuffer)
    #[win32_derive::dllexport(nolock)]
    pub fn GetBackBuffer(
        ctx: &mut Context,
        this: u32,
        iBackBuffer: u32,
        _Type: u32,
        ppBackBuffer: u32,
    ) -> u32 {
        note("IDirect3DSwapChain9::GetBackBuffer");
        // Wine: d3d9/swapchain.c d3d9_swapchain_GetBackBuffer: a NULL pointer, or an index past
        // the chain's back buffers, is D3DERR_INVALIDCALL, the pointer left as it was.
        if ppBackBuffer == 0 {
            return D3DERR_INVALIDCALL;
        }
        let mut st = lock();
        let Some(bb) = chain_back_buffer_locked(&st, this, iBackBuffer) else {
            return D3DERR_INVALIDCALL;
        };
        if super::tracing() {
            log::info!(
                "trace IDirect3DSwapChain9::GetBackBuffer iBackBuffer={:#x} Type={:#x} ppBackBuffer={:#x}",
                iBackBuffer,
                _Type,
                ppBackBuffer
            );
        }
        out_ref_locked(ctx, &mut st, ppBackBuffer, bb)
    }

    /// HRESULT (D3DRASTER_STATUS *pRasterStatus)
    // Wine: dlls/d3d9/swapchain.c d3d9_swapchain_GetRasterStatus
    #[win32_derive::dllexport(nolock)]
    pub fn GetRasterStatus(ctx: &mut Context, _this: u32, pRasterStatus: u32) -> u32 {
        note("IDirect3DSwapChain9::GetRasterStatus");
        if super::tracing() {
            log::info!(
                "trace IDirect3DSwapChain9::GetRasterStatus pRasterStatus={:#x}",
                pRasterStatus
            );
        }
        ctx.memory.write::<[u32; 2]>(pRasterStatus, [1, 0]);
        S_OK
    }

    /// HRESULT (D3DDISPLAYMODE *pMode)
    // Wine: dlls/d3d9/swapchain.c d3d9_swapchain_GetDisplayMode
    #[win32_derive::dllexport(nolock)]
    pub fn GetDisplayMode(ctx: &mut Context, _this: u32, pMode: u32) -> u32 {
        note("IDirect3DSwapChain9::GetDisplayMode");
        if super::tracing() {
            log::info!(
                "trace IDirect3DSwapChain9::GetDisplayMode pMode={:#x}",
                pMode
            );
        }
        let device = lock().device;
        IDirect3DDevice9::GetDisplayMode(ctx, device, 0, pMode)
    }

    /// HRESULT (struct IDirect3DDevice9 **ppDevice)
    // Wine: dlls/d3d9/swapchain.c d3d9_swapchain_GetDevice
    #[win32_derive::dllexport(nolock)]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DSwapChain9::GetDevice");
        if super::tracing() {
            log::info!(
                "trace IDirect3DSwapChain9::GetDevice ppDevice={:#x}",
                ppDevice
            );
        }
        let mut st = lock();
        let device = st.device;
        out_ref_locked(ctx, &mut st, ppDevice, device)
    }

    /// HRESULT (D3DPRESENT_PARAMETERS *pPresentationParameters)
    #[win32_derive::dllexport(nolock)]
    pub fn GetPresentParameters(ctx: &mut Context, this: u32, pPresentationParameters: u32) -> u32 {
        note("IDirect3DSwapChain9::GetPresentParameters");
        if super::tracing() {
            log::info!(
                "trace IDirect3DSwapChain9::GetPresentParameters pPresentationParameters={:#x}",
                pPresentationParameters
            );
        }
        let state = lock();
        let mut pp = state.present_params;
        if let Some(o) = state.objects.get(&this).filter(|o| o.blob.len() == 56) {
            for (i, v) in pp.iter_mut().enumerate() {
                *v = u32::from_le_bytes(o.blob[4 * i..4 * i + 4].try_into().unwrap());
            }
        }
        // Wine: dlls/d3d9/swapchain.c d3d9_swapchain_GetPresentParameters normalizes
        // BackBufferCount (0 -> 1) and fills in hDeviceWindow from the device's focus window.
        pp[3] = pp[3].max(1);
        if pp[7] == 0 {
            pp[7] = state.creation[2];
        }
        drop(state);
        ctx.memory.write(pPresentationParameters, pp);
        S_OK
    }
}

/// IDirect3DSurface9: 17 methods.
pub mod IDirect3DSurface9 {
    use super::*;

    com_methods!(
        "IDirect3DSurface9",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "SetPrivateData",
            "GetPrivateData",
            "FreePrivateData",
            "SetPriority",
            "GetPriority",
            "PreLoad",
            "GetType",
            "GetContainer",
            "GetDesc",
            "LockRect",
            "UnlockRect",
            "GetDC",
            "ReleaseDC",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d9/surface.c d3d9_surface_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DSurface9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/surface.c d3d9_surface_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DSurface9::AddRef");
        addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/surface.c d3d9_surface_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DSurface9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    // Wine: dlls/d3d9/surface.c d3d9_surface_GetDevice
    #[win32_derive::dllexport(nolock)]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DSurface9::GetDevice");
        let mut st = lock();
        let device = st.device;
        out_ref_locked(ctx, &mut st, ppDevice, device)
    }

    /// HRESULT (REFGUID guid; const void *data; DWORD data_size; DWORD flags)
    // Wine: dlls/d3d9/d3d9_main.c d3d9_resource_set_private_data
    #[win32_derive::dllexport(nolock)]
    pub fn SetPrivateData(
        ctx: &mut Context,
        this: u32,
        guid: u32,
        data: u32,
        data_size: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DSurface9::SetPrivateData");
        set_private_data(ctx, this, guid, data, data_size, flags)
    }

    /// HRESULT (REFGUID refguid; void* pData; DWORD* pSizeOfData)
    // Wine: dlls/d3d9/d3d9_main.c d3d9_resource_get_private_data
    #[win32_derive::dllexport(nolock)]
    pub fn GetPrivateData(
        ctx: &mut Context,
        this: u32,
        refguid: u32,
        pData: u32,
        pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DSurface9::GetPrivateData");
        get_private_data(ctx, this, refguid, pData, pSizeOfData)
    }

    /// HRESULT (REFGUID refguid)
    // Wine: dlls/d3d9/d3d9_main.c d3d9_resource_free_private_data
    #[win32_derive::dllexport(nolock)]
    pub fn FreePrivateData(ctx: &mut Context, this: u32, refguid: u32) -> u32 {
        note("IDirect3DSurface9::FreePrivateData");
        free_private_data(ctx, this, refguid)
    }

    /// DWORD (DWORD PriorityNew)
    // Wine: dlls/d3d9/surface.c d3d9_surface_SetPriority
    #[win32_derive::dllexport(nolock)]
    pub fn SetPriority(_ctx: &mut Context, _this: u32, _PriorityNew: u32) -> u32 {
        note("IDirect3DSurface9::SetPriority");
        0
    }

    /// DWORD ()
    // Wine: dlls/d3d9/surface.c d3d9_surface_GetPriority
    #[win32_derive::dllexport(nolock)]
    pub fn GetPriority(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DSurface9::GetPriority");
        0
    }

    /// void ()
    // Wine: dlls/d3d9/surface.c d3d9_surface_PreLoad
    #[win32_derive::dllexport(nolock)]
    pub fn PreLoad(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DSurface9::PreLoad");
        0
    }

    /// D3DRESOURCETYPE ()
    // Wine: dlls/d3d9/surface.c d3d9_surface_GetType
    #[win32_derive::dllexport(nolock)]
    pub fn GetType(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DSurface9::GetType");
        lock()
            .objects
            .get(&this)
            .and_then(|o| o.kind)
            .map_or(0, Kind::rtype)
    }

    /// HRESULT (REFIID riid; void** ppContainer)
    // Wine: dlls/d3d9/surface.c d3d9_surface_GetContainer
    #[win32_derive::dllexport(nolock)]
    pub fn GetContainer(ctx: &mut Context, this: u32, riid: u32, ppContainer: u32) -> u32 {
        note("IDirect3DSurface9::GetContainer");
        // The texture of a level, the swap chain of its back buffer (device.c
        // CHECK_SURFACE_CONTAINER with IID_IDirect3DSwapChain9), else the device (a plain
        // surface's container).
        let mut st = lock();
        let parent = st.objects.get(&this).map_or(0, |o| o.parent);
        // An additional swap chain's back buffer is that chain's (tests/device.c
        // test_refcount: CHECK_SURFACE_CONTAINER of IDirect3DSwapChain9_GetBackBuffer).
        let chain = if st.backbuffer == this {
            st.swapchain
        } else {
            st.objects
                .iter()
                .find(|(_, o)| o.kind == Some(Kind::SwapChain) && o.children.contains(&this))
                .map_or(0, |(&sc, _)| sc)
        };
        let container = [parent, chain, st.device]
            .into_iter()
            .find(|&c| c != 0)
            .unwrap_or(0);
        query_interface_locked(ctx, &mut st, container, riid, ppContainer)
    }

    /// HRESULT (D3DSURFACE_DESC* pDesc)
    // Wine: dlls/d3d9/surface.c d3d9_surface_GetDesc
    #[win32_derive::dllexport(nolock)]
    pub fn GetDesc(ctx: &mut Context, this: u32, pDesc: u32) -> u32 {
        note("IDirect3DSurface9::GetDesc");
        surface_desc(ctx, this, pDesc)
    }

    /// HRESULT (D3DLOCKED_RECT *locked_rect; const RECT *rect; DWORD flags)
    // Wine: dlls/d3d9/surface.c d3d9_surface_LockRect
    #[win32_derive::dllexport(nolock)]
    pub fn LockRect(ctx: &mut Context, this: u32, locked_rect: u32, rect: u32, _flags: u32) -> u32 {
        note("IDirect3DSurface9::LockRect");
        lock_rect(ctx, this, locked_rect, rect, _flags)
    }

    /// HRESULT ()
    // Wine: dlls/d3d9/surface.c d3d9_surface_UnlockRect
    #[win32_derive::dllexport(nolock)]
    pub fn UnlockRect(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DSurface9::UnlockRect");
        super::unlock_rect_hr(this)
    }

    /// HRESULT (HDC* phdc)
    // Wine: dlls/d3d9/surface.c d3d9_surface_GetDC
    #[win32_derive::dllexport(nolock)]
    pub fn GetDC(ctx: &mut Context, this: u32, phdc: u32) -> u32 {
        note("IDirect3DSurface9::GetDC");
        super::surface_get_dc(ctx, this, phdc)
    }

    /// HRESULT (HDC hdc)
    // Wine: dlls/d3d9/surface.c d3d9_surface_ReleaseDC
    #[win32_derive::dllexport(nolock)]
    pub fn ReleaseDC(_ctx: &mut Context, this: u32, hdc: u32) -> u32 {
        note("IDirect3DSurface9::ReleaseDC");
        super::surface_release_dc(this, hdc)
    }
}

/// IDirect3DVolume9: 11 methods.
pub mod IDirect3DVolume9 {
    use super::*;

    com_methods!(
        "IDirect3DVolume9",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "SetPrivateData",
            "GetPrivateData",
            "FreePrivateData",
            "GetContainer",
            "GetDesc",
            "LockBox",
            "UnlockBox",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d9/volume.c d3d9_volume_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DVolume9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/volume.c d3d9_volume_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolume9::AddRef");
        addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/volume.c d3d9_volume_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolume9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    // Wine: dlls/d3d9/volume.c d3d9_volume_GetDevice
    #[win32_derive::dllexport(nolock)]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DVolume9::GetDevice");
        let mut st = lock();
        let device = st.device;
        out_ref_locked(ctx, &mut st, ppDevice, device)
    }

    /// HRESULT (REFGUID guid; const void *data; DWORD data_size; DWORD flags)
    // Wine: dlls/d3d9/d3d9_main.c d3d9_resource_set_private_data
    #[win32_derive::dllexport(nolock)]
    pub fn SetPrivateData(
        ctx: &mut Context,
        this: u32,
        guid: u32,
        data: u32,
        data_size: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DVolume9::SetPrivateData");
        set_private_data(ctx, this, guid, data, data_size, flags)
    }

    /// HRESULT (REFGUID refguid; void* pData; DWORD* pSizeOfData)
    // Wine: dlls/d3d9/d3d9_main.c d3d9_resource_get_private_data
    #[win32_derive::dllexport(nolock)]
    pub fn GetPrivateData(
        ctx: &mut Context,
        this: u32,
        refguid: u32,
        pData: u32,
        pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DVolume9::GetPrivateData");
        get_private_data(ctx, this, refguid, pData, pSizeOfData)
    }

    /// HRESULT (REFGUID refguid)
    // Wine: dlls/d3d9/d3d9_main.c d3d9_resource_free_private_data
    #[win32_derive::dllexport(nolock)]
    pub fn FreePrivateData(ctx: &mut Context, this: u32, refguid: u32) -> u32 {
        note("IDirect3DVolume9::FreePrivateData");
        free_private_data(ctx, this, refguid)
    }

    /// HRESULT (REFIID riid; void** ppContainer)
    // Wine: dlls/d3d9/volume.c d3d9_volume_GetContainer
    #[win32_derive::dllexport(nolock)]
    pub fn GetContainer(ctx: &mut Context, this: u32, riid: u32, ppContainer: u32) -> u32 {
        note("IDirect3DVolume9::GetContainer");
        // The texture of a level, else the device (a plain surface's container).
        let mut st = lock();
        let parent = st.objects.get(&this).map_or(0, |o| o.parent);
        let container = if parent != 0 { parent } else { st.device };
        query_interface_locked(ctx, &mut st, container, riid, ppContainer)
    }

    /// HRESULT (D3DVOLUME_DESC* pDesc)
    // Wine: dlls/d3d9/volume.c d3d9_volume_GetDesc
    #[win32_derive::dllexport(nolock)]
    pub fn GetDesc(ctx: &mut Context, this: u32, pDesc: u32) -> u32 {
        note("IDirect3DVolume9::GetDesc");
        surface_desc(ctx, this, pDesc)
    }

    /// HRESULT (D3DLOCKED_BOX *locked_box; const D3DBOX *box; DWORD flags)
    // Wine: dlls/d3d9/volume.c d3d9_volume_LockBox
    #[win32_derive::dllexport(nolock)]
    pub fn LockBox(ctx: &mut Context, this: u32, locked_box: u32, box_: u32, flags: u32) -> u32 {
        note("IDirect3DVolume9::LockBox");
        lock_box(ctx, this, locked_box, box_, flags)
    }

    /// HRESULT ()
    #[win32_derive::dllexport(nolock)]
    pub fn UnlockBox(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolume9::UnlockBox");
        // Wine: dlls/d3d9/volume.c d3d9_volume_UnlockBox
        unlock_box(this)
    }
}

/// IDirect3DVertexBuffer9: 14 methods.
pub mod IDirect3DVertexBuffer9 {
    use super::*;

    com_methods!(
        "IDirect3DVertexBuffer9",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "SetPrivateData",
            "GetPrivateData",
            "FreePrivateData",
            "SetPriority",
            "GetPriority",
            "PreLoad",
            "GetType",
            "Lock",
            "Unlock",
            "GetDesc",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d9/buffer.c d3d9_vertexbuffer_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DVertexBuffer9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/buffer.c d3d9_vertexbuffer_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVertexBuffer9::AddRef");
        addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/buffer.c d3d9_vertexbuffer_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVertexBuffer9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    // Wine: dlls/d3d9/buffer.c d3d9_vertexbuffer_GetDevice
    #[win32_derive::dllexport(nolock)]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DVertexBuffer9::GetDevice");
        let mut st = lock();
        let device = st.device;
        out_ref_locked(ctx, &mut st, ppDevice, device)
    }

    /// HRESULT (REFGUID guid; const void *data; DWORD data_size; DWORD flags)
    // Wine: dlls/d3d9/d3d9_main.c d3d9_resource_set_private_data
    #[win32_derive::dllexport(nolock)]
    pub fn SetPrivateData(
        ctx: &mut Context,
        this: u32,
        guid: u32,
        data: u32,
        data_size: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DVertexBuffer9::SetPrivateData");
        set_private_data(ctx, this, guid, data, data_size, flags)
    }

    /// HRESULT (REFGUID refguid; void* pData; DWORD* pSizeOfData)
    // Wine: dlls/d3d9/d3d9_main.c d3d9_resource_get_private_data
    #[win32_derive::dllexport(nolock)]
    pub fn GetPrivateData(
        ctx: &mut Context,
        this: u32,
        refguid: u32,
        pData: u32,
        pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DVertexBuffer9::GetPrivateData");
        get_private_data(ctx, this, refguid, pData, pSizeOfData)
    }

    /// HRESULT (REFGUID refguid)
    // Wine: dlls/d3d9/d3d9_main.c d3d9_resource_free_private_data
    #[win32_derive::dllexport(nolock)]
    pub fn FreePrivateData(ctx: &mut Context, this: u32, refguid: u32) -> u32 {
        note("IDirect3DVertexBuffer9::FreePrivateData");
        free_private_data(ctx, this, refguid)
    }

    /// DWORD (DWORD PriorityNew)
    // Wine: dlls/wined3d/resource.c wined3d_resource_set_priority
    #[win32_derive::dllexport(nolock)]
    pub fn SetPriority(_ctx: &mut Context, this: u32, PriorityNew: u32) -> u32 {
        note("IDirect3DVertexBuffer9::SetPriority");
        set_priority(this, PriorityNew)
    }

    /// DWORD ()
    // Wine: dlls/wined3d/resource.c wined3d_resource_get_priority
    #[win32_derive::dllexport(nolock)]
    pub fn GetPriority(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVertexBuffer9::GetPriority");
        get_priority(this)
    }

    /// void ()
    // Wine: dlls/d3d9/buffer.c d3d9_vertexbuffer_PreLoad
    #[win32_derive::dllexport(nolock)]
    pub fn PreLoad(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DVertexBuffer9::PreLoad");
        0
    }

    /// D3DRESOURCETYPE ()
    // Wine: dlls/d3d9/buffer.c d3d9_vertexbuffer_GetType
    #[win32_derive::dllexport(nolock)]
    pub fn GetType(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVertexBuffer9::GetType");
        lock()
            .objects
            .get(&this)
            .and_then(|o| o.kind)
            .map_or(0, Kind::rtype)
    }

    /// HRESULT (UINT OffsetToLock; UINT SizeToLock; void** ppbData; DWORD Flags)
    #[win32_derive::dllexport(nolock)]
    pub fn Lock(
        ctx: &mut Context,
        this: u32,
        OffsetToLock: u32,
        SizeToLock: u32,
        ppbData: u32,
        Flags: u32,
    ) -> u32 {
        note("IDirect3DVertexBuffer9::Lock");
        let mut st = lock();
        match object_data_locked(ctx, &mut st, this) {
            Some((data, _)) => {
                // Wine: dlls/wined3d/buffer.c buffer_resource_sub_resource_map: base + offset,
                // unchecked (a buffer's map box isn't refused); 32-bit pointer math (issue 1045).
                ctx.memory
                    .write::<u32>(ppbData, data.wrapping_add(OffsetToLock));
                note_locked_locked(&mut st, this, OffsetToLock, SizeToLock, Flags);
                S_OK
            }
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT ()
    // Wine: dlls/d3d9/buffer.c d3d9_vertexbuffer_Unlock (wined3d_resource_unmap, then D3D_OK)
    #[win32_derive::dllexport(nolock)]
    pub fn Unlock(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVertexBuffer9::Unlock");
        unlock_buffer(this);
        S_OK
    }

    /// HRESULT (D3DVERTEXBUFFER_DESC* pDesc)
    // Wine: dlls/d3d9/buffer.c d3d9_vertexbuffer_GetDesc
    #[win32_derive::dllexport(nolock)]
    pub fn GetDesc(ctx: &mut Context, this: u32, pDesc: u32) -> u32 {
        note("IDirect3DVertexBuffer9::GetDesc");
        // D3DVERTEXBUFFER_DESC { Format (D3DFMT_VERTEXDATA), Type, Usage, Pool, Size, FVF }
        let Some(o) = lock().objects.get(&this).cloned() else {
            return D3DERR_INVALIDCALL;
        };
        ctx.memory.write::<[u32; 6]>(
            pDesc,
            [
                100,
                D3DRTYPE_VERTEXBUFFER,
                o.usage,
                o.pool,
                o.size,
                o.format,
            ],
        );
        S_OK
    }
}

/// IDirect3DIndexBuffer9: 14 methods.
pub mod IDirect3DIndexBuffer9 {
    use super::*;

    com_methods!(
        "IDirect3DIndexBuffer9",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "SetPrivateData",
            "GetPrivateData",
            "FreePrivateData",
            "SetPriority",
            "GetPriority",
            "PreLoad",
            "GetType",
            "Lock",
            "Unlock",
            "GetDesc",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d9/buffer.c d3d9_indexbuffer_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DIndexBuffer9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/buffer.c d3d9_indexbuffer_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DIndexBuffer9::AddRef");
        addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/buffer.c d3d9_indexbuffer_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DIndexBuffer9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    // Wine: dlls/d3d9/buffer.c d3d9_indexbuffer_GetDevice
    #[win32_derive::dllexport(nolock)]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DIndexBuffer9::GetDevice");
        let mut st = lock();
        let device = st.device;
        out_ref_locked(ctx, &mut st, ppDevice, device)
    }

    /// HRESULT (REFGUID guid; const void *data; DWORD data_size; DWORD flags)
    // Wine: dlls/d3d9/d3d9_main.c d3d9_resource_set_private_data
    #[win32_derive::dllexport(nolock)]
    pub fn SetPrivateData(
        ctx: &mut Context,
        this: u32,
        guid: u32,
        data: u32,
        data_size: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DIndexBuffer9::SetPrivateData");
        set_private_data(ctx, this, guid, data, data_size, flags)
    }

    /// HRESULT (REFGUID refguid; void* pData; DWORD* pSizeOfData)
    // Wine: dlls/d3d9/d3d9_main.c d3d9_resource_get_private_data
    #[win32_derive::dllexport(nolock)]
    pub fn GetPrivateData(
        ctx: &mut Context,
        this: u32,
        refguid: u32,
        pData: u32,
        pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DIndexBuffer9::GetPrivateData");
        get_private_data(ctx, this, refguid, pData, pSizeOfData)
    }

    /// HRESULT (REFGUID refguid)
    // Wine: dlls/d3d9/d3d9_main.c d3d9_resource_free_private_data
    #[win32_derive::dllexport(nolock)]
    pub fn FreePrivateData(ctx: &mut Context, this: u32, refguid: u32) -> u32 {
        note("IDirect3DIndexBuffer9::FreePrivateData");
        free_private_data(ctx, this, refguid)
    }

    /// DWORD (DWORD PriorityNew)
    // Wine: dlls/wined3d/resource.c wined3d_resource_set_priority
    #[win32_derive::dllexport(nolock)]
    pub fn SetPriority(_ctx: &mut Context, this: u32, PriorityNew: u32) -> u32 {
        note("IDirect3DIndexBuffer9::SetPriority");
        set_priority(this, PriorityNew)
    }

    /// DWORD ()
    // Wine: dlls/wined3d/resource.c wined3d_resource_get_priority
    #[win32_derive::dllexport(nolock)]
    pub fn GetPriority(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DIndexBuffer9::GetPriority");
        get_priority(this)
    }

    /// void ()
    // Wine: dlls/d3d9/buffer.c d3d9_indexbuffer_PreLoad
    #[win32_derive::dllexport(nolock)]
    pub fn PreLoad(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DIndexBuffer9::PreLoad");
        0
    }

    /// D3DRESOURCETYPE ()
    // Wine: dlls/d3d9/buffer.c d3d9_indexbuffer_GetType
    #[win32_derive::dllexport(nolock)]
    pub fn GetType(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DIndexBuffer9::GetType");
        lock()
            .objects
            .get(&this)
            .and_then(|o| o.kind)
            .map_or(0, Kind::rtype)
    }

    /// HRESULT (UINT OffsetToLock; UINT SizeToLock; void** ppbData; DWORD Flags)
    #[win32_derive::dllexport(nolock)]
    pub fn Lock(
        ctx: &mut Context,
        this: u32,
        OffsetToLock: u32,
        SizeToLock: u32,
        ppbData: u32,
        Flags: u32,
    ) -> u32 {
        note("IDirect3DIndexBuffer9::Lock");
        let mut st = lock();
        match object_data_locked(ctx, &mut st, this) {
            Some((data, _)) => {
                // Wine: dlls/wined3d/buffer.c buffer_resource_sub_resource_map: base + offset,
                // unchecked (a buffer's map box isn't refused); 32-bit pointer math (issue 1045).
                ctx.memory
                    .write::<u32>(ppbData, data.wrapping_add(OffsetToLock));
                note_locked_locked(&mut st, this, OffsetToLock, SizeToLock, Flags);
                S_OK
            }
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT ()
    // Wine: dlls/d3d9/buffer.c d3d9_indexbuffer_Unlock (wined3d_resource_unmap, then D3D_OK)
    #[win32_derive::dllexport(nolock)]
    pub fn Unlock(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DIndexBuffer9::Unlock");
        unlock_buffer(this);
        S_OK
    }

    /// HRESULT (D3DINDEXBUFFER_DESC* pDesc)
    // Wine: dlls/d3d9/buffer.c d3d9_indexbuffer_GetDesc
    #[win32_derive::dllexport(nolock)]
    pub fn GetDesc(ctx: &mut Context, this: u32, pDesc: u32) -> u32 {
        note("IDirect3DIndexBuffer9::GetDesc");
        // D3DINDEXBUFFER_DESC { Format, Type, Usage, Pool, Size }
        let Some(o) = lock().objects.get(&this).cloned() else {
            return D3DERR_INVALIDCALL;
        };
        ctx.memory.write::<[u32; 5]>(
            pDesc,
            [o.format, D3DRTYPE_INDEXBUFFER, o.usage, o.pool, o.size],
        );
        S_OK
    }
}

/// IDirect3DTexture9: 22 methods.
pub mod IDirect3DTexture9 {
    use super::*;

    com_methods!(
        "IDirect3DTexture9",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "SetPrivateData",
            "GetPrivateData",
            "FreePrivateData",
            "SetPriority",
            "GetPriority",
            "PreLoad",
            "GetType",
            "SetLOD",
            "GetLOD",
            "GetLevelCount",
            "SetAutoGenFilterType",
            "GetAutoGenFilterType",
            "GenerateMipSubLevels",
            "GetLevelDesc",
            "GetSurfaceLevel",
            "LockRect",
            "UnlockRect",
            "AddDirtyRect",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d9/texture.c d3d9_texture_2d_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DTexture9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/texture.c d3d9_texture_2d_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DTexture9::AddRef");
        addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/texture.c d3d9_texture_2d_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DTexture9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    // Wine: dlls/d3d9/texture.c d3d9_texture_2d_GetDevice
    #[win32_derive::dllexport(nolock)]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DTexture9::GetDevice");
        let mut st = lock();
        let device = st.device;
        out_ref_locked(ctx, &mut st, ppDevice, device)
    }

    /// HRESULT (REFGUID guid; const void *data; DWORD data_size; DWORD flags)
    // Wine: dlls/d3d9/d3d9_main.c d3d9_resource_set_private_data
    #[win32_derive::dllexport(nolock)]
    pub fn SetPrivateData(
        ctx: &mut Context,
        this: u32,
        guid: u32,
        data: u32,
        data_size: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DTexture9::SetPrivateData");
        set_private_data(ctx, this, guid, data, data_size, flags)
    }

    /// HRESULT (REFGUID refguid; void* pData; DWORD* pSizeOfData)
    // Wine: dlls/d3d9/d3d9_main.c d3d9_resource_get_private_data
    #[win32_derive::dllexport(nolock)]
    pub fn GetPrivateData(
        ctx: &mut Context,
        this: u32,
        refguid: u32,
        pData: u32,
        pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DTexture9::GetPrivateData");
        get_private_data(ctx, this, refguid, pData, pSizeOfData)
    }

    /// HRESULT (REFGUID refguid)
    // Wine: dlls/d3d9/d3d9_main.c d3d9_resource_free_private_data
    #[win32_derive::dllexport(nolock)]
    pub fn FreePrivateData(ctx: &mut Context, this: u32, refguid: u32) -> u32 {
        note("IDirect3DTexture9::FreePrivateData");
        free_private_data(ctx, this, refguid)
    }

    /// DWORD (DWORD PriorityNew)
    // Wine: dlls/wined3d/resource.c wined3d_resource_set_priority
    #[win32_derive::dllexport(nolock)]
    pub fn SetPriority(_ctx: &mut Context, this: u32, PriorityNew: u32) -> u32 {
        note("IDirect3DTexture9::SetPriority");
        set_priority(this, PriorityNew)
    }

    /// DWORD ()
    // Wine: dlls/wined3d/resource.c wined3d_resource_get_priority
    #[win32_derive::dllexport(nolock)]
    pub fn GetPriority(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DTexture9::GetPriority");
        get_priority(this)
    }

    /// void ()
    // Wine: dlls/d3d9/texture.c d3d9_texture_2d_PreLoad
    #[win32_derive::dllexport(nolock)]
    pub fn PreLoad(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DTexture9::PreLoad");
        0
    }

    /// D3DRESOURCETYPE ()
    // Wine: dlls/d3d9/texture.c d3d9_texture_2d_GetType
    #[win32_derive::dllexport(nolock)]
    pub fn GetType(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DTexture9::GetType");
        lock()
            .objects
            .get(&this)
            .and_then(|o| o.kind)
            .map_or(0, Kind::rtype)
    }

    /// DWORD (DWORD LODNew)
    // Wine: dlls/d3d9/texture.c d3d9_texture_2d_SetLOD
    #[win32_derive::dllexport(nolock)]
    pub fn SetLOD(_ctx: &mut Context, this: u32, LODNew: u32) -> u32 {
        note("IDirect3DTexture9::SetLOD");
        super::set_lod(this, LODNew)
    }

    /// DWORD ()
    // Wine: dlls/d3d9/texture.c d3d9_texture_2d_GetLOD
    #[win32_derive::dllexport(nolock)]
    pub fn GetLOD(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DTexture9::GetLOD");
        super::get_lod(this)
    }

    /// DWORD ()
    // Wine: dlls/d3d9/texture.c d3d9_texture_2d_GetLevelCount
    #[win32_derive::dllexport(nolock)]
    pub fn GetLevelCount(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DTexture9::GetLevelCount");
        level_count(this)
    }

    /// HRESULT (D3DTEXTUREFILTERTYPE FilterType)
    // provenance: wine-informed dlls/d3d9/texture.c d3d9_texture_2d_SetAutoGenFilterType
    // Wine: dlls/d3d9/texture.c d3d9_texture_2d_SetAutoGenFilterType
    #[win32_derive::dllexport(nolock)]
    pub fn SetAutoGenFilterType(_ctx: &mut Context, this: u32, FilterType: u32) -> u32 {
        // Wine: dlls/d3d9/texture.c d3d9_texture_2d_SetAutoGenFilterType
        note("IDirect3DTexture9::SetAutoGenFilterType");
        super::set_autogen_filter(this, FilterType)
    }

    // provenance: wine-informed dlls/d3d9/texture.c d3d9_texture_2d_GetAutoGenFilterType
    /// D3DTEXTUREFILTERTYPE ()
    #[win32_derive::dllexport(nolock)]
    pub fn GetAutoGenFilterType(_ctx: &mut Context, this: u32) -> u32 {
        // Wine: dlls/d3d9/texture.c d3d9_texture_2d_GetAutoGenFilterType
        note("IDirect3DTexture9::GetAutoGenFilterType");
        super::autogen_filter(this)
    }

    // provenance: wine-informed dlls/d3d9/texture.c d3d9_texture_2d_GenerateMipSubLevels
    /// void ()
    #[win32_derive::dllexport(nolock)]
    pub fn GenerateMipSubLevels(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DTexture9::GenerateMipSubLevels");
        // Wine: dlls/d3d9/texture.c d3d9_texture_2d_GenerateMipSubLevels
        super::gen_auto_mipmap(ctx, &mut lock(), this);
        0
    }

    /// HRESULT (UINT Level; D3DSURFACE_DESC* pDesc)
    // Wine: dlls/d3d9/texture.c d3d9_texture_2d_GetLevelDesc
    #[win32_derive::dllexport(nolock)]
    pub fn GetLevelDesc(ctx: &mut Context, this: u32, Level: u32, pDesc: u32) -> u32 {
        note("IDirect3DTexture9::GetLevelDesc");
        let st = lock();
        match level_locked(&st, this, 0, Level) {
            Some(surface) => surface_desc_locked(ctx, &st, surface, pDesc),
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (UINT Level; IDirect3DSurface9** ppSurfaceLevel)
    // Wine: dlls/d3d9/texture.c d3d9_texture_2d_GetSurfaceLevel
    #[win32_derive::dllexport(nolock)]
    pub fn GetSurfaceLevel(ctx: &mut Context, this: u32, Level: u32, ppSurfaceLevel: u32) -> u32 {
        note("IDirect3DTexture9::GetSurfaceLevel");
        let mut st = lock();
        match level_locked(&st, this, 0, Level) {
            Some(surface) => out_ref_locked(ctx, &mut st, ppSurfaceLevel, surface),
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (UINT level; D3DLOCKED_RECT *locked_rect; const RECT *rect; DWORD flags)
    // Wine: dlls/d3d9/texture.c d3d9_texture_2d_LockRect
    #[win32_derive::dllexport(nolock)]
    pub fn LockRect(
        ctx: &mut Context,
        this: u32,
        level: u32,
        locked_rect: u32,
        rect: u32,
        _flags: u32,
    ) -> u32 {
        note("IDirect3DTexture9::LockRect");
        let mut st = lock();
        if super::tracing() {
            let o = st
                .objects
                .get(&this)
                .map(|o| (o.width, o.height, o.format, o.pool, o.usage));
            log::info!(
                "trace IDirect3DTexture9::LockRect this={this:#x} level={level} rect={rect:#x} flags={_flags:#x} {o:x?}"
            );
        }
        match level_locked(&st, this, 0, level) {
            Some(surface) => lock_rect_locked(ctx, &mut st, surface, locked_rect, rect, _flags),
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (UINT Level)
    #[win32_derive::dllexport(nolock)]
    pub fn UnlockRect(ctx: &mut Context, this: u32, Level: u32) -> u32 {
        note("IDirect3DTexture9::UnlockRect");
        // Wine: dlls/d3d9/texture.c d3d9_texture_2d_UnlockRect (an invalid level:
        // D3DERR_INVALIDCALL; else the surface's UnlockRect)
        let mut st = lock();
        let Some(s) = level_locked(&st, this, 0, Level) else {
            return D3DERR_INVALIDCALL;
        };
        let was = st.objects.get(&s).is_some_and(|o| o.locks != 0);
        let hr = unlock_rect_hr_locked(&mut st, s);
        if Level == 0 && was {
            backend::dump_unlocked(ctx, &st, s);
        }
        hr
    }

    /// HRESULT (const RECT *dirty_rect)
    // Wine: dlls/d3d9/texture.c d3d9_texture_2d_AddDirtyRect
    #[win32_derive::dllexport(nolock)]
    pub fn AddDirtyRect(ctx: &mut Context, this: u32, dirty_rect: u32) -> u32 {
        note("IDirect3DTexture9::AddDirtyRect");
        super::add_dirty_rect(ctx, this, 0, dirty_rect)
    }
}

/// IDirect3DCubeTexture9: 22 methods.
pub mod IDirect3DCubeTexture9 {
    use super::*;

    com_methods!(
        "IDirect3DCubeTexture9",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "SetPrivateData",
            "GetPrivateData",
            "FreePrivateData",
            "SetPriority",
            "GetPriority",
            "PreLoad",
            "GetType",
            "SetLOD",
            "GetLOD",
            "GetLevelCount",
            "SetAutoGenFilterType",
            "GetAutoGenFilterType",
            "GenerateMipSubLevels",
            "GetLevelDesc",
            "GetCubeMapSurface",
            "LockRect",
            "UnlockRect",
            "AddDirtyRect",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d9/texture.c d3d9_texture_cube_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DCubeTexture9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/texture.c d3d9_texture_cube_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DCubeTexture9::AddRef");
        addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/texture.c d3d9_texture_cube_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DCubeTexture9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    // Wine: dlls/d3d9/texture.c d3d9_texture_cube_GetDevice
    #[win32_derive::dllexport(nolock)]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DCubeTexture9::GetDevice");
        let mut st = lock();
        let device = st.device;
        out_ref_locked(ctx, &mut st, ppDevice, device)
    }

    /// HRESULT (REFGUID guid; const void *data; DWORD data_size; DWORD flags)
    // Wine: dlls/d3d9/d3d9_main.c d3d9_resource_set_private_data
    #[win32_derive::dllexport(nolock)]
    pub fn SetPrivateData(
        ctx: &mut Context,
        this: u32,
        guid: u32,
        data: u32,
        data_size: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DCubeTexture9::SetPrivateData");
        set_private_data(ctx, this, guid, data, data_size, flags)
    }

    /// HRESULT (REFGUID refguid; void* pData; DWORD* pSizeOfData)
    // Wine: dlls/d3d9/d3d9_main.c d3d9_resource_get_private_data
    #[win32_derive::dllexport(nolock)]
    pub fn GetPrivateData(
        ctx: &mut Context,
        this: u32,
        refguid: u32,
        pData: u32,
        pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DCubeTexture9::GetPrivateData");
        get_private_data(ctx, this, refguid, pData, pSizeOfData)
    }

    /// HRESULT (REFGUID refguid)
    // Wine: dlls/d3d9/d3d9_main.c d3d9_resource_free_private_data
    #[win32_derive::dllexport(nolock)]
    pub fn FreePrivateData(ctx: &mut Context, this: u32, refguid: u32) -> u32 {
        note("IDirect3DCubeTexture9::FreePrivateData");
        free_private_data(ctx, this, refguid)
    }

    /// DWORD (DWORD PriorityNew)
    // Wine: dlls/wined3d/resource.c wined3d_resource_set_priority
    #[win32_derive::dllexport(nolock)]
    pub fn SetPriority(_ctx: &mut Context, this: u32, PriorityNew: u32) -> u32 {
        note("IDirect3DCubeTexture9::SetPriority");
        set_priority(this, PriorityNew)
    }

    /// DWORD ()
    // Wine: dlls/wined3d/resource.c wined3d_resource_get_priority
    #[win32_derive::dllexport(nolock)]
    pub fn GetPriority(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DCubeTexture9::GetPriority");
        get_priority(this)
    }

    /// void ()
    // Wine: dlls/d3d9/texture.c d3d9_texture_cube_PreLoad
    #[win32_derive::dllexport(nolock)]
    pub fn PreLoad(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DCubeTexture9::PreLoad");
        0
    }

    /// D3DRESOURCETYPE ()
    // Wine: dlls/d3d9/texture.c d3d9_texture_cube_GetType
    #[win32_derive::dllexport(nolock)]
    pub fn GetType(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DCubeTexture9::GetType");
        lock()
            .objects
            .get(&this)
            .and_then(|o| o.kind)
            .map_or(0, Kind::rtype)
    }

    /// DWORD (DWORD LODNew)
    // Wine: dlls/d3d9/texture.c d3d9_texture_cube_SetLOD
    #[win32_derive::dllexport(nolock)]
    pub fn SetLOD(_ctx: &mut Context, this: u32, LODNew: u32) -> u32 {
        note("IDirect3DCubeTexture9::SetLOD");
        super::set_lod(this, LODNew)
    }

    /// DWORD ()
    // Wine: dlls/d3d9/texture.c d3d9_texture_cube_GetLOD
    #[win32_derive::dllexport(nolock)]
    pub fn GetLOD(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DCubeTexture9::GetLOD");
        super::get_lod(this)
    }

    /// DWORD ()
    // Wine: dlls/d3d9/texture.c d3d9_texture_cube_GetLevelCount
    #[win32_derive::dllexport(nolock)]
    pub fn GetLevelCount(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DCubeTexture9::GetLevelCount");
        level_count(this)
    }

    /// HRESULT (D3DTEXTUREFILTERTYPE FilterType)
    // provenance: wine-informed dlls/d3d9/texture.c d3d9_texture_cube_SetAutoGenFilterType
    // Wine: dlls/d3d9/texture.c d3d9_texture_cube_SetAutoGenFilterType
    #[win32_derive::dllexport(nolock)]
    pub fn SetAutoGenFilterType(_ctx: &mut Context, this: u32, FilterType: u32) -> u32 {
        // Wine: dlls/d3d9/texture.c d3d9_texture_cube_SetAutoGenFilterType
        note("IDirect3DCubeTexture9::SetAutoGenFilterType");
        super::set_autogen_filter(this, FilterType)
    }

    // provenance: wine-informed dlls/d3d9/texture.c d3d9_texture_2d_GetAutoGenFilterType
    /// D3DTEXTUREFILTERTYPE ()
    #[win32_derive::dllexport(nolock)]
    pub fn GetAutoGenFilterType(_ctx: &mut Context, this: u32) -> u32 {
        // Wine: dlls/d3d9/texture.c d3d9_texture_cube_GetAutoGenFilterType
        note("IDirect3DCubeTexture9::GetAutoGenFilterType");
        super::autogen_filter(this)
    }

    // provenance: wine-informed dlls/d3d9/texture.c d3d9_texture_2d_GenerateMipSubLevels
    /// void ()
    #[win32_derive::dllexport(nolock)]
    pub fn GenerateMipSubLevels(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DCubeTexture9::GenerateMipSubLevels");
        // Wine: dlls/d3d9/texture.c d3d9_texture_2d_GenerateMipSubLevels
        super::gen_auto_mipmap(ctx, &mut lock(), this);
        0
    }

    /// HRESULT (UINT Level; D3DSURFACE_DESC* pDesc)
    // Wine: dlls/d3d9/texture.c d3d9_texture_cube_GetLevelDesc
    #[win32_derive::dllexport(nolock)]
    pub fn GetLevelDesc(ctx: &mut Context, this: u32, Level: u32, pDesc: u32) -> u32 {
        note("IDirect3DCubeTexture9::GetLevelDesc");
        let st = lock();
        match level_locked(&st, this, 0, Level) {
            Some(surface) => surface_desc_locked(ctx, &st, surface, pDesc),
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (D3DCUBEMAP_FACES FaceType; UINT Level; IDirect3DSurface9** ppCubeMapSurface)
    // Wine: dlls/d3d9/texture.c d3d9_texture_cube_GetCubeMapSurface
    #[win32_derive::dllexport(nolock)]
    pub fn GetCubeMapSurface(
        ctx: &mut Context,
        this: u32,
        FaceType: u32,
        Level: u32,
        ppCubeMapSurface: u32,
    ) -> u32 {
        note("IDirect3DCubeTexture9::GetCubeMapSurface");
        let mut st = lock();
        match level_locked(&st, this, FaceType, Level) {
            Some(surface) => out_ref_locked(ctx, &mut st, ppCubeMapSurface, surface),
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (D3DCUBEMAP_FACES face; UINT level; D3DLOCKED_RECT *locked_rect; const RECT *rect; DWORD flags)
    // Wine: dlls/d3d9/texture.c d3d9_texture_cube_LockRect
    #[win32_derive::dllexport(nolock)]
    pub fn LockRect(
        ctx: &mut Context,
        this: u32,
        face: u32,
        level: u32,
        locked_rect: u32,
        rect: u32,
        _flags: u32,
    ) -> u32 {
        note("IDirect3DCubeTexture9::LockRect");
        let mut st = lock();
        match level_locked(&st, this, face, level) {
            Some(surface) => lock_rect_locked(ctx, &mut st, surface, locked_rect, rect, _flags),
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (D3DCUBEMAP_FACES FaceType; UINT Level)
    #[win32_derive::dllexport(nolock)]
    pub fn UnlockRect(_ctx: &mut Context, this: u32, FaceType: u32, Level: u32) -> u32 {
        note("IDirect3DCubeTexture9::UnlockRect");
        // Wine: dlls/d3d9/texture.c d3d9_texture_cube_UnlockRect (an invalid face or level:
        // D3DERR_INVALIDCALL; else the surface's UnlockRect)
        let mut st = lock();
        match level_locked(&st, this, FaceType, Level) {
            Some(s) => {
                let hr = unlock_rect_hr_locked(&mut st, s);
                if hr == S_OK {
                    return S_OK;
                }
                // Wine: dlls/d3d9/tests/device.c test_lockrect_invalid: D3D9 returns D3D_OK when
                // unlocking an already-unlocked lockable cube texture via IDirect3DCubeTexture9,
                // whereas D3D8 (dlls/d3d8/tests/device.c:5954) returns D3DERR_INVALIDCALL.
                let lockable = st.objects.get(&s).is_some_and(|o| !o.unlockable);
                if !st.d3d8 && lockable {
                    S_OK
                } else {
                    D3DERR_INVALIDCALL
                }
            }
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (D3DCUBEMAP_FACES face; const RECT *dirty_rect)
    // Wine: dlls/d3d9/texture.c d3d9_texture_cube_AddDirtyRect
    #[win32_derive::dllexport(nolock)]
    pub fn AddDirtyRect(ctx: &mut Context, this: u32, face: u32, dirty_rect: u32) -> u32 {
        note("IDirect3DCubeTexture9::AddDirtyRect");
        super::add_dirty_rect(ctx, this, face, dirty_rect)
    }
}

/// IDirect3DVolumeTexture9: 22 methods.
pub mod IDirect3DVolumeTexture9 {
    use super::*;

    com_methods!(
        "IDirect3DVolumeTexture9",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "SetPrivateData",
            "GetPrivateData",
            "FreePrivateData",
            "SetPriority",
            "GetPriority",
            "PreLoad",
            "GetType",
            "SetLOD",
            "GetLOD",
            "GetLevelCount",
            "SetAutoGenFilterType",
            "GetAutoGenFilterType",
            "GenerateMipSubLevels",
            "GetLevelDesc",
            "GetVolumeLevel",
            "LockBox",
            "UnlockBox",
            "AddDirtyBox",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d9/texture.c d3d9_texture_3d_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DVolumeTexture9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/texture.c d3d9_texture_3d_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolumeTexture9::AddRef");
        addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/texture.c d3d9_texture_3d_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolumeTexture9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    // Wine: dlls/d3d9/texture.c d3d9_texture_3d_GetDevice
    #[win32_derive::dllexport(nolock)]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DVolumeTexture9::GetDevice");
        let mut st = lock();
        let device = st.device;
        out_ref_locked(ctx, &mut st, ppDevice, device)
    }

    /// HRESULT (REFGUID guid; const void *data; DWORD data_size; DWORD flags)
    // Wine: dlls/d3d9/d3d9_main.c d3d9_resource_set_private_data
    #[win32_derive::dllexport(nolock)]
    pub fn SetPrivateData(
        ctx: &mut Context,
        this: u32,
        guid: u32,
        data: u32,
        data_size: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DVolumeTexture9::SetPrivateData");
        set_private_data(ctx, this, guid, data, data_size, flags)
    }

    /// HRESULT (REFGUID refguid; void* pData; DWORD* pSizeOfData)
    // Wine: dlls/d3d9/d3d9_main.c d3d9_resource_get_private_data
    #[win32_derive::dllexport(nolock)]
    pub fn GetPrivateData(
        ctx: &mut Context,
        this: u32,
        refguid: u32,
        pData: u32,
        pSizeOfData: u32,
    ) -> u32 {
        note("IDirect3DVolumeTexture9::GetPrivateData");
        get_private_data(ctx, this, refguid, pData, pSizeOfData)
    }

    /// HRESULT (REFGUID refguid)
    // Wine: dlls/d3d9/d3d9_main.c d3d9_resource_free_private_data
    #[win32_derive::dllexport(nolock)]
    pub fn FreePrivateData(ctx: &mut Context, this: u32, refguid: u32) -> u32 {
        note("IDirect3DVolumeTexture9::FreePrivateData");
        free_private_data(ctx, this, refguid)
    }

    /// DWORD (DWORD PriorityNew)
    // Wine: dlls/wined3d/resource.c wined3d_resource_set_priority
    #[win32_derive::dllexport(nolock)]
    pub fn SetPriority(_ctx: &mut Context, this: u32, PriorityNew: u32) -> u32 {
        note("IDirect3DVolumeTexture9::SetPriority");
        set_priority(this, PriorityNew)
    }

    /// DWORD ()
    // Wine: dlls/wined3d/resource.c wined3d_resource_get_priority
    #[win32_derive::dllexport(nolock)]
    pub fn GetPriority(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolumeTexture9::GetPriority");
        get_priority(this)
    }

    /// void ()
    // Wine: dlls/d3d9/texture.c d3d9_texture_3d_PreLoad
    #[win32_derive::dllexport(nolock)]
    pub fn PreLoad(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DVolumeTexture9::PreLoad");
        0
    }

    /// D3DRESOURCETYPE ()
    // Wine: dlls/d3d9/texture.c d3d9_texture_3d_GetType
    #[win32_derive::dllexport(nolock)]
    pub fn GetType(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolumeTexture9::GetType");
        lock()
            .objects
            .get(&this)
            .and_then(|o| o.kind)
            .map_or(0, Kind::rtype)
    }

    /// DWORD (DWORD LODNew)
    // Wine: dlls/d3d9/texture.c d3d9_texture_3d_SetLOD
    #[win32_derive::dllexport(nolock)]
    pub fn SetLOD(_ctx: &mut Context, this: u32, LODNew: u32) -> u32 {
        note("IDirect3DVolumeTexture9::SetLOD");
        super::set_lod(this, LODNew)
    }

    /// DWORD ()
    // Wine: dlls/d3d9/texture.c d3d9_texture_3d_GetLOD
    #[win32_derive::dllexport(nolock)]
    pub fn GetLOD(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolumeTexture9::GetLOD");
        super::get_lod(this)
    }

    /// DWORD ()
    // Wine: dlls/d3d9/texture.c d3d9_texture_3d_GetLevelCount
    #[win32_derive::dllexport(nolock)]
    pub fn GetLevelCount(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVolumeTexture9::GetLevelCount");
        level_count(this)
    }

    // provenance: wine-informed dlls/d3d9/texture.c d3d9_texture_3d_SetAutoGenFilterType
    /// HRESULT (D3DTEXTUREFILTERTYPE FilterType)
    #[win32_derive::dllexport(nolock)]
    pub fn SetAutoGenFilterType(_ctx: &mut Context, _this: u32, _FilterType: u32) -> u32 {
        // Wine: dlls/d3d9/texture.c d3d9_texture_3d_SetAutoGenFilterType
        note("IDirect3DVolumeTexture9::SetAutoGenFilterType");
        D3DERR_INVALIDCALL
    }

    // provenance: wine-informed dlls/d3d9/texture.c d3d9_texture_3d_GetAutoGenFilterType
    /// D3DTEXTUREFILTERTYPE ()
    #[win32_derive::dllexport(nolock)]
    pub fn GetAutoGenFilterType(_ctx: &mut Context, _this: u32) -> u32 {
        // Wine: dlls/d3d9/texture.c d3d9_texture_3d_GetAutoGenFilterType
        note("IDirect3DVolumeTexture9::GetAutoGenFilterType");
        super::D3DTEXF_NONE
    }

    /// void ()
    // Wine: dlls/d3d9/texture.c d3d9_texture_3d_GenerateMipSubLevels
    #[win32_derive::dllexport(nolock)]
    pub fn GenerateMipSubLevels(_ctx: &mut Context, _this: u32) -> u32 {
        note("IDirect3DVolumeTexture9::GenerateMipSubLevels");
        0
    }

    /// HRESULT (UINT Level; D3DVOLUME_DESC *pDesc)
    // Wine: dlls/d3d9/texture.c d3d9_texture_3d_GetLevelDesc
    #[win32_derive::dllexport(nolock)]
    pub fn GetLevelDesc(ctx: &mut Context, this: u32, Level: u32, pDesc: u32) -> u32 {
        note("IDirect3DVolumeTexture9::GetLevelDesc");
        let st = lock();
        match level_locked(&st, this, 0, Level) {
            Some(surface) => surface_desc_locked(ctx, &st, surface, pDesc),
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (UINT Level; IDirect3DVolume9** ppVolumeLevel)
    // Wine: dlls/d3d9/texture.c d3d9_texture_3d_GetVolumeLevel
    #[win32_derive::dllexport(nolock)]
    pub fn GetVolumeLevel(ctx: &mut Context, this: u32, Level: u32, ppVolumeLevel: u32) -> u32 {
        note("IDirect3DVolumeTexture9::GetVolumeLevel");
        let mut st = lock();
        match level_locked(&st, this, 0, Level) {
            Some(volume) => out_ref_locked(ctx, &mut st, ppVolumeLevel, volume),
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (UINT level; D3DLOCKED_BOX *locked_box; const D3DBOX *box; DWORD flags)
    // Wine: dlls/d3d9/texture.c d3d9_texture_3d_LockBox
    #[win32_derive::dllexport(nolock)]
    pub fn LockBox(
        ctx: &mut Context,
        this: u32,
        level: u32,
        locked_box: u32,
        box_: u32,
        flags: u32,
    ) -> u32 {
        note("IDirect3DVolumeTexture9::LockBox");
        let mut st = lock();
        match level_locked(&st, this, 0, level) {
            Some(volume) => lock_box_locked(ctx, &mut st, volume, locked_box, box_, flags),
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (UINT Level)
    #[win32_derive::dllexport(nolock)]
    pub fn UnlockBox(_ctx: &mut Context, this: u32, Level: u32) -> u32 {
        note("IDirect3DVolumeTexture9::UnlockBox");
        // Wine: dlls/d3d9/texture.c d3d9_texture_3d_UnlockBox (an invalid level:
        // D3DERR_INVALIDCALL)
        let mut st = lock();
        match level_locked(&st, this, 0, Level) {
            Some(volume) => unlock_box_locked(&mut st, volume),
            None => D3DERR_INVALIDCALL,
        }
    }

    /// HRESULT (const D3DBOX *dirty_box)
    // Wine: dlls/d3d9/texture.c d3d9_texture_3d_AddDirtyBox
    #[win32_derive::dllexport(nolock)]
    pub fn AddDirtyBox(ctx: &mut Context, this: u32, dirty_box: u32) -> u32 {
        note("IDirect3DVolumeTexture9::AddDirtyBox");
        super::add_dirty_box(ctx, this, dirty_box)
    }
}

/// IDirect3DVertexDeclaration9: 5 methods.
pub mod IDirect3DVertexDeclaration9 {
    use super::*;

    com_methods!(
        "IDirect3DVertexDeclaration9",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "GetDeclaration",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d9/vertexdeclaration.c d3d9_vertex_declaration_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DVertexDeclaration9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/vertexdeclaration.c d3d9_vertex_declaration_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVertexDeclaration9::AddRef");
        addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/vertexdeclaration.c d3d9_vertex_declaration_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVertexDeclaration9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    // Wine: dlls/d3d9/vertexdeclaration.c d3d9_vertex_declaration_GetDevice
    #[win32_derive::dllexport(nolock)]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DVertexDeclaration9::GetDevice");
        let mut st = lock();
        let device = st.device;
        out_ref_locked(ctx, &mut st, ppDevice, device)
    }

    /// HRESULT (D3DVERTEXELEMENT9*; UINT* pNumElements)
    #[win32_derive::dllexport(nolock)]
    pub fn GetDeclaration(ctx: &mut Context, this: u32, a0: u32, pNumElements: u32) -> u32 {
        note("IDirect3DVertexDeclaration9::GetDeclaration");
        // provenance: wine-informed dlls/d3d9/vertexdeclaration.c d3d9_vertex_declaration_GetDeclaration
        // Wine: dlls/d3d9/vertexdeclaration.c d3d9_vertex_declaration_GetDeclaration
        let blob = lock()
            .objects
            .get(&this)
            .map(|o| o.blob.clone())
            .unwrap_or_default();
        out_elements(ctx, &blob, a0, pNumElements)
    }
}

/// IDirect3DVertexShader9: 5 methods.
pub mod IDirect3DVertexShader9 {
    use super::*;

    com_methods!(
        "IDirect3DVertexShader9",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "GetFunction",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d9/shader.c d3d9_vertexshader_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DVertexShader9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/shader.c d3d9_vertexshader_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVertexShader9::AddRef");
        addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/shader.c d3d9_vertexshader_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DVertexShader9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    // Wine: dlls/d3d9/shader.c d3d9_vertexshader_GetDevice
    #[win32_derive::dllexport(nolock)]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DVertexShader9::GetDevice");
        let mut st = lock();
        let device = st.device;
        out_ref_locked(ctx, &mut st, ppDevice, device)
    }

    /// HRESULT (void*; UINT* pSizeOfData)
    #[win32_derive::dllexport(nolock)]
    pub fn GetFunction(ctx: &mut Context, this: u32, a0: u32, pSizeOfData: u32) -> u32 {
        note("IDirect3DVertexShader9::GetFunction");
        // provenance: wine-informed dlls/d3d9/shader.c d3d9_vertexshader_GetFunction
        // Wine: dlls/d3d9/shader.c d3d9_vertexshader_GetFunction (wined3d_shader_get_byte_code)
        let blob = lock()
            .objects
            .get(&this)
            .map(|o| o.blob.clone())
            .unwrap_or_default();
        out_bytecode(ctx, &blob, a0, pSizeOfData)
    }
}

/// IDirect3DPixelShader9: 5 methods.
pub mod IDirect3DPixelShader9 {
    use super::*;

    com_methods!(
        "IDirect3DPixelShader9",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "GetFunction",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d9/shader.c d3d9_pixelshader_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DPixelShader9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/shader.c d3d9_pixelshader_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DPixelShader9::AddRef");
        addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/shader.c d3d9_pixelshader_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DPixelShader9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    // Wine: dlls/d3d9/shader.c d3d9_pixelshader_GetDevice
    #[win32_derive::dllexport(nolock)]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DPixelShader9::GetDevice");
        let mut st = lock();
        let device = st.device;
        out_ref_locked(ctx, &mut st, ppDevice, device)
    }

    /// HRESULT (void*; UINT* pSizeOfData)
    #[win32_derive::dllexport(nolock)]
    pub fn GetFunction(ctx: &mut Context, this: u32, a0: u32, pSizeOfData: u32) -> u32 {
        note("IDirect3DPixelShader9::GetFunction");
        // provenance: wine-informed dlls/d3d9/shader.c d3d9_pixelshader_GetFunction
        // Wine: dlls/d3d9/shader.c d3d9_pixelshader_GetFunction (wined3d_shader_get_byte_code)
        let blob = lock()
            .objects
            .get(&this)
            .map(|o| o.blob.clone())
            .unwrap_or_default();
        out_bytecode(ctx, &blob, a0, pSizeOfData)
    }
}

/// IDirect3DStateBlock9: 6 methods.
pub mod IDirect3DStateBlock9 {
    use super::*;

    com_methods!(
        "IDirect3DStateBlock9",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "Capture",
            "Apply",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d9/stateblock.c d3d9_stateblock_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DStateBlock9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/stateblock.c d3d9_stateblock_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DStateBlock9::AddRef");
        addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/stateblock.c d3d9_stateblock_Release
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DStateBlock9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    // Wine: dlls/d3d9/stateblock.c d3d9_stateblock_GetDevice
    #[win32_derive::dllexport(nolock)]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DStateBlock9::GetDevice");
        let mut st = lock();
        let device = st.device;
        out_ref_locked(ctx, &mut st, ppDevice, device)
    }

    /// HRESULT ()
    #[win32_derive::dllexport(nolock)]
    pub fn Capture(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DStateBlock9::Capture");
        if super::tracing() {
            log::info!("trace IDirect3DStateBlock9::Capture {this:#x}");
        }
        // Wine: d3d9/stateblock.c d3d9_stateblock_Capture: D3DERR_INVALIDCALL while the device
        // records.
        let mut deferred = Deferred::default();
        {
            let mut st = lock();
            if st.recording.is_some() {
                return D3DERR_INVALIDCALL;
            }
            let Some(mut b) = st.stateblocks.remove(&this) else {
                return D3DERR_INVALIDCALL;
            };
            let mut refs = Vec::new();
            b.capture(&st, &mut refs);
            st.stateblocks.insert(this, b);
            for (old, new) in refs {
                rebind_locked(ctx, &mut st, old, new, &mut deferred);
            }
        }
        drain_com_releases(ctx, deferred);
        S_OK
    }

    /// HRESULT ()
    #[win32_derive::dllexport(nolock)]
    pub fn Apply(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DStateBlock9::Apply");
        if super::tracing() {
            log::info!("trace IDirect3DStateBlock9::Apply {this:#x}");
        }
        // Wine: d3d9_stateblock_Apply: D3DERR_INVALIDCALL while the device records.
        let mut deferred = Deferred::default();
        let changed = {
            let mut st = lock();
            if st.recording.is_some() {
                return D3DERR_INVALIDCALL;
            }
            let Some(b) = st.stateblocks.remove(&this) else {
                return D3DERR_INVALIDCALL;
            };
            let mut refs = Vec::new();
            let changed = b.apply(&mut st, &mut refs);
            st.stateblocks.insert(this, b);
            for (old, new) in refs {
                rebind_locked(ctx, &mut st, old, new, &mut deferred);
            }
            changed
        };
        drain_com_releases(ctx, deferred);
        for (state, value) in changed {
            flag_render_state(state, value);
        }
        S_OK
    }
}

/// IDirect3DQuery9: 8 methods.
pub mod IDirect3DQuery9 {
    use super::*;

    com_methods!(
        "IDirect3DQuery9",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDevice",
            "GetType",
            "GetDataSize",
            "Issue",
            "GetData",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    pub fn new(ctx: &mut Context) -> u32 {
        com::new_object_ptr(ctx, DLL, std::ptr::addr_of_mut!(VTABLE), EXPORTS)
    }

    /// HRESULT (REFIID riid; void** ppvObject)
    // Wine: dlls/d3d9/query.c d3d9_query_QueryInterface
    #[win32_derive::dllexport(nolock)]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DQuery9::QueryInterface");
        query_interface(ctx, this, riid, ppvObject)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/query.c d3d9_query_AddRef
    #[win32_derive::dllexport(nolock)]
    pub fn AddRef(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DQuery9::AddRef");
        addref(this)
    }

    /// ULONG ()
    // Wine: dlls/d3d9/query.c d3d9_query_Release (the last release destroys the query, its
    // issued state with it)
    #[win32_derive::dllexport(nolock)]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DQuery9::Release");
        release(ctx, this)
    }

    /// HRESULT (struct IDirect3DDevice9** ppDevice)
    // Wine: dlls/d3d9/query.c d3d9_query_GetDevice
    #[win32_derive::dllexport(nolock)]
    pub fn GetDevice(ctx: &mut Context, _this: u32, ppDevice: u32) -> u32 {
        note("IDirect3DQuery9::GetDevice");
        let mut st = lock();
        let device = st.device;
        out_ref_locked(ctx, &mut st, ppDevice, device)
    }

    /// D3DQUERYTYPE ()
    // Wine: dlls/d3d9/query.c d3d9_query_GetType
    #[win32_derive::dllexport(nolock)]
    pub fn GetType(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DQuery9::GetType");
        lock().objects.get(&this).map_or(0, |o| o.format)
    }

    /// DWORD ()
    // Wine: dlls/d3d9/query.c d3d9_query_GetDataSize
    #[win32_derive::dllexport(nolock)]
    pub fn GetDataSize(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DQuery9::GetDataSize");
        // D3DQUERYTYPE_TIMESTAMP(FREQ) are 8 bytes, VCACHE 24; the rest (EVENT, OCCLUSION) 4.
        match lock().objects.get(&this).map_or(0, |o| o.format) {
            10 | 12 => 8,
            4 => 24,
            _ => 4,
        }
    }

    /// HRESULT (DWORD dwIssueFlags)
    #[win32_derive::dllexport(nolock)]
    // An occlusion query counts the samples drawn between D3DISSUE_BEGIN and D3DISSUE_END:
    // none when nothing was drawn (Wine's test_occlusion_query), else a full screen of them (the
    // samples aren't counted: faked).
    // Wine: dlls/wined3d/query.c wined3d_query_issue, occlusion_query_ops_issue
    // provenance: wine-informed dlls/wined3d/query.c wined3d_query_issue
    pub fn Issue(_ctx: &mut Context, this: u32, dwIssueFlags: u32) -> u32 {
        note("IDirect3DQuery9::Issue");
        const D3DISSUE_END: u32 = 1;
        const D3DISSUE_BEGIN: u32 = 2;
        let mut st = lock();
        let draws = st.draws;
        let samples = st.draw_samples;
        let occlusion = st.objects.get(&this).is_some_and(|o| o.format == 9);
        let q = st.queries.entry(this).or_insert((draws, samples, None));
        if dwIssueFlags & D3DISSUE_BEGIN != 0 {
            // Building until its END: the last result is gone (wined3d's QUERY_BUILDING).
            q.0 = draws;
            q.1 = samples;
            q.2 = None;
        }
        if dwIssueFlags & D3DISSUE_END != 0 {
            let value = if !occlusion {
                1
            } else if samples > q.1 {
                // Hardware occlusion queries (GL ARB_occlusion_query / WebGPU occlusionQuerySet)
                // are tracked as a separate ticket.
                crate::faked::faked!(
                    "d3d9",
                    "occlusion query: viewport area per draw instead of hardware sample count"
                );
                samples.saturating_sub(q.1)
            } else if draws > q.0 {
                crate::faked::faked!(
                    "d3d9",
                    "occlusion query: a full screen of samples whenever anything was drawn"
                );
                1280 * 720
            } else {
                0
            };
            q.2 = Some(value);
        }
        S_OK
    }

    /// HRESULT (void* pData; DWORD dwSize; DWORD dwGetDataFlags)
    #[win32_derive::dllexport(nolock)]
    pub fn GetData(
        ctx: &mut Context,
        this: u32,
        pData: u32,
        dwSize: u32,
        _dwGetDataFlags: u32,
    ) -> u32 {
        note("IDirect3DQuery9::GetData");
        // Every issued query is done at once: an event has happened (TRUE), an occlusion query
        // has its Issue's count. One never ended: Wine's d3d9_query_GetData answers S_OK with
        // the buffer cleared and its first data-size bytes 0xdd (wined3d's
        // WINED3DERR_INVALIDCALL for a query not started).
        // provenance: wine-informed dlls/d3d9/query.c d3d9_query_GetData
        // Wine: dlls/wined3d/query.c wined3d_query_get_data copies min(size, the query's data
        // size) bytes, nothing past them (it zeroed all dwSize bytes and stored 4 whatever
        // dwSize was); the memcpy into a buffer outside the memory faults (guest::bad_pointer,
        // D3DERR_INVALIDCALL).
        // Begun and not yet ended: building, S_FALSE (wined3d_query_get_data's QUERY_BUILDING).
        let issued = lock().queries.get(&this).map(|q| q.2);
        if issued == Some(None) {
            return S_FALSE;
        }
        let Some(value) = issued.flatten() else {
            if pData != 0 {
                let n = GetDataSize(ctx, this).min(dwSize) as usize;
                // (A size past 64K is written as 64K: no query's data is near it.)
                let mut b = vec![0u8; dwSize.min(0x1_0000) as usize];
                if let Some(head) = b.get_mut(..n) {
                    head.fill(0xdd);
                }
                if !crate::guest::write_user(&mut ctx.memory, pData, &b) {
                    crate::guest::bad_pointer("IDirect3DQuery9::GetData", pData);
                    return D3DERR_INVALIDCALL;
                }
            }
            return S_OK;
        };
        if pData != 0 && dwSize != 0 {
            let mut out = [0u8; 24];
            for (d, s) in out.iter_mut().zip(u64::to_le_bytes(value)) {
                *d = s;
            }
            // wined3d keeps an occlusion count as 64 bits and copies min(size, 8) bytes of it
            // (device.c:6723 reads both dwords); other queries their d3d9 data size. (The
            // format is read and the lock released first: GetDataSize takes the lock itself,
            // and a match on `lock()...` holds its guard through the arms: issue 1422's hang.)
            let format = lock().objects.get(&this).map_or(0, |o| o.format);
            let size = if format == 9 {
                8
            } else {
                GetDataSize(ctx, this)
            };
            let n = (dwSize as usize).min(size as usize);
            if !crate::guest::write_user(&mut ctx.memory, pData, out.get(..n).unwrap_or(&[])) {
                crate::guest::bad_pointer("IDirect3DQuery9::GetData", pData);
                return D3DERR_INVALIDCALL;
            }
        }
        S_OK
    }
}

#[cfg(test)]
mod edge_tests;
#[cfg(test)]
mod edge_tests_color_fill;
#[cfg(test)]
mod edge_tests_ddcov;
#[cfg(test)]
mod edge_tests_format_refusals;
#[cfg(test)]
mod edge_tests_review;
#[cfg(test)]
mod edge_tests_scene;
#[cfg(test)]
mod edge_tests_validate_filter;
#[cfg(test)]
mod ffp_fog_z_tests;
#[cfg(test)]
mod ffp_legacy_lighting_tests;
#[cfg(test)]
mod fog_source_tests;
#[cfg(test)]
mod stateblock_tests;
#[cfg(all(test, not(target_family = "wasm")))]
mod tests_canvas_frames;
/// Byte size of a `D3DDECLTYPE` element (for software vertex processing strides/copies).
fn decl_elem_bytes(ty: u8) -> u32 {
    match ty {
        0 => 4,                    // FLOAT1
        1 => 8,                    // FLOAT2
        2 => 12,                   // FLOAT3
        3 => 16,                   // FLOAT4
        4..=6 => 4,                // D3DCOLOR, UBYTE4, SHORT2
        7 | 10 | 12 | 16 => 8,     // SHORT4, SHORT4N, USHORT4N, FLOAT16_4
        8 | 9 | 11 | 13..=15 => 4, // UBYTE4N, SHORT2N, USHORT2N, UDEC3, DEC3N, FLOAT16_2
        _ => 0,
    }
}

// provenance: wine-port dlls/wined3d/device.c process_vertices_strided (LGPL-2.1-or-later)
/// Clip-space guard test and viewport transform for software `ProcessVertices`.
#[allow(clippy::too_many_arguments)]
fn clip_and_viewport_vertex(
    clip: [f32; 4],
    do_clip: bool,
    vx: f32,
    vy: f32,
    vw: f32,
    vh: f32,
    min_z: f32,
    max_z: f32,
) -> (f32, f32, f32, f32) {
    const EPS: f32 = 1e-6;
    let [x, y, z, w] = clip;
    let unclipped = !do_clip
        || (-w - EPS < x
            && x <= w + EPS
            && -w - EPS < y
            && y <= w + EPS
            && -EPS < z
            && z <= w + EPS
            && w > EPS);
    if unclipped && w != 0.0 {
        let inv_w = 1.0 / w;
        (
            (x * inv_w) * (vw * 0.5) + (vw * 0.5) + vx,
            -(y * inv_w) * (vh * 0.5) + (vh * 0.5) + vy,
            (z * inv_w) * (max_z - min_z) + min_z,
            inv_w,
        )
    } else {
        ((x + w) * 0.5, (y + w) * 0.5, z, w)
    }
}

/// Run once, when ProcessVertices has its buffers' addresses and hasn't read a vertex yet.
#[cfg(test)]
static TEST_VERTICES_FOUND: std::sync::Mutex<Option<Box<dyn FnOnce() + Send>>> =
    std::sync::Mutex::new(None);

// provenance: wine-informed dlls/wined3d/device.c process_vertices_strided
/// Software fixed-function vertex processing into a destination vertex buffer.
// Wine: dlls/d3d9/device.c d3d9_device_ProcessVertices, dlls/wined3d/device.c
// wined3d_device_process_vertices / process_vertices_strided
fn process_vertices(
    ctx: &mut Context,
    src_start: u32,
    dst_index: u32,
    vertex_count: u32,
    dst_buf: u32,
    vdecl: u32,
    flags: u32,
) -> u32 {
    use glbackend::{Element, mat_mul, rs, transform4};
    use shader::usage;

    const D3DPV_DONOTCOPYDATA: u32 = 1;
    if dst_buf == 0 {
        return D3DERR_INVALIDCALL;
    }

    // One lock from here to the last vertex: another thread that rebinds a stream and releases its
    // buffer, or releases the destination, frees memory that is read or written here.
    let mut st = lock();
    let st = &mut *st;
    // The destination's and sources' layouts and the pipeline's state.
    let (
        dst_elems,
        dst_stride,
        dst_size,
        src_elems,
        streams,
        viewport,
        mvp_mats,
        blends,
        do_clip,
        lighting,
        point_size_bits,
        vs_bound,
    ) = {
        let Some(dst_obj) = st
            .objects
            .get(&dst_buf)
            .filter(|o| o.kind == Some(Kind::VertexBuffer))
        else {
            return D3DERR_INVALIDCALL;
        };
        let (dst_elems, dst_stride) = if vdecl != 0 {
            let Some(decl_obj) = st
                .objects
                .get(&vdecl)
                .filter(|o| o.kind == Some(Kind::VertexDeclaration))
            else {
                return D3DERR_INVALIDCALL;
            };
            let elems = glbackend::decl_elements(&decl_obj.blob);
            let stride = elems
                .iter()
                .map(|e| e.offset.saturating_add(decl_elem_bytes(e.ty)))
                .max()
                .unwrap_or(0);
            (elems, stride)
        } else if dst_obj.format != 0 {
            glbackend::fvf_elements(dst_obj.format)
        } else {
            return D3DERR_INVALIDCALL;
        };
        if dst_elems.is_empty() || dst_stride == 0 {
            return D3DERR_INVALIDCALL;
        }
        let src_elems = match st.objects.get(&st.vertex_declaration) {
            Some(o) if st.vertex_declaration != 0 && st.use_decl => {
                glbackend::decl_elements(&o.blob)
            }
            _ => glbackend::fvf_elements(st.fvf).0,
        };
        let streams = st.streams.clone();
        let viewport = st.viewport;
        let world0 = st.transforms.get(&256).copied().unwrap_or(IDENTITY);
        let view = st.transforms.get(&2).copied().unwrap_or(IDENTITY);
        let proj = st.transforms.get(&3).copied().unwrap_or(IDENTITY);
        let vp_mat = mat_mul(&view, &proj);
        let blends = match st.render_states.get(rs::VERTEXBLEND).copied().unwrap_or(0) {
            1 => 1usize,
            2 => 2,
            3 => 3,
            _ => 0,
        };
        let mut mvp_mats = [IDENTITY; 4];
        mvp_mats[0] = mat_mul(&world0, &vp_mat);
        for (i, slot) in mvp_mats.iter_mut().enumerate().skip(1).take(blends) {
            let w = st
                .transforms
                .get(&256u32.wrapping_add(i as u32))
                .copied()
                .unwrap_or(IDENTITY);
            *slot = mat_mul(&w, &vp_mat);
        }
        let do_clip = st.render_states.get(rs::CLIPPING).copied().unwrap_or(1) != 0;
        let lighting = st.render_states.get(rs::LIGHTING).copied().unwrap_or(0) != 0;
        let point_size_bits = st
            .render_states
            .get(rs::POINTSIZE)
            .copied()
            .unwrap_or(1.0f32.to_bits());
        let vs_bound = st.vertex_shader != 0
            && st
                .objects
                .get(&st.vertex_shader)
                .is_some_and(|o| o.kind == Some(Kind::VertexShader) && !o.blob.is_empty());
        (
            dst_elems,
            dst_stride,
            dst_obj.size,
            src_elems,
            streams,
            viewport,
            mvp_mats,
            blends,
            do_clip,
            lighting,
            point_size_bits,
            vs_bound,
        )
    };

    if vertex_count == 0 {
        return S_OK;
    }

    let Some(dst_byte_off) = dst_index.checked_mul(dst_stride) else {
        return D3DERR_INVALIDCALL;
    };
    let Some(total_dst_bytes) = vertex_count.checked_mul(dst_stride) else {
        return D3DERR_INVALIDCALL;
    };
    if dst_byte_off
        .checked_add(total_dst_bytes)
        .is_none_or(|end| end > dst_size)
    {
        return D3DERR_INVALIDCALL;
    }

    // Never write past a declared output element's byte size: refuse compact/non-standard output
    // element types cleanly before writing any vertex bytes.
    let copy_data_pre = flags & 1 == 0;
    for de in &dst_elems {
        let supported = match (de.usage, de.index) {
            (usage::POSITIONT, 0) => de.ty == 3, // D3DDECLTYPE_FLOAT4 (16 bytes)
            (usage::POSITION, 0) => matches!(de.ty, 2 | 3), // FLOAT3 (12) or FLOAT4 (16)
            (usage::PSIZE, 0) if copy_data_pre => de.ty == 0, // FLOAT1 (4 bytes)
            (usage::NORMAL, 0) if copy_data_pre => de.ty == 2, // FLOAT3 (12 bytes)
            (usage::COLOR, 0 | 1) if copy_data_pre => de.ty == 4, // D3DCOLOR (4 bytes)
            (usage::TEXCOORD, _) if copy_data_pre => decl_elem_bytes(de.ty) > 0,
            _ => true,
        };
        if !supported {
            crate::faked::faked!(
                "d3d9",
                "ProcessVertices: unsupported compact destination vertex element type refused"
            );
            return D3DERR_INVALIDCALL;
        }
    }

    if vs_bound {
        crate::faked::faked!(
            "d3d9",
            "ProcessVertices: programmable vertex shader ignored, using fixed-function transform"
        );
    }
    if lighting && dst_elems.iter().any(|e| e.usage == usage::COLOR) {
        crate::faked::faked!(
            "d3d9",
            "ProcessVertices: software FFP lighting not computed, copying source/material color"
        );
    }

    // Resolve destination and referenced source VB guest pointers.
    let Some((dst_base, _)) = object_data_locked(ctx, st, dst_buf) else {
        return D3DERR_INVALIDCALL;
    };
    let mut stream_mem: HashMap<u32, (u32, u32, u32, u32)> = HashMap::default();
    for e in &src_elems {
        if stream_mem.contains_key(&e.stream) {
            continue;
        }
        if let Some(&(vb, offset, stride)) = streams.get(&e.stream)
            && vb != 0
            && let Some((base, o)) = object_data_locked(ctx, st, vb)
        {
            stream_mem.insert(e.stream, (base, offset, stride, o.size));
        }
    }

    let find_src = |u: u8, idx: u8| -> Option<Element> {
        src_elems
            .iter()
            .copied()
            .find(|e| e.usage == u && e.index == idx)
    };
    let src_pos = find_src(usage::POSITION, 0);
    let src_post = find_src(usage::POSITIONT, 0);
    let src_bw = find_src(usage::BLENDWEIGHT, 0);
    if src_pos.is_none() && src_post.is_none() {
        return D3DERR_INVALIDCALL;
    }
    if let Some(pe) = src_pos.or(src_post)
        && !stream_mem.contains_key(&pe.stream)
    {
        return D3DERR_INVALIDCALL;
    }

    #[cfg(test)]
    {
        let hook = TEST_VERTICES_FOUND
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(hook) = hook {
            hook();
        }
    }

    let read_elem = |ctx: &Context, e: Element, v_idx: u32, len: u32| -> Option<Vec<u8>> {
        let &(base, s_off, stride, buf_size) = stream_mem.get(&e.stream)?;
        let rel = s_off
            .checked_add(v_idx.checked_mul(stride)?)?
            .checked_add(e.offset)?;
        if rel.checked_add(len).is_none_or(|end| end > buf_size) {
            return None;
        }
        let addr = base.checked_add(rel)?;
        crate::guest::bytes(&ctx.memory, addr, len as usize).map(|s| s.to_vec())
    };
    let read_f32 = |bytes: &[u8], i: usize| -> f32 {
        let start = i.saturating_mul(4);
        bytes
            .get(start..start.saturating_add(4))
            .and_then(|s| s.try_into().ok())
            .map_or(0.0, f32::from_le_bytes)
    };

    let vx = viewport[0] as f32;
    let vy = viewport[1] as f32;
    let vw = viewport[2] as f32;
    let vh = viewport[3] as f32;
    let min_z = f32::from_bits(viewport[4]);
    let max_z = f32::from_bits(viewport[5]);
    let copy_data = flags & D3DPV_DONOTCOPYDATA == 0;
    for i in 0..vertex_count {
        let Some(src_v) = src_start.checked_add(i) else {
            return D3DERR_INVALIDCALL;
        };
        let (sx, sy, sz, rhw) = if let Some(pe) = src_pos {
            let comps_bytes = if pe.ty == 3 { 16u32 } else { 12u32 };
            let Some(pb) = read_elem(ctx, pe, src_v, comps_bytes) else {
                return D3DERR_INVALIDCALL;
            };
            let p = [
                read_f32(&pb, 0),
                read_f32(&pb, 1),
                read_f32(&pb, 2),
                if comps_bytes == 16 {
                    read_f32(&pb, 3)
                } else {
                    1.0
                },
            ];
            let clip = if blends > 0 {
                let mut bw = [0.0f32; 4];
                if let Some(bwe) = src_bw {
                    let bw_len = decl_elem_bytes(bwe.ty);
                    if let Some(bb) = read_elem(ctx, bwe, src_v, bw_len) {
                        if bwe.ty == 4
                            && let [b0, b1, b2, b3, ..] = bb.as_slice()
                        {
                            // D3DCOLOR: B, G, R, A -> RGBA weights.
                            bw = [
                                *b2 as f32 / 255.0,
                                *b1 as f32 / 255.0,
                                *b0 as f32 / 255.0,
                                *b3 as f32 / 255.0,
                            ];
                        } else {
                            for (k, slot) in bw.iter_mut().take(blends).enumerate() {
                                *slot = read_f32(&bb, k);
                            }
                        }
                    }
                }
                let mut sum = 0.0f32;
                for w in bw.iter().take(blends) {
                    sum += *w;
                }
                if let Some(last) = bw.get_mut(blends) {
                    *last = 1.0 - sum;
                }
                let mut acc = [0.0f32; 4];
                for (mat, &weight) in mvp_mats.iter().zip(&bw).take(blends.saturating_add(1)) {
                    let c = transform4(mat, p);
                    for (a, cv) in acc.iter_mut().zip(c) {
                        *a += weight * cv;
                    }
                }
                acc
            } else {
                transform4(&mvp_mats[0], p)
            };
            clip_and_viewport_vertex(clip, do_clip, vx, vy, vw, vh, min_z, max_z)
        } else if let Some(pe) = src_post {
            let Some(pb) = read_elem(ctx, pe, src_v, 16) else {
                return D3DERR_INVALIDCALL;
            };
            (
                read_f32(&pb, 0),
                read_f32(&pb, 1),
                read_f32(&pb, 2),
                read_f32(&pb, 3),
            )
        } else {
            return D3DERR_INVALIDCALL;
        };

        let Some(dst_v_off) = dst_index
            .checked_add(i)
            .and_then(|idx| idx.checked_mul(dst_stride))
            .and_then(|off| dst_base.checked_add(off))
        else {
            return D3DERR_INVALIDCALL;
        };

        for de in &dst_elems {
            let Some(addr) = dst_v_off.checked_add(de.offset) else {
                return D3DERR_INVALIDCALL;
            };
            let [x0, x1, x2, x3] = sx.to_le_bytes();
            let [y0, y1, y2, y3] = sy.to_le_bytes();
            let [z0, z1, z2, z3] = sz.to_le_bytes();
            let [w0, w1, w2, w3] = rhw.to_le_bytes();
            let out16 = [
                x0, x1, x2, x3, y0, y1, y2, y3, z0, z1, z2, z3, w0, w1, w2, w3,
            ];
            let out12 = [x0, x1, x2, x3, y0, y1, y2, y3, z0, z1, z2, z3];
            let elem_max = decl_elem_bytes(de.ty) as usize;
            let write_bounded = |mem: &mut runtime::Memory, addr: u32, bytes: &[u8]| {
                if let Some(slice) = bytes.get(..bytes.len().min(elem_max)) {
                    let _ = crate::guest::write_bytes(mem, addr, slice);
                }
            };
            match (de.usage, de.index) {
                (usage::POSITIONT, 0) => {
                    write_bounded(&mut ctx.memory, addr, &out16);
                }
                (usage::POSITION, 0) => {
                    let bytes: &[u8] = if de.ty == 3 { &out16 } else { &out12 };
                    write_bounded(&mut ctx.memory, addr, bytes);
                }
                (usage::PSIZE, 0) if copy_data => {
                    let bytes = find_src(usage::PSIZE, 0)
                        .and_then(|se| read_elem(ctx, se, src_v, 4))
                        .unwrap_or_else(|| point_size_bits.to_le_bytes().to_vec());
                    write_bounded(&mut ctx.memory, addr, &bytes);
                }
                (usage::NORMAL, 0) if copy_data => {
                    if let Some(se) = find_src(usage::NORMAL, 0)
                        && let Some(bytes) = read_elem(ctx, se, src_v, 12)
                    {
                        write_bounded(&mut ctx.memory, addr, &bytes);
                    }
                }
                (usage::COLOR, idx @ (0 | 1)) if copy_data => {
                    let default = if idx == 0 { 0xffff_ffffu32 } else { 0u32 };
                    let bytes = find_src(usage::COLOR, idx)
                        .and_then(|se| read_elem(ctx, se, src_v, 4))
                        .unwrap_or_else(|| default.to_le_bytes().to_vec());
                    write_bounded(&mut ctx.memory, addr, &bytes);
                }
                (usage::TEXCOORD, idx) if copy_data => {
                    let want = decl_elem_bytes(de.ty);
                    if want > 0 {
                        let mut buf = vec![0u8; want as usize];
                        if let Some(se) = find_src(usage::TEXCOORD, idx) {
                            let have = decl_elem_bytes(se.ty).min(want);
                            if have > 0
                                && let Some(src_b) = read_elem(ctx, se, src_v, have)
                            {
                                for (d, &s) in buf.iter_mut().zip(&src_b) {
                                    *d = s;
                                }
                            }
                        }
                        let _ = crate::guest::write_bytes(&mut ctx.memory, addr, &buf);
                    }
                }
                _ => {}
            }
        }
    }

    note_locked_locked(st, dst_buf, dst_byte_off, total_dst_bytes, 0);
    unlock_buffer_locked(st, dst_buf);
    S_OK
}

#[cfg(test)]
mod tests_buffer_present;
#[cfg(test)]
mod tests_clear_stretch;
#[cfg(test)]
mod tests_clip_planes;
#[cfg(all(test, not(target_family = "wasm")))]
mod tests_d3d9_cs;
#[cfg(all(test, not(target_family = "wasm")))]
mod tests_d3d9_replica;
#[cfg(test)]
mod tests_depth_bias;
#[cfg(test)]
mod tests_depth_textures;
#[cfg(test)]
mod tests_device_conformance;
#[cfg(test)]
mod tests_dirty_lod_stretch;
#[cfg(test)]
mod tests_dirty_rect_mips;
#[cfg(test)]
mod tests_dx_review;
#[cfg(test)]
mod tests_ffp_fixes;
#[cfg(test)]
mod tests_float_color_fill;
#[cfg(test)]
mod tests_fog_caps;
#[cfg(test)]
mod tests_format_pitch;
#[cfg(test)]
mod tests_getdc_cube;
#[cfg(test)]
mod tests_l6v5u5;
#[cfg(test)]
mod tests_lockable_depth_faked;
#[cfg(test)]
mod tests_miptree_alignment;
#[cfg(test)]
mod tests_multidevice_view;
#[cfg(test)]
mod tests_point_sprites;
#[cfg(test)]
mod tests_present_cursor_validation;
#[cfg(test)]
mod tests_process_vertices;
#[cfg(test)]
mod tests_read_level_pitch;
#[cfg(test)]
mod tests_replica_unit;
#[cfg(test)]
mod tests_resource_validation;
#[cfg(test)]
mod tests_shader_conformance;
#[cfg(test)]
mod tests_shader_decl_validation;
#[cfg(test)]
mod tests_shader_fixes;
#[cfg(test)]
mod tests_sysmem_upload_gen;
#[cfg(test)]
mod tests_texcoord_transform;
#[cfg(test)]
mod tests_trace_frames;
#[cfg(test)]
mod tests_vertex_blend;

#[cfg(test)]
mod edge_tests_autogen;
#[cfg(test)]
mod edge_tests_bind_refs;
#[cfg(test)]
mod edge_tests_com;
#[cfg(test)]
mod edge_tests_device_refs;
#[cfg(test)]
mod edge_tests_device_teardown;
#[cfg(test)]
mod edge_tests_gdi_window;
#[cfg(test)]
mod edge_tests_gl_state;
#[cfg(test)]
mod edge_tests_instancing;
#[cfg(test)]
mod edge_tests_locks;
#[cfg(test)]
mod edge_tests_perf_swvp;
#[cfg(test)]
mod edge_tests_query_lock;
#[cfg(test)]
mod edge_tests_stubs;
#[cfg(test)]
mod edge_tests_surface_copy;
#[cfg(test)]
mod edge_tests_swapchain_fits;
#[cfg(test)]
mod edge_tests_unlock_autogen;
#[cfg(test)]
mod edge_tests_vidmem;
#[cfg(test)]
mod ffp_color_key_tests;
#[cfg(test)]
mod format_check_tests;
#[cfg(test)]
mod glsl_stage_uniform_tests;
#[cfg(test)]
mod pipeline_depth_tests;
#[cfg(all(test, not(target_family = "wasm")))]
mod present_probe_tests;
#[cfg(test)]
mod shader_arity_tests;

#[cfg(test)]
mod guest_range_tests {
    use super::*;

    /// IDirect3DQuery9::GetData copies min(dwSize, the query's data size) bytes and nothing past
    /// them (Wine: wined3d/query.c wined3d_query_get_data): a dwSize far past the guest memory
    /// with the 8 bytes of an occlusion count at its end is S_OK (it sliced dwSize bytes and
    /// panicked); a buffer outside the memory fails.
    #[test]
    fn query_get_data_copies_its_size() {
        let mut ctx = crate::test_util::context();
        let q = 0x7e_0001;
        lock().objects.insert(
            q,
            Object {
                format: 9,
                ..Default::default()
            },
        ); // OCCLUSION
        // Something drawn between BEGIN and END: a full screen of samples.
        IDirect3DQuery9::Issue(&mut ctx, q, 2);
        lock().draws += 1;
        IDirect3DQuery9::Issue(&mut ctx, q, 1);
        let end = ctx.memory.bytes.len() as u32;
        use IDirect3DQuery9::GetData;
        assert_eq!(GetData(&mut ctx, q, end - 8, 0x7fff_ffff, 0), S_OK);
        assert_eq!(ctx.memory.read::<u32>(end - 8), 1280 * 720);
        ctx.memory.write::<u32>(0x2000, 0xdddd_dddd);
        assert_eq!(GetData(&mut ctx, q, 0x2000, 2, 0), S_OK);
        assert_eq!(
            ctx.memory.read::<u32>(0x2000),
            0xdddd_0000 | (1280 * 720 & 0xffff)
        );
        assert_eq!(GetData(&mut ctx, q, end - 2, 4, 0), D3DERR_INVALIDCALL);
        lock().objects.remove(&q);
        lock().queries.remove(&q);
    }

    /// GetFunction (Wine: wined3d/shader.c wined3d_shader_get_byte_code): NULL data stores the
    /// size; a *size smaller than the byte code is D3DERR_INVALIDCALL with *size left as it was
    /// (not D3DERR_MOREDATA); a big enough one copies the code and leaves *size. GetDeclaration
    /// (d3d9/vertexdeclaration.c) stores the count either way. A destination past the guest
    /// memory fails instead of slicing past it.
    #[test]
    fn get_function_and_declaration() {
        let mut ctx = crate::test_util::context();
        let s = 0x7e_0002;
        let code = vec![0xab; 12];
        lock().objects.insert(
            s,
            Object {
                blob: code.clone(),
                ..Default::default()
            },
        );
        use IDirect3DVertexShader9::GetFunction;
        let (size, data) = (0x2000, 0x2100);
        ctx.memory.write::<u32>(size, 0);
        assert_eq!(GetFunction(&mut ctx, s, 0, size), S_OK);
        assert_eq!(ctx.memory.read::<u32>(size), 12);
        ctx.memory.write::<u32>(size, 11);
        assert_eq!(GetFunction(&mut ctx, s, data, size), D3DERR_INVALIDCALL);
        assert_eq!(ctx.memory.read::<u32>(size), 11);
        ctx.memory.write::<u32>(size, 64);
        assert_eq!(GetFunction(&mut ctx, s, data, size), S_OK);
        assert_eq!(ctx.memory.read::<u32>(size), 64);
        assert_eq!(ctx.memory.read::<[u8; 12]>(data), [0xab; 12]);
        let end = ctx.memory.bytes.len() as u32;
        assert_eq!(GetFunction(&mut ctx, s, end - 4, size), D3DERR_INVALIDCALL);

        use IDirect3DVertexDeclaration9::GetDeclaration;
        let decl = 0x7e_0003;
        lock().objects.insert(
            decl,
            Object {
                blob: vec![0; 16],
                ..Default::default()
            },
        );
        assert_eq!(GetDeclaration(&mut ctx, decl, 0, size), S_OK);
        assert_eq!(ctx.memory.read::<u32>(size), 2);
        assert_eq!(
            GetDeclaration(&mut ctx, decl, end - 8, size),
            D3DERR_INVALIDCALL
        );
        for k in [s, decl] {
            lock().objects.remove(&k);
        }
    }

    /// GetAdapterIdentifier: Wine's d3d9_GetAdapterIdentifier stores into the caller's
    /// structure; one running past the guest memory fails instead of slicing past it.
    #[test]
    fn adapter_identifier_buffer() {
        let mut ctx = crate::test_util::context();
        let end = ctx.memory.bytes.len() as u32;
        use IDirect3D9::GetAdapterIdentifier;
        assert_eq!(
            GetAdapterIdentifier(&mut ctx, 0, 0, 0, end - 1000),
            D3DERR_INVALIDCALL
        );
        assert_eq!(GetAdapterIdentifier(&mut ctx, 0, 0, 0, 0x2000), S_OK);
        assert_eq!(ctx.memory.read::<[u8; 16]>(0x2000), *b"theseus_d3d9.dll");
        assert_eq!(ctx.memory.read::<u32>(0x2000 + 1064), 0x10de);
    }
}

#[cfg(test)]
mod nolock_d3d9_tests;
