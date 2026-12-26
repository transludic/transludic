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

#[test]
fn before_show_respects_max_fps_100() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::before_show_respects_max_fps_100"),
        || {
            // SAFETY: single-threaded child process before host/env init.
            unsafe { std::env::set_var("THESEUS_MAX_FPS", "100") };
            let mut ctx = crate::test_util::context();
            let start = now_ns();
            // Frame 0 anchors; frames 1..=3 sleep 10 ms each even with INTERVAL_IMMEDIATE.
            for _ in 0..4 {
                before_show(&mut ctx, 0x1000, INTERVAL_IMMEDIATE, 0);
                after_show();
            }
            let elapsed = now_ns().saturating_sub(start);
            assert!(
                elapsed >= 30_000_000,
                "3 capped D3D9 presents at 100 FPS took only {elapsed} ns"
            );
        },
    );
}

#[test]
fn before_show_max_fps_zero_never_waits() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::before_show_max_fps_zero_never_waits"),
        || {
            // SAFETY: single-threaded child process before host/env init.
            unsafe {
                std::env::remove_var("THESEUS_HEADLESS");
                std::env::set_var("SDL_VIDEODRIVER", "x11");
                std::env::set_var("THESEUS_MAX_FPS", "0");
            }
            assert_eq!(host::refresh::frame_cap_period_ns(), 0);
            let mut ctx = crate::test_util::context();
            let start = now_ns();
            for _ in 0..50 {
                before_show(&mut ctx, 0x1000, 1, 60);
                after_show();
            }
            assert!(now_ns().saturating_sub(start) < 500_000_000);
        },
    );
}
