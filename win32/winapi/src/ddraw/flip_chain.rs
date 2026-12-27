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

use runtime::Context;

use crate::ddraw::{DD, State, Surface, lock, surface::caps_has, types::*};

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
pub(super) fn attach_for_flip(st: &mut State, s: u32, a: u32) -> DD {
    let (Some(sb), Some(ab)) = (st.surfaces.get(&s), st.surfaces.get(&a)) else {
        return DD::ERR_INVALIDPARAMS;
    };
    if caps_has(sb, DDSCAPS::PRIMARYSURFACE) {
        // Wine tests the cooperative level against the DDERR_NOEXCLUSIVEMODE value itself
        // (`cooperative_level & DDERR_NOEXCLUSIVEMODE`), as here.
        let coop = st.ddraw.as_ref().map_or(0, |d| d.cooperative_level);
        if coop & DD::ERR_NOEXCLUSIVEMODE as u32 == 0 {
            return DD::ERR_NOEXCLUSIVEMODE;
        }
    }
    if st.complex_next(s) == Some(a) {
        return DD::ERR_SURFACEALREADYATTACHED;
    }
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
    if let Some(ab) = st.surfaces.get_mut(&a) {
        ab.saved_caps = ab.desc.ddsCaps.dwCaps.difference(DDSCAPS::FRONTBUFFER);
        ab.flip_chain_start = false;
        ab.desc.ddsCaps.dwCaps.insert(DDSCAPS::FLIP);
    }
    match st.complex_next(s) {
        None => {
            let s_is_back = if let Some(sb) = st.surfaces.get_mut(&s) {
                sb.flip_chain_start = true;
                sb.flip_next = Some(a);
                sb.saved_caps = sb.desc.ddsCaps.dwCaps.difference(DDSCAPS::FRONTBUFFER);
                sb.desc.ddsCaps.dwCaps.insert(DDSCAPS::FLIP);
                if !caps_has(sb, DDSCAPS::FRONTBUFFER | DDSCAPS::BACKBUFFER) {
                    sb.desc.ddsCaps.dwCaps.insert(DDSCAPS::FRONTBUFFER);
                }
                caps_has(sb, DDSCAPS::BACKBUFFER)
            } else {
                false
            };
            if let Some(ab) = st.surfaces.get_mut(&a) {
                ab.flip_next = Some(s);
                if s_is_back {
                    ab.desc.ddsCaps.dwCaps.insert(DDSCAPS::FRONTBUFFER);
                } else {
                    ab.desc.ddsCaps.dwCaps.insert(DDSCAPS::BACKBUFFER);
                }
            }
        }
        // Wine's else arm: `a` goes in right after `s`, in whichever chain `s` is.
        Some(next) => {
            if let Some(ab) = st.surfaces.get_mut(&a) {
                ab.flip_next = Some(next);
            }
            st.set_complex_next(s, Some(a));
        }
    }
    update_backbuffer_count(st, s, true);
    DD::OK
}

// provenance: wine-port dlls/ddraw/surface.c surface_update_backbuffer_count (LGPL-2.1-or-later)
/// Wine: dlls/ddraw/surface.c surface_update_backbuffer_count: the first surface around the
/// ring (from `s`) not implicit and with DDSD_BACKBUFFERCOUNT counts one more or one fewer.
fn update_backbuffer_count(st: &mut State, s: u32, inc: bool) {
    let mut cur = s;
    for _ in 0..64 {
        if let Some(c) = st.surfaces.get_mut(&cur) {
            if c.primary.is_none() && c.desc.dwFlags.contains(DDSD::BACKBUFFERCOUNT) {
                c.desc.dwBackBufferCount_dwDepth = if inc {
                    c.desc.dwBackBufferCount_dwDepth.wrapping_add(1)
                } else {
                    c.desc.dwBackBufferCount_dwDepth.wrapping_sub(1)
                };
                return;
            }
        }
        match st.complex_next(cur) {
            Some(n) if n != s => cur = n,
            _ => return,
        }
    }
}

// provenance: wine-port dlls/ddraw/surface.c ddraw_surface_delete_attached_surface (LGPL-2.1-or-later)
/// Wine: dlls/ddraw/surface.c ddraw_surface_delete_attached_surface's flip branch.
/// Returns `(hr, attached_by_to_release)` so the caller releases outside the `ddraw::STATE` lock.
pub(super) fn detach_from_flip(st: &mut State, s: u32, a: u32) -> (DD, Option<u32>) {
    let s_ver = st.surfaces.get(&s).map_or(0, |x| x.dd_version);
    if s_ver != 1 || st.complex_next(s) != Some(a) {
        return (DD::ERR_SURFACENOTATTACHED, None);
    }
    if st
        .surfaces
        .get(&a)
        .is_none_or(|ab| ab.flip_chain_start || ab.primary.is_some())
    {
        return (DD::ERR_CANNOTDETACHSURFACE, None);
    }
    update_backbuffer_count(st, s, false);
    let next = st.complex_next(a);
    match next {
        Some(n) if n == s => {
            if let Some(sb) = st.surfaces.get_mut(&s) {
                sb.flip_chain_start = false;
                sb.flip_next = None;
                sb.desc.ddsCaps.dwCaps = sb.saved_caps;
            }
        }
        Some(n) => {
            st.set_complex_next(s, Some(n));
            let a_front = st
                .surfaces
                .get(&a)
                .is_some_and(|ab| caps_has(ab, DDSCAPS::FRONTBUFFER));
            if let Some(nb) = st.surfaces.get_mut(&n) {
                nb.desc
                    .ddsCaps
                    .dwCaps
                    .remove(DDSCAPS::FRONTBUFFER | DDSCAPS::BACKBUFFER);
                if a_front {
                    nb.desc.ddsCaps.dwCaps.insert(DDSCAPS::FRONTBUFFER);
                } else {
                    nb.desc.ddsCaps.dwCaps.insert(DDSCAPS::BACKBUFFER);
                }
            }
            if a_front {
                if let Some(sb) = st.surfaces.get_mut(&s) {
                    sb.desc.ddsCaps.dwCaps.insert(DDSCAPS::BACKBUFFER);
                }
            }
        }
        None => st.set_complex_next(s, None),
    }
    let by = st.surfaces.get_mut(&a).and_then(|ab| {
        ab.desc.ddsCaps.dwCaps = ab.saved_caps;
        ab.flip_next = None;
        ab.attached_by.take()
    });
    (DD::OK, by)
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
pub(crate) fn detach_flip_members(ctx: &mut Context, surface_addr: u32) {
    loop {
        let (done, by) = {
            let mut st = lock();
            let Some(n) = st.complex_next(surface_addr) else {
                break;
            };
            let detachable = n != surface_addr
                && st
                    .surfaces
                    .get(&n)
                    .is_some_and(|b| b.primary.is_none() && !b.flip_chain_start);
            if !detachable {
                break;
            }
            let (hr, by) = detach_from_flip(&mut st, surface_addr, n);
            if hr != DD::OK {
                break;
            }
            // A link detaching didn't change ends the walk (no endless loop, issue 689).
            let stuck = st.complex_next(surface_addr) == Some(n);
            (stuck, by)
        };
        if let Some(by) = by {
            crate::ddraw::ddraw::release_surface(ctx, by);
        }
        if done {
            break;
        }
    }
}
