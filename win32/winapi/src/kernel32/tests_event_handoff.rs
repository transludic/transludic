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

/// Sleep (handing the turn over) until WAKES reaches `n`, up to ~2 s.
fn wait_for_wakes(ctx: &mut runtime::Context, n: u32) -> u32 {
    for _ in 0..200 {
        if WAKES.load(Ordering::SeqCst) >= n {
            break;
        }
        Sleep(ctx, 10);
    }
    WAKES.load(Ordering::SeqCst)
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
                // Let the waiter block on the event, then set it twice without handing over.
                Sleep(&mut ctx, 50);
                assert_eq!(WAKES.load(Ordering::SeqCst), 2 * (round - 1));
                assert!(SetEvent(&mut ctx, ev));
                assert!(SetEvent(&mut ctx, ev));
                assert_eq!(
                    wait_for_wakes(&mut ctx, 2 * round),
                    2 * round,
                    "round {round}"
                );
            }
            // Both signals were taken: the event is unsignaled.
            assert_eq!(WaitForSingleObject(&mut ctx, ev, 0), WAIT_TIMEOUT);
        },
    );
}

/// A signal handed to a waiter that returns before claiming it (it timed out meanwhile) isn't
/// lost: with nobody waiting the event is simply set, and the next wait takes it.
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
