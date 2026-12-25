//! P9: frame pacing when display refresh rate is unknown, and faked! logging when a program
//! requests no wait (wglSwapIntervalEXT(0) or D3DPRESENT_INTERVAL_IMMEDIATE) while capped.

use super::*;
use crate::test_util::{context, in_own_process};

/// When the display's refresh rate is unknown (no THESEUS_REFRESH_HZ and SDL hasn't reported a
/// display rate), native default pacing must not cap frames (must not fall back to 60 Hz).
#[test]
fn unknown_display_refresh_rate_does_not_cap() {
    in_own_process(
        concat!(
            module_path!(),
            "::unknown_display_refresh_rate_does_not_cap"
        ),
        || {
            // SAFETY: single-threaded child process before host/env init.
            unsafe {
                std::env::remove_var("THESEUS_HEADLESS");
                std::env::set_var("SDL_VIDEODRIVER", "x11");
                std::env::remove_var("THESEUS_VSYNC");
                std::env::remove_var("THESEUS_MAX_FPS");
                std::env::remove_var("THESEUS_FPS_CAP");
                std::env::remove_var("THESEUS_REFRESH_HZ");
                std::env::remove_var("THESEUS_VCLOCK");
            }
            assert!(!host::refresh::is_headless());
            assert_eq!(
                host::refresh::frame_cap_period_ns(),
                0,
                "unknown display refresh rate must not cap"
            );
            let mut ctx = context();
            for _ in 0..20 {
                before_present(&mut ctx);
            }
            assert_eq!(FRAME_SLEEPS.get(), 0);
        },
    );
}

/// Requesting wglSwapIntervalEXT(0) while capped keeps the cap and logs once via faked!.
#[test]
fn wgl_swap_interval_zero_keeps_cap_and_logs_faked_once() {
    in_own_process(
        concat!(
            module_path!(),
            "::wgl_swap_interval_zero_keeps_cap_and_logs_faked_once"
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
            assert_eq!(host::refresh::frame_cap_period_ns(), 10_000_000);
            let mut ctx = context();

            // Ask for no wait twice.
            assert!(crate::opengl32_core::wglSwapIntervalEXT(&mut ctx, 0));
            assert!(crate::opengl32_core::wglSwapIntervalEXT(&mut ctx, 0));

            // Present still keeps the 100 Hz cap.
            let start = host::refresh::now_ns();
            for _ in 0..4 {
                before_present(&mut ctx);
            }
            let elapsed = host::refresh::now_ns().saturating_sub(start);
            assert!(
                elapsed >= 30_000_000,
                "3 capped frames after wglSwapIntervalEXT(0) took only {elapsed} ns"
            );

            // Logged once through faked!.
            let hits: Vec<_> = crate::faked::snapshot()
                .into_iter()
                .filter(|(_, area, what, _)| {
                    *area == "opengl32" && what.contains("wglSwapIntervalEXT(0)")
                })
                .collect();
            assert_eq!(
                hits.len(),
                1,
                "expected one faked! site for wglSwapIntervalEXT(0), got {hits:?}"
            );
            assert_eq!(hits[0].0, "differs");
            assert_eq!(
                hits[0].3, 1,
                "expected wglSwapIntervalEXT(0) faked! logged once"
            );
        },
    );
}

/// Requesting D3DPRESENT_INTERVAL_IMMEDIATE while capped keeps the cap and logs once via faked!,
/// even when vblank() is false (e.g. headless with THESEUS_MAX_FPS).
#[test]
fn d3d9_immediate_keeps_cap_and_logs_faked_once() {
    in_own_process(
        concat!(
            module_path!(),
            "::d3d9_immediate_keeps_cap_and_logs_faked_once"
        ),
        || {
            // SAFETY: single-threaded child process before host/env init.
            unsafe {
                std::env::set_var("THESEUS_MAX_FPS", "100");
            }
            let mut ctx = context();
            assert_eq!(host::refresh::frame_cap_period_ns(), 10_000_000);

            let start = host::refresh::now_ns();
            for _ in 0..4 {
                crate::d3d9::pacing::before_show(
                    &mut ctx,
                    0x1000,
                    crate::d3d9::pacing::INTERVAL_IMMEDIATE,
                    0,
                );
            }
            // Second device with IMMEDIATE must not log a second time.
            crate::d3d9::pacing::before_show(
                &mut ctx,
                0x2000,
                crate::d3d9::pacing::INTERVAL_IMMEDIATE,
                0,
            );
            let elapsed = host::refresh::now_ns().saturating_sub(start);
            assert!(
                elapsed >= 30_000_000,
                "capped IMMEDIATE presents took only {elapsed} ns"
            );

            let hits: Vec<_> = crate::faked::snapshot()
                .into_iter()
                .filter(|(_, area, what, _)| {
                    *area == "d3d9" && what.contains("D3DPRESENT_INTERVAL_IMMEDIATE")
                })
                .collect();
            assert_eq!(
                hits.len(),
                1,
                "expected one faked! site for D3DPRESENT_INTERVAL_IMMEDIATE, got {hits:?}"
            );
            assert_eq!(hits[0].0, "differs");
            assert_eq!(
                hits[0].3, 1,
                "expected D3DPRESENT_INTERVAL_IMMEDIATE faked! logged once"
            );
        },
    );
}

/// T9: WGL swap interval starts at 1, stores what `wglSwapIntervalEXT` sets (including negative
/// intervals, as Wine's `dlls/win32u/opengl.c` `win32u_wglSwapIntervalEXT` does), and returns it
/// from `wglGetSwapIntervalEXT` in both `gl::exports` and `opengl32_core`.
#[test]
fn wgl_swap_interval_defaults_to_one_and_round_trips_negative() {
    in_own_process(
        concat!(
            module_path!(),
            "::wgl_swap_interval_defaults_to_one_and_round_trips_negative"
        ),
        || {
            let mut ctx = context();
            assert_eq!(crate::gl::exports::wglGetSwapIntervalEXT(&mut ctx), 1);
            assert_eq!(crate::opengl32_core::wglGetSwapIntervalEXT(&mut ctx), 1);

            assert_eq!(crate::gl::exports::wglSwapIntervalEXT(&mut ctx, 0), 1);
            assert_eq!(crate::gl::exports::wglGetSwapIntervalEXT(&mut ctx), 0);
            assert_eq!(crate::opengl32_core::wglGetSwapIntervalEXT(&mut ctx), 0);

            assert!(crate::opengl32_core::wglSwapIntervalEXT(&mut ctx, 2));
            assert_eq!(crate::gl::exports::wglGetSwapIntervalEXT(&mut ctx), 2);
            assert_eq!(crate::opengl32_core::wglGetSwapIntervalEXT(&mut ctx), 2);

            assert_eq!(
                crate::gl::exports::wglSwapIntervalEXT(&mut ctx, (-1i32) as u32),
                1
            );
            assert_eq!(
                crate::gl::exports::wglGetSwapIntervalEXT(&mut ctx) as i32,
                -1
            );
            assert_eq!(crate::opengl32_core::wglGetSwapIntervalEXT(&mut ctx), -1);
        },
    );
}
