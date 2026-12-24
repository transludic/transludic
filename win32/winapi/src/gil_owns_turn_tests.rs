//! `gil::owns_turn`: true only on a guest thread that holds the turn (in parallel mode the
//! winapi lock) now. Each case in its own process: the mode and the turn are global.
//!
//! The four cases: a guest thread holding it in turn mode (the first thread, which never took
//! it; a second thread, which did; deterministic turns, which go round by ticket), a guest
//! thread in parallel mode (inside winapi, not in the program's code), a host thread (never),
//! and a `blocking` closure (never, handed over or not).

use super::{blocking, enter, guest_enter, guest_leave, install, owns_turn, thread_body};
use crate::test_util::in_own_process;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

/// Ends the test process if the turn never comes back.
fn watchdog(secs: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(secs));
        eprintln!("deadlocked");
        std::process::exit(3);
    });
}

fn mode(threads: &str) {
    // SAFETY: in its own process, before anything reads the environment.
    unsafe {
        envvar::remove_var("THESEUS_BOT");
        envvar::remove_var("THESEUS_DETERMINISTIC");
        envvar::set_var("THESEUS_THREADS", threads);
    }
    watchdog(60);
    assert_eq!(super::parallel(), threads == "parallel");
}

/// What a host thread of winapi's own sees: never the turn, even where it takes the lock.
fn host_thread_does_not_own_it() {
    let seen = std::thread::spawn(|| {
        let outside = owns_turn();
        let inside = blocking(owns_turn);
        (outside, inside)
    })
    .join()
    .unwrap();
    assert_eq!(seen, (false, false), "a host thread (outside, in blocking)");
}

#[test]
fn the_first_thread_owns_the_turn_in_turn_mode() {
    in_own_process(
        concat!(
            module_path!(),
            "::the_first_thread_owns_the_turn_in_turn_mode"
        ),
        || {
            mode("turn");
            assert!(!owns_turn(), "not a guest thread before install");
            install();
            // It holds the turn from the start, without ever taking it.
            assert!(owns_turn());
            let outer = enter("outer");
            assert!(owns_turn(), "inside a builtin");
            drop(outer);
            assert!(owns_turn(), "back in the program's code: turns keep it");
            host_thread_does_not_own_it();
            assert!(owns_turn());
        },
    );
}

#[test]
fn a_blocking_closure_never_owns_the_turn() {
    in_own_process(
        concat!(module_path!(), "::a_blocking_closure_never_owns_the_turn"),
        || {
            mode("turn");
            install();
            // No other thread: nothing is handed over, and the closure still doesn't own it.
            assert!(!super::threaded());
            assert!(!blocking(owns_turn));
            assert!(owns_turn());
            // One inside another, and one left by a panic.
            assert_eq!(
                blocking(|| (blocking(owns_turn), owns_turn())),
                (false, false)
            );
            let caught =
                std::panic::catch_unwind(|| blocking(|| -> () { panic!("in the closure") }));
            assert!(caught.is_err());
            assert!(owns_turn(), "after a closure that panicked");
            // With another guest thread it hands the turn over (and takes it back).
            let _ = super::thread_created();
            assert!(super::threaded());
            let acquired = super::ACQUIRES.get();
            assert!(!blocking(owns_turn));
            assert_eq!(super::ACQUIRES.get() - acquired, 1, "handed over once");
            assert!(owns_turn());
        },
    );
}

#[test]
fn a_second_thread_owns_the_turn_in_its_body_only() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_second_thread_owns_the_turn_in_its_body_only"
        ),
        || {
            mode("turn");
            install();
            static IN_BODY: AtomicBool = AtomicBool::new(false);
            let ticket = super::thread_created();
            let other = std::thread::spawn(move || {
                let before = owns_turn();
                let mut inside = (false, true);
                thread_body(ticket, || {
                    IN_BODY.store(true, SeqCst);
                    inside = (owns_turn(), blocking(owns_turn));
                });
                (before, inside, owns_turn())
            });
            assert!(owns_turn());
            // The first thread hands over: only then does the other's body run.
            let seen = blocking(|| {
                let mine = owns_turn();
                (mine, other.join().unwrap())
            });
            assert!(IN_BODY.load(SeqCst));
            let (mine, (before, inside, after)) = seen;
            assert!(!mine, "the first thread, while the other has the turn");
            assert!(!before, "the new thread before its turn");
            assert_eq!(inside, (true, false), "in its body (itself, in blocking)");
            assert!(!after, "the thread after its body gave the turn back");
            assert!(owns_turn());
        },
    );
}

#[test]
fn parallel_mode_owns_the_lock_inside_winapi_only() {
    in_own_process(
        concat!(
            module_path!(),
            "::parallel_mode_owns_the_lock_inside_winapi_only"
        ),
        || {
            mode("parallel");
            assert!(!owns_turn());
            // The first thread is in winapi (loading) and holds the lock.
            install();
            assert!(owns_turn());
            // winapi runs the program's code: without the lock.
            let depth = guest_enter();
            assert!(!owns_turn(), "in the program's code");
            let builtin = enter("builtin");
            assert!(owns_turn(), "in a builtin the program called");
            let nested = enter("nested");
            assert!(owns_turn());
            drop(nested);
            assert!(owns_turn());
            drop(builtin);
            assert!(!owns_turn(), "back in the program's code");
            guest_leave(depth);
            assert!(owns_turn(), "back in winapi");
            // A blocking call inside winapi lets go: with and without another thread.
            assert!(!blocking(owns_turn));
            let _ = super::thread_created();
            assert!(!blocking(owns_turn));
            assert!(owns_turn());
            host_thread_does_not_own_it();
            // A host thread that takes the lock through a builtin's wrapper is still none.
            let own = blocking(|| {
                std::thread::spawn(|| {
                    let _held = enter("from a host thread");
                    owns_turn()
                })
                .join()
                .unwrap()
            });
            assert!(!own, "a host thread holding the lock");
            assert!(owns_turn());
        },
    );
}

/// Deterministic turns go round by ticket, with no `acquire` or `release`.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn deterministic_turns_own_it_by_ticket() {
    in_own_process(
        concat!(module_path!(), "::deterministic_turns_own_it_by_ticket"),
        || {
            mode("turn");
            crate::tfork::enable();
            super::first_thread();
            install();
            assert!(super::deterministic());
            assert!(owns_turn());
            let ticket = super::thread_created();
            let other = std::thread::spawn(move || {
                let before = owns_turn();
                let mut inside = (false, true, false);
                thread_body(ticket, || {
                    // In its body, in a closure (which here runs before the turn goes round),
                    // and when the turn has gone round and come back.
                    inside = (owns_turn(), blocking(owns_turn), owns_turn());
                });
                (before, inside, owns_turn())
            });
            let acquired = super::ACQUIRES.get();
            // The closure runs with the turn still here, and is told it has none; then the
            // turn goes round: the other thread's body runs, hands it back in its own
            // `blocking`, and ends.
            assert!(!blocking(owns_turn));
            assert!(owns_turn());
            assert!(!blocking(owns_turn));
            let (before, inside, after) = other.join().unwrap();
            assert_eq!(super::ACQUIRES.get(), acquired, "by ticket: no acquire");
            assert!(!before, "the new thread before its first turn");
            assert_eq!(inside, (true, false, true));
            assert!(!after, "the thread after its body");
            assert!(owns_turn());
        },
    );
}
