//! Registered waits (waitreg.rs), the crysk32c review's round-2 findings (issues 1986-1989), and
//! Wine's unregister-from-the-callback loop. Expected values come from Wine's
//! kernel32/tests/thread.c test_RegisterWaitForSingleObject and dlls/ntdll/threadpool.c, each
//! cited.

use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

use runtime::Context;

use super::{last_error, set_last_error};
use crate::{HANDLE, Ptr};

/// A context with kernel32's state and a process heap, as thread creation needs (tests_k32c.rs).
fn thread_context() -> Context {
    let ctx = crate::test_util::context_with(0x800_0000);
    super::init_state(0x40_0000, 0..0);
    {
        let mut m = super::mappings();
        m.set_limit(0x800_0000);
        assert!(m.reserve_at("null".into(), 0, 0x10000));
        assert!(m.reserve_at("heap".into(), 0x20_0000, 0x4_0000));
    }
    super::lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x4_0000);
    *super::waitreg::TEST_HOOK.lock().unwrap() = Some(install_callback);
    ctx
}

/// What each callback does: set the event it is given (Wine's signaled_function); count, and
/// unregister its own wait from inside at LIMIT callbacks (a callback that never hands over);
/// or Wine's unregister_function (UnregisterWait of its own handle, then set the event).
const SIGNAL: u32 = 0;
const SPIN: u32 = 1;
const UNREGISTER: u32 = 2;
static MODE: AtomicU32 = AtomicU32::new(SIGNAL);
const LIMIT: u32 = 100_000;
static COUNT: AtomicU32 = AtomicU32::new(0);
/// The wait's handle as RegisterWaitForSingleObjectEx returned it (u32::MAX before that).
static WAIT_H: AtomicU32 = AtomicU32::new(u32::MAX);
/// What UNREGISTER callbacks saw: (wait handle, UnregisterWait's result, its last error).
static UNREGISTERED: std::sync::Mutex<Vec<(u32, bool, u32)>> = std::sync::Mutex::new(Vec::new());
/// The AFTER_WAIT hook's event (set as a wait returns; 0: the hook does nothing).
static AFTER_WAIT_EVENT: AtomicU32 = AtomicU32::new(0);

fn install_callback() {
    crate::test_util::ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
            let event = HANDLE::from_raw(a[0]);
            match MODE.load(SeqCst) {
                SIGNAL => {
                    super::SetEvent(ctx, event);
                }
                SPIN => {
                    if COUNT.fetch_add(1, SeqCst) + 1 == LIMIT {
                        assert!(super::UnregisterWait(ctx, WAIT_H.load(SeqCst)));
                        super::SetEvent(ctx, event);
                    }
                }
                _ => {
                    let h = WAIT_H.load(SeqCst);
                    set_last_error(0);
                    let ok = super::UnregisterWait(ctx, h);
                    UNREGISTERED.lock().unwrap().push((h, ok, last_error()));
                    super::SetEvent(ctx, event);
                }
            }
        }))
    });
}

/// AFTER_WAIT: tell the test the wait returned, then hold the thread there a while.
fn after_wait(ctx: &mut Context) {
    let started = AFTER_WAIT_EVENT.swap(0, SeqCst);
    if started != 0 {
        super::SetEvent(ctx, HANDLE::from_raw(started));
        super::Sleep(ctx, 200);
    }
}

fn wait_until(ctx: &mut Context, what: &str, mut done: impl FnMut() -> bool) {
    for _ in 0..1000 {
        if done() {
            return;
        }
        super::Sleep(ctx, 10);
    }
    panic!("timed out waiting for {what}");
}

fn event(ctx: &mut Context, manual: bool, set: bool) -> HANDLE {
    super::CreateEventW(ctx, Ptr::new(0), manual, set, Ptr::new(0))
}

// Issue 1986. A wait on an object that stays signalled (a manual-reset event, no
// WT_EXECUTEONLYONCE) is satisfied again at once after each callback; a callback that never
// hands over must still let a waiting thread have its turn between callbacks, as Windows'
// pre-emptive scheduler does. The main thread's 1 ms Sleep comes back long before LIMIT
// callbacks.
#[test]
fn signalled_wait_does_not_starve_others() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::signalled_wait_does_not_starve_others"),
        || {
            let mut ctx = thread_context();
            let ctx = &mut ctx;
            MODE.store(SPIN, SeqCst);
            let handle = event(ctx, true, true);
            let done = event(ctx, false, false);
            let w = super::RegisterWaitForSingleObjectEx(
                ctx,
                handle,
                crate::test_util::CALLBACK_2,
                done.to_raw(),
                u32::MAX,
                0,
            );
            assert!(!w.is_null());
            WAIT_H.store(w.to_raw(), SeqCst);
            super::Sleep(ctx, 1);
            let seen = COUNT.load(SeqCst);
            assert!(seen > 0, "the wait thread never ran");
            assert!(
                seen < LIMIT,
                "the main thread got no turn until the wait ended ({seen} callbacks)"
            );
            assert_eq!(super::WaitForSingleObject(ctx, done, 30_000), 0);
        },
    );
}

// Issue 1987. Wine: dlls/ntdll/threadpool.c RtlDeregisterWaitEx (TpSetWait(NULL) cancels no
// callback already submitted; STATUS_PENDING while one is pending or running), kernel32's
// UnregisterWait -> FALSE, ERROR_IO_PENDING. A wait satisfied by an auto-reset event (which
// the wait reset) before UnregisterWait: its callback still runs, and UnregisterWait says so.
#[test]
fn granted_callback_survives_unregister() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::granted_callback_survives_unregister"),
        || {
            let mut ctx = thread_context();
            let ctx = &mut ctx;
            *super::waitreg::AFTER_WAIT.lock().unwrap() = Some(after_wait);
            let handle = event(ctx, false, false);
            let complete = event(ctx, false, false);
            let started = event(ctx, false, false);
            AFTER_WAIT_EVENT.store(started.to_raw(), SeqCst);
            let w = super::RegisterWaitForSingleObjectEx(
                ctx,
                handle,
                crate::test_util::CALLBACK_2,
                complete.to_raw(),
                u32::MAX,
                8,
            );
            assert!(!w.is_null());
            assert!(super::SetEvent(ctx, handle));
            assert_eq!(super::WaitForSingleObject(ctx, started, 5000), 0);
            // The wait has claimed the event; its thread hasn't acted on it yet.
            set_last_error(0);
            let r = super::UnregisterWait(ctx, w.to_raw());
            assert_eq!((r, last_error()), (false, 997));
            assert_eq!(super::WaitForSingleObject(ctx, complete, 5000), 0);
            // (The event stays reset: the wait consumed it.)
            assert_eq!(super::WaitForSingleObject(ctx, handle, 0), 0x102);
        },
    );
}

// Issue 1988. A pipe end and the console's output handle can't be waited on here (Windows
// signals them as I/O completes or input arrives): only the timeout fires (TRUE), and the
// difference is in the faked registry.
#[test]
fn file_and_console_waits_are_faked() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::file_and_console_waits_are_faked"),
        || {
            let mut ctx = thread_context();
            let ctx = &mut ctx;
            MODE.store(SIGNAL, SeqCst);
            let complete = event(ctx, false, false);
            let (rd, wr) = (0x3000u32, 0x3004u32);
            assert!(super::CreatePipe(ctx, rd, wr, 0, 0));
            let read_end = HANDLE::from_raw(ctx.memory.read::<u32>(rd));
            let stdout = HANDLE::from_raw(super::GetStdHandle(ctx, -11i32 as u32));
            for h in [read_end, stdout] {
                let w = super::RegisterWaitForSingleObjectEx(
                    ctx,
                    h,
                    crate::test_util::CALLBACK_2,
                    complete.to_raw(),
                    0,
                    8,
                );
                assert!(!w.is_null());
                assert_eq!(super::WaitForSingleObject(ctx, complete, 5000), 0);
                wait_until(ctx, "the callback to finish", || {
                    super::waitreg::idle(w.to_raw())
                });
                assert!(super::UnregisterWait(ctx, w.to_raw()));
            }
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(kind, area, what, n)| *kind == "differs"
                        && *area == "kernel32"
                        && what.contains("file, pipe or console")
                        && *n >= 2),
                "{:?}",
                crate::faked::snapshot()
            );
        },
    );
}

// Issue 1989. Wine: dlls/ntdll/threadpool.c TpSetWait duplicates the wait's handle
// (NtDuplicateObject, DUPLICATE_SAME_ACCESS) and waits on the duplicate until the wait ends, so
// the guest closing its handle doesn't end a repeating wait: the object still satisfies it,
// again and again, and goes once the wait is unregistered.
#[test]
fn registration_holds_its_object() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::registration_holds_its_object"),
        || {
            let mut ctx = thread_context();
            let ctx = &mut ctx;
            MODE.store(SIGNAL, SeqCst);
            let handle = event(ctx, false, false);
            let complete = event(ctx, false, false);
            let w = super::RegisterWaitForSingleObjectEx(
                ctx,
                handle,
                crate::test_util::CALLBACK_2,
                complete.to_raw(),
                u32::MAX,
                0,
            );
            assert!(!w.is_null());
            assert!(super::CloseHandle(ctx, handle));
            // (Handles here are their objects' keys: the registration's reference is reached
            // through the same value.)
            for round in 0..2 {
                assert!(super::SetEvent(ctx, handle), "round {round}");
                assert_eq!(super::WaitForSingleObject(ctx, complete, 5000), 0);
                wait_until(ctx, "the callback to finish", || {
                    super::waitreg::idle(w.to_raw())
                });
            }
            assert!(super::UnregisterWait(ctx, w.to_raw()));
            wait_until(ctx, "the object to go", || {
                super::lock().objects.get(handle).is_none()
            });
        },
    );
}

// Wine: kernel32/tests/thread.c test_RegisterWaitForSingleObject, the unregister_function
// loop: 100 times, a signalled manual-reset event and a WT_EXECUTEONLYONCE |
// WT_EXECUTEINWAITTHREAD wait whose callback sees its own wait handle (the callback runs after
// the handle is returned, "sequentially consistent with the wait handle return") and
// unregisters it: TRUE (Windows; todo_wine in Wine).
#[test]
fn unregister_from_the_callback() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::unregister_from_the_callback"),
        || {
            let mut ctx = thread_context();
            let ctx = &mut ctx;
            MODE.store(UNREGISTER, SeqCst);
            let handle = event(ctx, true, true);
            let complete = event(ctx, false, false);
            for i in 0..100 {
                assert!(super::SetEvent(ctx, handle));
                WAIT_H.store(u32::MAX, SeqCst);
                let w = super::RegisterWaitForSingleObjectEx(
                    ctx,
                    handle,
                    crate::test_util::CALLBACK_2,
                    complete.to_raw(),
                    u32::MAX,
                    8 | 4,
                );
                assert!(!w.is_null());
                WAIT_H.store(w.to_raw(), SeqCst);
                assert_eq!(super::WaitForSingleObject(ctx, complete, 5000), 0, "{i}");
                let seen = UNREGISTERED.lock().unwrap().last().copied();
                assert_eq!(seen, Some((w.to_raw(), true, 0)), "{i}");
            }
            assert_eq!(UNREGISTERED.lock().unwrap().len(), 100);
        },
    );
}
