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
///
/// Decided by order, not by how long the wait took (issue 2548: an elapsed bound of 10 s,
/// which a loaded host's scheduling can use up): the deadline is an hour away, past the
/// watchdog and in_own_process's 300 s limit, so a wait that returns before then was ended by
/// the signal. (A wait that sleeps to its deadline still returns Some: `ready` is asked again
/// after the sleep.) The mixer sets the event only once the wait has looked and found it
/// unset, so the wait does wait, whatever the load.
#[test]
fn single_thread_timed_wait_ends_at_a_host_signal() {
    in_own_process(
        "gil::gil_wait_tests::single_thread_timed_wait_ends_at_a_host_signal",
        || {
            // A hang guard only (a thread can go unscheduled for seconds on a loaded host);
            // a signal that doesn't end the wait ends here.
            watchdog(60);
            let set = Arc::new(AtomicBool::new(false));
            let looked = Arc::new(AtomicBool::new(false));
            let (s, l) = (set.clone(), looked.clone());
            let mixer = std::thread::spawn(move || {
                while !l.load(Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                // Most likely asleep by now (the signal's wake-up is what's tested); if not,
                // the wait reread the signal count before it looked, and sees it moved.
                std::thread::sleep(std::time::Duration::from_millis(100));
                s.store(true, Ordering::SeqCst);
                super::signal();
            });
            let deadline = host::host().time().wrapping_add(3_600_000);
            let r = super::wait_until(
                Some(deadline),
                || {
                    let r = set.load(Ordering::SeqCst).then_some(());
                    if r.is_none() {
                        looked.store(true, Ordering::SeqCst);
                    }
                    r
                },
                || None,
            );
            assert_eq!(r, Some(()));
            let left = deadline.wrapping_sub(host::host().time()) as i32;
            assert!(left > 0, "the wait ran to its deadline ({left} ms)");
            mixer.join().unwrap();
        },
    );
}

/// The single-thread wait's block is counted as waiting (on the web, not as the program's work
/// in the telemetry's frame_busy_ms, host wasm.rs note_wait).
///
/// Decided by order, not by the clock (issue 2754: a 30 ms deadline that a loaded host used up
/// between two clock reads, so wait_until returned None without blocking): the deadline is an
/// hour away, and the mixer sets the event only once the wait has looked and found it unset.
/// Past that look the wait blocks through host::waiting before it looks again, so the wait
/// that ends in Some was counted. That holds with the virtual clock off only: with it on, the
/// single-thread branch sleeps the whole hour and no signal ends it.
#[test]
fn single_thread_wait_counts_as_waiting() {
    in_own_process(
        "gil::gil_wait_tests::single_thread_wait_counts_as_waiting",
        || {
            watchdog(60);
            assert!(!super::threaded());
            assert!(
                !host::vclock::on(),
                "the virtual clock is on: no signal ends the wait"
            );
            let set = Arc::new(AtomicBool::new(false));
            let looked = Arc::new(AtomicBool::new(false));
            let (s, l) = (set.clone(), looked.clone());
            let mixer = std::thread::spawn(move || {
                while !l.load(Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                s.store(true, Ordering::SeqCst);
                super::signal();
            });
            let before = host::waits_counted();
            let deadline = host::host().time().wrapping_add(3_600_000);
            let r = super::wait_until(
                Some(deadline),
                || {
                    let r = set.load(Ordering::SeqCst).then_some(());
                    if r.is_none() {
                        looked.store(true, Ordering::SeqCst);
                    }
                    r
                },
                || None,
            );
            assert_eq!(r, Some(()));
            // WAITS is one count for the whole process: no other thread waits here only because
            // in_own_process runs this test alone in a process of its own.
            assert!(host::waits_counted() > before, "the wait wasn't counted");
            mixer.join().unwrap();
        },
    );
}
