//! wgl contexts on the GL 1.x front. One GLES context (render.rs) serves every context the
//! program makes: a context's state (front::CtxState, list::ListContext) and its share group's
//! objects (front::Group, list::Lists, the next texture name) live in the front while it is
//! the one loaded, and here otherwise; wglMakeCurrent exchanges them.
//!
//! Wine: dlls/opengl32/wgl.c (wglCreateContext, wglDeleteContext, wglMakeCurrent,
//! wglShareLists, struct display_lists): each context starts with its own share group; a
//! group is freed with its last context; wglShareLists gives the destination the source's
//! group, and refuses a destination whose group has had objects made or deleted
//! (display_lists.modified, set by get_object_table for writes), even if none remain.
//!
//! Calls with no context current go to the last one loaded (Windows' opengl32 makes them
//! no-ops): a registered divergence (faked.rs) when it happens.
// provenance: wine-informed dlls/opengl32/wgl.c wglCreateContext wglDeleteContext wglMakeCurrent wglShareLists

use super::front::{CtxState, GL, Group};
use super::list;
use std::cell::RefCell;
use std::collections::HashMap;

/// The first context's handle (mod.rs HGLRC); later ones count up from it.
pub const FIRST: u32 = 0x6c_0001;

struct Ctx {
    group: u32,
    /// None while loaded into the front.
    saved: Option<Box<(CtxState, list::ListContext)>>,
}

// provenance: wine-informed dlls/opengl32/wgl.c struct display_lists
struct Grp {
    /// The contexts in the group.
    refs: u32,
    /// Objects were made or deleted in it (Wine: display_lists.modified).
    modified: bool,
    /// None while loaded into the front.
    saved: Option<Box<(Group, list::Lists, u32)>>,
}

#[derive(Default)]
struct Registry {
    ctxs: HashMap<u32, Ctx>,
    groups: HashMap<u32, Grp>,
    /// The context and the group whose state is in the front.
    loaded: Option<u32>,
    loaded_group: Option<u32>,
    current: Option<u32>,
    next: u32,
}

thread_local! {
    static REG: RefCell<Registry> = RefCell::new(Registry::default());
}

fn with<R>(f: impl FnOnce(&mut Registry) -> R) -> R {
    REG.with_borrow_mut(f)
}

/// A new context with its own share group (wglCreateContext); 0 when handles run out.
// provenance: wine-informed dlls/opengl32/wgl.c wglCreateContext
pub fn create() -> u32 {
    with(|r| {
        let Some(mut h) = FIRST.checked_add(r.next) else {
            return 0;
        };
        r.next = r.next.saturating_add(1);
        if h == crate::opengl32_core::HGLRC_CORE {
            // The core context's handle (opengl32_core) is skipped.
            let Some(next) = FIRST.checked_add(r.next) else {
                return 0;
            };
            h = next;
            r.next = r.next.saturating_add(1);
        }
        r.ctxs.insert(
            h,
            Ctx {
                group: h,
                saved: Some(Box::default()),
            },
        );
        r.groups.insert(
            h,
            Grp {
                refs: 1,
                modified: false,
                saved: Some(Box::new((Group::default(), list::Lists::default(), 1))),
            },
        );
        h
    })
}

pub fn is_context(h: u32) -> bool {
    with(|r| r.ctxs.contains_key(&h))
}

/// wglGetCurrentContext: 0 when none is current.
pub fn current() -> u32 {
    with(|r| r.current.unwrap_or(0))
}

/// Whether any context was ever made (the program uses this registry).
pub fn any() -> bool {
    with(|r| r.next > 0)
}

/// wglMakeCurrent(hdc, h) for a context `h` of this registry: load its state.
// provenance: wine-informed dlls/opengl32/wgl.c wglMakeContextCurrentARB
pub fn make_current(h: u32) -> bool {
    if !is_context(h) {
        return false;
    }
    load(h);
    with(|r| r.current = Some(h));
    true
}

/// wglMakeCurrent(hdc, NULL): no context is current; false when none was (Wine:
/// wglMakeCurrent's ERROR_INVALID_HANDLE case, which the caller reports).
// provenance: wine-informed dlls/opengl32/wgl.c wglMakeCurrent
pub fn release() -> bool {
    with(|r| r.current.take().is_some())
}

/// Whether WGL contexts have been created on this thread, yet none is currently active
/// (after wglMakeCurrent(NULL, NULL) or deleting the current context).
pub fn released() -> bool {
    any() && with(|r| r.current.is_none())
}

/// Whether a context is current; GL calls without one are no-ops (Wine: dlls/opengl32/wgl.c).
pub fn check_current() -> bool {
    !released() || crate::opengl32_core::active() || crate::gl::active()
}

/// Objects were made or deleted in the loaded share group.
pub fn touch() {
    with(|r| {
        if let Some(g) = r.loaded_group.and_then(|g| r.groups.get_mut(&g)) {
            g.modified = true;
        }
    });
}

/// Load context `h` and its share group into the front, putting back the ones loaded.
fn load(h: u32) {
    let Some((mut state, group)) = with(|r| {
        if r.loaded == Some(h) {
            return None;
        }
        let c = r.ctxs.get_mut(&h)?;
        Some((c.saved.take()?, c.group))
    }) else {
        return;
    };
    GL.with_borrow_mut(|g| {
        if let Some(g) = g.as_mut() {
            g.swap_context(&mut state.0);
        }
    });
    list::swap_context(&mut state.1);
    // `state` is now the outgoing context's: back to it, unless it was deleted.
    with(|r| {
        if let Some(old) = r.loaded.and_then(|o| r.ctxs.get_mut(&o)) {
            old.saved = Some(state);
        }
        r.loaded = Some(h);
    });
    load_group(group);
}

/// Load share group `id` into the front.
fn load_group(id: u32) {
    let Some(mut objs) = with(|r| {
        if r.loaded_group == Some(id) {
            return None;
        }
        r.groups.get_mut(&id)?.saved.take()
    }) else {
        return;
    };
    swap_group_in(&mut objs);
    // `objs` is now the outgoing group's: back to it, or freed if it has no contexts left.
    let orphan = with(|r| {
        let old = r.loaded_group.replace(id);
        match old.and_then(|o| r.groups.get_mut(&o)) {
            Some(g) => {
                g.saved = Some(objs);
                None
            }
            None => Some(objs),
        }
    });
    if let Some(objs) = orphan {
        free(*objs);
    }
}

fn swap_group_in(objs: &mut (Group, list::Lists, u32)) {
    GL.with_borrow_mut(|g| {
        if let Some(g) = g.as_mut() {
            g.swap_group(&mut objs.0);
        }
    });
    list::swap_lists(&mut objs.1);
    super::swap_next_texture(&mut objs.2);
}

/// Delete a group's GL textures.
fn free(objs: (Group, list::Lists, u32)) {
    let (group, _, _) = objs;
    GL.with_borrow_mut(|g| {
        if let Some(g) = g.as_mut() {
            g.r.delete_textures(group.into_textures());
        }
    });
}

/// Drop a context from group `id`; the group goes with its last context.
fn unref(id: u32) {
    let gone = with(|r| {
        let g = r.groups.get_mut(&id)?;
        g.refs = g.refs.saturating_sub(1);
        if g.refs > 0 {
            return None;
        }
        let g = r.groups.remove(&id)?;
        if r.loaded_group == Some(id) {
            // Its objects are in the front: empty them out now.
            r.loaded_group = None;
            return Some(None);
        }
        Some(g.saved)
    });
    match gone {
        Some(Some(objs)) => free(*objs),
        Some(None) => {
            let mut empty = (Group::default(), list::Lists::default(), 1);
            swap_group_in(&mut empty);
            free(empty);
        }
        None => {}
    }
}

/// wglDeleteContext: false for a handle that isn't a context. The current one is released
/// first (Wine: wglDeleteContext calls wglMakeCurrent(NULL, NULL)).
// provenance: wine-informed dlls/opengl32/wgl.c wglDeleteContext
pub fn delete(h: u32) -> bool {
    let Some(group) = with(|r| {
        let c = r.ctxs.remove(&h)?;
        if r.current == Some(h) {
            r.current = None;
        }
        if r.loaded == Some(h) {
            // Its state stays in the front until another context is loaded, then is dropped.
            r.loaded = None;
        }
        Some(c.group)
    }) else {
        return false;
    };
    unref(group);
    true
}

/// wglCopyContext(src, dst, mask): the attribute groups in `mask` of src's state into dst's, as
/// glPushAttrib/glPopAttrib carry them (Wine: wgl.c wglCopyContext copies the groups it
/// tracks the same way, through a dummy window with dst current). False for a handle that
/// isn't a context. The context loaded before stays loaded.
// provenance: wine-informed dlls/opengl32/wgl.c wglCopyContext
pub fn copy(src: u32, dst: u32, mask: u32) -> bool {
    if !is_context(src) || !is_context(dst) {
        return false;
    }
    if mask == 0 {
        return true;
    }
    let before = with(|r| r.loaded);
    load(src);
    let Some(snap) = super::front::snapshot() else {
        return false;
    };
    load(dst);
    super::front::apply_snapshot(mask, snap);
    if let Some(b) = before.filter(|&b| is_context(b)) {
        load(b);
    }
    true
}

/// wglShareLists(src, dst): dst takes src's share group. False for a handle that isn't a
/// context, and when dst's group has had objects made or deleted (Wine: wglShareLists'
/// display_lists.modified check).
// provenance: wine-informed dlls/opengl32/wgl.c wglShareLists
pub fn share(src: u32, dst: u32) -> bool {
    let Some((sg, dg)) = with(|r| {
        let sg = r.ctxs.get(&src)?.group;
        let dg = r.ctxs.get(&dst)?.group;
        Some((sg, dg))
    }) else {
        return false;
    };
    // Wine: wgl.c wglShareLists: a destination whose lists were modified is refused first,
    // even when it already shares the source's.
    if with(|r| r.groups.get(&dg).is_none_or(|g| g.modified)) {
        return false;
    }
    if sg == dg {
        return true;
    }
    let dst_loaded = with(|r| {
        if let Some(c) = r.ctxs.get_mut(&dst) {
            c.group = sg;
        }
        if let Some(g) = r.groups.get_mut(&sg) {
            g.refs = g.refs.saturating_add(1);
        }
        r.loaded == Some(dst)
    });
    if dst_loaded {
        load_group(sg);
    }
    unref(dg);
    true
}
