//! Issue 2641: with other guest threads, a thread's waits for them (wait_until's threaded branch,
//! WaitForSingleObject and the like) and for the winapi lock (plock::lock_slow, past its spins)
//! are counted as waiting: the frame clock (host frameclock.rs, the web page's worker time per
//! frame) leaves them out of the thread's work. Each test runs in its own process: the GIL's
//! state is global.
//!
//! They are counted apart too, as waits inside the guest program (FrameTimes::guest_wait: the
//! page's automatic render scale adds them back, issue 2739), whatever ends them: another thread,
//! a timeout, or a host thread's signal.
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

/// A frame around `f` on this thread: its length in ms, and its times (host::frame_times).
fn frame(f: impl FnOnce()) -> (f64, host::FrameTimes) {
    // End the frame before: the one measured starts here.
    host::frame_times();
    let start = Instant::now();
    f();
    let times = host::frame_times();
    (start.elapsed().as_secs_f64() * 1e3, times)
}

/// Whether a frame's counted waits (`gap - work`) cover at least half of HOLD, and all of them
/// were counted as waits inside the guest; prints the try.
fn waited_enough(what: &str, try_: usize, gap: f64, times: host::FrameTimes) -> bool {
    let (busy, guest) = (times.work, times.guest_wait);
    let waited = gap - busy;
    eprintln!(
        "{what} try {try_}: frame {gap:.1} ms, work {busy:.1} ms, waited {waited:.1} ms, in the guest {guest:.1} ms"
    );
    assert!(
        busy >= 0.0 && busy <= gap + 1.0,
        "work {busy} ms in a frame of {gap} ms"
    );
    let half = HOLD.as_secs_f64() * 1e3 / 2.0;
    waited >= half && guest >= half
}

/// In its own process, with another guest thread (wait_until takes its threaded branch, and
/// `blocking` hands the lock over): `wait` once a try, until a try's wait counted enough.
fn threaded_wait_counts(test: &str, what: &str, wait: fn()) {
    in_own_process(test, || {
        watchdog(120);
        // SAFETY: in its own process, before anything reads the environment.
        unsafe { envvar::set_var("THESEUS_THREADS", "parallel") };
        crate::gil::install();
        let _ = crate::gil::thread_created();
        assert!(super::threaded());
        for try_ in 0..TRIES {
            let (gap, times) = frame(wait);
            if waited_enough(what, try_, gap, times) {
                return;
            }
        }
        panic!("the {what} wait wasn't counted as one in the guest in all {TRIES} tries");
    });
}

/// A wait nothing ends but its timeout (a game pacing itself): a guest wait, not work.
#[test]
fn a_wait_that_times_out_is_a_guest_wait() {
    threaded_wait_counts(
        concat!(module_path!(), "::a_wait_that_times_out_is_a_guest_wait"),
        "timed",
        || {
            let deadline = host::host().time().wrapping_add(HOLD.as_millis() as u32);
            let r = super::wait_until(Some(deadline), || None::<()>, || None);
            assert_eq!(r, None);
        },
    );
}

/// A wait a host thread's signal ends (the web's dsound mixer, which holds no turn: dsound.rs
/// signal_events): a guest wait, not work.
#[test]
fn a_wait_a_host_thread_ends_is_a_guest_wait() {
    threaded_wait_counts(
        concat!(
            module_path!(),
            "::a_wait_a_host_thread_ends_is_a_guest_wait"
        ),
        "host signal",
        || {
            static SET: AtomicBool = AtomicBool::new(false);
            SET.store(false, SeqCst);
            let mixer = Box::new(|| {
                std::thread::sleep(HOLD);
                SET.store(true, SeqCst);
                super::signal();
            });
            host::spawn_thread("mixer".into(), mixer).unwrap();
            let r = super::wait_until(None, || SET.load(SeqCst).then_some(()), || None);
            assert_eq!(r, Some(()));
        },
    );
}

/// A wait that isn't the program's (host::waiting: the page, the GPU) is neither its work nor a
/// guest wait, so a frame the GPU holds up still reads as the GPU's.
#[test]
fn a_wait_outside_the_guest_is_not_a_guest_wait() {
    let (gap, times) = frame(|| host::waiting(|| std::thread::sleep(HOLD)));
    assert!(
        gap - times.work >= HOLD.as_secs_f64() * 1e3 - 1.0,
        "{gap} {times:?}"
    );
    assert_eq!(times.guest_wait, 0.0);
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
                let (gap, times) = frame(|| {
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
                if waited_enough("event", try_, gap, times) {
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
                let (gap, times) = waiter.join().unwrap();
                if waited_enough("lock", try_, gap, times) {
                    return;
                }
            }
            panic!("the wait for the winapi lock was counted as work in all {TRIES} tries");
        },
    );
}
