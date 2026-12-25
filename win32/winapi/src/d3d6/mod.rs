//! DirectDraw 4 and Direct3D 3 (the DirectX 6 interfaces: IDirectDraw4, IDirectDrawSurface4,
//! IDirect3D3, IDirect3DDevice3, IDirect3DViewport3, IDirect3DTexture2, IDirect3DVertexBuffer),
//! as a front end on the Direct3D 9 device (d3d9): one object model and one renderer (GL
//! natively, WebGL 2 in the browser) for both.
//!
//! - A DirectDraw surface is a d3d9 object keyed by its interface pointer: the primary surface,
//!   its back buffer and 3D-device surfaces are render targets (GL), a Z-buffer is a depth
//!   stencil surface, a texture is a d3d9 texture (its mip levels its children), and other
//!   surfaces live in guest memory. Direct3D 3's device state is d3d9's (`d3d9::State`):
//!   render states, texture stage and sampler states (DirectX 6's texture stage states
//!   13-21 are d3d9's sampler states), the viewport, the bound textures and render target.
//! - Drawing: pre-transformed vertices (D3DFVF_XYZRHW, the TLVERTEX of the games of 1998-2000)
//!   and untransformed ones through d3d9's fixed-function pipeline, from the program's memory
//!   (DrawPrimitive) or a vertex buffer's.
//! - Lock of a render target reads it back from GL when GL drew into it since the last read
//!   (16-bit formats included); Unlock marks it written, and GL takes the guest copy at its
//!   next use. Games of this era draw their 2D (menus, HUD, text) so, into the back buffer.
//! - Blt: color and depth fills, copies between surfaces on the GPU when the destination is in
//!   GL and no color key is involved, in guest memory otherwise.
//! - Flip (or a Blt to the primary surface) presents.
//!
//! The interfaces' methods are dynamic exports of the pseudo-DLL "d3d6" (lib.rs
//! DYNAMIC_EXPORTS; a program layout opts in with "dynamic d3d6"), so that ddraw's importers
//! keep their builtin numbering. The factories (DirectDrawCreate, DirectDrawEnumerateA) are
//! winapi::d3d6's; a program that loads ddraw.dll by name names them in its layer file as
//! ddraw's dynamic exports (e.g. deusex-web thief/thief.layer). The Direct3D 7 half
//! (IDirectDraw7/IDirectDrawSurface7, IDirect3D7/IDirect3DDevice7) can share the surface code
//! here: its surface description is the same DDSURFACEDESC2.
//!
//! Semantics follow Wine's ddraw (LGPL; read, not linked). Interface layouts and argument
//! counts are generated from Wine's include/ddraw.h and d3d.h (deusex-web hitmanbm/gen_com.py).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

#![allow(non_snake_case)]

mod d3d;
mod ddraw;
#[cfg(test)]
mod edge_tests;
#[cfg(test)]
mod edge_tests_review;
mod process_vertices;
#[cfg(test)]
mod tests_batch_a;
#[cfg(test)]
mod tests_create_caps;
#[cfg(test)]
mod tests_ddraw7_refused;
#[cfg(test)]
mod tests_detach_implicit;
#[cfg(test)]
mod tests_device3_states;
#[cfg(test)]
mod tests_device_target;
#[cfg(test)]
mod tests_display_mode;
#[cfg(test)]
mod tests_enum_devices;
#[cfg(test)]
mod tests_enumerate;
#[cfg(test)]
mod tests_faked_stubs;
#[cfg(test)]
mod tests_flip_chain;
#[cfg(test)]
mod tests_flip_chain_cleanup;
#[cfg(test)]
mod tests_flip_review;
#[cfg(test)]
mod tests_flip_rotate;
#[cfg(test)]
mod tests_focus_window;
#[cfg(test)]
mod tests_get_surface_from_dc;
#[cfg(test)]
mod tests_legacy_lighting;
#[cfg(test)]
mod tests_manual_flip;
#[cfg(test)]
mod tests_manual_flip_zbuffer;
#[cfg(test)]
mod tests_mip_sublevel_caps;
#[cfg(test)]
mod tests_mipmap_clipper;
#[cfg(test)]
mod tests_nonsquare_mipcount;
#[cfg(test)]
mod tests_process_vertices;
#[cfg(test)]
mod tests_qi_versions;
#[cfg(test)]
mod tests_texture_load;
#[cfg(test)]
mod tests_viewport_get;
#[cfg(test)]
mod tests_viewports;
#[cfg(test)]
mod tests_zbuffer_formats;

pub use d3d::*;
pub use ddraw::*;

use std::collections::HashMap;

use runtime::{Cont, Context};

use crate::{
    d3d9::{self, Kind, Object, backend, fmt},
    kernel32,
    locked_state::LockedState,
};

pub const DLL: &str = "d3d6";

pub const DD_OK: u32 = 0;
pub const DDERR_GENERIC: u32 = 0x8000_4005;
pub const DDERR_INVALIDPARAMS: u32 = 0x8007_0057;
pub const DDERR_UNSUPPORTED: u32 = 0x8000_4001;
pub const DDERR_NOEXCLUSIVEMODE: u32 = 0x8876_00e1;
pub const DDERR_OUTOFMEMORY: u32 = 0x8007_000e;
pub const CLASS_E_NOAGGREGATION: u32 = 0x8004_0110;
pub const DDERR_NOTFOUND: u32 = 0x8876_00ff;
pub const DDERR_INVALIDOBJECT: u32 = 0x8876_0082;

/// MAKE_DDHRESULT(773) (Wine: include/d3d.h).
pub const D3DERR_VIEWPORTDATANOTSET: u32 = 0x8876_0305;
/// MAKE_DDHRESULT(774).
pub const D3DERR_VIEWPORTHASNODEVICE: u32 = 0x8876_0306;

/// D3DVERTEXBUFFERDESC dwCaps: the buffer was optimized (Wine: include/d3dtypes.h).
pub const D3DVBCAPS_OPTIMIZED: u32 = 0x8000_0000;
pub const DDERR_NOTLOCKED: u32 = 0x8876_0248;
/// MAKE_DDHRESULT(585) (Wine: include/ddraw.h).
pub const DDERR_CANTCREATEDC: u32 = 0x8876_0249;
/// MAKE_DDHRESULT(586).
pub const DDERR_NODC: u32 = 0x8876_024a;
/// MAKE_DDHRESULT(620).
pub const DDERR_DCALREADYCREATED: u32 = 0x8876_026c;
/// MAKE_DDHRESULT(100).
pub const DDERR_INVALIDCAPS: u32 = 0x8876_0064;
/// MAKE_DDHRESULT(582).
pub const DDERR_NOTFLIPPABLE: u32 = 0x8876_0246;
/// DDERR_SURFACEBUSY (MAKE_DDHRESULT(430)).
pub const DDERR_SURFACEBUSY: u32 = 0x8876_01ae;
/// MAKE_DDHRESULT(10).
pub const DDERR_CANNOTATTACHSURFACE: u32 = 0x8876_000a;
/// MAKE_DDHRESULT(20).
pub const DDERR_CANNOTDETACHSURFACE: u32 = 0x8876_0014;
/// MAKE_DDHRESULT(410).
pub const DDERR_SURFACEALREADYATTACHED: u32 = 0x8876_019a;
/// MAKE_DDHRESULT(450).
pub const DDERR_SURFACENOTATTACHED: u32 = 0x8876_01c2;
pub const E_NOINTERFACE: u32 = 0x8000_4002;
pub const E_NOTIMPL: u32 = 0x8000_4001;

// DDSURFACEDESC(2) flags.
pub const DDSD_CAPS: u32 = 1;
pub const DDSD_HEIGHT: u32 = 2;
pub const DDSD_WIDTH: u32 = 4;
pub const DDSD_PITCH: u32 = 8;
pub const DDSD_BACKBUFFERCOUNT: u32 = 0x20;
pub const DDSD_LPSURFACE: u32 = 0x800;
pub const DDSD_PIXELFORMAT: u32 = 0x1000;
pub const DDSD_CKSRCBLT: u32 = 0x1_0000;
pub const DDSD_MIPMAPCOUNT: u32 = 0x2_0000;
pub const DDSD_REFRESHRATE: u32 = 0x4_0000;

// DDSCAPS.
pub const DDSCAPS_BACKBUFFER: u32 = 4;
pub const DDSCAPS_COMPLEX: u32 = 8;
pub const DDSCAPS_FLIP: u32 = 0x10;
pub const DDSCAPS_FRONTBUFFER: u32 = 0x20;
pub const DDSCAPS_OFFSCREENPLAIN: u32 = 0x40;
pub const DDSCAPS_PRIMARYSURFACE: u32 = 0x200;
pub const DDSCAPS_SYSTEMMEMORY: u32 = 0x800;
pub const DDSCAPS_TEXTURE: u32 = 0x1000;
pub const DDSCAPS_3DDEVICE: u32 = 0x2000;
pub const DDSCAPS_VIDEOMEMORY: u32 = 0x4000;
pub const DDSCAPS_VISIBLE: u32 = 0x8000;
pub const DDSCAPS_ZBUFFER: u32 = 0x2_0000;
pub const DDSCAPS_MIPMAP: u32 = 0x40_0000;
pub const DDSCAPS_OVERLAY: u32 = 0x80;
/// DDSCAPS2_CUBEMAP.
pub const DDSCAPS2_CUBEMAP: u32 = 0x200;
/// DDSCAPS2_CUBEMAP_ALLFACES (POSITIVEX .. NEGATIVEZ).
pub const DDSCAPS2_CUBEMAP_ALLFACES: u32 = 0xfc00;
/// DDSCAPS2_TEXTUREMANAGE.
pub const DDSCAPS2_TEXTUREMANAGE: u32 = 0x10;
/// DDSCAPS2_D3DTEXTUREMANAGE.
pub const DDSCAPS2_D3DTEXTUREMANAGE: u32 = 0x2_0000;
/// DDSCAPS_WRITEONLY.
pub const DDSCAPS_WRITEONLY: u32 = 0x1_0000;
/// DDSCAPS_ALLOCONLOAD.
pub const DDSCAPS_ALLOCONLOAD: u32 = 0x400_0000;
/// DDSCAPS2_MIPMAPSUBLEVEL (ddraw.h; 0x1000 is DDSCAPS2_CUBEMAP_POSITIVEY, issue 1673).
pub const DDSCAPS2_MIPMAPSUBLEVEL: u32 = 0x1_0000;
pub const DDSCAPS_LOCALVIDMEM: u32 = 0x1000_0000;

// DDPIXELFORMAT flags.
pub const DDPF_ALPHAPIXELS: u32 = 1;
pub const DDPF_FOURCC: u32 = 4;
pub const DDPF_PALETTEINDEXED8: u32 = 0x20;
pub const DDPF_RGB: u32 = 0x40;
pub const DDPF_ZBUFFER: u32 = 0x400;
pub const DDPF_STENCILBUFFER: u32 = 0x4000;

// Lock flags.
pub const DDLOCK_READONLY: u32 = 0x10;
pub const DDLOCK_WRITEONLY: u32 = 0x20;

/// D3DUSAGE_RENDERTARGET / DEPTHSTENCIL, D3DPOOL_DEFAULT (d3d9's).
const USAGE_RT: u32 = 1;
const USAGE_DS: u32 = 2;

/// The bits per pixel each of MODES is reported at (EnumDisplayModes). Wine's
/// ddraw7_EnumDisplayModes (dlls/ddraw/ddraw.c) lists the display's modes in B8G8R8X8, B5G6R5
/// and P8, so an 8-bit palettized mode is there for programs that want one: the Dark Engine's
/// software renderer runs in it (Thief II's RGB-lit world draws only there: its 16-bit
/// software path leaves those surfaces black, under Wine on 16-bit too). 8 comes last, after
/// the modes reported before it was added.
pub const MODE_BPPS: [u32; 3] = [16, 32, 8];

/// The display modes reported (EnumDisplayModes), each at MODE_BPPS.
const MODES: [(u32, u32); 5] = [
    (640, 480),
    (800, 600),
    (1024, 768),
    (1280, 960),
    (1280, 1024),
];

/// A DirectDraw surface (keyed by its IDirectDrawSurface4 pointer).
#[derive(Debug, Default, Clone)]
pub struct Surf {
    pub refs: u32,
    /// DDSCAPS2 (caps, caps2).
    pub caps: u32,
    pub caps2: u32,
    pub width: u32,
    pub height: u32,
    /// The d3d9 format of its pixels.
    pub format: u32,
    /// The d3d9 object holding its pixels (what Lock hands out and GL draws into): the
    /// surface itself, or a texture's hidden level 0.
    pub obj: u32,
    /// Textures: the d3d9 texture to bind (the top level's surface).
    pub tex: u32,
    /// Attached surfaces (back buffer, Z-buffer, the next mip level), each holding a reference
    /// while attached.
    pub attached: Vec<u32>,
    /// Created as part of another surface (a flipping chain's back buffer, a mip level): its
    /// references count on that root, as in DirectDraw.
    pub root: u32,
    /// The source color key (low, high), if set.
    pub ckey: Option<[u32; 2]>,
    /// GL drew into it since its guest copy was last read back.
    pub gl_newer: bool,
    /// The flags of the current Lock (None: not locked).
    pub lock: Option<u32>,
    /// Its IDirect3DTexture2 and IDirectDrawGammaControl interfaces (0 until asked for).
    pub tex2: u32,
    pub gamma: u32,
    /// The IDirectDrawPalette attached (8-bit surfaces).
    pub palette: u32,
    /// The IDirectDrawClipper attached via SetClipper (0 if none).
    pub clipper: u32,
    /// The interfaces it was handed out as (IFACE_V1, IFACE_V4): this one object serves both,
    /// and their GetCaps differ in size (see IDirectDrawSurface4::GetCaps).
    pub ifaces: u8,
    /// A flipping chain's front buffer: its back buffer count (GetSurfaceDesc's
    /// dwBackBufferCount); 0 for any other surface.
    pub back_count: u32,
    /// Made by IDirectDraw::CreateSurface (Wine's surface version 1): such surfaces are the
    /// ones AddAttachedSurface would link into a flipping chain by hand.
    pub v1: bool,
    /// The DirectDraw interface pointer that created this surface (for GetDDInterface).
    pub creator_dd: u32,
    /// Next surface in a flipping ring (complex or manual AddAttachedSurface); 0 if none.
    pub flip_next: u32,
    /// Caps saved before entering a manual flipping ring (DDSCAPS_FRONTBUFFER stripped).
    pub saved_caps: u32,
    /// True on the first surface of a manual flipping ring (cannot be detached).
    pub flip_chain_start: bool,
    /// True if DDSD_BACKBUFFERCOUNT should be reported/updated on this surface.
    pub has_back_count: bool,
    /// IDirectDrawSurface7::SetPriority / SetLOD stored values.
    pub priority: u32,
    pub lod: u32,
}

/// Surf::ifaces: handed out as an IDirectDrawSurface (DDSCAPS, 4 bytes).
pub const IFACE_V1: u8 = 1;
/// Surf::ifaces: handed out as an IDirectDrawSurface4 (DDSCAPS2, 16 bytes).
pub const IFACE_V4: u8 = 2;

/// Record that `this` (and the surfaces attached to it: a flipping chain, mip levels) was
/// handed out as interface `iface` (IFACE_V1 or IFACE_V4).
pub fn note_iface(this: u32, iface: u8) {
    if iface == 0 {
        return;
    }
    let mut st = lock();
    let mut todo = vec![this];
    while let Some(s) = todo.pop() {
        if let Some(x) = st.surfaces.get_mut(&s) {
            if x.ifaces & iface != iface {
                x.ifaces |= iface;
                todo.extend(x.attached.iter().copied());
            }
        }
    }
}

/// A viewport (IDirect3DViewport3): D3DVIEWPORT2's fields, and the background color.
#[derive(Debug, Default, Clone, Copy)]
pub struct Viewport {
    pub refs: u32,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub min_z: f32,
    pub max_z: f32,
    /// D3DVIEWPORT2's clip volume (dvClipX, dvClipY, dvClipWidth, dvClipHeight).
    pub clip: [f32; 4],
    /// Which call set it last: 1 SetViewport (D3DVIEWPORT), 2 SetViewport2 (D3DVIEWPORT2), 0
    /// neither. ProcessVertices' clip space depends on it (Wine: viewport_activate).
    pub version: u8,
    /// D3DVIEWPORT's dvScaleX and dvScaleY.
    pub scale: [f32; 2],
    /// dvMinZ and dvMaxZ as given: min_z/max_z are clamped to 0..1 for rendering, while
    /// ProcessVertices uses these (ddraw4.c test_process_vertices: dvMinZ 3, dvMaxZ -2).
    pub raw_z: [f32; 2],
    /// The D3DVIEWPORT (version 1) or D3DVIEWPORT2 (version 2) as given: GetViewport and
    /// GetViewport2 return it, or the other version converted from it.
    pub raw: [u32; 11],
    pub set: bool,
    /// The background material's handle (SetBackground): Clear's color.
    pub background: u32,
}

/// A vertex buffer (IDirect3DVertexBuffer): its vertices in guest memory.
#[derive(Debug, Default, Clone, Copy)]
pub struct Vb {
    pub refs: u32,
    /// The creation description's dwCaps (D3DVBCAPS_*), plus D3DVBCAPS_OPTIMIZED once
    /// Optimize ran: what GetVertexBufferDesc reports (Wine: buffer->Caps).
    pub caps: u32,
    pub fvf: u32,
    pub count: u32,
    pub stride: u32,
    pub data: u32,
}

#[derive(Default)]
pub struct State {
    /// IDirectDraw, IDirectDraw2, IDirectDraw4, IDirect3D3 and IDirect3DDevice3
    /// interface pointers (one DirectDraw object; 0 until made), and the references held on each.
    pub ddraw1: u32,
    pub ddraw2: u32,
    pub ddraw4: u32,
    pub d3d3: u32,
    pub device: u32,
    /// The surface interface the device renders to, holding a reference on it (Wine:
    /// d3d_device's rt_iface, AddRef'd by d3d_device_init and SetRenderTarget, released when
    /// replaced or with the device); 0 for none.
    pub device_target: u32,
    pub refs: HashMap<u32, u32>,
    pub surfaces: HashMap<u32, Surf>,
    /// IDirect3DTexture2 and IDirectDrawGammaControl interface pointers, to their surface.
    pub tex2: HashMap<u32, u32>,
    pub gamma: HashMap<u32, u32>,
    pub viewports: HashMap<u32, Viewport>,
    pub vbs: HashMap<u32, Vb>,
    /// IDirectDrawPalette pointers, to their 256 entries (PALETTEENTRY).
    pub palettes: HashMap<u32, [[u8; 4]; 256]>,
    pub clippers: HashMap<u32, u32>,
    /// IDirect3DMaterial3 pointers (their handles too), to their D3DMATERIAL (20 dwords).
    pub materials: HashMap<u32, [u32; 20]>,
    /// IDirect3DDevice3's D3DLIGHTSTATE_MATERIAL (a material handle, 0 for none).
    pub light_material: u32,
    /// IDirect3DLight pointers, to their D3DLIGHT2 (20 dwords; kept only).
    pub lights: HashMap<u32, [u32; 20]>,
    /// The display mode (width, height, bits per pixel), once set.
    pub mode: Option<(u32, u32, u32)>,
    /// The window of DDSCL_EXCLUSIVE, while the object is in exclusive mode (Wine:
    /// ddraw->dest_window with DDSCL_EXCLUSIVE in cooperative_level): its procedure is ddraw's
    /// (crate::ddraw::focus_window).
    pub exclusive_window: Option<u32>,
    /// The DirectDraw object holding DDSCL_EXCLUSIVE (Wine: exclusive_ddraw), 0 for none; an
    /// object is `ddraw1` (the first) or one of `more_ddraws`.
    pub exclusive_owner: u32,
    /// The IDirectDraw pointers of the objects DirectDrawCreate made while the first was alive
    /// (Wine: every call makes its own object; issue 1566). They share this state and have their
    /// own reference count, mode to restore and exclusive mode.
    pub more_ddraws: Vec<u32>,
    /// The objects that set a display mode not restored since (Wine: DDRAW_RESTORE_MODE).
    pub restore_mode: Vec<u32>,
    /// A SetCooperativeLevel is running (Wine: DDRAW_SCL_RECURSIVE): one the program makes from
    /// a message it sends (WM_ACTIVATEAPP) returns DD_OK doing nothing.
    pub scl_recursive: bool,
    /// The exclusive window lost activation (Wine: DDRAW_DEVICE_STATE_LOST): only then does its
    /// WM_ACTIVATEAPP(TRUE) set the mode again (activate_app). An exclusive SetCooperativeLevel
    /// or the activation clears it.
    pub device_lost: bool,
    /// The primary surface and the back buffer of its flipping chain.
    pub primary: u32,
    /// The palette attached to the primary surface (SetPalette): an 8-bit mode's screen
    /// colors (Wine: the swapchain's palette, wined3d_swapchain_set_palette).
    pub screen_palette: u32,
    /// The surface last presented: what is on the screen.
    pub shown: u32,
    /// The device's render target as a surface (CreateDevice, SetRenderTarget): what
    /// GetRenderTarget hands back. d3d9's render_targets[0] holds the surface's object, which
    /// Flip moves to another surface of the chain, so it can't be mapped back to the surface.
    pub rt_surface: u32,
    /// The device's viewports (AddViewport) and the current one.
    pub device_viewports: Vec<u32>,
    pub viewport: u32,
    /// D3DRENDERSTATE_TEXTUREMAPBLEND, once the program sets it (Wine's legacy blending).
    pub map_blend: Option<u32>,
    /// D3DRENDERSTATE_TEXTUREHANDLE.
    pub texture_handle: u32,
    /// The gamma ramp (3 x 256 WORDs), if the program set one.
    pub ramp: Option<Vec<u16>>,
    /// The d3d9 device state is initialized (`ensure_device`).
    pub device_ready: bool,
    /// Render targets' guest pixels as of their last Unlock (see Shadow): Unlock uploads only
    /// the rows the program changed (the Dark Engine locks its back buffer three times a frame
    /// for 2D work over the 3D view, and its front buffer for every cursor draw).
    pub shadows: HashMap<u32, Shadow>,
    /// The rows of a writable Lock given a rectangle (surface -> first and last row): Unlock
    /// takes them as written without comparing.
    pub lock_rows: HashMap<u32, (u32, u32)>,
}

/// A copy of a render target's guest pixels kept across Locks, to find the rows a Lock without a
/// rectangle changed. It is refreshed only when the guest copy changed outside a Lock (a GL
/// read-back, a Blt or fill in guest memory: `valid` false), not copied whole at every Lock;
/// Unlock compares and copies just the rows that changed.
#[derive(Debug, Default)]
pub struct Shadow {
    data: u32,
    bytes: Vec<u8>,
    valid: bool,
}

impl Shadow {
    /// At Lock: make it the guest pixels `now` (at `data`) unless it is already. Whether it
    /// copied them.
    fn begin(&mut self, data: u32, now: &[u8]) -> bool {
        if self.valid && self.data == data && self.bytes.len() == now.len() {
            return false;
        }
        self.data = data;
        self.bytes.clear();
        self.bytes.extend_from_slice(now);
        self.valid = true;
        true
    }

    /// The row length for `height` rows, if `now` is the same size (else none: not comparable).
    fn pitch(&self, now: &[u8], height: u32) -> Option<usize> {
        let pitch = self.bytes.len().checked_div(height as usize)?;
        (pitch != 0 && now.len() == self.bytes.len()).then_some(pitch)
    }

    /// At Unlock: the first and last of `height` rows that differ from `now`, which it takes.
    fn end(&mut self, now: &[u8], height: u32) -> Option<(u32, u32)> {
        let Some(pitch) = self.pitch(now, height) else {
            self.valid = false;
            return Some((0, height.saturating_sub(1)));
        };
        let mut changed: Option<(u32, u32)> = None;
        for y in 0..height {
            let Some((n, b)) = rows(now, &mut self.bytes, y, pitch) else {
                break;
            };
            if n != b {
                changed = Some(changed.map_or((y, y), |(f, _)| (f, y)));
                for (d, s) in b.iter_mut().zip(n) {
                    *d = *s;
                }
            }
        }
        changed
    }

    /// At Unlock of a Lock of rows `y0..=y1`: take those rows from `now`.
    fn take_rows(&mut self, now: &[u8], height: u32, (y0, y1): (u32, u32)) {
        let Some(pitch) = self
            .pitch(now, height)
            .filter(|_| self.valid && y1 < height)
        else {
            self.valid = false;
            return;
        };
        for y in y0..=y1 {
            let Some((n, b)) = rows(now, &mut self.bytes, y, pitch) else {
                break;
            };
            for (d, s) in b.iter_mut().zip(n) {
                *d = *s;
            }
        }
    }
}

/// Row `y` (of `pitch` bytes) of `now` and of `shadow`, if both have it.
fn rows<'a, 'b>(
    now: &'a [u8],
    shadow: &'b mut [u8],
    y: u32,
    pitch: usize,
) -> Option<(&'a [u8], &'b mut [u8])> {
    let start = (y as usize).checked_mul(pitch)?;
    let end = start.checked_add(pitch)?;
    Some((now.get(start..end)?, shadow.get_mut(start..end)?))
}

/// GL's copy of `this` was read into its guest copy elsewhere (d3dim's depth read-back):
/// the guest copy is current again, as guest_pixels leaves it.
pub(crate) fn clear_gl_newer(this: u32) {
    if let Some(x) = lock().surfaces.get_mut(&this) {
        x.gl_newer = false;
    }
    shadow_stale(this);
}

/// The guest copy of `this` changed outside a Lock: its shadow is out of date.
fn shadow_stale(this: u32) {
    if let Some(sh) = lock().shadows.get_mut(&this) {
        sh.valid = false;
    }
}

static STATE: std::sync::Mutex<Option<State>> = std::sync::Mutex::new(None);

/// The display mode before the program sets one (SetDisplayMode): 640x480 at 16 bits, the
/// mode of the era's games. GetDisplayMode reports it and a primary surface takes it, so the
/// two agree (GetDisplayMode said 1024x768x32 while the primary was 640x480x16).
pub const DEFAULT_MODE: (u32, u32, u32) = (640, 480, 16);

/// The display mode: the program's (SetDisplayMode), else DEFAULT_MODE. Wine reports the
/// output's real mode before SetDisplayMode (dlls/ddraw/ddraw.c ddraw7_GetDisplayMode ->
/// wined3d_output_get_display_mode: the desktop's, 32 bits here as gdi32's BITSPIXEL); this
/// keeps 640x480x16 so a primary made before SetDisplayMode stays the size and depth the era's
/// games expect: a divergence, logged as faked (issue 500).
pub fn display_mode() -> (u32, u32, u32) {
    let mode = lock().mode;
    mode.unwrap_or_else(|| {
        crate::faked::faked!(
            "ddraw",
            "d3d6: before SetDisplayMode the display mode is 640x480x16, not the desktop's (Wine reports the desktop mode)"
        );
        DEFAULT_MODE
    })
}

pub fn lock() -> LockedState<State> {
    LockedState::from_or_init_ranked(
        &STATE,
        crate::gil::lock_audit::D3D6_D3D8,
        "d3d6::STATE",
        Default::default,
    )
}

fn note(name: &'static str) {
    crate::com::note(name);
}

fn heap_alloc(ctx: &mut Context, size: u32) -> u32 {
    let a = kernel32::lock()
        .process_heap
        .alloc(&mut ctx.memory, size.max(4));
    ctx.memory[a..][..size as usize].fill(0);
    a
}

fn heap_free(ctx: &mut Context, addr: u32) {
    kernel32::lock().process_heap.free(&mut ctx.memory, addr);
}

/// The first dword of a GUID (enough to tell the interfaces apart here).
fn iid(ctx: &Context, riid: u32) -> u32 {
    if riid == 0 {
        return 0;
    }
    ctx.memory.read::<u32>(riid)
}

/// The interface name (without "IID_") of the full IID at `riid`, if it is a known one.
fn iid_name(ctx: &Context, riid: u32) -> Option<&'static str> {
    let g: [u8; 16] = crate::Ptr::<[u8; 16]>::new(riid).read(&ctx.memory)?;
    let name = crate::faked::guid_name(&g)?;
    Some(name.strip_prefix("IID_").unwrap_or(name))
}

pub const IID_IUNKNOWN: u32 = 0x0000_0000;
pub const IID_IDIRECTDRAW: u32 = 0x6c14_db80;
pub const IID_IDIRECTDRAW2: u32 = 0xb3a6_f3e0;
pub const IID_IDIRECTDRAW4: u32 = 0x9c59_509a;
pub const IID_IDIRECTDRAW7: u32 = 0x15e6_5ec0;
pub const IID_IDIRECTDRAWSURFACE: u32 = 0x6c14_db81;
pub const IID_IDIRECTDRAWSURFACE2: u32 = 0x5780_5885;
pub const IID_IDIRECTDRAWSURFACE3: u32 = 0xda04_4e00;
pub const IID_IDIRECTDRAWSURFACE4: u32 = 0x0b2b_8630;
pub const IID_IDIRECTDRAWSURFACE7: u32 = 0x0667_5a80;
pub const IID_IDIRECTDRAWGAMMACONTROL: u32 = 0x69c1_1c3e;
pub const IID_IDIRECT3D3: u32 = 0xbb22_3240;
pub const IID_IDIRECT3DTEXTURE2: u32 = 0x9328_1502;
/// IID_IDirect3DHALDevice {84E63DE0-46AA-11CF-816F-0000C020156E}.
pub const IID_HAL_DEVICE: [u8; 16] = [
    0xe0, 0x3d, 0xe6, 0x84, 0xaa, 0x46, 0xcf, 0x11, 0x81, 0x6f, 0x00, 0x00, 0xc0, 0x20, 0x15, 0x6e,
];

/// Count a reference on a DirectDraw/Direct3D object (not a surface).
fn obj_addref(this: u32) -> u32 {
    let mut st = lock();
    let r = st.refs.entry(this).or_insert(1);
    *r += 1;
    *r
}

fn obj_release(this: u32) -> u32 {
    let mut st = lock();
    let r = st.refs.entry(this).or_insert(1);
    *r = r.saturating_sub(1);
    *r
}

fn out_ptr(ctx: &mut Context, pp: u32, v: u32) {
    if pp != 0 {
        ctx.memory.write::<u32>(pp, v);
    }
}

// ---- Pixel formats ----

/// The d3d9 format of a DDPIXELFORMAT (at `pf` in guest memory), or None if unsupported.
pub fn format_of_pf(ctx: &Context, pf: u32) -> Option<u32> {
    let [_size, flags, fourcc, bits, r, _g, _b, a]: [u32; 8] = ctx.memory.read(pf);
    if flags & DDPF_ZBUFFER != 0 {
        // dwZBufferBitDepth, dwStencilBitDepth (where dwRBitMask is), dwZBitMask...
        let stencil = r;
        return Some(match bits {
            16 => fmt::D16,
            _ if stencil != 0 => fmt::D24S8,
            _ => fmt::D24X8,
        });
    }
    if flags & DDPF_FOURCC != 0 {
        return Some(fourcc);
    }
    if flags & DDPF_PALETTEINDEXED8 != 0 {
        return Some(fmt::P8);
    }
    let alpha = flags & DDPF_ALPHAPIXELS != 0 && a != 0;
    Some(match (bits, r, alpha) {
        (16, 0xf800, _) => fmt::R5G6B5,
        (16, 0x7c00, true) => fmt::A1R5G5B5,
        (16, 0x7c00, false) => fmt::X1R5G5B5,
        (16, 0x0f00, true) => fmt::A4R4G4B4,
        (16, 0x0f00, false) => fmt::X4R4G4B4,
        (32, _, true) => fmt::A8R8G8B8,
        (32, _, false) => fmt::X8R8G8B8,
        (24, _, _) => fmt::R8G8B8,
        (8, 0xe0, _) => fmt::R3G3B2,
        _ => {
            log::warn!("d3d6: pixel format bits {bits} r {r:#x} a {a:#x} flags {flags:#x}");
            return None;
        }
    })
}

/// The DDPIXELFORMAT (8 dwords) of a d3d9 format.
pub fn pf_of_format(format: u32) -> [u32; 8] {
    let rgb = |bits, r, g, b, a: u32| {
        let flags = DDPF_RGB | if a != 0 { DDPF_ALPHAPIXELS } else { 0 };
        [32, flags, 0, bits, r, g, b, a]
    };
    match format {
        fmt::R5G6B5 => rgb(16, 0xf800, 0x07e0, 0x001f, 0),
        fmt::X1R5G5B5 => rgb(16, 0x7c00, 0x03e0, 0x001f, 0),
        fmt::A1R5G5B5 => rgb(16, 0x7c00, 0x03e0, 0x001f, 0x8000),
        fmt::A4R4G4B4 => rgb(16, 0x0f00, 0x00f0, 0x000f, 0xf000),
        fmt::X4R4G4B4 => rgb(16, 0x0f00, 0x00f0, 0x000f, 0),
        fmt::A8R8G8B8 => rgb(32, 0xff_0000, 0xff00, 0xff, 0xff00_0000),
        fmt::X8R8G8B8 => rgb(32, 0xff_0000, 0xff00, 0xff, 0),
        fmt::R8G8B8 => rgb(24, 0xff_0000, 0xff00, 0xff, 0),
        fmt::R3G3B2 => rgb(8, 0xe0, 0x1c, 0x03, 0),
        fmt::P8 => [32, DDPF_RGB | DDPF_PALETTEINDEXED8, 0, 8, 0, 0, 0, 0],
        fmt::D16 => [32, DDPF_ZBUFFER, 0, 16, 0, 0xffff, 0, 0],
        fmt::D24X8 => [32, DDPF_ZBUFFER, 0, 32, 0, 0xff_ffff, 0, 0],
        fmt::D24S8 => [
            32,
            DDPF_ZBUFFER | DDPF_STENCILBUFFER,
            0,
            32,
            8,
            0xff_ffff,
            0xff00_0000,
            0,
        ],
        f => [32, DDPF_FOURCC, f, 0, 0, 0, 0, 0],
    }
}

/// The format of the display at `bpp` bits per pixel.
fn display_format(bpp: u32) -> u32 {
    match bpp {
        16 => fmt::R5G6B5,
        8 => fmt::P8,
        _ => fmt::X8R8G8B8,
    }
}

/// A pixel of `format` (as stored in guest memory) as D3DCOLOR (A8R8G8B8).
pub fn to_argb(format: u32, v: u32) -> u32 {
    let x5 = |c: u32| (c << 3) | (c >> 2);
    let x6 = |c: u32| (c << 2) | (c >> 4);
    let x4 = |c: u32| c * 17;
    match format {
        fmt::R5G6B5 => 0xff00_0000 | x5((v >> 11) & 31) << 16 | x6((v >> 5) & 63) << 8 | x5(v & 31),
        fmt::X1R5G5B5 | fmt::A1R5G5B5 => {
            let a = if format == fmt::X1R5G5B5 || v & 0x8000 != 0 {
                0xff
            } else {
                0
            };
            a << 24 | x5((v >> 10) & 31) << 16 | x5((v >> 5) & 31) << 8 | x5(v & 31)
        }
        fmt::A4R4G4B4 | fmt::X4R4G4B4 => {
            let a = if format == fmt::X4R4G4B4 {
                0xff
            } else {
                x4((v >> 12) & 15)
            };
            a << 24 | x4((v >> 8) & 15) << 16 | x4((v >> 4) & 15) << 8 | x4(v & 15)
        }
        fmt::X8R8G8B8 => v | 0xff00_0000,
        _ => v,
    }
}

// ---- Surfaces ----

/// The d3d9 device state, initialized once a surface the GPU draws into exists (DirectDraw
/// creates its render targets before any Direct3D device): Direct3D's defaults, sized to the
/// display mode, and the GL backend.
pub(crate) fn ensure_device(ctx: &Context, width: u32, height: u32) {
    let mut st6 = lock();
    if st6.device_ready {
        return;
    }
    st6.device_ready = true;
    drop(st6);
    let mut st = d3d9::lock();
    d3d9::reset_states(&mut st, false, width, height);
    drop(st);
    backend::init(ctx.thread_id, width, height);
}

/// A new d3d9 object at `this` (the surface's interface pointer).
fn put_object(this: u32, kind: Kind, mut obj: Object) {
    obj.refs = 1;
    obj.kind = Some(kind);
    obj.implicit = true;
    d3d9::lock().objects.insert(this, obj);
}

/// Where a surface of `caps` in `format` keeps its pixels: a depth stencil or render target in
/// GL (d3d9 usage), or guest memory (0).
fn surface_usage(caps: u32, format: u32) -> u32 {
    if caps & DDSCAPS_ZBUFFER != 0 {
        USAGE_DS
    } else if format == fmt::P8 {
        // A palettized surface (an 8-bit mode's primary and back buffer) stays in guest
        // memory: GL can't draw into it or read it back as indices. It is shown through the
        // screen palette (the primary's, `screen_palette`), converted as it's uploaded.
        0
    } else if caps & (DDSCAPS_3DDEVICE | DDSCAPS_PRIMARYSURFACE | DDSCAPS_BACKBUFFER) != 0 {
        USAGE_RT
    } else {
        0
    }
}

/// Make a surface of `w` x `h` in `format`, its pixels where `usage` (render target, depth)
/// puts them. Returns its interface pointer.
fn new_surface(ctx: &mut Context, caps: u32, caps2: u32, w: u32, h: u32, format: u32) -> u32 {
    new_surface_as(ctx, caps, caps2, w, h, format, surface_usage(caps, format))
}

/// new_surface, its pixels kept as `usage` says (a flipping chain's buffers as its front's).
fn new_surface_as(
    ctx: &mut Context,
    caps: u32,
    caps2: u32,
    w: u32,
    h: u32,
    format: u32,
    usage: u32,
) -> u32 {
    let this = IDirectDrawSurface4::new(ctx);
    let kind = if caps & DDSCAPS_TEXTURE != 0 {
        Kind::Texture
    } else {
        Kind::Surface
    };
    put_object(this, kind, d3d9::surface(w, h, format, usage, 0, 0));
    lock().surfaces.insert(
        this,
        Surf {
            refs: 1,
            caps,
            caps2,
            width: w,
            height: h,
            format,
            obj: this,
            tex: if kind == Kind::Texture { this } else { 0 },
            ..Default::default()
        },
    );
    this
}

/// A surface whose pixels the GPU holds for another DirectDraw's surface (d3dim's bridge onto
/// crate::ddraw): a d3d9 object and its Surf, as `new_surface` makes, but with no
/// IDirectDrawSurface4 of its own (the program never sees it; its key is a heap word, which
/// d3d9::free releases with it). `caps` decides where its pixels live (surface_usage).
pub(crate) fn new_mirror(ctx: &mut Context, caps: u32, w: u32, h: u32, format: u32) -> u32 {
    let this = heap_alloc(ctx, 4);
    let usage = surface_usage(caps, format);
    let kind = if caps & DDSCAPS_TEXTURE != 0 {
        Kind::Texture
    } else {
        Kind::Surface
    };
    put_object(this, kind, d3d9::surface(w, h, format, usage, 0, 0));
    lock().surfaces.insert(
        this,
        Surf {
            refs: 1,
            caps,
            width: w,
            height: h,
            format,
            obj: this,
            tex: if kind == Kind::Texture { this } else { 0 },
            ..Default::default()
        },
    );
    this
}

/// Free a `new_mirror` surface.
pub(crate) fn free_mirror(ctx: &mut Context, this: u32) {
    free_surface(ctx, this);
}

/// CreateSurface from a DDSURFACEDESC2 (or DDSURFACEDESC: the fields used are at the same
/// offsets, the caps too). Returns the surface or an error.
pub fn create_surface(ctx: &mut Context, desc: u32) -> Result<u32, u32> {
    let flags = ctx.memory.read::<u32>(desc + 4);
    let size = ctx.memory.read::<u32>(desc);
    let mut h = ctx.memory.read::<u32>(desc + 8);
    let mut w = ctx.memory.read::<u32>(desc + 12);
    let back_count = ctx.memory.read::<u32>(desc + 20);
    let mip_count = ctx.memory.read::<u32>(desc + 24);
    let mut caps = ctx.memory.read::<u32>(desc + 104);
    let caps2 = if size >= 124 {
        ctx.memory.read::<u32>(desc + 108)
    } else {
        0
    };
    check_flip_caps(flags, caps, caps2, back_count)?;
    let mode = display_mode();
    let mut format = if flags & DDSD_PIXELFORMAT != 0 {
        format_of_pf(ctx, desc + 72).ok_or(DDERR_INVALIDPARAMS)?
    } else {
        display_format(mode.2)
    };
    if caps & DDSCAPS_ZBUFFER != 0 && flags & DDSD_PIXELFORMAT == 0 {
        // DDSURFACEDESC's dwZBufferBitDepth (DirectX 5 style).
        format = if ctx.memory.read::<u32>(desc + 24) == 16 {
            fmt::D16
        } else {
            fmt::D24X8
        };
    }
    if caps & DDSCAPS_PRIMARYSURFACE != 0 {
        (w, h) = (mode.0, mode.1);
        format = display_format(mode.2);
    }
    if w == 0 || h == 0 {
        log::warn!("d3d6: CreateSurface without a size (flags {flags:#x} caps {caps:#x})");
        return Err(DDERR_INVALIDPARAMS);
    }
    log::info!(
        "d3d6: CreateSurface {w}x{h} format {format:#x} caps {caps:#x} caps2 {caps2:#x} flags {flags:#x} back {back_count} mips {mip_count}"
    );
    if caps & (DDSCAPS_SYSTEMMEMORY | DDSCAPS_VIDEOMEMORY) == 0 {
        caps |= DDSCAPS_VIDEOMEMORY | DDSCAPS_LOCALVIDMEM;
    }
    if caps & DDSCAPS_PRIMARYSURFACE != 0 {
        ensure_device(ctx, w, h);
        // The primary is the screen: the window's GDI pixels (black, from a paint before
        // DirectDraw) must not be shown over its frames (user32 Window::flush), as ddraw's
        // primary does. THESEUS_D3D6_GDI_OVER=1 leaves them (to compare).
        if host::env_var("THESEUS_D3D6_GDI_OVER").is_none_or(|v| v == "0") {
            crate::user32::set_ddraw_primary();
        }
        // Wine: dlls/ddraw/ddraw.c ddraw_surface_create: DDSCAPS_FRONTBUFFER only on a flipping
        // chain's front (DDSCAPS_FLIP); a lone primary has none (surface.c: "DDSCAPS_FRONTBUFFER
        // is not actually set if there aren't any backbuffers").
        caps |= DDSCAPS_VISIBLE;
        if caps & DDSCAPS_FLIP != 0 {
            caps |= DDSCAPS_FRONTBUFFER;
        }
        let primary = new_surface(ctx, caps, caps2, w, h, format);
        lock().primary = primary;
        if caps & DDSCAPS_FLIP != 0 {
            make_flip_chain(ctx, primary, back_count);
        }
        return Ok(primary);
    }
    if caps & DDSCAPS_3DDEVICE != 0 {
        ensure_device(ctx, w, h);
    }
    let levels =
        if caps & DDSCAPS_TEXTURE != 0 && caps & DDSCAPS_MIPMAP != 0 && caps & DDSCAPS_COMPLEX != 0
        {
            // Wine: dlls/ddraw/surface.c ddraw_surface_create: without DDSCAPS_COMPLEX a mipmap
            // surface has 1 level; with DDSCAPS_COMPLEX, an explicit DDSD_MIPMAPCOUNT is clamped
            // by the larger side (w.max(h)), while the default stops when either side reaches 1
            // (w.min(h); ddraw2.c:7687-7690: 128x32 -> 6 levels).
            if flags & DDSD_MIPMAPCOUNT != 0 {
                // Wine: dlls/ddraw/surface.c ddraw_surface_create: explicit 0 mip count fails.
                if mip_count == 0 {
                    return Err(DDERR_INVALIDPARAMS);
                }
                let max_levels = 32u32.saturating_sub(w.max(h).max(1).leading_zeros()).max(1);
                mip_count.max(1).min(max_levels)
            } else {
                32u32.saturating_sub(w.min(h).max(1).leading_zeros()).max(1)
            }
        } else {
            1
        };
    if caps & DDSCAPS_FLIP != 0 {
        caps |= DDSCAPS_FRONTBUFFER;
    }
    let top = new_surface(ctx, caps, caps2, w, h, format);
    if caps & DDSCAPS_FLIP != 0 {
        make_flip_chain(ctx, top, back_count);
    }
    if levels > 1 {
        // A mip chain: the texture (`top`) gets children for its levels, level 0 a hidden
        // object of its own (Lock of the top surface locks it), the others surfaces of their
        // own, attached one to the next.
        let l0 = heap_alloc(ctx, 4);
        let mut o0 = d3d9::surface(w, h, format, 0, 0, top);
        o0.kind = Some(Kind::Surface);
        o0.refs = 1;
        o0.implicit = true;
        d3d9::lock().objects.insert(l0, o0);
        let mut children = vec![l0];
        let mut prev = top;
        for level in 1..levels {
            let (lw, lh) = ((w >> level).max(1), (h >> level).max(1));
            let sub = IDirectDrawSurface4::new(ctx);
            let mut o = d3d9::surface(lw, lh, format, 0, 0, top);
            o.kind = Some(Kind::Surface);
            o.refs = 1;
            o.implicit = true;
            d3d9::lock().objects.insert(sub, o);
            lock().surfaces.insert(
                sub,
                Surf {
                    refs: 1,
                    caps: caps & !DDSCAPS_PRIMARYSURFACE,
                    caps2: caps2 | DDSCAPS2_MIPMAPSUBLEVEL,
                    width: lw,
                    height: lh,
                    format,
                    obj: sub,
                    tex: top,
                    root: top,
                    ..Default::default()
                },
            );
            lock().surfaces.get_mut(&prev).unwrap().attached.push(sub);
            children.push(sub);
            prev = sub;
        }
        d3d9::lock().objects.get_mut(&top).unwrap().children = children;
        lock().surfaces.get_mut(&top).unwrap().obj = l0;
    }
    if flags & DDSD_CKSRCBLT != 0 {
        let key: [u32; 2] = ctx.memory.read(desc + 64);
        lock().surfaces.get_mut(&top).unwrap().ckey = Some(key);
    }
    Ok(top)
}

// provenance: wine-informed dlls/ddraw/surface.c ddraw_surface_create
/// CreateSurface's caps checks (Wine: dlls/ddraw/surface.c ddraw_surface_create): DDSCAPS_COMPLEX
/// needs DDSCAPS_FLIP, DDSCAPS_MIPMAP or a cube map; DDSD_MIPMAPCOUNT needs DDSCAPS_COMPLEX;
/// DDSCAPS_FLIP needs DDSCAPS_COMPLEX and a back buffer count (and isn't a cube map:
/// DDERR_INVALIDPARAMS); a back buffer count needs DDSCAPS_FLIP; a primary isn't a texture, and
/// its DDSCAPS_COMPLEX needs DDSCAPS_FLIP.
fn check_flip_caps(flags: u32, caps: u32, caps2: u32, back_count: u32) -> Result<(), u32> {
    let has_count = flags & DDSD_BACKBUFFERCOUNT != 0;
    let cube = caps2 & DDSCAPS2_CUBEMAP != 0;
    if caps & DDSCAPS_COMPLEX != 0 && caps & (DDSCAPS_FLIP | DDSCAPS_MIPMAP) == 0 && !cube {
        return Err(DDERR_INVALIDCAPS);
    }
    if flags & DDSD_MIPMAPCOUNT != 0 && caps & DDSCAPS_COMPLEX == 0 {
        return Err(DDERR_INVALIDCAPS);
    }
    if caps & DDSCAPS_FLIP != 0 {
        if !has_count || back_count == 0 || caps & DDSCAPS_COMPLEX == 0 {
            return Err(DDERR_INVALIDCAPS);
        }
        if cube {
            return Err(DDERR_INVALIDPARAMS);
        }
        // A flippable texture is made, as Windows makes one (ddraw1.c test_flip's
        // todo_wine_if: Wine refuses every flippable texture, a FIXME there; Microsoft's
        // behaviour wins). A flippable mipmapped texture is refused as Wine refuses it: test_flip
        // shows Windows making only plain ones, so Wine is what there is to go on.
        if caps & DDSCAPS_TEXTURE != 0 && caps & DDSCAPS_MIPMAP != 0 {
            return Err(DDERR_INVALIDCAPS);
        }
        if back_count > MAX_BACK_BUFFERS {
            crate::faked::faked!(
                "d3d6",
                "CreateSurface: a flipping chain of more than 64 back buffers is refused"
            );
            return Err(DDERR_INVALIDPARAMS);
        }
    } else if has_count {
        return Err(if cube {
            DDERR_INVALIDPARAMS
        } else {
            DDERR_INVALIDCAPS
        });
    }
    if caps & DDSCAPS_PRIMARYSURFACE != 0
        && (caps & DDSCAPS_TEXTURE != 0 || caps & DDSCAPS_COMPLEX != 0 && caps & DDSCAPS_FLIP == 0)
    {
        return Err(DDERR_INVALIDCAPS);
    }
    // Wine: dlls/ddraw/surface.c ddraw_surface_create, after the primary's checks, in its order:
    // both system and video memory; ALLOCONLOAD or MIPMAP without TEXTURE (a COMPLEX|FLIP|
    // MIPMAP surface is no flipping chain); cube map faces without CUBEMAP (INVALIDCAPS), a
    // cube map without faces (INVALIDPARAMS); TEXTUREMANAGE without TEXTURE or with a memory
    // flag; WRITEONLY without TEXTUREMANAGE.
    let managed = caps2 & (DDSCAPS2_TEXTUREMANAGE | DDSCAPS2_D3DTEXTUREMANAGE) != 0;
    if caps & (DDSCAPS_VIDEOMEMORY | DDSCAPS_SYSTEMMEMORY)
        == DDSCAPS_VIDEOMEMORY | DDSCAPS_SYSTEMMEMORY
    {
        return Err(DDERR_INVALIDCAPS);
    }
    if caps & (DDSCAPS_ALLOCONLOAD | DDSCAPS_MIPMAP) != 0 && caps & DDSCAPS_TEXTURE == 0 {
        return Err(DDERR_INVALIDCAPS);
    }
    if caps2 & DDSCAPS2_CUBEMAP_ALLFACES != 0 && !cube {
        return Err(DDERR_INVALIDCAPS);
    }
    if cube && caps2 & DDSCAPS2_CUBEMAP_ALLFACES == 0 {
        return Err(DDERR_INVALIDPARAMS);
    }
    if managed
        && (caps & DDSCAPS_TEXTURE == 0 || caps & (DDSCAPS_VIDEOMEMORY | DDSCAPS_SYSTEMMEMORY) != 0)
    {
        return Err(DDERR_INVALIDCAPS);
    }
    if caps & DDSCAPS_WRITEONLY != 0 && !managed {
        return Err(DDERR_INVALIDCAPS);
    }
    Ok(())
}

/// The most back buffers a flipping chain is made with.
const MAX_BACK_BUFFERS: u32 = 64;

// provenance: wine-informed dlls/ddraw/surface.c ddraw_surface_create
/// Make `front`'s `count` back buffers (Wine: dlls/ddraw/surface.c ddraw_surface_create): each
/// the front's description without VISIBLE, PRIMARYSURFACE and FRONTBUFFER, the first one
/// DDSCAPS_BACKBUFFER; each attached to the one before it and the last to the front, a ring
/// GetAttachedSurface(DDSCAPS_FLIP) walks. Their pixels are kept as the front's, and their
/// references count on the front (`root`).
fn make_flip_chain(ctx: &mut Context, front: u32, count: u32) {
    let Some(f) = surf(front) else {
        return;
    };
    let usage = surface_usage(f.caps, f.format);
    let base = f.caps
        & !(DDSCAPS_VISIBLE | DDSCAPS_PRIMARYSURFACE | DDSCAPS_FRONTBUFFER | DDSCAPS_BACKBUFFER);
    let mut prev = front;
    for i in 0..count {
        let caps = if i == 0 {
            base | DDSCAPS_BACKBUFFER
        } else {
            base
        };
        let back = new_surface_as(ctx, caps, f.caps2, f.width, f.height, f.format, usage);
        let mut st = lock();
        if let Some(b) = st.surfaces.get_mut(&back) {
            b.root = front;
        }
        if let Some(p) = st.surfaces.get_mut(&prev) {
            p.attached.push(back);
            p.flip_next = back;
        }
        prev = back;
    }
    let mut st = lock();
    if let Some(p) = st.surfaces.get_mut(&prev) {
        p.attached.push(front);
        p.flip_next = front;
    }
    if let Some(f) = st.surfaces.get_mut(&front) {
        f.back_count = count;
        f.has_back_count = true;
    }
}

/// Update `back_count` on the first non-implicit surface with `has_back_count` around `start`'s
/// flip ring.
// Wine: dlls/ddraw/surface.c surface_update_backbuffer_count
pub(crate) fn update_backbuffer_count(start: u32, inc: bool) {
    let mut st = lock();
    let mut cur = start;
    for _ in 0..=MAX_BACK_BUFFERS.saturating_add(4) {
        let next = match st.surfaces.get_mut(&cur) {
            Some(s) => {
                if s.root == 0 && s.has_back_count {
                    s.back_count = if inc {
                        s.back_count.wrapping_add(1)
                    } else {
                        s.back_count.wrapping_sub(1)
                    };
                    return;
                }
                s.flip_next
            }
            None => return,
        };
        if next == 0 || next == start {
            return;
        }
        cur = next;
    }
}

/// Detach any manually-attached flip-chain members following `surface` before `surface` is freed.
// Wine: dlls/ddraw/surface.c ddraw_surface_cleanup
fn detach_flip_members(ctx: &mut Context, surface: u32) {
    let limit = lock().surfaces.len().saturating_add(1);
    let mut cur = surface;
    for _ in 0..limit {
        let step = {
            let st = lock();
            let Some(s) = st.surfaces.get(&cur) else {
                break;
            };
            let n = s.flip_next;
            if n == 0 || n == surface {
                break;
            }
            let Some(ns) = st.surfaces.get(&n) else {
                break;
            };
            if ns.root == surface {
                // Walk past implicit buffers owned by `surface` so manually-attached
                // extra buffers chained after them are detached on release.
                Err(n)
            } else if ns.root != 0 || ns.flip_chain_start {
                break;
            } else {
                Ok(n)
            }
        };
        let next = match step {
            Err(implicit_next) => {
                cur = implicit_next;
                continue;
            }
            Ok(n) => n,
        };
        if detach_from_flip(ctx, cur, next) != DD_OK {
            break;
        }
        if surf(cur).is_some_and(|s| s.flip_next == next) {
            break;
        }
    }
}

/// Detach a manually-attached surface `a` from `this`'s flip ring.
// Wine: dlls/ddraw/surface.c ddraw_surface_delete_attached_surface
pub(crate) fn detach_from_flip(ctx: &mut Context, this: u32, a: u32) -> u32 {
    let (Some(t), Some(x)) = (surf(this), surf(a)) else {
        return DDERR_SURFACENOTATTACHED;
    };
    if !t.v1 || t.flip_next != a {
        return if t.flip_next == 0 {
            DDERR_CANNOTDETACHSURFACE
        } else {
            DDERR_SURFACENOTATTACHED
        };
    }
    if x.root != 0 || x.flip_chain_start {
        return DDERR_CANNOTDETACHSURFACE;
    }
    update_backbuffer_count(this, false);
    let next = x.flip_next;
    let a_front = x.caps & DDSCAPS_FRONTBUFFER != 0;
    {
        let mut st = lock();
        if next == this || next == 0 {
            if let Some(ts) = st.surfaces.get_mut(&this) {
                ts.attached.retain(|&y| y != a);
                ts.flip_chain_start = false;
                ts.flip_next = 0;
                ts.caps = ts.saved_caps;
            }
        } else {
            if let Some(ts) = st.surfaces.get_mut(&this) {
                ts.attached.retain(|&y| y != a);
                if !ts.attached.contains(&next) {
                    ts.attached.push(next);
                }
                ts.flip_next = next;
                if a_front {
                    ts.caps |= DDSCAPS_BACKBUFFER;
                }
            }
            if let Some(ns) = st.surfaces.get_mut(&next) {
                ns.caps &= !(DDSCAPS_FRONTBUFFER | DDSCAPS_BACKBUFFER);
                if a_front {
                    ns.caps |= DDSCAPS_FRONTBUFFER;
                } else {
                    ns.caps |= DDSCAPS_BACKBUFFER;
                }
            }
        }
        if let Some(xs) = st.surfaces.get_mut(&a) {
            xs.attached.retain(|&y| y != next && y != this);
            xs.caps = xs.saved_caps;
            xs.flip_next = 0;
        }
    }
    surface_release(ctx, a);
    refresh_screen_objects();
    DD_OK
}

/// A flipping chain's back buffers in order (none for a surface that isn't a chain's front):
/// from the front, each next flippable surface attached (GetAttachedSurface(DDSCAPS_FLIP)'s
/// walk), made with the chain, up to the front again.
pub fn flip_chain(front: u32) -> Vec<u32> {
    let mut out = Vec::new();
    let mut cur = front;
    while let Some(next) = surf(cur).and_then(|s| {
        s.attached.iter().copied().find(|a| {
            *a != front
                && surf(*a).is_some_and(|x| {
                    x.caps & DDSCAPS_FLIP != 0 && x.caps2 & DDSCAPS2_MIPMAPSUBLEVEL == 0
                })
        })
    }) {
        if out.contains(&next) || out.len() > MAX_BACK_BUFFERS as usize {
            break;
        }
        out.push(next);
        cur = next;
    }
    out
}

/// The flipping chain `this` is a member of, as (front, back buffers); None for a surface in
/// none. A chain's front has DDSCAPS_FRONTBUFFER.
pub fn chain_of(this: u32) -> Option<(u32, Vec<u32>)> {
    let s = surf(this)?;
    if s.caps & DDSCAPS_FLIP == 0 {
        return None;
    }
    let front = if s.caps & DDSCAPS_FRONTBUFFER != 0 {
        this
    } else if s.root != 0 {
        s.root
    } else {
        // Walk flip_next to find the front buffer of a manually-built chain.
        let mut cur = s.flip_next;
        let mut found = 0;
        for _ in 0..=MAX_BACK_BUFFERS.saturating_add(4) {
            if cur == 0 || cur == this {
                break;
            }
            let Some(cs) = surf(cur) else {
                break;
            };
            if cs.caps & DDSCAPS_FRONTBUFFER != 0 {
                found = cur;
                break;
            }
            cur = cs.flip_next;
        }
        if found == 0 {
            return None;
        }
        found
    };
    let chain = flip_chain(front);
    (front == this || chain.contains(&this)).then_some((front, chain))
}

// provenance: wine-informed dlls/ddraw/surface.c ddraw_surface1_Flip ddraw_texture_rename_to
/// Flip's exchange of pixels (Wine: dlls/ddraw/surface.c ddraw_surface1_Flip and
/// ddraw_texture_rename_to): each surface of `order` takes the next one's d3d9 object (its
/// pixels), the last the first's. The surfaces keep their caps, palette, color key and Lock
/// state. The device keeps drawing into the same surfaces: a render target, depth buffer or
/// bound texture that was one of them becomes that surface's new object.
fn rotate_buffers(order: &[u32]) {
    let n = order.len();
    if n < 2 {
        return;
    }
    let old: Vec<(u32, u32, bool)> = {
        let st = lock();
        let Some(v) = order
            .iter()
            .map(|k| st.surfaces.get(k).map(|s| (s.obj, s.tex, s.gl_newer)))
            .collect::<Option<Vec<_>>>()
        else {
            return;
        };
        v
    };
    {
        let mut st = lock();
        // Each takes the next one's: the old list turned by one.
        for (k, &(obj, tex, gl_newer)) in order.iter().zip(old.iter().cycle().skip(1)) {
            if let Some(s) = st.surfaces.get_mut(k) {
                s.obj = obj;
                s.tex = tex;
                s.gl_newer = gl_newer;
            }
            // Its kept copy of the guest pixels was of the old object's.
            st.shadows.remove(k);
            st.lock_rows.remove(k);
        }
    }
    let renamed = |x: u32, pick: fn(&(u32, u32, bool)) -> u32| -> u32 {
        if x == 0 {
            return 0;
        }
        match old.iter().position(|o| pick(o) == x) {
            Some(i) => old.iter().cycle().skip(i).nth(1).map_or(x, pick),
            None => x,
        }
    };
    let mut d = d3d9::lock();
    for rt in d.render_targets.iter_mut() {
        *rt = renamed(*rt, |o| o.0);
    }
    d.depth_stencil = renamed(d.depth_stencil, |o| o.0);
    for t in d.textures.values_mut() {
        *t = renamed(*t, |o| o.1);
    }
}

/// The surface's root (a chain's references count there).
fn root_of(st: &State, this: u32) -> u32 {
    match st.surfaces.get(&this) {
        Some(s) if s.root != 0 => s.root,
        _ => this,
    }
}

/// The device's render target becomes `target` (a surface interface; 0 for none): a reference
/// on the new one, then the old one's released (Wine: dlls/ddraw/device.c
/// d3d_device_set_render_target, IUnknown_AddRef(rt_iface) then IUnknown_Release(old)).
pub(crate) fn set_device_target(ctx: &mut Context, target: u32) {
    let old = lock().device_target;
    if old == target {
        return;
    }
    if target != 0 {
        surface_addref(target);
    }
    lock().device_target = target;
    if old != 0 {
        surface_release(ctx, old);
    }
}

pub fn surface_addref(this: u32) -> u32 {
    let mut st = lock();
    let root = root_of(&st, this);
    match st.surfaces.get_mut(&root) {
        Some(s) => {
            s.refs += 1;
            s.refs
        }
        None => 0,
    }
}

pub fn surface_release(ctx: &mut Context, this: u32) -> u32 {
    let mut st = lock();
    let root = root_of(&st, this);
    let Some(s) = st.surfaces.get_mut(&root) else {
        return 0;
    };
    s.refs = s.refs.saturating_sub(1);
    if s.refs > 0 {
        return s.refs;
    }
    drop(st);
    free_surface(ctx, root);
    0
}

/// Free a surface with what it made (a chain's back buffer, a texture's levels); attached
/// surfaces it doesn't own lose the reference the attachment held.
pub(crate) fn free_surface(ctx: &mut Context, this: u32) {
    detach_flip_members(ctx, this);
    let Some(s) = lock().surfaces.remove(&this) else {
        return;
    };
    if s.clipper != 0 {
        let mut st = lock();
        if st.clippers.contains_key(&s.clipper) {
            let r = st.refs.entry(s.clipper).or_insert(1);
            *r = r.saturating_sub(1);
            if *r == 0 {
                st.clippers.remove(&s.clipper);
            }
        }
    }
    {
        let mut st = lock();
        st.shadows.remove(&this);
        st.lock_rows.remove(&this);
    }
    let owned: Vec<(u32, Surf)> = {
        let mut st = lock();
        let keys: Vec<u32> = st
            .surfaces
            .iter()
            .filter(|(_, x)| x.root == this)
            .map(|(k, _)| *k)
            .collect();
        keys.into_iter()
            .filter_map(|k| st.surfaces.remove(&k).map(|x| (k, x)))
            .collect()
    };
    let owned_keys: Vec<u32> = owned.iter().map(|(k, _)| *k).collect();
    // The d3d9 objects to free: each surface's current one (a Flip moves objects along the
    // chain, so a surface's own pointer may name another surface's pixels): a texture's (it
    // frees its levels with it), else the surface's.
    let mut roots: Vec<u32> = Vec::new();
    for x in std::iter::once(&s).chain(owned.iter().map(|(_, x)| x)) {
        let r = if x.tex != 0 { x.tex } else { x.obj };
        if r != 0 && !roots.contains(&r) {
            roots.push(r);
        }
    }
    let children: Vec<u32> = {
        let d = d3d9::lock();
        roots
            .iter()
            .filter_map(|r| d.objects.get(r))
            .flat_map(|o| o.children.iter().copied())
            .collect()
    };
    // A level that is another root's child goes with that root.
    roots.retain(|r| !children.contains(r));
    // Every object freed, for unbinding: the roots, their levels, the surfaces' objects.
    let mut gone_objs = roots.clone();
    gone_objs.extend(&children);
    for x in std::iter::once(&s).chain(owned.iter().map(|(_, x)| x)) {
        gone_objs.extend([x.obj, x.tex].into_iter().filter(|o| *o != 0));
    }
    let mut release = Vec::new();
    for x in std::iter::once(&s).chain(owned.iter().map(|(_, x)| x)) {
        for a in &x.attached {
            if *a != this && *a != x.flip_next && !owned_keys.contains(a) {
                release.push(*a);
            }
        }
        let mut st6 = lock();
        if x.tex2 != 0 {
            st6.tex2.remove(&x.tex2);
        }
        if x.gamma != 0 {
            st6.gamma.remove(&x.gamma);
        }
    }
    if lock().primary == this {
        {
            let mut st = lock();
            st.primary = 0;
            st.screen_palette = 0;
        }
        // No screen: no screen palette (issue 503's slot is cleared, not left on stale objects).
        *d3d9::lock().screen_palette = None;
        backend::set_screen_palette(&[[0; 4]; 256], &[]);
        crate::user32::clear_ddraw_primary();
    }
    // The surfaces freed (DCs and the screen are kept by surface).
    let mut gone = vec![this];
    gone.extend(&owned_keys);
    gone.extend(&children);
    // No surface left holds them attached: their addresses may be reused by a new surface, which
    // must not read as attached somewhere (AddAttachedSurface's check).
    for x in lock().surfaces.values_mut() {
        x.attached.retain(|a| !gone.contains(a));
        if gone.contains(&x.flip_next) {
            x.flip_next = 0;
        }
    }
    // A DC still out on a freed surface goes with it.
    let stale: Vec<u32> = {
        let mut dcs = surface_dcs();
        let stale = dcs
            .iter()
            .filter(|(s, _, _)| gone.contains(s))
            .map(|&(_, d, _)| d)
            .collect();
        dcs.retain(|(s, _, _)| !gone.contains(s));
        stale
    };
    for hdc in stale {
        crate::gdi32::lock().release_dc(crate::gdi32::HDC::from_raw(hdc));
    }
    {
        let mut st6 = lock();
        if gone.contains(&st6.shown) {
            st6.shown = 0;
        }
        if gone.contains(&st6.rt_surface) {
            st6.rt_surface = 0;
        }
    }
    {
        // Unbind their objects wherever the device has them.
        let mut st = d3d9::lock();
        st.textures.retain(|_, t| !gone_objs.contains(t));
        for rt in st.render_targets.iter_mut() {
            if gone_objs.contains(rt) {
                *rt = 0;
            }
        }
        if gone_objs.contains(&st.depth_stencil) {
            st.depth_stencil = 0;
        }
    }
    // A texture's levels (children) go with it.
    for r in roots {
        d3d9::free(ctx, r);
    }
    for a in release {
        surface_release(ctx, a);
    }
    // A back buffer gone from the primary chain: the screen palette converts what is left.
    refresh_screen_objects();
}

pub fn surf(this: u32) -> Option<Surf> {
    lock().surfaces.get(&this).cloned()
}

/// The surface behind an interface pointer of it (IDirectDrawSurface4, IDirect3DTexture2,
/// IDirectDrawGammaControl).
pub fn surface_of(this: u32) -> u32 {
    let st = lock();
    if st.surfaces.contains_key(&this) {
        return this;
    }
    st.tex2
        .get(&this)
        .or_else(|| st.gamma.get(&this))
        .copied()
        .unwrap_or(0)
}

fn is_gl(obj: u32) -> bool {
    d3d9::lock()
        .objects
        .get(&obj)
        .is_some_and(|o| o.usage & (USAGE_RT | USAGE_DS) != 0)
}

/// The guest copy of a surface's pixels, current: read back from GL if GL drew since (also
/// for a write-only lock: Unlock uploads the whole surface, which must keep what GL drew).
/// Returns (data, pitch).
pub(crate) fn guest_pixels(ctx: &mut Context, this: u32) -> Option<(u32, u32)> {
    let s = surf(this)?;
    let (data, o) = d3d9::object_data(ctx, s.obj)?;
    if s.gl_newer && is_gl(s.obj) {
        let mut st = d3d9::lock();
        backend::read_back(ctx, &mut st, s.obj, s.obj);
        drop(st);
        if lock_trace() {
            let (_, slice) = d3d9::image_size(s.format, s.width, s.height);
            let black = ctx.memory[data..][..slice as usize].iter().all(|&b| b == 0);
            log::info!(
                "d3d6: read back {this:#x}{}",
                if black { ": all black" } else { "" }
            );
        }
    }
    if s.gl_newer {
        if let Some(x) = lock().surfaces.get_mut(&this) {
            x.gl_newer = false;
        }
        shadow_stale(this);
    }
    let (pitch, _) = d3d9::image_size(o.format, o.width, o.height);
    Some((data, pitch))
}

/// The guest copy was written: GL takes it at the surface's next use.
pub(crate) fn mark_written(this: u32) {
    shadow_stale(this);
    let obj = surf(this).map_or(this, |s| s.obj);
    if let Some(o) = d3d9::lock().objects.get_mut(&obj) {
        o.dirty = true;
        o.dirty_rows = None;
    }
}

/// GL drew into the surface whose object is `obj`.
pub(crate) fn mark_gl(obj: u32) {
    let mut st = lock();
    for s in st.surfaces.values_mut() {
        if s.obj == obj {
            s.gl_newer = true;
        }
    }
}

/// Fill a DDSURFACEDESC2 (or DDSURFACEDESC, by its dwSize) for the surface.
pub fn fill_desc(ctx: &mut Context, this: u32, desc: u32, surface: u32, pitch: u32) {
    let Some(s) = surf(this) else {
        return;
    };
    let size = ctx.memory.read::<u32>(desc);
    let size = if size == 108 || size == 124 {
        size
    } else {
        124
    };
    ctx.memory[desc..][..size as usize].fill(0);
    let pitch = if pitch != 0 {
        pitch
    } else {
        d3d9::image_size(s.format, s.width, s.height).0
    };
    let mut flags = DDSD_CAPS | DDSD_HEIGHT | DDSD_WIDTH | DDSD_PITCH | DDSD_PIXELFORMAT;
    ctx.memory.write::<u32>(desc, size);
    ctx.memory.write::<u32>(desc + 8, s.height);
    ctx.memory.write::<u32>(desc + 12, s.width);
    ctx.memory.write::<u32>(desc + 16, pitch);
    if surface != 0 {
        flags |= DDSD_LPSURFACE;
        ctx.memory.write::<u32>(desc + 36, surface);
    }
    // Wine: dlls/ddraw/surface.c ddraw_surface_create: a chain's back buffers keep the front's
    // DDSD_BACKBUFFERCOUNT, with a count of 0.
    if s.has_back_count || s.back_count > 0 || (s.caps & DDSCAPS_FLIP != 0 && s.root != 0) {
        flags |= DDSD_BACKBUFFERCOUNT;
        ctx.memory.write::<u32>(desc + 20, s.back_count);
    }
    if s.caps & DDSCAPS_MIPMAP != 0 {
        flags |= DDSD_MIPMAPCOUNT;
        let n = d3d9::lock().objects.get(&s.tex).map_or(1, |o| {
            let total = o.children.len().max(1);
            let idx = if s.root != 0 {
                o.children.iter().position(|&c| c == s.obj).unwrap_or(0)
            } else {
                0
            };
            total.saturating_sub(idx).max(1) as u32
        });
        ctx.memory.write::<u32>(desc + 24, n);
    }
    if let Some(k) = s.ckey {
        flags |= DDSD_CKSRCBLT;
        ctx.memory.write::<[u32; 2]>(desc + 64, k);
    }
    ctx.memory
        .write::<[u32; 8]>(desc + 72, pf_of_format(s.format));
    ctx.memory.write::<u32>(desc + 104, s.caps);
    if size >= 124 {
        ctx.memory.write::<u32>(desc + 108, s.caps2);
    }
    ctx.memory.write::<u32>(desc + 4, flags);
}

/// IDirectDrawSurface4::Lock.
pub fn lock_surface(ctx: &mut Context, this: u32, rect: u32, desc: u32, flags: u32) -> u32 {
    match lock_bits(ctx, this, rect, flags) {
        Ok((bits, pitch)) => {
            fill_desc(ctx, this, desc, bits, pitch);
            DD_OK
        }
        Err(hr) => hr,
    }
}

/// lock_surface's work: the surface locked with `flags` (its memory current, the rows a
/// render target may change recorded), and the address of `rect`'s corner and the pitch.
fn lock_bits(ctx: &mut Context, this: u32, rect: u32, flags: u32) -> Result<(u32, u32), u32> {
    let Some(s) = surf(this) else {
        return Err(DDERR_INVALIDOBJECT);
    };
    if lock_trace() {
        log::info!(
            "d3d6: Lock {this:#x} {}x{} caps {:#x} format {} flags {flags:#x}{}",
            s.width,
            s.height,
            s.caps,
            s.format,
            if s.gl_newer {
                " (GL newer: read back)"
            } else {
                ""
            }
        );
    }
    let Some((data, pitch)) = guest_pixels(ctx, this) else {
        return Err(DDERR_GENERIC);
    };
    let writable_gl = flags & DDLOCK_READONLY == 0 && is_gl(s.obj);
    let mut bits = data;
    let mut rows = None;
    if rect != 0 {
        let [l, t, _, b]: [i32; 4] = ctx.memory.read(rect);
        let bpp = d3d9::format_block(s.format).1;
        // A guest RECT: wrapping, never an overflow panic (an out-of-surface rect gives an
        // address past the pixels, as Wine's lock of one would).
        bits = bits
            .wrapping_add((t.max(0) as u32).wrapping_mul(pitch))
            .wrapping_add((l.max(0) as u32).wrapping_mul(bpp));
        let y0 = (t.max(0) as u32).min(s.height);
        let y1 = (b.max(0) as u32).min(s.height);
        rows = Some((y0, y1));
    }
    if writable_gl {
        match rows {
            // A rectangle: its rows are what may change (Unlock needn't compare).
            Some((y0, y1)) => {
                let mut st = lock();
                if y1 > y0 {
                    st.lock_rows.insert(this, (y0, y1.saturating_sub(1)));
                } else {
                    st.lock_rows.insert(this, (1, 0)); // none
                }
            }
            None => {
                let (_, slice) = d3d9::image_size(s.format, s.width, s.height);
                let now =
                    crate::guest::bytes(&ctx.memory, data, slice as usize).unwrap_or_default();
                let mut st = lock();
                st.lock_rows.remove(&this);
                st.shadows.entry(this).or_default().begin(data, now);
            }
        }
    }
    if let Some(x) = lock().surfaces.get_mut(&this) {
        x.lock = Some(flags);
    }
    if let Some(o) = d3d9::lock().objects.get_mut(&s.obj) {
        o.locks = o.locks.saturating_add(1);
    }
    Ok((bits, pitch))
}

/// The surfaces with a DC out (GetDC until ReleaseDC): the surface, its DC, and whether GetDC
/// locked it (not when the program had it locked already).
static SURFACE_DCS: std::sync::Mutex<Vec<(u32, u32, bool)>> = std::sync::Mutex::new(Vec::new());

/// The surface has a DC out (GetDC until ReleaseDC).
pub fn has_dc(this: u32) -> bool {
    surface_dcs().iter().any(|(s, _, _)| *s == this)
}

fn surface_dcs() -> std::sync::MutexGuard<'static, Vec<(u32, u32, bool)>> {
    SURFACE_DCS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The surface that currently holds `dc` (from GetDC until ReleaseDC), if any.
pub(crate) fn surface_with_dc(dc: u32) -> Option<u32> {
    if dc == 0 {
        return None;
    }
    surface_dcs()
        .iter()
        .find(|&&(_, d, _)| d == dc)
        .map(|&(s, _, _)| s)
}

/// IDirectDrawSurface4::GetDC (and IDirectDrawSurface's). Wine: dlls/ddraw/surface.c
/// ddraw_surface7_GetDC over wined3d_texture_get_dc (ddraw's textures are GET_DC_LENIENT: a
/// locked surface still gets a DC):
/// - NULL: DDERR_INVALIDPARAMS; a DC already out: DDERR_DCALREADYCREATED;
/// - a format GDI can't draw (no D3DDDI format): *lphDC NULL and DDERR_CANTCREATEDC;
/// - an 8-bit surface draws with its palette, else the primary's.
pub fn get_dc(ctx: &mut Context, this: u32, lphdc: u32) -> u32 {
    if lphdc == 0 {
        return DDERR_INVALIDPARAMS;
    }
    let Some(s) = surf(this) else {
        return DDERR_INVALIDOBJECT;
    };
    if surface_dcs().iter().any(|&(x, _, _)| x == this) {
        return DDERR_DCALREADYCREATED;
    }
    let cant = |ctx: &mut Context| {
        ctx.memory.write::<u32>(lphdc, 0);
        DDERR_CANTCREATEDC
    };
    let (pitch, _) = d3d9::image_size(s.format, s.width, s.height);
    if d3d9::dc_bitmap(s.format, s.width, s.height, pitch, 0, None).is_none() {
        return cant(ctx);
    }
    let locked_here = s.lock.is_none();
    let (bits, pitch) = if locked_here {
        match lock_bits(ctx, this, 0, 0) {
            Ok(v) => v,
            Err(_) => return cant(ctx),
        }
    } else {
        match guest_pixels(ctx, this) {
            Some(v) => v,
            None => return cant(ctx),
        }
    };
    let palette = {
        let st = lock();
        let pal = if s.palette != 0 {
            s.palette
        } else {
            st.surfaces.get(&st.primary).map_or(0, |p| p.palette)
        };
        st.palettes.get(&pal).copied()
    };
    if s.format == 41 && palette.is_none() {
        crate::faked::faked!(
            "ddraw",
            "GetDC of an 8-bit surface without a palette: drawn with black"
        );
    }
    let Some(bmp) = d3d9::dc_bitmap(s.format, s.width, s.height, pitch, bits, palette.as_ref())
    else {
        if locked_here {
            unlock_surface(ctx, this);
        }
        return cant(ctx);
    };
    let hdc = crate::gdi32::lock().new_memory_dc(bmp).to_raw();
    surface_dcs().push((this, hdc, locked_here));
    ctx.memory.write::<u32>(lphdc, hdc);
    DD_OK
}

/// IDirectDrawSurface4::ReleaseDC. Wine: dlls/ddraw/surface.c ddraw_surface7_ReleaseDC: no DC
/// out, DDERR_NODC; a DC other than the surface's, wined3d_texture_release_dc's
/// WINED3DERR_INVALIDCALL as it is; else the map ends, and the primary is shown (as after Unlock).
pub fn release_dc(ctx: &mut Context, this: u32, hdc: u32) -> u32 {
    let locked_here = {
        let mut dcs = surface_dcs();
        let Some(at) = dcs.iter().position(|&(x, _, _)| x == this) else {
            return DDERR_NODC;
        };
        if dcs.get(at).is_some_and(|&(_, d, _)| d != hdc) {
            return 0x8876_086c; // WINED3DERR_INVALIDCALL, which ddraw passes on
        }
        dcs.remove(at).2
    };
    crate::gdi32::lock().release_dc(crate::gdi32::HDC::from_raw(hdc));
    if locked_here {
        unlock_surface(ctx, this);
        primary_written(ctx, this);
    }
    DD_OK
}

/// THESEUS_D3D6_LOCKS=1: log every Lock (which surfaces a program writes each frame).
pub(crate) fn lock_trace() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| host::env_var("THESEUS_D3D6_LOCKS").is_some_and(|v| v != "0"))
}

/// IDirectDrawSurface4::Unlock.
pub fn unlock_surface(ctx: &mut Context, this: u32) -> u32 {
    let Some(s) = surf(this) else {
        return DDERR_INVALIDOBJECT;
    };
    let Some(flags) = s.lock else {
        return DDERR_NOTLOCKED;
    };
    if let Some(x) = lock().surfaces.get_mut(&this) {
        x.lock = None;
    }
    // The rows changed since Lock, for a render target (None: not known, all of them).
    let changed = if flags & DDLOCK_READONLY != 0 || !is_gl(s.obj) {
        None
    } else {
        let mut st = lock();
        let rows = st.lock_rows.remove(&this);
        match st.shadows.get_mut(&this) {
            Some(sh) => match crate::guest::bytes(&ctx.memory, sh.data, sh.bytes.len()) {
                // (Not where it was: all rows.)
                None => {
                    sh.valid = false;
                    None
                }
                Some(now) => match rows {
                    Some((y0, y1)) if y0 > y1 => Some(None),
                    Some(rows) => {
                        sh.take_rows(now, s.height, rows);
                        Some(Some(rows))
                    }
                    None if sh.valid => Some(sh.end(now, s.height)),
                    None => None,
                },
            },
            None => match rows {
                Some((y0, y1)) if y0 > y1 => Some(None),
                Some(rows) => Some(Some(rows)),
                None => None,
            },
        }
    };
    if let Some(o) = d3d9::lock().objects.get_mut(&s.obj) {
        o.locks = o.locks.saturating_sub(1);
        if flags & DDLOCK_READONLY == 0 {
            match changed {
                // Nothing written.
                Some(None) => {}
                Some(Some((y0, y1))) => {
                    o.dirty_rows = match (o.dirty, o.dirty_rows) {
                        (false, _) => Some((y0, y1)),
                        (true, Some((a, b))) => Some((a.min(y0), b.max(y1))),
                        (true, None) => None,
                    };
                    o.dirty = true;
                }
                None => {
                    o.dirty = true;
                    o.dirty_rows = None;
                }
            }
        }
    }
    DD_OK
}

/// Draws since the last present (THESEUS_D3D6_LOCKS logs presents that had none).
pub static DRAWS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// When the screen was last presented (host ms), and whether the primary surface was written
/// since then (a present held back, see `primary_written`).
static LAST_PRESENT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
static PRIMARY_PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The least time between two presents of writes to the primary surface (ms).
const PRIMARY_PRESENT_MS: u32 = 15;

/// `this` was written (an Unlock, a Blt or color fill into it): if it is the primary surface,
/// its writes are on screen at once, as in DirectDraw: the Dark Engine draws its 2D menus
/// straight into the front buffer and never flips. It is shown at most every
/// PRIMARY_PRESENT_MS (it locks the front buffer thousands of times a second to draw the
/// cursor); a write sooner is shown later, by the message pump (`flush_primary`), so the last
/// one isn't lost.
pub fn primary_written(ctx: &mut Context, this: u32) {
    use std::sync::atomic::Ordering::Relaxed;
    if this == 0 || this != lock().primary {
        return;
    }
    if present_due(host::host().time(), LAST_PRESENT.load(Relaxed)) {
        present(ctx, this);
        return;
    }
    if !PRIMARY_PENDING.swap(true, Relaxed) {
        static HOOKED: std::sync::Once = std::sync::Once::new();
        HOOKED.call_once(|| crate::user32::add_pump_hook(flush_primary));
    }
}

/// Whether a present of the primary surface may happen at `now`, the last one at `last` (host
/// ms, wrapping).
fn present_due(now: u32, last: u32) -> bool {
    now.wrapping_sub(last) >= PRIMARY_PRESENT_MS
}

/// The message pump's hook: show the primary surface's held-back writes once it's time.
fn flush_primary(ctx: &mut Context) {
    use std::sync::atomic::Ordering::Relaxed;
    if !PRIMARY_PENDING.load(Relaxed) {
        return;
    }
    if !present_due(host::host().time(), LAST_PRESENT.load(Relaxed)) {
        return;
    }
    let _api = crate::ddraw::api_lock();
    let primary = lock().primary;
    if primary == 0 {
        PRIMARY_PENDING.store(false, Relaxed);
        return;
    }
    present(ctx, primary);
}

/// Present a render target (Flip, or a Blt to the primary surface).
pub fn present(ctx: &mut Context, rt: u32) {
    LAST_PRESENT.store(host::host().time(), std::sync::atomic::Ordering::Relaxed);
    PRIMARY_PENDING.store(false, std::sync::atomic::Ordering::Relaxed);
    let draws = DRAWS.swap(0, std::sync::atomic::Ordering::Relaxed);
    if lock_trace() {
        log::info!("d3d6: present {rt:#x} after {draws} draws");
    }
    crate::memstat::tick(ctx);
    crate::idle::progress(crate::idle::Progress::Frame);
    lock().shown = rt;
    let obj = surf(rt).map_or(rt, |s| s.obj);
    let mut st = d3d9::lock();
    let frame = backend::present(ctx, &mut st, obj);
    drop(st);
    crate::pace::before_present(ctx);
    backend::show(ctx, frame);
    d3d9::frame_done(ctx);
}

/// The primary chain's d3d9 objects, the ones the screen palette converts.
fn screen_objects() -> Vec<u32> {
    let primary = lock().primary;
    let mut chain: Vec<u32> = surf(primary)
        .map(|p| std::iter::once(primary).chain(p.attached).collect())
        .unwrap_or_default();
    for b in flip_chain(primary) {
        if !chain.contains(&b) {
            chain.push(b);
        }
    }
    chain.into_iter().filter_map(surf).map(|s| s.obj).collect()
}

// provenance: wine-informed dlls/ddraw/surface.c ddraw_surface_set_palette (LGPL-2.1-or-later)
/// The primary chain changed (a back buffer attached): the screen palette converts the chain
/// as it is now.
pub fn refresh_screen_objects() {
    let objs = screen_objects();
    let entries = {
        let mut st = d3d9::lock();
        let Some((entries, old)) = st.screen_palette.as_mut() else {
            return;
        };
        if *old == objs {
            return;
        }
        old.clone_from(&objs);
        *entries
    };
    backend::set_screen_palette(&entries, &objs);
}

/// The screen palette (the primary's, `entries`) changed or was attached: palettized surfaces
/// are shown through it from now on, and the front buffer is shown again in its colors, as
/// Wine's palette SetEntries and SetPalette do (ddraw_surface_update_frontbuffer). Flip moves
/// the objects along the chain and presents the front, so `shown` is the primary after any
/// Flip: an 8-bit front buffer is shown again through `primary_written` (rate-limited as its
/// writes are), so a palette fade shows between flips too, as in Wine. The screen has no
/// alpha: peFlags are flags there (PC_NOCOLLAPSE...), so the entries are made opaque.
pub fn screen_palette_changed(ctx: &mut Context, entries: &[[u8; 4]; 256]) {
    let mut opaque = *entries;
    for e in opaque.iter_mut() {
        e[3] = 0xff;
    }
    let (primary, shown) = {
        let st = lock();
        (st.primary, st.shown)
    };
    let mut chain: Vec<u32> = surf(primary)
        .map(|p| std::iter::once(primary).chain(p.attached).collect())
        .unwrap_or_default();
    for b in flip_chain(primary) {
        if !chain.contains(&b) {
            chain.push(b);
        }
    }
    // The screen's palette converts the primary chain only; a texture's palette stays its own
    // (Wine: dlls/ddraw/surface.c ddraw_surface_set_palette sets the swapchain's palette for a
    // primary, wined3d_swapchain_set_palette; issue 503).
    let objs = screen_objects();
    backend::set_screen_palette(&opaque, &objs);
    *d3d9::lock().screen_palette = Some((opaque, objs));
    for s in &chain {
        if surf(*s).is_some_and(|x| x.format == fmt::P8) {
            // Converted again at its next upload.
            mark_written(*s);
        }
    }
    if shown == primary && surf(primary).is_some_and(|x| x.format == fmt::P8) {
        primary_written(ctx, primary);
    }
}

fn read_rect(ctx: &Context, rect: u32, w: u32, h: u32) -> [i32; 4] {
    if rect == 0 {
        [0, 0, w as i32, h as i32]
    } else {
        ctx.memory.read(rect)
    }
}

/// IDirectDrawSurface4::Blt (BltFast too): fills and copies.
#[allow(clippy::too_many_arguments)]
pub fn blt(
    ctx: &mut Context,
    dst: u32,
    dst_rect: u32,
    src: u32,
    src_rect: u32,
    flags: u32,
    fx: u32,
    src_key: bool,
) -> u32 {
    const DDBLT_COLORFILL: u32 = 0x400;
    const DDBLT_DEPTHFILL: u32 = 0x200_0000;
    let Some(d) = surf(dst) else {
        return DDERR_INVALIDOBJECT;
    };
    let dr = read_rect(ctx, dst_rect, d.width, d.height);
    if flags & DDBLT_COLORFILL != 0 {
        let color = ctx.memory.read::<u32>(fx + 80);
        let r = fill(ctx, dst, dr, color);
        if r == DD_OK {
            primary_written(ctx, dst);
        }
        return r;
    }
    if flags & DDBLT_DEPTHFILL != 0 {
        let depth = ctx.memory.read::<u32>(fx + 80);
        let max = match d.format {
            fmt::D16 => 0xffff,
            _ => 0xff_ffff,
        } as f32;
        let z = (depth as f32 / max).min(1.0);
        let mut st = d3d9::lock();
        let saved = (st.render_targets, st.depth_stencil, st.viewport);
        st.depth_stencil = d.obj;
        if st.render_targets[0] == 0 {
            let back = lock().primary;
            let back = surf(back)
                .and_then(|p| p.attached.first().copied())
                .unwrap_or(back);
            st.render_targets[0] = surf(back).map_or(0, |s| s.obj);
        }
        st.viewport = [0, 0, d.width, d.height, 0, 1.0f32.to_bits()];
        backend::clear(ctx, &mut st, &[dr], 2, 0, z, 0);
        (st.render_targets, st.depth_stencil, st.viewport) = saved;
        return DD_OK;
    }
    let Some(s) = surf(src) else {
        return DDERR_INVALIDPARAMS;
    };
    let sr = read_rect(ctx, src_rect, s.width, s.height);
    // To the primary surface: show the source (a windowed program's present).
    if d.caps & DDSCAPS_PRIMARYSURFACE != 0 && is_gl(s.obj) && !src_key {
        present(ctx, src);
        return DD_OK;
    }
    let key = if src_key { s.ckey } else { None };
    if key.is_none() && is_gl(d.obj) && s.format != fmt::P8 {
        // On the GPU: the source goes to GL (uploaded if its guest copy is newer).
        let mut st = d3d9::lock();
        backend::stretch_rect(ctx, &mut st, s.obj, Some(sr), d.obj, Some(dr), 1);
        drop(st);
        mark_gl(d.obj);
        primary_written(ctx, dst);
        return DD_OK;
    }
    // In guest memory: both copies current first.
    let Some((sdata, spitch)) = guest_pixels(ctx, src) else {
        return DDERR_GENERIC;
    };
    let Some((ddata, dpitch)) = guest_pixels(ctx, dst) else {
        return DDERR_GENERIC;
    };
    let sbpp = d3d9::format_block(s.format).1;
    let dbpp = d3d9::format_block(d.format).1;
    let (sw, sh) = (
        sr[2].saturating_sub(sr[0]).max(0),
        sr[3].saturating_sub(sr[1]).max(0),
    );
    let (dw, dh) = (
        dr[2].saturating_sub(dr[0]).max(0),
        dr[3].saturating_sub(dr[1]).max(0),
    );
    if sw == 0 || sh == 0 {
        return DD_OK;
    }
    let read = |ctx: &Context, at: u32, bpp: u32| -> u32 {
        match bpp {
            1 => ctx.memory.read::<u8>(at) as u32,
            2 => ctx.memory.read::<u16>(at) as u32,
            3 => {
                let b: [u8; 3] = ctx.memory.read(at);
                u32::from_le_bytes([b[0], b[1], b[2], 0])
            }
            _ => ctx.memory.read::<u32>(at),
        }
    };
    // Only the part of the destination rectangle inside the surface is walked (issue 1038: the
    // whole rectangle was, however far past the surface it reached). Offsets and scaled source
    // positions are worked out in 64 bits.
    let span = |start: i32, len: i32, size: u32| -> (i64, i64) {
        let (start, len) = (i64::from(start), i64::from(len));
        (
            start.saturating_neg().max(0).min(len),
            i64::from(size).saturating_sub(start).max(0).min(len),
        )
    };
    let (y0, y1) = span(dr[1], dh, d.height);
    let (x0, x1) = span(dr[0], dw, d.width);
    for y in y0..y1 {
        let dy = i64::from(dr[1]).saturating_add(y);
        let sy = i64::from(sr[1]).saturating_add(
            y.saturating_mul(i64::from(sh))
                .checked_div(i64::from(dh))
                .unwrap_or(0),
        );
        if sy < 0 || sy >= i64::from(s.height) {
            continue;
        }
        for x in x0..x1 {
            let dx = i64::from(dr[0]).saturating_add(x);
            let sx = i64::from(sr[0]).saturating_add(
                x.saturating_mul(i64::from(sw))
                    .checked_div(i64::from(dw))
                    .unwrap_or(0),
            );
            if sx < 0 || sx >= i64::from(s.width) {
                continue;
            }
            let row = (sy as u32).wrapping_mul(spitch);
            let v = read(
                ctx,
                sdata
                    .wrapping_add(row)
                    .wrapping_add((sx as u32).wrapping_mul(sbpp)),
                sbpp,
            );
            if let Some([lo, hi]) = key
                && v >= lo
                && v <= hi
            {
                continue;
            }
            let v = if s.format == d.format {
                v
            } else {
                from_argb(d.format, to_argb(s.format, v))
            };
            let at = ddata
                .wrapping_add((dy as u32).wrapping_mul(dpitch))
                .wrapping_add((dx as u32).wrapping_mul(dbpp));
            put_pixel(ctx, at, dbpp, v);
        }
    }
    mark_written(dst);
    primary_written(ctx, dst);
    DD_OK
}

/// D3DCOLOR (A8R8G8B8) as a pixel of `format`.
pub fn from_argb(format: u32, c: u32) -> u32 {
    let (a, r, g, b) = (c >> 24, (c >> 16) & 0xff, (c >> 8) & 0xff, c & 0xff);
    match format {
        fmt::R5G6B5 => (r >> 3) << 11 | (g >> 2) << 5 | b >> 3,
        fmt::X1R5G5B5 | fmt::A1R5G5B5 => (a >> 7) << 15 | (r >> 3) << 10 | (g >> 3) << 5 | b >> 3,
        fmt::A4R4G4B4 | fmt::X4R4G4B4 => (a >> 4) << 12 | (r >> 4) << 8 | (g >> 4) << 4 | b >> 4,
        _ => c,
    }
}

/// Write one pixel of `bpp` bytes (1 to 4) at `at`: only its own bytes, so a 24-bit pixel at the
/// end of a row or of the surface doesn't touch the byte after it.
fn put_pixel(ctx: &mut Context, at: u32, bpp: u32, v: u32) {
    match bpp {
        1 => ctx.memory.write::<u8>(at, v as u8),
        2 => ctx.memory.write::<u16>(at, v as u16),
        3 => {
            let [b0, b1, b2, _] = v.to_le_bytes();
            // A pixel outside guest memory isn't written (a surface can't be there).
            crate::guest::write_bytes(&mut ctx.memory, at, &[b0, b1, b2]);
        }
        _ => ctx.memory.write::<u32>(at, v),
    }
}

/// A color fill (DDBLT_COLORFILL): `color` is a pixel of the surface's format.
fn fill(ctx: &mut Context, this: u32, r: [i32; 4], color: u32) -> u32 {
    let Some(s) = surf(this) else {
        return DDERR_INVALIDOBJECT;
    };
    if is_gl(s.obj) {
        let mut st = d3d9::lock();
        backend::color_fill(ctx, &mut st, s.obj, Some(r), to_argb(s.format, color));
        drop(st);
        mark_gl(s.obj);
        return DD_OK;
    }
    let Some((data, pitch)) = guest_pixels(ctx, this) else {
        return DDERR_GENERIC;
    };
    let bpp = d3d9::format_block(s.format).1;
    for y in r[1].max(0) as u32..(r[3].max(0) as u32).min(s.height) {
        for x in r[0].max(0) as u32..(r[2].max(0) as u32).min(s.width) {
            put_pixel(ctx, data + y * pitch + x * bpp, bpp, color);
        }
    }
    mark_written(this);
    DD_OK
}

/// Call a guest enumeration callback for each item; stops when it returns 0 (DDENUMRET_CANCEL).
fn enumerate(ctx: &mut Context, cb: u32, items: &[Vec<u32>]) {
    for args in items {
        let r =
            crate::ddraw::without_api_lock(|| ctx.call_guest(Cont(Context::enter_func, cb), args));
        if r == 0 {
            break;
        }
    }
}

/// A block of guest memory holding `words` (freed by the caller).
fn guest_words(ctx: &mut Context, words: &[u32]) -> u32 {
    let a = heap_alloc(ctx, 4 * words.len() as u32);
    for (i, w) in words.iter().enumerate() {
        ctx.memory.write::<u32>(a + 4 * i as u32, *w);
    }
    a
}

/// A NUL-terminated string in guest memory, made once per call site's `slot`.
fn guest_str(ctx: &mut Context, s: &str) -> u32 {
    let a = heap_alloc(ctx, s.len() as u32 + 1);
    ctx.memory[a..][..s.len()].copy_from_slice(s.as_bytes());
    a
}

#[win32_derive::dllexport]
pub fn DirectDrawCreate(ctx: &mut Context, lpGUID: u32, lplpDD: u32, pUnkOuter: u32) -> u32 {
    note("DirectDrawCreate");
    log::info!("d3d6: DirectDrawCreate({lpGUID:#x}, {lplpDD:#x}, {pUnkOuter:#x})");
    let dd = if ddraw_alive() {
        // Wine: each DirectDrawCreate makes its own object (ddraw1.c
        // test_coop_level_mode_set_multi releases them one by one). A further one shares the
        // first's state (QueryInterface hands out the first's interfaces).
        crate::faked::faked!(
            "ddraw",
            "d3d6: a further DirectDrawCreate object shares the first one's state (surfaces, palettes, Direct3D) and its QueryInterface hands out the first one's interfaces; only its reference count, mode to restore and exclusive mode are its own"
        );
        let more = IDirectDraw::new(ctx);
        let mut st = lock();
        st.refs.insert(more, 1);
        st.more_ddraws.push(more);
        more
    } else {
        ddraw_object(ctx)
    };
    out_ptr(ctx, lplpDD, dd);
    DD_OK
}

/// Whether the first DirectDraw object is alive: a reference on any of its interfaces.
fn ddraw_alive() -> bool {
    let st = lock();
    let refs = |p: u32| st.refs.get(&p).copied().unwrap_or(0);
    st.ddraw1 != 0 && (refs(st.ddraw1) != 0 || refs(st.ddraw2) != 0 || refs(st.ddraw4) != 0)
}

/// The DirectDraw object's IDirectDraw interface (made on first use, with its IDirectDraw4).
pub fn ddraw_object(ctx: &mut Context) -> u32 {
    let have = lock().ddraw1;
    if have != 0 {
        obj_addref(have);
        return have;
    }
    let dd1 = IDirectDraw::new(ctx);
    let dd4 = IDirectDraw4::new(ctx);
    let mut st = lock();
    st.ddraw1 = dd1;
    st.ddraw4 = dd4;
    st.refs.insert(dd1, 1);
    st.refs.insert(dd4, 0);
    dd1
}

/// DirectDrawEnumerateA: the primary display driver (a NULL GUID). LPDDENUMCALLBACKA
/// (GUID*, description, driver name, context).
// Wine: dlls/ddraw/main.c DirectDrawEnumerateA
#[win32_derive::dllexport]
pub fn DirectDrawEnumerateA(ctx: &mut Context, lpCallback: u32, lpContext: u32) -> u32 {
    note("DirectDrawEnumerateA");
    if lpCallback == 0 {
        return DDERR_INVALIDPARAMS;
    }
    let desc = guest_str(ctx, "Primary Display Driver");
    let name = guest_str(ctx, "display");
    crate::ddraw::without_api_lock(|| {
        ctx.call_guest(
            Cont(Context::enter_func, lpCallback),
            &[0, desc, name, lpContext],
        );
    });
    heap_free(ctx, desc);
    heap_free(ctx, name);
    DD_OK
}

// Wine: dlls/ddraw/main.c DirectDrawEnumerateExA
#[win32_derive::dllexport]
pub fn DirectDrawEnumerateExA(
    ctx: &mut Context,
    lpCallback: u32,
    lpContext: u32,
    dwFlags: u32,
) -> u32 {
    note("DirectDrawEnumerateExA");
    if dwFlags & !0x7 != 0 {
        return DDERR_INVALIDPARAMS;
    }
    if lpCallback == 0 {
        return DDERR_INVALIDPARAMS;
    }
    let desc = guest_str(ctx, "Primary Display Driver");
    let name = guest_str(ctx, "display");
    crate::ddraw::without_api_lock(|| {
        ctx.call_guest(
            Cont(Context::enter_func, lpCallback),
            &[0, desc, name, lpContext, 0],
        );
    });
    heap_free(ctx, desc);
    heap_free(ctx, name);
    DD_OK
}

/// Not implemented on Windows.
// Wine: dlls/ddraw/main.c DirectDrawEnumerateW
#[win32_derive::dllexport]
pub fn DirectDrawEnumerateW(_ctx: &mut Context, lpCallback: u32, _lpContext: u32) -> u32 {
    note("DirectDrawEnumerateW");
    if lpCallback == 0 {
        DDERR_INVALIDPARAMS
    } else {
        DDERR_UNSUPPORTED
    }
}

/// Not implemented on Windows.
// Wine: dlls/ddraw/main.c DirectDrawEnumerateExW
#[win32_derive::dllexport]
pub fn DirectDrawEnumerateExW(
    _ctx: &mut Context,
    _lpCallback: u32,
    _lpContext: u32,
    _dwFlags: u32,
) -> u32 {
    note("DirectDrawEnumerateExW");
    DDERR_UNSUPPORTED
}

/// Top-level ddraw!GetSurfaceFromDC: look up the surface owning `dc`, falling back to `ddraw`
/// for surfaces created via DirectDrawCreateEx.
// Wine: dlls/ddraw/main.c GetSurfaceFromDC
#[win32_derive::dllexport]
pub fn GetSurfaceFromDC(ctx: &mut Context, dc: u32, surface: u32, device_dc: u32) -> u32 {
    note("GetSurfaceFromDC");
    if surface == 0 {
        return DDERR_INVALIDPARAMS;
    }
    if device_dc == 0 {
        out_ptr(ctx, surface, 0);
        return DDERR_INVALIDPARAMS;
    }
    if let Some(s) = surface_with_dc(dc) {
        surface_addref(s);
        out_ptr(ctx, surface, s);
        out_ptr(ctx, device_dc, 0);
        return DD_OK;
    }
    crate::ddraw::GetSurfaceFromDC(ctx, dc, surface, device_dc) as u32
}
