// SPDX-License-Identifier: LGPL-2.1-or-later
// provenance-file: wine-port dlls/ddraw/surface.c d3d_texture1_*/d3d_texture2_* and d3d_texture2_Load, dlls/ddraw/device.c d3d_device3_GetTexture (LGPL-2.1-or-later)
// A port of Wine 12.0-rc1 code (see NOTICE and doc/LICENSING.md):
// dlls/ddraw/surface.c:
//   Copyright (c) 1997-2000 Marcus Meissner
//   Copyright (c) 1998-2000 Lionel Ulmer
//   Copyright (c) 2000-2001 TransGaming Technologies Inc.
//   Copyright (c) 2006 Stefan Dösinger
//   Copyright (c) 2011 Ričardas Barkauskas for CodeWeavers
// Distributed under the GNU Lesser General Public License, version 2.1 or (at your
// option) any later version, as Wine is: LICENSES/LGPL-2.1-or-later.txt.

//! IDirect3DTexture and IDirect3DTexture2: interfaces of a ddraw surface (Wine:
//! dlls/ddraw/surface.c, struct ddraw_surface's IDirect3DTexture_iface and
//! IDirect3DTexture2_iface; d3d_texture1_/d3d_texture2_ methods). Their references are the
//! surface's (texture_outer: the interface of the surface's own version).

use super::*;
use crate::com::com_methods;
use crate::ddraw::ddraw::{SurfIface, release_surface, surface_addref, surface_iface, surface_of};

// provenance: wine-port dlls/ddraw/surface.c texture_outer (LGPL-2.1-or-later)
/// The surface interface the texture interfaces' references count on (Wine: texture_outer:
/// IDirectDrawSurface7 for version 7 surfaces, IDirectDrawSurface4 for 4, else
/// IDirectDrawSurface).
fn outer(ctx: &mut Context, addr: u32) -> Option<u32> {
    let (surf_addr, _) = surface_of(addr)?;
    let want = {
        let dd = crate::ddraw::lock();
        match dd.surface(surf_addr)?.version {
            SurfIface::V7 => SurfIface::V7,
            SurfIface::V4 => SurfIface::V4,
            _ => SurfIface::V1,
        }
    };
    surface_iface(ctx, surf_addr, want)
}

// provenance: wine-port dlls/ddraw/surface.c ddraw_surface7_QueryInterface (LGPL-2.1-or-later)
/// Surface `this`'s IDirect3DTexture (`version` 1) or IDirect3DTexture2 (2) with a reference
/// added, written to `out` (Wine: ddraw_surface7_QueryInterface's texture arms).
pub fn query(ctx: &mut Context, this: u32, version: u32, out: u32) -> u32 {
    let Some(addr) = super::bridge::addr_of(this) else {
        out_ptr(ctx, out, 0);
        return E_NOINTERFACE;
    };
    let slot = if version == 1 { 0 } else { 1 };
    let have = lock()
        .tex_ifaces
        .get(&addr)
        .and_then(|t| t.get(slot).copied())
        .unwrap_or(0);
    let p = if have != 0 {
        have
    } else {
        let made = unsafe {
            if version == 1 {
                new_iface(
                    ctx,
                    &mut *std::ptr::addr_of_mut!(IDirect3DTexture::VTABLE),
                    IDirect3DTexture::EXPORTS,
                )
            } else {
                new_iface(
                    ctx,
                    &mut *std::ptr::addr_of_mut!(IDirect3DTexture2::VTABLE),
                    IDirect3DTexture2::EXPORTS,
                )
            }
        };
        let Some(p) = made else {
            out_ptr(ctx, out, 0);
            return E_NOINTERFACE;
        };
        let mut st = lock();
        if let Some(s) = st.tex_ifaces.entry(addr).or_default().get_mut(slot) {
            *s = p;
        }
        st.objs.insert(p, Obj::Texture(addr, version));
        p
    };
    if let Some(o) = outer(ctx, addr) {
        surface_addref(o);
    }
    out_ptr(ctx, out, p);
    D3D_OK
}

/// The surface (Surface::addr) behind a texture interface.
pub fn surface_of_texture(this: u32) -> Option<u32> {
    match obj(this)? {
        Obj::Texture(addr, _) => Some(addr),
        _ => None,
    }
}

/// Surface `addr` died: its texture interfaces and handle go (Wine frees the handle in
/// ddraw_surface_cleanup).
pub fn surface_released(ctx: &mut Context, addr: u32) {
    let (ifaces, handle) = {
        let mut st = lock();
        let ifaces = st.tex_ifaces.remove(&addr).unwrap_or_default();
        for i in ifaces {
            st.objs.remove(&i);
        }
        (ifaces, st.tex_handles.remove(&addr))
    };
    if let Some(h) = handle {
        free_handle(&mut lock(), h, |e| matches!(e, Handle::Surface(_)));
    }
    for i in ifaces.into_iter().filter(|&i| i != 0) {
        heap_free(ctx, i);
    }
}

/// The surface (addr) behind texture handle `h`.
pub fn by_handle(h: u32) -> Option<u32> {
    match get_handle(&lock(), h)? {
        Handle::Surface(addr) => Some(addr),
        _ => None,
    }
}

/// Surface `addr`'s handle, 0 without one.
pub fn handle_of(addr: u32) -> u32 {
    lock().tex_handles.get(&addr).copied().unwrap_or(0)
}

fn addref(ctx: &mut Context, this: u32) -> u32 {
    let Some(addr) = surface_of_texture(this) else {
        return 0;
    };
    outer(ctx, addr).map_or(0, surface_addref)
}

fn release(ctx: &mut Context, this: u32) -> u32 {
    let Some(addr) = surface_of_texture(this) else {
        return 0;
    };
    outer(ctx, addr).map_or(0, |o| release_surface(ctx, o))
}

// provenance: wine-port dlls/ddraw/surface.c d3d_texture2_QueryInterface (LGPL-2.1-or-later)
/// Wine: d3d_texture2_QueryInterface -> ddraw_surface7_QueryInterface.
fn qi(ctx: &mut Context, this: u32, riid: u32, out: u32) -> u32 {
    let Some(addr) = surface_of_texture(this) else {
        out_ptr(ctx, out, 0);
        return E_NOINTERFACE;
    };
    crate::ddraw::ddraw::surface_query_interface(ctx, addr, riid, out) as u32
}

// provenance: wine-port dlls/ddraw/surface.c d3d_texture2_GetHandle (LGPL-2.1-or-later)
/// Wine: d3d_texture2_GetHandle: allocated in the global table once per surface.
fn get_texture_handle(ctx: &mut Context, this: u32, handle: u32) -> u32 {
    let Some(addr) = surface_of_texture(this) else {
        return DDERR_INVALIDPARAMS;
    };
    let h = {
        let mut st = lock();
        match st.tex_handles.get(&addr).copied() {
            Some(h) => h,
            None => {
                let h = alloc_handle(&mut st, Handle::Surface(addr));
                st.tex_handles.insert(addr, h);
                h
            }
        }
    };
    out_ptr(ctx, handle, h);
    D3D_OK
}

// provenance: wine-port dlls/ddraw/surface.c d3d_device2_SwapTextureHandles (LGPL-2.1-or-later)
/// Swap two surfaces' handles (Wine: d3d_device2_SwapTextureHandles' table update).
pub fn swap_handles(a: u32, b: u32) -> bool {
    let mut st = lock();
    let (Some(ha), Some(hb)) = (
        st.tex_handles.get(&a).copied(),
        st.tex_handles.get(&b).copied(),
    ) else {
        return false;
    };
    if let Some(e) = ha
        .checked_sub(1)
        .and_then(|i| st.handles.get_mut(i as usize))
    {
        *e = Handle::Surface(b);
    }
    if let Some(e) = hb
        .checked_sub(1)
        .and_then(|i| st.handles.get_mut(i as usize))
    {
        *e = Handle::Surface(a);
    }
    st.tex_handles.insert(a, hb);
    st.tex_handles.insert(b, ha);
    true
}

// provenance: wine-port dlls/ddraw/surface.c get_sub_mimaplevel (LGPL-2.1-or-later)
/// The next level of a mipmap chain (Wine: get_sub_mimaplevel: the attached surface with
/// DDSCAPS_MIPMAP | DDSCAPS_TEXTURE).
fn next_level(addr: u32) -> Option<u32> {
    let (surf_addr, _) = surface_of(addr)?;
    let dd = crate::ddraw::lock();
    let next = dd.surface(surf_addr)?.attached?;
    let n = dd.surface(next)?;
    let caps = n.desc.ddsCaps.dwCaps.bits();
    (caps & (DDSCAPS_MIPMAP | DDSCAPS_TEXTURE) == (DDSCAPS_MIPMAP | DDSCAPS_TEXTURE))
        .then_some(n.addr)
}

// provenance: wine-port dlls/ddraw/surface.c d3d_texture2_Load (LGPL-2.1-or-later)
/// Wine: d3d_texture2_Load: each level of `src` copied onto `dst`'s (the palette's entries and
/// the source color key too); levels of different sizes are D3DERR_TEXTURE_LOAD_FAILED.
fn load(ctx: &mut Context, this: u32, src_tex: u32) -> u32 {
    let Some(dst) = surface_of_texture(this) else {
        return DDERR_INVALIDPARAMS;
    };
    let Some(src) = surface_of_texture(src_tex) else {
        return DDERR_INVALIDPARAMS;
    };
    load_surfaces(ctx, dst, src)
}

/// Load (by the surfaces' addrs; D3DOP_TEXTURELOAD's handles name surfaces).
pub fn load_surfaces(ctx: &mut Context, mut dst: u32, mut src: u32) -> u32 {
    if src == dst {
        return D3D_OK;
    }
    loop {
        let (Some((d_addr, _)), Some((s_addr, _))) = (surface_of(dst), surface_of(src)) else {
            return DDERR_INVALIDPARAMS;
        };
        if s_addr == d_addr {
            return D3D_OK;
        }
        {
            let mut dd = crate::ddraw::lock();
            // DDSCAPS_ALLOCONLOAD is cleared from the destination.
            let Some(d) = dd.surface_mut(d_addr) else {
                return DDERR_INVALIDPARAMS;
            };
            let caps = d.desc.ddsCaps.dwCaps.bits() & !DDSCAPS_ALLOCONLOAD;
            d.desc.ddsCaps.dwCaps = crate::ddraw::types::DDSCAPS::from_bits_retain(caps);
            // The palette's entries.
            let src_pal = dd.surface(s_addr).and_then(|s| s.palette);
            let dst_pal = dd.surface(d_addr).and_then(|d| d.palette);
            if let Some(sp) = src_pal {
                let Some(dp) = dst_pal else {
                    return DDERR_NOPALETTEATTACHED;
                };
                if sp != dp
                    && let Some(entries) = dd.palettes.get(&sp).map(|p| p.entries.clone())
                    && let Some(d_pal) = dd.palettes.get_mut(&dp)
                {
                    for (o, e) in d_pal.entries.iter_mut().zip(entries) {
                        *o = e;
                    }
                }
            }
            let (Some(s), Some(d)) = (dd.surface(s_addr), dd.surface(d_addr)) else {
                return DDERR_INVALIDPARAMS;
            };
            if (s.width, s.height) != (d.width, d.height) {
                return D3DERR_TEXTURE_LOAD_FAILED;
            }
            // The source color key, if it has one (the destination's stays otherwise).
            const DDSD_CKSRCBLT: u32 = 0x1_0000;
            let src_ck = (s.desc.dwFlags.bits() & DDSD_CKSRCBLT != 0)
                .then(|| (s.src_color_key, s.desc.ddckCKSrcBlt.clone()));
            if let Some((key, ck)) = src_ck
                && let Some(d) = dd.surface_mut(d_addr)
            {
                d.src_color_key = key;
                d.desc.ddckCKSrcBlt = ck;
                let flags = d.desc.dwFlags.bits() | DDSD_CKSRCBLT;
                d.desc.dwFlags = crate::ddraw::types::DDSD::from_bits_retain(flags);
            }
        }
        // The pixels: map the source for reading, the destination for writing (Wine:
        // wined3d_resource_map), row pitch x height bytes.
        super::bridge::before_cpu_read(ctx, src);
        super::bridge::before_cpu_read(ctx, dst);
        // Wine: dlls/ddraw/surface.c d3d_texture2_Load memcpys the source's row pitch x height.
        // A video-memory level's rows are 8-byte aligned and a system-memory one's touch
        // (ddraw::surface_pitch), so where the pitches differ the rows are copied one by one
        // (each the shorter pitch's bytes) instead, keeping them in place (issue 1457).
        let (sp, dp, s_pitch, d_pitch, rows) = {
            let mut dd = crate::ddraw::lock();
            let (sp, s_pitch, s_rows) = {
                let Some(s) = dd.surface_mut(s_addr) else {
                    return DDERR_INVALIDPARAMS;
                };
                (s.lock(&mut ctx.memory), s.stride(), s.rows())
            };
            let (dp, d_pitch, d_rows) = {
                let Some(d) = dd.surface_mut(d_addr) else {
                    return DDERR_INVALIDPARAMS;
                };
                (d.lock(&mut ctx.memory), d.stride(), d.rows())
            };
            (sp, dp, s_pitch, d_pitch, s_rows.min(d_rows))
        };
        let copied = if s_pitch == d_pitch {
            crate::guest::bytes(&ctx.memory, sp, s_pitch.saturating_mul(rows) as usize)
                .map(|b| b.to_vec())
                .is_some_and(|b| crate::guest::write_bytes(&mut ctx.memory, dp, &b))
        } else {
            let row = s_pitch.min(d_pitch);
            (0..rows).all(|y| {
                let from = sp.wrapping_add(y.wrapping_mul(s_pitch));
                let to = dp.wrapping_add(y.wrapping_mul(d_pitch));
                crate::guest::bytes(&ctx.memory, from, row as usize)
                    .map(|b| b.to_vec())
                    .is_some_and(|b| crate::guest::write_bytes(&mut ctx.memory, to, &b))
            })
        };
        if !copied {
            return D3DERR_TEXTURE_LOAD_FAILED;
        }
        super::bridge::after_cpu_write(dst);
        match (next_level(src), next_level(dst)) {
            (Some(s), Some(d)) => {
                src = s;
                dst = d;
            }
            (s, d) => {
                if s.is_some() != d.is_some() {
                    log::warn!("IDirect3DTexture::Load: different mipmap structure (Wine: ERR)");
                }
                break;
            }
        }
    }
    D3D_OK
}

/// IDirect3DTexture (Direct3D 3): 9 methods.
pub mod IDirect3DTexture {
    use super::*;

    com_methods!(
        "IDirect3DTexture",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "Initialize",
            "GetHandle",
            "PaletteChanged",
            "Load",
            "Unload",
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// Wine: dlls/ddraw/surface.c d3d_texture1_QueryInterface.
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DTexture::QueryInterface");
        qi(ctx, this, riid, ppvObject)
    }

    /// Wine: dlls/ddraw/surface.c d3d_texture1_AddRef.
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DTexture::AddRef");
        addref(ctx, this)
    }

    /// Wine: dlls/ddraw/surface.c d3d_texture1_Release.
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DTexture::Release");
        release(ctx, this)
    }

    // provenance: wine-port dlls/ddraw/surface.c d3d_texture1_Initialize (LGPL-2.1-or-later)
    /// Wine: d3d_texture1_Initialize: DDERR_UNSUPPORTED.
    #[win32_derive::dllexport]
    pub fn Initialize(_ctx: &mut Context, this: u32, _device: u32, _surface: u32) -> u32 {
        note("IDirect3DTexture::Initialize");
        let _ = surface_of_texture(this);
        DDERR_UNSUPPORTED
    }

    /// Wine: dlls/ddraw/surface.c d3d_texture1_GetHandle.
    #[win32_derive::dllexport]
    pub fn GetHandle(ctx: &mut Context, this: u32, _device: u32, handle: u32) -> u32 {
        note("IDirect3DTexture::GetHandle");
        get_texture_handle(ctx, this, handle)
    }

    // provenance: wine-port dlls/ddraw/surface.c d3d_texture1_PaletteChanged (LGPL-2.1-or-later)
    /// Wine: d3d_texture1_PaletteChanged -> d3d_texture2_PaletteChanged, a FIXME stub
    /// answering D3D_OK (palettized textures are converted at each upload here, so a changed
    /// palette shows at the next draw anyway).
    #[win32_derive::dllexport]
    pub fn PaletteChanged(_ctx: &mut Context, this: u32, _start: u32, _count: u32) -> u32 {
        note("IDirect3DTexture::PaletteChanged");
        if let Some(addr) = surface_of_texture(this) {
            super::bridge::after_cpu_write(addr);
        }
        D3D_OK
    }

    /// Wine: dlls/ddraw/surface.c d3d_texture1_Load.
    #[win32_derive::dllexport]
    pub fn Load(ctx: &mut Context, this: u32, src: u32) -> u32 {
        note("IDirect3DTexture::Load");
        load(ctx, this, src)
    }

    // provenance: wine-port dlls/ddraw/surface.c d3d_texture1_Unload (LGPL-2.1-or-later)
    /// Wine: d3d_texture1_Unload: DDERR_UNSUPPORTED ("not implemented", the DirectX 5 SDK).
    #[win32_derive::dllexport]
    pub fn Unload(_ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DTexture::Unload");
        let _ = surface_of_texture(this);
        DDERR_UNSUPPORTED
    }
}

/// IDirect3DTexture2 (Direct3D 5): 6 methods.
pub mod IDirect3DTexture2 {
    use super::*;

    com_methods!(
        "IDirect3DTexture2",
        [
            "QueryInterface",
            "AddRef",
            "Release",
            "GetHandle",
            "PaletteChanged",
            "Load"
        ]
    );

    pub static mut VTABLE: u32 = 0;

    /// Wine: dlls/ddraw/surface.c d3d_texture2_QueryInterface.
    #[win32_derive::dllexport]
    pub fn QueryInterface(ctx: &mut Context, this: u32, riid: u32, ppvObject: u32) -> u32 {
        note("IDirect3DTexture2::QueryInterface");
        qi(ctx, this, riid, ppvObject)
    }

    /// Wine: dlls/ddraw/surface.c d3d_texture2_AddRef.
    #[win32_derive::dllexport]
    pub fn AddRef(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DTexture2::AddRef");
        addref(ctx, this)
    }

    /// Wine: dlls/ddraw/surface.c d3d_texture2_Release.
    #[win32_derive::dllexport]
    pub fn Release(ctx: &mut Context, this: u32) -> u32 {
        note("IDirect3DTexture2::Release");
        release(ctx, this)
    }

    /// Wine: dlls/ddraw/surface.c d3d_texture2_GetHandle.
    #[win32_derive::dllexport]
    pub fn GetHandle(ctx: &mut Context, this: u32, _device: u32, handle: u32) -> u32 {
        note("IDirect3DTexture2::GetHandle");
        get_texture_handle(ctx, this, handle)
    }

    // provenance: wine-port dlls/ddraw/surface.c d3d_texture2_PaletteChanged (LGPL-2.1-or-later)
    /// Wine: d3d_texture2_PaletteChanged: a FIXME stub answering D3D_OK (see
    /// IDirect3DTexture::PaletteChanged).
    #[win32_derive::dllexport]
    pub fn PaletteChanged(_ctx: &mut Context, this: u32, _start: u32, _count: u32) -> u32 {
        note("IDirect3DTexture2::PaletteChanged");
        if let Some(addr) = surface_of_texture(this) {
            super::bridge::after_cpu_write(addr);
        }
        D3D_OK
    }

    /// Wine: dlls/ddraw/surface.c d3d_texture2_Load.
    #[win32_derive::dllexport]
    pub fn Load(ctx: &mut Context, this: u32, src: u32) -> u32 {
        note("IDirect3DTexture2::Load");
        load(ctx, this, src)
    }
}

// provenance: wine-port dlls/ddraw/device.c d3d_device3_GetTexture (LGPL-2.1-or-later)
/// IDirect3DDevice3::GetTexture's answer for surface `addr` (0: none): its IDirect3DTexture2,
/// or NULL. The reference goes on the surface's IDirectDrawSurface7 (Wine:
/// d3d_device7_GetTexture AddRefs that interface; d3d_device3_GetTexture hands back the
/// texture interface without moving it).
pub fn texture2_of(ctx: &mut Context, addr: u32, out: u32) -> u32 {
    let Some(o) = (addr != 0).then(|| outer(ctx, addr)).flatten() else {
        out_ptr(ctx, out, 0);
        return D3D_OK;
    };
    let hr = query(ctx, o, 2, out);
    if hr == D3D_OK {
        // query referenced the texture's outer interface: moved to IDirectDrawSurface7.
        release_surface(ctx, o);
        if let Some(s7) = surface_of(addr).and_then(|(a, _)| surface_iface(ctx, a, SurfIface::V7)) {
            surface_addref(s7);
        }
    }
    hr
}
