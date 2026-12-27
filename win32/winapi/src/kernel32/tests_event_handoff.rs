//! Issue 1892: SetEvent of an auto-reset event with a thread blocked on it releases that thread
//! and leaves the event unsignaled, so a second SetEvent right after sets it again: two sets,
//! two wakes. Before, waits polled `signaled` and two quick SetEvents collapsed into one wake
//! (the waiter then blocked for good). Expected behaviour: Microsoft's SetEvent documentation
//! ("an auto-reset event object ... remains signaled until a single waiting thread is released,
//! at which time the system automatically sets the state to nonsignaled"), Wine
//! server/event.c set_event (wake_up, event_satisfied resets it) and kernel32 sync.c 1475-1497
//! (an auto-reset event is cleared by the wait it satisfies). A topic module of its own.

use super::*;
use crate::test_util::{context, in_own_process};
use std::sync::atomic::{AtomicU32, Ordering};

const WAIT_TIMEOUT: u32 = 0x102;
const ROUNDS: u32 = 3;

static WAKES: AtomicU32 = AtomicU32::new(0);

/// Test-only knob (issue 2133): a waiter thread of this module sleeps this many ms
/// (THESEUS_TEST_WAITER_DELAY_MS) before it waits, as a loaded machine may make it. The tests
/// order their threads by `blocked_on`, never by a Sleep, so the delay only postpones
/// registration (tests_pulse_event does not use the knob).
fn waiter_delay() {
    let ms = envvar::var("THESEUS_TEST_WAITER_DELAY_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    if ms != 0 {
        crate::gil::blocking(|| std::thread::sleep(std::time::Duration::from_millis(ms)));
    }
}

/// Wait for the registration or wake itself. The own-process watchdog bounds a stuck
/// test, so a slow thread needn't get its turn within a fixed number of sleeps.
fn settle(ctx: &mut runtime::Context, done: impl Fn() -> bool) {
    while !done() {
        Sleep(ctx, 10);
    }
}

/// Wait until thread `tid` is registered on every event it waits for.
fn blocked_on(ctx: &mut runtime::Context, tid: u32, hs: &[crate::HANDLE]) {
    settle(ctx, || {
        hs.iter()
            .all(|&h| super::event::test_event_waiters(h).contains(&tid))
    });
}

#[test]
fn two_quick_sets_release_a_blocked_waiter_twice() {
    in_own_process(
        concat!(
            module_path!(),
            "::two_quick_sets_release_a_blocked_waiter_twice"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let ev = CreateEventA(
                &mut ctx,
                crate::Ptr::new(0),
                false,
                false,
                crate::Ptr::new(0),
            );
            assert!(!ev.is_null());
            let raw = ev.to_raw();
            let ticket = crate::gil::thread_created();
            std::thread::spawn(move || {
                crate::gil::thread_body(ticket, || {
                    let mut t = context();
                    t.thread_id = 9;
                    waiter_delay();
                    for _ in 0..2 * ROUNDS {
                        assert_eq!(
                            WaitForSingleObject(&mut t, crate::HANDLE::from_raw(raw), u32::MAX),
                            0
                        );
                        WAKES.fetch_add(1, Ordering::SeqCst);
                    }
                });
            });
            for round in 1..=ROUNDS {
                // Once the waiter is blocked on the event, set it twice without handing over.
                blocked_on(&mut ctx, 9, &[ev]);
                assert_eq!(WAKES.load(Ordering::SeqCst), 2 * (round - 1));
                assert!(SetEvent(&mut ctx, ev));
                // Wine's event_sync_signal satisfies one wait before SetEvent returns: the
                // waiter is off the queue. (Threads run at once here: it may have woken,
                // counted that and blocked again already. Its queue is read before the count.)
                let waiting = super::event::test_event_waiters(ev);
                assert!(
                    waiting.is_empty() || WAKES.load(Ordering::SeqCst) > 2 * (round - 1),
                    "round {round}: first set did not release the waiter"
                );
                assert!(SetEvent(&mut ctx, ev));
                settle(&mut ctx, || WAKES.load(Ordering::SeqCst) >= 2 * round);
                assert_eq!(WAKES.load(Ordering::SeqCst), 2 * round, "round {round}");
            }
            // Both signals were taken: the event is unsignaled.
            assert_eq!(WaitForSingleObject(&mut ctx, ev, 0), WAIT_TIMEOUT);
        },
    );
}

/// With nobody blocked on it, SetEvent signals an auto-reset event (nothing is handed out): the
/// next wait takes the signal and a second set doesn't queue up.
#[test]
fn a_set_with_no_waiter_signals_the_event() {
    in_own_process(
        concat!(module_path!(), "::a_set_with_no_waiter_signals_the_event"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let ev = CreateEventA(
                &mut ctx,
                crate::Ptr::new(0),
                false,
                false,
                crate::Ptr::new(0),
            );
            assert_eq!(WaitForSingleObject(&mut ctx, ev, 20), WAIT_TIMEOUT);
            assert!(SetEvent(&mut ctx, ev));
            assert!(SetEvent(&mut ctx, ev));
            assert_eq!(WaitForSingleObject(&mut ctx, ev, 0), 0);
            assert_eq!(WaitForSingleObject(&mut ctx, ev, 0), WAIT_TIMEOUT);
        },
    );
}

const PENDING: u32 = 0xeeee;

/// A thread (id `tid`, a thread object of its own registered so SuspendThread can name it)
/// that waits for any of `handles` with `ms` and stores the result in `out`; its handle.
fn spawn_waiter(tid: u32, handles: Vec<u32>, ms: u32, out: &'static AtomicU32) -> crate::HANDLE {
    out.store(PENDING, Ordering::SeqCst);
    let h = lock().objects.add(Object::thread(tid, false));
    let ticket = crate::gil::thread_created();
    std::thread::spawn(move || {
        crate::gil::thread_body(ticket, || {
            let mut t = context();
            t.thread_id = tid;
            waiter_delay();
            for (i, &h) in handles.iter().enumerate() {
                t.memory.write::<u32>(0x2000 + 4 * i as u32, h);
            }
            let r = WaitForMultipleObjects(
                &mut t,
                handles.len() as u32,
                crate::Ptr::new(0x2000),
                false,
                ms,
            );
            out.store(r, Ordering::SeqCst);
        });
    });
    h
}

fn auto_event(ctx: &mut runtime::Context) -> crate::HANDLE {
    CreateEventA(ctx, crate::Ptr::new(0), false, false, crate::Ptr::new(0))
}

static W: AtomicU32 = AtomicU32::new(PENDING);
static X: AtomicU32 = AtomicU32::new(PENDING);

/// Two threads blocked on one auto-reset event: one SetEvent releases exactly one of them, the
/// next SetEvent the other (Microsoft's SetEvent: "a single waiting thread is released").
#[test]
fn one_set_releases_one_of_two_waiters() {
    in_own_process(
        concat!(module_path!(), "::one_set_releases_one_of_two_waiters"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let a = auto_event(&mut ctx);
            spawn_waiter(9, vec![a.to_raw()], u32::MAX, &W);
            spawn_waiter(10, vec![a.to_raw()], u32::MAX, &X);
            blocked_on(&mut ctx, 9, &[a]);
            blocked_on(&mut ctx, 10, &[a]);
            assert!(SetEvent(&mut ctx, a));
            // The signal went to one of the two at SetEvent time: it's off the queue, the other
            // still on it, and the event stays unsignaled.
            assert_eq!(
                super::event::test_event_waiters(a).len(),
                1,
                "one waiter released"
            );
            assert_eq!(WaitForSingleObject(&mut ctx, a, 0), WAIT_TIMEOUT);
            let woke = || {
                [&W, &X]
                    .iter()
                    .filter(|r| r.load(Ordering::SeqCst) != PENDING)
                    .count()
            };
            settle(&mut ctx, || woke() >= 1);
            assert_eq!(woke(), 1, "one SetEvent, one waiter released");
            assert!(SetEvent(&mut ctx, a));
            settle(&mut ctx, || woke() == 2);
            assert_eq!((W.load(Ordering::SeqCst), X.load(Ordering::SeqCst)), (0, 0));
            assert_eq!(WaitForSingleObject(&mut ctx, a, 0), WAIT_TIMEOUT);
        },
    );
}

/// W waits for any of [B, A], X for B. SetEvent(A) releases W, so SetEvent(B) must not go to W
/// too: W returns 1 (A), X is released by B, and neither event stays signalled (Wine's server
/// satisfies W's wait once, by A, and takes W off B's queue: server/thread.c wake_thread).
#[test]
fn a_released_wait_any_takes_no_second_signal() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_released_wait_any_takes_no_second_signal"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let (a, b) = (auto_event(&mut ctx), auto_event(&mut ctx));
            spawn_waiter(9, vec![b.to_raw(), a.to_raw()], u32::MAX, &W);
            blocked_on(&mut ctx, 9, &[b, a]);
            spawn_waiter(10, vec![b.to_raw()], u32::MAX, &X);
            blocked_on(&mut ctx, 10, &[b]);
            assert!(SetEvent(&mut ctx, a));
            assert!(SetEvent(&mut ctx, b));
            settle(&mut ctx, || {
                W.load(Ordering::SeqCst) != PENDING && X.load(Ordering::SeqCst) != PENDING
            });
            assert_eq!(W.load(Ordering::SeqCst), 1, "W is released by A");
            assert_eq!(X.load(Ordering::SeqCst), 0, "X is released by B");
            assert_eq!(WaitForSingleObject(&mut ctx, a, 0), WAIT_TIMEOUT);
            assert_eq!(WaitForSingleObject(&mut ctx, b, 0), WAIT_TIMEOUT);
        },
    );
}

/// A suspended waiter isn't released (Wine: server/thread.c check_wait fails for a suspended
/// thread): SetEvent goes to the next waiter; once resumed, the first takes the next SetEvent.
#[test]
fn a_suspended_waiter_is_passed_over() {
    in_own_process(
        concat!(module_path!(), "::a_suspended_waiter_is_passed_over"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let a = auto_event(&mut ctx);
            let w = spawn_waiter(9, vec![a.to_raw()], u32::MAX, &W);
            blocked_on(&mut ctx, 9, &[a]);
            spawn_waiter(10, vec![a.to_raw()], u32::MAX, &X);
            blocked_on(&mut ctx, 10, &[a]);
            assert_eq!(SuspendThread(&mut ctx, w), 0);
            assert!(SetEvent(&mut ctx, a));
            settle(&mut ctx, || X.load(Ordering::SeqCst) != PENDING);
            assert_eq!(X.load(Ordering::SeqCst), 0, "the live waiter is released");
            assert_eq!(W.load(Ordering::SeqCst), PENDING);
            assert_eq!(ResumeThread(&mut ctx, w), 1);
            assert!(SetEvent(&mut ctx, a));
            settle(&mut ctx, || W.load(Ordering::SeqCst) != PENDING);
            assert_eq!(W.load(Ordering::SeqCst), 0);
            assert_eq!(WaitForSingleObject(&mut ctx, a, 0), WAIT_TIMEOUT);
        },
    );
}

/// A waiter released by SetEvent that is terminated before it runs took the signal with it: the
/// grant was a satisfied wait (Windows KeSetEvent; Wine: server/event.c set_event -> wake_up ->
/// wake_thread -> event_satisfied resets the event at SetEvent time), so the other waiter stays
/// blocked (still the event's waiter, not released) and the event stays unsignaled.
#[test]
fn a_terminated_waiters_signal_is_not_handed_back() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_terminated_waiters_signal_is_not_handed_back"
        ),
        || {
            // Exercises deterministic turn-mode ordering: W is terminated after SetEvent
            // before W gets a turn to run.
            // SAFETY: private process before any guest thread starts.
            unsafe { envvar::set_var("THESEUS_THREADS", "turn") };
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            lock().next_thread_id = 11;
            let a = auto_event(&mut ctx);
            let w = spawn_waiter(9, vec![a.to_raw()], u32::MAX, &W);
            blocked_on(&mut ctx, 9, &[a]);
            spawn_waiter(10, vec![a.to_raw()], u32::MAX, &X);
            blocked_on(&mut ctx, 10, &[a]);
            // The signal goes to W (first blocked), which is terminated before it runs.
            assert!(SetEvent(&mut ctx, a));
            assert!(TerminateThread(&mut ctx, w, 1));
            // X stays blocked: W's satisfied wait consumed the signal. X is still the event's
            // waiter (not handed W's grant), and the event is unsignaled.
            assert_eq!(
                super::event::test_event_waiters(a),
                [10],
                "X stays blocked: W's satisfied wait consumed the signal"
            );
            assert_eq!(X.load(Ordering::SeqCst), PENDING);
            assert_eq!(W.load(Ordering::SeqCst), PENDING);
            assert_eq!(WaitForSingleObject(&mut ctx, a, 0), WAIT_TIMEOUT);
        },
    );
}
