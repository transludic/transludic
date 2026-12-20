//! A loop of yields (Sleep(0), SwitchToThread) with nothing else to run sleeps a little, bounded.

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

/// Yields back to back (`call`) for YIELD_LOOP_NS of wall time. Returns (calls, wall ns, thread
/// CPU ns). By time, not by a count of calls: one call takes well under a microsecond, so a
/// fixed 1000 of them could end before the first `spin` (500 µs) was up, and a loop that never
/// waited looked like no sleep at all.
fn yield_loop(mut call: impl FnMut()) -> (u64, u64, u64) {
    let cpu = thread_cpu_ns();
    let start = host::host().real_time_ns();
    let mut calls = 0;
    while host::host().real_time_ns() - start < YIELD_LOOP_NS {
        call();
        calls += 1;
    }
    (
        calls,
        host::host().real_time_ns() - start,
        thread_cpu_ns() - cpu,
    )
}

/// How long the yield-loop tests yield (ns): hundreds of `spin`s and yield waits.
const YIELD_LOOP_NS: u64 = 300_000_000;

/// Whether a yield loop's numbers say it idled: thread CPU time, not wall time, says so (a frozen
/// or loaded test machine only adds wall time; a yield the scheduler delays past YIELD_GAP_US
/// restarts the streak, which costs one more `spin` of CPU, a few percent). Spinning, the CPU
/// time is the wall time and the calls come one or more a microsecond; idling, each call after
/// `spin` waits YIELD_WAIT_US (~0.45 ms with the host's timer slack): under one per 10 µs
/// leaves room for a few dozen restarted streaks (~1000 calls each).
fn assert_idled(what: &str, (calls, wall, cpu): (u64, u64, u64)) {
    assert!(
        cpu * 4 < wall,
        "a {what} loop kept the core busy: {cpu} ns CPU in {wall} ns ({calls} calls)"
    );
    assert!(
        calls < wall / 10_000,
        "a {what} loop made {calls} calls in {wall} ns: it hardly waited"
    );
}

/// A Sleep(0) loop with no other thread: past the first `spin` it sleeps, so the core idles.
#[test]
fn sleep0_loop_idles() {
    crate::test_util::in_own_process(concat!(module_path!(), "::sleep0_loop_idles"), || {
        let mut ctx = crate::test_util::context();
        assert_idled(
            "Sleep(0)",
            yield_loop(|| crate::kernel32::Sleep(&mut ctx, 0)),
        );
    });
}

/// Work between yields, even a little (30 µs: over YIELD_GAP_US), is no spin: nothing waits.
/// Yields don't touch the peek/clock streak either.
#[test]
fn yields_between_work_dont_wait() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::yields_between_work_dont_wait"),
        || {
            let ctx = crate::test_util::context();
            let before = STREAK.get().last;
            for i in 0..200 {
                let t = host::host().real_time_ns();
                while host::host().real_time_ns() - t < 30_000 {}
                assert!(!yielded(&ctx), "yield {i} after 30 us of work waited");
            }
            assert_eq!(
                STREAK.get().last,
                before,
                "a yield moved the peek/clock streak"
            );
            // Back to back, the same calls do wait (past `spin`).
            assert!(
                (0..100_000).any(|_| yielded(&ctx)),
                "back-to-back yields never waited"
            );
        },
    );
}

/// A message waiting for the main thread: its yields don't wait.
#[test]
fn yields_with_a_message_waiting_dont_wait() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::yields_with_a_message_waiting_dont_wait"),
        || {
            let mut ctx = crate::test_util::context();
            assert_eq!(ctx.thread_id, 1);
            assert!(crate::user32::PostThreadMessageA(&mut ctx, 1, 0x400, 0, 0));
            assert!(messages_waiting(&ctx));
            assert!(
                !(0..20_000).any(|_| yielded(&ctx)),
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
            assert_idled(
                "SwitchToThread",
                yield_loop(|| assert!(!crate::kernel32::SwitchToThread(&mut ctx))),
            );
        },
    );
}

/// A Sleep(0) loop's own waits don't restart its streak: the first yield after a wait comes
/// 15-30 µs after it (the wake-up's cost), past YIELD_GAP_US, and restarted the run about once
/// in 12 waits, each restart another `spin` of busy yields (issue 2330). Allowed: one in 50
/// (a preemption of more than WAKE_GAP_US right after a wake). PACE_DIAG=1 prints each restart.
#[test]
fn sleep0_waits_keep_the_streak() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::sleep0_waits_keep_the_streak"),
        || {
            let mut ctx = crate::test_util::context();
            let diag = std::env::var_os("PACE_DIAG").is_some();
            let (mut waits, mut restarts) = (0u32, 0u32);
            let mut prev = YIELD_STREAK.get();
            for i in 0..20_000 {
                crate::kernel32::Sleep(&mut ctx, 0);
                let s = YIELD_STREAK.get();
                if prev.waited && s.start != prev.start {
                    restarts += 1;
                    if diag {
                        eprintln!(
                            "PACE_DIAG restart at yield {i}: {} us after the wait",
                            s.start.saturating_sub(prev.last)
                        );
                    }
                }
                waits += s.waited as u32;
                prev = s;
            }
            if diag {
                eprintln!("PACE_DIAG {waits} waits, {restarts} restarts right after one");
            }
            assert!(waits > 0, "a Sleep(0) loop never waited");
            assert!(
                restarts * 50 <= waits,
                "{restarts} of {waits} waits restarted the yield streak"
            );
        },
    );
}
