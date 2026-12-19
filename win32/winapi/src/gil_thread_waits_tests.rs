//! Issue 2011: THESEUS_THREAD_STATS' per-thread lock waits (gil::thread_waits). A thread that
//! finds the winapi lock taken records how long it waited for it, under its own host thread id;
//! a thread that takes the lock uncontended records nothing, and with the stats off nothing is
//! timed at all.

use super::{plock, thread_waits};
use crate::test_util::in_own_process;
use std::time::Duration;

/// The waiter's thread id and the table after it waited `hold` for the main thread's lock.
fn contend(hold: Duration) -> (u64, Vec<(u64, u64, u64, u64)>) {
    plock::lock();
    let waiter = std::thread::spawn(|| {
        plock::lock();
        plock::unlock();
        // SAFETY: gettid has no preconditions.
        u64::try_from(unsafe { libc::gettid() }).unwrap()
    });
    std::thread::sleep(hold);
    plock::unlock();
    let tid = waiter.join().unwrap();
    (tid, thread_waits::take())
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
            let (tid, t) = contend(Duration::from_millis(100));
            assert_eq!(t.len(), 1, "{t:?}");
            let (who, n, ns, max) = t[0];
            assert_eq!(who, tid);
            assert_eq!(n, 1);
            assert!(ns >= 80_000_000, "waited {ns} ns for a 100 ms hold");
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
            let (_, t) = contend(Duration::from_millis(30));
            assert!(t.is_empty(), "{t:?}");
        },
    );
}
