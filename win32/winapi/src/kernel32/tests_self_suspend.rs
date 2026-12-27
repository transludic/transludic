//! Which suspended threads the translated loop heads look for (issue 3025): SAFEPOINT_REQUESTS
//! counts a thread that another one suspended, since it may be running, and none that suspended
//! itself or was created suspended: it waits where it is, reading its own count. (Wine's server
//! signals the caller too, server/thread.c suspend_thread, stop_thread; what a program sees is
//! the same.) When threads take turns the word stays 0. A topic module of its own; each test runs
//! in a process of its own (the word and the threading mode are the process's).

use super::tests_suspend_own::parallel_first_thread;
use super::*;
use crate::HANDLE;
use crate::test_util::{context_of, in_own_process};
use runtime::Context;
use runtime::interrupt::{SAFEPOINT_REQUESTS, guest_run, loop_barrier};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// The word every translated loop head tests.
fn word() -> u32 {
    SAFEPOINT_REQUESTS.load(Ordering::Relaxed)
}

/// (the word, the threads with a suspend count above 0)
fn counts() -> (u32, u32) {
    (word(), SUSPENDED_THREADS.load(Ordering::Relaxed))
}

/// The suspend count of thread `h`, which may have ended.
fn count_of(h: HANDLE) -> u32 {
    match lock().objects.get(h) {
        Some(Object::Thread(t)) => t.suspend.get(),
        _ => panic!("not a thread"),
    }
}

/// A Windows call from guest code, as a builtin's wrapper makes it.
fn call<R>(ctx: &mut Context, f: impl FnOnce(&mut Context) -> R) -> R {
    let _entered = crate::gil::enter("test");
    let r = f(ctx);
    stop_if_terminated();
    r
}

/// Turn mode, this thread the program's first.
fn turns_first_thread(ctx: &Context) {
    // SAFETY: called in its own process before any guest thread starts.
    unsafe { envvar::set_var("THESEUS_THREADS", "turn") };
    assert!(!crate::gil::parallel());
    init_state(0x40_0000, 0..0);
    crate::crash::set_context(ctx);
    let first = first_thread_object(ctx.thread_id);
    lock().objects.add(first);
    crate::gil::install();
}

/// How long to wait for what must happen, in ms: only a failure takes that long, and a loaded
/// host may stop a thread for seconds.
const LIMIT: u32 = 60_000;

/// The other threads run until `done` (LIMIT at most).
fn until(ctx: &mut Context, what: &str, done: impl Fn() -> bool) {
    let start = std::time::Instant::now();
    while start.elapsed().as_millis() < u128::from(LIMIT) {
        if done() {
            return;
        }
        Sleep(ctx, 1);
    }
    panic!("not within {LIMIT} ms: {what}");
}

/// The self-suspending thread (`self_suspender`) ran on past its SuspendThread.
static RAN: AtomicBool = AtomicBool::new(false);

/// A thread that waits for `go`, suspends itself, then sets RAN.
fn self_suspender(ctx: &mut Context, go: &'static AtomicBool) -> (HANDLE, u32) {
    RAN.store(false, Ordering::SeqCst);
    lock().create_thread(ctx, "sleeper".into(), false, move |ctx| {
        let _guest = guest_run();
        while !go.load(Ordering::SeqCst) {
            // (No safepoint; in turn mode `go` is set from the start.)
            std::hint::spin_loop();
        }
        let me = GetCurrentThread(ctx);
        call(ctx, |ctx| SuspendThread(ctx, me));
        RAN.store(true, Ordering::SeqCst);
    })
}

static NOW: AtomicBool = AtomicBool::new(true);

/// A thread asleep in its own SuspendThread.
fn asleep(ctx: &mut Context) -> (HANDLE, u32) {
    let (h, id) = self_suspender(ctx, &NOW);
    until(ctx, "it suspends itself", || count_of(h) == 1);
    (h, id)
}

static STOP: AtomicBool = AtomicBool::new(false);

/// A thread that runs loop heads and Windows calls until STOP.
fn spinner(ctx: &mut Context) -> (HANDLE, u32) {
    lock().create_thread(ctx, "spinner".into(), false, |ctx| {
        let _guest = guest_run();
        while !STOP.load(Ordering::SeqCst) {
            loop_barrier();
            call(ctx, |ctx| Sleep(ctx, 1));
        }
    })
}

/// A thread asleep in its own SuspendThread: the word stays 0, the thread stays there, and one
/// ResumeThread (which returns 1) lets it run on.
fn self_suspend(ctx: &mut Context) {
    let (h, _) = asleep(ctx);
    assert_eq!(counts(), (0, 1));
    Sleep(ctx, 50);
    assert!(!RAN.load(Ordering::SeqCst), "it ran on while suspended");
    assert_eq!(ResumeThread(ctx, h), 1);
    assert_eq!(counts(), (0, 0));
    until(ctx, "it runs on", || RAN.load(Ordering::SeqCst));
    assert_eq!(WaitForSingleObject(ctx, h, LIMIT), 0);
    assert_eq!(counts(), (0, 0));
}

#[test]
fn self_suspend_leaves_the_word_alone_in_parallel_mode() {
    in_own_process(
        concat!(
            module_path!(),
            "::self_suspend_leaves_the_word_alone_in_parallel_mode"
        ),
        || {
            let mut ctx = context_of(0x200_0000);
            parallel_first_thread(&ctx);
            self_suspend(&mut ctx);
        },
    );
}

#[test]
fn self_suspend_leaves_the_word_alone_in_turn_mode() {
    in_own_process(
        concat!(
            module_path!(),
            "::self_suspend_leaves_the_word_alone_in_turn_mode"
        ),
        || {
            let mut ctx = context_of(0x200_0000);
            turns_first_thread(&ctx);
            self_suspend(&mut ctx);
        },
    );
}

/// Suspended by another thread, a thread may be running: the word goes up once, with the first
/// of its suspends, and down with the last ResumeThread.
#[test]
fn suspend_by_another_thread_raises_and_lowers_the_word() {
    in_own_process(
        concat!(
            module_path!(),
            "::suspend_by_another_thread_raises_and_lowers_the_word"
        ),
        || {
            let mut ctx = context_of(0x200_0000);
            let ctx = &mut ctx;
            parallel_first_thread(ctx);
            let (h, _) = spinner(ctx);
            let (other, _) = spinner(ctx);
            Sleep(ctx, 5);
            assert_eq!(SuspendThread(ctx, h), 0);
            assert_eq!(counts(), (1, 1));
            assert_eq!(SuspendThread(ctx, h), 1);
            assert_eq!(counts(), (1, 1));
            assert_eq!(SuspendThread(ctx, other), 0);
            assert_eq!(counts(), (2, 2));
            assert_eq!(ResumeThread(ctx, h), 2);
            assert_eq!(counts(), (2, 2));
            assert_eq!(ResumeThread(ctx, h), 1);
            assert_eq!(counts(), (1, 1));
            assert_eq!(ResumeThread(ctx, h), 0);
            assert_eq!(counts(), (1, 1));
            assert_eq!(ResumeThread(ctx, other), 1);
            assert_eq!(counts(), (0, 0));
            STOP.store(true, Ordering::SeqCst);
            assert_eq!(WaitForSingleObject(ctx, h, LIMIT), 0);
            assert_eq!(WaitForSingleObject(ctx, other, LIMIT), 0);
        },
    );
}

/// Another thread suspends one that is asleep in its own SuspendThread: it isn't running, so
/// the word stays 0, and it runs on only when both are resumed.
fn outside_on_top_of_self(ctx: &mut Context) {
    let (h, _) = asleep(ctx);
    assert_eq!(SuspendThread(ctx, h), 1);
    assert_eq!(counts(), (0, 1));
    assert_eq!(ResumeThread(ctx, h), 2);
    assert_eq!(counts(), (0, 1));
    Sleep(ctx, 50);
    assert!(!RAN.load(Ordering::SeqCst), "it ran on while suspended");
    // Resumed, and suspended again before it could look: now it counts, as any thread another
    // one suspends, and it still waits.
    assert_eq!(ResumeThread(ctx, h), 1);
    assert_eq!(SuspendThread(ctx, h), 0);
    assert_eq!(counts(), (u32::from(crate::gil::parallel()), 1));
    Sleep(ctx, 50);
    assert!(!RAN.load(Ordering::SeqCst), "it ran on while suspended");
    assert_eq!(ResumeThread(ctx, h), 1);
    assert_eq!(counts(), (0, 0));
    until(ctx, "it runs on", || RAN.load(Ordering::SeqCst));
    assert_eq!(WaitForSingleObject(ctx, h, LIMIT), 0);
}

#[test]
fn outside_suspend_on_top_of_a_self_suspend_in_parallel_mode() {
    in_own_process(
        concat!(
            module_path!(),
            "::outside_suspend_on_top_of_a_self_suspend_in_parallel_mode"
        ),
        || {
            let mut ctx = context_of(0x200_0000);
            parallel_first_thread(&ctx);
            outside_on_top_of_self(&mut ctx);
        },
    );
}

#[test]
fn outside_suspend_on_top_of_a_self_suspend_in_turn_mode() {
    in_own_process(
        concat!(
            module_path!(),
            "::outside_suspend_on_top_of_a_self_suspend_in_turn_mode"
        ),
        || {
            let mut ctx = context_of(0x200_0000);
            turns_first_thread(&ctx);
            outside_on_top_of_self(&mut ctx);
        },
    );
}

/// A thread suspended after CreateThread and before it ran an instruction runs none until it is
/// resumed (Wine: server/thread.c suspend_thread counts a thread that is still starting, which
/// then stops before its entry point).
fn suspend_before_it_starts(ctx: &mut Context) {
    // This thread has the turn (or the lock) from the creation to the SuspendThread, and the new
    // one can't have started.
    let (h, _) = lock().create_thread(ctx, "new".into(), false, |_| {
        RAN.store(true, Ordering::SeqCst);
    });
    assert_eq!(SuspendThread(ctx, h), 0);
    Sleep(ctx, 100);
    assert!(!RAN.load(Ordering::SeqCst), "it ran although suspended");
    assert_eq!(ResumeThread(ctx, h), 1);
    assert_eq!(WaitForSingleObject(ctx, h, LIMIT), 0);
    assert!(RAN.load(Ordering::SeqCst));
    assert_eq!(counts(), (0, 0));
}

#[test]
fn suspend_before_a_thread_starts_in_parallel_mode() {
    in_own_process(
        concat!(
            module_path!(),
            "::suspend_before_a_thread_starts_in_parallel_mode"
        ),
        || {
            let mut ctx = context_of(0x200_0000);
            parallel_first_thread(&ctx);
            suspend_before_it_starts(&mut ctx);
        },
    );
}

#[test]
fn suspend_before_a_thread_starts_in_turn_mode() {
    in_own_process(
        concat!(
            module_path!(),
            "::suspend_before_a_thread_starts_in_turn_mode"
        ),
        || {
            let mut ctx = context_of(0x200_0000);
            turns_first_thread(&ctx);
            suspend_before_it_starts(&mut ctx);
        },
    );
}

/// A thread another one suspended goes to suspend itself: it is held at the entry of its
/// SuspendThread until it is resumed, and only then suspends itself, with the word at 0. The
/// counts nested in that order (as a caller without the lock could make them) keep the word up
/// until the last resume.
#[test]
fn self_suspend_on_top_of_an_outside_suspend() {
    in_own_process(
        concat!(
            module_path!(),
            "::self_suspend_on_top_of_an_outside_suspend"
        ),
        || {
            static GO: AtomicBool = AtomicBool::new(false);
            let mut ctx = context_of(0x200_0000);
            let ctx = &mut ctx;
            parallel_first_thread(ctx);
            let (h, _) = self_suspender(ctx, &GO);
            Sleep(ctx, 5);
            assert_eq!(SuspendThread(ctx, h), 0);
            GO.store(true, Ordering::SeqCst);
            Sleep(ctx, 50);
            assert_eq!((count_of(h), counts()), (1, (1, 1)));
            assert_eq!(ResumeThread(ctx, h), 1);
            assert_eq!(counts(), (0, 0));
            until(ctx, "it suspends itself", || count_of(h) == 1);
            assert_eq!(counts(), (0, 1));
            assert!(!RAN.load(Ordering::SeqCst));
            assert_eq!(ResumeThread(ctx, h), 1);
            assert_eq!(WaitForSingleObject(ctx, h, LIMIT), 0);
            assert!(RAN.load(Ordering::SeqCst));

            let Object::Thread(mut t) = Object::thread(77, false) else {
                unreachable!()
            };
            assert_eq!(t.suspend_more(false), Some(0));
            assert_eq!(t.suspend_more(true), Some(1));
            assert_eq!(counts(), (1, 1));
            assert_eq!(t.resume(), 2);
            assert_eq!(counts(), (1, 1));
            assert_eq!(t.resume(), 1);
            assert_eq!(counts(), (0, 0));
        },
    );
}

/// Parallel mode: a thread suspends itself a few thousand times while one thread resumes it
/// whenever its count is above 0 (before it waits, as it goes to wait, or later) and another
/// suspends and resumes it at any moment. No wake-up is lost (it finishes all its rounds), and
/// at every moment the counts agree with its own: none left over, none missing.
#[test]
fn resume_races_with_self_suspend() {
    const ROUNDS: u32 = 4000;
    in_own_process(
        concat!(module_path!(), "::resume_races_with_self_suspend"),
        || {
            static DONE: AtomicU32 = AtomicU32::new(0);
            let mut ctx = context_of(0x200_0000);
            let ctx = &mut ctx;
            parallel_first_thread(ctx);
            let (h, _) = lock().create_thread(ctx, "sleeper".into(), false, |ctx| {
                let _guest = guest_run();
                let me = GetCurrentThread(ctx);
                for _ in 0..ROUNDS {
                    let r = call(ctx, |ctx| SuspendThread(ctx, me));
                    assert_ne!(r, u32::MAX);
                    loop_barrier();
                    DONE.fetch_add(1, Ordering::SeqCst);
                }
            });
            let (meddler, _) = lock().create_thread(ctx, "meddler".into(), false, move |ctx| {
                let _guest = guest_run();
                // Until it has ended (ERROR_ACCESS_DENIED).
                while call(ctx, |ctx| SuspendThread(ctx, h)) != u32::MAX {
                    std::thread::yield_now();
                    call(ctx, |ctx| ResumeThread(ctx, h));
                }
            });
            {
                let _guest = guest_run();
                // A lost wake-up stops the rounds for good; a loaded host only slows them.
                let mut last = (0, std::time::Instant::now());
                while last.0 < ROUNDS {
                    let done = DONE.load(Ordering::SeqCst);
                    if done != last.0 {
                        last = (done, std::time::Instant::now());
                    }
                    call(ctx, |ctx| {
                        let n = count_of(h);
                        let (word, suspended) = counts();
                        assert_eq!(suspended, u32::from(n > 0), "count {n}, word {word}");
                        assert!(word <= suspended, "count {n}, word {word}");
                        if n > 0 {
                            assert_eq!(ResumeThread(ctx, h), n);
                        }
                    });
                    assert!(
                        last.1.elapsed().as_millis() < u128::from(LIMIT),
                        "a wake-up was lost: no progress after round {done} of {ROUNDS}"
                    );
                    std::thread::yield_now();
                }
            }
            // The meddler's last suspend may still hold it: it resumes it itself.
            assert_eq!(WaitForSingleObject(ctx, h, LIMIT), 0);
            assert_eq!(WaitForSingleObject(ctx, meddler, LIMIT), 0);
            assert_eq!(counts(), (0, 0));
        },
    );
}

/// TerminateThread of a suspended thread, `h` (id `id`): nothing of it is left in the counts, it
/// is signalled, it wakes to stop for good, and it runs no more of its code.
fn terminate_leaves_nothing(ctx: &mut Context, h: HANDLE, id: u32) {
    assert!(TerminateThread(ctx, h, 7));
    assert_eq!(counts(), (0, 0));
    assert_eq!(WaitForSingleObject(ctx, h, 0), 0);
    until(ctx, "its host thread stops", || {
        !super::thread::terminated_pending(id)
    });
    assert!(!RAN.load(Ordering::SeqCst), "a terminated thread ran on");
    assert_eq!(ResumeThread(ctx, h), 0);
    assert_eq!(SuspendThread(ctx, h), u32::MAX);
    assert_eq!(last_error(), 5); // ERROR_ACCESS_DENIED
    assert_eq!(counts(), (0, 0));
}

fn terminate_while_suspended(ctx: &mut Context) {
    // Asleep in its own SuspendThread.
    let (h, id) = asleep(ctx);
    assert_eq!(counts(), (0, 1));
    terminate_leaves_nothing(ctx, h, id);
    // The same, suspended by another thread too.
    let (h, id) = asleep(ctx);
    assert_eq!(SuspendThread(ctx, h), 1);
    assert_eq!(counts(), (0, 1));
    terminate_leaves_nothing(ctx, h, id);
    // Suspended by another thread only.
    let (h, id) = spinner(ctx);
    Sleep(ctx, 5);
    assert_eq!(SuspendThread(ctx, h), 0);
    assert_eq!(counts(), (u32::from(crate::gil::parallel()), 1));
    terminate_leaves_nothing(ctx, h, id);
}

#[test]
fn terminate_while_suspended_leaves_the_word_right_in_parallel_mode() {
    in_own_process(
        concat!(
            module_path!(),
            "::terminate_while_suspended_leaves_the_word_right_in_parallel_mode"
        ),
        || {
            let mut ctx = context_of(0x200_0000);
            parallel_first_thread(&ctx);
            terminate_while_suspended(&mut ctx);
        },
    );
}

#[test]
fn terminate_while_suspended_leaves_the_word_right_in_turn_mode() {
    in_own_process(
        concat!(
            module_path!(),
            "::terminate_while_suspended_leaves_the_word_right_in_turn_mode"
        ),
        || {
            let mut ctx = context_of(0x200_0000);
            turns_first_thread(&ctx);
            terminate_while_suspended(&mut ctx);
        },
    );
}

thread_local! {
    /// This thread's safepoint calls (the slow path of a loop head).
    static SLOW: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// A loop of 10,000 rounds in guest code: the slow-path calls and the lock acquisitions its loop
/// heads made.
fn slow_calls() -> (u32, u64) {
    let _guest = guest_run();
    let (slow, acquires) = (SLOW.get(), crate::gil::ACQUIRES.get());
    for _ in 0..10_000 {
        loop_barrier();
    }
    (
        SLOW.get() - slow,
        crate::gil::ACQUIRES.get().wrapping_sub(acquires),
    )
}

/// While a thread sleeps in its own SuspendThread, another thread's loops never leave their one
/// test of the word. Control: a thread that another one suspended is looked for at each head.
#[test]
fn loops_take_no_slow_path_while_a_thread_sleeps_suspended() {
    in_own_process(
        concat!(
            module_path!(),
            "::loops_take_no_slow_path_while_a_thread_sleeps_suspended"
        ),
        || {
            // The first hook set stays (gil::install's is refused): every slow-path call counts,
            // whichever reason it had.
            runtime::interrupt::set_safepoint_hook(|| SLOW.set(SLOW.get() + 1));
            let mut ctx = context_of(0x200_0000);
            let ctx = &mut ctx;
            parallel_first_thread(ctx);
            assert_eq!(slow_calls(), (0, 0));
            let (h, _) = asleep(ctx);
            assert_eq!(slow_calls(), (0, 0));
            let (other, _) = spinner(ctx);
            Sleep(ctx, 5);
            assert_eq!(SuspendThread(ctx, other), 0);
            assert_eq!(slow_calls(), (10_000, 0));
            assert_eq!(ResumeThread(ctx, other), 1);
            assert_eq!(slow_calls(), (0, 0));
            STOP.store(true, Ordering::SeqCst);
            assert_eq!(ResumeThread(ctx, h), 1);
            assert_eq!(WaitForSingleObject(ctx, h, LIMIT), 0);
            assert_eq!(WaitForSingleObject(ctx, other, LIMIT), 0);
        },
    );
}

/// A thread created suspended hasn't run an instruction: no loop head has to look for it either.
/// Its counts are Wine's test_CreateThread_suspended's (dlls/kernel32/tests/thread.c:523-560). One
/// terminated before it ran, and one the host couldn't start, leave nothing.
#[test]
fn created_suspended_threads_leave_the_word_alone() {
    in_own_process(
        concat!(
            module_path!(),
            "::created_suspended_threads_leave_the_word_alone"
        ),
        || {
            let mut ctx = context_of(0x200_0000);
            let ctx = &mut ctx;
            parallel_first_thread(ctx);
            let create = |ctx: &mut Context| {
                RAN.store(false, Ordering::SeqCst);
                lock().create_thread(ctx, "new".into(), true, |_| {
                    RAN.store(true, Ordering::SeqCst);
                })
            };
            let (h, _) = create(ctx);
            assert_eq!(counts(), (0, 1));
            assert_eq!(SuspendThread(ctx, h), 1);
            assert_eq!(counts(), (0, 1));
            assert_eq!(ResumeThread(ctx, h), 2);
            assert_eq!(WaitForSingleObject(ctx, h, 50), 0x102); // WAIT_TIMEOUT
            assert!(!RAN.load(Ordering::SeqCst));
            assert_eq!(ResumeThread(ctx, h), 1);
            assert_eq!(counts(), (0, 0));
            assert_eq!(WaitForSingleObject(ctx, h, LIMIT), 0);
            assert!(RAN.load(Ordering::SeqCst));
            assert_eq!(SuspendThread(ctx, h), u32::MAX);
            assert_eq!(ResumeThread(ctx, h), 0);
            assert_eq!(counts(), (0, 0));

            let (h, id) = create(ctx);
            Sleep(ctx, 5);
            terminate_leaves_nothing(ctx, h, id);

            super::thread::FAIL_SPAWN.store(true, Ordering::Relaxed);
            let (h, _) = create(ctx);
            super::thread::FAIL_SPAWN.store(false, Ordering::Relaxed);
            assert!(h.is_null());
            assert_eq!(counts(), (0, 0));
        },
    );
}

/// SetEvent passes over a self-suspended waiter too (Wine: server/thread.c check_wait), though
/// the word is 0: a thread can suspend itself inside a wait, in an APC or a window procedure
/// the wait ran.
#[test]
fn a_self_suspended_thread_is_still_known_as_suspended() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_self_suspended_thread_is_still_known_as_suspended"
        ),
        || {
            init_state(0x40_0000, 0..0);
            let mut k = lock();
            let h = k.objects.add(Object::thread(9, false));
            assert!(super::event::suspended_threads(&k).is_empty());
            let Some(Object::Thread(t)) = k.objects.get_mut(h) else {
                unreachable!()
            };
            assert_eq!(t.suspend_more(true), Some(0));
            assert_eq!(super::event::suspended_threads(&k), [9]);
            assert_eq!(counts(), (0, 1));
        },
    );
}

/// The program's only thread suspends itself: nothing else could run, so it isn't held there
/// (gil::hold_suspended) and runs on although suspended. In parallel mode the word then counts
/// it, so it stops at its next loop head or call. A thread that ends in that state is off the
/// word, as it runs no more loops, and its object leaves nothing behind when it goes.
#[test]
fn a_suspended_thread_that_runs_on_is_counted() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_suspended_thread_that_runs_on_is_counted"
        ),
        || {
            let mut ctx = context_of(0x200_0000);
            let ctx = &mut ctx;
            parallel_first_thread(ctx);
            let id = ctx.thread_id;
            let me = {
                let k = lock();
                let found = k
                    .objects
                    .iter()
                    .find(|(_, o)| matches!(o, Object::Thread(t) if t.id == id))
                    .map(|(h, _)| h);
                found.unwrap()
            };
            assert_eq!(SuspendThread(ctx, me), 0);
            assert_eq!(counts(), (1, 1));
            assert_eq!(SuspendThread(ctx, me), 1);
            assert_eq!(counts(), (1, 1));
            assert_eq!(ResumeThread(ctx, me), 2);
            assert_eq!(ResumeThread(ctx, me), 1);
            assert_eq!(counts(), (0, 0));

            let h = lock().objects.add(Object::thread(9, false));
            assert_eq!(SuspendThread(ctx, h), 0);
            assert_eq!(counts(), (1, 1));
            thread_ended(h, 9, 0);
            assert_eq!(word(), 0);
            assert_eq!(ResumeThread(ctx, h), 1);
            assert_eq!(counts(), (0, 0));
            // The same, never resumed: gone with its last handle.
            let h = lock().objects.add(Object::thread(10, false));
            assert_eq!(SuspendThread(ctx, h), 0);
            thread_ended(h, 10, 0);
            assert_eq!(counts(), (0, 1));
            assert!(close(h));
            assert_eq!(counts(), (0, 0));
        },
    );
}

/// The count stops at MAXIMUM_SUSPEND_COUNT (127): SuspendThread fails there (Wine:
/// server/thread.c suspend_thread, STATUS_SUSPEND_COUNT_EXCEEDED) and changes nothing.
#[test]
fn suspend_count_stops_at_its_maximum() {
    in_own_process(
        concat!(module_path!(), "::suspend_count_stops_at_its_maximum"),
        || {
            let mut ctx = context_of(0x200_0000);
            let ctx = &mut ctx;
            turns_first_thread(ctx);
            let h = lock().objects.add(Object::thread(9, false));
            for i in 0..127 {
                assert_eq!(SuspendThread(ctx, h), i);
            }
            set_last_error(0xdeadbeef);
            assert_eq!(SuspendThread(ctx, h), u32::MAX);
            assert_eq!(last_error(), 156); // ERROR_SIGNAL_REFUSED
            assert_eq!(counts(), (0, 1));
            assert_eq!(ResumeThread(ctx, h), 127);
        },
    );
}
