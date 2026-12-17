//! Waits after the rtfix-fixes review (round 1): signalled objects before user APCs, a grant
//! made as the deadline passes, and a closed event's grant. Expected values from Wine 12's
//! server (server/thread.c check_wait, wake_up, end_wait; server/event.c), cited per test.

use super::*;
use crate::kernel32::{init_state, lock};
use crate::test_util::{CALLBACK_A, ON_CALLBACK, context_of, in_own_process};

const MAIN: u32 = 1;

fn context() -> Context {
    let mut ctx = context_of(0x20_0000);
    init_state(0, 0..0);
    lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx.thread_id = MAIN;
    ctx
}

/// Counts the APCs (CALLBACK_A) that ran.
fn apc_counter() -> std::rc::Rc<std::cell::Cell<u32>> {
    let ran = std::rc::Rc::new(std::cell::Cell::new(0));
    let seen = ran.clone();
    ON_CALLBACK.with(|c| *c.borrow_mut() = Some(Box::new(move |_, _, _| seen.set(seen.get() + 1))));
    ran
}

fn queue_apc() {
    crate::kernel32::queue(MAIN, CALLBACK_A, vec![0; 5]);
}

// provenance: wine-informed server/thread.c check_wait
/// Wine: check_wait looks at the objects (wait-any: the first signalled; wait-all: every one)
/// before `SELECT_ALERTABLE && !list_empty(&thread->user_apc)`: an alertable wait on a signalled
/// manual-reset event, auto-reset event, semaphore or free mutex, or a wait for all of two set
/// events, returns the object with an APC queued; the APC stays queued for the next alertable
/// wait. They used to return WAIT_IO_COMPLETION.
#[test]
fn signalled_objects_come_before_an_apc() {
    in_own_process(
        concat!(module_path!(), "::signalled_objects_come_before_an_apc"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let ran = apc_counter();
            let manual = CreateEventA(ctx, Ptr::new(0), true, true, Ptr::new(0));
            let auto = CreateEventA(ctx, Ptr::new(0), false, true, Ptr::new(0));
            let sem = CreateSemaphoreA(ctx, Ptr::new(0), 1, 1, Ptr::new(0));
            let mutex = CreateMutexA(ctx, Ptr::new(0), false, Ptr::new(0));
            for (n, h) in [manual, auto, sem, mutex].into_iter().enumerate() {
                queue_apc();
                assert_eq!(
                    WaitForSingleObjectEx(ctx, h, 1000, true),
                    WAIT_OBJECT_0,
                    "object {n}"
                );
                assert_eq!(ran.get(), n as u32, "object {n}: its APC waits");
                assert_eq!(
                    crate::kernel32::SleepEx(ctx, 0, true),
                    crate::kernel32::WAIT_IO_COMPLETION
                );
                assert_eq!(ran.get(), n as u32 + 1);
            }
            let a = CreateEventA(ctx, Ptr::new(0), true, true, Ptr::new(0));
            let b = CreateEventA(ctx, Ptr::new(0), false, true, Ptr::new(0));
            queue_apc();
            assert_eq!(
                wait_handles_ex(ctx, &[a, b], true, 1000, true),
                WAIT_OBJECT_0
            );
            assert_eq!(ran.get(), 4, "the wait-all's APC waits");
            assert_eq!(WaitForSingleObject(ctx, b, 0), WAIT_TIMEOUT, "it took b");
            // Nothing signalled: the APC ends the wait.
            assert_eq!(
                wait_handles_ex(ctx, &[b], false, 1000, true),
                crate::kernel32::WAIT_IO_COMPLETION
            );
            assert_eq!(ran.get(), 5);
        },
    );
}

// provenance: wine-informed server/event.c set_event, server/thread.c wake_up check_wait
/// Wine: SetEvent's wake_up satisfies the blocked waiter's wait there and then (STATUS_WAIT_0),
/// so an APC queued after it doesn't end that wait: it returns the event, which stays reset,
/// and the APC runs at the next alertable wait.
#[test]
fn a_set_grant_comes_before_an_apc() {
    in_own_process(
        concat!(module_path!(), "::a_set_grant_comes_before_an_apc"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let ran = apc_counter();
            let ev = CreateEventA(ctx, Ptr::new(0), false, false, Ptr::new(0));
            test_register_waiter(MAIN, ev);
            assert!(SetEvent(ctx, ev));
            queue_apc();
            assert_eq!(WaitForSingleObjectEx(ctx, ev, 1000, true), WAIT_OBJECT_0);
            assert_eq!(ran.get(), 0);
            assert_eq!(
                WaitForSingleObject(ctx, ev, 0),
                WAIT_TIMEOUT,
                "the grant was the signal"
            );
            assert_eq!(
                crate::kernel32::SleepEx(ctx, 0, true),
                crate::kernel32::WAIT_IO_COMPLETION
            );
            assert_eq!(ran.get(), 1);
        },
    );
}

static DEADLINE_EVENT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// As a host thread would (dsound's mixer: signal_event), between the wait's look at its
/// handles and its deadline check: set the event once the deadline has passed.
fn set_after_the_deadline() {
    std::thread::sleep(std::time::Duration::from_millis(80));
    let h = DEADLINE_EVENT.load(std::sync::atomic::Ordering::SeqCst);
    assert!(signal_event(HANDLE::from_raw(h)));
}

// provenance: wine-informed server/event.c set_event, server/thread.c wake_up
/// Wine: a SetEvent that reaches the waiter while it is still blocked satisfies its wait
/// (wake_up -> wake_thread ends it with STATUS_WAIT_0), even if the timeout is due by then: the
/// grant a host thread makes between the wait's last look at its handles and its deadline
/// check is the event, not WAIT_TIMEOUT, and the event stays reset (issue 1973).
#[test]
fn a_grant_at_the_deadline_ends_the_wait() {
    in_own_process(
        concat!(module_path!(), "::a_grant_at_the_deadline_ends_the_wait"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let ev = CreateEventA(ctx, Ptr::new(0), false, false, Ptr::new(0));
            DEADLINE_EVENT.store(ev.to_raw(), std::sync::atomic::Ordering::SeqCst);
            crate::gil::after_ready::set(set_after_the_deadline);
            assert_eq!(WaitForSingleObject(ctx, ev, 20), WAIT_OBJECT_0);
            assert_eq!(WaitForSingleObject(ctx, ev, 0), WAIT_TIMEOUT);
        },
    );
}

// provenance: wine-informed server/thread.c wake_thread end_wait, server/event.c pulse_event
/// Wine: a satisfied wait is over (end_wait takes the thread off every queue), so nothing of it
/// outlives the event: once the event a thread was released by is closed, the thread is
/// released by the next event it waits on, here a PulseEvent. Closing an event with an
/// unclaimed grant used to leave its thread marked released for good, and every later set or
/// pulse passed it over.
#[test]
fn closing_an_event_ends_its_grant() {
    in_own_process(
        concat!(module_path!(), "::closing_an_event_ends_its_grant"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let ev = CreateEventA(ctx, Ptr::new(0), false, false, Ptr::new(0));
            test_register_waiter(21, ev);
            assert!(SetEvent(ctx, ev));
            assert!(crate::kernel32::CloseHandle(ctx, ev));
            let next = CreateEventA(ctx, Ptr::new(0), false, false, Ptr::new(0));
            test_register_waiter(21, next);
            assert!(PulseEvent(ctx, next));
            assert!(test_take_grant(21, next), "the pulse released thread 21");
        },
    );
}
