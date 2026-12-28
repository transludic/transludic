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
/// Guest address where `RegisterWaitForSingleObject` stores the wait handle before starting
/// the wait thread (u32::MAX before that), matching Wine's `test_RegisterWaitForSingleObject`.
const WAIT_SLOT: u32 = 0x3120;
/// What UNREGISTER callbacks saw: (wait handle, UnregisterWait's result, its last error).
static UNREGISTERED: std::sync::Mutex<Vec<(u32, bool, u32)>> = std::sync::Mutex::new(Vec::new());
/// The AFTER_WAIT hook's event (set as a wait returns; 0: the hook does nothing).
static AFTER_WAIT_EVENT: AtomicU32 = AtomicU32::new(0);
/// The event the AFTER_WAIT hook then holds its thread on, until the test sets it.
static AFTER_WAIT_RELEASE: AtomicU32 = AtomicU32::new(0);
/// SPIN: the event the first callback sets (0: none).
static FIRST: AtomicU32 = AtomicU32::new(0);
/// SIGNAL: the last callback's TimerOrWaitFired (u32::MAX before any).
static FIRED: AtomicU32 = AtomicU32::new(u32::MAX);
/// The CALLBACK_A timer (a winmm timeSetEvent callback, run inside a wait): it sets
/// TIMER_ENTERED, enters the critical section at CS, leaves it and sets TIMER_DONE.
const CS: u32 = 0x3100;
static TIMER_ENTERED: AtomicU32 = AtomicU32::new(0);
static TIMER_DONE: AtomicU32 = AtomicU32::new(0);

fn install_callback() {
    crate::test_util::ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, addr, a| {
            if addr == crate::test_util::CALLBACK_A {
                super::SetEvent(ctx, HANDLE::from_raw(TIMER_ENTERED.load(SeqCst)));
                super::EnterCriticalSection(ctx, CS);
                super::LeaveCriticalSection(ctx, CS);
                super::SetEvent(ctx, HANDLE::from_raw(TIMER_DONE.load(SeqCst)));
                return;
            }
            let event = HANDLE::from_raw(a[0]);
            match MODE.load(SeqCst) {
                SIGNAL => {
                    FIRED.store(a[1], SeqCst);
                    super::SetEvent(ctx, event);
                }
                SPIN => {
                    let n = COUNT.fetch_add(1, SeqCst) + 1;
                    if n == 1 {
                        super::SetEvent(ctx, HANDLE::from_raw(FIRST.load(SeqCst)));
                    }
                    if n == LIMIT {
                        assert!(super::UnregisterWait(
                            ctx,
                            ctx.memory.read::<u32>(WAIT_SLOT)
                        ));
                        super::SetEvent(ctx, event);
                    }
                }
                _ => {
                    let h = ctx.memory.read::<u32>(WAIT_SLOT);
                    set_last_error(0);
                    let ok = super::UnregisterWait(ctx, h);
                    UNREGISTERED.lock().unwrap().push((h, ok, last_error()));
                    super::SetEvent(ctx, event);
                }
            }
        }))
    });
}

/// AFTER_WAIT: tell the test the wait returned, then hold the thread there until the test
/// releases it (an event, not a Sleep: a freeze longer than the Sleep let the callback finish
/// before the test's UnregisterWait).
fn after_wait(ctx: &mut Context) {
    let started = AFTER_WAIT_EVENT.swap(0, SeqCst);
    if started != 0 {
        super::SetEvent(ctx, HANDLE::from_raw(started));
        let release = HANDLE::from_raw(AFTER_WAIT_RELEASE.load(SeqCst));
        super::WaitForSingleObject(ctx, release, INFINITE);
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

/// Every liveness wait in this file (an event another thread will set) is INFINITE, or counts
/// iterations (wait_until), with no wall-clock budget of its own: a test job can be frozen whole
/// for minutes (tools/quiet.sh froze dxbulk.slice, where buildq runs the gates, before deusex-web
/// a8079af1), and a wait whose timeout ran out while frozen returned WAIT_TIMEOUT at the thaw,
/// before the thread that sets the event got a turn (issue 2352). A real hang is ended by
/// in_own_process's watchdog (300 s, wall-clock). The other waits are 0 ms polls of a state
/// already settled, and the registered waits' own timeouts (0, 200 ms) are what those tests check;
/// a freeze only makes them fire later. What each test checks is unchanged.
const INFINITE: u32 = u32::MAX;

fn event(ctx: &mut Context, manual: bool, set: bool) -> HANDLE {
    super::CreateEventW(ctx, Ptr::new(0), manual, set, Ptr::new(0))
}

// Issue 1986. A wait on an object that stays signalled (a manual-reset event, no
// WT_EXECUTEONLYONCE) is satisfied again at once after each callback; a callback that never
// hands over must still let a waiting thread have its turn between callbacks, as Windows'
// pre-emptive scheduler does. The main thread's wait for the first callback comes back long
// before LIMIT callbacks (issue 2033: it waits on that callback's signal, not a 1 ms Sleep that
// could end before the wait thread ran at all).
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
            let first = event(ctx, true, false);
            FIRST.store(first.to_raw(), SeqCst);
            ctx.memory.write::<u32>(WAIT_SLOT, u32::MAX);
            assert!(super::RegisterWaitForSingleObject(
                ctx,
                Ptr::new(WAIT_SLOT),
                handle,
                crate::test_util::CALLBACK_2,
                done.to_raw().into(),
                u32::MAX,
                0,
            ));
            let w = HANDLE::from_raw(ctx.memory.read::<u32>(WAIT_SLOT));
            assert!(!w.is_null());
            assert_eq!(super::WaitForSingleObject(ctx, first, INFINITE), 0);
            let seen = COUNT.load(SeqCst);
            assert!(seen > 0, "the wait thread never ran");
            assert!(
                seen < LIMIT,
                "the main thread got no turn until the wait ended ({seen} callbacks)"
            );
            assert_eq!(super::WaitForSingleObject(ctx, done, INFINITE), 0);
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
            let release = event(ctx, true, false);
            AFTER_WAIT_RELEASE.store(release.to_raw(), SeqCst);
            AFTER_WAIT_EVENT.store(started.to_raw(), SeqCst);
            let w = super::RegisterWaitForSingleObjectEx(
                ctx,
                handle,
                crate::test_util::CALLBACK_2,
                complete.to_raw().into(),
                u32::MAX,
                8,
            );
            assert!(!w.is_null());
            assert!(super::SetEvent(ctx, handle));
            assert_eq!(super::WaitForSingleObject(ctx, started, INFINITE), 0);
            // The wait has claimed the event and been granted it (AFTER_WAIT runs after the
            // grant decision), so UnregisterWait reports ERROR_IO_PENDING.
            set_last_error(0);
            let r = super::UnregisterWait(ctx, w.to_raw());
            assert_eq!((r, last_error()), (false, 997));
            assert!(super::SetEvent(ctx, release));
            assert_eq!(super::WaitForSingleObject(ctx, complete, INFINITE), 0);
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
                    complete.to_raw().into(),
                    0,
                    8,
                );
                assert!(!w.is_null());
                assert_eq!(super::WaitForSingleObject(ctx, complete, INFINITE), 0);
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
// the guest closing its handle doesn't end a repeating wait: the object, signalled through a
// second handle (DuplicateHandle before the close; SetEvent on a closed handle is
// ERROR_INVALID_HANDLE on Windows), still satisfies it again and again, outlives the guest's
// last handle while the wait holds it, and goes once the wait is unregistered.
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
                complete.to_raw().into(),
                u32::MAX,
                0,
            );
            assert!(!w.is_null());
            let (me, dup_at) = (u32::MAX, 0x3200); // GetCurrentProcess()
            assert!(super::DuplicateHandle(
                ctx,
                me,
                handle.to_raw(),
                me,
                dup_at,
                0,
                false,
                2 // DUPLICATE_SAME_ACCESS
            ));
            let dup = HANDLE::from_raw(ctx.memory.read::<u32>(dup_at));
            assert!(!dup.is_null());
            // (Windows hands out a new handle value; here a duplicate is the same handle with
            // one more reference to the object: a faked! "differs" in process.rs DuplicateHandle
            // ("DuplicateHandle of an event, semaphore or thread"). Either way it stays open
            // once the first is closed.)
            assert!(super::CloseHandle(ctx, handle));
            for round in 0..2 {
                assert!(super::SetEvent(ctx, dup), "round {round}");
                assert_eq!(super::WaitForSingleObject(ctx, complete, INFINITE), 0);
                wait_until(ctx, "the callback to finish", || {
                    super::waitreg::idle(w.to_raw())
                });
            }
            assert!(super::CloseHandle(ctx, dup));
            // (Handles here are their objects' keys: the registration's own reference.)
            assert!(super::lock().objects.get(handle).is_some());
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
                ctx.memory.write::<u32>(WAIT_SLOT, u32::MAX);
                assert!(super::RegisterWaitForSingleObject(
                    ctx,
                    Ptr::new(WAIT_SLOT),
                    handle,
                    crate::test_util::CALLBACK_2,
                    complete.to_raw().into(),
                    u32::MAX,
                    8 | 4,
                ));
                let w = HANDLE::from_raw(ctx.memory.read::<u32>(WAIT_SLOT));
                assert!(!w.is_null());
                assert_eq!(
                    super::WaitForSingleObject(ctx, complete, INFINITE),
                    0,
                    "{i}"
                );
                let seen = UNREGISTERED.lock().unwrap().last().copied();
                assert_eq!(seen, Some((w.to_raw(), true, 0)), "{i}");
            }
            assert_eq!(UNREGISTERED.lock().unwrap().len(), 100);
        },
    );
}

// Review round 1 of crysk32d, finding 1. Wine: dlls/ntdll/threadpool.c RtlDeregisterWaitEx
// (without a completion event) never waits: TpSetWait(NULL), then STATUS_PENDING only while a
// callback of the wait is pending or running, else STATUS_SUCCESS; kernel32's UnregisterWait
// -> TRUE. Windows runs winmm timer callbacks on its own timer thread; here the wait thread
// runs a due one inside its wait. Thread A holds a critical section that such a timer callback
// needs and unregisters the wait: the call returns TRUE (no wait callback was granted) at once.
// Before the fix it waited for the wait thread to leave its wait, which it never did.
#[test]
fn unregister_does_not_wait_for_the_wait_thread() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::unregister_does_not_wait_for_the_wait_thread"
        ),
        || {
            let mut ctx = thread_context();
            let ctx = &mut ctx;
            let entered = event(ctx, true, false);
            let done = event(ctx, true, false);
            TIMER_ENTERED.store(entered.to_raw(), SeqCst);
            TIMER_DONE.store(done.to_raw(), SeqCst);
            super::InitializeCriticalSection(ctx, CS);
            // In the section, this thread's own waits run no timers (sync.rs in_critical_section).
            super::EnterCriticalSection(ctx, CS);
            let never = event(ctx, false, false);
            let complete = event(ctx, false, false);
            let w = super::RegisterWaitForSingleObjectEx(
                ctx,
                never,
                crate::test_util::CALLBACK_2,
                complete.to_raw().into(),
                u32::MAX,
                0,
            );
            assert!(!w.is_null());
            // The timer is set while the wait thread already sleeps in its wait, made with the
            // winapi lock (gil::wait_until): setting it ends that sleep too.
            wait_until(
                ctx,
                "the wait thread's wait",
                crate::gil::has_signal_waiters,
            );
            super::Sleep(ctx, 50);
            crate::winmm::hold_pass_with_a_due_timer(99, crate::test_util::CALLBACK_A);
            crate::winmm::thread_exiting(99);
            // The wait thread runs the due timer, whose callback blocks on the section.
            assert_eq!(super::WaitForSingleObject(ctx, entered, INFINITE), 0);
            set_last_error(0xdead_beef);
            assert!(super::UnregisterWait(ctx, w.to_raw()));
            super::LeaveCriticalSection(ctx, CS);
            assert_eq!(super::WaitForSingleObject(ctx, done, INFINITE), 0);
            // No wait callback ran (the object never signalled).
            assert_eq!(super::WaitForSingleObject(ctx, complete, 0), 0x102);
        },
    );
}

// Review round 1 of crysk32d, finding 2. Wine: kernel32/tests/sync.c 319-323 (a mutex opened
// with GENERIC_READ | GENERIC_WRITE can't be waited on: WAIT_FAILED, ERROR_ACCESS_DENIED);
// dlls/ntdll/threadpool.c RtlRegisterWait doesn't check the handle and TpSetWait duplicates it
// with DUPLICATE_SAME_ACCESS, so the wait thread's NtWaitForMultipleObjects fails and only the
// timeout, checked before the wait, fires the callback (TimerOrWaitFired TRUE). The free mutex
// is never claimed through that handle.
#[test]
fn wait_without_synchronize_only_times_out() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::wait_without_synchronize_only_times_out"),
        || {
            let mut ctx = thread_context();
            let ctx = &mut ctx;
            MODE.store(SIGNAL, SeqCst);
            let name = 0x3300;
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                name,
                b"K32dNoSyncMutex\0"
            ));
            let created = super::CreateMutexA(ctx, Ptr::new(0), false, Ptr::new(name));
            assert!(!created.is_null());
            let opened = super::OpenMutexA(
                ctx,
                0x8000_0000 | 0x4000_0000, // GENERIC_READ | GENERIC_WRITE
                false,
                Ptr::new(name),
            );
            assert!(!opened.is_null());
            set_last_error(0xdead_beef);
            assert_eq!(super::WaitForSingleObject(ctx, opened, 0), u32::MAX);
            assert_eq!(last_error(), 5); // ERROR_ACCESS_DENIED
            let complete = event(ctx, false, false);
            let w = super::RegisterWaitForSingleObjectEx(
                ctx,
                opened,
                crate::test_util::CALLBACK_2,
                complete.to_raw().into(),
                200,
                8, // WT_EXECUTEONLYONCE
            );
            assert!(!w.is_null());
            assert_eq!(super::WaitForSingleObject(ctx, complete, INFINITE), 0);
            assert_eq!(FIRED.load(SeqCst), 1, "the timeout fired it, not the mutex");
            // The mutex is still free: this thread takes it (not WAIT_ABANDONED, not a timeout).
            assert_eq!(super::WaitForSingleObject(ctx, created, 0), 0);
            assert!(super::ReleaseMutex(ctx, created));
            wait_until(ctx, "the callback to finish", || {
                super::waitreg::idle(w.to_raw())
            });
            assert!(super::UnregisterWait(ctx, w.to_raw()));
        },
    );
}
