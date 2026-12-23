//! sleep_until sleeps to an absolute CLOCK_MONOTONIC deadline on every native target (Linux:
//! clock_nanosleep TIMER_ABSTIME; Apple: a relative nanosleep to the same deadline; ticket 2693).
use super::*;

#[test]
fn sleep_until_reaches_the_deadline() {
    let t = now_ns() + 5_000_000;
    sleep_until(t);
    assert!(now_ns() >= t);
}

#[test]
fn sleep_until_past_deadline_returns_at_once() {
    let before = now_ns();
    sleep_until(before.saturating_sub(1_000_000));
    assert!(now_ns() - before < 1_000_000_000);
}
