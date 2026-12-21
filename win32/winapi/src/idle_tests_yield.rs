//! A loop of yields (Sleep(0), SwitchToThread) with nothing else to run sleeps a little, bounded.
//!
//! Which yields wait is decided on a test clock (on_test_clock). On the host's clock a loaded
//! test machine's preemptions decide it: a check that back-to-back yields wait failed main's
//! merge check at load 25 on 20 CPUs (issue 2532). The waits still sleep, so a test that says a
//! loop idles reads it from the thread's CPU time against the wall time.

use super::*;

/// This thread's CPU time (ns).
fn thread_cpu_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: a valid timespec to fill.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    ts.tv_sec as u64 * 1_000_000_000 + ts.tv_nsec as u64
}

/// A yield's wait is at most YIELD_WAIT_US (0.4 ms: with the host's timer slack, ~0.5 ms),
/// sooner when a timer callback comes due; the other polls keep THESEUS_IDLE's wait.
#[test]
fn yield_wait_is_bounded() {
    assert!(YIELD_WAIT_US <= 400);
    assert_eq!(wait_us(Poll::Yield, 10_000_250, None, 1000), YIELD_WAIT_US);
    assert_eq!(wait_us(Poll::Clock, 10_000_250, None, 1000), 1000);
    assert_eq!(wait_us(Poll::Peek, 10_000_250, None, 1000), 1000);
    // A timer due in the next ms (10 001 000 µs): 750 µs, capped for a yield.
    assert_eq!(
        wait_us(Poll::Yield, 10_000_250, Some(1), 1000),
        YIELD_WAIT_US
    );
    assert_eq!(wait_us(Poll::Clock, 10_000_250, Some(1), 1000), 750);
    // Due now, or overdue: no wait.
    assert_eq!(wait_us(Poll::Yield, 10_000_250, Some(0), 1000), 0);
    assert_eq!(wait_us(Poll::Yield, 10_000_250, Some(-3), 1000), 0);
}

/// Puts this thread on a test clock (TEST_CLOCK) at 1 s: its time then moves only by `tick`
/// and by the waits' lengths.
fn on_test_clock() {
    TEST_CLOCK.set(Some(1_000_000));
}

/// The test clock moves on `us` µs: the program's own time before its next poll.
fn tick(us: u64) {
    TEST_CLOCK.set(TEST_CLOCK.get().map(|now| now + us));
}

/// How long a program yields back to back before its yields wait (µs).
fn spin() -> u64 {
    limits().spin_us
}

/// A streak's fields, to compare.
fn fields(s: Streak) -> (u64, u64, bool, bool) {
    (s.start, s.last, s.progress, s.waited)
}

/// How many waits the idle-loop tests sleep through (YIELD_WAIT_US each: 80 ms).
const WAITS: u64 = 200;

/// Calls `call` (a yield) `calls` times back to back, 1 µs apart on the test clock. Returns (the
/// numbers of the calls that waited, counted from 1; wall ns; thread CPU ns).
fn yield_loop(calls: u64, mut call: impl FnMut()) -> (Vec<u64>, u64, u64) {
    let cpu = thread_cpu_ns();
    let start = host::host().real_time_ns();
    let mut waited = Vec::new();
    for i in 1..=calls {
        tick(1);
        call();
        if YIELD_STREAK.get().waited {
            waited.push(i);
        }
    }
    (
        waited,
        host::host().real_time_ns() - start,
        thread_cpu_ns() - cpu,
    )
}

/// Whether a loop of `spin() + WAITS` back-to-back yields (yield_loop) idled: the first `spin`
/// after its first yield, every yield waits, and the waits sleep. The thread's CPU time is then
/// under a quarter of the wall time. Load can't change that: each wait sleeps at least
/// YIELD_WAIT_US (preemption only adds wall time) and costs the thread a few µs of CPU time.
fn assert_idled(what: &str, (waited, wall, cpu): (Vec<u64>, u64, u64)) {
    assert_eq!(
        waited.first(),
        Some(&(spin() + 1)),
        "a {what} loop's first wait"
    );
    assert_eq!(
        waited.len() as u64,
        WAITS,
        "a {what} loop's waits: every yield from its first"
    );
    assert!(
        cpu * 4 < wall,
        "a {what} loop kept the core busy: {cpu} ns CPU in {wall} ns"
    );
}

/// A Sleep(0) loop with no other thread: past the first `spin` it sleeps, so the core idles.
#[test]
fn sleep0_loop_idles() {
    crate::test_util::in_own_process(concat!(module_path!(), "::sleep0_loop_idles"), || {
        let mut ctx = crate::test_util::context();
        on_test_clock();
        assert_idled(
            "Sleep(0)",
            yield_loop(spin() + WAITS, || crate::kernel32::Sleep(&mut ctx, 0)),
        );
    });
}

/// Work between yields, even a little (30 µs: over YIELD_GAP_US), is no spin: nothing waits.
/// Back to back (1 µs apart), the same calls wait from `spin` after the run began. Yields don't
/// touch the peek/clock streak either.
#[test]
fn yields_between_work_dont_wait() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::yields_between_work_dont_wait"),
        || {
            let ctx = crate::test_util::context();
            on_test_clock();
            let before = fields(STREAK.get());
            for i in 0..200 {
                tick(30);
                assert!(!yielded(&ctx), "yield {i} after 30 us of work waited");
            }
            // The run began at the last yield after work.
            let first = (1..=2 * spin()).find(|_| {
                tick(1);
                yielded(&ctx)
            });
            assert_eq!(first, Some(spin()), "the first back-to-back yield to wait");
            assert_eq!(
                fields(STREAK.get()),
                before,
                "a yield moved the peek/clock streak"
            );
        },
    );
}

/// A message waiting for the main thread: its yields don't wait, where the same loop's yields
/// did before the message came.
#[test]
fn yields_with_a_message_waiting_dont_wait() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::yields_with_a_message_waiting_dont_wait"),
        || {
            let mut ctx = crate::test_util::context();
            assert_eq!(ctx.thread_id, 1);
            on_test_clock();
            let first = (1..=2 * spin()).find(|_| {
                tick(1);
                yielded(&ctx)
            });
            assert_eq!(first, Some(spin() + 1), "with no message, the loop waits");
            assert!(crate::user32::PostThreadMessageA(&mut ctx, 1, 0x400, 0, 0));
            assert!(messages_waiting(&ctx));
            assert!(
                !(0..10 * spin()).any(|_| {
                    tick(1);
                    yielded(&ctx)
                }),
                "a yield waited over a message"
            );
        },
    );
}

/// SwitchToThread with nothing else to run: FALSE, as Wine's (STATUS_NO_YIELD_PERFORMED), and a
/// loop of them idles as Sleep(0)'s does.
#[test]
fn switch_to_thread_loop_idles() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::switch_to_thread_loop_idles"),
        || {
            let mut ctx = crate::test_util::context();
            on_test_clock();
            assert_idled(
                "SwitchToThread",
                yield_loop(spin() + WAITS, || {
                    assert!(!crate::kernel32::SwitchToThread(&mut ctx))
                }),
            );
        },
    );
}

/// A Sleep(0) loop's own waits don't restart its streak: the first yield after a wait comes
/// 15-30 µs after it (the wake-up's cost, measured natively), past YIELD_GAP_US, and restarted
/// the run about once in 12 waits, each restart another `spin` of busy yields (issue 2328). On
/// the test clock each yield after a wait comes WAKE_US after it, the others 1 µs after the
/// last: no wait restarts the run, and every other yield waits (the one after a wait is excused
/// the wake-up, so it doesn't: Streak::poll).
#[test]
fn sleep0_waits_keep_the_streak() {
    /// The slowest wake-up issue 2328 measured (µs).
    const WAKE_US: u64 = 30;
    crate::test_util::in_own_process(
        concat!(module_path!(), "::sleep0_waits_keep_the_streak"),
        || {
            let mut ctx = crate::test_util::context();
            on_test_clock();
            let (mut waits, mut restarts) = (0u64, 0u64);
            let mut prev = YIELD_STREAK.get();
            for _ in 0..spin() + 2 * WAITS {
                tick(if prev.waited { WAKE_US } else { 1 });
                crate::kernel32::Sleep(&mut ctx, 0);
                let s = YIELD_STREAK.get();
                restarts += (prev.waited && s.start != prev.start) as u64;
                waits += s.waited as u64;
                prev = s;
            }
            assert_eq!(restarts, 0, "waits restarted the yield streak");
            assert_eq!(waits, WAITS, "a Sleep(0) loop's waits: every other yield");
        },
    );
}

/// sleep0_waits_keep_the_streak on the host's clock, by hand: this host's real wake-ups against
/// WAKE_GAP_US. Allowed: one restart in 50 waits (a preemption of more than WAKE_GAP_US right
/// after a wake; a loaded machine has more). PACE_DIAG=<file> logs each restart.
#[test]
#[ignore = "real time: a loaded machine's preemptions restart streaks (issue 2532); run with --ignored on a quiet one"]
fn sleep0_waits_keep_the_streak_on_the_host_clock() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::sleep0_waits_keep_the_streak_on_the_host_clock"
        ),
        || {
            let mut ctx = crate::test_util::context();
            let (mut waits, mut restarts) = (0u32, 0u32);
            let mut prev = YIELD_STREAK.get();
            for i in 0..20_000 {
                crate::kernel32::Sleep(&mut ctx, 0);
                let s = YIELD_STREAK.get();
                if prev.waited && s.start != prev.start {
                    restarts += 1;
                    pace_diag(&format!(
                        "sleep0 restart at yield {i}: {} us after the wait",
                        s.start.saturating_sub(prev.last)
                    ));
                }
                waits += s.waited as u32;
                prev = s;
            }
            pace_diag(&format!(
                "sleep0 {waits} waits, {restarts} restarts right after one"
            ));
            assert!(waits > 0, "a Sleep(0) loop never waited");
            assert!(
                restarts * 50 <= waits,
                "{restarts} of {waits} waits restarted the yield streak"
            );
        },
    );
}
