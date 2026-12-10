//! Flip chains built by hand: AddAttachedSurface of IDirectDraw (version 1) surfaces, and what
//! DeleteAttachedSurface and the last Release undo.
// provenance: wine-informed dlls/ddraw/surface.c (ddraw_surface_attach_surface,
// ddraw_surface4_AddAttachedSurface, ddraw_surface_delete_attached_surface,
// ddraw_surface_cleanup)
//
// Wine keeps a chain as a ring (complex_array[0]); here it is the attached lists: a chain's
// first surface holds its members, a surface added to a member is held by that member. Each
// member (and the first surface) keeps the caps it had before (Surf::flip_saved, Wine's
// attach_saved_caps).

use super::*;

const POS: u32 = DDSCAPS_PRIMARYSURFACE | DDSCAPS_OFFSCREENPLAIN;

/// Wine: surface.c surface_attachable_for_flip: made through IDirectDraw, not part of a
/// complex surface, not a Z buffer, texture or overlay.
fn attachable_for_flip(x: &Surf) -> bool {
    x.created_v1
        && x.root == 0
        && x.caps & (DDSCAPS_ZBUFFER | DDSCAPS_TEXTURE | DDSCAPS_OVERLAY) == 0
}

fn in_chain(st: &State, m: u32) -> bool {
    st.surfaces.get(&m).is_some_and(|x| x.flip_saved.is_some())
}

/// The chain members `s` holds.
fn members(st: &State, s: u32) -> Vec<u32> {
    st.surfaces.get(&s).map_or(Vec::new(), |x| {
        x.attached
            .iter()
            .copied()
            .filter(|m| in_chain(st, *m))
            .collect()
    })
}

/// The chain surface holding `s` as a member, if any.
fn holder(st: &State, s: u32) -> Option<u32> {
    if !in_chain(st, s) {
        return None;
    }
    st.surfaces
        .iter()
        .find(|(_, p)| p.attached.contains(&s) && p.flip_saved.is_some())
        .map(|(k, _)| *k)
}

/// `s` is held as a chain member by another surface.
fn is_member(st: &State, s: u32) -> bool {
    holder(st, s).is_some()
}

/// The first surface of `s`'s chain (`s` itself when it holds the chain or is in none).
fn chain_root(st: &State, s: u32) -> u32 {
    let mut cur = s;
    for _ in 0..st.surfaces.len() {
        match holder(st, cur) {
            Some(h) => cur = h,
            None => break,
        }
    }
    cur
}

/// AddAttachedSurface(`this`, `a`) when `a` can join a flip chain: Wine's pairing rule
/// (ddraw_surface4_AddAttachedSurface: a same-sized primary/offscreen-plain pair, or a version
/// 1 surface not a Z buffer, texture or overlay), then ddraw_surface_attach_surface's flip
/// branch: a primary needs the exclusive level (Wine tests `cooperative_level &
/// DDERR_NOEXCLUSIVEMODE`, as here), a pair already linked is DDERR_SURFACEALREADYATTACHED, a
/// surface already in a chain or of another size or format DDERR_CANNOTATTACHSURFACE. The first
/// attachment to `this` makes it a chain's front (FLIP, FRONTBUFFER unless it is a front or
/// back buffer) and `a` its back buffer (FLIP|BACKBUFFER; FRONTBUFFER when `this` is a
/// BACKBUFFER); attached to a surface already in a chain, `a` gets FLIP. Ok(()) also when `a`
/// can't join a chain (nothing to do here).
pub(super) fn attach(this: u32, a: u32) -> Result<(), u32> {
    let mut st = lock();
    let (Some(s), Some(x)) = (st.surfaces.get(&this), st.surfaces.get(&a)) else {
        return Ok(());
    };
    if !attachable_for_flip(x) {
        return Ok(());
    }
    let pair = s.caps & POS != 0 && x.caps & POS != 0;
    if pair && (s.width, s.height) != (x.width, x.height) {
        return Err(DDERR_CANNOTATTACHSURFACE);
    }
    if !pair
        && !(s.created_v1 && s.caps & (DDSCAPS_ZBUFFER | DDSCAPS_TEXTURE | DDSCAPS_OVERLAY) == 0)
    {
        return Err(DDERR_CANNOTATTACHSURFACE);
    }
    if s.caps & DDSCAPS_PRIMARYSURFACE != 0 && st.coop_level & DDERR_NOEXCLUSIVEMODE == 0 {
        return Err(DDERR_NOEXCLUSIVEMODE);
    }
    // Wine: `This->complex_array[0] == Surf`. In a ring of two each is the other's next; here
    // that is either surface holding the other.
    if (s.attached.contains(&a) && x.flip_saved.is_some())
        || (x.attached.contains(&this) && s.flip_saved.is_some())
    {
        return Err(DDERR_SURFACEALREADYATTACHED);
    }
    if x.flip_saved.is_some()
        || x.caps & DDSCAPS_FLIP != 0
        || (x.width, x.height, x.format) != (s.width, s.height, s.format)
    {
        return Err(DDERR_CANNOTATTACHSURFACE);
    }
    let starts_chain = s.flip_saved.is_none() && s.caps & DDSCAPS_FLIP == 0;
    let this_back = s.caps & DDSCAPS_BACKBUFFER != 0;
    if starts_chain && let Some(s) = st.surfaces.get_mut(&this) {
        s.flip_saved = Some(s.caps & !DDSCAPS_FRONTBUFFER);
        s.caps |= DDSCAPS_FLIP;
        if s.caps & (DDSCAPS_FRONTBUFFER | DDSCAPS_BACKBUFFER) == 0 {
            s.caps |= DDSCAPS_FRONTBUFFER;
        }
    }
    if let Some(x) = st.surfaces.get_mut(&a) {
        x.flip_saved = Some(x.caps & !DDSCAPS_FRONTBUFFER);
        x.caps |= DDSCAPS_FLIP;
        if starts_chain {
            x.caps |= if this_back {
                DDSCAPS_FRONTBUFFER
            } else {
                DDSCAPS_BACKBUFFER
            };
        }
    }
    drop(st);
    crate::faked::faked!(
        "d3d6",
        "AddAttachedSurface flip chain: dwBackBufferCount not counted (Wine: surface_update_backbuffer_count)"
    );
    Ok(())
}

/// DeleteAttachedSurface(`this`, `a`) of a surface that can join a flip chain, before it is
/// looked for in `this`'s list (Wine: ddraw_surface_delete_attached_surface's flip branch):
/// detaching a chain's first surface from a surface of its chain is DDERR_CANNOTDETACHSURFACE
/// (Wine: only from the ring's last; here from any), a surface `this` doesn't hold
/// DDERR_SURFACENOTATTACHED.
pub(super) fn detach_check(this: u32, a: u32) -> Result<(), u32> {
    let st = lock();
    let (Some(s), Some(x)) = (st.surfaces.get(&this), st.surfaces.get(&a)) else {
        return Ok(());
    };
    if !attachable_for_flip(x) || s.attached.contains(&a) {
        return Ok(());
    }
    // Wine: `attachment->is_flip_chain_start` with `surface->complex_array[0] == attachment`:
    // the chain's first surface named as the attachment of a surface of its chain.
    if x.flip_saved.is_some()
        && !is_member(&st, a)
        && in_chain(&st, this)
        && chain_root(&st, this) == a
    {
        return Err(DDERR_CANNOTDETACHSURFACE);
    }
    Err(DDERR_SURFACENOTATTACHED)
}

/// `a`, just taken out of `this`'s list, leaves its chain: its caps are given back. The members
/// it held pass to `this`, the first taking `a`'s place (Wine's hand-on: it loses FRONT/
/// BACKBUFFER and gets BACKBUFFER, or FRONTBUFFER with `this` becoming a BACKBUFFER when `a` was
/// the front). With no member left, `this` (a chain's first surface) gets its caps back too.
pub(super) fn detach(this: u32, a: u32) {
    let mut st = lock();
    let Some(x) = st.surfaces.get_mut(&a) else {
        return;
    };
    let Some(saved) = x.flip_saved.take() else {
        return;
    };
    let a_front = x.caps & DDSCAPS_FRONTBUFFER != 0;
    x.caps = saved;
    let moved = members(&st, a);
    if let Some(x) = st.surfaces.get_mut(&a) {
        x.attached.retain(|m| !moved.contains(m));
    }
    if is_member(&st, this) {
        // Wine hands on to `a`'s successor around the ring, which here is not `this`'s list.
        crate::faked::faked!(
            "d3d6",
            "DeleteAttachedSurface from a chain member: the ring's next surface keeps its FRONT/BACKBUFFER caps"
        );
    }
    if moved.len() > 1 {
        crate::faked::faked!(
            "d3d6",
            "DeleteAttachedSurface of a chain member holding 2+ members: the ring order is approximated"
        );
    }
    if let Some(&next) = moved.first() {
        if let Some(n) = st.surfaces.get_mut(&next) {
            n.caps &= !(DDSCAPS_FRONTBUFFER | DDSCAPS_BACKBUFFER);
            n.caps |= if a_front {
                DDSCAPS_FRONTBUFFER
            } else {
                DDSCAPS_BACKBUFFER
            };
        }
        if let Some(s) = st.surfaces.get_mut(&this) {
            if a_front {
                s.caps |= DDSCAPS_BACKBUFFER;
            }
            s.attached.extend(moved.iter().copied());
        }
        return;
    }
    if members(&st, this).is_empty()
        && !is_member(&st, this)
        && let Some(s) = st.surfaces.get_mut(&this)
        && let Some(saved) = s.flip_saved.take()
    {
        s.caps = saved;
    }
}

/// The last Release of `this`: the chain members it holds leave the chain and lose the
/// reference their attachment held (Wine: ddraw_surface_cleanup's detach loop).
pub(super) fn detach_all(ctx: &mut Context, this: u32) {
    loop {
        let Some(m) = members(&lock(), this).first().copied() else {
            break;
        };
        if let Some(s) = lock().surfaces.get_mut(&this) {
            s.attached.retain(|x| *x != m);
        }
        detach(this, m);
        surface_release(ctx, m);
    }
}
