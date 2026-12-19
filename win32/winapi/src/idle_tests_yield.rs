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

/// A Sleep(0) loop with no other thread: past the first `spin` it sleeps, so the core idles
/// (thread CPU time, not wall time, says so: a frozen or loaded test machine only adds wall time).
#[test]
fn sleep0_loop_idles() {
    crate::test_util::in_own_process(concat!(module_path!(), "::sleep0_loop_idles"), || {
        let mut ctx = crate::test_util::context();
        let cpu = thread_cpu_ns();
        let start = host::host().real_time_ns();
        for _ in 0..1000 {
            crate::kernel32::Sleep(&mut ctx, 0);
        }
        let wall = host::host().real_time_ns() - start;
        let cpu = thread_cpu_ns() - cpu;
        // Spinning, 1000 calls take well under a millisecond; sleeping, ~0.4 s.
        assert!(
            wall > 200_000_000,
            "1000 Sleep(0)s took only {wall} ns: no sleep"
        );
        assert!(
            cpu * 4 < wall,
            "the loop kept the core busy: {cpu} ns CPU in {wall} ns"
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
            let start = host::host().real_time_ns();
            let cpu = thread_cpu_ns();
            for _ in 0..1000 {
                assert!(!crate::kernel32::SwitchToThread(&mut ctx));
            }
            let wall = host::host().real_time_ns() - start;
            assert!(wall > 200_000_000, "no sleep: {wall} ns");
            assert!((thread_cpu_ns() - cpu) * 4 < wall);
        },
    );
}
