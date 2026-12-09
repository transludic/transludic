// SPDX-License-Identifier: LGPL-2.1-or-later
//! Flip chains made with AddAttachedSurface on IDirectDraw (version 1) surfaces: ported from
//! Wine's dlls/ddraw/surface.c (ddraw_surface_attach_surface's flip branch,
//! ddraw_surface_delete_attached_surface's flip branch, surface_update_backbuffer_count,
//! ddraw_surface4_AddAttachedSurface's pairing rules,
//! surface_attachable_for_flip and ddraw_surface_cleanup's detach loop). Kept whole in this file
//! so it can be replaced as a unit; the Apache code calls it.
//!
//! Wine's ddraw is Copyright 1997-2000 Marcus Meissner, 1998-2000 Lionel Ulmer, 2000-2001
//! TransGaming Technologies Inc., 2006 Stefan Dösinger, 2011 Ričardas Barkauskas for
//! CodeWeavers, and others; licensed under the GNU
//! Lesser General Public License, version 2.1 or later.

use std::rc::Rc;

use runtime::Context;

use crate::ddraw::{
    DD, Surface,
    surface::{SurfRc, caps_has, complex_next, set_complex_next},
    types::*,
};

// provenance: wine-port dlls/ddraw/surface.c surface_attachable_for_flip (LGPL-2.1-or-later)
/// Wine: dlls/ddraw/surface.c surface_attachable_for_flip: a surface made through IDirectDraw
/// (version 1), not part of another's complex structure, and not a Z buffer, texture or overlay.
pub(super) fn attachable_for_flip(x: &Surface) -> bool {
    x.dd_version == 1
        && x.primary.is_none()
        && !caps_has(x, DDSCAPS::ZBUFFER | DDSCAPS::TEXTURE | DDSCAPS::OVERLAY)
}

// provenance: wine-port dlls/ddraw/surface.c ddraw_surface_attach_surface (LGPL-2.1-or-later)
/// Wine: dlls/ddraw/surface.c ddraw_surface_attach_surface's flip branch: `a` joins `s`'s flip
/// chain (a new two-surface ring when `s` has none): it gains DDSCAPS_FLIP, and the first
/// attachment makes `s` the front buffer (unless it is a back buffer) and `a` the other.
pub(super) fn attach_for_flip(s: &SurfRc, a: &SurfRc) -> DD {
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
pub(super) fn detach_from_flip(ctx: &mut Context, s: &SurfRc, a: &SurfRc) -> DD {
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

// provenance: wine-port dlls/ddraw/surface.c ddraw_surface4_AddAttachedSurface (LGPL-2.1-or-later)
/// Wine: dlls/ddraw/surface.c ddraw_surface7_AddAttachedSurface (IDirectDrawSurface7 attaches
/// only Z buffers) and ddraw_surface4_AddAttachedSurface (and 1-3, which call it): same-sized
/// primary or offscreen-plain pairs, a Z buffer on a primary or 3D device surface, or a
/// flip-chain attachment to a version-1 surface.
pub(super) fn attach_allowed(sb: &Surface, ab: &Surface, v7: bool) -> bool {
    if v7 {
        return caps_has(ab, DDSCAPS::ZBUFFER);
    }
    let pos = DDSCAPS::PRIMARYSURFACE | DDSCAPS::OFFSCREENPLAIN;
    if caps_has(sb, pos) && caps_has(ab, pos) {
        return (sb.width, sb.height) == (ab.width, ab.height);
    }
    (caps_has(sb, DDSCAPS::PRIMARYSURFACE | DDSCAPS::_3DDEVICE) && caps_has(ab, DDSCAPS::ZBUFFER))
        || (sb.dd_version == 1
            && !caps_has(sb, DDSCAPS::ZBUFFER | DDSCAPS::TEXTURE | DDSCAPS::OVERLAY)
            && attachable_for_flip(ab))
}

// provenance: wine-port dlls/ddraw/surface.c ddraw_surface_cleanup (LGPL-2.1-or-later)
/// Wine: dlls/ddraw/surface.c ddraw_surface_cleanup: every surface after `surface` in its flip
/// ring that AddAttachedSurface put there (not implicit, not a chain's start) is detached when
/// `surface` goes, losing the reference its attachment held.
pub(crate) fn detach_flip_members(ctx: &mut Context, surface: &SurfRc) {
    while let Some(n) = complex_next(surface) {
        let detachable = {
            let b = n.borrow();
            b.primary.is_none() && !b.flip_chain_start && !Rc::ptr_eq(&n, surface)
        };
        if !detachable || detach_from_flip(ctx, surface, &n) != DD::OK {
            break;
        }
        // A link detaching didn't change ends the walk (no endless loop, issue 689).
        if complex_next(surface).is_some_and(|m| Rc::ptr_eq(&m, &n)) {
            break;
        }
    }
}
