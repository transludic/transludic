//! The IDirectDrawSurface .. IDirectDrawSurface7 methods, shared by the interface modules
//! (ddraw1.rs, ddraw7.rs, surface2.rs), which are thin, as Wine's dlls/ddraw/surface.c's
//! ddraw_surface1_X .. ddraw_surface4_X call ddraw_surface7_X. Which interface `this` is
//! decides the structures (DDSURFACEDESC and DDSCAPS for IDirectDrawSurface .. 3,
//! DDSURFACEDESC2 and DDSCAPS2 for 4 and 7) and the interface of surfaces handed out.

use std::{cell::RefCell, rc::Rc};

use runtime::Context;
use zerocopy::IntoBytes;

use crate::{
    RECT,
    ddraw::{
        DD, Surface,
        ddraw::{SurfIface, surface_addref, surface_iface, surface_of},
        methods::{get_u32, put_u32, read_desc_any},
        state,
        types::*,
    },
    region::Region,
};

type SurfRc = Rc<RefCell<Surface>>;

/// The surface `this` is an interface of, or DDERR_INVALIDOBJECT for a released or unknown one
/// (Windows and Wine would use freed memory).
fn lookup(method: &str, this: u32) -> Result<(SurfRc, SurfIface), DD> {
    surface_of(this).ok_or_else(|| {
        log::warn!(
            "IDirectDrawSurface::{method}({this:#x}): not a live surface: DDERR_INVALIDOBJECT"
        );
        DD::ERR_INVALIDOBJECT
    })
}

macro_rules! surf {
    ($method:expr, $this:expr) => {
        match lookup($method, $this) {
            Ok(v) => v,
            Err(e) => return e,
        }
    };
}

fn caps_has(s: &Surface, c: DDSCAPS) -> bool {
    s.desc.ddsCaps.dwCaps.bits() & c.bits() != 0
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_AddOverlayDirtyRect: DDERR_UNSUPPORTED.
pub fn add_overlay_dirty_rect(this: u32) -> DD {
    let _ = surf!("AddOverlayDirtyRect", this);
    DD::ERR_UNSUPPORTED
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_GetBltStatus: DDGBS_CANBLT and DDGBS_ISBLTDONE
/// are DD_OK (blits finish at once), anything else DDERR_INVALIDPARAMS.
pub fn get_blt_status(this: u32, flags: u32) -> DD {
    let _ = surf!("GetBltStatus", this);
    match flags {
        1 | 2 => DD::OK,
        _ => DD::ERR_INVALIDPARAMS,
    }
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_GetFlipStatus: DDGFS_CANFLIP and
/// DDGFS_ISFLIPDONE are DD_OK, anything else DDERR_INVALIDPARAMS.
pub fn get_flip_status(this: u32, flags: u32) -> DD {
    let _ = surf!("GetFlipStatus", this);
    match flags {
        1 | 2 => DD::OK,
        _ => DD::ERR_INVALIDPARAMS,
    }
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_IsLost: DDERR_SURFACELOST for a lost surface; none
/// is lost here (nothing takes the display away from the program).
pub fn is_lost(this: u32) -> DD {
    let _ = surf!("IsLost", this);
    DD::OK
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_Restore: a primary whose size no longer matches
/// the display mode is DDERR_WRONGMODE; otherwise DD_OK (nothing is lost here).
pub fn restore(this: u32) -> DD {
    let (s, _) = surf!("Restore", this);
    let s = s.borrow();
    if caps_has(&s, DDSCAPS::PRIMARYSURFACE) {
        let mode = state().ddraw.borrow().as_ref().map(|dd| dd.display_mode());
        if let Some((w, h, _)) = mode {
            if (w, h) != (s.desc.dwWidth, s.desc.dwHeight) {
                return DD::ERR_WRONGMODE;
            }
        }
    }
    DD::OK
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_GetCaps (NULL is DDERR_INVALIDPARAMS): the
/// surface's DDSCAPS2; ddraw_surface1_GetCaps .. 3 write the DDSCAPS (dwCaps) only.
pub fn get_caps(ctx: &mut Context, this: u32, out: u32) -> DD {
    let (s, iface) = surf!("GetCaps", this);
    if out == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let caps = s.borrow().desc.ddsCaps.clone();
    let ok = if iface.desc2() {
        crate::guest::write_bytes(&mut ctx.memory, out, caps.as_bytes())
    } else {
        crate::guest::write_bytes(&mut ctx.memory, out, &caps.dwCaps.bits().to_le_bytes())
    };
    if !ok {
        crate::guest::bad_pointer("IDirectDrawSurface::GetCaps", out);
        return DD::ERR_INVALIDPARAMS;
    }
    DD::OK
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_GetPixelFormat: NULL is DDERR_INVALIDPARAMS; the
/// pixel format is copied by the caller's dwSize (DD_STRUCT_COPY_BYSIZE, keeping it).
pub fn get_pixel_format(ctx: &mut Context, this: u32, out: u32) -> DD {
    let (s, _) = surf!("GetPixelFormat", this);
    if out == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let Some(size) = get_u32(ctx, out) else {
        crate::guest::bad_pointer("IDirectDrawSurface::GetPixelFormat", out);
        return DD::ERR_INVALIDPARAMS;
    };
    let pf = s.borrow().desc.ddpfPixelFormat.clone();
    copy_by_size(ctx, out, size, pf.as_bytes());
    DD::OK
}

/// Wine: dlls/ddraw/ddraw_private.h DD_STRUCT_COPY_BYSIZE_: copy min(to_size, from) bytes,
/// zero the rest of the caller's to_size, and keep its dwSize.
fn copy_by_size(ctx: &mut Context, to: u32, to_size: u32, from: &[u8]) {
    let n = (to_size as usize).min(from.len());
    let mut buf = from.get(..n).unwrap_or(from).to_vec();
    for (d, s) in buf.iter_mut().zip(to_size.to_le_bytes()) {
        *d = s;
    }
    crate::guest::write_bytes(&mut ctx.memory, to, &buf);
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_GetSurfaceDesc and ddraw_surface3_GetSurfaceDesc:
/// NULL, or a dwSize other than the interface's structure's, is DDERR_INVALIDPARAMS; the
/// surface's description is copied (IDirectDrawSurface .. 3: converted, DDSD2_to_DDSD).
pub fn get_surface_desc(ctx: &mut Context, this: u32, out: u32) -> DD {
    if out == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let Some(size) = get_u32(ctx, out) else {
        crate::guest::bad_pointer("IDirectDrawSurface::GetSurfaceDesc", out);
        return DD::ERR_INVALIDPARAMS;
    };
    let (d1, d2) = (
        std::mem::size_of::<DDSURFACEDESC>() as u32,
        std::mem::size_of::<DDSURFACEDESC2>() as u32,
    );
    if size != d1 && size != d2 {
        return DD::ERR_INVALIDPARAMS;
    }
    let (s, iface) = surf!("GetSurfaceDesc", this);
    let desc = s.borrow().desc.clone();
    if iface.desc2() {
        if size != std::mem::size_of::<DDSURFACEDESC2>() as u32 {
            return DD::ERR_INVALIDPARAMS;
        }
        crate::guest::write_bytes(&mut ctx.memory, out, desc.as_bytes());
    } else {
        if size != std::mem::size_of::<DDSURFACEDESC>() as u32 {
            return DD::ERR_INVALIDPARAMS;
        }
        crate::guest::write_bytes(
            &mut ctx.memory,
            out,
            DDSURFACEDESC::from_desc2(&desc).as_bytes(),
        );
    }
    DD::OK
}

/// Wine: dlls/ddraw/surface.c surface_lock and surface_validate_lock_desc: the description
/// (NULL, or a dwSize other than DDSURFACEDESC's or DDSURFACEDESC2's, is DDERR_INVALIDPARAMS)
/// gets lpSurface cleared first; a rectangle outside the surface (negative, inverted, or past
/// its size) is DDERR_INVALIDPARAMS; a surface already locked is DDERR_SURFACEBUSY (wined3d's
/// map); then the surface's description, by size, with lpSurface at the rectangle's first
/// pixel. IDirectDrawSurface .. 3 get it as a DDSURFACEDESC (ddraw_surface_lock_ddsd).
pub fn lock(ctx: &mut Context, this: u32, rect: u32, out: u32, _flags: u32) -> DD {
    if out == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let Some(size) = get_u32(ctx, out) else {
        crate::guest::bad_pointer("IDirectDrawSurface::Lock", out);
        return DD::ERR_INVALIDPARAMS;
    };
    let (s, iface) = surf!("Lock", this);
    let (d1, d2) = (
        std::mem::size_of::<DDSURFACEDESC>() as u32,
        std::mem::size_of::<DDSURFACEDESC2>() as u32,
    );
    let size = if size == d1 || size == d2 {
        size
    } else {
        let s = s.borrow();
        if s.dd_version == 7
            && caps_has(&s, DDSCAPS::TEXTURE)
            && !caps_has(&s, DDSCAPS::VIDEOMEMORY)
        {
            if size >= d2 { d2 } else { d1 }
        } else {
            return DD::ERR_INVALIDPARAMS;
        }
    };
    // Windows zeroes lpSurface first (offset 36 in both structures).
    if !put_u32(ctx, "IDirectDrawSurface::Lock", out.wrapping_add(36), 0) {
        return DD::ERR_INVALIDPARAMS;
    }
    let (width, height, bpp, pitch) = {
        let s = s.borrow();
        (
            s.width,
            s.height,
            s.bytes_per_pixel,
            s.desc.lPitch_dwLinearSize,
        )
    };
    let r = if rect != 0 {
        let Some(r) = crate::Ptr::<RECT>::new(rect).read(&ctx.memory) else {
            crate::guest::bad_pointer("IDirectDrawSurface::Lock", rect);
            return DD::ERR_INVALIDPARAMS;
        };
        if r.left < 0
            || r.top < 0
            || r.left > r.right
            || r.right as u32 > width
            || r.top > r.bottom
            || r.bottom as u32 > height
        {
            return DD::ERR_INVALIDPARAMS;
        }
        Some(r)
    } else {
        None
    };
    let mut sb = s.borrow_mut();
    if sb.locked {
        return DD::ERR_SURFACEBUSY;
    }
    sb.locked = true;
    let base = sb.lock(&mut ctx.memory);
    let offset = r.map_or(0, |r| {
        (r.top as u32)
            .wrapping_mul(pitch)
            .wrapping_add((r.left as u32).wrapping_mul(bpp))
    });
    let mut desc = sb.desc.clone();
    drop(sb);
    desc.lpSurface = base.wrapping_add(offset);
    // Wine: DD_STRUCT_COPY_BYSIZE_ of the DDSURFACEDESC2, then for the older interfaces
    // DDSD2_to_DDSD with the caller's dwSize kept.
    if iface.desc2() {
        copy_by_size(ctx, out, size, desc.as_bytes());
    } else {
        let mut d1v = DDSURFACEDESC::from_desc2(&desc);
        d1v.dwSize = size;
        let bytes = d1v.as_bytes().to_vec();
        crate::guest::write_bytes(&mut ctx.memory, out, &bytes);
    }
    DD::OK
}

/// Wine: dlls/ddraw/surface.c ddraw_surface1_Unlock (ddraw_surface7_Unlock ignores its
/// rectangle): wined3d's unmap of a surface that isn't locked is WINEDDERR_NOTLOCKED
/// (DDERR_NOTLOCKED); a primary's pixels go to the screen.
pub fn unlock(ctx: &mut Context, this: u32) -> DD {
    let (s, _) = surf!("Unlock", this);
    let mut s = s.borrow_mut();
    if !s.locked {
        return DD::ERR_NOTLOCKED;
    }
    s.locked = false;
    // unlock presents window-backed surfaces itself.
    s.unlock(&mut ctx.memory);
    DD::OK
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_GetClipper: NULL is DDERR_INVALIDPARAMS; the
/// clipper with a reference added, or *clipper cleared and DDERR_NOCLIPPERATTACHED.
pub fn get_clipper(ctx: &mut Context, this: u32, out: u32) -> DD {
    let (s, _) = surf!("GetClipper", this);
    if out == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let clipper = s.borrow().clipper;
    if let Some(c) = clipper {
        crate::ddraw::clipper::clipper_addref(c);
    }
    put_u32(
        ctx,
        "IDirectDrawSurface::GetClipper",
        out,
        clipper.unwrap_or(0),
    );
    if clipper.is_some() {
        DD::OK
    } else {
        DD::ERR_NOCLIPPERATTACHED
    }
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_SetClipper: the same clipper again is DD_OK; the
/// new one gets a reference and the old one loses the surface's. (Wine also moves a windowed
/// primary's swap chain to the clipper's window: the one window here is the display.)
pub fn set_clipper(this: u32, clipper: u32) -> DD {
    let (s, _) = surf!("SetClipper", this);
    let old = s.borrow().clipper;
    if old == (clipper != 0).then_some(clipper) {
        return DD::OK;
    }
    if clipper != 0 {
        if !crate::ddraw::clipper::clippers().contains_key(&clipper) {
            // Wine: unsafe_impl_from_IDirectDrawClipper asserts on a non-clipper.
            return DD::ERR_INVALIDPARAMS;
        }
        crate::ddraw::clipper::clipper_addref(clipper);
    }
    s.borrow_mut().clipper = (clipper != 0).then_some(clipper);
    if let Some(old) = old {
        crate::ddraw::clipper::clipper_release(old);
    }
    DD::OK
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_GetPalette: NULL is DDERR_INVALIDPARAMS; the
/// palette with a reference added, or *palette cleared and DDERR_NOPALETTEATTACHED.
pub fn get_palette(ctx: &mut Context, this: u32, out: u32) -> DD {
    let (s, _) = surf!("GetPalette", this);
    if out == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let palette = s.borrow().palette.clone();
    let addr = match &palette {
        Some(p) => {
            crate::ddraw::palette::palette_addref(p);
            p.borrow().addr
        }
        None => 0,
    };
    put_u32(ctx, "IDirectDrawSurface::GetPalette", out, addr);
    if palette.is_some() {
        DD::OK
    } else {
        DD::ERR_NOPALETTEATTACHED
    }
}

/// Wine: dlls/ddraw/surface.c ddraw_surface_set_palette: a surface that isn't palette-indexed
/// is DDERR_INVALIDPIXELFORMAT; the new palette gets a reference and the old one loses the
/// surface's; a primary's palette is the screen's (DDPCAPS_PRIMARYSURFACE moves to it) and the
/// screen is shown with it.
pub fn set_palette(ctx: &mut Context, this: u32, palette: u32) -> DD {
    let (s, _) = surf!("SetPalette", this);
    let new = if palette == 0 {
        None
    } else {
        match crate::ddraw::palette::palette_of(palette) {
            Some(p) => Some(p),
            None => {
                log::warn!(
                    "IDirectDrawSurface::SetPalette({this:#x}, {palette:#x}): not a palette"
                );
                return DD::ERR_INVALIDOBJECT;
            }
        }
    };
    const DDPF_PALETTEINDEXED: u32 = 0x1 | 0x1000 | 0x8 | 0x20;
    if s.borrow().desc.ddpfPixelFormat.dwFlags & DDPF_PALETTEINDEXED == 0 {
        return DD::ERR_INVALIDPIXELFORMAT;
    }
    let primary = caps_has(&s.borrow(), DDSCAPS::PRIMARYSURFACE);
    let prev: Option<Rc<RefCell<crate::ddraw::Palette>>> = s.borrow_mut().palette.take();
    if primary {
        use crate::ddraw::palette::DDPCAPS_PRIMARYSURFACE;
        if let Some(p) = &prev {
            p.borrow_mut().flags &= !DDPCAPS_PRIMARYSURFACE;
        }
        if let Some(p) = &new {
            p.borrow_mut().flags |= DDPCAPS_PRIMARYSURFACE;
        }
    }
    if let Some(p) = &new {
        crate::ddraw::palette::palette_addref(p);
    }
    s.borrow_mut().palette = new;
    if let Some(p) = &prev {
        crate::ddraw::palette::palette_unref(p);
    }
    if primary {
        s.borrow_mut().present(&mut ctx.memory);
    }
    DD::OK
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_GetColorKey: NULL is DDERR_INVALIDPARAMS; the key
/// DDCKEY_DESTBLT, DESTOVERLAY, SRCBLT or SRCOVERLAY names (exactly one, else
/// DDERR_INVALIDPARAMS), or DDERR_NOCOLORKEY when it isn't set.
pub fn get_color_key(ctx: &mut Context, this: u32, flags: u32, out: u32) -> DD {
    let (s, _) = surf!("GetColorKey", this);
    if out == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let d = s.borrow().desc.clone();
    let (flag, key) = match flags {
        DDCKEY_DESTBLT => (DDSD::CKDESTBLT, d.ddckCKDestBlt),
        DDCKEY_DESTOVERLAY => (DDSD::CKDESTOVERLAY, d.ddckCKDestOverlay_dwEmptyFaceColor),
        DDCKEY_SRCBLT => (DDSD::CKSRCBLT, d.ddckCKSrcBlt),
        DDCKEY_SRCOVERLAY => (DDSD::CKSRCOVERLAY, d.ddckCKSrcOverlay),
        _ => return DD::ERR_INVALIDPARAMS,
    };
    if !d.dwFlags.contains(flag) {
        return DD::ERR_NOCOLORKEY;
    }
    if !crate::guest::write_bytes(&mut ctx.memory, out, key.as_bytes()) {
        crate::guest::bad_pointer("IDirectDrawSurface::GetColorKey", out);
        return DD::ERR_INVALIDPARAMS;
    }
    DD::OK
}

/// Wine: dlls/ddraw/surface.c ddraw_surface_set_color_key: with DDCKEY_COLORSPACE a range key
/// (low != high) is DDERR_NOCOLORKEYHW; the key becomes low..low; exactly one of DESTBLT,
/// DESTOVERLAY, SRCOVERLAY and SRCBLT (else DDERR_INVALIDPARAMS); NULL clears it.
/// (ddraw_surface7_SetColorKey refuses mipmap sublevels, DDERR_NOTONMIPMAPSUBLEVEL: none are
/// made here.)
pub fn set_color_key(ctx: &mut Context, this: u32, flags: u32, key: u32) -> DD {
    const DDCKEY_COLORSPACE: u32 = 0x1;
    let (s, _) = surf!("SetColorKey", this);
    let key = if key == 0 {
        None
    } else {
        match crate::ddraw::methods::read::<DDCOLORKEY>(ctx, key) {
            Some(k) => Some(k),
            None => {
                crate::guest::bad_pointer("IDirectDrawSurface::SetColorKey", key);
                return DD::ERR_INVALIDPARAMS;
            }
        }
    };
    let mut flags = flags;
    if flags & DDCKEY_COLORSPACE != 0 {
        if let Some(k) = &key {
            if k.dwColorSpaceLowValue != k.dwColorSpaceHighValue {
                return DD::ERR_NOCOLORKEYHW;
            }
        }
        flags &= !DDCKEY_COLORSPACE;
    }
    let flag = match flags {
        DDCKEY_DESTBLT => DDSD::CKDESTBLT,
        DDCKEY_DESTOVERLAY => DDSD::CKDESTOVERLAY,
        DDCKEY_SRCOVERLAY => DDSD::CKSRCOVERLAY,
        DDCKEY_SRCBLT => DDSD::CKSRCBLT,
        _ => return DD::ERR_INVALIDPARAMS,
    };
    let mut s = s.borrow_mut();
    match key {
        Some(k) => {
            let fixed = DDCOLORKEY {
                dwColorSpaceLowValue: k.dwColorSpaceLowValue,
                dwColorSpaceHighValue: k.dwColorSpaceLowValue,
            };
            let ck = crate::ddraw::ddraw::ColorKey {
                low: k.dwColorSpaceLowValue,
                high: k.dwColorSpaceLowValue,
            };
            match flags {
                DDCKEY_DESTBLT => {
                    s.desc.ddckCKDestBlt = fixed;
                    s.dst_color_key = Some(ck);
                }
                DDCKEY_DESTOVERLAY => s.desc.ddckCKDestOverlay_dwEmptyFaceColor = fixed,
                DDCKEY_SRCOVERLAY => s.desc.ddckCKSrcOverlay = fixed,
                _ => {
                    s.desc.ddckCKSrcBlt = fixed;
                    s.src_color_key = Some(ck);
                }
            }
            s.desc.dwFlags.insert(flag);
        }
        None => {
            match flags {
                DDCKEY_DESTBLT => s.dst_color_key = None,
                DDCKEY_SRCBLT => s.src_color_key = None,
                _ => {}
            }
            s.desc.dwFlags.remove(flag);
        }
    }
    DD::OK
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_GetDDInterface: NULL is DDERR_INVALIDPARAMS; the
/// DirectDraw interface that made the surface (by its version), with a reference added.
pub fn get_dd_interface(ctx: &mut Context, this: u32, out: u32) -> DD {
    use crate::ddraw::ddraw::DdIface;
    let (s, _) = surf!("GetDDInterface", this);
    if out == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let want = match s.borrow().dd_version {
        7 => DdIface::V7,
        4 => DdIface::V4,
        2 => DdIface::V2,
        _ => DdIface::V1,
    };
    let Some(addr) = crate::ddraw::ddraw::ddraw_iface(ctx, want) else {
        return DD::ERR_INVALIDOBJECT;
    };
    crate::ddraw::ddraw::ddraw_addref(addr);
    put_u32(ctx, "IDirectDrawSurface::GetDDInterface", out, addr);
    DD::OK
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_PageLock and PageUnlock: DD_OK (memory paging
/// isn't the program's business).
pub fn page_lock(this: u32) -> DD {
    let _ = surf!("PageLock", this);
    DD::OK
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_Initialize and ddraw_surface1_Initialize:
/// DDERR_ALREADYINITIALIZED.
pub fn initialize(this: u32) -> DD {
    let _ = surf!("Initialize", this);
    DD::ERR_ALREADYINITIALIZED
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_GetUniquenessValue: 0 (a stub there).
pub fn get_uniqueness_value(ctx: &mut Context, this: u32, out: u32) -> DD {
    let _ = surf!("GetUniquenessValue", this);
    crate::faked::faked!(
        "ddraw",
        "IDirectDrawSurface7::GetUniquenessValue is always 0 (as Wine's)"
    );
    if !put_u32(ctx, "IDirectDrawSurface::GetUniquenessValue", out, 0) {
        return DD::ERR_INVALIDPARAMS;
    }
    DD::OK
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_ChangeUniquenessValue: DD_OK (a stub there).
pub fn change_uniqueness_value(this: u32) -> DD {
    let _ = surf!("ChangeUniquenessValue", this);
    crate::faked::faked!(
        "ddraw",
        "IDirectDrawSurface7::ChangeUniquenessValue does nothing (as Wine's)"
    );
    DD::OK
}

const DDSCAPS2_TEXTUREMANAGE: u32 = 0x10;
const DDSCAPS2_D3DTEXTUREMANAGE: u32 = 0x20000;

/// Wine: dlls/ddraw/surface.c ddraw_surface7_SetLOD: a surface that isn't a managed texture is
/// DDERR_INVALIDOBJECT; else the LOD is kept (GetLOD answers it).
pub fn set_lod(this: u32, lod: u32) -> DD {
    let (s, _) = surf!("SetLOD", this);
    let mut s = s.borrow_mut();
    if s.desc.ddsCaps.dwCaps2 & DDSCAPS2_TEXTUREMANAGE == 0 {
        return DD::ERR_INVALIDOBJECT;
    }
    s.lod = lod;
    DD::OK
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_GetLOD: NULL is DDERR_INVALIDPARAMS; not a
/// managed texture DDERR_INVALIDOBJECT.
pub fn get_lod(ctx: &mut Context, this: u32, out: u32) -> DD {
    let (s, _) = surf!("GetLOD", this);
    if out == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let s = s.borrow();
    if s.desc.ddsCaps.dwCaps2 & DDSCAPS2_TEXTUREMANAGE == 0 {
        return DD::ERR_INVALIDOBJECT;
    }
    put_u32(ctx, "IDirectDrawSurface7::GetLOD", out, s.lod);
    DD::OK
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_SetPriority: a surface that isn't a managed
/// texture is DDERR_INVALIDPARAMS.
pub fn set_priority(this: u32, priority: u32) -> DD {
    let (s, _) = surf!("SetPriority", this);
    let mut s = s.borrow_mut();
    if s.desc.ddsCaps.dwCaps2 & (DDSCAPS2_TEXTUREMANAGE | DDSCAPS2_D3DTEXTUREMANAGE) == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    s.priority = priority;
    DD::OK
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_GetPriority: an offscreen plain surface is
/// DDERR_INVALIDOBJECT; one that isn't a managed texture, or is implicit (a flip chain's back
/// buffer), DDERR_INVALIDPARAMS.
pub fn get_priority(ctx: &mut Context, this: u32, out: u32) -> DD {
    let (s, _) = surf!("GetPriority", this);
    let s = s.borrow();
    if caps_has(&s, DDSCAPS::OFFSCREENPLAIN) {
        return DD::ERR_INVALIDOBJECT;
    }
    if s.desc.ddsCaps.dwCaps2 & (DDSCAPS2_TEXTUREMANAGE | DDSCAPS2_D3DTEXTUREMANAGE) == 0
        || s.primary.is_some()
    {
        return DD::ERR_INVALIDPARAMS;
    }
    put_u32(ctx, "IDirectDrawSurface7::GetPriority", out, s.priority);
    DD::OK
}

/// Read a GUID.
fn guid(ctx: &Context, addr: u32) -> Option<[u8; 16]> {
    let b = crate::guest::bytes(&ctx.memory, addr, 16).filter(|_| addr != 0)?;
    <[u8; 16]>::try_from(b).ok()
}

/// Call a guest COM object's AddRef (vtable slot 1) or Release (slot 2).
fn com_call(ctx: &mut Context, obj: u32, release: bool) {
    let Some(vtable) = get_u32(ctx, obj) else {
        return;
    };
    let Some(method) = get_u32(ctx, vtable.wrapping_add(if release { 8 } else { 4 })) else {
        return;
    };
    let f = ctx.indirect32(method);
    ctx.call_guest(f, &[obj]);
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_SetPrivateData and
/// wined3d_private_store_set_private_data: NULL data is DDERR_INVALIDPARAMS; with
/// DDSPD_IUNKNOWNPOINTER the size must be a pointer's (else D3DERR_INVALIDCALL, which ddraw
/// passes on) and the object gets a reference; any entry under the tag is replaced.
pub fn set_private_data(
    ctx: &mut Context,
    this: u32,
    tag: u32,
    data: u32,
    size: u32,
    flags: u32,
) -> DD {
    const DDSPD_IUNKNOWNPOINTER: u32 = 1;
    let (s, _) = surf!("SetPrivateData", this);
    if data == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let Some(tag) = guid(ctx, tag) else {
        return DD::ERR_INVALIDPARAMS;
    };
    let unk = flags & DDSPD_IUNKNOWNPOINTER != 0;
    let bytes = if unk {
        if size != 4 {
            return DD::ERR_INVALIDPARAMS;
        }
        data.to_le_bytes().to_vec()
    } else {
        match crate::guest::bytes(&ctx.memory, data, size as usize) {
            Some(b) => b.to_vec(),
            None => {
                crate::guest::bad_pointer("IDirectDrawSurface7::SetPrivateData", data);
                return DD::ERR_INVALIDPARAMS;
            }
        }
    };
    if unk {
        com_call(ctx, data, false);
    }
    let old = s.borrow_mut().private.insert(tag, (unk, bytes));
    if let Some((true, old)) = old {
        com_call(ctx, crate::ddraw::methods::le32(&old), true);
    }
    DD::OK
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_GetPrivateData: no entry is DDERR_NOTFOUND; a NULL
/// size DDERR_INVALIDPARAMS; a size too small gets the entry's size and DDERR_MOREDATA; NULL data
/// DDERR_INVALIDPARAMS; else the bytes (an IUnknown entry's pointer, with no reference added).
pub fn get_private_data(ctx: &mut Context, this: u32, tag: u32, data: u32, size: u32) -> DD {
    let (s, _) = surf!("GetPrivateData", this);
    let Some(tag) = guid(ctx, tag) else {
        return DD::ERR_NOTFOUND;
    };
    let Some((_, bytes)) = s.borrow().private.get(&tag).cloned() else {
        return DD::ERR_NOTFOUND;
    };
    if size == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let Some(have) = get_u32(ctx, size) else {
        crate::guest::bad_pointer("IDirectDrawSurface7::GetPrivateData", size);
        return DD::ERR_INVALIDPARAMS;
    };
    let stored = bytes.len() as u32;
    if have < stored {
        put_u32(ctx, "IDirectDrawSurface7::GetPrivateData", size, stored);
        return DD::ERR_MOREDATA;
    }
    if data == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    put_u32(ctx, "IDirectDrawSurface7::GetPrivateData", size, stored);
    if !crate::guest::write_bytes(&mut ctx.memory, data, &bytes) {
        crate::guest::bad_pointer("IDirectDrawSurface7::GetPrivateData", data);
        return DD::ERR_INVALIDPARAMS;
    }
    DD::OK
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_FreePrivateData: no entry is DDERR_NOTFOUND; an
/// IUnknown entry's object loses its reference.
pub fn free_private_data(ctx: &mut Context, this: u32, tag: u32) -> DD {
    let (s, _) = surf!("FreePrivateData", this);
    let Some(tag) = guid(ctx, tag) else {
        return DD::ERR_NOTFOUND;
    };
    let Some((unk, bytes)) = s.borrow_mut().private.remove(&tag) else {
        return DD::ERR_NOTFOUND;
    };
    if unk {
        com_call(ctx, crate::ddraw::methods::le32(&bytes), true);
    }
    DD::OK
}

/// Release every private-data object a dying surface held.
pub fn drop_private_data(ctx: &mut Context, entries: Vec<(bool, Vec<u8>)>) {
    for (unk, bytes) in entries {
        if unk && bytes.len() >= 4 {
            com_call(ctx, crate::ddraw::methods::le32(&bytes), true);
        }
    }
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_GetAttachedSurface: the first surface attached
/// (the flip chain's next, then the explicitly attached ones) whose caps include the asked caps
/// (IDirectDrawSurface .. 3, and surfaces of DirectDraw versions before 7, ask with dwCaps
/// only), with a reference added, through the caller's interface; else *surface cleared and
/// DDERR_NOTFOUND.
pub fn get_attached_surface(ctx: &mut Context, this: u32, caps: u32, out: u32) -> DD {
    let (s, iface) = surf!("GetAttachedSurface", this);
    let want: DDSCAPS2 = if iface.desc2() {
        match crate::ddraw::methods::read::<DDSCAPS2>(ctx, caps) {
            Some(mut c) => {
                if s.borrow().dd_version < 7 {
                    (c.dwCaps2, c.dwCaps3, c.dwCaps4) = (0, 0, 0);
                }
                c
            }
            None => return DD::ERR_INVALIDPARAMS,
        }
    } else {
        match get_u32(ctx, caps) {
            Some(c) => DDSCAPS2 {
                dwCaps: DDSCAPS::from_bits_retain(c),
                ..Default::default()
            },
            None => return DD::ERR_INVALIDPARAMS,
        }
    };
    let candidates: Vec<SurfRc> = {
        // Wine's complex_array order: a cube map's other faces, then the next level or buffer
        // (complex_array[0]), then the surfaces attached with AddAttachedSurface.
        let next = complex_next(&s);
        let sb = s.borrow();
        sb.faces
            .iter()
            .cloned()
            .chain(next)
            .chain(sb.explicit.iter().cloned())
            .collect()
    };
    let found = candidates.into_iter().find(|c| {
        let c = c.borrow();
        let have = &c.desc.ddsCaps;
        have.dwCaps.bits() & want.dwCaps.bits() == want.dwCaps.bits()
            && have.dwCaps2 & want.dwCaps2 == want.dwCaps2
    });
    let addr = found.and_then(|f| surface_iface(ctx, &f, iface));
    if let Some(a) = addr {
        surface_addref(a);
    }
    if out != 0 {
        put_u32(
            ctx,
            "IDirectDrawSurface::GetAttachedSurface",
            out,
            addr.unwrap_or(0),
        );
    }
    if addr.is_some() {
        DD::OK
    } else {
        DD::ERR_NOTFOUND
    }
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_EnumAttachedSurfaces: a NULL callback is
/// DDERR_INVALIDPARAMS; each attached surface (the flip chain's next, then the explicitly
/// attached) is passed with a reference added and a copy of its description (in the
/// interface's structure); DDENUMRET_CANCEL (0) stops.
pub fn enum_attached_surfaces(ctx: &mut Context, this: u32, context: u32, callback: u32) -> DD {
    let (s, iface) = surf!("EnumAttachedSurfaces", this);
    if callback == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let list: Vec<SurfRc> = {
        // Wine's complex_array order: a cube map's other faces, then the next level or buffer
        // (complex_array[0]), then the surfaces attached with AddAttachedSurface.
        let next = complex_next(&s);
        let sb = s.borrow();
        sb.faces
            .iter()
            .cloned()
            .chain(next)
            .chain(sb.explicit.iter().cloned())
            .collect()
    };
    for a in list {
        let Some(addr) = surface_iface(ctx, &a, iface) else {
            continue;
        };
        surface_addref(addr);
        let d = a.borrow().desc.clone();
        let bytes: Vec<u8> = if iface.desc2() {
            d.as_bytes().to_vec()
        } else {
            DDSURFACEDESC::from_desc2(&d).as_bytes().to_vec()
        };
        let at = crate::kernel32::lock()
            .process_heap
            .alloc(&mut ctx.memory, bytes.len() as u32);
        crate::guest::write_bytes(&mut ctx.memory, at, &bytes);
        let ret = ctx.call_guest(
            runtime::Cont(Context::enter_func, callback),
            &[addr, at, context],
        );
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, at);
        if ret == 0 {
            break;
        }
    }
    DD::OK
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_EnumOverlayZOrders: a stub, DD_OK.
pub fn enum_overlay_z_orders(this: u32) -> DD {
    let _ = surf!("EnumOverlayZOrders", this);
    crate::faked::faked!(
        "ddraw",
        "IDirectDrawSurface::EnumOverlayZOrders enumerates nothing (as Wine's)"
    );
    DD::OK
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_UpdateOverlayDisplay: DDERR_UNSUPPORTED.
pub fn update_overlay_display(this: u32) -> DD {
    let _ = surf!("UpdateOverlayDisplay", this);
    DD::ERR_UNSUPPORTED
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_UpdateOverlayZOrder: a surface that isn't an
/// overlay is DDERR_NOTAOVERLAYSURFACE, else DD_OK (a stub there).
pub fn update_overlay_z_order(this: u32) -> DD {
    let (s, _) = surf!("UpdateOverlayZOrder", this);
    if !caps_has(&s.borrow(), DDSCAPS::OVERLAY) {
        return DD::ERR_NOTAOVERLAYSURFACE;
    }
    DD::OK
}

/// Wine: dlls/wined3d/texture.c wined3d_texture_get_overlay_position: not an overlay is
/// DDERR_NOTAOVERLAYSURFACE; one not shown gives (0, 0) and DDERR_OVERLAYNOTVISIBLE.
pub fn get_overlay_position(ctx: &mut Context, this: u32, x: u32, y: u32) -> DD {
    let (s, _) = surf!("GetOverlayPosition", this);
    let s = s.borrow();
    if !caps_has(&s, DDSCAPS::OVERLAY) {
        return DD::ERR_NOTAOVERLAYSURFACE;
    }
    let (px, py, hr) = match &s.overlay {
        Some(o) => (o.dst_rect.left, o.dst_rect.top, DD::OK),
        None => (0, 0, DD::ERR_OVERLAYNOTVISIBLE),
    };
    put_u32(ctx, "IDirectDrawSurface::GetOverlayPosition", x, px as u32);
    put_u32(ctx, "IDirectDrawSurface::GetOverlayPosition", y, py as u32);
    hr
}

/// Wine: dlls/wined3d/texture.c wined3d_texture_set_overlay_position: not an overlay is
/// DDERR_NOTAOVERLAYSURFACE; the overlay's destination moves to (x, y), keeping its size.
pub fn set_overlay_position(this: u32, x: i32, y: i32) -> DD {
    let (s, _) = surf!("SetOverlayPosition", this);
    let mut s = s.borrow_mut();
    if !caps_has(&s, DDSCAPS::OVERLAY) {
        return DD::ERR_NOTAOVERLAYSURFACE;
    }
    let mut o = s.overlay.take().unwrap_or_default();
    let (w, h) = (
        o.dst_rect.right.wrapping_sub(o.dst_rect.left),
        o.dst_rect.bottom.wrapping_sub(o.dst_rect.top),
    );
    o.dst_rect = RECT {
        left: x,
        top: y,
        right: x.saturating_add(w),
        bottom: y.saturating_add(h),
    };
    s.overlay = Some(o);
    DD::OK
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_UpdateOverlay and
/// dlls/wined3d/texture.c wined3d_texture_update_overlay: not an overlay is
/// DDERR_NOTAOVERLAYSURFACE, no destination D3DERR_INVALIDCALL; DDOVER_HIDE hides it, otherwise
/// the source and destination rectangles (the surfaces' sizes when NULL) are kept. Overlays
/// aren't shown on the screen here (faked).
pub fn update_overlay(
    ctx: &mut Context,
    this: u32,
    src_rect: u32,
    dst: u32,
    dst_rect: u32,
    flags: u32,
) -> DD {
    const DDOVER_HIDE: u32 = 0x200;
    let (s, _) = surf!("UpdateOverlay", this);
    if !caps_has(&s.borrow(), DDSCAPS::OVERLAY) {
        return DD::ERR_NOTAOVERLAYSURFACE;
    }
    let Some((d, _)) = surface_of(dst) else {
        return DD::ERR_INVALIDPARAMS;
    };
    crate::faked::faked!("ddraw", "overlays are kept but not shown on the screen");
    if flags & DDOVER_HIDE != 0 {
        s.borrow_mut().overlay = None;
        return DD::OK;
    }
    let src = crate::ddraw::ddraw::read_rect(ctx, src_rect)
        .unwrap_or_else(|| RECT::from_size(s.borrow().width, s.borrow().height));
    let dr = crate::ddraw::ddraw::read_rect(ctx, dst_rect)
        .unwrap_or_else(|| RECT::from_size(d.borrow().width, d.borrow().height));
    s.borrow_mut().overlay = Some(crate::ddraw::ddraw::Overlay {
        src_rect: src,
        dst_rect: dr,
    });
    DD::OK
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_SetSurfaceDesc (and ddraw_surface3_'s, through
/// DDSD_to_DDSD2): the program's own memory for a system-memory surface. NULL, or any flags, is
/// DDERR_INVALIDPARAMS; a surface not in system memory, a primary or a managed texture
/// DDERR_INVALIDSURFACETYPE; description flags other than LPSURFACE, PIXELFORMAT, WIDTH,
/// HEIGHT, PITCH and CAPS DDERR_INVALIDPARAMS; no (or a NULL) lpSurface DDERR_INVALIDPARAMS;
/// caps DDERR_INVALIDCAPS; a width needs a pitch, positive and a multiple of 4; a height
/// can't be 0. The surface then uses that memory, size and format.
pub fn set_surface_desc(ctx: &mut Context, this: u32, desc: u32, flags: u32) -> DD {
    let (s, iface) = surf!("SetSurfaceDesc", this);
    if desc == 0 || flags != 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let Some(d) = read_desc_any(ctx, desc, iface.desc2()) else {
        crate::guest::bad_pointer("IDirectDrawSurface::SetSurfaceDesc", desc);
        return DD::ERR_INVALIDPARAMS;
    };
    {
        let sb = s.borrow();
        if !caps_has(&sb, DDSCAPS::SYSTEMMEMORY)
            || caps_has(&sb, DDSCAPS::PRIMARYSURFACE)
            || sb.desc.ddsCaps.dwCaps2 & (DDSCAPS2_TEXTUREMANAGE | DDSCAPS2_D3DTEXTUREMANAGE) != 0
        {
            return DD::ERR_INVALIDSURFACETYPE;
        }
    }
    let allowed =
        DDSD::LPSURFACE | DDSD::PIXELFORMAT | DDSD::WIDTH | DDSD::HEIGHT | DDSD::PITCH | DDSD::CAPS;
    if !allowed.contains(d.dwFlags) {
        return DD::ERR_INVALIDPARAMS;
    }
    if !d.dwFlags.contains(DDSD::LPSURFACE) || d.lpSurface == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    if d.dwFlags.contains(DDSD::CAPS) && d.ddsCaps.dwCaps.bits() != 0 {
        return DD::ERR_INVALIDCAPS;
    }
    let (mut width, mut pitch, mut height) = {
        let sb = s.borrow();
        (
            sb.desc.dwWidth,
            sb.desc.lPitch_dwLinearSize,
            sb.desc.dwHeight,
        )
    };
    if d.dwFlags.contains(DDSD::WIDTH) {
        if !d.dwFlags.contains(DDSD::PITCH) {
            return DD::ERR_INVALIDPARAMS;
        }
        let p = d.lPitch_dwLinearSize as i32;
        if d.dwWidth == 0 || p <= 0 || p & 3 != 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        width = d.dwWidth;
        pitch = d.lPitch_dwLinearSize;
    } else if d.dwFlags.contains(DDSD::PITCH) {
        return DD::ERR_INVALIDPARAMS;
    }
    if d.dwFlags.contains(DDSD::HEIGHT) {
        if d.dwHeight == 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        height = d.dwHeight;
    }
    let mut sb = s.borrow_mut();
    if d.dwFlags.contains(DDSD::PIXELFORMAT) {
        if !crate::ddraw::ddraw::format_supported(&d.ddpfPixelFormat) {
            return DD::ERR_INVALIDPARAMS;
        }
        sb.desc.ddpfPixelFormat = d.ddpfPixelFormat.clone();
        sb.bytes_per_pixel = d.ddpfPixelFormat.dwRGBBitCount.div_ceil(8);
    }
    if !sb.user_memory {
        if let Some(p) = sb.pixels.take() {
            crate::kernel32::lock()
                .process_heap
                .free(&mut ctx.memory, p);
        }
    }
    sb.pixels = Some(d.lpSurface);
    sb.user_memory = true;
    sb.width = width;
    sb.height = height;
    sb.desc.dwWidth = width;
    sb.desc.dwHeight = height;
    sb.desc.lPitch_dwLinearSize = pitch;
    if width.checked_mul(sb.bytes_per_pixel) != Some(pitch) {
        crate::faked::faked!(
            "ddraw",
            "SetSurfaceDesc: a pitch other than the row's bytes is honored by fills and blits only (not by presenting or GetDC)"
        );
    }
    DD::OK
}

/// Wine: dlls/ddraw/surface.c ddraw_surface7_BltBatch: DDERR_UNSUPPORTED (unimplemented there
/// too).
pub fn blt_batch(this: u32) -> DD {
    let _ = surf!("BltBatch", this);
    DD::ERR_UNSUPPORTED
}

/// The clip rectangles a blit to `dst` within `rect` covers, or Ok(None) without a clipper.
/// Wine: dlls/ddraw/surface.c ddraw_surface_blt_clipped (the clipper's list within the
/// destination rectangle, GetClipList's errors passed on).
fn clip_rects(ctx: &mut Context, dst: &SurfRc, rect: RECT) -> Result<Option<Vec<RECT>>, DD> {
    let Some(clipper) = dst.borrow().clipper else {
        return Ok(None);
    };
    let region = crate::ddraw::clipper::clip_region(ctx, clipper)?;
    let r = region.combine(&Region::from_rect(rect), crate::region::RgnOp::And);
    Ok(Some(r.rects))
}

/// IDirectDrawSurface*::Blt. Wine: dlls/ddraw/surface.c ddraw_surface1_Blt (the others call
/// it), ddraw_surface_blt_clipped and wined3d's blit checks.
pub fn blt(
    ctx: &mut Context,
    this: u32,
    dst_rect: u32,
    src: u32,
    src_rect: u32,
    flags: u32,
    fx: u32,
) -> DD {
    const DDBLT_COLORFILL: u32 = 0x400;
    const DDBLT_DDFX: u32 = 0x800;
    const DDBLT_DDROPS: u32 = 0x1000;
    const DDBLT_KEYDEST: u32 = 0x2000;
    const DDBLT_KEYDESTOVERRIDE: u32 = 0x4000;
    const DDBLT_KEYSRC: u32 = 0x8000;
    const DDBLT_KEYSRCOVERRIDE: u32 = 0x10000;
    const DDBLT_ROP: u32 = 0x20000;
    const DDBLT_DEPTHFILL: u32 = 0x0200_0000;
    const SRCCOPY: u32 = 0x00cc_0020;
    const BLACKNESS: u32 = 0x0000_0042;
    const WHITENESS: u32 = 0x00ff_0062;
    let (dst, _) = surf!("Blt", this);
    let src_s = if src != 0 {
        match surface_of(src) {
            Some((s, _)) => Some(s),
            None => return DD::ERR_INVALIDPARAMS,
        }
    } else {
        None
    };
    // DDBLTFX: dwSize, dwDDFX (4), dwROP (8), dwDDROP (12), ..., dwFillColor (80),
    // ddckDestColorkey (84), ddckSrcColorkey (92).
    let fx_word = |ctx: &Context, off: u32| {
        if fx != 0 {
            get_u32(ctx, fx.wrapping_add(off))
        } else {
            None
        }
    };
    let mut flags = flags;
    if flags & DDBLT_KEYSRCOVERRIDE != 0 && (fx == 0 || flags & DDBLT_KEYSRC != 0) {
        return DD::ERR_INVALIDPARAMS;
    }
    if flags & DDBLT_KEYDESTOVERRIDE != 0 && (fx == 0 || flags & DDBLT_KEYDEST != 0) {
        return DD::ERR_INVALIDPARAMS;
    }
    if flags & DDBLT_DDROPS != 0 {
        return DD::ERR_NORASTEROPHW;
    }
    let mut fill = fx_word(ctx, 80).unwrap_or(0);
    if flags & (DDBLT_COLORFILL | DDBLT_DEPTHFILL) != 0 {
        if flags & DDBLT_ROP != 0 || src_s.is_some() || fx == 0 {
            return DD::ERR_INVALIDPARAMS;
        }
        if flags & (DDBLT_COLORFILL | DDBLT_DEPTHFILL) == DDBLT_COLORFILL | DDBLT_DEPTHFILL {
            flags &= !DDBLT_DEPTHFILL;
        }
        let zbuffer = caps_has(&dst.borrow(), DDSCAPS::ZBUFFER);
        if zbuffer && flags & DDBLT_COLORFILL != 0 || !zbuffer && flags & DDBLT_DEPTHFILL != 0 {
            return DD::ERR_INVALIDPARAMS;
        }
    }
    if flags & DDBLT_ROP != 0 {
        let Some(rop) = fx_word(ctx, 8) else {
            return DD::ERR_INVALIDPARAMS;
        };
        if let (Some(s), Some(r)) = (&src_s, crate::ddraw::ddraw::read_rect(ctx, src_rect)) {
            let s = s.borrow();
            if (r.left as u32) >= r.right as u32
                || r.right as u32 > s.width
                || (r.top as u32) >= r.bottom as u32
                || r.bottom as u32 > s.height
            {
                return DD::ERR_INVALIDRECT;
            }
        }
        flags &= !DDBLT_ROP;
        match rop {
            SRCCOPY => {}
            WHITENESS | BLACKNESS => {
                fill = if rop == WHITENESS { 0xffff_ffff } else { 0 };
                flags |= DDBLT_COLORFILL;
            }
            _ => return DD::ERR_NORASTEROPHW,
        }
    }
    if flags & (DDBLT_COLORFILL | DDBLT_DEPTHFILL) == 0 && src_s.is_none() {
        return DD::ERR_INVALIDPARAMS;
    }
    if flags & DDBLT_KEYSRC != 0
        && !src_s
            .as_ref()
            .is_some_and(|s| s.borrow().desc.dwFlags.contains(DDSD::CKSRCBLT))
    {
        return DD::ERR_INVALIDPARAMS;
    }
    if flags & DDBLT_KEYDEST != 0 && !dst.borrow().desc.dwFlags.contains(DDSD::CKDESTBLT) {
        return DD::ERR_INVALIDPARAMS;
    }
    let (dw, dh) = {
        let d = dst.borrow();
        (d.width, d.height)
    };
    let drect = match crate::ddraw::ddraw::read_rect(ctx, dst_rect) {
        Some(r) => r,
        None if dst_rect != 0 => return DD::ERR_INVALIDPARAMS,
        None => RECT::from_size(dw, dh),
    };
    if drect.left >= drect.right || drect.top >= drect.bottom {
        return DD::ERR_INVALIDRECT;
    }
    let srect = match &src_s {
        Some(s) => {
            let r = match crate::ddraw::ddraw::read_rect(ctx, src_rect) {
                Some(r) => r,
                None if src_rect != 0 => return DD::ERR_INVALIDPARAMS,
                None => RECT::from_size(s.borrow().width, s.borrow().height),
            };
            if r.left >= r.right || r.top >= r.bottom {
                return DD::ERR_INVALIDRECT;
            }
            Some(r)
        }
        None => None,
    };
    // wined3d_resource_check_box_dimensions: rectangles must lie in their surfaces.
    let inside = |r: &RECT, w: u32, h: u32| {
        r.left >= 0 && r.top >= 0 && r.right as u32 <= w && r.bottom as u32 <= h
    };
    if !inside(&drect, dw, dh) {
        return DD::ERR_INVALIDRECT;
    }
    if let (Some(s), Some(r)) = (&src_s, &srect) {
        let (w, h) = (s.borrow().width, s.borrow().height);
        if !inside(r, w, h) {
            return DD::ERR_INVALIDRECT;
        }
    }
    if dst.borrow().locked || src_s.as_ref().is_some_and(|s| s.borrow().locked) {
        return DD::ERR_SURFACEBUSY;
    }
    let src_key = if flags & DDBLT_KEYSRCOVERRIDE != 0 {
        fx_word(ctx, 92).map(|low| crate::ddraw::ddraw::ColorKey {
            low,
            high: fx_word(ctx, 96).unwrap_or(low),
        })
    } else if flags & DDBLT_KEYSRC != 0 {
        src_s.as_ref().and_then(|s| s.borrow().src_color_key)
    } else {
        None
    };
    let dst_key = if flags & DDBLT_KEYDESTOVERRIDE != 0 {
        fx_word(ctx, 84).map(|low| crate::ddraw::ddraw::ColorKey {
            low,
            high: fx_word(ctx, 88).unwrap_or(low),
        })
    } else if flags & DDBLT_KEYDEST != 0 {
        dst.borrow().dst_color_key
    } else {
        None
    };
    let ddfx = if flags & DDBLT_DDFX != 0 {
        fx_word(ctx, 4).unwrap_or(0)
    } else {
        0
    };
    let clip = match clip_rects(ctx, &dst, drect) {
        Ok(c) => c,
        Err(e) => return e,
    };
    let pieces = clip.unwrap_or_else(|| vec![drect]);
    for piece in pieces {
        if flags & DDBLT_COLORFILL != 0 {
            fill_rect(ctx, &dst, piece, fill);
            continue;
        }
        if flags & DDBLT_DEPTHFILL != 0 {
            continue;
        }
        let (Some(s), Some(sr)) = (&src_s, &srect) else {
            continue;
        };
        // The source part this piece of the destination shows (Wine scales by the rectangles'
        // ratio, truncating).
        let span = |a: i32, b: i32| b.wrapping_sub(a) as f32;
        let sx = span(sr.left, sr.right) / span(drect.left, drect.right);
        let sy = span(sr.top, sr.bottom) / span(drect.top, drect.bottom);
        let sub = RECT {
            left: sr
                .left
                .saturating_add((span(drect.left, piece.left) * sx) as i32),
            top: sr
                .top
                .saturating_add((span(drect.top, piece.top) * sy) as i32),
            right: sr
                .right
                .saturating_sub((span(piece.right, drect.right) * sx) as i32),
            bottom: sr
                .bottom
                .saturating_sub((span(piece.bottom, drect.bottom) * sy) as i32),
        };
        if let Err(e) = stretch(ctx, s, sub, &dst, piece, src_key, dst_key, ddfx) {
            return e;
        }
    }
    dst.borrow_mut().present(&mut ctx.memory);
    DD::OK
}

/// IDirectDrawSurface*::BltFast. Wine: dlls/ddraw/surface.c ddraw_surface7_BltFast: the
/// source rectangle (the whole source when NULL) placed at (x, y) must fit in the destination
/// (DDERR_INVALIDRECT); a destination with a clipper is DDERR_BLTFASTCANTCLIP; the source
/// and destination color keys apply with DDBLTFAST_SRCCOLORKEY and DESTCOLORKEY.
pub fn blt_fast(
    ctx: &mut Context,
    this: u32,
    x: u32,
    y: u32,
    src: u32,
    src_rect: u32,
    trans: u32,
) -> DD {
    const DDBLTFAST_SRCCOLORKEY: u32 = 1;
    const DDBLTFAST_DESTCOLORKEY: u32 = 2;
    let (dst, _) = surf!("BltFast", this);
    let Some((s, _)) = surface_of(src) else {
        return DD::ERR_INVALIDPARAMS;
    };
    let (dw, dh) = (dst.borrow().width, dst.borrow().height);
    let sr = match crate::ddraw::ddraw::read_rect(ctx, src_rect) {
        Some(r) => r,
        None if src_rect != 0 => return DD::ERR_INVALIDPARAMS,
        None => RECT::from_size(s.borrow().width, s.borrow().height),
    };
    // A guest RECT: wrapping, so a reversed or huge one is a large width and INVALIDRECT.
    let (sw, sh) = (
        sr.right.wrapping_sub(sr.left) as u32,
        sr.bottom.wrapping_sub(sr.top) as u32,
    );
    if sw > dw || x > dw.saturating_sub(sw) || sh > dh || y > dh.saturating_sub(sh) {
        return DD::ERR_INVALIDRECT;
    }
    if dst.borrow().clipper.is_some() {
        return DD::ERR_BLTFASTCANTCLIP;
    }
    let dr = RECT {
        left: x as i32,
        top: y as i32,
        right: x.saturating_add(sw) as i32,
        bottom: y.saturating_add(sh) as i32,
    };
    if sr.left < 0
        || sr.top < 0
        || sr.left >= sr.right
        || sr.top >= sr.bottom
        || sr.right as u32 > s.borrow().width
        || sr.bottom as u32 > s.borrow().height
    {
        return DD::ERR_INVALIDRECT;
    }
    if dst.borrow().locked || s.borrow().locked {
        return DD::ERR_SURFACEBUSY;
    }
    let src_key = if trans & DDBLTFAST_SRCCOLORKEY != 0 {
        s.borrow().src_color_key
    } else {
        None
    };
    let dst_key = if trans & DDBLTFAST_DESTCOLORKEY != 0 {
        dst.borrow().dst_color_key
    } else {
        None
    };
    if let Err(e) = stretch(ctx, &s, sr, &dst, dr, src_key, dst_key, 0) {
        return e;
    }
    dst.borrow_mut().present(&mut ctx.memory);
    DD::OK
}

/// Read pixel `i` (bpp bytes) of a row.
fn px(row: &[u8], i: usize, bpp: usize) -> u32 {
    let mut b = [0u8; 4];
    let at = i.saturating_mul(bpp);
    let pixel = row.get(at..at.saturating_add(bpp)).unwrap_or_default();
    for (d, s) in b.iter_mut().zip(pixel) {
        *d = *s;
    }
    u32::from_le_bytes(b)
}

/// A colour fill of `rect` with the raw pixel value `color`. Wine: dlls/ddraw/surface.c
/// ddraw_surface_clear (the fill colour is in the surface's format).
fn fill_rect(ctx: &mut Context, dst: &SurfRc, rect: RECT, color: u32) {
    let mut d = dst.borrow_mut();
    let bpp = d.bytes_per_pixel as usize;
    let r = rect.clip_to_size(d.width, d.height);
    if r.left >= r.right || r.top >= r.bottom {
        return;
    }
    let base = d.lock(&mut ctx.memory);
    let stride = d.stride() as usize;
    let color = color.to_le_bytes();
    let row: Vec<u8> = color
        .iter()
        .take(bpp)
        .copied()
        .cycle()
        .take((r.right.wrapping_sub(r.left) as usize).saturating_mul(bpp))
        .collect();
    for y in r.top..r.bottom {
        let at = (base as usize)
            .wrapping_add((y as usize).wrapping_mul(stride))
            .wrapping_add((r.left as usize).wrapping_mul(bpp));
        if !crate::guest::write_bytes(&mut ctx.memory, at as u32, &row) {
            return;
        }
    }
}

/// Copy `sr` of `src` to `dr` of `dst`, scaling by nearest pixel (Wine's ddraw blits filter
/// with WINED3D_TEXF_POINT for BltFast and linear for Blt; a stretched Blt here samples the
/// nearest pixel, faked), with the source key (pixels in its range aren't copied), the
/// destination key (only pixels in its range are written) and DDBLTFX_MIRRORLEFTRIGHT /
/// MIRRORUPDOWN. Both surfaces must have the same format (wined3d converts; DDERR_UNSUPPORTED
/// here, faked).
#[allow(clippy::too_many_arguments)]
fn stretch(
    ctx: &mut Context,
    src: &SurfRc,
    sr: RECT,
    dst: &SurfRc,
    dr: RECT,
    src_key: Option<crate::ddraw::ddraw::ColorKey>,
    dst_key: Option<crate::ddraw::ddraw::ColorKey>,
    ddfx: u32,
) -> Result<(), DD> {
    const DDBLTFX_MIRRORLEFTRIGHT: u32 = 0x2;
    const DDBLTFX_MIRRORUPDOWN: u32 = 0x4;
    let (sw, sh) = (
        sr.right.wrapping_sub(sr.left),
        sr.bottom.wrapping_sub(sr.top),
    );
    let (dw, dh) = (
        dr.right.wrapping_sub(dr.left),
        dr.bottom.wrapping_sub(dr.top),
    );
    if sw <= 0 || sh <= 0 || dw <= 0 || dh <= 0 {
        return Ok(());
    }
    // All four are positive from here: as usize, and every offset below wraps or saturates (a
    // bad one fails the guest memory lookup instead).
    let (sw, sh, dw, dh) = (sw as usize, sh as usize, dw as usize, dh as usize);
    let (src_bytes, bpp, src_fmt) = {
        let mut s = src.borrow_mut();
        let bpp = s.bytes_per_pixel as usize;
        let base = s.lock(&mut ctx.memory);
        let stride = s.stride() as usize;
        let mut rows = Vec::with_capacity(sw.saturating_mul(sh).saturating_mul(bpp));
        for y in sr.top..sr.bottom {
            let at = (base as usize)
                .wrapping_add((y as usize).wrapping_mul(stride))
                .wrapping_add((sr.left as usize).wrapping_mul(bpp));
            let Some(b) = crate::guest::bytes(&ctx.memory, at as u32, sw.saturating_mul(bpp))
            else {
                return Ok(());
            };
            rows.extend_from_slice(b);
        }
        (rows, bpp, s.desc.ddpfPixelFormat.clone())
    };
    let mut d = dst.borrow_mut();
    if d.bytes_per_pixel as usize != bpp
        || d.desc.ddpfPixelFormat.dwRBitMask != src_fmt.dwRBitMask
        || d.desc.ddpfPixelFormat.dwGBitMask != src_fmt.dwGBitMask
    {
        crate::faked::faked!(
            "ddraw",
            "Blt between surfaces of different pixel formats isn't converted (DDERR_UNSUPPORTED)"
        );
        return Err(DD::ERR_UNSUPPORTED);
    }
    if (sw, sh) != (dw, dh) {
        crate::faked::faked!(
            "ddraw",
            "a stretching Blt samples the nearest pixel (Wine filters linearly)"
        );
    }
    let base = d.lock(&mut ctx.memory) as usize;
    let stride = d.stride() as usize;
    let src_row_bytes = sw.saturating_mul(bpp);
    for y in 0..dh {
        let mut sy = y.saturating_mul(sh).checked_div(dh).unwrap_or(0);
        if ddfx & DDBLTFX_MIRRORUPDOWN != 0 {
            sy = sh.saturating_sub(1).saturating_sub(sy);
        }
        let row_at = sy.saturating_mul(src_row_bytes);
        let Some(srow) = src_bytes.get(row_at..row_at.saturating_add(src_row_bytes)) else {
            continue;
        };
        let at = base
            .wrapping_add((dr.top as usize).wrapping_add(y).wrapping_mul(stride))
            .wrapping_add((dr.left as usize).wrapping_mul(bpp));
        let Some(drow) =
            crate::guest::bytes_mut(&mut ctx.memory, at as u32, dw.saturating_mul(bpp))
        else {
            continue;
        };
        for x in 0..dw {
            let mut sx = x.saturating_mul(sw).checked_div(dw).unwrap_or(0);
            if ddfx & DDBLTFX_MIRRORLEFTRIGHT != 0 {
                sx = sw.saturating_sub(1).saturating_sub(sx);
            }
            let v = px(srow, sx, bpp);
            if src_key.is_some_and(|k| k.matches(v)) {
                continue;
            }
            if let Some(k) = dst_key {
                if !k.matches(px(drow, x, bpp)) {
                    continue;
                }
            }
            let at = x.saturating_mul(bpp);
            if let Some(to) = drow.get_mut(at..at.saturating_add(bpp)) {
                for (d, s) in to.iter_mut().zip(v.to_le_bytes()) {
                    *d = s;
                }
            }
        }
    }
    Ok(())
}

/// IDirectDrawSurface*::Flip. Wine: dlls/ddraw/surface.c ddraw_surface1_Flip: the surface itself
/// as the target, or one that isn't a flippable front buffer (DDSCAPS_FLIP with FRONTBUFFER or
/// OVERLAY), is DDERR_NOTFLIPPABLE; a primary outside exclusive mode DDERR_NOEXCLUSIVEMODE; a
/// target not in the chain DDERR_NOTFLIPPABLE. The chain's pixels rotate (the front buffer
/// gets the back buffer's), and a primary is shown. The flags (wait, interval) are ignored, as
/// Wine's.
pub fn flip(ctx: &mut Context, this: u32, target: u32) -> DD {
    let (s, _) = surf!("Flip", this);
    if target != 0 && surface_of(target).is_some_and(|(t, _)| Rc::ptr_eq(&t, &s)) {
        return DD::ERR_NOTFLIPPABLE;
    }
    {
        let sb = s.borrow();
        if !caps_has(&sb, DDSCAPS::FRONTBUFFER | DDSCAPS::OVERLAY) || !caps_has(&sb, DDSCAPS::FLIP)
        {
            return DD::ERR_NOTFLIPPABLE;
        }
        if caps_has(&sb, DDSCAPS::PRIMARYSURFACE) {
            let coop = state()
                .ddraw
                .borrow()
                .as_ref()
                .map_or(0, |dd| dd.cooperative_level);
            if coop & crate::ddraw::methods::DDSCL_EXCLUSIVE == 0 {
                return DD::ERR_NOEXCLUSIVEMODE;
            }
        }
    }
    // The chain: front, back, ... (each surface's complex next, made by CreateSurface or by
    // AddAttachedSurface).
    let mut chain = vec![s.clone()];
    loop {
        let next = chain.last().and_then(complex_next);
        match next {
            Some(n) if !chain.iter().any(|c| Rc::ptr_eq(c, &n)) => chain.push(n),
            _ => break,
        }
    }
    if chain.len() < 2 {
        return DD::ERR_NOTFLIPPABLE;
    }
    let stop = if target != 0 {
        let Some((t, _)) = surface_of(target) else {
            return DD::ERR_NOTFLIPPABLE;
        };
        match chain.iter().position(|c| Rc::ptr_eq(c, &t)) {
            Some(i) => i,
            None => return DD::ERR_NOTFLIPPABLE,
        }
    } else {
        chain.len().saturating_sub(1)
    };
    if target != 0 {
        // An override swaps the front buffer's pixels with that surface's only (Wine: the
        // src_impl branch, one ddraw_texture_rename_to each way).
        if let (Some(front), Some(other)) = (chain.first(), chain.get(stop)) {
            let (a, b) = (front.borrow().pixels, other.borrow().pixels);
            front.borrow_mut().pixels = b;
            other.borrow_mut().pixels = a;
        }
    } else {
        // Rotate the pixels: front <- chain[1] <- ... <- chain[stop] <- old front (Wine's
        // ddraw_texture_rename_to walk around the ring).
        let ring = chain.get(..=stop).unwrap_or(&chain);
        let pixels: Vec<Option<u32>> = ring.iter().map(|c| c.borrow().pixels).collect();
        for (c, p) in ring.iter().zip(pixels.iter().cycle().skip(1)) {
            c.borrow_mut().pixels = *p;
        }
    }
    s.borrow_mut().present(&mut ctx.memory);
    // A frame flip is the one thing a game does every frame no matter what it's doing, so it's
    // where the audio mixer is fed.
    crate::dsound::pump(ctx);
    DD::OK
}

// provenance: wine-port dlls/ddraw/surface.c ddraw_surface4_AddAttachedSurface (LGPL-2.1-or-later)
/// IDirectDrawSurface*::AddAttachedSurface. Wine: dlls/ddraw/surface.c
/// ddraw_surface7_AddAttachedSurface (IDirectDrawSurface7 attaches only Z buffers),
/// ddraw_surface4_AddAttachedSurface's rules (two primary or offscreen plain surfaces of the
/// same size, a Z buffer on a primary or 3D device surface, or an IDirectDraw surface a flip
/// chain can take) and ddraw_surface_attach_surface (itself is DDERR_CANNOTATTACHSURFACE, an
/// attached one DDERR_SURFACEALREADYATTACHED; a flip attachment joins the ring). An attached
/// surface is held by a reference.
pub fn add_attached_surface(ctx: &mut Context, this: u32, attach: u32) -> DD {
    let (s, iface) = surf!("AddAttachedSurface", this);
    let Some((a, _)) = surface_of(attach) else {
        return DD::ERR_INVALIDPARAMS;
    };
    if iface == SurfIface::V7 && !caps_has(&a.borrow(), DDSCAPS::ZBUFFER) {
        return DD::ERR_CANNOTATTACHSURFACE;
    }
    let pos = DDSCAPS::PRIMARYSURFACE | DDSCAPS::OFFSCREENPLAIN;
    {
        let (sb, ab) = (s.borrow(), a.borrow());
        // Wine: ddraw_surface4_AddAttachedSurface (and 1-3, which call it) takes same-sized
        // primary or offscreen-plain pairs, a Z buffer on a primary or 3D device surface, or a
        // flip-chain attachment to a version-1 surface; ddraw_surface7_AddAttachedSurface any
        // Z buffer (checked above).
        if iface != SurfIface::V7 {
            if caps_has(&sb, pos) && caps_has(&ab, pos) {
                if (sb.width, sb.height) != (ab.width, ab.height) {
                    return DD::ERR_CANNOTATTACHSURFACE;
                }
            } else if (!caps_has(&sb, DDSCAPS::PRIMARYSURFACE | DDSCAPS::_3DDEVICE)
                || !caps_has(&ab, DDSCAPS::ZBUFFER))
                && !(sb.dd_version == 1
                    && !caps_has(&sb, DDSCAPS::ZBUFFER | DDSCAPS::TEXTURE | DDSCAPS::OVERLAY)
                    && attachable_for_flip(&ab))
            {
                return DD::ERR_CANNOTATTACHSURFACE;
            }
        }
    }
    // Wine: ddraw_surface_attach_surface.
    if Rc::ptr_eq(&s, &a) {
        return DD::ERR_CANNOTATTACHSURFACE;
    }
    if attachable_for_flip(&a.borrow()) {
        let r = attach_for_flip(&s, &a);
        if r == DD::OK {
            surface_addref(attach);
            a.borrow_mut().attached_by = Some(attach);
        }
        return r;
    }
    let (sb, ab) = (s.borrow(), a.borrow());
    if ab.primary.is_some()
        || sb.explicit.iter().any(|e| Rc::ptr_eq(e, &a))
        || sb.attached.as_ref().is_some_and(|e| Rc::ptr_eq(e, &a))
    {
        return DD::ERR_SURFACEALREADYATTACHED;
    }
    drop((sb, ab));
    surface_addref(attach);
    a.borrow_mut().primary = Some(s.clone());
    a.borrow_mut().attached_by = Some(attach);
    s.borrow_mut().explicit.push(a.clone());
    let _ = ctx;
    DD::OK
}

// provenance: wine-port dlls/ddraw/surface.c surface_attachable_for_flip (LGPL-2.1-or-later)
/// Wine: dlls/ddraw/surface.c surface_attachable_for_flip: a surface made through IDirectDraw
/// (version 1), not part of another's complex structure, and not a Z buffer, texture or overlay.
fn attachable_for_flip(x: &Surface) -> bool {
    x.dd_version == 1
        && x.primary.is_none()
        && !caps_has(x, DDSCAPS::ZBUFFER | DDSCAPS::TEXTURE | DDSCAPS::OVERLAY)
}

// provenance: wine-informed dlls/ddraw/surface.c complex_array[0] (LGPL-2.1-or-later)
/// The surface after `x` in its flip ring: Wine's complex_array[0], one link whether the chain
/// was made by CreateSurface (`attached`, the last back buffer's `ring_root`) or by
/// AddAttachedSurface (`flip_next`, which takes precedence where it was spliced in).
pub(crate) fn complex_next(x: &SurfRc) -> Option<SurfRc> {
    let b = x.borrow();
    b.flip_next
        .as_ref()
        .and_then(|w| w.upgrade())
        .or_else(|| b.attached.clone())
        .or_else(|| b.ring_root.as_ref().and_then(|w| w.upgrade()))
}

// provenance: wine-informed dlls/ddraw/surface.c ddraw_surface_attach_surface (LGPL-2.1-or-later)
/// Make `next` the surface after `s`: through `flip_next` unless that is what `s`'s own
/// CreateSurface link already gives.
fn set_complex_next(s: &SurfRc, next: Option<&SurfRc>) {
    let own = {
        let b = s.borrow();
        b.attached
            .clone()
            .or_else(|| b.ring_root.as_ref().and_then(|w| w.upgrade()))
    };
    let link = match (next, own) {
        (Some(n), Some(o)) if Rc::ptr_eq(n, &o) => None,
        (n, _) => n.map(Rc::downgrade),
    };
    s.borrow_mut().flip_next = link;
}

// provenance: wine-port dlls/ddraw/surface.c ddraw_surface_attach_surface (LGPL-2.1-or-later)
/// Wine: dlls/ddraw/surface.c ddraw_surface_attach_surface's flip branch: `a` joins `s`'s flip
/// chain (a new two-surface ring when `s` has none): it gains DDSCAPS_FLIP, and the first
/// attachment makes `s` the front buffer (unless it is a back buffer) and `a` the other.
fn attach_for_flip(s: &SurfRc, a: &SurfRc) -> DD {
    {
        let (sb, ab) = (s.borrow(), a.borrow());
        if caps_has(&sb, DDSCAPS::PRIMARYSURFACE) {
            // Wine tests the cooperative level against the DDERR_NOEXCLUSIVEMODE value itself
            // (`cooperative_level & DDERR_NOEXCLUSIVEMODE`), as here.
            let coop = crate::ddraw::state()
                .ddraw
                .borrow()
                .as_ref()
                .map_or(0, |d| d.cooperative_level);
            if coop & DD::ERR_NOEXCLUSIVEMODE as u32 == 0 {
                return DD::ERR_NOEXCLUSIVEMODE;
            }
        }
        drop((sb, ab));
        if complex_next(s).is_some_and(|n| Rc::ptr_eq(&n, a)) {
            return DD::ERR_SURFACEALREADYATTACHED;
        }
        let (sb, ab) = (s.borrow(), a.borrow());
        let (pa, pb) = (&ab.desc.ddpfPixelFormat, &sb.desc.ddpfPixelFormat);
        let same_format = (
            pa.dwFlags,
            pa.dwRGBBitCount,
            pa.dwRBitMask,
            pa.dwGBitMask,
            pa.dwBBitMask,
        ) == (
            pb.dwFlags,
            pb.dwRGBBitCount,
            pb.dwRBitMask,
            pb.dwGBitMask,
            pb.dwBBitMask,
        );
        let a_linked = ab.flip_next.is_some() || ab.attached.is_some() || ab.ring_root.is_some();
        if a_linked
            || (ab.desc.dwWidth, ab.desc.dwHeight) != (sb.desc.dwWidth, sb.desc.dwHeight)
            || !same_format
        {
            return DD::ERR_CANNOTATTACHSURFACE;
        }
    }
    {
        let mut ab = a.borrow_mut();
        ab.saved_caps = ab.desc.ddsCaps.dwCaps.difference(DDSCAPS::FRONTBUFFER);
        ab.flip_chain_start = false;
        ab.desc.ddsCaps.dwCaps.insert(DDSCAPS::FLIP);
    }
    match complex_next(s) {
        None => {
            let mut sb = s.borrow_mut();
            let mut ab = a.borrow_mut();
            sb.flip_chain_start = true;
            sb.flip_next = Some(Rc::downgrade(a));
            ab.flip_next = Some(Rc::downgrade(s));
            sb.saved_caps = sb.desc.ddsCaps.dwCaps.difference(DDSCAPS::FRONTBUFFER);
            sb.desc.ddsCaps.dwCaps.insert(DDSCAPS::FLIP);
            if !caps_has(&sb, DDSCAPS::FRONTBUFFER | DDSCAPS::BACKBUFFER) {
                sb.desc.ddsCaps.dwCaps.insert(DDSCAPS::FRONTBUFFER);
            }
            if caps_has(&sb, DDSCAPS::BACKBUFFER) {
                ab.desc.ddsCaps.dwCaps.insert(DDSCAPS::FRONTBUFFER);
            } else {
                ab.desc.ddsCaps.dwCaps.insert(DDSCAPS::BACKBUFFER);
            }
        }
        // Wine's else arm: `a` goes in right after `s`, in whichever chain `s` is.
        Some(next) => {
            a.borrow_mut().flip_next = Some(Rc::downgrade(&next));
            set_complex_next(s, Some(a));
        }
    }
    update_backbuffer_count(s, true);
    DD::OK
}

// provenance: wine-port dlls/ddraw/surface.c surface_update_backbuffer_count (LGPL-2.1-or-later)
/// Wine: dlls/ddraw/surface.c surface_update_backbuffer_count: the first surface around the
/// ring (from `s`) not implicit and with DDSD_BACKBUFFERCOUNT counts one more or one fewer.
fn update_backbuffer_count(s: &SurfRc, inc: bool) {
    let mut cur = s.clone();
    loop {
        {
            let mut c = cur.borrow_mut();
            if c.primary.is_none() && c.desc.dwFlags.contains(DDSD::BACKBUFFERCOUNT) {
                c.desc.dwBackBufferCount_dwDepth = if inc {
                    c.desc.dwBackBufferCount_dwDepth.wrapping_add(1)
                } else {
                    c.desc.dwBackBufferCount_dwDepth.wrapping_sub(1)
                };
                return;
            }
        }
        match complex_next(&cur) {
            Some(n) if !Rc::ptr_eq(&n, s) => cur = n,
            _ => return,
        }
    }
}

// provenance: wine-port dlls/ddraw/surface.c ddraw_surface_delete_attached_surface (LGPL-2.1-or-later)
/// Wine: dlls/ddraw/surface.c ddraw_surface_delete_attached_surface's flip branch.
pub(crate) fn detach_from_flip(ctx: &mut Context, s: &SurfRc, a: &SurfRc) -> DD {
    if s.borrow().dd_version != 1 || !complex_next(s).is_some_and(|n| Rc::ptr_eq(&n, a)) {
        return DD::ERR_SURFACENOTATTACHED;
    }
    if a.borrow().flip_chain_start || a.borrow().primary.is_some() {
        return DD::ERR_CANNOTDETACHSURFACE;
    }
    update_backbuffer_count(s, false);
    let next = complex_next(a);
    match next {
        Some(n) if Rc::ptr_eq(&n, s) => {
            let mut sb = s.borrow_mut();
            sb.flip_chain_start = false;
            sb.flip_next = None;
            sb.desc.ddsCaps.dwCaps = sb.saved_caps;
        }
        Some(n) => {
            set_complex_next(s, Some(&n));
            let a_front = caps_has(&a.borrow(), DDSCAPS::FRONTBUFFER);
            let mut nb = n.borrow_mut();
            nb.desc
                .ddsCaps
                .dwCaps
                .remove(DDSCAPS::FRONTBUFFER | DDSCAPS::BACKBUFFER);
            if a_front {
                s.borrow_mut()
                    .desc
                    .ddsCaps
                    .dwCaps
                    .insert(DDSCAPS::BACKBUFFER);
                nb.desc.ddsCaps.dwCaps.insert(DDSCAPS::FRONTBUFFER);
            } else {
                nb.desc.ddsCaps.dwCaps.insert(DDSCAPS::BACKBUFFER);
            }
        }
        None => set_complex_next(s, None),
    }
    let by = {
        let mut ab = a.borrow_mut();
        ab.desc.ddsCaps.dwCaps = ab.saved_caps;
        ab.flip_next = None;
        ab.attached_by.take()
    };
    if let Some(by) = by {
        crate::ddraw::ddraw::release_surface(ctx, by);
    }
    DD::OK
}

/// IDirectDrawSurface*::DeleteAttachedSurface. Wine: dlls/ddraw/surface.c
/// ddraw_surface_delete_attached_surface: NULL is DDERR_CANNOTDETACHSURFACE; a surface a flip
/// chain can take goes the flip branch (not this one's next: DDERR_SURFACENOTATTACHED, as the
/// probe recorded under Wine 12); any other not attached to this one is
/// DDERR_CANNOTDETACHSURFACE, one attached through another interface DDERR_SURFACENOTATTACHED.
/// Detached, it loses the reference the attachment held.
pub fn delete_attached_surface(ctx: &mut Context, this: u32, attach: u32) -> DD {
    let (s, _) = surf!("DeleteAttachedSurface", this);
    let Some((a, _)) = surface_of(attach) else {
        return DD::ERR_CANNOTDETACHSURFACE;
    };
    if attachable_for_flip(&a.borrow()) {
        return detach_from_flip(ctx, &s, &a);
    }
    let pos = s.borrow().explicit.iter().position(|e| Rc::ptr_eq(e, &a));
    // Wine: `attachment->first_attached != surface`: DDERR_CANNOTDETACHSURFACE.
    let Some(pos) = pos else {
        return DD::ERR_CANNOTDETACHSURFACE;
    };
    if a.borrow().attached_by != Some(attach) {
        return DD::ERR_SURFACENOTATTACHED;
    }
    s.borrow_mut().explicit.remove(pos);
    a.borrow_mut().primary = None;
    a.borrow_mut().attached_by = None;
    crate::ddraw::ddraw::release_surface(ctx, attach);
    DD::OK
}

/// IDirectDrawGammaControl::GetGammaRamp. Wine: dlls/ddraw/surface.c
/// ddraw_gamma_control_GetGammaRamp: NULL is DDERR_INVALIDPARAMS; a primary's ramp is the
/// device's (the identity until SetGammaRamp), another surface's isn't written (an ERR there).
pub fn get_gamma_ramp(ctx: &mut Context, this: u32, ramp: u32) -> DD {
    let (s, _) = surf!("GetGammaRamp", this);
    if ramp == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    let s = s.borrow();
    if !caps_has(&s, DDSCAPS::PRIMARYSURFACE) {
        return DD::OK;
    }
    let words: Vec<u16> = match &s.gamma {
        Some(g) => g.clone(),
        None => (0..3)
            .flat_map(|_| (0..=255u8).map(|v| u16::from_le_bytes([v, v])))
            .collect(),
    };
    if !crate::guest::write_bytes(&mut ctx.memory, ramp, words.as_bytes()) {
        crate::guest::bad_pointer("IDirectDrawGammaControl::GetGammaRamp", ramp);
        return DD::ERR_INVALIDPARAMS;
    }
    DD::OK
}

/// IDirectDrawGammaControl::SetGammaRamp. Wine: dlls/ddraw/surface.c
/// ddraw_gamma_control_SetGammaRamp: NULL is DDERR_INVALIDPARAMS; a primary's ramp becomes the
/// device's (kept and answered; the screen doesn't apply it here, faked); another surface's is
/// ignored (an ERR there).
pub fn set_gamma_ramp(ctx: &mut Context, this: u32, ramp: u32) -> DD {
    let (s, _) = surf!("SetGammaRamp", this);
    if ramp == 0 {
        return DD::ERR_INVALIDPARAMS;
    }
    if !caps_has(&s.borrow(), DDSCAPS::PRIMARYSURFACE) {
        return DD::OK;
    }
    let Some(bytes) = crate::guest::bytes(&ctx.memory, ramp, 1536) else {
        crate::guest::bad_pointer("IDirectDrawGammaControl::SetGammaRamp", ramp);
        return DD::ERR_INVALIDPARAMS;
    };
    let words = bytes
        .chunks_exact(2)
        .map(|w| w.try_into().map_or(0, u16::from_le_bytes))
        .collect();
    crate::faked::faked!(
        "ddraw",
        "SetGammaRamp: the ramp is kept but the screen doesn't apply it"
    );
    s.borrow_mut().gamma = Some(words);
    DD::OK
}
