//! A run of polls across a wait (Streak::after_wait): which polls are excused the wake-up's
//! cost, and the gaps a coarse host clock allows (Limits::with_step).

use super::tests::{SPIN, first_wait};
use super::*;

/// A yield loop (polls 2 µs apart, YIELD_GAP_US allowed) that has been spinning since `t`
/// and just waited until `t + SPIN + 400`.
fn yield_streak_after_a_wait(t: u64) -> Streak {
    let mut s = Streak::NEW;
    assert_eq!(
        first_wait(&mut s, t, t + 10_000, 2, YIELD_GAP_US, |_| false),
        Some(t + SPIN)
    );
    s.after_wait(Poll::Yield, t + SPIN + 400);
    s
}

/// The first yield after a wait comes 25 µs after it (the wake-up's cost, issue 2328): the
/// loop goes on (the run isn't restarted) but that yield doesn't wait; the next, back to
/// back, does.
#[test]
fn a_slow_poll_after_a_wait_keeps_the_run() {
    let t = 1_000_000;
    let mut s = yield_streak_after_a_wait(t);
    let first = t + SPIN + 425;
    assert_eq!(s.poll(first, SPIN, YIELD_GAP_US), (false, None));
    assert_eq!(s.start, t);
    assert_eq!(s.poll(first + 2, SPIN, YIELD_GAP_US), (true, None));
}

/// A loop that waited and then works 30 µs between yields stops waiting: only the first
/// poll after the wait is excused, and it doesn't wait.
#[test]
fn work_after_a_wait_never_waits() {
    let t = 1_000_000;
    let mut s = yield_streak_after_a_wait(t);
    let mut at = t + SPIN + 430;
    for _ in 0..1000 {
        assert!(!s.poll(at, SPIN, YIELD_GAP_US).0, "a yield at {at} waited");
        at += 30;
    }
}

/// More than WAKE_GAP_US after a wait is the program's own time: the run ends there.
#[test]
fn a_long_gap_after_a_wait_ends_the_run() {
    let t = 1_000_000;
    let mut s = yield_streak_after_a_wait(t);
    let late = t + SPIN + 400 + WAKE_GAP_US + 1;
    assert_eq!(s.poll(late, SPIN, YIELD_GAP_US), (false, Some(SPIN + 400)));
    assert_eq!(s.start, late);
}

/// A clock-read spin that waited (clock gap 20 µs), then did 50 µs of work and a short
/// busy-wait (two reads back to back): the work ends the run, so neither read waits. Excusing
/// the first read as the wake-up's cost (as a yield's is) let the second wait up to 1 ms.
#[test]
fn a_clock_read_after_a_wait_is_not_excused() {
    const CLOCK_GAP: u64 = 20;
    let t = 1_000_000;
    let mut s = Streak::NEW;
    assert_eq!(
        first_wait(&mut s, t, t + 10_000, 2, CLOCK_GAP, |_| false),
        Some(t + SPIN)
    );
    let woke = t + SPIN + 1000;
    s.after_wait(Poll::Clock, woke);
    let (wait, ended) = s.poll(woke + 50, SPIN, CLOCK_GAP);
    assert!(!wait);
    assert_eq!(ended, Some(SPIN + 1000), "the work ended the run");
    assert!(
        !s.poll(woke + 52, SPIN, CLOCK_GAP).0,
        "the busy-wait's second read waited"
    );
}

/// The same for PeekMessage (gap 100 µs): 150 µs of work after a wait ends the run.
#[test]
fn a_peek_after_a_wait_is_not_excused() {
    const PEEK_GAP: u64 = 100;
    let t = 1_000_000;
    let mut s = Streak::NEW;
    assert_eq!(
        first_wait(&mut s, t, t + 10_000, 10, PEEK_GAP, |_| false),
        Some(t + SPIN)
    );
    let woke = t + SPIN + 1000;
    s.after_wait(Poll::Peek, woke);
    assert!(!s.poll(woke + 150, SPIN, PEEK_GAP).0);
    assert!(!s.poll(woke + 160, SPIN, PEEK_GAP).0);
}

fn limits(step: u64) -> Limits {
    let mut l = Limits {
        spin_us: SPIN_US,
        gap_us: 100,
        clock_gap_us: 20,
        yield_gap_us: YIELD_GAP_US,
        yields_wait: true,
    };
    l.with_step(step);
    l
}

/// A coarse clock (WebKit's 20 µs step) widens the PeekMessage and clock gaps but not the
/// yield gap: yields then don't wait at all. Widened to two steps (40 µs), a loop with 30 µs
/// of work between Sleep(0)s counted as a yield loop and slept 400 µs a yield.
#[test]
fn a_coarse_clock_stops_yield_waits() {
    let l = limits(20);
    assert_eq!((l.gap_us, l.clock_gap_us), (100, 40));
    assert_eq!(l.yield_gap_us, YIELD_GAP_US);
    assert!(!l.yields_wait);
    // 30 µs of work between yields is work (a 40 µs gap read it as one loop of yields).
    let mut s = Streak::NEW;
    let t = 1_000_000;
    assert_eq!(
        first_wait(&mut s, t, t + 10_000, 30, l.yield_gap_us, |_| false),
        None
    );
}

/// A fine clock (native 1 µs, Chrome's 5 µs) keeps yield waits and YIELD_GAP_US.
#[test]
fn a_fine_clock_keeps_yield_waits() {
    for step in [1, 5, YIELD_GAP_US / 2] {
        let l = limits(step);
        assert!(l.yields_wait, "step {step}");
        assert_eq!(l.yield_gap_us, YIELD_GAP_US);
        assert_eq!(l.clock_gap_us, 20u64.max(2 * step));
    }
    assert!(!limits(YIELD_GAP_US / 2 + 1).yields_wait);
}
