//! SuspendThread with THESEUS_THREADS=parallel, where each thread checks its own suspend count
//! with no lock (issue 2199): a thread another one suspended stops at its next winapi entry
//! (gil::acquire) or translated loop head (runtime::loop_barrier), and runs on once resumed;
//! a thread that isn't suspended takes neither the kernel32 lock nor the GIL on those checks
//! while another thread is. Wine keeps one count per thread and stops only that thread
//! (server/thread.c suspend_thread/resume_thread, 929-950). A topic module of its own; each
//! test runs in a process of its own (the threading mode is chosen once per process).

use super::*;
use crate::test_util::{context_of, in_own_process};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Rounds the counting thread started (before its `step`) and finished (after it).
static STARTED: AtomicU64 = AtomicU64::new(0);
static COUNT: AtomicU64 = AtomicU64::new(0);
static STOP: AtomicBool = AtomicBool::new(false);

/// Parallel mode, this thread the program's first (holding the lock, as at load).
pub(super) fn parallel_first_thread(ctx: &runtime::Context) {
    // SAFETY: the test's own process, before anything reads the environment's threading mode.
    unsafe { envvar::set_var("THESEUS_THREADS", "parallel") };
    assert!(crate::gil::parallel());
    init_state(0x40_0000, 0..0);
    crate::crash::set_context(ctx);
    let first = first_thread_object(ctx.thread_id);
    lock().objects.add(first);
    crate::gil::install();
}

/// COUNT moved on from `from` within 5 s.
fn moves_on(ctx: &mut runtime::Context, from: u64) -> bool {
    for _ in 0..100 {
        Sleep(ctx, 50);
        if COUNT.load(Ordering::Relaxed) > from {
            return true;
        }
    }
    false
}

/// Another thread that counts in guest code (`step` once a round) is stopped by SuspendThread
/// and runs again after ResumeThread.
fn suspend_stops_it(test: &str, step: fn()) {
    in_own_process(test, || {
        let mut ctx = context_of(0x200_0000);
        parallel_first_thread(&ctx);
        let (h, _) = lock().create_thread(&mut ctx, "counter".into(), false, move |_ctx| {
            // Its code runs outside winapi, without the lock.
            let _guest = runtime::interrupt::guest_run();
            while !STOP.load(Ordering::Relaxed) {
                STARTED.fetch_add(1, Ordering::SeqCst);
                step();
                COUNT.fetch_add(1, Ordering::SeqCst);
            }
        });
        assert!(moves_on(&mut ctx, 0), "the thread counts");
        assert_eq!(SuspendThread(&mut ctx, h), 0);
        // Decided by order, not by how long the count holds still (issue 2754: one unchanged
        // 100 ms sample called a thread stopped that the host had only paused between its
        // `step` and its count, and it counted once more). A round started before
        // SuspendThread returned may have passed its check already and finish, or stop in its
        // `step` (one waiting for the lock SuspendThread held checks after it); a round started
        // after it stops in its `step` and never finishes. So however the host schedules the
        // thread, no more than `started` rounds finish and at most one more starts.
        let started = STARTED.load(Ordering::SeqCst);
        Sleep(&mut ctx, 300);
        let (s, c) = (STARTED.load(Ordering::SeqCst), COUNT.load(Ordering::SeqCst));
        assert!(
            s <= started + 1,
            "a suspended thread stops counting ({s} rounds started, {started} before)"
        );
        assert!(
            c <= started,
            "and stays stopped ({c} rounds finished, {started} started before)"
        );
        assert_eq!(ResumeThread(&mut ctx, h), 1);
        // Past `started`: a round started after SuspendThread finished, so the thread ran on.
        assert!(moves_on(&mut ctx, started), "resumed, it counts again");
        STOP.store(true, Ordering::Relaxed);
        assert_eq!(WaitForSingleObject(&mut ctx, h, 5000), 0);
    });
}

/// It stops at its next translated loop head (a loop with no call).
#[test]
fn suspended_thread_stops_at_its_next_loop_head() {
    suspend_stops_it(
        concat!(
            module_path!(),
            "::suspended_thread_stops_at_its_next_loop_head"
        ),
        runtime::interrupt::loop_barrier,
    );
}

/// It stops at its next winapi entry (the lock taken).
#[test]
fn suspended_thread_stops_at_its_next_winapi_entry() {
    suspend_stops_it(
        concat!(
            module_path!(),
            "::suspended_thread_stops_at_its_next_winapi_entry"
        ),
        || drop(crate::gil::enter("test")),
    );
}

/// While a third thread sits suspended by another (so SAFEPOINT_REQUESTS counts it), a thread
/// that isn't suspended runs its loop heads without taking the GIL and its winapi entries
/// without taking the kernel32 lock; so does the first thread's check.
#[test]
fn unsuspended_thread_takes_no_lock_to_check() {
    in_own_process(
        concat!(
            module_path!(),
            "::unsuspended_thread_takes_no_lock_to_check"
        ),
        || {
            let mut ctx = context_of(0x200_0000);
            parallel_first_thread(&ctx);
            let (sleeper, _) = lock().create_thread(&mut ctx, "sleeper".into(), false, |_| {
                let _guest = runtime::interrupt::guest_run();
                runtime::interrupt::loop_barrier();
            });
            assert_eq!(SuspendThread(&mut ctx, sleeper), 0);
            assert_ne!(
                runtime::interrupt::SAFEPOINT_REQUESTS.load(Ordering::Relaxed),
                0,
                "a thread is suspended"
            );
            static TAKEN: std::sync::Mutex<Option<(u64, u64)>> = std::sync::Mutex::new(None);
            let (runner, _) = lock().create_thread(&mut ctx, "runner".into(), false, |_ctx| {
                let _guest = runtime::interrupt::guest_run();
                let acquires = crate::gil::ACQUIRES.get();
                for _ in 0..10_000 {
                    runtime::interrupt::loop_barrier();
                }
                let loop_acquires = crate::gil::ACQUIRES.get() - acquires;
                let locks = super::state::LOCKS_TAKEN.get();
                for _ in 0..1_000 {
                    drop(crate::gil::enter("test"));
                }
                let entry_locks = super::state::LOCKS_TAKEN.get() - locks;
                *TAKEN.lock().unwrap() = Some((loop_acquires, entry_locks));
            });
            assert_eq!(WaitForSingleObject(&mut ctx, runner, 5000), 0);
            assert_eq!(
                *TAKEN.lock().unwrap(),
                Some((0, 0)),
                "(GIL taken at loop heads, kernel32 locks at winapi entries)"
            );
            // The first thread's count is bound too (first_thread_object).
            assert_eq!(own_suspended(), Some(false));
            let locks = super::state::LOCKS_TAKEN.get();
            assert!(!self_suspended());
            assert_eq!(super::state::LOCKS_TAKEN.get(), locks);
            assert_eq!(ResumeThread(&mut ctx, sleeper), 1);
            assert_eq!(WaitForSingleObject(&mut ctx, sleeper, 5000), 0);
            assert_eq!(SUSPENDED_THREADS.load(Ordering::Relaxed), 0);
        },
    );
}

/// A thread's bound count is its own alone: a context running another thread's id by hand on
/// the same host thread (here the first thread posing as a suspended one) doesn't read the
/// bound count as that thread's, and looks for that thread's object under the lock instead.
#[test]
fn bound_count_is_only_its_own_threads() {
    in_own_process(
        concat!(module_path!(), "::bound_count_is_only_its_own_threads"),
        || {
            let mut ctx = context_of(0x200_0000);
            parallel_first_thread(&ctx);
            let first = ctx.thread_id;
            let (sleeper, sleeper_id) =
                lock().create_thread(&mut ctx, "sleeper".into(), true, |_| {});
            assert_ne!(sleeper_id, first);
            assert_ne!(SUSPENDED_THREADS.load(Ordering::Relaxed), 0);
            // This host thread's bound count (the first thread's, 0) isn't the sleeper's.
            assert_eq!(own_suspended(), Some(false));
            ctx.thread_id = sleeper_id;
            assert_eq!(
                own_suspended(),
                None,
                "the first thread's count read as the sleeper's"
            );
            assert!(
                self_suspended(),
                "the sleeper's own count (1) not looked up"
            );
            ctx.thread_id = first;
            assert_eq!(own_suspended(), Some(false));
            assert!(!self_suspended());
            assert_eq!(ResumeThread(&mut ctx, sleeper), 1);
            assert_eq!(WaitForSingleObject(&mut ctx, sleeper, 5000), 0);
            assert_eq!(SUSPENDED_THREADS.load(Ordering::Relaxed), 0);
        },
    );
}
