// provenance-default: wine-informed (dlls/kernelbase/sync.c, dlls/kernel32/sync.c, dlls/ntdll/threadpool.c behaviour; the structure is this project's)
//! SignalObjectAndWait and the registered waits (RegisterWaitForSingleObjectEx, UnregisterWait)
//! Crysis imports. A registered wait is a thread of its own (Wine runs it on a thread-pool
//! thread) that waits on the object and a cancel event, and calls the guest's
//! WAITORTIMERCALLBACK(Context, TimerOrWaitFired) each time the object is signalled (FALSE) or
//! the timeout passes (TRUE), once with WT_EXECUTEONLYONCE.

use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};

use runtime::Context;

use crate::{
    HANDLE, Ptr, Uptr,
    guest::{read_ptr, write_handle, write_ptr},
    kernel32::{Object, lock, set_last_error},
};

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_IO_PENDING: u32 = 997;
const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const WAIT_OBJECT_0: u32 = 0;
const WAIT_OBJECT_1: u32 = 1;
const WAIT_TIMEOUT: u32 = 0x102;
const WAIT_FAILED: u32 = 0xffff_ffff;
const WT_EXECUTEONLYONCE: u32 = 8;
const SYNCHRONIZE: u32 = 0x0010_0000;
const INFINITE: u32 = u32::MAX;
const STD_INPUT_HANDLE: u32 = -10i32 as u32;
const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
const STD_ERROR_HANDLE: u32 = -12i32 as u32;
/// GetStdHandle's console handles (console.rs), which name no object.
const STD_PSEUDO_FIRST: u32 = 0xF11E_0001;
const STD_PSEUDO_LAST: u32 = 0xF11E_0003;

/// SignalObjectAndWait: signal `hObjectToSignal` (SetEvent an event, ReleaseMutex a mutex,
/// ReleaseSemaphore(1) a semaphore) and wait on `hObjectToWaitOn`, as one call. The wait
/// handle is checked first (nothing is signalled if it can't be waited on); an object that
/// can't be signalled, or a release that fails (a mutex not owned, a semaphore at its maximum),
/// is WAIT_FAILED with that error.
// Wine: dlls/kernelbase/sync.c SignalObjectAndWait -> NtSignalAndWaitForSingleObject
// (server/thread.c select_on SELECT_SIGNAL_AND_WAIT: the wait objects first, then
// signal_object, which refuses other objects with STATUS_OBJECT_TYPE_MISMATCH; Wine's
// kernel32/tests/sync.c test_signalandwait has a file handle fail with ERROR_INVALID_HANDLE)
#[win32_derive::dllexport]
pub fn SignalObjectAndWait(
    ctx: &mut Context,
    hObjectToSignal: HANDLE,
    hObjectToWaitOn: HANDLE,
    dwMilliseconds: u32,
    bAlertable: bool,
) -> u32 {
    if !super::event::waitable(hObjectToWaitOn) {
        set_last_error(ERROR_INVALID_HANDLE);
        return WAIT_FAILED;
    }
    enum Kind {
        Event,
        Mutex,
        Semaphore,
        Other,
    }
    let kind = match lock().objects.get(hObjectToSignal) {
        Some(Object::Event(_)) => Kind::Event,
        Some(Object::Mutex(_)) => Kind::Mutex,
        Some(Object::Semaphore(_)) => Kind::Semaphore,
        _ => Kind::Other,
    };
    let signalled = match kind {
        Kind::Event => super::SetEvent(ctx, hObjectToSignal),
        Kind::Mutex => super::ReleaseMutex(ctx, hObjectToSignal),
        Kind::Semaphore => super::ReleaseSemaphore(ctx, hObjectToSignal, 1, Ptr::new(0)),
        Kind::Other => {
            set_last_error(ERROR_INVALID_HANDLE);
            false
        }
    };
    if !signalled {
        return WAIT_FAILED; // (the release's own error)
    }
    super::WaitForSingleObjectEx(ctx, hObjectToWaitOn, dwMilliseconds, bAlertable)
}

/// One registered wait.
struct Wait {
    /// The event UnregisterWait signals to end the wait thread. The registration and the wait
    /// thread each hold a reference (closed by UnregisterWait and as the thread ends), so its
    /// value, the wait's handle, names nothing else while either needs it.
    cancel: HANDLE,
    /// The wait thread's id (set by the thread before its first wait).
    thread_id: AtomicU32,
    /// Whether the wait was unregistered and whether a callback is granted, decided together:
    /// as its wait returns, the thread grants a callback only if the wait isn't cancelled yet,
    /// and UnregisterWait cancels and sees a granted callback under the same lock, without
    /// waiting for the thread (Wine's TpSetWait(NULL), then RtlDeregisterWaitEx's pending and
    /// running callback counts).
    state: std::sync::Mutex<WaitState>,
}

#[derive(Default)]
struct WaitState {
    cancelled: bool,
    /// A callback was granted (the wait was satisfied or timed out before any cancel) and
    /// hasn't returned.
    running: bool,
    /// UnregisterWaitEx's completion event, to signal as the running callback returns (0: none).
    completion: u32,
}

impl Wait {
    fn state(&self) -> std::sync::MutexGuard<'_, WaitState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

/// The registered waits by their handle (the cancel event's value: a handle no other object
/// has while the wait lives).
static WAITS: std::sync::Mutex<Vec<(u32, Arc<Wait>)>> = std::sync::Mutex::new(Vec::new());

fn waits() -> std::sync::MutexGuard<'static, Vec<(u32, Arc<Wait>)>> {
    WAITS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn find(h: u32) -> Option<Arc<Wait>> {
    waits()
        .iter()
        .find(|(k, _)| *k == h)
        .map(|(_, w)| Arc::clone(w))
}

/// RegisterWaitForSingleObjectEx: a wait on `hObject` that calls `Callback(Context,
/// TimerOrWaitFired)` on a thread of its own each time the object is signalled (FALSE) or
/// `dwMilliseconds` pass without it (TRUE; INFINITE never times out), once with
/// WT_EXECUTEONLYONCE; its handle, for UnregisterWait. STD_INPUT_HANDLE, STD_OUTPUT_HANDLE and
/// STD_ERROR_HANDLE stand for the standard handles. The handle isn't checked: NULL is a wait
/// that never fires, and another handle that can't be waited on (or opened without SYNCHRONIZE)
/// only times out. A thread that
/// can't start is NULL with ERROR_NOT_ENOUGH_MEMORY. The other WT_ flags (which pool thread
/// runs the callback) change nothing here: every wait has its own thread.
// Wine: dlls/kernelbase/sync.c RegisterWaitForSingleObjectEx (normalize_std_handle) ->
// dlls/ntdll/threadpool.c RtlRegisterWait (no check of the handle; TpSetWait(NULL) queues no
// wait; waitqueue_thread_proc times a wait out before waiting on its handle, and a wait on a
// handle that can't be waited on never sees it signalled; the callback gets the context and
// whether the wait timed out; WT_EXECUTEONLYONCE ends it after the first call)
#[win32_derive::dllexport]
pub fn RegisterWaitForSingleObjectEx(
    ctx: &mut Context,
    hObject: HANDLE,
    Callback: u32,
    Context_: Uptr,
    dwMilliseconds: u32,
    dwFlags: u32,
) -> HANDLE {
    let hObject = match hObject.to_raw() {
        STD_INPUT_HANDLE | STD_OUTPUT_HANDLE | STD_ERROR_HANDLE => {
            HANDLE::from_raw(super::GetStdHandle(ctx, hObject.to_raw()))
        }
        _ => hObject,
    };
    register_wait(
        ctx,
        hObject,
        Callback,
        Context_,
        dwMilliseconds,
        dwFlags,
        None,
    )
}

/// RegisterWaitForSingleObject: RegisterWaitForSingleObjectEx's wait, its handle stored at
/// `phNewWaitObject`; TRUE, or FALSE when it can't start. Unlike the Ex function it takes the
/// handle as it is: the STD_*_HANDLE values aren't the standard handles here. (Missing, console.c
/// testWaitForConsoleInput failed it and then waited forever for the callback.)
// Wine: dlls/kernel32/sync.c RegisterWaitForSingleObject (RtlRegisterWait directly, with no
// normalize_std_handle; ntdll/threadpool.c RtlRegisterWait 3441-3445 stores *out while it holds
// waitqueue.cs, so no callback runs before the handle is there: here it's stored before the wait
// thread starts)
#[win32_derive::dllexport]
pub fn RegisterWaitForSingleObject(
    ctx: &mut Context,
    phNewWaitObject: Ptr<u32>,
    hObject: HANDLE,
    Callback: u32,
    Context_: Uptr,
    dwMilliseconds: u32,
    dwFlags: u32,
) -> bool {
    let out = Some(phNewWaitObject.addr);
    !register_wait(
        ctx,
        hObject,
        Callback,
        Context_,
        dwMilliseconds,
        dwFlags,
        out,
    )
    .is_null()
}

/// The wait both RegisterWaitForSingleObject functions start (hObject already resolved); with
/// `out`, its handle is stored there, and the wait registered, before the wait thread starts (an
/// unwritable or NULL `out` is ERROR_NOACCESS, with no wait; if the thread can't start, `out` is
/// put back as it was).
fn register_wait(
    ctx: &mut Context,
    hObject: HANDLE,
    Callback: u32,
    Context_: Uptr,
    dwMilliseconds: u32,
    dwFlags: u32,
    out: Option<u32>,
) -> HANDLE {
    if dwFlags & !WT_EXECUTEONLYONCE != 0 {
        crate::faked::faked!(
            kind: "flag",
            "kernel32",
            "RegisterWaitForSingleObjectEx: WT_ thread-pool placement flags ignored (each wait has its own thread)"
        );
    }
    // What the thread waits on besides its cancel event, and for how long.
    // A handle opened without SYNCHRONIZE (OpenMutex(GENERIC_READ | GENERIC_WRITE)): its wait
    // fails with ERROR_ACCESS_DENIED, so the object is never seen signalled and only the timeout
    // fires; the check is on the guest's handle, before it is resolved to the object's own.
    // Wine: TpSetWait duplicates it with DUPLICATE_SAME_ACCESS, waitqueue_thread_proc's
    // NtWaitForMultipleObjects fails (server/thread.c get_handle_obj(handle, SYNCHRONIZE)) and
    // only its timeout check, made before the wait, ever fires it.
    let no_sync = lock()
        .objects
        .alias_access(hObject)
        .is_some_and(|a| a & SYNCHRONIZE == 0);
    let (object, ms) = if hObject.is_null() {
        (None, INFINITE)
    } else if no_sync {
        log::warn!(
            "RegisterWaitForSingleObjectEx({:#x}): opened without SYNCHRONIZE; only the timeout fires (as Wine)",
            hObject.to_raw()
        );
        (None, dwMilliseconds)
    } else if super::event::waitable(hObject) {
        // The registration's own reference to the object, on its own handle (not an alias the
        // guest may close), held until the thread ends: closing the guest's handle meanwhile
        // doesn't end the object under the wait. Wine: dlls/ntdll/threadpool.c
        // TpSetWait -> NtDuplicateObject(DUPLICATE_SAME_ACCESS) of the wait's handle (issue 1989).
        // (By its key: for a console handle, the key of the input event behind it.)
        let own = super::event::keys_for_wait(&[hObject])
            .and_then(|keys| keys.first().copied())
            .unwrap_or(hObject);
        super::add_ref(own);
        (Some(own), dwMilliseconds)
    } else if lock().objects.get(hObject).is_some()
        || (STD_PSEUDO_FIRST..=STD_PSEUDO_LAST).contains(&hObject.to_raw())
    {
        // A file, pipe, mailslot or console handle: Windows signals these (an I/O completing,
        // console input pending); here nothing can wait on them (issue 1988).
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "RegisterWaitForSingleObjectEx: a file, pipe or console handle is never signalled; only the timeout fires"
        );
        (None, dwMilliseconds)
    } else {
        log::warn!(
            "RegisterWaitForSingleObjectEx({:#x}): not a waitable object; only the timeout fires (as Wine)",
            hObject.to_raw()
        );
        (None, dwMilliseconds)
    };
    let cancel = super::CreateEventW(ctx, Ptr::new(0), true, false, Ptr::new(0));
    if cancel.is_null() {
        return HANDLE::null();
    }
    // Wine stores *out and registers the wait together, before any callback can run, and leaves
    // *out alone when it fails (threadpool.c RtlRegisterWait 3441-3445): *out's old value, to
    // put back if the thread doesn't start. A NULL out, where Wine faults, is ERROR_NOACCESS.
    let mut saved = None;
    if let Some(out) = out {
        // (A HANDLE: 8 bytes in a 64-bit program.)
        match read_ptr(ctx, out) {
            Some(old) if write_handle(ctx, out, cancel.to_raw()) => {
                saved = Some((out, old));
            }
            _ => {
                crate::guest::bad_pointer("RegisterWaitForSingleObject", out);
                super::event::close(cancel);
                set_last_error(998); // ERROR_NOACCESS
                return HANDLE::null();
            }
        }
    }
    let wait = Arc::new(Wait {
        cancel,
        thread_id: AtomicU32::new(0),
        state: std::sync::Mutex::new(WaitState::default()),
    });
    // The wait thread's own reference to the cancel event.
    super::add_ref(cancel);
    let once = dwFlags & WT_EXECUTEONLYONCE != 0;
    let w = Arc::clone(&wait);
    // Found by its handle (UnregisterWait from the callback) before the thread starts.
    waits().push((cancel.to_raw(), wait));
    let name = format!("registered wait {:x}", hObject.to_raw());
    let (thread, _) = lock().create_thread(ctx, name, false, move |ctx| {
        w.thread_id.store(ctx.thread_id, Ordering::Release);
        #[cfg(any(test, feature = "test-util"))]
        if let Some(f) = *TEST_HOOK.lock().unwrap() {
            f();
        }
        // The cancel event first: an object that stays signalled can't hide it.
        let handles: Vec<HANDLE> = std::iter::once(w.cancel).chain(object).collect();
        loop {
            if w.state().cancelled {
                break;
            }
            let r = super::event::wait_keys(ctx, &handles, false, ms);
            // A satisfied wait (the object claimed: an auto-reset event reset, a mutex owned) or
            // a timeout grants its callback here, unless UnregisterWait came first: a callback
            // granted before it still runs, and UnregisterWait reports ERROR_IO_PENDING (issue
            // 1987); one that comes out of its wait after it is dropped, the object consumed.
            // Wine: dlls/ntdll/threadpool.c waitqueue_thread_proc submits a signalled wait only
            // if its update_serial still matches (TpSetWait(NULL) changes it), under
            // waitqueue.cs, as TpSetWait takes it; RtlDeregisterWaitEx counts what was
            // submitted.
            let granted = matches!(r, WAIT_OBJECT_1 | WAIT_TIMEOUT);
            {
                let mut s = w.state();
                if s.cancelled {
                    break;
                }
                s.running = granted;
            }
            #[cfg(test)]
            if let Some(f) = *AFTER_WAIT.lock().unwrap() {
                f(ctx);
            }
            let fired = match r {
                // Unregistered: also reached with cancelled false when the guest signals or
                // closes the returned wait handle, which is the cancel event itself (a stale
                // WAITS entry is left).
                WAIT_OBJECT_0 => break,
                WAIT_OBJECT_1 => 0u32,
                WAIT_TIMEOUT => 1,
                _ => {
                    // WAIT_FAILED (not expected: the registration holds the object, waited on
                    // through a handle with full access) or WAIT_ABANDONED_0 + 1 (an abandoned
                    // mutex).
                    crate::faked::faked!(
                        kind: "differs",
                        "kernel32",
                        "RegisterWaitForSingleObjectEx: a wait that fails or is abandoned ends, with no callback"
                    );
                    log::warn!(
                        "registered wait on {:#x}: wait result {r:#x}; the wait ends",
                        hObject.to_raw()
                    );
                    break;
                }
            };
            let f = ctx.indirect32(Callback);
            super::thread::call_with_values(ctx, f, &[Context_.0, fired.into()]);
            let completion = {
                let mut s = w.state();
                s.running = false;
                std::mem::take(&mut s.completion)
            };
            if completion != 0 {
                super::SetEvent(ctx, HANDLE::from_raw(completion));
            }
            // (UnregisterWaitEx may be waiting for this.)
            crate::gil::signal();
            if once {
                break;
            }
            // An object that stays signalled satisfies the next wait at once, without handing
            // over the turn: let a waiting thread run between callbacks, as the time slice
            // would (issue 1986). (No state lock is held here.)
            crate::gil::yield_now();
        }
        if let Some(o) = object {
            super::event::release(o);
        }
        super::event::release(w.cancel);
    });
    if thread.is_null() {
        // Nothing will wait: no handle (create_thread set ERROR_NOT_ENOUGH_MEMORY), and both
        // references to the cancel event go, with its registration, as does the one taken on the
        // object, and `out` is as it was.
        waits().retain(|(k, _)| *k != cancel.to_raw());
        if let Some((out, old)) = saved {
            write_ptr(ctx, out, old);
        }
        super::event::release(cancel);
        super::event::close(cancel);
        if let Some(o) = object {
            super::event::release(o);
        }
        set_last_error(ERROR_NOT_ENOUGH_MEMORY);
        return HANDLE::null();
    }
    // The wait is found by its own handle; the thread's handle isn't the guest's.
    super::CloseHandle(ctx, thread);
    cancel
}

/// Tests: run at the top of each wait thread (to install its ON_CALLBACK).
#[cfg(any(test, feature = "test-util"))]
pub(super) static TEST_HOOK: std::sync::Mutex<Option<fn()>> = std::sync::Mutex::new(None);

/// Tests: set `TEST_HOOK` from split-out leaf crates built with `test-util`.
#[cfg(any(test, feature = "test-util"))]
pub fn set_waitreg_test_hook(hook: Option<fn()>) {
    *TEST_HOOK.lock().unwrap() = hook;
}

/// Tests: run on the wait thread as each wait returns, before its result is acted on.
#[cfg(test)]
pub(super) static AFTER_WAIT: std::sync::Mutex<Option<fn(&mut Context)>> =
    std::sync::Mutex::new(None);

/// Tests: whether registered wait `h`'s callback isn't running.
#[cfg(test)]
pub(super) fn idle(h: u32) -> bool {
    find(h).is_some_and(|w| !w.state().running)
}

/// Tests: how many waits are registered.
#[cfg(test)]
pub(super) fn registered() -> usize {
    waits().len()
}

/// UnregisterWait: end the registered wait `WaitHandle`, without waiting for its thread; no
/// callback is granted after it. TRUE, or, while a callback granted before it is pending or
/// running on another thread, FALSE with ERROR_IO_PENDING (the wait still ends once the
/// callback returns); a handle that isn't a registered wait is FALSE with ERROR_INVALID_HANDLE.
/// From the callback itself: TRUE (Windows; Wine's test marks it todo_wine).
// Wine: dlls/kernel32/sync.c UnregisterWait -> dlls/ntdll/threadpool.c RtlDeregisterWait
// (TpSetWait(NULL), then STATUS_PENDING while a callback is pending or running);
// kernel32/tests/thread.c test_RegisterWaitForSingleObject (UnregisterWait(NULL):
// ERROR_INVALID_HANDLE; from the callback: TRUE)
#[win32_derive::dllexport]
pub fn UnregisterWait(ctx: &mut Context, WaitHandle: u32) -> bool {
    unregister(ctx, WaitHandle, 0)
}

/// UnregisterWait, leaving `completion` (an event, 0 none) to the wait thread if a callback is
/// running: the thread signals it as the callback returns.
fn unregister(ctx: &mut Context, WaitHandle: u32, completion: u32) -> bool {
    let Some(wait) = find(WaitHandle) else {
        set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    waits().retain(|(k, _)| *k != WaitHandle);
    let own_thread = wait.thread_id.load(Ordering::Acquire) == ctx.thread_id;
    // A callback granted as the wait is cancelled (decided under the same lock: the thread
    // grants none after this). Nothing here waits for the thread, which may be held anywhere
    // (a timer callback run inside its wait, a TerminateThread).
    let was_running = {
        let mut s = wait.state();
        s.cancelled = true;
        if s.running {
            s.completion = completion;
        }
        s.running
    };
    // (The thread's own reference keeps the event while it runs.)
    super::SetEvent(ctx, wait.cancel);
    let busy = !own_thread && was_running;
    super::event::close(wait.cancel);
    if busy {
        set_last_error(ERROR_IO_PENDING);
        return false;
    }
    true
}

/// UnregisterWaitEx: as UnregisterWait with a NULL completion event. With INVALID_HANDLE_VALUE
/// it waits for a callback running on another thread, and is then TRUE. An event is signalled
/// once no callback runs: at once (TRUE), or as the running one returns (FALSE with
/// ERROR_IO_PENDING on another thread).
// Wine: its test dlls/ntdll/tests/threadpool.c (RtlDeregisterWaitEx with NULL, INVALID_HANDLE_VALUE
// and an event, before the wait expired, after it and while the callback runs).
#[win32_derive::dllexport]
pub fn UnregisterWaitEx(ctx: &mut Context, WaitHandle: u32, CompletionEvent: u32) -> bool {
    let Some(wait) = find(WaitHandle) else {
        set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    // A TRUE leaves the last error as it was (w64_review1_wine_probe.txt), whatever failed on
    // the way: the unregistering with its callback running, a CompletionEvent that is no event.
    let before = crate::last_error::read_last_error(ctx);
    if CompletionEvent == u32::MAX {
        // Not done: a callback runs on another thread.
        if !unregister(ctx, WaitHandle, 0) && crate::gil::threaded() {
            let _ = crate::gil::wait_until(None, || (!wait.state().running).then_some(()), || None);
        }
        set_last_error(before);
        return true;
    }
    let done = unregister(ctx, WaitHandle, CompletionEvent);
    // (Read after unregistering: a callback that already returned took no event with it.)
    let pending = wait.state().completion != 0;
    if CompletionEvent != 0 && !pending && done {
        super::SetEvent(ctx, HANDLE::from_raw(CompletionEvent));
    }
    if done {
        set_last_error(before);
    }
    done
}
