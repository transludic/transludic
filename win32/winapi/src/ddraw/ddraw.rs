// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use std::sync::atomic::Ordering::Relaxed;
use std::{cell::RefCell, rc::Rc};

use runtime::*;

use super::types::*;
use crate::{
    RECT,
    ddraw::{GUID, Palette, ddraw7, state},
    gdi32, kernel32,
    user32::{self, HWND},
};

/// A DirectDraw object's interface versions (Wine: struct ddraw's IDirectDraw_iface,
/// IDirectDraw2_iface, IDirectDraw4_iface and IDirectDraw7_iface), the index into
/// `DirectDraw::ifaces` and `refs`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DdIface {
    V1 = 0,
    V2 = 1,
    V4 = 2,
    V7 = 3,
}

// provenance: clean (no Wine source: a typed per-interface array)
/// One word per interface (COM pointers, reference counts), indexed by the interface: the
/// index is a match on the enum, never a computed slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PerIface<const N: usize>(pub [u32; N]);

impl<const N: usize> Default for PerIface<N> {
    fn default() -> Self {
        PerIface([0; N])
    }
}

impl<const N: usize> std::ops::Deref for PerIface<N> {
    type Target = [u32; N];
    fn deref(&self) -> &[u32; N] {
        &self.0
    }
}

impl PerIface<4> {
    pub fn at_mut(&mut self, i: DdIface) -> &mut u32 {
        let [v1, v2, v4, v7] = &mut self.0;
        match i {
            DdIface::V1 => v1,
            DdIface::V2 => v2,
            DdIface::V4 => v4,
            DdIface::V7 => v7,
        }
    }
    pub fn at(&self, i: DdIface) -> u32 {
        let mut c = *self;
        *c.at_mut(i)
    }
    pub fn set(&mut self, i: DdIface, v: u32) {
        *self.at_mut(i) = v;
    }
}

impl PerIface<6> {
    pub fn at_mut(&mut self, i: SurfIface) -> &mut u32 {
        let [v1, v2, v3, v4, v7, gamma] = &mut self.0;
        match i {
            SurfIface::V1 => v1,
            SurfIface::V2 => v2,
            SurfIface::V3 => v3,
            SurfIface::V4 => v4,
            SurfIface::V7 => v7,
            SurfIface::Gamma => gamma,
        }
    }
    pub fn at(&self, i: SurfIface) -> u32 {
        let mut c = *self;
        *c.at_mut(i)
    }
    pub fn set(&mut self, i: SurfIface, v: u32) {
        *self.at_mut(i) = v;
    }
}

#[derive(Default)]
pub struct DirectDraw {
    /// Made by DirectDrawCreateEx as IDirectDraw7 (Wine: DDRAW_Create without
    /// WINED3D_LEGACY_FFP_LIGHTING): its Direct3D devices light as d3d9's.
    pub created_as_v7: bool,
    /// Each interface's COM pointer, 0 until it is first handed out (QueryInterface makes it).
    pub ifaces: PerIface<4>,
    /// Each interface's reference count. Wine: ddraw1_AddRef .. ddraw7_AddRef count per
    /// interface (ref1, ref2, ref4, ref7); the object dies when all are 0 (numIfaces).
    pub refs: PerIface<4>,
    /// SetCooperativeLevel's flags (0: never set; Wine: ddraw->cooperative_level).
    pub cooperative_level: u32,
    /// DDSCL_SETFOCUSWINDOW's window, and the window SetCooperativeLevel was last given.
    pub focus_window: u32,
    pub dest_window: u32,
    /// SetDisplayMode changed the mode (Wine: DDRAW_RESTORE_MODE).
    pub restore_mode: bool,
    /// The display mode changed since the surfaces were last marked lost (Wine:
    /// DDRAW_DEVICE_STATE_NOT_RESTORED): the next CreateSurface or Restore marks every surface
    /// that can be lost as lost (surface::update_lost_surfaces).
    pub mode_changed: bool,
    /// IDirectDraw::SetCooperativeLevel was used (Wine: DDRAW_SCL_DDRAW1).
    pub scl_ddraw1: bool,
    /// The mode the exclusive window's activation applies again (Wine: the swapchain's
    /// state.d3d_mode): the display mode when SetCooperativeLevel last ran (ddraw_create_swapchain)
    /// or an exclusive primary surface was last made (ddraw_surface_create's wined3d_device_reset),
    /// as (width, height, bits per pixel). None before either.
    pub swapchain_mode: Option<(u32, u32, u32)>,
    /// A SetCooperativeLevel is running (Wine: DDRAW_SCL_RECURSIVE).
    pub scl_recursive: bool,
    /// The exclusive window lost activation (Wine: DDRAW_DEVICE_STATE_LOST, set by
    /// device_parent_activate(FALSE)): TestCooperativeLevel is DDERR_NOEXCLUSIVEMODE, and only
    /// then does WM_ACTIVATEAPP(TRUE) set the mode again (methods::activate_app). An exclusive
    /// SetCooperativeLevel or the activation clears it.
    pub device_lost: bool,
    /// The exclusive window was deactivated and not activated since (Wine: the swapchain's
    /// deactivation, wined3d_swapchain_activate): WM_ACTIVATEAPP(TRUE) then sets the mode
    /// again. Unlike device_lost, a Restore in the foreground doesn't clear it
    /// (surface::update_lost_surfaces).
    pub deactivated: bool,
    pub bytes_per_pixel: u32,
    pub window: Option<Rc<RefCell<user32::Window>>>,
    /// Initialize has run, or the object came from DirectDrawCreate(Ex) (Wine: DDRAW_INITIALIZED;
    /// an object CoCreateInstance made starts without it).
    pub initialized: bool,
    /// Which object this is (each DirectDrawCreate makes a new one): its surfaces carry it, and
    /// EnumSurfaces lists only this object's (Wine: ddraw->surface_list).
    pub generation: u64,
    /// The driver DirectDrawCreate(Ex) was asked for (its GUID pointer).
    pub create_mode: CreateMode,
}

/// DirectDrawCreate's driver: the default, DDCREATE_HARDWAREONLY ((GUID *)1) or
/// DDCREATE_EMULATIONONLY ((GUID *)2; include/ddraw.h, issue 1574). Wine: dlls/ddraw/main.c
/// DDRAW_Create (EMULATIONONLY is WINED3D_DEVICE_TYPE_REF). What GetCaps reports for each
/// follows Windows (ddraw/tests test_caps): a hardware-only object has no HEL surface caps, an emulation-only one no HAL
/// caps, and puts its Z buffers in system memory, without 24-bit ones.
#[derive(Default, Copy, Clone, PartialEq, Eq, Debug)]
pub enum CreateMode {
    #[default]
    Default,
    HardwareOnly,
    EmulationOnly,
}

impl DirectDraw {
    pub fn set_cooperative_level(&mut self, _hwnd: HWND, flags: u32) {
        self.cooperative_level = flags;
        // Wine: ddraw_set_cooperative_level: exclusive_ddraw is the object that last asked for
        // DDSCL_EXCLUSIVE, cleared when that object leaves it.
        if flags & 0x10 != 0 {
            EXCLUSIVE_DDRAW.store(self.generation, Relaxed);
        } else {
            let _ = EXCLUSIVE_DDRAW.compare_exchange(self.generation, 0, Relaxed, Relaxed);
        }
        // Before the program has a host window (Halo asks for DDSCL_NORMAL with no window, to
        // read the video memory), there is none to keep: the display stays the desktop's.
        self.window = user32::state().window.borrow().clone();
    }

    /// The display mode as (width, height, bytes per pixel): user32's (ChangeDisplaySettings'
    /// or SetDisplayMode's, else the registry's, THESEUS_SCREEN), not the window's size. Wine:
    /// dlls/ddraw/ddraw.c ddraw7_GetDisplayMode (wined3d_output_get_display_mode).
    pub fn display_mode(&self) -> (u32, u32, u32) {
        let (width, height, bpp) = user32::display_mode();
        (width, height, bpp >> 3)
    }
}

/// A surface's interface versions (Wine: struct ddraw_surface's IDirectDrawSurface_iface ..
/// IDirectDrawSurface7_iface), the index into `Surface::ifaces` and `iface_refs`. V1-V3 take
/// DDSURFACEDESC and DDSCAPS, V4 and V7 DDSURFACEDESC2 and DDSCAPS2.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SurfIface {
    V1 = 0,
    V2 = 1,
    V3 = 2,
    V4 = 3,
    V7 = 4,
    /// IDirectDrawGammaControl, an interface of the surface with its own count (Wine:
    /// IDirectDrawGammaControl_iface, gamma_count).
    Gamma = 5,
}

impl SurfIface {
    pub const ALL: [SurfIface; 6] = [
        SurfIface::V1,
        SurfIface::V2,
        SurfIface::V3,
        SurfIface::V4,
        SurfIface::V7,
        SurfIface::Gamma,
    ];
    /// Whether this interface's methods take DDSURFACEDESC2 and DDSCAPS2 (IDirectDrawSurface4
    /// and 7) rather than DDSURFACEDESC and DDSCAPS.
    pub fn desc2(self) -> bool {
        matches!(self, SurfIface::V4 | SurfIface::V7)
    }
    pub fn name(self) -> &'static str {
        match self {
            SurfIface::V1 => "IDirectDrawSurface",
            SurfIface::V2 => "IDirectDrawSurface2",
            SurfIface::V3 => "IDirectDrawSurface3",
            SurfIface::V4 => "IDirectDrawSurface4",
            SurfIface::V7 => "IDirectDrawSurface7",
            SurfIface::Gamma => "IDirectDrawGammaControl",
        }
    }
}

/// The live surface `this` is an interface of, and which interface.
pub fn surface_of(this: u32) -> Option<(Rc<RefCell<Surface>>, SurfIface)> {
    let surfaces = state().surf.borrow();
    let surface = surfaces.get(&this)?.clone();
    let i = surface.borrow().ifaces.iter().position(|&a| a == this)?;
    let iface = SurfIface::ALL.get(i).copied();
    Some((surface, iface?))
}

/// A new COM object for one interface of a surface (its methods' vtable), or None (logged as
/// faked) when this program's layout gives that interface's methods no addresses.
pub fn new_surface_iface(ctx: &mut Context, iface: SurfIface) -> Option<u32> {
    use crate::ddraw::{surface1::*, surface7::*};
    let (vtable, methods) = unsafe {
        match iface {
            SurfIface::V1 => (
                &mut *std::ptr::addr_of_mut!(IDirectDrawSurface::VTABLE),
                IDirectDrawSurface::EXPORTS,
            ),
            SurfIface::V2 => (
                &mut *std::ptr::addr_of_mut!(IDirectDrawSurface2::VTABLE),
                IDirectDrawSurface2::EXPORTS,
            ),
            SurfIface::V3 => (
                &mut *std::ptr::addr_of_mut!(IDirectDrawSurface3::VTABLE),
                IDirectDrawSurface3::EXPORTS,
            ),
            SurfIface::V4 => (
                &mut *std::ptr::addr_of_mut!(IDirectDrawSurface4::VTABLE),
                IDirectDrawSurface4::EXPORTS,
            ),
            SurfIface::V7 => (
                &mut *std::ptr::addr_of_mut!(IDirectDrawSurface7::VTABLE),
                IDirectDrawSurface7::EXPORTS,
            ),
            SurfIface::Gamma => (
                &mut *std::ptr::addr_of_mut!(IDirectDrawGammaControl::VTABLE),
                IDirectDrawGammaControl::EXPORTS,
            ),
        }
    };
    crate::com::try_new_object(ctx, "ddraw", vtable, methods).ok()
}

/// The COM pointer of `surface`'s interface `iface`, made on first use (QueryInterface,
/// GetAttachedSurface through another version).
pub fn surface_iface(
    ctx: &mut Context,
    surface: &Rc<RefCell<Surface>>,
    iface: SurfIface,
) -> Option<u32> {
    let have = surface.borrow().ifaces.at(iface);
    if have != 0 {
        return Some(have);
    }
    let addr = new_surface_iface(ctx, iface)?;
    surface.borrow_mut().ifaces.set(iface, addr);
    state().surf.borrow_mut().insert(addr, surface.clone());
    Some(addr)
}

/// IDirectDrawSurface*::AddRef. Wine: dlls/ddraw/surface.c ddraw_surface1_AddRef ..
/// ddraw_surface7_AddRef: the interface's own count goes up and is returned. (Not a live
/// surface: 0.)
pub fn surface_addref(this: u32) -> u32 {
    let Some((surface, iface)) = surface_of(this) else {
        return 0;
    };
    let mut surface = surface.borrow_mut();
    surface.refs = surface.refs.saturating_add(1);
    let r = surface.iface_refs.at(iface).saturating_add(1);
    surface.iface_refs.set(iface, r);
    r
}

/// IDirectDrawSurface*::QueryInterface. Wine: dlls/ddraw/surface.c
/// ddraw_surface7_QueryInterface (the others call it): *out is cleared first; a NULL riid is
/// DDERR_INVALIDPARAMS; each IDirectDrawSurface version (IUnknown is IDirectDrawSurface) is
/// handed out with a reference added on it; IDirectDrawColorControl is E_NOINTERFACE; anything
/// else is E_INVALIDARG for a surface created through IDirectDraw..IDirectDraw4 and
/// E_NOINTERFACE for IDirectDraw7's. Wine also hands out IDirectDrawGammaControl, the
/// Direct3D devices and IDirect3DTexture(2): this DirectDraw has no Direct3D (refused, faked).
pub fn surface_query_interface(ctx: &mut Context, this: u32, riid: u32, out: u32) -> DD {
    if out != 0 {
        crate::guest::write_bytes(&mut ctx.memory, out, &0u32.to_le_bytes());
    }
    if riid == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let Some((surface, iface)) = surface_of(this) else {
        log::warn!("IDirectDrawSurface::QueryInterface({this:#x}): not a live surface");
        return DD::ERR_INVALIDOBJECT;
    };
    let name = crate::guest::bytes(&ctx.memory, riid, 16)
        .and_then(|b| <[u8; 16]>::try_from(b).ok())
        .and_then(|g| crate::faked::guid_name(&g));
    let want = match name {
        Some("IID_IDirectDrawSurface7") => Some(SurfIface::V7),
        Some("IID_IDirectDrawSurface4") => Some(SurfIface::V4),
        Some("IID_IDirectDrawSurface3") => Some(SurfIface::V3),
        Some("IID_IDirectDrawSurface2") => Some(SurfIface::V2),
        Some("IID_IDirectDrawSurface" | "IID_IUnknown") => Some(SurfIface::V1),
        Some("IID_IDirectDrawGammaControl") => Some(SurfIface::Gamma),
        _ => None,
    };
    let Some(want) = want else {
        // IDirect3DTexture(2) and version 1 devices: d3dim's, through the bridge.
        if let Some(hr) = crate::d3dim::bridge::surface_qi(ctx, this, riid, out) {
            return crate::d3dim::bridge::to_dd(hr);
        }
        if name != Some("IID_IDirectDrawColorControl") {
            crate::faked::qi_refused(&ctx.memory, "ddraw", iface.name(), riid);
        }
        let created_by_7 = surface.borrow().version == SurfIface::V7;
        return if created_by_7 || name == Some("IID_IDirectDrawColorControl") {
            DD::E_NOINTERFACE
        } else {
            DD::ERR_INVALIDPARAMS
        };
    };
    let Some(addr) = surface_iface(ctx, &surface, want) else {
        return DD::E_NOINTERFACE;
    };
    surface_addref(addr);
    if out == 0 || !crate::guest::write_bytes(&mut ctx.memory, out, &addr.to_le_bytes()) {
        crate::guest::bad_pointer("IDirectDrawSurface::QueryInterface", out);
    }
    DD::OK
}

/// IDirectDrawSurface*::Release: drop a reference on interface `addr` of its surface, returning
/// that interface's references left (Wine: ddraw_surface1_Release .. ddraw_surface7_Release).
/// When no interface has one left the surface is freed (ddraw_surface_release_iface), and a
/// flipping chain dies with its root: the chain's reference on the attached (back buffer)
/// surface is dropped too, freeing it unless the program still holds one (from
/// GetAttachedSurface, which adds one, as real DirectDraw does). A mipmap's sublevels and a
/// cube map's other faces go with their root whatever the program still holds on them (Wine:
/// ddraw_surface_cleanup destroys the implicit complex children; dsurface.c CubeMapTest:635
/// finds none left after the root's release although CubeTestLvl2Enum kept references).
pub fn release_surface(ctx: &mut Context, addr: u32) -> u32 {
    release_surface_as(ctx, addr, false)
}

/// release_surface; `force`: `addr`'s surface is freed whatever references it has left (a
/// sublevel or face going with its root).
fn release_surface_as(ctx: &mut Context, addr: u32, force: bool) -> u32 {
    let mut result = None;
    let mut next = Some(addr);
    let mut force = force;
    // Past the first surface: a chain member going with its root (`next`).
    let mut chained = false;
    while let Some(addr) = next.take() {
        let (remaining, iface_left) = {
            let Some((surface, iface)) = surface_of(addr) else {
                break;
            };
            let mut surface = surface.borrow_mut();
            if std::mem::take(&mut force) {
                surface.refs = 1;
                surface.iface_refs.0.fill(0);
                surface.iface_refs.set(iface, 1);
            }
            if std::mem::take(&mut chained) {
                // DeleteAttachedSurface's extra references are not the program's: only those
                // it took keep a back buffer alive past its root (b70f9d61).
                let extra = std::mem::take(&mut surface.detach_extra);
                let mut dropped = 0u32;
                for (r, n) in surface.iface_refs.0.iter_mut().zip(extra.0) {
                    let n = n.min(*r);
                    *r = r.saturating_sub(n);
                    dropped = dropped.saturating_add(n);
                }
                surface.refs = surface.refs.saturating_sub(dropped);
            }
            surface.refs = surface.refs.saturating_sub(1);
            let r = surface.iface_refs.at(iface).saturating_sub(1);
            surface.iface_refs.set(iface, r);
            // A Release by the program uses up the extra references first: they cannot exceed
            // what is left on the interface, less the chain's own reference on the one the
            // surface was created as.
            let chain_ref = u32::from(surface.version == iface && surface.primary.is_some());
            let extra = surface
                .detach_extra
                .at(iface)
                .min(r.saturating_sub(chain_ref));
            surface.detach_extra.set(iface, extra);
            (surface.refs, r)
        };
        result.get_or_insert(iface_left);
        if remaining > 0 {
            break;
        }
        let Some(surface) = state().surf.borrow_mut().remove(&addr) else {
            break;
        };
        crate::ddraw::flip_chain::detach_flip_members(ctx, &surface);
        let mut surface = surface.borrow_mut();
        for a in surface.ifaces.0 {
            if a != 0 {
                state().surf.borrow_mut().remove(&a);
            }
        }
        // A DC still out goes with the surface (Wine: wined3d_texture_cleanup destroys the
        // texture's DCs).
        let dc = {
            let mut dcs = SURFACE_DCS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let at = dcs.iter().position(|&(s, _)| s == surface.addr);
            at.map(|at| dcs.remove(at).1)
        };
        if let Some(dc) = dc {
            gdi32::lock().release_dc(dc);
        }
        // The primary is gone: the window's GDI frames are shown again (Window::flush), unless
        // another live surface still shows on that window (a second primary).
        if let Target::Window(window) = &surface.target {
            let other = state().surf.borrow().values().any(|s| {
                s.try_borrow()
                    .is_ok_and(|s| matches!(&s.target, Target::Window(w) if Rc::ptr_eq(w, window)))
            });
            if !other {
                window.borrow_mut().ddraw_primary = false;
            }
        }
        // Games recreate surfaces when changing screens, so returning the
        // pixels keeps the heap from growing without bound.
        if let Some(pixels) = surface.pixels.take() {
            if !surface.user_memory {
                kernel32::lock().process_heap.free(&mut ctx.memory, pixels);
            }
        }
        let private: Vec<_> = surface.private.drain().map(|(_, v)| v).collect();
        let explicit: Vec<_> = surface.explicit.drain(..).collect();
        let faces: Vec<_> = surface.faces.drain(..).collect();
        if let Some(holder) = surface.holder.take() {
            ddraw_release(holder);
        }
        // A palette or clipper attached to the surface loses the surface's reference.
        if let Some(p) = surface.palette.take() {
            crate::ddraw::palette::palette_unref(&p);
        }
        if let Some(clipper) = surface.clipper.take() {
            crate::ddraw::clipper::clipper_release(clipper);
        }
        // Break the primary <-> attached cycle, so the surfaces themselves are dropped.
        surface.primary = None;
        if let Some(attached) = surface.attached.take() {
            let mut attached = attached.borrow_mut();
            attached.primary = None;
            next = Some(attached.addr);
            force = attached.desc.ddsCaps.dwCaps2 & DDSCAPS2_MIPMAPSUBLEVEL != 0;
            chained = true;
        }
        let gone_addr = surface.addr;
        drop(surface);
        // Its Direct3D side (GPU copy, texture interfaces, a version 1 device) goes too.
        crate::d3dim::bridge::released(ctx, gone_addr);
        crate::ddraw::surface::drop_private_data(ctx, private);
        // A cube map's other faces (each with its mip chain) go with the root.
        for f in faces {
            let addr = {
                let mut f = f.borrow_mut();
                f.primary = None;
                f.addr
            };
            release_surface_as(ctx, addr, true);
        }
        // Explicitly attached surfaces lose the reference the attachment held.
        for e in explicit {
            let by = {
                let mut e = e.borrow_mut();
                match e.extra_parents.iter().position(|x| x.1 == gone_addr) {
                    // A further render target of a Z-buffer: its own attachment goes.
                    Some(i) => Some(e.extra_parents.remove(i).2),
                    None => {
                        e.primary = None;
                        let by = e.attached_by.take();
                        crate::ddraw::surface::promote_extra_parent(&mut e);
                        by
                    }
                }
            };
            if let Some(by) = by {
                release_surface(ctx, by);
            }
        }
    }
    result.unwrap_or(0)
}

/// A new surface's row pitch: rows are aligned to 8 bytes, in video and in system memory.
/// Wine: dlls/ddraw/ddraw_private.h DDRAW_STRIDE_ALIGNMENT (8, the wined3d device's surface
/// alignment; wined3d/utils.c wined3d_format_calculate_pitch); ddraw/tests ddraw1-7.c
/// test_create_surface_pitch: a 63-pixel X8R8G8B8 surface has pitch 0x100 in video memory and
/// in system memory from 32-bit ddraw (pitch_out32; the 0xfc of system memory is 64-bit
/// ddraw's pitch_out64, issues 1457 and 1578). Blits, locks, fills, GetDC, presenting and the
/// d3dim copies all step rows by the pitch (Surface::stride).
pub fn surface_pitch(width: u32, bytes_per_pixel: u32) -> u32 {
    width.saturating_mul(bytes_per_pixel).saturating_add(7) & !7
}

#[derive(Clone, Copy)]
struct SurfaceParams {
    iface: SurfIface,
    is_primary: bool,
    width: u32,
    height: u32,
    bytes_per_pixel: u32,
}

/// DDSCAPS2_ caps (Wine include/ddraw.h).
const DDSCAPS2_CUBEMAP: u32 = 0x200;
const DDSCAPS2_CUBEMAP_ALLFACES: u32 = 0xfc00;
const DDSCAPS2_TEXTUREMANAGE: u32 = 0x10;
const DDSCAPS2_D3DTEXTUREMANAGE: u32 = 0x20000;
pub(crate) const DDSCAPS2_MIPMAPSUBLEVEL: u32 = 0x10000;

/// Whether surfaces of this pixel format can be made here: 8-bit palette-indexed, and RGB at
/// 16, 24 and 32 bits (what Surface::to_rgba converts), as Wine's
/// dlls/ddraw/utils.c wined3dformat_from_ddrawformat reads a format (DDPF_PALETTEINDEXED8
/// first, then DDPF_RGB by bit count). Wine also makes 1/2/4-bit indexed, RGB332, FourCC, depth
/// and luminance formats through wined3d, which this device lacks.
pub fn format_supported(pf: &DDPIXELFORMAT) -> bool {
    const DDPF_PALETTEINDEXED8: u32 = 0x20;
    const DDPF_RGB: u32 = 0x40;
    if pf.dwFlags & DDPF_PALETTEINDEXED8 != 0 {
        return pf.dwRGBBitCount == 8;
    }
    if pf.dwFlags & DDPF_ZBUFFER != 0 {
        return zbuffer_bytes(pf).is_some();
    }
    pf.dwFlags & DDPF_RGB != 0 && matches!(pf.dwRGBBitCount, 16 | 24 | 32)
}

const DDPF_ZBUFFER: u32 = 0x400;

/// A DXTn level's row pitch: the 4x4 blocks across (a partial block counts whole) times a
/// block's bytes (Wine: dlls/wined3d/utils.c wined3d_format_calculate_pitch, row_pitch =
/// blocks across x block_byte_count).
fn dxt_pitch(width: u32, block: u32) -> u32 {
    width.div_ceil(4).saturating_mul(block)
}

/// A DXTn level's bytes, its DDSD_LINEARSIZE: the row pitch times the 4x4 block rows (Wine:
/// wined3d_format_calculate_pitch, slice_pitch = row_pitch x blocks down, which
/// ddraw_texture_init reports as each level's dwLinearSize).
fn dxt_linear_size(width: u32, height: u32, block: u32) -> u32 {
    dxt_pitch(width, block).saturating_mul(height.div_ceil(4))
}

/// The bytes of a 4x4 block of a DXTn FourCC format (DXT1 8, DXT2-5 16), else None.
pub(crate) fn dxt_block_bytes(pf: &DDPIXELFORMAT) -> Option<u32> {
    const DDPF_FOURCC: u32 = 0x4;
    if pf.dwFlags & DDPF_FOURCC == 0 {
        return None;
    }
    match &pf.dwFourCC.to_le_bytes() {
        b"DXT1" => Some(8),
        b"DXT2" | b"DXT3" | b"DXT4" | b"DXT5" => Some(16),
        _ => None,
    }
}

const DDPF_STENCILBUFFER: u32 = 0x4000;

/// A Z buffer format's bytes per pixel, or None for one Wine has no format for. Wine:
/// dlls/ddraw/utils.c wined3dformat_from_ddrawformat (DDPF_ZBUFFER: 16 bits D16, 24 X8D24,
/// 32 with mask 0xffffff/0xffffff00 X8D24 or 0xffffffff D32; with DDPF_STENCILBUFFER 16/1
/// S1D15, 32/8 D24S8, 32/4 S4X4D24). The union: dwZBufferBitDepth is dwRGBBitCount,
/// dwStencilBitDepth dwRBitMask, dwZBitMask dwGBitMask.
fn zbuffer_bytes(pf: &DDPIXELFORMAT) -> Option<u32> {
    let (depth, stencil, zmask) = (pf.dwRGBBitCount, pf.dwRBitMask, pf.dwGBitMask);
    if pf.dwFlags & DDPF_STENCILBUFFER != 0 {
        return match (depth, stencil) {
            (16, 1) => Some(2),
            (32, 8 | 4) => Some(4),
            _ => None,
        };
    }
    match depth {
        16 => Some(2),
        24 => Some(4),
        32 if matches!(zmask, 0x00ff_ffff | 0xffff_ff00 | 0xffff_ffff) => Some(4),
        _ => None,
    }
}

/// Make a surface (with its flip chain) for IDirectDraw*::CreateSurface. Wine:
/// dlls/ddraw/surface.c ddraw_surface_create: the description's caps are checked as there
/// (DDERR_INVALIDCAPS / DDERR_INVALIDPARAMS / DDERR_NOEXCLUSIVEMODE / DDERR_NOCOLORKEYHW ..),
/// then completed: DDSD_CAPS, the display mode's pixel format and (for a primary) size when not
/// given, DDSCAPS_FRONTBUFFER on a flip chain's root, DDSCAPS_VISIBLE on a primary, and video
/// memory (DDSCAPS_VIDEOMEMORY | DDSCAPS_LOCALVIDMEM) unless system memory was asked for or the
/// format can't live in video memory (then DDSCAPS_SYSTEMMEMORY). `version` is the DirectDraw
/// interface's (1, 2, 4 or 7), `iface` the surfaces' interface.
pub fn create_surface_chain(
    ctx: &mut Context,
    this: u32,
    mut desc: DDSURFACEDESC2,
    outer: u32,
    iface: SurfIface,
    version: u32,
) -> Result<Rc<RefCell<Surface>>, DD> {
    if outer != 0 {
        return Err(DD::CLASS_E_NOAGGREGATION);
    }
    // Wine: dlls/ddraw/surface.c ddraw_surface_create: ddraw_update_lost_surfaces before the
    // new surface joins the list (this object's surfaces made before its mode change are lost).
    if let Some(generation) = state().get_ddraw(this).map(|dd| dd.generation) {
        crate::ddraw::surface::update_lost_surfaces(generation);
    }
    let Some((coop, mode, create_mode)) = state()
        .get_ddraw(this)
        .map(|dd| (dd.cooperative_level, dd.display_mode(), dd.create_mode))
    else {
        return Err(DD::ERR_INVALIDOBJECT);
    };
    let caps = |d: &DDSURFACEDESC2| d.ddsCaps.dwCaps.bits();
    let caps2 = |d: &DDSURFACEDESC2| d.ddsCaps.dwCaps2;
    let has = |d: &DDSURFACEDESC2, c: DDSCAPS| d.ddsCaps.dwCaps.bits() & c.bits() != 0;
    desc.dwFlags.insert(DDSD::CAPS);
    if has(&desc, DDSCAPS::COMPLEX)
        && !has(&desc, DDSCAPS::FLIP | DDSCAPS::MIPMAP)
        && caps2(&desc) & DDSCAPS2_CUBEMAP == 0
    {
        return Err(DD::ERR_INVALIDCAPS);
    }
    if desc.dwFlags.contains(DDSD::MIPMAPCOUNT) && !has(&desc, DDSCAPS::COMPLEX) {
        return Err(DD::ERR_INVALIDCAPS);
    }
    if has(&desc, DDSCAPS::FLIP) {
        if !desc.dwFlags.contains(DDSD::BACKBUFFERCOUNT) || desc.dwBackBufferCount_dwDepth == 0 {
            return Err(DD::ERR_INVALIDCAPS);
        }
        if !has(&desc, DDSCAPS::COMPLEX) {
            return Err(DD::ERR_INVALIDCAPS);
        }
        if caps2(&desc) & DDSCAPS2_CUBEMAP != 0 {
            return Err(DD::ERR_INVALIDPARAMS);
        }
        // Windows makes a flippable texture chain (ddraw1.c test_flip 5500, ddraw2.c 6059,
        // ddraw4.c 7719, ddraw7.c 7794, all todo_wine: Wine's ddraw_surface_create refuses it
        // with DDERR_INVALIDCAPS, "Flippable textures not implemented"). It is an ordinary
        // chain here: Flip rotates the pixels and the d3dim bridge's GPU copies with them.
        // A mipmapped one stays refused, as Wine.
        if has(&desc, DDSCAPS::TEXTURE) && has(&desc, DDSCAPS::MIPMAP) {
            crate::faked::faked!(
                "ddraw",
                "CreateSurface: a flippable mipmapped texture is refused (DDERR_INVALIDCAPS, as Wine; Windows may make it)"
            );
            return Err(DD::ERR_INVALIDCAPS);
        }
    } else if desc.dwFlags.contains(DDSD::BACKBUFFERCOUNT) {
        return Err(if caps2(&desc) & DDSCAPS2_CUBEMAP != 0 {
            DD::ERR_INVALIDPARAMS
        } else {
            DD::ERR_INVALIDCAPS
        });
    }
    if has(&desc, DDSCAPS::PRIMARYSURFACE) {
        if has(&desc, DDSCAPS::TEXTURE) {
            return Err(DD::ERR_INVALIDCAPS);
        }
        if has(&desc, DDSCAPS::COMPLEX) && !has(&desc, DDSCAPS::FLIP) {
            return Err(DD::ERR_INVALIDCAPS);
        }
        if has(&desc, DDSCAPS::FLIP) && coop & crate::ddraw::methods::DDSCL_EXCLUSIVE == 0 {
            return Err(DD::ERR_NOEXCLUSIVEMODE);
        }
    }
    let vs = (DDSCAPS::VIDEOMEMORY | DDSCAPS::SYSTEMMEMORY).bits();
    if caps(&desc) & vs == vs {
        return Err(DD::ERR_INVALIDCAPS);
    }
    if has(&desc, DDSCAPS::ALLOCONLOAD | DDSCAPS::MIPMAP) && !has(&desc, DDSCAPS::TEXTURE) {
        return Err(DD::ERR_INVALIDCAPS);
    }
    if caps2(&desc) & DDSCAPS2_CUBEMAP_ALLFACES != 0 && caps2(&desc) & DDSCAPS2_CUBEMAP == 0 {
        return Err(DD::ERR_INVALIDCAPS);
    }
    if caps2(&desc) & DDSCAPS2_CUBEMAP != 0 && caps2(&desc) & DDSCAPS2_CUBEMAP_ALLFACES == 0 {
        return Err(DD::ERR_INVALIDPARAMS);
    }
    if caps2(&desc) & DDSCAPS2_CUBEMAP != 0
        && caps2(&desc) & DDSCAPS2_CUBEMAP_ALLFACES != DDSCAPS2_CUBEMAP_ALLFACES
    {
        // Wine: ddraw_surface_create's FIXME("Partial cube maps not implemented."): all six
        // faces are made, as there.
        crate::faked::faked!(
            "ddraw",
            "CreateSurface: a partial cube map (not DDSCAPS2_CUBEMAP_ALLFACES) gets all six faces, as Wine's"
        );
    }
    let managed = DDSCAPS2_TEXTUREMANAGE | DDSCAPS2_D3DTEXTUREMANAGE;
    if caps2(&desc) & managed != 0 && (!has(&desc, DDSCAPS::TEXTURE) || caps(&desc) & vs != 0) {
        return Err(DD::ERR_INVALIDCAPS);
    }
    if has(&desc, DDSCAPS::WRITEONLY) && caps2(&desc) & managed == 0 {
        return Err(DD::ERR_INVALIDCAPS);
    }
    let (mode_w, mode_h, mode_bpp) = mode;
    if !desc.dwFlags.contains(DDSD::PIXELFORMAT) {
        desc.dwFlags.insert(DDSD::PIXELFORMAT);
        desc.ddpfPixelFormat = crate::ddraw::pixel_format(mode_bpp.saturating_mul(8));
    }
    if !desc.dwFlags.contains(DDSD::WIDTH) || !desc.dwFlags.contains(DDSD::HEIGHT) {
        if !has(&desc, DDSCAPS::PRIMARYSURFACE) {
            return Err(DD::ERR_INVALIDPARAMS);
        }
        desc.dwFlags.insert(DDSD::WIDTH | DDSD::HEIGHT);
        desc.dwWidth = mode_w;
        desc.dwHeight = mode_h;
    }
    if desc.dwWidth == 0 || desc.dwHeight == 0 {
        return Err(DD::ERR_INVALIDPARAMS);
    }
    if has(&desc, DDSCAPS::FLIP) {
        desc.ddsCaps.dwCaps.insert(DDSCAPS::FRONTBUFFER);
    }
    if has(&desc, DDSCAPS::PRIMARYSURFACE) {
        desc.ddsCaps.dwCaps.insert(DDSCAPS::VISIBLE);
    }
    if has(&desc, DDSCAPS::MIPMAP) {
        if has(&desc, DDSCAPS::COMPLEX) {
            if desc.dwFlags.contains(DDSD::MIPMAPCOUNT) {
                if desc.dwMipMapCount_dwRefreshRate_dwSrcVBHandle == 0 {
                    return Err(DD::ERR_INVALIDPARAMS);
                }
            } else {
                let side = if version == 7 {
                    desc.dwWidth.max(desc.dwHeight)
                } else {
                    desc.dwWidth.min(desc.dwHeight)
                };
                desc.dwMipMapCount_dwRefreshRate_dwSrcVBHandle =
                    side.checked_ilog2().map_or(1, |l| l.saturating_add(1));
            }
        } else {
            desc.dwMipMapCount_dwRefreshRate_dwSrcVBHandle = 1;
        }
        desc.dwFlags.insert(DDSD::MIPMAPCOUNT);
    }
    let supported = format_supported(&desc.ddpfPixelFormat);
    // An emulation-only object's Z buffers live in system memory, and it has no 24-bit one
    // (Windows, ddraw/tests ddraw1.c test_caps: 16 and 32 bits S_OK with SYSTEMMEMORY|ZBUFFER,
    // 24 DDERR_INVALIDPIXELFORMAT; Wine's REF device todo's both). Other surfaces are placed
    // as on a default object.
    let emulated_z = create_mode == CreateMode::EmulationOnly
        && desc.ddpfPixelFormat.dwFlags & DDPF_ZBUFFER != 0;
    if emulated_z
        && desc.ddpfPixelFormat.dwFlags & DDPF_STENCILBUFFER == 0
        && desc.ddpfPixelFormat.dwRGBBitCount == 24
    {
        return Err(DD::ERR_INVALIDPIXELFORMAT);
    }
    let dxt = dxt_block_bytes(&desc.ddpfPixelFormat);
    if dxt.is_some() {
        // No DXTn format is advertised for textures (EnumTextureFormats) or overlays, so one
        // the driver would place, in video memory or managed is DDERR_INVALIDPARAMS; in system
        // memory it is made when it is whole 4x4 blocks, else DDERR_INVALIDPARAMS (Windows,
        // ddraw4.c test_block_formats_creation:6615).
        let aligned = desc.dwWidth & 3 == 0 && desc.dwHeight & 3 == 0;
        if !has(&desc, DDSCAPS::SYSTEMMEMORY) || !aligned {
            return Err(DD::ERR_INVALIDPARAMS);
        }
        if desc.dwFlags.contains(DDSD::LPSURFACE) {
            crate::faked::faked!(
                "ddraw",
                "CreateSurface: a DXTn surface in the program's memory is refused (DDERR_INVALIDPARAMS)"
            );
            return Err(DD::ERR_INVALIDPARAMS);
        }
        crate::faked::faked!(
            "ddraw",
            "CreateSurface: DXTn system-memory surfaces hold their blocks but are never decoded (draws sample nothing from them; Blt sees raw bytes)"
        );
    }
    if caps(&desc) & vs == 0 {
        if caps2(&desc) & managed == 0 {
            if supported && !emulated_z {
                desc.ddsCaps.dwCaps.insert(DDSCAPS::VIDEOMEMORY);
            } else {
                desc.ddsCaps.dwCaps.insert(DDSCAPS::SYSTEMMEMORY);
            }
        } else if !has(&desc, DDSCAPS::TEXTURE) {
            desc.ddsCaps
                .dwCaps
                .insert(DDSCAPS::LOCALVIDMEM | DDSCAPS::VIDEOMEMORY);
        }
    }
    if has(&desc, DDSCAPS::OVERLAY) && has(&desc, DDSCAPS::SYSTEMMEMORY) {
        return Err(DD::ERR_NOOVERLAYHW);
    }
    if caps2(&desc) & managed != 0 {
        desc.ddsCaps.dwCaps.insert(DDSCAPS::SYSTEMMEMORY);
    }
    if has(&desc, DDSCAPS::VIDEOMEMORY) {
        desc.ddsCaps.dwCaps.insert(DDSCAPS::LOCALVIDMEM);
    }
    if desc.dwFlags.contains(DDSD::LPSURFACE) {
        if !has(&desc, DDSCAPS::SYSTEMMEMORY) {
            return Err(DD::ERR_INVALIDCAPS);
        }
        if version < 4 || desc.lpSurface == 0 || !desc.dwFlags.contains(DDSD::PITCH) {
            return Err(DD::ERR_INVALIDPARAMS);
        }
    }
    let ranged = |flag: DDSD, k: &DDCOLORKEY| {
        desc.dwFlags.contains(flag) && k.dwColorSpaceLowValue != k.dwColorSpaceHighValue
    };
    if ranged(
        DDSD::CKDESTOVERLAY,
        &desc.ddckCKDestOverlay_dwEmptyFaceColor,
    ) || ranged(DDSD::CKDESTBLT, &desc.ddckCKDestBlt)
        || ranged(DDSD::CKSRCOVERLAY, &desc.ddckCKSrcOverlay)
        || ranged(DDSD::CKSRCBLT, &desc.ddckCKSrcBlt)
    {
        return Err(DD::ERR_NOCOLORKEYHW);
    }
    if !supported && dxt.is_none() {
        // A format this device can't hold or show (FourCC, depth, luminance ..): Wine makes it
        // in system memory through wined3d. Refused, and logged.
        crate::faked::faked!(
            "ddraw",
            "CreateSurface: pixel formats other than 8-bit palettized, 16/24/32-bit RGB and Z buffers are refused (DDERR_INVALIDPIXELFORMAT)"
        );
        return Err(DD::ERR_INVALIDPIXELFORMAT);
    }
    let bytes_per_pixel = zbuffer_bytes(&desc.ddpfPixelFormat)
        .filter(|_| desc.ddpfPixelFormat.dwFlags & DDPF_ZBUFFER != 0)
        .unwrap_or(desc.ddpfPixelFormat.dwRGBBitCount.div_ceil(8));
    // A DXTn surface: a byte a pixel at most (DXT1 half that), so a byte a pixel holds it.
    let bytes_per_pixel = if dxt.is_some() { 1 } else { bytes_per_pixel };
    let pitch = surface_pitch(desc.dwWidth, bytes_per_pixel);
    if let Some(block) = dxt {
        // Wine: dlls/ddraw/surface.c ddraw_texture_init: a compressed format's description
        // has DDSD_LINEARSIZE, the blocks' bytes (ddraw4.c test_block_formats_creation 6669-6675).
        desc.lPitch_dwLinearSize = dxt_linear_size(desc.dwWidth, desc.dwHeight, block);
    } else if !desc.dwFlags.contains(DDSD::LPSURFACE) {
        desc.lPitch_dwLinearSize = pitch;
    } else {
        // Wine: dlls/ddraw/surface.c ddraw_texture_init, "Validate the pitch": a program's
        // memory needs a pitch of at least the row's bytes, a multiple of 4 (ddraw7.c
        // test_create_surface_pitch tests 10-12: 0xfe and 0xf8 are DDERR_INVALIDPARAMS for a
        // 63-pixel 32-bit row, 0xfc is accepted; issue 1578).
        let p = desc.lPitch_dwLinearSize;
        if p < desc.dwWidth.saturating_mul(bytes_per_pixel) || p & 3 != 0 {
            return Err(DD::ERR_INVALIDPARAMS);
        }
    }
    // Wine: dlls/ddraw/surface.c ddraw_texture_init: every level's description has DDSD_PITCH
    // (and not DDSD_LINEARSIZE) for an uncompressed format. Without it a DDSURFACEDESC
    // (IDirectDrawSurface..3's Lock and GetSurfaceDesc, DDSD2_to_DDSD) carries no pitch.
    if dxt.is_some() {
        desc.dwFlags.insert(DDSD::LINEARSIZE);
        desc.dwFlags.remove(DDSD::PITCH);
    } else {
        desc.dwFlags.insert(DDSD::PITCH);
        desc.dwFlags.remove(DDSD::LINEARSIZE);
    }
    let is_primary = has(&desc, DDSCAPS::PRIMARYSURFACE);
    let back_count = if desc.dwFlags.contains(DDSD::BACKBUFFERCOUNT) {
        desc.dwBackBufferCount_dwDepth
    } else {
        0
    };
    let mut dd = state().get_ddraw(this).ok_or(DD::ERR_INVALIDOBJECT)?;
    if is_primary && dd.cooperative_level & crate::ddraw::methods::DDSCL_EXCLUSIVE != 0 {
        // Wine: ddraw_surface_create resets the device to the current mode (d3d_mode).
        dd.swapchain_mode = Some(crate::user32::display_mode());
    }
    let window = dd.window.clone();
    let params = SurfaceParams {
        iface,
        is_primary,
        width: desc.dwWidth,
        height: desc.dwHeight,
        bytes_per_pixel,
    };
    drop(dd);
    let Some(addr) = new_surface_iface(ctx, iface) else {
        return Err(DD::ERR_GENERIC);
    };
    dd = state().get_ddraw(this).ok_or(DD::ERR_INVALIDOBJECT)?;
    let root = dd.create_one_surface(addr, &params, window.clone());
    drop(dd);
    {
        let mut r = root.borrow_mut();
        r.desc = desc.clone();
        r.dd_version = version;
        if desc.dwFlags.contains(DDSD::LPSURFACE) {
            r.pixels = Some(desc.lpSurface);
            r.user_memory = true;
            // The surface's description has neither (Wine: ddraw_texture_init clears
            // DDSD_LPSURFACE and lpSurface on every level; ddraw7.c test_create_surface_pitch:
            // GetSurfaceDesc flags DDSD_PITCH only, lpSurface NULL; issue 1578). Lock hands out
            // the memory.
            r.desc.dwFlags.remove(DDSD::LPSURFACE);
            r.desc.lpSurface = 0;
        }
        if desc.dwFlags.contains(DDSD::CKSRCBLT) {
            r.src_color_key = Some(ColorKey {
                low: desc.ddckCKSrcBlt.dwColorSpaceLowValue,
                high: desc.ddckCKSrcBlt.dwColorSpaceHighValue,
            });
        }
        if desc.dwFlags.contains(DDSD::CKDESTBLT) {
            r.dst_color_key = Some(ColorKey {
                low: desc.ddckCKDestBlt.dwColorSpaceLowValue,
                high: desc.ddckCKDestBlt.dwColorSpaceHighValue,
            });
        }
    }
    // Wine: dlls/ddraw/surface.c ddraw_surface_create: the front of a flip chain is its start
    // (is_flip_chain_start), which DeleteAttachedSurface refuses to detach (issue 689).
    if desc.dwFlags.contains(DDSD::BACKBUFFERCOUNT) {
        root.borrow_mut().flip_chain_start = true;
    }
    let mut last = root.clone();
    for i in 0..back_count {
        let Some(addr) = new_surface_iface(ctx, iface) else {
            let root_addr = root.borrow().addr;
            release_surface(ctx, root_addr);
            return Err(DD::ERR_GENERIC);
        };
        let params = SurfaceParams {
            is_primary: false,
            ..params
        };
        let Some(mut dd) = state().get_ddraw(this) else {
            return Err(DD::ERR_INVALIDOBJECT);
        };
        let back = dd.create_one_surface(addr, &params, window.clone());
        drop(dd);
        {
            let mut b = back.borrow_mut();
            let mut d = desc.clone();
            let strip = DDSCAPS::VISIBLE
                | DDSCAPS::PRIMARYSURFACE
                | DDSCAPS::FRONTBUFFER
                | DDSCAPS::BACKBUFFER;
            d.ddsCaps.dwCaps.remove(strip);
            if i == 0 {
                d.ddsCaps.dwCaps.insert(DDSCAPS::BACKBUFFER);
            }
            d.dwBackBufferCount_dwDepth = 0;
            b.desc = d;
            b.dd_version = version;
            b.primary = Some(last.clone());
            b.src_color_key = root.borrow().src_color_key;
            b.dst_color_key = root.borrow().dst_color_key;
        }
        last.borrow_mut().attached = Some(back.clone());
        last = back;
    }
    if back_count > 0 {
        last.borrow_mut().ring_root = Some(Rc::downgrade(&root));
    }
    // A mipmap's sublevels, each half the last (at least 1 pixel), chained from the top level.
    // Wine: dlls/ddraw/surface.c ddraw_texture_init (level j: the mip's size, dwMipMapCount
    // levels - j, DDSCAPS2_MIPMAPSUBLEVEL, its own pitch; prev_level->complex_array[0] = mip).
    let levels = if has(&desc, DDSCAPS::MIPMAP) {
        desc.dwMipMapCount_dwRefreshRate_dwSrcVBHandle
    } else {
        1
    };
    let level = LevelMaker {
        this,
        iface,
        version,
        params,
        bytes_per_pixel,
        window: window.clone(),
    };
    let fail = |ctx: &mut Context, e: DD| {
        let root_addr = root.borrow().addr;
        release_surface(ctx, root_addr);
        e
    };
    // provenance: wine-informed dlls/ddraw/surface.c ddraw_texture_init (LGPL-2.1-or-later)
    // A cube map: the root is the positive X face; the other faces follow, each a full mip
    // chain (Wine: dlls/ddraw/surface.c ddraw_texture_init, layer i's level 0 at the root's
    // complex_array[layers - 1 - i], every level's dwCaps2 with its own face's bit only).
    let cube = caps2(&desc) & DDSCAPS2_CUBEMAP != 0;
    const FACES: [u32; 6] = [0x400, 0x800, 0x1000, 0x2000, 0x4000, 0x8000];
    if cube {
        let mut r = root.borrow_mut();
        r.desc.ddsCaps.dwCaps2 = (r.desc.ddsCaps.dwCaps2 & !DDSCAPS2_CUBEMAP_ALLFACES) | FACES[0];
    }
    if let Err(e) = level.mips(ctx, &root, &root, levels) {
        return Err(fail(ctx, e));
    }
    if cube {
        let mut faces = Vec::new();
        for &bit in FACES.iter().skip(1) {
            let face = match level.make(ctx, &root, desc.dwWidth, desc.dwHeight, 0, levels) {
                Ok(f) => f,
                Err(e) => {
                    // The faces made so far go with the root.
                    root.borrow_mut().faces = faces;
                    return Err(fail(ctx, e));
                }
            };
            {
                let mut f = face.borrow_mut();
                f.desc.ddsCaps.dwCaps2 =
                    (f.desc.ddsCaps.dwCaps2 & !DDSCAPS2_CUBEMAP_ALLFACES) | bit;
                f.desc.ddsCaps.dwCaps2 &= !DDSCAPS2_MIPMAPSUBLEVEL;
                f.primary = Some(root.clone());
            }
            faces.push(face.clone());
            if let Err(e) = level.mips(ctx, &root, &face, levels) {
                root.borrow_mut().faces = faces;
                return Err(fail(ctx, e));
            }
        }
        faces.reverse();
        root.borrow_mut().faces = faces;
    }
    Ok(root)
}

// provenance: wine-informed dlls/ddraw/surface.c ddraw_texture_init (LGPL-2.1-or-later)
/// What making one more level (a mip sublevel or a cube face) of a surface needs.
struct LevelMaker {
    this: u32,
    iface: SurfIface,
    version: u32,
    params: SurfaceParams,
    bytes_per_pixel: u32,
    window: Option<Rc<RefCell<user32::Window>>>,
}

impl LevelMaker {
    /// A surface of `w` x `h` with `root`'s description, as level `j` of `levels`. Wine:
    /// dlls/ddraw/surface.c ddraw_texture_init (the level's size, dwMipMapCount levels - j,
    /// DDSCAPS2_MIPMAPSUBLEVEL below the top, its own pitch, no lpSurface).
    fn make(
        &self,
        ctx: &mut Context,
        root: &Rc<RefCell<Surface>>,
        w: u32,
        h: u32,
        j: u32,
        levels: u32,
    ) -> Result<Rc<RefCell<Surface>>, DD> {
        let addr = new_surface_iface(ctx, self.iface).ok_or(DD::ERR_GENERIC)?;
        let level_params = SurfaceParams {
            is_primary: false,
            width: w,
            height: h,
            ..self.params
        };
        let mut dd = state().get_ddraw(self.this).ok_or(DD::ERR_INVALIDOBJECT)?;
        let level = dd.create_one_surface(addr, &level_params, self.window.clone());
        drop(dd);
        {
            let r = root.borrow();
            let mut m = level.borrow_mut();
            let mut d = r.desc.clone();
            d.dwWidth = w;
            d.dwHeight = h;
            d.lPitch_dwLinearSize = match dxt_block_bytes(&d.ddpfPixelFormat) {
                // Each level's own blocks (Wine: ddraw_texture_init, the level's slice pitch).
                Some(block) => dxt_linear_size(w, h, block),
                None => surface_pitch(w, self.bytes_per_pixel),
            };
            d.dwFlags.remove(DDSD::LPSURFACE);
            d.lpSurface = 0;
            if d.ddsCaps.dwCaps.contains(DDSCAPS::MIPMAP) {
                d.dwMipMapCount_dwRefreshRate_dwSrcVBHandle = levels.saturating_sub(j);
            }
            if j > 0 {
                d.ddsCaps.dwCaps2 |= DDSCAPS2_MIPMAPSUBLEVEL;
            }
            m.desc = d;
            m.dd_version = self.version;
            m.src_color_key = r.src_color_key;
            m.dst_color_key = r.dst_color_key;
        }
        Ok(level)
    }

    /// `top`'s sublevels 1..levels, each half the last (at least 1 pixel), chained from `top`
    /// through `attached` (Wine: prev_level->complex_array[0] = mip), with `top`'s face bit.
    fn mips(
        &self,
        ctx: &mut Context,
        root: &Rc<RefCell<Surface>>,
        top: &Rc<RefCell<Surface>>,
        levels: u32,
    ) -> Result<(), DD> {
        let (w0, h0, caps2) = {
            let t = top.borrow();
            (t.desc.dwWidth, t.desc.dwHeight, t.desc.ddsCaps.dwCaps2)
        };
        let mut prev = top.clone();
        for j in 1..levels {
            let (w, h) = (
                w0.checked_shr(j).unwrap_or(0).max(1),
                h0.checked_shr(j).unwrap_or(0).max(1),
            );
            let mip = self.make(ctx, root, w, h, j, levels)?;
            {
                let mut m = mip.borrow_mut();
                m.desc.ddsCaps.dwCaps2 = caps2 | DDSCAPS2_MIPMAPSUBLEVEL;
                m.primary = Some(prev.clone());
            }
            prev.borrow_mut().attached = Some(mip.clone());
            prev = mip;
        }
        Ok(())
    }
}

/// The surface whose GetDC gave `hdc` (its creation interface's pointer).
pub fn surface_with_dc(hdc: u32) -> Option<u32> {
    let dcs = SURFACE_DCS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    dcs.iter()
        .find(|&&(_, dc)| hdc != 0 && dc.to_raw() == hdc)
        .map(|&(s, _)| s)
}

impl DirectDraw {
    fn create_one_surface(
        &mut self,
        addr: u32,
        params: &SurfaceParams,
        window: Option<Rc<RefCell<user32::Window>>>,
    ) -> Rc<RefCell<Surface>> {
        let target = match &window {
            Some(window) if params.is_primary => {
                window.borrow_mut().ddraw_primary = true;
                Target::Window(window.clone())
            }
            Some(window) => {
                let texture = window
                    .borrow_mut()
                    .host
                    .create_surface(params.width, params.height);
                Target::Texture(texture)
            }
            // No window (DDSCL_NORMAL with none, before the program made its own): the pixels
            // live in guest memory with nothing to show them on.
            None => Target::None,
        };
        let mut ifaces = PerIface::<6>::default();
        ifaces.set(params.iface, addr);
        let mut iface_refs = PerIface::<6>::default();
        iface_refs.set(params.iface, 1);
        static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let surf = Rc::new(RefCell::new(Surface {
            addr,
            refs: 1,
            ifaces,
            iface_refs,
            gamma: None,
            version: params.iface,
            dd_version: 1,
            serial: SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            ddraw_generation: self.generation,
            desc: DDSURFACEDESC2 {
                dwSize: std::mem::size_of::<DDSURFACEDESC2>() as u32,
                dwFlags: DDSD::WIDTH | DDSD::HEIGHT | DDSD::PIXELFORMAT | DDSD::CAPS | DDSD::PITCH,
                dwWidth: params.width,
                dwHeight: params.height,
                lPitch_dwLinearSize: params.width.saturating_mul(params.bytes_per_pixel),
                ddpfPixelFormat: crate::ddraw::pixel_format(
                    params.bytes_per_pixel.saturating_mul(8),
                ),
                ..Default::default()
            },
            holder: None,
            user_memory: false,
            locked: false,
            lock_readonly: false,
            is_lost: false,
            mode_format: None,
            lod: 0,
            priority: 0,
            private: Default::default(),
            overlay: None,
            explicit: Vec::new(),
            extra_parents: Vec::new(),
            attached_by: None,
            detach_extra: PerIface::default(),
            ring_root: None,
            faces: Vec::new(),
            flip_next: None,
            saved_caps: DDSCAPS::empty(),
            flip_chain_start: false,
            clipper: None,
            width: params.width,
            height: params.height,
            bytes_per_pixel: params.bytes_per_pixel,
            target,
            primary: Default::default(),
            attached: Default::default(),
            pixels: None,
            palette: None,
            src_color_key: None,
            dst_color_key: None,
            screen: None,
            shown: None,
            held: false,
        }));
        state().surf.borrow_mut().insert(addr, surf.clone());
        surf
    }
}

/// An overlay's source and destination (Wine: struct wined3d_overlay_info).
#[derive(Default, Clone, Copy)]
pub struct Overlay {
    pub src_rect: RECT,
    pub dst_rect: RECT,
}

pub enum Target {
    Window(Rc<RefCell<user32::Window>>),
    Texture(host::Surface),
    /// Nothing to show it on (made with no window).
    None,
}

/// A DDCOLORKEY: the inclusive range of pixel values a blit treats as
/// transparent.
#[derive(Copy, Clone, Debug)]
pub struct ColorKey {
    pub low: u32,
    pub high: u32,
}

impl ColorKey {
    pub fn matches(&self, pixel: u32) -> bool {
        (self.low..=self.high).contains(&pixel)
    }

    /// The source-key test: the pixel masked to its colour channels, so an X (or A) byte
    /// never stops a match. Wine: dlls/wined3d/surface.c surface_cpu_blt keymask
    /// (0xff at 8 bpp, else the format's R|G|B masks; the key itself is not masked).
    pub fn matches_masked(&self, pixel: u32, mask: u32) -> bool {
        (self.low..=self.high).contains(&(pixel & mask))
    }
}

/// The mask surface_cpu_blt applies to source pixels before the source colour-key test.
/// Wine: dlls/wined3d/surface.c surface_cpu_blt (bpp == 1: 0xff; else get_color_masks R|G|B).
pub fn color_key_mask(bytes_per_pixel: u32, pf: &DDPIXELFORMAT) -> u32 {
    if bytes_per_pixel == 1 {
        0xff
    } else {
        pf.dwRBitMask | pf.dwGBitMask | pf.dwBBitMask
    }
}

pub struct Surface {
    pub addr: u32,
    /// COM reference count. An app that balances AddRef/Release expects the
    /// surface to outlive the matching Release, so this has to be real.
    pub refs: u32,
    /// Each interface's COM pointer (SurfIface order), 0 until handed out; `addr` is the one
    /// the surface was created as.
    pub ifaces: PerIface<6>,
    /// Each interface's own reference count (Wine: ref1 .. ref7); `refs` is their sum.
    pub iface_refs: PerIface<6>,
    /// SetGammaRamp's ramp (768 words: red, green, blue), None for the identity.
    pub gamma: Option<Vec<u16>>,
    /// The interface the surface was created as (Wine: surface->version).
    pub version: SurfIface,
    /// The attached clipper's COM pointer (SetClipper), holding a reference on it.
    pub clipper: Option<u32>,
    /// The DirectDraw interface version that made it (1, 2, 4 or 7; Wine: surface->version).
    pub dd_version: u32,
    /// Creation order (EnumSurfaces walks surfaces in it).
    pub serial: u64,
    /// The DirectDraw object that made it (DirectDraw::generation).
    pub ddraw_generation: u64,
    /// The surface's description as completed at creation (Wine: surface_desc): caps, pixel
    /// format, pitch ..
    pub desc: DDSURFACEDESC2,
    /// The DirectDraw interface it holds a reference on (IDirectDraw4 and 7's surfaces; Wine:
    /// ifaceToRelease), released with it.
    pub holder: Option<u32>,
    /// The pixels are the program's (DDSD_LPSURFACE): never freed here.
    pub user_memory: bool,
    /// Between Lock and Unlock.
    pub locked: bool,
    /// That Lock was DDLOCK_READONLY: its Unlock leaves the GPU copy current (Wine: a
    /// read-only map invalidates no location).
    pub lock_readonly: bool,
    /// Lost to a display mode change until Restore (Wine: surface->is_lost; see
    /// DirectDraw::mode_changed and surface::is_lost).
    pub is_lost: bool,
    /// The display format a SetDisplayMode gave this primary while it was alive (Wine:
    /// ddraw7_SetDisplayMode rewrites ddraw->primary's ddpfPixelFormat after resizing the
    /// swapchain to the new format). The pixels here keep the
    /// format they were made in (`desc`). GetSurfaceDesc reports it; Lock doesn't, as such a
    /// primary is lost (DDERR_SURFACELOST) and Restore refuses it (DDERR_WRONGMODE).
    pub mode_format: Option<DDPIXELFORMAT>,
    /// SetLOD's and SetPriority's values (managed textures).
    pub lod: u32,
    pub priority: u32,
    /// SetPrivateData's entries: (IUnknown pointer?, bytes) by tag.
    pub private: std::collections::HashMap<[u8; 16], (bool, Vec<u8>)>,
    /// An overlay's placement (UpdateOverlay), None while hidden.
    pub overlay: Option<Overlay>,
    /// Surfaces attached with AddAttachedSurface (Wine: next_attached), each holding a reference
    /// on the interface it was attached through (`attached_by`).
    pub explicit: Vec<Rc<RefCell<Surface>>>,
    pub attached_by: Option<u32>,
    /// A Z-buffer's attachments after the first (`primary`, `attached_by`): Windows lets one
    /// Z-buffer serve several render targets (ddraw2.c test_edge_antialiasing 12379, ddraw4.c
    /// 14504; todo_wine, Wine's first_attached check refuses it). Each is the surface it is
    /// attached to (and that surface's `addr`) and the interface that attached it, which holds
    /// a reference.
    pub extra_parents: Vec<(std::rc::Weak<RefCell<Surface>>, u32, u32)>,
    /// References DeleteAttachedSurface added on this surface as the ring's next (Windows'
    /// extra reference, surface::delete_attached_surface_inner), by interface. The program
    /// never took them, so its flip chain's root still frees an implicit back buffer holding
    /// them (ddraw1.c test_surface_attachment 6508; Wine ddraw_surface_cleanup):
    /// release_surface_as discounts them there. A Release by the program uses them up first.
    pub detach_extra: PerIface<6>,
    /// A flip chain's last back buffer: the front buffer, the chain's next after it (Wine:
    /// ddraw_surface_create sets the last surface's complex_array[0] to the root, closing the
    /// ring). Weak: the front buffer owns the chain.
    pub ring_root: Option<std::rc::Weak<RefCell<Surface>>>,
    /// A cube map's root (its positive X face): the other five faces, in Wine's
    /// complex_array order (negative Z first), each with its own mip chain in `attached`.
    pub faces: Vec<Rc<RefCell<Surface>>>,
    /// A flip chain built with AddAttachedSurface from IDirectDraw (version 1) surfaces: the
    /// next surface in the ring (Wine: complex_array[0] of a surface not implicit), the caps it
    /// had before (attach_saved_caps) and whether it began the chain (is_flip_chain_start).
    pub flip_next: Option<std::rc::Weak<RefCell<Surface>>>,
    pub saved_caps: DDSCAPS,
    pub flip_chain_start: bool,
    pub width: u32,
    pub height: u32,
    pub bytes_per_pixel: u32,
    pub target: Target,

    // How does surface attachment actually work?
    // Docs are unclear, and wine's comments are also full of speculation and frustration, ha.
    /// Present on surfaces attached to Target::Window
    pub primary: Option<Rc<RefCell<Surface>>>,
    /// Present on Target::Window, TODO should be vec
    pub attached: Option<Rc<RefCell<Surface>>>,

    /// Address of pixel data.
    pub pixels: Option<u32>,

    pub palette: Option<Rc<RefCell<Palette>>>,

    /// Pixel values that read as transparent when this surface is the source
    /// of a blit — how sprites get their transparent background.
    pub src_color_key: Option<ColorKey>,
    /// The last DESTBLT key set on this surface. Clearing the key (SetColorKey NULL) only
    /// drops DDSD_CKDESTBLT from `desc` and keeps this value: a DDBLT_KEYDEST blit takes its
    /// key from the *source* surface, still using it after it was cleared (Wine:
    /// dlls/wined3d/cs.c wined3d_cs_exec_set_color_key keeps async.dst_blt_color_key;
    /// ddraw/tests/ddraw1.c test_ck_operation "It uses the old key from the src surface").
    pub dst_color_key: Option<ColorKey>,

    /// The host texture a primary surface's own pixels are shown through (see `present`).
    pub screen: Option<host::Surface>,
    /// The palettized pixels and palette last shown through `screen`, kept under
    /// THESEUS_PACE_2D to skip showing the same frame again (pace::unchanged).
    pub shown: Option<Vec<u8>>,
    /// A write to this primary not yet sent to the host (see `present`).
    pub held: bool,
}

impl Surface {
    /// The description GetSurfaceDesc hands out: `desc`, with the display format a mode change
    /// gave a primary (see `mode_format`). Lock hands out `desc`, the format of its pixels.
    pub fn reported_desc(&self) -> DDSURFACEDESC2 {
        let mut d = self.desc.clone();
        if let Some(pf) = &self.mode_format {
            d.ddpfPixelFormat = pf.clone();
        }
        d
    }

    /// The bytes from one row to the next: the description's pitch (SetSurfaceDesc may give one
    /// wider than the row, kept as Wine keeps it: dlls/wined3d/texture.c
    /// wined3d_texture_update_desc), else the row's bytes.
    /// A DXTn surface's description holds its linear size there, not a pitch: its rows are
    /// rows of 4x4 blocks (dxt_pitch; see `rows`).
    pub fn stride(&self) -> u32 {
        if let Some(block) = self.dxt_block() {
            return dxt_pitch(self.width, block);
        }
        match self.desc.lPitch_dwLinearSize {
            0 => self.width.saturating_mul(self.bytes_per_pixel),
            p => p,
        }
    }

    /// A DXTn surface's 4x4 block bytes (DXT1 8, DXT2-5 16), else None.
    pub fn dxt_block(&self) -> Option<u32> {
        dxt_block_bytes(&self.desc.ddpfPixelFormat)
    }

    /// The rows of `stride()` bytes the pixels take: the height, for a DXTn surface its 4x4
    /// block rows (Wine: slice_pitch = row_pitch x blocks down).
    pub fn rows(&self) -> u32 {
        match self.dxt_block() {
            Some(_) => self.height.div_ceil(4),
            None => self.height,
        }
    }

    pub fn lock(&mut self, mem: &mut Memory) -> u32 {
        match self.pixels {
            Some(addr) => addr,
            None => {
                // Rows a pitch apart (surface_pitch), a DXTn surface's block rows.
                let size = self.stride().saturating_mul(self.rows());
                let addr = kernel32::lock().process_heap.alloc(mem, size);
                // A new surface reads as zeros, as on Windows and Wine (ddraw1.c
                // test_cross_device_blt 11465-11480: an untouched surface's pixel is 0; Wine's
                // wined3d allocates its system memory zeroed). It used to be scribbled with 0x8f
                // (issue 1582).
                if let Some(px) = crate::guest::bytes_mut(mem, addr, size as usize) {
                    px.fill(0);
                }
                self.pixels = Some(addr);
                addr
            }
        }
    }

    pub fn unlock(&mut self, mem: &mut Memory) {
        match self.target {
            // Writes to the primary surface go straight to the screen.
            Target::Window(_) => self.present(mem),
            // An offscreen surface's host texture is shown by nothing: a Flip rotates the guest
            // pixels and the primary presents its own (Surface::present reads them), so
            // converting and uploading it on every Unlock only cost time (issue 0926).
            Target::Texture(_) => {}
            Target::None => {}
        }
    }

    /// Convert this surface's pixels to the RGBA the host wants, using
    /// `palette` for palettized formats. Returns None when there is nothing to show, e.g. an
    /// 8-bit surface with no palette attached yet.
    pub(super) fn to_rgba<'a>(
        &self,
        mem: &'a Memory,
        palette: &Option<Rc<RefCell<Palette>>>,
    ) -> Option<std::borrow::Cow<'a, [u8]>> {
        if self.bytes_per_pixel != 1 {
            let mut buf = Vec::new();
            return self.rgba_into(mem, &mut buf).then(|| buf.into());
        }
        let pixels = self.packed_pixels(mem)?;
        let palette = palette.as_ref()?;
        let palette = palette.borrow();
        let mut buf = Vec::with_capacity(pixels.len().saturating_mul(4));
        for &p in pixels.iter() {
            // A palette of fewer than 256 entries (DDPCAPS_1BIT..4BIT on an 8-bit
            // surface, which SetPalette takes as Wine's does): wined3d's table past its
            // end (Palette::color).
            let (r, g, b) = palette.color(p as usize);
            // ABGR8888 layout: R,G,B,A in byte order, opaque (a web page's canvas
            // honors alpha).
            buf.push(r);
            buf.push(g);
            buf.push(b);
            buf.push(0xff);
        }
        Some(buf.into())
    }

    /// A 16, 24 or 32-bit surface's pixels as RGBA into `out` (resized; a buffer reused from
    /// frame to frame costs no allocation), by the surface's channel masks (RGB565 and X1R5G5B5
    /// at 16 bits, R8G8B8 and X8R8G8B8 at 24 and 32), each channel scaled to 8 bits (rgba.rs).
    /// Rows are read at the surface's pitch straight from guest memory. False when there is
    /// nothing to show: no pixels, a row out of guest memory, or another pixel size.
    fn rgba_into(&self, mem: &Memory, out: &mut Vec<u8>) -> bool {
        let Some(addr) = self.pixels else {
            return false;
        };
        let pf = &self.desc.ddpfPixelFormat;
        let bpp = self.bytes_per_pixel;
        let Some(format) =
            super::rgba::Format::new(bpp as usize, pf.dwRBitMask, pf.dwGBitMask, pf.dwBBitMask)
        else {
            log::warn!("unsupported surface format: {bpp} bytes per pixel");
            return false;
        };
        let row = self.width.saturating_mul(bpp) as usize;
        let stride = self.stride() as usize;
        let height = self.rows() as usize;
        if stride == row {
            let all = crate::guest::bytes(mem, addr, row.saturating_mul(height));
            return super::rgba::convert_rows(&format, std::iter::once(all), out);
        }
        // An aligned video-memory pitch, or a program's own SetSurfaceDesc pitch (as
        // packed_pixels steps it).
        let rows = (0..height).map(|y| {
            let at = (addr as usize).wrapping_add(y.wrapping_mul(stride));
            crate::guest::bytes(mem, at as u32, row)
        });
        super::rgba::convert_rows(&format, rows, out)
    }

    /// This surface's pixels as the host takes them: 8-bit ones as palette indices plus the
    /// palette's colors (the host looks them up as it draws, so a frame crosses as a quarter of
    /// the bytes), others as RGBA. None when there is nothing to show (see to_rgba).
    pub(super) fn frame<'a>(
        &self,
        mem: &'a Memory,
        palette: &Option<Rc<RefCell<Palette>>>,
    ) -> Option<Frame<'a>> {
        if self.bytes_per_pixel != 1 {
            // Converted into the buffer the last frame handed back (Frame::recycle).
            let mut buf = super::rgba::take_scratch();
            if !self.rgba_into(mem, &mut buf) {
                super::rgba::give_scratch(buf);
                return None;
            }
            return Some(Frame::Rgba(buf.into()));
        }
        let mut colors = [0u8; 1024];
        let palette = palette.as_ref()?.borrow();
        for (i, c) in colors.chunks_exact_mut(4).enumerate() {
            let (r, g, b) = palette.color(i);
            for (d, v) in c.iter_mut().zip([r, g, b, 0xff]) {
                *d = v;
            }
        }
        drop(palette);
        let pixels = self.packed_pixels(mem)?;
        Some(Frame::Indexed(pixels, colors))
    }

    /// The pixels with rows that touch (width * bytes per pixel each): borrowed when the pitch
    /// is the row's bytes, else copied row by row (an aligned video-memory pitch, or a program's
    /// own SetSurfaceDesc pitch).
    fn packed_pixels<'a>(&self, mem: &'a Memory) -> Option<std::borrow::Cow<'a, [u8]>> {
        let addr = self.pixels?;
        let row = self.width.saturating_mul(self.bytes_per_pixel) as usize;
        let stride = self.stride() as usize;
        let height = self.rows() as usize;
        if stride == row {
            return crate::guest::bytes(mem, addr, row.saturating_mul(height)).map(Into::into);
        }
        let mut packed = Vec::with_capacity(row.saturating_mul(height));
        for y in 0..height {
            let at = (addr as usize).wrapping_add(y.wrapping_mul(stride));
            packed.extend_from_slice(crate::guest::bytes(mem, at as u32, row)?);
        }
        Some(packed.into())
    }

    // App can write pixels to back buffer but attach palette to front buffer,
    // so take palette as an argument.
    fn update_texture(&mut self, mem: &mut Memory, palette: &Option<Rc<RefCell<Palette>>>) {
        #[cfg(test)]
        TEXTURE_UPLOADS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Some(frame) = self.frame(mem, palette) else {
            return;
        };
        let width = self.width;
        // (Only offscreen surfaces have a texture: a primary presents itself.)
        if let Target::Texture(texture) = &mut self.target {
            frame.send(texture, width);
        }
        frame.recycle();
    }

    /// Present this surface's own pixel buffer to the window it targets, used
    /// when an app draws directly to the primary surface (via Lock or Blt)
    /// instead of flipping, or changes its palette. No-op for non-primary surfaces.
    ///
    /// Windows has no present for such a primary: the display scans the surface out at its
    /// refresh, so every write between two refreshes shows at once, and a write costs the
    /// program no more than the write itself. Here the host is sent the frame at most once
    /// per PRIMARY_PRESENT_MS; a write sooner than that is held (`held`) and sent at the
    /// program's next look for messages or wait, at a clock read once the interval has passed
    /// (flush_held_presents), or by its next write after the interval. Abe's Oddysee doubles
    /// its movie's lines with 240 BltFasts on the primary per frame (issue 1607): sent one by
    /// one they showed half-doubled frames and slowed the movie below its sound. The frame
    /// count (scripts, THESEUS_EXIT_AFTER_FRAMES, shots) still counts every write.
    pub fn present(&mut self, mem: &mut Memory) {
        let Target::Window(_) = &self.target else {
            return;
        };
        #[cfg(test)]
        PRESENTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // THESEUS_PACE_2D: the palettized frame shown last again is no frame (pace::unchanged).
        if self.bytes_per_pixel == 1 && crate::pace::on() {
            if let Some(Frame::Indexed(pixels, colors)) = self.frame(mem, &self.palette) {
                if crate::pace::unchanged(&mut self.shown, &pixels, &colors) {
                    host::heartbeat();
                    crate::idle::progress(crate::idle::Progress::Frame);
                    crate::pace::presented();
                    return;
                }
            }
        }
        if present_due() {
            self.show(mem);
        } else {
            self.held = true;
            HELD.store(true, Relaxed);
        }
        crate::idle::progress(crate::idle::Progress::Frame);
        crate::pace::presented();
        let (width, height) = (self.width, self.height);
        user32::dump_frame(width, height, || self.to_rgba(mem, &self.palette));
    }

    /// Send this primary's pixels to the host now (see `present`).
    fn show(&mut self, mem: &mut Memory) {
        self.held = false;
        let Target::Window(window) = &self.target else {
            return;
        };
        LAST_PRESENT.store(present_clock() as u64, Relaxed);
        #[cfg(test)]
        HOST_PRESENTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Some(frame) = self.frame(mem, &self.palette) else {
            return;
        };
        let (width, height) = (self.width, self.height);
        // A windowed (DDSCL_NORMAL) primary: the canvas shows the host client area's part of
        // the screen, from its screen origin (user32 canvas_origin).
        let origin = {
            let w = window.borrow();
            crate::user32::canvas_origin_of(w.hwnd.to_raw(), w.mode_canvas)
        };
        let frame = match super::present_origin::shift(origin) {
            Some((ox, oy)) => {
                let (w, h) = (width as usize, height as usize);
                match frame {
                    Frame::Indexed(p, c) => Frame::Indexed(
                        super::present_origin::from_origin(&p, w, h, 1, ox, oy).into(),
                        c,
                    ),
                    // The converted frame shifted in its own buffer, which Frame::recycle
                    // then hands back for the next frame (a copy would cost a frame's
                    // allocation and drop the recycled buffer).
                    Frame::Rgba(std::borrow::Cow::Owned(mut buf)) => {
                        let row = w.saturating_mul(4);
                        super::present_origin::shift_in_place(&mut buf, row, h, 4, ox, oy);
                        Frame::Rgba(buf.into())
                    }
                    Frame::Rgba(p) => Frame::Rgba(
                        super::present_origin::from_origin(&p, w.saturating_mul(4), h, 4, ox, oy)
                            .into(),
                    ),
                }
            }
            None => frame,
        };
        let mut window = window.borrow_mut();
        let screen = self
            .screen
            .get_or_insert_with(|| window.host.create_surface(width, height));
        frame.send(screen, width);
        window.host.render(screen);
        drop(window);
        frame.recycle();
    }

    /// Show the back buffer (Flip). Only a primary flip chain's root shows anything: another
    /// surface, or one without a back buffer, has nothing to show (the caller checked those).
    pub fn flip(&mut self, mem: &mut Memory) {
        let Target::Window(window) = &self.target else {
            return;
        };
        let Some(back) = self.attached.as_ref() else {
            return;
        };
        self.held = false; // the flip shows the back buffer instead
        let mut back = back.borrow_mut();
        if self.palette.is_some() {
            back.update_texture(mem, &self.palette);
        }
        let Target::Texture(texture) = &mut back.target else {
            return;
        };

        let mut window = window.borrow_mut();
        window.host.render(texture);
        crate::idle::progress(crate::idle::Progress::Frame);
        crate::pace::presented();
    }
}

use std::sync::atomic::{AtomicBool, AtomicU64};

/// The least time (ms) between two frames of a primary sent to the host: half a 60 Hz
/// display's refresh, so a program showing one frame per refresh sends every one.
pub(crate) const PRIMARY_PRESENT_MS: u32 = 8;

// (Process-wide, as the surfaces are (state()): a thread other than the one that draws may be
// the one that looks for messages.)
/// When (host::time, ms) a primary's pixels were last sent to the host; NEVER before the first.
static LAST_PRESENT: AtomicU64 = AtomicU64::new(NEVER);
const NEVER: u64 = u64::MAX;
/// Some primary holds a write not yet sent (Surface::held).
static HELD: AtomicBool = AtomicBool::new(false);

/// Whether PRIMARY_PRESENT_MS have passed since a primary was last sent to the host.
fn present_due() -> bool {
    match LAST_PRESENT.load(Relaxed) {
        NEVER => true,
        t => present_clock().wrapping_sub(t as u32) >= PRIMARY_PRESENT_MS,
    }
}

/// The clock (ms) primary presents are timed by: host().time(), or in tests a process-wide
/// present_test_clock the in-own-process tests hold at a fixed time and step. Against the host's
/// clock a loaded machine (several gate jobs) could take PRIMARY_PRESENT_MS between two writes
/// a test meant to be "at once" and see the second one sent, not held.
fn present_clock() -> u32 {
    #[cfg(test)]
    if let Some(ms) = present_test_clock::get() {
        return ms;
    }
    host::host().time()
}

/// A process-wide stand-in for `present_clock`, for tests run in their own process
/// (test_util::in_own_process): unset, it reads the host's clock.
#[cfg(test)]
pub(crate) mod present_test_clock {
    use std::sync::atomic::{AtomicU64, Ordering};

    const UNSET: u64 = u64::MAX;
    static NOW: AtomicU64 = AtomicU64::new(UNSET);

    pub fn get() -> Option<u32> {
        let now = NOW.load(Ordering::Relaxed);
        (now != UNSET).then_some(now as u32)
    }

    /// Hold the clock at `ms` until set again.
    pub fn set(ms: u32) {
        NOW.store(u64::from(ms), Ordering::Relaxed);
    }
}

/// Send the primaries' held writes (Surface::present) to the host: always when the program
/// looks for messages or waits (`due_only` false: its frame is done), and at a clock read only
/// once PRIMARY_PRESENT_MS have passed (a program spinning on the clock between frames).
pub fn flush_held_presents(mem: &mut Memory, due_only: bool) {
    if !HELD.load(Relaxed) || (due_only && !present_due()) {
        return;
    }
    // `GetTickCount` / `QueryPerformanceCounter` are `dllexport(nolock)`: acquire `WINAPI_GIL`
    // before touching `ddraw::state()` on the rare slow path, and re-check under the lock.
    // Callers hold at most `WINAPI_GIL` (rank 20), never a rank >= 30 subsystem lock.
    let _lock = crate::gil::enter("ddraw flush");
    if !HELD.load(Relaxed) || (due_only && !present_due()) {
        return;
    }
    HELD.store(false, Relaxed);
    let held: Vec<_> = state()
        .surf
        .borrow()
        .values()
        // A surface in use can't be checked: kept, and HELD again below unless it's sent.
        .filter(|s| s.try_borrow().map_or(true, |s| s.held))
        .cloned()
        .collect();
    for s in held {
        match s.try_borrow_mut() {
            Ok(mut s) if s.held => s.show(mem),
            Ok(_) => {}
            // In use (a Lock or Blt on the stack): still held, sent at the next flush.
            Err(_) => HELD.store(true, Relaxed),
        }
    }
}

/// Tests: mark a primary present as held and immediately due so a `nolock` clock builtin takes
/// `flush_held_presents`'s slow path.
#[cfg(test)]
pub(crate) fn set_held_for_test() {
    LAST_PRESENT.store(NEVER, Relaxed);
    HELD.store(true, Relaxed);
}

#[cfg(test)]
pub(crate) fn is_held_for_test() -> bool {
    HELD.load(Relaxed)
}

/// Primary surface presents (Surface::present), for the tests.
#[cfg(test)]
pub(crate) static PRESENTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Primary frames sent to the host (Surface::show), for the tests.
#[cfg(test)]
pub(crate) static HOST_PRESENTS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// Offscreen surfaces' host texture uploads (Surface::update_texture), for the tests.
#[cfg(test)]
pub(crate) static TEXTURE_UPLOADS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// A surface's pixels for the host (Surface::frame).
pub(super) enum Frame<'a> {
    /// Palette indices, and the palette as R, G, B, 0xff.
    Indexed(std::borrow::Cow<'a, [u8]>, [u8; 1024]),
    Rgba(std::borrow::Cow<'a, [u8]>),
}

impl Frame<'_> {
    fn send(&self, texture: &mut host::Surface, width: u32) {
        match self {
            Frame::Indexed(pixels, palette) => texture.set_indexed(pixels, width, palette),
            Frame::Rgba(pixels) => texture.set_pixels(pixels, width * 4),
        }
    }

    /// Hand an RGBA frame's converted buffer back for the next frame (Surface::frame).
    pub(super) fn recycle(self) {
        if let Frame::Rgba(std::borrow::Cow::Owned(buf)) = self {
            super::rgba::give_scratch(buf);
        }
    }
}

/// The surfaces that have a DC out (GetDC until ReleaseDC), by the surface's creation
/// interface (any of its interfaces' ReleaseDC releases it, as Wine's one surface->dc), and the DC.
static SURFACE_DCS: std::sync::Mutex<Vec<(u32, gdi32::HDC)>> = std::sync::Mutex::new(Vec::new());

/// Whether surface `addr` (the address it was created as) has its GetDC DC out.
pub fn dc_out(addr: u32) -> bool {
    SURFACE_DCS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .any(|&(s, _)| s == addr)
}

/// A surface's pixels as a GDI bitmap in its own format (wined3d texture_get_dc makes a DIB
/// section of the texture's format): 8-bit with its palette, 16-bit RGB565, else 32-bit RGBA.
fn surface_bitmap(
    surface: &Surface,
    pixels: u32,
    primary_palette: Option<Rc<RefCell<Palette>>>,
) -> gdi32::Bitmap {
    let mut bmp = gdi32::Bitmap::new_simple(surface.width, surface.height, pixels);
    // A DIB section, so GetDIBColorTable/SetDIBColorTable see an 8-bit surface's table (Wine's
    // test_palette_gdi). Its bits are the surface's: DeleteObject of it must leave them.
    bmp.dib = true;
    bmp.foreign_bits = true;
    // Its rows a pitch apart, a SetSurfaceDesc pitch wider than the row included (Wine:
    // dlls/wined3d/texture.c wined3d_texture_create_dc, desc.Pitch = row_pitch, which
    // dlls/win32u/dib.c NtGdiDdDDICreateDCFromMemory makes the DIB's bmWidthBytes; issue 1330).
    bmp.pitch = Some(surface.stride());
    match surface.bytes_per_pixel {
        1 => {
            bmp.bit_count = 8;
            // Wine: dlls/ddraw/surface.c ddraw_surface7_GetDC: the surface's palette, else the
            // primary's, applied to the DC.
            bmp.palette = match surface.palette.clone().or(primary_palette) {
                Some(p) => p
                    .borrow()
                    .entries
                    .iter()
                    .map(|e| gdi32::COLORREF::from_rgb(e.peRed, e.peGreen, e.peBlue))
                    .collect(),
                None => {
                    // Without either Windows leaves the table uninitialized.
                    crate::faked::faked!(
                        "ddraw",
                        "GetDC of an 8-bit surface without a palette (its own or the primary's): its color table is black"
                    );
                    vec![gdi32::COLORREF::from_rgb(0, 0, 0); 256].into()
                }
            };
        }
        2 => {
            bmp.bit_count = 16;
            let pf = &surface.desc.ddpfPixelFormat;
            bmp.masks = [pf.dwRBitMask, pf.dwGBitMask, pf.dwBBitMask];
        }
        // X8R8G8B8: blue first in memory, as a GDI 32-bit DIB.
        _ => bmp.bgrx = true,
    }
    bmp
}

/// IDirectDrawSurface*::GetDC: a DC over the surface's memory, until ReleaseDC. Wine:
/// dlls/ddraw/surface.c ddraw_surface7_GetDC (NULL: DDERR_INVALIDPARAMS; a second one:
/// DDERR_DCALREADYCREATED; the 8-bit palette applied to the DC: the surface's, else the
/// primary's).
pub fn get_dc(ctx: &mut Context, this: u32, lphdc: u32) -> DD {
    // GDI reads and writes the pixels: GL's copy first if it is newer (d3dim bridge).
    crate::d3dim::bridge::before_cpu_read(ctx, this);
    if lphdc == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let mut dcs = SURFACE_DCS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let surfaces = state().surf.borrow_mut();
    let Some(surface) = surfaces.get(&this) else {
        return DD::ERR_INVALIDPARAMS;
    };
    // The primary's palette (this DirectDraw object's primary: Wine's ddraw->primary), read
    // before this surface is borrowed mutably (it may be the primary).
    let generation = surface.borrow().ddraw_generation;
    let primary_palette = surfaces
        .values()
        .filter_map(|s| s.try_borrow().ok())
        .find(|s| {
            s.ddraw_generation == generation
                && s.desc.ddsCaps.dwCaps.bits() & DDSCAPS::PRIMARYSURFACE.bits() != 0
        })
        .and_then(|s| s.palette.clone());
    let mut surface = surface.borrow_mut();
    if dcs.iter().any(|&(s, _)| s == surface.addr) {
        return DD::ERR_DCALREADYCREATED;
    }
    // A DXTn format has no GDI view (Wine: DXTn has no DDI format, so wined3d_texture_create_dc
    // makes no DC ("Cannot create a DC for format"), wined3d_texture_get_dc fails with
    // WINED3DERR_INVALIDCALL, which ddraw_surface7_GetDC answers DDERR_CANTCREATEDC).
    if surface.dxt_block().is_some() {
        return DD::ERR_CANTCREATEDC;
    }
    let pixels = surface.lock(&mut ctx.memory);
    let bmp = surface_bitmap(&surface, pixels, primary_palette);
    let hdc = gdi32::lock().new_memory_dc(bmp);
    ctx.memory.write(lphdc, hdc.to_raw());
    dcs.push((surface.addr, hdc));
    DD::OK
}

/// IDirectDrawSurface*::ReleaseDC: what was drawn goes to the surface (and the screen for the
/// primary, as Unlock). Wine: dlls/ddraw/surface.c ddraw_surface7_ReleaseDC (no DC out:
/// DDERR_NODC; a DC other than the surface's: wined3d_texture_release_dc's
/// WINED3DERR_INVALIDCALL, passed on, and nothing released).
pub fn release_dc(ctx: &mut Context, this: u32, hdc: gdi32::HDC) -> DD {
    let Some((surface, _)) = surface_of(this) else {
        return DD::ERR_INVALIDPARAMS;
    };
    let key = surface.borrow().addr;
    let mut dcs = SURFACE_DCS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(at) = dcs.iter().position(|&(s, _)| s == key) else {
        return DD::ERR_NODC;
    };
    if dcs.get(at).is_some_and(|&(_, d)| d != hdc) {
        return DD::D3DERR_INVALIDCALL;
    }
    dcs.remove(at);
    drop(dcs);
    gdi32::lock().release_dc(hdc);
    // GDI wrote the pixels: GL's copy is stale (d3dim bridge).
    crate::d3dim::bridge::after_cpu_write(this);
    let surfaces = state().surf.borrow_mut();
    if let Some(surface) = surfaces.get(&this) {
        surface.borrow_mut().unlock(&mut ctx.memory);
    }
    DD::OK
}

/// The pixel format of a surface or display mode with this many bits per pixel: 8 is
/// palettized, 16 is RGB565 (what Surface::to_rgba converts 2-byte pixels from), anything else
/// the 32-bit format.
pub fn pixel_format(bpp: u32) -> DDPIXELFORMAT {
    if bpp == 16 {
        return DDPIXELFORMAT {
            dwSize: std::mem::size_of::<DDPIXELFORMAT>() as u32,
            dwFlags: 0x40, // DDPF_RGB
            dwFourCC: 0,
            dwRGBBitCount: 16,
            dwRBitMask: 0xf800,
            dwGBitMask: 0x07e0,
            dwBBitMask: 0x001f,
            dwRGBAlphaBitMask: 0,
        };
    }
    if bpp != 8 {
        return get_pixel_format();
    }
    DDPIXELFORMAT {
        dwSize: std::mem::size_of::<DDPIXELFORMAT>() as u32,
        dwFlags: 0x40 | 0x20, // DDPF_RGB | DDPF_PALETTEINDEXED8
        dwFourCC: 0,
        dwRGBBitCount: 8,
        dwRBitMask: 0,
        dwGBitMask: 0,
        dwBBitMask: 0,
        dwRGBAlphaBitMask: 0,
    }
}

/// The 32-bit format: X8R8G8B8 (Wine: dlls/ddraw/utils.c ddrawformat_from_wined3dformat for
/// WINED3DFMT_B8G8R8X8_UNORM, the 32-bit display mode's).
pub fn get_pixel_format() -> DDPIXELFORMAT {
    DDPIXELFORMAT {
        dwSize: std::mem::size_of::<DDPIXELFORMAT>() as u32,
        dwFlags: 0x00000040, // DDPF_RGB
        dwFourCC: 0,
        dwRGBBitCount: 32,
        dwRBitMask: 0x00FF_0000,
        dwGBitMask: 0x0000_FF00,
        dwBBitMask: 0x0000_00FF,
        dwRGBAlphaBitMask: 0,
    }
}

/// DirectDrawEnumerateExA: one device, the primary display driver (a NULL GUID, which
/// DirectDrawCreate(Ex) takes). Halo enumerates before creating DirectDraw to read the video
/// memory. The callback is LPDDENUMCALLBACKEXA (GUID*, description, driver name, context,
/// HMONITOR); its strings live in guest memory allocated once.
#[win32_derive::dllexport]
pub fn DirectDrawEnumerateExA(
    ctx: &mut Context,
    lpCallback: u32,
    lpContext: u32,
    dwFlags: u32,
) -> DD {
    // Wine: dlls/ddraw/main.c DirectDrawEnumerateExA: flags other than DDENUM_ATTACHED-
    // SECONDARYDEVICES, DETACHEDSECONDARYDEVICES and NONDISPLAYDEVICES are invalid. (Secondary
    // devices: there are none.)
    if dwFlags & !0x7 != 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    // A NULL callback faults inside Wine's __TRY, which answers DDERR_INVALIDPARAMS.
    if lpCallback == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let (desc, name) = enum_strings(ctx);
    ctx.call_guest(
        Cont(Context::enter_func, lpCallback),
        &[0, desc, name, lpContext, 0],
    );
    DD::OK
}

/// The enumerated device's description and driver name, in guest memory allocated once.
fn enum_strings(ctx: &mut Context) -> (u32, u32) {
    static STRINGS: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();
    *STRINGS.get_or_init(|| {
        // (Short constant strings: their lengths can't overflow.)
        let mut put = |s: &[u8]| {
            let len = (s.len() as u32).saturating_add(1);
            let a = crate::kernel32::lock()
                .process_heap
                .alloc(&mut ctx.memory, len);
            crate::guest::write_bytes(&mut ctx.memory, a, s);
            crate::guest::write_bytes(&mut ctx.memory, a.wrapping_add(s.len() as u32), &[0]);
            a
        };
        (put(b"Primary Display Driver"), put(b"display"))
    })
}

// Wine: dlls/ddraw/main.c DirectDrawEnumerateA
#[win32_derive::dllexport]
pub fn DirectDrawEnumerateA(ctx: &mut Context, lpCallback: u32, lpContext: u32) -> DD {
    // Wine calls the callback inside a __TRY (through DirectDrawEnumerateExA): a NULL one
    // faults there and the answer is DDERR_INVALIDPARAMS (issue 393: it jumped to 0 here).
    if lpCallback == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let (desc, name) = enum_strings(ctx);
    ctx.call_guest(
        Cont(Context::enter_func, lpCallback),
        &[0, desc, name, lpContext],
    );
    DD::OK
}

/// Not implemented on Windows. Wine: dlls/ddraw/main.c DirectDrawEnumerateW.
#[win32_derive::dllexport]
pub fn DirectDrawEnumerateW(_ctx: &mut Context, lpCallback: u32, _lpContext: u32) -> DD {
    if lpCallback == 0 {
        DD::ERR_INVALIDPARAMS
    } else {
        DD::ERR_UNSUPPORTED
    }
}

/// Not implemented on Windows. Wine: dlls/ddraw/main.c DirectDrawEnumerateExW.
#[win32_derive::dllexport]
pub fn DirectDrawEnumerateExW(
    _ctx: &mut Context,
    _lpCallback: u32,
    _lpContext: u32,
    _dwFlags: u32,
) -> DD {
    DD::ERR_UNSUPPORTED
}

// Wine: dlls/ddraw/main.c DirectDrawCreate (DDRAW_Create for IDirectDraw).
#[win32_derive::dllexport]
pub fn DirectDrawCreate(ctx: &mut Context, lpGUID: u32, lplpDD: u32, pUnkOuter: u32) -> DD {
    create(ctx, lpGUID, lplpDD, None, pUnkOuter)
}

#[win32_derive::dllexport]
pub fn DirectDrawCreateEx(
    ctx: &mut Context,
    lpGuid: u32,
    lplpDD: u32,
    iid: u32,
    pUnkOuter: u32,
) -> DD {
    // Wine: dlls/ddraw/main.c DirectDrawCreateEx: only IDirectDraw7, else DDERR_INVALIDPARAMS.
    let iid = crate::Ptr::<GUID>::new(iid).read(&ctx.memory);
    if iid != Some(IID_IDIRECTDRAW7) {
        return DD::ERR_INVALIDPARAMS;
    }
    create(ctx, lpGuid, lplpDD, iid, pUnkOuter)
}

/// IID_IDirectDraw7 (Wine include/ddraw.h).
pub const IID_IDIRECTDRAW7: GUID = GUID((
    0x15e65ec0,
    0x3b9c,
    0x11d2,
    [0xb9, 0x2f, 0x00, 0x60, 0x97, 0x97, 0xea, 0x5b],
));

/// Wine: dlls/ddraw/main.c DDRAW_Create: the driver GUID picks a device type (any other value
/// is the default HAL), *out is cleared first, and aggregation is refused. The object is
/// handed out as IDirectDraw (DirectDrawCreate) or IDirectDraw7 (DirectDrawCreateEx) with a
/// reference of 1 on that interface.
fn create(ctx: &mut Context, guid: u32, lplpDD: u32, iid: Option<GUID>, outer: u32) -> DD {
    // Wine: dlls/ddraw/main.c DDRAW_Create writes *out = NULL first, so a NULL out pointer
    // faults there; here it is logged and refused (DDERR_INVALIDPARAMS) instead of writing the
    // new interface to address 0 (issue 0928).
    if lplpDD == 0 {
        crate::guest::bad_pointer("DirectDrawCreate", lplpDD);
        return DD::ERR_INVALIDPARAMS;
    }
    ctx.memory.write(lplpDD, 0u32);
    if outer != 0 {
        return DD::CLASS_E_NOAGGREGATION;
    }
    let iface = match iid {
        None => DdIface::V1,
        Some(_) => DdIface::V7,
    };
    let Some(addr) = new_ddraw_iface(ctx, iface) else {
        return DD::ERR_GENERIC;
    };
    clear_pending_display_change();

    let mut ddraw = state().ddraw.borrow_mut();
    if let Some(old) = ddraw.take() {
        // One current DirectDraw object: a program that makes another while one is alive gets
        // the new one as the current object, and the old one's interfaces keep working for
        // their own calls (Wine's ddraw2 test_multiple_devices creates surfaces on the first
        // object after making a second). What goes through `ddraw_iface` (d3dim's IDirect3D*,
        // GetDDInterface, GetSurfaceFromDC) is the current object's. Wine keeps each object
        // whole.
        crate::faked::faked!(
            "ddraw",
            "a second live DirectDraw object becomes current: the first keeps its own interfaces, reference counts and settings, but Direct3D (IDirect3D*, its references and QueryInterface), surfaces' GetDDInterface and GetSurfaceFromDC answer for the current object"
        );
        if old.refs.iter().any(|&r| r != 0) {
            state().replaced.borrow_mut().push(old);
        }
    }
    static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let mut dd = DirectDraw {
        bytes_per_pixel: 4,
        initialized: true,
        generation: GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        create_mode: match guid {
            1 => CreateMode::HardwareOnly,
            2 => CreateMode::EmulationOnly,
            _ => CreateMode::Default,
        },
        created_as_v7: iface == DdIface::V7,
        ..Default::default()
    };
    dd.ifaces.set(iface, addr);
    dd.refs.set(iface, 1);
    *ddraw = Some(dd);

    ctx.memory.write(lplpDD, addr);
    DD::OK
}

/// Whether the current DirectDraw object was made as IDirectDraw7 (DirectDrawCreateEx).
pub fn current_created_as_v7() -> bool {
    state()
        .ddraw
        .borrow()
        .as_ref()
        .is_some_and(|d| d.created_as_v7)
}

/// A new COM object for one interface of the DirectDraw object, or None (logged as faked)
/// when this program's layout gives that interface's methods no addresses.
fn new_ddraw_iface(ctx: &mut Context, iface: DdIface) -> Option<u32> {
    use crate::ddraw::{ddraw1::IDirectDraw, ddraw2::IDirectDraw2, ddraw2::IDirectDraw4};
    let (vtable, methods) = unsafe {
        match iface {
            DdIface::V1 => (
                &mut *std::ptr::addr_of_mut!(IDirectDraw::VTABLE),
                IDirectDraw::EXPORTS,
            ),
            DdIface::V2 => (
                &mut *std::ptr::addr_of_mut!(IDirectDraw2::VTABLE),
                IDirectDraw2::EXPORTS,
            ),
            DdIface::V4 => (
                &mut *std::ptr::addr_of_mut!(IDirectDraw4::VTABLE),
                IDirectDraw4::EXPORTS,
            ),
            DdIface::V7 => (
                &mut *std::ptr::addr_of_mut!(ddraw7::IDirectDraw7::VTABLE),
                ddraw7::IDirectDraw7::EXPORTS,
            ),
        }
    };
    crate::com::try_new_object(ctx, "ddraw", vtable, methods).ok()
}

/// The live DirectDraw object's interface `iface`, made on first use.
pub fn ddraw_iface(ctx: &mut Context, iface: DdIface) -> Option<u32> {
    let have = state().ddraw.borrow().as_ref()?.ifaces.at(iface);
    if have != 0 {
        return Some(have);
    }
    let addr = new_ddraw_iface(ctx, iface)?;
    state().ddraw.borrow_mut().as_mut()?.ifaces.set(iface, addr);
    Some(addr)
}

/// Interface `iface` of the DirectDraw object `this` is an interface of (the live one or one a
/// newer DirectDraw replaced), made on first use. None: `this` is no DirectDraw object.
pub fn ddraw_iface_on(ctx: &mut Context, this: u32, iface: DdIface) -> Option<u32> {
    let have = state().get_ddraw(this)?.ifaces.at(iface);
    if have != 0 {
        return Some(have);
    }
    let addr = new_ddraw_iface(ctx, iface)?;
    state().get_ddraw(this)?.ifaces.set(iface, addr);
    Some(addr)
}

/// Which interface of the live DirectDraw object `this` is.
pub fn ddraw_iface_of(this: u32) -> Option<DdIface> {
    let dd = state().get_ddraw(this)?;
    let i = dd.ifaces.iter().position(|&a| a != 0 && a == this)?;
    [DdIface::V1, DdIface::V2, DdIface::V4, DdIface::V7]
        .get(i)
        .copied()
}

/// IDirectDraw*::AddRef. Wine: dlls/ddraw/ddraw.c ddraw1_AddRef .. ddraw7_AddRef: the
/// interface's own count, returned. (Not a live object: 0, as Windows would read freed memory.)
pub fn ddraw_addref(this: u32) -> u32 {
    let Some(iface) = ddraw_iface_of(this) else {
        log::warn!("IDirectDraw::AddRef({this:#x}): not a live DirectDraw object");
        return 0;
    };
    let Some(mut dd) = state().get_ddraw(this) else {
        return 0;
    };
    let r = dd.refs.at_mut(iface);
    *r = r.saturating_add(1);
    *r
}

/// The last DirectDraw release restored the display mode; its WM_DISPLAYCHANGE waits for the
/// export that destroyed the object (send_pending_display_change), since it runs window
/// procedures and a release through a surface or palette holder runs inside their bookkeeping.
/// No window is resized (Wine: ddraw_destroy's SetCooperativeLevel(NULL, DDSCL_NORMAL) leaves no
/// swapchain window, so device_parent_mode_changed has "Nothing to resize").
static DISPLAY_CHANGE_PENDING: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// IDirectDraw*::Release. Wine: dlls/ddraw/ddraw.c ddraw1_Release .. ddraw7_Release: the
/// interface's count drops; when every interface's count is 0 the object is destroyed
/// (ddraw_destroy: SetCooperativeLevel(NULL, DDSCL_NORMAL), which drops the exclusive window's
/// WS_EX_TOPMOST, then RestoreDisplayMode: the registry's mode is current again).
pub fn ddraw_release(this: u32) -> u32 {
    let Some(iface) = ddraw_iface_of(this) else {
        log::warn!("IDirectDraw::Release({this:#x}): not a live DirectDraw object");
        return 0;
    };
    let mut slot = state().ddraw.borrow_mut();
    if let Some(dd) = slot.as_mut().filter(|dd| dd.ifaces.contains(&this)) {
        let r = dd.refs.at_mut(iface);
        *r = r.saturating_sub(1);
        let left = *r;
        if dd.refs.iter().all(|&r| r == 0) {
            let exclusive = (dd.cooperative_level & 0x10 != 0).then_some(dd.dest_window); // DDSCL_EXCLUSIVE
            let restore = dd.restore_mode;
            drop_exclusive(dd.generation);
            *slot = None;
            drop(slot);
            destroy_teardown(exclusive, restore);
        }
        return left;
    }
    drop(slot);
    // A replaced object (see `create`).
    let mut replaced = state().replaced.borrow_mut();
    let Some(k) = replaced.iter().position(|dd| dd.ifaces.contains(&this)) else {
        return 0;
    };
    let Some(dd) = replaced.get_mut(k) else {
        return 0;
    };
    let r = dd.refs.at_mut(iface);
    *r = r.saturating_sub(1);
    let left = *r;
    let gone = dd.refs.iter().all(|&r| r == 0);
    let exclusive = (dd.cooperative_level & 0x10 != 0).then_some(dd.dest_window); // DDSCL_EXCLUSIVE
    let restore = dd.restore_mode;
    if gone {
        drop_exclusive(dd.generation);
    }
    replaced.retain(|dd| dd.refs.iter().any(|&r| r != 0));
    drop(replaced);
    if gone {
        // A replaced object is torn down like the current one (issue 1332): Wine's ddraw_destroy
        // runs for every object.
        destroy_teardown(exclusive, restore);
    }
    left
}

/// A destroyed DirectDraw object's teardown (Wine: dlls/ddraw/ddraw.c ddraw_destroy:
/// SetCooperativeLevel(NULL, DDSCL_NORMAL) drops the exclusive window's topmost and releases its
/// focus window, and RestoreDisplayMode puts the registry mode back when the object changed it).
fn destroy_teardown(exclusive: Option<u32>, restore: bool) {
    if let Some(window) = exclusive {
        user32::update_ex_style(window, 0, 0x8); // WS_EX_TOPMOST
        // Wine: ddraw_destroy -> SetCooperativeLevel(NULL, DDSCL_NORMAL) ->
        // wined3d_device_release_focus_window: the program's window procedure goes back.
        super::focus_window::release(window);
    }
    // Wine: ddraw_destroy's RestoreDisplayMode is DDERR_NOEXCLUSIVEMODE while another object is
    // exclusive (exclusive_ddraw): that object's mode stays (ddraw1.c
    // test_coop_level_mode_set_multi; issue 1567). This object is already out of the state.
    if restore && !another_exclusive(0) && user32::set_mode(None) {
        DISPLAY_CHANGE_PENDING.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// The `generation` of the DirectDraw object that holds exclusive mode, 0 for none (Wine:
/// dlls/ddraw/ddraw.c exclusive_ddraw: the last object to ask for DDSCL_EXCLUSIVE; an earlier
/// exclusive object keeps the flag in its cooperative level but is no longer the owner).
static EXCLUSIVE_DDRAW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Whether exclusive mode is held by an object other than the one `this` is an interface of
/// (`this` 0: by any object). Wine: `exclusive_ddraw && exclusive_ddraw != ddraw`.
pub fn another_exclusive(this: u32) -> bool {
    let owner = EXCLUSIVE_DDRAW.load(Relaxed);
    if owner == 0 {
        return false;
    }
    if this == 0 {
        return true;
    }
    state()
        .get_ddraw(this)
        .is_none_or(|dd| dd.generation != owner)
}

/// A destroyed object gives up exclusive mode (Wine: ddraw_destroy's
/// SetCooperativeLevel(NULL, DDSCL_NORMAL) clears exclusive_ddraw if it was this object).
fn drop_exclusive(generation: u64) {
    let _ = EXCLUSIVE_DDRAW.compare_exchange(generation, 0, Relaxed, Relaxed);
}

/// IDirectDraw*::Release's export: ddraw_release, then the WM_DISPLAYCHANGE of a display mode
/// the destroyed object restored (Wine: ddraw_destroy's RestoreDisplayMode).
pub fn release_notify(ctx: &mut Context, this: u32) -> u32 {
    let left = ddraw_release(this);
    send_pending_display_change(ctx);
    left
}

/// The WM_DISPLAYCHANGE of a display mode the last DirectDraw release restored, sent from the
/// Release export that destroyed the object (Wine: ddraw_destroy's RestoreDisplayMode, within the
/// Release), once that export's bookkeeping is done: IDirectDraw*::Release, and the surface and
/// palette Releases whose holder reference was the object's last.
pub fn send_pending_display_change(ctx: &mut Context) {
    if DISPLAY_CHANGE_PENDING.swap(false, std::sync::atomic::Ordering::Relaxed) {
        user32::broadcast_display_change(ctx);
    }
}

/// A new DirectDraw object: a display change a destroyed one left unsent (a release inside
/// another call's bookkeeping) is dropped, so it never fires on the new object's calls.
pub fn clear_pending_display_change() {
    DISPLAY_CHANGE_PENDING.store(false, std::sync::atomic::Ordering::Relaxed);
}

/// IDirectDrawSurface*::Release's and IDirectDrawGammaControl::Release's export: release_surface,
/// then the WM_DISPLAYCHANGE if the surface's holder reference destroyed the DirectDraw object.
pub fn release_surface_notify(ctx: &mut Context, this: u32) -> u32 {
    let left = release_surface(ctx, this);
    send_pending_display_change(ctx);
    left
}

/// Release a reference an object (a palette, a surface) holds on a DirectDraw interface.
pub fn release_by_holder(iface: u32) -> u32 {
    ddraw_release(iface)
}

/// CoCreateInstance(CLSID_DirectDraw or CLSID_DirectDraw7): a DirectDraw object not yet
/// initialized, handed out as `riid`. Wine: dlls/ddraw/main.c CF_CreateDirectDraw -> DDRAW_Create
/// (NULL driver GUID; the object is made, queried for `iid`, and its IDirectDraw7 reference
/// released); the flag DDRAW_INITIALIZED is set only by ddraw7_Initialize.
pub fn class_create_ddraw(ctx: &mut Context, outer: u32, riid: u32, ppv: u32) -> u32 {
    // A layout without "dynamic ddraw" can't make the object: REGDB_E_CLASSNOTREG, as for any
    // class the program's layout leaves out (com::try_new_object logs it as faked).
    let vtable = unsafe { *std::ptr::addr_of!(ddraw7::IDirectDraw7::VTABLE) };
    if !crate::com::can_make("ddraw", vtable, ddraw7::IDirectDraw7::EXPORTS) {
        let mut v = vtable;
        return crate::com::try_new_object(ctx, "ddraw", &mut v, ddraw7::IDirectDraw7::EXPORTS)
            .err()
            .unwrap_or(crate::com::REGDB_E_CLASSNOTREG);
    }
    let iid7 = IID_IDIRECTDRAW7;
    let hr = create(ctx, 0, ppv, Some(iid7), outer);
    if hr != DD::OK {
        return hr as u32;
    }
    let v7 = ctx.memory.read::<u32>(ppv);
    // Wine: dlls/ddraw/main.c CF_CreateDirectDraw passes riid to DDRAW_Create, so only an
    // IDirectDraw7 request makes an object without legacy lighting.
    let as_v7 = crate::Ptr::<GUID>::new(riid).read(&ctx.memory) == Some(IID_IDIRECTDRAW7);
    if let Some(dd) = state().ddraw.borrow_mut().as_mut() {
        dd.initialized = false;
        dd.created_as_v7 = as_v7;
    }
    let hr = ddraw_query_interface(ctx, v7, riid, ppv);
    ddraw_release(v7);
    hr as u32
}

/// CoCreateInstance(CLSID_DirectDrawClipper). Wine: dlls/ddraw/main.c CF_CreateDirectDrawClipper
/// (DirectDrawCreateClipper, then QueryInterface for `riid`).
pub fn class_create_clipper(ctx: &mut Context, outer: u32, riid: u32, ppv: u32) -> u32 {
    let vtable = unsafe { *std::ptr::addr_of!(crate::ddraw::IDirectDrawClipper::VTABLE) };
    let methods = crate::ddraw::IDirectDrawClipper::EXPORTS;
    if !crate::com::can_make("ddraw", vtable, methods) {
        let mut v = vtable;
        return crate::com::try_new_object(ctx, "ddraw", &mut v, methods)
            .err()
            .unwrap_or(crate::com::REGDB_E_CLASSNOTREG);
    }
    let hr = crate::ddraw::clipper::create_clipper(ctx, 0, ppv, outer);
    if hr != DD::OK {
        return hr as u32;
    }
    let c = ctx.memory.read::<u32>(ppv);
    let hr = crate::ddraw::IDirectDrawClipper::QueryInterface(ctx, c, riid, ppv);
    crate::ddraw::IDirectDrawClipper::Release(ctx, c);
    hr as u32
}

/// ddraw's exclusive-mode window procedure (focus_window.rs; Wine: dlls/wined3d/wined3d_main.c
/// wined3d_wndproc). Not a ddraw.dll export on Windows: the builtin gives the procedure an
/// address the program can see and call.
#[win32_derive::dllexport]
pub fn DDrawWindowProc(ctx: &mut Context, hwnd: u32, msg: u32, wparam: u32, lparam: u32) -> u32 {
    super::focus_window::window_proc(ctx, hwnd, msg, wparam, lparam)
}

/// ddraw.dll's GetSurfaceFromDC. Wine: dlls/ddraw/main.c GetSurfaceFromDC: a NULL `surface`
/// is E_INVALIDARG; a NULL `device_dc` clears *surface, E_INVALIDARG; else the DirectDraw
/// object's IDirectDraw4::GetSurfaceFromDC (the surface's IDirectDrawSurface interface) with
/// *device_dc NULL (Wine's FIXME), or *surface and *device_dc NULL and DDERR_NOTFOUND.
#[win32_derive::dllexport]
pub fn GetSurfaceFromDC(ctx: &mut Context, dc: u32, surface: u32, device_dc: u32) -> DD {
    if surface == 0 {
        return DD::ERR_INVALIDPARAMS; // E_INVALIDARG
    }
    let put = |ctx: &mut Context, at: u32, v: u32| {
        crate::guest::write_bytes(&mut ctx.memory, at, &v.to_le_bytes());
    };
    if device_dc == 0 {
        put(ctx, surface, 0);
        return DD::ERR_INVALIDPARAMS;
    }
    if let Some(dd4) = ddraw_iface(ctx, DdIface::V4) {
        let hr = crate::ddraw::methods::get_surface_from_dc(ctx, dd4, dc, surface);
        if hr == DD::OK {
            put(ctx, device_dc, 0);
            return DD::OK;
        }
    }
    put(ctx, surface, 0);
    put(ctx, device_dc, 0);
    DD::ERR_NOTFOUND
}

/// Wine: dlls/ddraw/main.c DirectDrawCreateClipper (clipper.rs create_clipper).
#[win32_derive::dllexport]
pub fn DirectDrawCreateClipper(
    ctx: &mut Context,
    flags: u32,
    lplpDDClipper: u32,
    pUnkOuter: u32,
) -> DD {
    crate::ddraw::clipper::create_clipper(ctx, flags, lplpDDClipper, pUnkOuter)
}

/// IDirectDraw*::QueryInterface. Wine: dlls/ddraw/ddraw.c ddraw7_QueryInterface (which the
/// older versions call): a NULL riid is DDERR_INVALIDPARAMS; IUnknown is IDirectDraw7; each
/// IDirectDraw version is handed out with a reference added on that interface; anything else
/// is E_NOINTERFACE with *out cleared. Wine also hands out IDirect3D..IDirect3D7 here; this
/// DirectDraw has no Direct3D (a layout that wants it maps ddraw to d3d6): refused, faked.
pub fn ddraw_query_interface(ctx: &mut Context, this: u32, riid: u32, out: u32) -> DD {
    let clear = |ctx: &mut Context| {
        if out != 0 {
            crate::guest::write_bytes(&mut ctx.memory, out, &0u32.to_le_bytes());
        }
    };
    let name = crate::guest::bytes(&ctx.memory, riid, 16)
        .filter(|_| riid != 0)
        .and_then(|b| <[u8; 16]>::try_from(b).ok())
        .and_then(|g| crate::faked::guid_name(&g));
    if riid == 0 {
        clear(ctx);
        return DD::ERR_INVALIDPARAMS;
    }
    let want = match name {
        Some("IID_IDirectDraw7" | "IID_IUnknown") => Some(DdIface::V7),
        Some("IID_IDirectDraw4") => Some(DdIface::V4),
        Some("IID_IDirectDraw2") => Some(DdIface::V2),
        Some("IID_IDirectDraw") => Some(DdIface::V1),
        _ => None,
    };
    let Some(want) = want else {
        // Direct3D 3/5 (IID_IDirect3D, IID_IDirect3D2): d3dim's, through the bridge.
        if let Some(hr) = crate::d3dim::bridge::ddraw_qi(ctx, this, riid, out) {
            return crate::d3dim::bridge::to_dd(hr);
        }
        crate::faked::qi_refused(&ctx.memory, "ddraw", "IDirectDraw", riid);
        clear(ctx);
        return DD::E_NOINTERFACE;
    };
    if ddraw_iface_of(this).is_none() {
        log::warn!("IDirectDraw::QueryInterface({this:#x}): not a live DirectDraw object");
        clear(ctx);
        return DD::ERR_INVALIDOBJECT;
    }
    // The interface of the object `this` belongs to (a replaced one's own, not the current
    // object's: see `create`).
    let have = state().get_ddraw(this).map_or(0, |dd| dd.ifaces.at(want));
    let addr = if have != 0 {
        have
    } else {
        let Some(addr) = new_ddraw_iface(ctx, want) else {
            clear(ctx);
            return DD::E_NOINTERFACE;
        };
        let Some(mut dd) = state().get_ddraw(this) else {
            clear(ctx);
            return DD::ERR_INVALIDOBJECT;
        };
        dd.ifaces.set(want, addr);
        addr
    };
    ddraw_addref(addr);
    if out == 0 || !crate::guest::write_bytes(&mut ctx.memory, out, &addr.to_le_bytes()) {
        crate::guest::bad_pointer("IDirectDraw::QueryInterface", out);
    }
    DD::OK
}

pub fn read_rect(ctx: &Context, addr: u32) -> Option<RECT> {
    if addr == 0 {
        None
    } else {
        crate::Ptr::<RECT>::new(addr).read(&ctx.memory)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Releasing the primary surface lets the window's GDI frames show again: its
    /// ddraw_primary flag (which keeps GDI pixels off a DirectDraw screen) was never cleared,
    /// so a program going back to GDI after DirectDraw showed nothing new.
    #[test]
    fn primary_release_clears_ddraw_primary() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::primary_release_clears_ddraw_primary"),
            || {
                let mut ctx = crate::test_util::context();
                crate::user32::create_host_window("t", 640, 480);
                let window = crate::user32::state().window.borrow().clone().unwrap();
                let mut dd = DirectDraw {
                    bytes_per_pixel: 4,
                    window: Some(window.clone()),
                    ..Default::default()
                };
                let params = SurfaceParams {
                    iface: SurfIface::V1,
                    is_primary: true,
                    width: 640,
                    height: 480,
                    bytes_per_pixel: 4,
                };
                dd.create_one_surface(0x3100, &params, Some(window.clone()));
                assert!(window.borrow().ddraw_primary);
                assert_eq!(release_surface(&mut ctx, 0x3100), 0);
                assert!(!window.borrow().ddraw_primary);
            },
        );
    }

    /// 16-bit surfaces and modes are RGB565, as Surface::to_rgba reads them; 8 is palettized
    /// and 32 the 32-bit format.
    #[test]
    fn pixel_formats() {
        let f = pixel_format(16);
        assert_eq!((f.dwFlags, f.dwRGBBitCount), (0x40, 16));
        assert_eq!(
            (
                f.dwRBitMask,
                f.dwGBitMask,
                f.dwBBitMask,
                f.dwRGBAlphaBitMask
            ),
            (0xf800, 0x07e0, 0x001f, 0)
        );
        assert_eq!(f.dwSize, std::mem::size_of::<DDPIXELFORMAT>() as u32);
        assert_eq!(pixel_format(8).dwRGBBitCount, 8);
        assert_eq!(pixel_format(8).dwFlags, 0x60);
        assert_eq!(pixel_format(32).dwRGBBitCount, 32);
    }

    /// GetDC hands out a DC over the surface in its own format (16-bit here, text drawn as
    /// RGB565), once until ReleaseDC; Wine's errors for a second GetDC, a ReleaseDC without
    /// one, and a NULL pointer.
    #[test]
    fn surface_get_dc_as_wine() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::surface_get_dc_as_wine"),
            || {
                let mut ctx = crate::test_util::context();
                crate::gdi32::font::use_wine_fonts();
                crate::user32::create_host_window("t", 640, 480);
                let window = crate::user32::state().window.borrow().clone().unwrap();
                let mut dd = DirectDraw {
                    bytes_per_pixel: 2,
                    window: Some(window.clone()),
                    ..Default::default()
                };
                let params = SurfaceParams {
                    iface: SurfIface::V1,
                    is_primary: false,
                    width: 32,
                    height: 20,
                    bytes_per_pixel: 2,
                };
                let surf = dd.create_one_surface(0x3100, &params, Some(window.clone()));
                const PIXELS: u32 = 0x9000;
                surf.borrow_mut().pixels = Some(PIXELS);
                crate::guest::bytes_mut(&mut ctx.memory, PIXELS, 32 * 20 * 2)
                    .unwrap()
                    .fill(0xff);
                assert_eq!(
                    get_dc(&mut ctx, 0x3100, 0) as u32,
                    DD::ERR_INVALIDPARAMS as u32
                );
                assert_eq!(get_dc(&mut ctx, 0x3100, 0x2000) as u32, DD::OK as u32);
                assert_eq!(
                    get_dc(&mut ctx, 0x3100, 0x2004) as u32,
                    DD::ERR_DCALREADYCREATED as u32
                );
                let hdc = gdi32::HDC::from_raw(ctx.memory.read::<u32>(0x2000));
                gdi32::SetBkMode(&mut ctx, hdc, 1);
                let h: Vec<u8> = "H".encode_utf16().flat_map(u16::to_le_bytes).collect();
                crate::guest::write_bytes(&mut ctx.memory, 0x2100, &h);
                assert!(gdi32::TextOutW(&mut ctx, hdc, 0, 0, 0x2100, 1));
                assert_eq!(release_dc(&mut ctx, 0x3100, hdc) as u32, DD::OK as u32);
                assert_eq!(
                    release_dc(&mut ctx, 0x3100, hdc) as u32,
                    DD::ERR_NODC as u32
                );
                let px = crate::guest::bytes(&ctx.memory, PIXELS, 32 * 20 * 2).unwrap();
                let black = px.chunks_exact(2).filter(|p| *p == [0, 0]).count();
                let other = px
                    .chunks_exact(2)
                    .filter(|p| *p != [0, 0] && *p != [0xff, 0xff])
                    .count();
                assert!(black > 10, "ink {black}");
                assert_eq!(other, 0, "1-bit text, 16-bit pixels");

                // Another DC handed to ReleaseDC releases nothing: the surface's DC stays out
                // and alive (issue 545: it used to free the DC it was given).
                assert_eq!(get_dc(&mut ctx, 0x3100, 0x2000) as u32, DD::OK as u32);
                let hdc = gdi32::HDC::from_raw(ctx.memory.read::<u32>(0x2000));
                // A real DC of something else (another surface's, as the interfaces probe has it
                // under Wine 12: ReleaseDC.foreign).
                let other = gdi32::lock().new_memory_dc(gdi32::Bitmap::new_simple(1, 1, 0x2800));
                assert_eq!(
                    release_dc(&mut ctx, 0x3100, other) as u32,
                    DD::D3DERR_INVALIDCALL as u32
                );
                assert!(gdi32::lock().dcs.get(hdc).is_some());
                assert!(
                    gdi32::lock().dcs.get(other).is_some(),
                    "the other DC isn't freed"
                );
                // A DC still out when the surface's last reference goes is freed with it.
                surf.borrow_mut().pixels = None; // not from the heap here
                while surf.borrow().refs > 1 {
                    release_surface(&mut ctx, 0x3100);
                }
                assert_eq!(release_surface(&mut ctx, 0x3100), 0);
                assert!(gdi32::lock().dcs.get(hdc).is_none());
                assert!(
                    SURFACE_DCS
                        .lock()
                        .unwrap()
                        .iter()
                        .all(|&(s, _)| s != 0x3100)
                );
            },
        );
    }
}
