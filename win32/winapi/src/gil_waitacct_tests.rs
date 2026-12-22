//! Issue 2641: with other guest threads, a thread's waits for them (wait_until's threaded branch,
//! WaitForSingleObject and the like) and for the winapi lock (plock::lock_slow, past its spins)
//! are counted as waiting: the frame clock (host frameclock.rs, the web page's worker time per
//! frame) leaves them out of the thread's work. Each test runs in its own process: the GIL's
//! state is global.
//!
//! Without the counting the frame's work is its whole length (nothing else waits in it), so the
//! checks ask for a counted wait of at least half the time the other thread holds this one. A
//! loaded host can deschedule a thread before it starts waiting (the wait then starts late and is
//! shorter), so each test tries a few times; without the counting every try reads ~0.

use super::plock;
use crate::test_util::in_own_process;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};

/// How long the other thread keeps this one waiting.
const HOLD: Duration = Duration::from_millis(300);
const TRIES: usize = 5;

/// Ends the test process if a wait never ends.
fn watchdog(secs: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(secs));
        eprintln!("wait never ended");
        std::process::exit(3);
    });
}

/// A frame around `f` on this thread: its length and its work (host::frame_busy_ms), in ms.
fn frame(f: impl FnOnce()) -> (f64, f64) {
    // End the frame before: the one measured starts here.
    host::frame_busy_ms();
    let start = Instant::now();
    f();
    let busy = host::frame_busy_ms();
    (start.elapsed().as_secs_f64() * 1e3, busy)
}

/// Whether a frame's counted waits (`gap - busy`) cover at least half of HOLD; prints the try.
fn waited_enough(what: &str, try_: usize, gap: f64, busy: f64) -> bool {
    let waited = gap - busy;
    eprintln!("{what} try {try_}: frame {gap:.1} ms, work {busy:.1} ms, waited {waited:.1} ms");
    assert!(
        busy >= 0.0 && busy <= gap + 1.0,
        "work {busy} ms in a frame of {gap} ms"
    );
    waited >= HOLD.as_secs_f64() * 1e3 / 2.0
}

/// WaitForSingleObject's wait (wait_until) with another guest thread, which sets what it waits
/// for HOLD after the wait began: the frame's work is about HOLD less than its length.
#[test]
fn a_wait_for_another_thread_is_not_work() {
    in_own_process(
        concat!(module_path!(), "::a_wait_for_another_thread_is_not_work"),
        || {
            watchdog(120);
            // SAFETY: in its own process, before anything reads the environment.
            unsafe { envvar::set_var("THESEUS_THREADS", "parallel") };
            // This thread holds the lock (as the first thread does at load), and another guest
            // thread exists: wait_until takes its threaded branch (blocking hands the lock over).
            crate::gil::install();
            let _ = crate::gil::thread_created();
            assert!(super::threaded());
            static ASKED: AtomicBool = AtomicBool::new(false);
            static SET: AtomicBool = AtomicBool::new(false);
            for try_ in 0..TRIES {
                ASKED.store(false, SeqCst);
                SET.store(false, SeqCst);
                let other = std::thread::spawn(|| {
                    while !ASKED.load(SeqCst) {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    std::thread::sleep(HOLD);
                    SET.store(true, SeqCst);
                    super::signal();
                });
                let (gap, busy) = frame(|| {
                    let r = super::wait_until(
                        None,
                        || {
                            ASKED.store(true, SeqCst);
                            SET.load(SeqCst).then_some(())
                        },
                        || None,
                    );
                    assert_eq!(r, Some(()));
                });
                other.join().unwrap();
                if waited_enough("event", try_, gap, busy) {
                    return;
                }
            }
            panic!("the wait for another thread was counted as work in all {TRIES} tries");
        },
    );
}

/// A wait for the winapi lock, which another thread holds for HOLD after this one asked: the
/// frame's work is about HOLD less than its length.
#[test]
fn a_wait_for_the_lock_is_not_work() {
    in_own_process(
        concat!(module_path!(), "::a_wait_for_the_lock_is_not_work"),
        || {
            watchdog(120);
            static STARTED: AtomicBool = AtomicBool::new(false);
            for try_ in 0..TRIES {
                STARTED.store(false, SeqCst);
                plock::lock();
                let waiter = std::thread::spawn(|| {
                    frame(|| {
                        STARTED.store(true, SeqCst);
                        plock::lock();
                        plock::unlock();
                    })
                });
                while !STARTED.load(SeqCst) {
                    std::thread::yield_now();
                }
                std::thread::sleep(HOLD);
                plock::unlock();
                let (gap, busy) = waiter.join().unwrap();
                if waited_enough("lock", try_, gap, busy) {
                    return;
                }
            }
            panic!("the wait for the winapi lock was counted as work in all {TRIES} tries");
        },
    );
}
