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

static COUNT: AtomicU64 = AtomicU64::new(0);
static STOP: AtomicBool = AtomicBool::new(false);

/// Parallel mode, this thread the program's first (holding the lock, as at load).
fn parallel_first_thread(ctx: &runtime::Context) {
    // SAFETY: the test's own process, before anything reads the environment's threading mode.
    unsafe { envvar::set_var("THESEUS_THREADS", "parallel") };
    assert!(crate::gil::parallel());
    init_state(0x40_0000, 0..0);
    crate::crash::set_context(ctx);
    let first = first_thread_object(ctx.thread_id);
    lock().objects.add(first);
    crate::gil::install();
}

/// COUNT's value once it stops changing for 100 ms (None if it doesn't within 5 s).
fn settled(ctx: &mut runtime::Context) -> Option<u64> {
    let mut last = COUNT.load(Ordering::Relaxed);
    for _ in 0..50 {
        Sleep(ctx, 100);
        let now = COUNT.load(Ordering::Relaxed);
        if now == last {
            return Some(now);
        }
        last = now;
    }
    None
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
                step();
                COUNT.fetch_add(1, Ordering::Relaxed);
            }
        });
        assert!(moves_on(&mut ctx, 0), "the thread counts");
        assert_eq!(SuspendThread(&mut ctx, h), 0);
        let stopped = settled(&mut ctx).expect("a suspended thread stops counting");
        Sleep(&mut ctx, 300);
        assert_eq!(COUNT.load(Ordering::Relaxed), stopped, "and stays stopped");
        assert_eq!(ResumeThread(&mut ctx, h), 1);
        assert!(moves_on(&mut ctx, stopped), "resumed, it counts again");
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

/// While a third thread sits suspended (CREATE_SUSPENDED), a thread that isn't suspended runs
/// its loop heads without taking the GIL and its winapi entries without taking the kernel32
/// lock; so does the first thread's check.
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
            let (sleeper, _) = lock().create_thread(&mut ctx, "sleeper".into(), true, |_| {});
            assert_ne!(
                super::thread::SUSPENDED.load(Ordering::Relaxed),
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
            assert_eq!(super::thread::SUSPENDED.load(Ordering::Relaxed), 0);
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
            assert_ne!(super::thread::SUSPENDED.load(Ordering::Relaxed), 0);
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
            assert_eq!(super::thread::SUSPENDED.load(Ordering::Relaxed), 0);
        },
    );
}
