//! Native frame-rate capping & inter-frame sleep tests (`THESEUS_MAX_FPS` and native display
//! refresh pacing in `pace::before_present`).
//!
//! Uses lower bounds on wall time and CPU-to-wall ratios rather than tight wall-clock upper
//! bounds so tests stay deterministic under load (buildq: nice 10, CPUWeight=1).

use super::*;
use crate::test_util::{CALLBACK_A, ON_CALLBACK, context, in_own_process};

fn thread_cpu_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: valid timespec.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    (ts.tv_sec as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(ts.tv_nsec as u64)
}

#[test]
fn frame_deadline_math_and_slow_frames() {
    let period = 10_000_000; // 100 FPS = 10 ms
    // Uncapped: never sleeps.
    assert_eq!(frame_deadline(Some(1_000), 0, 2_000), (None, 2_000));
    // First frame: no sleep, anchors at now.
    assert_eq!(frame_deadline(None, period, 5_000_000), (None, 5_000_000));
    // Fast frame (2 ms after last): sleeps to exact last + period, anchors on target (zero drift).
    assert_eq!(
        frame_deadline(Some(5_000_000), period, 7_000_000),
        (Some(15_000_000), 15_000_000)
    );
    // Slow frame (15 ms after last): no sleep, re-anchors at now (no catch-up burst).
    assert_eq!(
        frame_deadline(Some(5_000_000), period, 20_000_000),
        (None, 20_000_000)
    );
    // Exact boundary: no sleep, re-anchors at now.
    assert_eq!(
        frame_deadline(Some(5_000_000), period, 15_000_000),
        (None, 15_000_000)
    );
}

/// `THESEUS_MAX_FPS=100` (10 ms period): exact inter-frame sleep without busy-spin, 1 wakeup per
/// frame, and a slow frame (> 10 ms) performs 0 sleeps without oversleeping.
#[test]
fn max_fps_100_sleeps_cleanly_and_never_oversleeps_slow_frames() {
    in_own_process(
        concat!(
            module_path!(),
            "::max_fps_100_sleeps_cleanly_and_never_oversleeps_slow_frames"
        ),
        || {
            // SAFETY: single-threaded child process before host/env init.
            unsafe { std::env::set_var("THESEUS_MAX_FPS", "100") };
            let mut ctx = context();
            assert_eq!(host::refresh::frame_cap_period_ns(), 10_000_000);

            let cpu_start = thread_cpu_ns();
            let wall_start = host::refresh::now_ns();
            // Frame 0: establishes anchor, 0 sleeps.
            before_present(&mut ctx);
            assert_eq!(FRAME_SLEEPS.get(), 0, "first frame must not sleep");

            // Frames 1..=5: 5 back-to-back fast frames -> >= 50 ms wall, ~0 CPU.
            for _ in 0..5 {
                before_present(&mut ctx);
            }
            let wall = host::refresh::now_ns().saturating_sub(wall_start);
            let cpu = thread_cpu_ns().saturating_sub(cpu_start);
            assert!(
                wall >= 50_000_000,
                "5 paced frames at 100 FPS took only {wall} ns"
            );
            assert!(
                cpu * 10 < wall,
                "inter-frame wait spun: {cpu} ns CPU in {wall} ns wall"
            );
            let sleeps_after_fast = FRAME_SLEEPS.get();
            assert!(
                (1..=5).contains(&sleeps_after_fast),
                "expected at most 1 sleep per frame, got {sleeps_after_fast}"
            );

            // Slow frame (> 10 ms): must perform 0 sleeps and re-anchor cleanly.
            let slow_end = host::refresh::now_ns().saturating_add(15_000_000);
            host::refresh::sleep_until(slow_end);
            let before_slow = FRAME_SLEEPS.get();
            before_present(&mut ctx);
            assert_eq!(
                FRAME_SLEEPS.get(),
                before_slow,
                "slow frame past its deadline must not sleep"
            );

            // Next fast frame after slow frame: paces a fresh 10 ms period from the slow frame.
            let after_slow = host::refresh::now_ns();
            before_present(&mut ctx);
            let next_elapsed = host::refresh::now_ns().saturating_sub(after_slow);
            assert!(
                next_elapsed >= 9_500_000,
                "frame after slow frame slept too little ({next_elapsed} ns)"
            );
        },
    );
}

/// `THESEUS_MAX_FPS=0` disables pacing completely (0 sleeps), even when not headless.
#[test]
fn max_fps_zero_performs_zero_sleeps() {
    in_own_process(
        concat!(module_path!(), "::max_fps_zero_performs_zero_sleeps"),
        || {
            // SAFETY: single-threaded child process before host/env init.
            unsafe {
                std::env::remove_var("THESEUS_HEADLESS");
                std::env::set_var("SDL_VIDEODRIVER", "x11");
                std::env::set_var("THESEUS_MAX_FPS", "0");
            }
            assert_eq!(host::refresh::frame_cap_period_ns(), 0);
            let mut ctx = context();
            for _ in 0..50 {
                before_present(&mut ctx);
            }
            assert_eq!(FRAME_SLEEPS.get(), 0);
        },
    );
}

/// Headless / dummy video driver (without explicit `THESEUS_MAX_FPS`) performs 0 sleeps.
#[test]
fn headless_mode_performs_zero_sleeps() {
    in_own_process(
        concat!(module_path!(), "::headless_mode_performs_zero_sleeps"),
        || {
            // SAFETY: single-threaded child process before host/env init.
            unsafe {
                std::env::remove_var("THESEUS_MAX_FPS");
                std::env::remove_var("THESEUS_FPS_CAP");
            }
            let mut ctx = context();
            assert!(host::refresh::is_headless());
            assert_eq!(host::refresh::frame_cap_period_ns(), 0);
            for _ in 0..50 {
                before_present(&mut ctx);
            }
            assert_eq!(FRAME_SLEEPS.get(), 0);
        },
    );
}

/// `THESEUS_VCLOCK=1` performs 0 sleeps even if `THESEUS_MAX_FPS` is set (benchmarks stay fast).
#[test]
fn vclock_mode_performs_zero_sleeps() {
    in_own_process(
        concat!(module_path!(), "::vclock_mode_performs_zero_sleeps"),
        || {
            // SAFETY: single-threaded child process before host/env init.
            unsafe {
                std::env::set_var("THESEUS_VCLOCK", "1");
                std::env::set_var("THESEUS_MAX_FPS", "60");
            }
            let mut ctx = context();
            assert_eq!(host::refresh::frame_cap_period_ns(), 0);
            for _ in 0..50 {
                before_present(&mut ctx);
            }
            assert_eq!(FRAME_SLEEPS.get(), 0);
        },
    );
}

/// `THESEUS_VSYNC=0` without an explicit `THESEUS_MAX_FPS` performs 0 sleeps even when windowed.
#[test]
fn vsync_off_without_cap_performs_zero_sleeps() {
    in_own_process(
        concat!(
            module_path!(),
            "::vsync_off_without_cap_performs_zero_sleeps"
        ),
        || {
            // SAFETY: single-threaded child process before host/env init.
            unsafe {
                std::env::remove_var("THESEUS_HEADLESS");
                std::env::set_var("SDL_VIDEODRIVER", "x11");
                std::env::set_var("THESEUS_VSYNC", "0");
                std::env::remove_var("THESEUS_MAX_FPS");
                std::env::remove_var("THESEUS_FPS_CAP");
            }
            assert_eq!(host::refresh::frame_cap_period_ns(), 0);
            let mut ctx = context();
            for _ in 0..50 {
                before_present(&mut ctx);
            }
            assert_eq!(FRAME_SLEEPS.get(), 0);
        },
    );
}

/// Native windowed (not headless, not dummy, not vclock, vsync on) defaults to the display's
/// refresh period (`host::refresh::period_ns`).
#[test]
fn native_windowed_defaults_to_display_refresh() {
    in_own_process(
        concat!(
            module_path!(),
            "::native_windowed_defaults_to_display_refresh"
        ),
        || {
            // SAFETY: single-threaded child process before host/env init.
            unsafe {
                std::env::remove_var("THESEUS_HEADLESS");
                std::env::set_var("SDL_VIDEODRIVER", "x11");
                std::env::remove_var("THESEUS_VSYNC");
                std::env::remove_var("THESEUS_MAX_FPS");
                std::env::remove_var("THESEUS_FPS_CAP");
                std::env::set_var("THESEUS_REFRESH_HZ", "100");
            }
            assert!(!host::refresh::is_headless());
            assert_eq!(host::refresh::frame_cap_period_ns(), 10_000_000);
            // Check pacing directly (without calling `context()` first, which sets THESEUS_HEADLESS;
            // `is_headless()` is already cached as false above).
            let mut ctx = context();
            let start = host::refresh::now_ns();
            before_present(&mut ctx);
            for _ in 0..3 {
                before_present(&mut ctx);
            }
            let elapsed = host::refresh::now_ns().saturating_sub(start);
            assert!(
                elapsed >= 30_000_000,
                "3 frames at 100 Hz default refresh took only {elapsed} ns"
            );
        },
    );
}

/// Win32 multimedia timers (`winmm::timeSetEvent`) due during an inter-frame sleep fire on
/// schedule rather than waiting for the frame deadline to end.
#[test]
fn timers_due_during_inter_frame_sleep_fire_on_schedule() {
    in_own_process(
        concat!(
            module_path!(),
            "::timers_due_during_inter_frame_sleep_fire_on_schedule"
        ),
        || {
            // SAFETY: single-threaded child process before host/env init.
            unsafe { std::env::set_var("THESEUS_MAX_FPS", "25") }; // 40 ms frame period
            let mut ctx = context();
            assert_eq!(host::refresh::frame_cap_period_ns(), 40_000_000);

            let ticks = std::rc::Rc::new(std::cell::RefCell::new(Vec::<u64>::new()));
            let t = ticks.clone();
            ON_CALLBACK.with(|cb| {
                *cb.borrow_mut() = Some(Box::new(move |_ctx, _addr, _args| {
                    t.borrow_mut().push(host::refresh::now_ns());
                }));
            });

            // 8 ms periodic timer (TIME_PERIODIC = 1): should fire multiple times DURING a 40 ms
            // inter-frame sleep.
            let id = crate::winmm::timeSetEvent(&mut ctx, 8, 1, CALLBACK_A, 0, 1);
            assert_ne!(id, 0, "timeSetEvent failed");

            // Frame 0: establishes deadline anchor.
            before_present(&mut ctx);
            // Each further frame sleeps up to 40 ms; the 8 ms timer must fire at least 3 times
            // during such a sleep, the first time in its first half (on schedule, not after the
            // wait). A loaded host can wake the thread late and spoil single frames, so one good
            // frame is enough: with timers that only run after the wait there is none.
            let mut seen = Vec::new();
            let good = (0..50).any(|_| {
                ticks.borrow_mut().clear();
                let start = host::refresh::now_ns();
                before_present(&mut ctx);
                let len = host::refresh::now_ns().saturating_sub(start);
                let n = ticks.borrow().len();
                let first = ticks.borrow().first().map(|t| t.saturating_sub(start));
                seen.push((n, first, len));
                n >= 3 && first.is_some_and(|f| f * 2 < len)
            });

            crate::winmm::timeKillEvent(&mut ctx, id);
            ON_CALLBACK.with(|cb| *cb.borrow_mut() = None);

            assert!(
                good,
                "no frame with 3 timer ticks during its sleep; (ticks, first after ns, sleep ns): {seen:?}"
            );
        },
    );
}
