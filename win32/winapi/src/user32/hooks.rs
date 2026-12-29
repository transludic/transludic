//! Window hooks: the chains SetWindowsHookEx builds and calling them (WH_CBT, WH_KEYBOARD_LL,
//! and WH_MOUSE_LL for injected mouse input).
// provenance-default: wine-informed

use runtime::{Cont, Context};

/// One installed hook. Wine: server/hook.c struct hook.
#[derive(Clone, Copy)]
struct Hook {
    handle: u32,
    id: i32,
    proc_: u32,
    /// The thread it hooks; 0 for a global hook.
    tid: u32,
    /// The thread that installed it (its hooks go when it ends).
    owner: u32,
    unicode: bool,
}

#[derive(Default)]
struct Table {
    serial: u32,
    /// Newest first (server/hook.c add_hook: list_add_head).
    hooks: Vec<Hook>,
}

static TABLE: std::sync::Mutex<Option<Table>> = std::sync::Mutex::new(None);

fn with_table<R>(f: impl FnOnce(&mut Table) -> R) -> R {
    let mut t = TABLE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    f(t.get_or_insert_with(Table::default))
}

/// A hook being called on this thread: the chain it was called from and its place in it, for
/// CallNextHookEx (Wine: user_thread_info hook and hook_unicode).
struct Call {
    chain: Vec<u32>,
    at: usize,
}

thread_local! {
    static CALLS: std::cell::RefCell<Vec<Call>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Wine: dlls/win32u/hook.c call_hook: hooks called recursively deeper than this are skipped.
const MAX_DEPTH: usize = 25;

pub(super) fn install(id: i32, proc_: u32, tid: u32, owner: u32, unicode: bool) -> Option<u32> {
    with_table(|t| {
        let mut handle = None;
        for _ in 0..=0x1_0000u32 {
            t.serial = t.serial.wrapping_add(1);
            let candidate = 0x4800_0000 | (t.serial & 0xffff);
            if !t.hooks.iter().any(|h| h.handle == candidate) {
                handle = Some(candidate);
                break;
            }
        }
        let handle = handle?;
        t.hooks.insert(
            0,
            Hook {
                handle,
                id,
                proc_,
                tid,
                owner,
                unicode,
            },
        );
        note_keyboard_owner(t);
        Some(handle)
    })
}

pub(super) fn remove(handle: u32) -> bool {
    with_table(|t| {
        let before = t.hooks.len();
        t.hooks.retain(|h| h.handle != handle);
        note_keyboard_owner(t);
        t.hooks.len() != before
    })
}

/// A thread ended: the hooks it installed and the hooks on it go (server/hook.c
/// remove_thread_hooks: a hook whose thread or owner it is; a thread's own table goes with it).
pub(crate) fn thread_ended(tid: u32) {
    with_table(|t| {
        t.hooks.retain(|h| h.owner != tid && h.tid != tid);
        note_keyboard_owner(t);
    });
}

/// Tell llkeys.rs whose thread keys wait for.
fn note_keyboard_owner(t: &Table) {
    const WH_KEYBOARD_LL: i32 = 13;
    let newest = t
        .hooks
        .iter()
        .find(|h| h.id == WH_KEYBOARD_LL && h.tid == 0);
    super::llkeys::set_owner(newest.map_or(0, |h| h.owner));
}

/// The hooks of `id` that run on thread `tid`: its own, then the global ones, newest first in
/// each (server/hook.c get_first_hook: the thread's table, then the global table).
fn chain(id: i32, tid: u32) -> Vec<u32> {
    with_table(|t| {
        let local = t.hooks.iter().filter(|h| h.id == id && h.tid == tid);
        let global = t.hooks.iter().filter(|h| h.id == id && h.tid == 0);
        local.chain(global).map(|h| h.handle).collect()
    })
}

fn installed(handle: u32) -> Option<Hook> {
    with_table(|t| t.hooks.iter().find(|h| h.handle == handle).copied())
}

/// A HOOKPROC(int code, WPARAM, LPARAM) with the program's whole values and result.
fn call_hook(ctx: &mut Context, f: Cont, code: i32, w: u64, l: u64) -> u64 {
    #[cfg(feature = "x64")]
    if ctx.cpu.long_mode() {
        ctx.call_x64(f, &[u64::from(code as u32), w, l]);
        return ctx.cpu64.regs.rax;
    }
    ctx.call_guest(f, &[code as u32, w as u32, l as u32]).into()
}

/// Call the hook at `chain[at]` or the first still installed after it; 0 with none.
fn call_from(ctx: &mut Context, chain: Vec<u32>, mut at: usize, code: i32, w: u64, l: u64) -> u64 {
    let hook = loop {
        let Some(&h) = chain.get(at) else {
            return 0;
        };
        if let Some(hook) = installed(h) {
            break hook;
        }
        at = at.saturating_add(1);
    };
    if CALLS.with(|c| c.borrow().len()) >= MAX_DEPTH {
        log::warn!(
            "hook {:#x}: too many hooks called recursively, skipped",
            hook.handle
        );
        return 0;
    }
    let Some(f) = ctx.try_indirect32(hook.proc_) else {
        crate::guest::bad_pointer("hook procedure", hook.proc_);
        return 0;
    };
    let f: Cont = f;
    let _entered = Entered::push(Call { chain, at });
    call_hook(ctx, f, code, w, l)
}

/// A call on CALLS until this is dropped: also when the hook leaves by unwinding.
struct Entered(usize);

impl Entered {
    fn push(call: Call) -> Entered {
        CALLS.with(|c| {
            let mut calls = c.borrow_mut();
            let depth = calls.len();
            calls.push(call);
            Entered(depth)
        })
    }
}

impl Drop for Entered {
    fn drop(&mut self) {
        CALLS.with(|c| c.borrow_mut().truncate(self.0));
    }
}

/// Wine: dlls/win32u/hook.c call_hooks: the first hook of `id` for this thread, which may pass
/// the call on with CallNextHookEx; 0 when there is none.
/// Whether this thread has a hook of `id` (so a caller can skip building its arguments).
pub(crate) fn has_hooks(ctx: &Context, id: i32) -> bool {
    !chain(id, ctx.thread_id).is_empty()
}

pub(crate) fn call_hooks(ctx: &mut Context, id: i32, code: i32, w: u32, l: u32) -> u32 {
    let chain = chain(id, ctx.thread_id);
    if chain.is_empty() {
        return 0;
    }
    call_from(ctx, chain, 0, code, w.into(), l.into()) as u32
}

/// Wine: server/queue.c send_hook_ll_message and dlls/win32u/hook.c call_hooks: a low-level hook
/// (WH_KEYBOARD_LL, WH_MOUSE_LL) is global and runs on the thread that installed it. The ones
/// this thread installed, newest first (empty with none, so a caller can skip building its
/// arguments).
pub(crate) fn ll_chain(ctx: &Context, id: i32) -> Vec<u32> {
    let me = ctx.thread_id;
    let (mine, others) = with_table(|t| {
        let global = || t.hooks.iter().filter(|h| h.id == id && h.tid == 0);
        let mine = global()
            .filter(|h| h.owner == me)
            .map(|h| h.handle)
            .collect::<Vec<_>>();
        (mine, global().any(|h| h.owner != me))
    });
    if others {
        // (Wine sends the hook message to the installing thread and waits for its reply.)
        crate::faked::faked!(
            "user32",
            "low-level hook installed by another thread: not called for this thread's input"
        );
    }
    mine
}

/// Call a chain from `ll_chain` with HC_ACTION (Wine: the hook thread's call_hooks for a
/// MSG_HOOK_LL message); 0 with an empty chain.
pub(crate) fn call_ll_hooks(ctx: &mut Context, chain: Vec<u32>, w: u32, l: u32) -> u64 {
    const HC_ACTION: i32 = 0;
    call_from(ctx, chain, 0, HC_ACTION, w.into(), l.into())
}

/// Whether the first hook of `id` for this thread is a Unicode one (SetWindowsHookExW), for
/// arguments with strings; None with no hook.
pub(crate) fn first_is_unicode(ctx: &Context, id: i32) -> Option<bool> {
    let first = *chain(id, ctx.thread_id).first()?;
    installed(first).map(|h| h.unicode)
}

/// Wine: dlls/win32u/hook.c NtUserCallNextHookEx: the next hook after the one this thread is
/// in (the handle passed is ignored, as Wine's get_hook_info uses the thread's current hook);
/// 0 at the end of the chain or outside a hook.
pub(super) fn call_next(ctx: &mut Context, code: i32, w: u32, l: u32) -> u32 {
    call_next_wide(ctx, code, w.into(), l.into()) as u32
}

/// call_next with a 64-bit program's whole values and result.
pub(super) fn call_next_wide(ctx: &mut Context, code: i32, w: u64, l: u64) -> u64 {
    let Some((chain, at)) = CALLS.with(|c| c.borrow().last().map(|c| (c.chain.clone(), c.at)))
    else {
        return 0;
    };
    call_from(ctx, chain, at.saturating_add(1), code, w, l)
}

/// The hook this thread is in, for tests that tell hooks with one procedure apart.
#[cfg(test)]
pub(crate) fn current_hook() -> Option<u32> {
    CALLS.with(|c| c.borrow().last().and_then(|c| c.chain.get(c.at).copied()))
}
