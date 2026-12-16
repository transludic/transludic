// provenance-default: wine-informed (dlls/kernelbase/sync.c, dlls/kernel32/sync.c, dlls/ntdll/threadpool.c behaviour; the structure is this project's)
//! SignalObjectAndWait and the registered waits (RegisterWaitForSingleObjectEx, UnregisterWait)
//! Crysis imports. A registered wait is a thread of its own (Wine runs it on a thread-pool
//! thread) that waits on the object and a cancel event, and calls the guest's
//! WAITORTIMERCALLBACK(Context, TimerOrWaitFired) each time the object is signalled (FALSE) or
//! the timeout passes (TRUE), once with WT_EXECUTEONLYONCE.

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, Ordering},
};

use runtime::Context;

use crate::{
    HANDLE, Ptr,
    kernel32::{Object, lock, set_last_error},
};

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_IO_PENDING: u32 = 997;
const WAIT_OBJECT_0: u32 = 0;
const WAIT_TIMEOUT: u32 = 0x102;
const WAIT_FAILED: u32 = 0xffff_ffff;
const WT_EXECUTEONLYONCE: u32 = 8;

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
    /// The event UnregisterWait signals to end the wait thread.
    cancel: HANDLE,
    /// The wait thread's id.
    thread_id: AtomicU32,
    /// Set while the callback runs.
    in_callback: AtomicBool,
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
/// WT_EXECUTEONLYONCE; its handle, for UnregisterWait. An object that can't be waited on is
/// NULL with ERROR_INVALID_HANDLE. The other WT_ flags (which pool thread runs the callback)
/// change nothing here: every wait has its own thread.
// Wine: dlls/kernelbase/sync.c RegisterWaitForSingleObjectEx -> dlls/ntdll/threadpool.c
// RtlRegisterWait (TpSetWait: the callback gets the context and whether the wait timed out;
// WT_EXECUTEONLYONCE ends it after the first call)
#[win32_derive::dllexport]
pub fn RegisterWaitForSingleObjectEx(
    ctx: &mut Context,
    hObject: HANDLE,
    Callback: u32,
    Context_: u32,
    dwMilliseconds: u32,
    dwFlags: u32,
) -> HANDLE {
    if !super::event::waitable(hObject) {
        set_last_error(ERROR_INVALID_HANDLE);
        return HANDLE::null();
    }
    if dwFlags & !WT_EXECUTEONLYONCE != 0 {
        crate::faked::faked!(
            kind: "flag",
            "kernel32",
            "RegisterWaitForSingleObjectEx: WT_ thread-pool placement flags ignored (each wait has its own thread)"
        );
    }
    let cancel = super::CreateEventW(ctx, Ptr::new(0), true, false, Ptr::new(0));
    if cancel.is_null() {
        return HANDLE::null();
    }
    let wait = Arc::new(Wait {
        cancel,
        thread_id: AtomicU32::new(0),
        in_callback: AtomicBool::new(false),
    });
    waits().push((cancel.to_raw(), Arc::clone(&wait)));
    let once = dwFlags & WT_EXECUTEONLYONCE != 0;
    let w = Arc::clone(&wait);
    let name = format!("registered wait {:x}", hObject.to_raw());
    let (thread, id) = lock().create_thread(ctx, name, false, move |ctx| {
        loop {
            let r = super::event::wait_handles(ctx, &[hObject, w.cancel], false, dwMilliseconds);
            let fired = match r {
                WAIT_OBJECT_0 => 0u32,
                WAIT_TIMEOUT => 1,
                _ => break, // cancelled, or the object went away
            };
            w.in_callback.store(true, Ordering::Release);
            let f = ctx.indirect32(Callback);
            ctx.call_guest(f, &[Context_, fired]);
            w.in_callback.store(false, Ordering::Release);
            if once {
                break;
            }
        }
    });
    wait.thread_id.store(id, Ordering::Release);
    // The wait is found by its own handle; the thread's handle isn't the guest's.
    super::CloseHandle(ctx, thread);
    cancel
}

/// UnregisterWait: end the registered wait `WaitHandle`. TRUE, or, while its callback runs on
/// another thread, FALSE with ERROR_IO_PENDING (the wait still ends once the callback returns);
/// a handle that isn't a registered wait is FALSE with ERROR_INVALID_HANDLE.
// Wine: dlls/kernel32/sync.c UnregisterWait -> dlls/ntdll/threadpool.c RtlDeregisterWait
// (STATUS_PENDING while the callback runs, unless called from it); kernel32/tests/thread.c
// test_RegisterWaitForSingleObject (UnregisterWait(NULL): ERROR_INVALID_HANDLE)
#[win32_derive::dllexport]
pub fn UnregisterWait(ctx: &mut Context, WaitHandle: u32) -> bool {
    let Some(wait) = find(WaitHandle) else {
        set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    waits().retain(|(k, _)| *k != WaitHandle);
    super::SetEvent(ctx, wait.cancel);
    let busy = wait.in_callback.load(Ordering::Acquire)
        && wait.thread_id.load(Ordering::Acquire) != ctx.thread_id;
    // The cancel event is the wait thread's to wait on; it stays open (one small object per
    // registration) so a thread mid-wait never sees its handle vanish.
    if busy {
        set_last_error(ERROR_IO_PENDING);
        return false;
    }
    true
}
