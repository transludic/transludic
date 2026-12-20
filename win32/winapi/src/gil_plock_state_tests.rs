//! THESEUS_THREADS=parallel: a thread that waits for the winapi lock (plock::lock_slow) is noted
//! as waiting (trace::LastCall::state 1), as turn mode notes a wait for the turn, and as running
//! (0) once it has the lock, so a stall report tells a thread stuck on the lock from a running
//! or blocked one. Its own process: the threading mode is chosen once per process.

use crate::test_util::in_own_process;
use crate::trace::{LAST_CALLS, note_call};
use std::sync::atomic::{AtomicBool, Ordering};

/// The state of guest thread `id`'s slot, once it has one.
fn state_of(id: u32) -> Option<u32> {
    LAST_CALLS
        .iter()
        .find(|s| s.thread.load(Ordering::Relaxed) == id)
        .map(|s| s.state.load(Ordering::Relaxed))
}

/// Polls `f` for up to 5 s.
fn eventually(f: impl Fn() -> bool) -> bool {
    for _ in 0..500 {
        if f() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    false
}

#[test]
fn waiting_for_the_lock_is_noted_in_parallel_mode() {
    in_own_process(
        concat!(
            module_path!(),
            "::waiting_for_the_lock_is_noted_in_parallel_mode"
        ),
        || {
            // SAFETY: in its own process, before anything reads the environment.
            unsafe {
                envvar::set_var("THESEUS_THREADS", "parallel");
                envvar::set_var("THESEUS_LAST_CALLS", "1");
            }
            crate::trace::init_from_env();
            // This thread holds the lock (as the first thread does at load).
            crate::gil::install();
            // A second guest thread exists, so `blocking` hands the lock over.
            let _ = crate::gil::thread_created();
            static GOT: AtomicBool = AtomicBool::new(false);
            static LET_GO: AtomicBool = AtomicBool::new(false);
            let other = std::thread::spawn(|| {
                note_call(2, "WaitForSingleObject", 0x40_1000);
                let held = crate::gil::enter("EnterCriticalSection");
                GOT.store(true, Ordering::Relaxed);
                assert!(eventually(|| LET_GO.load(Ordering::Relaxed)));
                drop(held);
            });
            assert!(
                eventually(|| state_of(2) == Some(1)),
                "the thread waiting for the lock is noted waiting (state {:?})",
                state_of(2)
            );
            assert!(!GOT.load(Ordering::Relaxed));
            // Let go: it takes the lock and runs.
            let joined = crate::gil::blocking(|| {
                assert!(eventually(|| GOT.load(Ordering::Relaxed)));
                assert_eq!(state_of(2), Some(0), "with the lock, it runs");
                LET_GO.store(true, Ordering::Relaxed);
                other.join().is_ok()
            });
            assert!(joined, "the other thread's checks passed");
        },
    );
}
