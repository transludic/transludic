//! wait_until with one guest thread: a host thread (the web build's dsound mixer, dsound.rs
//! top_up -> signal_events) sets an event and calls `signal` outside the turns, and the waiter
//! must look again (issue 1740). Each test runs in its own process: the GIL's counters are
//! global.

use crate::test_util::in_own_process;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Ends the test process if the wait never ends.
fn watchdog(secs: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(secs));
        eprintln!("wait never ended");
        std::process::exit(3);
    });
}

/// INFINITE, no timer: only the host thread's signal can end it.
#[test]
fn single_thread_infinite_wait_sees_a_host_signal() {
    in_own_process(
        "gil::gil_wait_tests::single_thread_infinite_wait_sees_a_host_signal",
        || {
            watchdog(20);
            assert!(!super::threaded());
            let set = Arc::new(AtomicBool::new(false));
            let s = set.clone();
            let mixer = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(100));
                s.store(true, Ordering::SeqCst);
                super::signal();
            });
            let r = super::wait_until(None, || set.load(Ordering::SeqCst).then_some(7), || None);
            assert_eq!(r, Some(7));
            mixer.join().unwrap();
        },
    );
}

/// A finite wait ends at the signal, long before its deadline.
#[test]
fn single_thread_timed_wait_ends_at_a_host_signal() {
    in_own_process(
        "gil::gil_wait_tests::single_thread_timed_wait_ends_at_a_host_signal",
        || {
            watchdog(20);
            let set = Arc::new(AtomicBool::new(false));
            let s = set.clone();
            let mixer = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(100));
                s.store(true, Ordering::SeqCst);
                super::signal();
            });
            let start = host::host().time();
            let deadline = start.wrapping_add(60_000);
            let r = super::wait_until(
                Some(deadline),
                || set.load(Ordering::SeqCst).then_some(()),
                || None,
            );
            assert_eq!(r, Some(()));
            let took = host::host().time().wrapping_sub(start);
            assert!(took < 10_000, "took {took} ms");
            mixer.join().unwrap();
        },
    );
}
