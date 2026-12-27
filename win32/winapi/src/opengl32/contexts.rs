//! WGL context handles and share groups belong to the process. A thread loads its
//! current context's state into its own front and returns it on release. Native GLES
//! contexts stay on their host threads, sharing the texture namespace (egl.rs).
//! The current DC and context, including the error and list compilation state, never
//! leak into another thread. Calls without a current context are still reported.
// provenance: wine-informed dlls/opengl32/wgl.c wglCreateContext wglDeleteContext wglMakeContextCurrentARB wglShareLists wglCopyContext

use super::front::{CtxState, GL, Group};
use super::list;
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::thread::ThreadId;

pub const FIRST: u32 = 0x6c_0001;

/// The contents of a share group can be current on several threads at once.
#[derive(Default)]
pub(super) struct Shared<T>(Arc<Mutex<T>>);

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T> Shared<T> {
    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, T> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

struct Ctx {
    group: u32,
    owner: Option<ThreadId>,
    /// The guest thread it is current on, 0 for none (`owner_conflict`).
    owner_tid: u32,
    // None exactly while loaded by the owner.
    saved: Option<Box<(CtxState, list::ListContext)>>,
}

struct Grp {
    refs: u32,
    modified: bool,
    objects: Group,
    lists: list::Lists,
    next_texture: u32,
}

#[derive(Default)]
struct Registry {
    ctxs: HashMap<u32, Ctx>,
    groups: HashMap<u32, Grp>,
    next: u32,
}

static REG: LazyLock<Mutex<Registry>> = LazyLock::new(Default::default);
thread_local! {
    static CURRENT: Cell<u32> = const { Cell::new(0) };
    pub(super) static DC: Cell<u32> = const { Cell::new(0) };
    /// The guest thread id `make_current_on` last ran with here.
    static TID: Cell<u32> = const { Cell::new(0) };
}

fn registry() -> std::sync::MutexGuard<'static, Registry> {
    REG.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn create() -> u32 {
    let mut r = registry();
    let h = loop {
        let Some(h) = FIRST.checked_add(r.next) else {
            return 0;
        };
        r.next = r.next.saturating_add(1);
        if h != crate::opengl32_core::HGLRC_CORE {
            break h;
        }
    };
    r.ctxs.insert(
        h,
        Ctx {
            group: h,
            owner: None,
            owner_tid: 0,
            saved: Some(Box::default()),
        },
    );
    r.groups.insert(
        h,
        Grp {
            refs: 1,
            modified: false,
            objects: Group::default(),
            lists: list::Lists::default(),
            next_texture: 1,
        },
    );
    h
}

pub fn is_context(h: u32) -> bool {
    registry().ctxs.contains_key(&h)
}

pub fn current() -> u32 {
    CURRENT.get()
}

pub fn any() -> bool {
    registry().next != 0
}

pub fn busy(h: u32) -> bool {
    registry()
        .ctxs
        .get(&h)
        .is_some_and(|c| c.owner.is_some() && h != current())
}

/// True when `h` is current on a guest thread other than `tid` (Wine: ERROR_BUSY). `busy` asks
/// the same of the host thread, which still holds the context's state.
// provenance: wine-informed dlls/opengl32/wgl.c wglMakeContextCurrentARB wglDeleteContext
pub fn owner_conflict(h: u32, tid: u32) -> bool {
    registry()
        .ctxs
        .get(&h)
        .is_some_and(|c| c.owner_tid != 0 && c.owner_tid != tid)
}

/// Clear ownership for any GL 1.x context held by `tid` (used when another thread terminates
/// `tid`). `tid` gives the state back itself where it stops (`thread_exiting`); until then
/// `make_current` refuses the context, so wglMakeCurrent still answers ERROR_BUSY after
/// TerminateThread (Windows: the context is free at once), while wglDeleteContext works
/// (tests_wgl_busy::terminated_threads_context_is_busy_until_the_thread_stops).
// provenance: wine-informed dlls/opengl32/wgl.c DLL_THREAD_DETACH
pub fn release_owner(tid: u32) {
    if tid == 0 {
        return;
    }
    for c in registry().ctxs.values_mut() {
        if c.owner_tid == tid {
            c.owner_tid = 0;
            c.owner = None;
        }
    }
}

/// Release any GL 1.x context current on the exiting thread `tid`, the calling one (Wine:
/// `wgl.c` `DLL_THREAD_DETACH` clears thread ownership so another thread never gets
/// `ERROR_BUSY`).
// provenance: wine-informed dlls/opengl32/wgl.c DLL_THREAD_DETACH
pub fn thread_exiting(tid: u32) {
    release();
    DC.set(0);
    release_owner(tid);
}

/// Whether `h` is a live context anywhere in the process.
#[cfg(test)]
pub fn exists_global(h: u32) -> bool {
    is_context(h)
}

fn select_group(mut objects: Group, mut lists: list::Lists) {
    GL.with_borrow_mut(|g| {
        if let Some(g) = g.as_mut() {
            g.swap_group(&mut objects);
        }
    });
    list::swap_lists(&mut lists);
}

/// Exchange the incoming and outgoing contexts without holding the registry lock
/// across any GL command. A failed claim leaves the caller's current context intact.
/// `tid`: the calling guest thread, recorded as the context's owner.
// provenance: wine-informed dlls/opengl32/wgl.c wglMakeContextCurrentARB
pub fn make_current_on(h: u32, tid: u32) -> bool {
    TID.set(tid);
    let old = current();
    if old == h {
        return true;
    }
    let (mut state, objects, lists) = if h == 0 {
        (Box::default(), Group::default(), list::Lists::default())
    } else {
        let mut r = registry();
        let Some(c) = r.ctxs.get(&h) else {
            return false;
        };
        let Some(group) = r.groups.get(&c.group) else {
            return false;
        };
        let (objects, lists) = (group.objects.clone(), group.lists.clone());
        let Some(c) = r.ctxs.get_mut(&h) else {
            return false;
        };
        let Some(state) = c.saved.take() else {
            return false;
        };
        c.owner = Some(std::thread::current().id());
        c.owner_tid = tid;
        (state, objects, lists)
    };
    GL.with_borrow_mut(|g| {
        if let Some(g) = g.as_mut() {
            g.swap_context(&mut state.0);
            #[cfg(target_family = "wasm")]
            if old != 0 {
                g.r.gl.release();
            }
            #[cfg(not(target_family = "wasm"))]
            if old != 0 {
                // Publish writes to shared textures before a different thread binds them.
                use glow::HasContext;
                unsafe { g.r.gl.flush() };
            }
        }
    });
    list::swap_context(&mut state.1);
    select_group(objects, lists);
    CURRENT.set(h);
    if let Some(outgoing) = registry().ctxs.get_mut(&old) {
        outgoing.saved = Some(state);
        outgoing.owner = None;
        outgoing.owner_tid = 0;
    }
    true
}

/// `make_current_on` for the guest thread this host thread last made one current for.
pub fn make_current(h: u32) -> bool {
    make_current_on(h, TID.get())
}

pub fn release() -> bool {
    current() != 0 && make_current(0)
}

/// Whether a context is current; GL calls without one are reported (module comment).
// provenance: wine-informed dlls/opengl32/wgl.c
pub fn check_current() {
    if !crate::opengl32_core::active() && !crate::gl::active() && any() && current() == 0 {
        crate::faked::faked!(
            "opengl32",
            "GL call with no context current: applied to the thread's scratch state (Windows ignores it)"
        );
    }
}

pub fn touch() {
    let mut r = registry();
    if let Some(id) = r.ctxs.get(&current()).map(|c| c.group)
        && let Some(g) = r.groups.get_mut(&id)
    {
        g.modified = true;
    }
}

/// Reserve the names as one operation, including when the group is current on
/// another thread. None for the non-WGL front.
pub fn texture_names(n: u32) -> Option<u32> {
    let mut r = registry();
    let id = r.ctxs.get(&current())?.group;
    let g = r.groups.get_mut(&id)?;
    let first = g.next_texture;
    g.next_texture = first.wrapping_add(n);
    g.modified |= n != 0;
    Some(first)
}

fn unref(id: u32) {
    let mut r = registry();
    let Some(g) = r.groups.get_mut(&id) else {
        return;
    };
    g.refs = g.refs.saturating_sub(1);
    if g.refs != 0 {
        return;
    }
    let Some(group) = r.groups.remove(&id) else {
        return;
    };
    drop(r);
    GL.with_borrow_mut(|g| {
        if let Some(g) = g.as_mut() {
            g.r.delete_textures(group.objects.into_textures());
        }
    });
}

pub fn delete(h: u32) -> bool {
    if current() == h {
        release();
    }
    let mut r = registry();
    if r.ctxs.get(&h).is_none_or(|c| c.owner.is_some()) {
        return false;
    }
    let Some(c) = r.ctxs.remove(&h) else {
        return false;
    };
    drop(r);
    unref(c.group);
    true
}

pub fn copy(src: u32, dst: u32, mask: u32) -> bool {
    if !is_context(src) || !is_context(dst) || busy(src) || busy(dst) {
        return false;
    }
    if mask == 0 {
        return true;
    }
    let before = current();
    let copied = if make_current(src)
        && let Some(snap) = super::front::snapshot()
        && make_current(dst)
    {
        super::front::apply_snapshot(mask, snap);
        true
    } else {
        false
    };
    make_current(before);
    copied
}

pub fn share(src: u32, dst: u32) -> bool {
    let mut r = registry();
    let Some(sg) = r.ctxs.get(&src).map(|c| c.group) else {
        return false;
    };
    let Some(dest) = r.ctxs.get(&dst) else {
        return false;
    };
    let dg = dest.group;
    if dest.owner.is_some() && current() != dst || r.groups.get(&dg).is_none_or(|g| g.modified) {
        return false;
    }
    if sg == dg {
        return true;
    }
    let Some(group) = r.groups.get_mut(&sg) else {
        return false;
    };
    group.refs = group.refs.saturating_add(1);
    let objects = group.objects.clone();
    let lists = group.lists.clone();
    if let Some(c) = r.ctxs.get_mut(&dst) {
        c.group = sg;
    }
    drop(r);
    if current() == dst {
        select_group(objects, lists);
    }
    unref(dg);
    true
}
