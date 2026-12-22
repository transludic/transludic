//! Issue 2011: THESEUS_THREAD_STATS' per-thread lock waits (gil::thread_waits). A thread that
//! finds the winapi lock taken records how long it waited for it, under its own host thread id;
//! a thread that takes the lock uncontended records nothing, and with the stats off nothing is
//! timed at all.

use super::{WAITING, plock, thread_waits};
use crate::test_util::in_own_process;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// The waiter's thread id, how long the whole contention took (lock to join), and the table
/// after the waiter waited for the main thread's lock. The lock is let go only once the waiter
/// waits for it (WAITING: past its spins, on its way to sleep on the lock's word), whatever the
/// host's load, so the waiter always found it taken (issue 2548: a fixed 100 ms hold, tried 5
/// times, could pass with the waiter never scheduled).
fn contend() -> (u64, Duration, Vec<(u64, u64, u64, u64)>) {
    let start = Instant::now();
    plock::lock();
    let waiter = std::thread::spawn(|| {
        plock::lock();
        plock::unlock();
        // SAFETY: gettid has no preconditions.
        u64::try_from(unsafe { libc::gettid() }).unwrap()
    });
    // A hang guard only, as generous as a loaded host needs (a thread unscheduled for
    // seconds): a waiter that never asks for the lock is a failure, not a slow host. Below
    // in_own_process's 300 s limit.
    while WAITING.load(Ordering::SeqCst) == 0 {
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "the waiter never found the lock taken"
        );
        std::thread::sleep(Duration::from_micros(100));
    }
    plock::unlock();
    let tid = waiter.join().unwrap();
    (tid, start.elapsed(), thread_waits::take())
}

#[test]
fn contended_wait_is_counted_for_the_waiting_thread() {
    in_own_process(
        "gil::gil_thread_waits_tests::contended_wait_is_counted_for_the_waiting_thread",
        || {
            // SAFETY: in its own process, before any thread reads the environment.
            unsafe { envvar::set_var("THESEUS_THREAD_STATS", "1") };
            // The main thread takes the lock uncontended: it never shows.
            plock::lock();
            plock::unlock();
            assert!(thread_waits::take().is_empty());
            // Count-based, not timed: only the count, a nonzero wait no longer than the whole
            // contention, and the owner are checked.
            let (tid, whole, t) = contend();
            assert_eq!(t.len(), 1, "{t:?}");
            let (who, n, ns, max) = t[0];
            assert_eq!(who, tid);
            assert_eq!(n, 1);
            let whole_ns = u64::try_from(whole.as_nanos()).unwrap();
            assert!(ns > 0 && ns <= whole_ns, "waited {ns} ns in {whole_ns} ns");
            assert_eq!(max, ns);
            // The table is since the last take, and the ended thread is dropped once reported.
            assert!(thread_waits::take().is_empty());
        },
    );
}

#[test]
fn nothing_is_counted_with_the_stats_off() {
    in_own_process(
        "gil::gil_thread_waits_tests::nothing_is_counted_with_the_stats_off",
        || {
            // SAFETY: in its own process, before any thread reads the environment.
            unsafe { envvar::remove_var("THESEUS_THREAD_STATS") };
            let (_, _, t) = contend();
            assert!(t.is_empty(), "{t:?}");
        },
    );
}
