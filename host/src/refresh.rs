//! The display's refreshes natively, as a clock (the pace lane: battery life on handhelds).
//!
//! On the web the page counts its animation frames (host::refresh_count). Natively nothing counts
//! them: SDL3 has no vblank event or wait outside a renderer's vsync'd present, and the headless
//! and dummy drivers have no display at all. So natively the refreshes are a clock: the display's
//! refresh period (SDL's current display mode once video is up, else THESEUS_REFRESH_HZ, else
//! 60 Hz), counted from the first look. A count isn't phase-locked to the real vblank; what
//! matters for pacing is that a program drawing flat out waits a period between frames, asleep.
//!
//! A wait sleeps to an absolute deadline (clock_nanosleep TIMER_ABSTIME on CLOCK_MONOTONIC): one
//! wakeup per refresh, never a spin, and no drift from relative sleeps adding up.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

/// The refresh period SDL's display mode gave (ns; 0: not known).
static DISPLAY_NS: AtomicU64 = AtomicU64::new(0);
/// SDL initialized with a non-display video driver (`dummy` or `offscreen`).
static DUMMY_VIDEO: AtomicBool = AtomicBool::new(false);

/// SDL's display mode says the display refreshes at `hz` (0 or less: it doesn't know).
pub(crate) fn note_display_hz(hz: f32) {
    if hz.is_finite() && hz >= 20.0 && hz <= 500.0 {
        DISPLAY_NS.store((1e9 / hz as f64) as u64, Ordering::Relaxed);
    }
}

/// SDL's active video driver has no display (`dummy` or `offscreen`).
pub(crate) fn note_dummy_video() {
    DUMMY_VIDEO.store(true, Ordering::Relaxed);
}

/// Parsed value of `THESEUS_MAX_FPS` (with `THESEUS_FPS_CAP` as legacy fallback).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaxFps {
    /// Not configured: pace to the display refresh rate when native windowed and vsync is on.
    Default,
    /// Explicitly uncapped (`THESEUS_MAX_FPS=0`): never sleep between frames.
    Uncapped,
    /// Explicit inter-frame period in nanoseconds (`1_000_000_000 / fps`).
    CapNs(u64),
}

/// Parse a `THESEUS_MAX_FPS` / `THESEUS_FPS_CAP` value. Returns `None` for empty or invalid text.
pub fn parse_max_fps(val: &str) -> Option<MaxFps> {
    const SEC: u64 = 1_000_000_000;
    let s = val.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(n) = s.parse::<u32>() {
        return Some(match n {
            0 => MaxFps::Uncapped,
            n => match SEC.checked_div(u64::from(n)) {
                Some(ns) if ns > 0 => MaxFps::CapNs(ns),
                _ => MaxFps::Uncapped,
            },
        });
    }
    let fps = s.parse::<f64>().ok().filter(|v| v.is_finite())?;
    if fps <= 0.0 {
        return Some(MaxFps::Uncapped);
    }
    let ns = (1e9 / fps) as u64;
    Some(if ns == 0 {
        MaxFps::Uncapped
    } else {
        MaxFps::CapNs(ns)
    })
}

/// Configured `THESEUS_MAX_FPS` (falling back to `THESEUS_FPS_CAP`), cached on first read.
pub fn max_fps() -> MaxFps {
    static CAP: OnceLock<MaxFps> = OnceLock::new();
    *CAP.get_or_init(|| {
        crate::env_var("THESEUS_MAX_FPS")
            .and_then(|v| parse_max_fps(&v))
            .or_else(|| crate::env_var("THESEUS_FPS_CAP").and_then(|v| parse_max_fps(&v)))
            .unwrap_or(MaxFps::Default)
    })
}

/// True when an explicit positive `THESEUS_MAX_FPS` / `THESEUS_FPS_CAP` cap is set.
pub fn has_explicit_max_fps() -> bool {
    matches!(max_fps(), MaxFps::CapNs(_))
}

/// True when running without a real display (`THESEUS_HEADLESS`, `SDL_VIDEODRIVER=dummy`,
/// `SDL_VIDEO_DRIVER=dummy`, `offscreen`, or SDL initialized with a dummy video driver).
pub fn is_headless() -> bool {
    static ENV_HEADLESS: OnceLock<bool> = OnceLock::new();
    let env = *ENV_HEADLESS.get_or_init(|| {
        let is_dummy = |k: &str| {
            crate::env_var(k).is_some_and(|v| {
                v.eq_ignore_ascii_case("dummy") || v.eq_ignore_ascii_case("offscreen")
            })
        };
        crate::env_var("THESEUS_HEADLESS").is_some_and(|v| !v.is_empty())
            || is_dummy("SDL_VIDEODRIVER")
            || is_dummy("SDL_VIDEO_DRIVER")
    });
    env || DUMMY_VIDEO.load(Ordering::Relaxed)
}

/// True when `THESEUS_VSYNC=0` is set.
pub fn vsync_disabled() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| crate::env_var("THESEUS_VSYNC").as_deref() == Some("0"))
}

/// Resolve the inter-frame pacing period (ns; 0 = disabled / zero-cost no-op).
///
/// - Virtual clock (`vclock`): always 0 (never sleep in deterministic benchmarks).
/// - `MaxFps::Uncapped` (`THESEUS_MAX_FPS=0`): always 0.
/// - `MaxFps::CapNs(ns)` (explicit `THESEUS_MAX_FPS=<N>`): `ns`.
/// - `MaxFps::Default`: 0 when headless/dummy or `THESEUS_VSYNC=0`, else `display_period_ns()`.
pub fn resolve_frame_period_ns(
    max_fps: MaxFps,
    vclock: bool,
    headless: bool,
    vsync_off: bool,
    display_period_ns: impl FnOnce() -> u64,
) -> u64 {
    if vclock {
        return 0;
    }
    match max_fps {
        MaxFps::Uncapped => 0,
        MaxFps::CapNs(ns) => ns,
        MaxFps::Default => {
            if headless || vsync_off {
                0
            } else {
                display_period_ns()
            }
        }
    }
}

/// Active native inter-frame pacing period in ns (0 = disabled).
/// Queries `known_period_ns()` only when native default pacing is active, so SDL window creation
/// can record the display's real refresh rate before the first present; if the display's rate is
/// unknown (0 / `None`), returns 0 (uncapped).
pub fn frame_cap_period_ns() -> u64 {
    resolve_frame_period_ns(
        max_fps(),
        crate::vclock::on(),
        is_headless(),
        vsync_disabled(),
        || known_period_ns().unwrap_or(0),
    )
}

/// The display's refresh period (ns) if known (`THESEUS_REFRESH_HZ` or SDL's display mode), or
/// `None` when the rate isn't known. `THESEUS_REFRESH_HZ` is parsed once so each present only
/// reads `DISPLAY_NS`.
pub fn known_period_ns() -> Option<u64> {
    static ENV_NS: OnceLock<Option<u64>> = OnceLock::new();
    let env = *ENV_NS.get_or_init(|| {
        crate::env_var("THESEUS_REFRESH_HZ")
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|hz| (20.0..=500.0).contains(hz))
            .map(|hz| (1e9 / hz) as u64)
    });
    if let Some(ns) = env {
        return Some(ns);
    }
    let ns = DISPLAY_NS.load(Ordering::Relaxed);
    (ns != 0).then_some(ns)
}

/// The refresh period (ns): THESEUS_REFRESH_HZ, else the display's, else 60 Hz. Fixed at the
/// first ask, so the count doesn't jump.
pub fn period_ns() -> u64 {
    static NS: OnceLock<u64> = OnceLock::new();
    *NS.get_or_init(|| known_period_ns().unwrap_or(1_000_000_000 / 60))
}

/// CLOCK_MONOTONIC (ns): the clock the deadlines are on.
pub fn now_ns() -> u64 {
    #[cfg(unix)]
    {
        let mut ts = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: a valid timespec to fill; CLOCK_MONOTONIC always exists.
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
        (ts.tv_sec as u64)
            .saturating_mul(1_000_000_000)
            .saturating_add(ts.tv_nsec as u64)
    }
    #[cfg(not(unix))]
    {
        static START: OnceLock<std::time::Instant> = OnceLock::new();
        START
            .get_or_init(std::time::Instant::now)
            .elapsed()
            .as_nanos() as u64
    }
}

/// Where the count starts (CLOCK_MONOTONIC ns).
fn epoch() -> u64 {
    static EPOCH: OnceLock<u64> = OnceLock::new();
    *EPOCH.get_or_init(now_ns)
}

/// The refreshes counted so far.
pub fn count() -> u32 {
    count_at(now_ns())
}

fn count_at(now: u64) -> u32 {
    (now.saturating_sub(epoch()) / period_ns().max(1)) as u32
}

/// When refresh `n` (the count's n-th step) comes, CLOCK_MONOTONIC ns. The count is u32 and
/// wraps (after ~2 years at 60 Hz): `n` is taken as the one nearest the count now.
fn time_of(n: u32, now: u64) -> u64 {
    let cur = count_at(now);
    let ahead = n.wrapping_sub(cur) as i32 as i64;
    let base = epoch().saturating_add(cur as u64 * period_ns());
    base.saturating_add_signed(ahead.saturating_mul(period_ns() as i64))
}

/// Sleep until the count is past `seen` or `max` has gone by, whichever comes first. Returns the
/// deadline it slept to (CLOCK_MONOTONIC ns).
pub fn wait(seen: u32, max: Duration) -> u64 {
    let now = now_ns();
    let next = time_of(seen.wrapping_add(1), now);
    let deadline = next.min(now.saturating_add(max.as_nanos().min(u64::MAX as u128) as u64));
    sleep_until(deadline);
    deadline
}

/// Sleep until CLOCK_MONOTONIC reaches `deadline` (ns): an absolute deadline, so an interrupted or
/// late-started sleep still ends on time.
pub fn sleep_until(deadline: u64) {
    #[cfg(target_os = "linux")]
    {
        let ts = libc::timespec {
            tv_sec: (deadline / 1_000_000_000) as libc::time_t,
            tv_nsec: (deadline % 1_000_000_000) as libc::c_long,
        };
        loop {
            // SAFETY: a valid timespec; no remainder is asked for (TIMER_ABSTIME).
            let r = unsafe {
                libc::clock_nanosleep(
                    libc::CLOCK_MONOTONIC,
                    libc::TIMER_ABSTIME,
                    &ts,
                    std::ptr::null_mut(),
                )
            };
            if r != libc::EINTR {
                return;
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let now = now_ns();
        if deadline > now {
            std::thread::sleep(Duration::from_nanos(deadline - now));
        }
    }
}

/// Sleep while `*word` is `val`, until CLOCK_MONOTONIC reaches `deadline` (ns) or `wake_word` is
/// called on it (Linux: a private futex wait with an absolute timeout; elsewhere a sleep of at
/// most a millisecond, the poll it replaces).
pub fn wait_word_until(word: &AtomicU32, val: u32, deadline: u64) {
    #[cfg(target_os = "linux")]
    {
        let ts = libc::timespec {
            tv_sec: (deadline / 1_000_000_000) as libc::time_t,
            tv_nsec: (deadline % 1_000_000_000) as libc::c_long,
        };
        // SAFETY: a futex wait on a live atomic word with a valid absolute timeout; it returns
        // at once if the word isn't `val`.
        unsafe {
            libc::syscall(
                libc::SYS_futex,
                word.as_ptr(),
                libc::FUTEX_WAIT_BITSET | libc::FUTEX_PRIVATE_FLAG,
                val,
                &ts as *const libc::timespec,
                std::ptr::null::<u32>(),
                libc::FUTEX_BITSET_MATCH_ANY,
            );
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (word, val);
        sleep_until(deadline.min(now_ns().saturating_add(1_000_000)));
    }
}

/// Wake the threads in wait_word_until on `word`.
pub fn wake_word(word: &AtomicU32) {
    #[cfg(target_os = "linux")]
    // SAFETY: a futex wake on a live atomic word.
    unsafe {
        libc::syscall(
            libc::SYS_futex,
            word.as_ptr(),
            libc::FUTEX_WAKE | libc::FUTEX_PRIVATE_FLAG,
            i32::MAX,
        );
    }
    #[cfg(not(target_os = "linux"))]
    let _ = word;
}

#[cfg(test)]
mod tests {
    use super::*;

    // Deadlines, not wall-clock upper bounds: a test machine may be loaded or frozen meanwhile,
    // which only makes a sleep end later.

    #[test]
    fn wait_sleeps_to_the_next_refresh() {
        let p = period_ns();
        let seen = count();
        let before = now_ns();
        let deadline = wait(seen, Duration::from_secs(1));
        assert!(now_ns() >= deadline, "woke before its deadline");
        assert_ne!(count(), seen);
        // The refresh after `seen`: within a period of the call, on the count's grid.
        assert!(deadline > before && deadline - before <= p);
        assert_eq!((deadline - epoch()) % p, 0);
    }

    #[test]
    fn wait_ends_at_max_first() {
        let before = now_ns();
        let deadline = wait(count().wrapping_add(10), Duration::from_millis(2));
        let after = now_ns();
        assert!(after >= deadline);
        assert!(deadline >= before + 2_000_000 && deadline <= after);
    }

    #[test]
    fn a_count_already_passed_doesnt_wait() {
        let before = now_ns();
        let deadline = wait(count().wrapping_sub(3), Duration::from_secs(1));
        assert!(deadline <= before, "slept to a refresh already passed");
    }

    #[test]
    fn sleep_until_is_absolute() {
        let start = now_ns();
        sleep_until(start + 3_000_000);
        assert!(now_ns() >= start + 3_000_000);
    }

    #[test]
    fn word_wait_ends_at_its_deadline_or_a_wake() {
        static WORD: AtomicU32 = AtomicU32::new(0);
        let start = now_ns();
        wait_word_until(&WORD, 0, start + 3_000_000);
        assert!(
            now_ns() >= start + 3_000_000,
            "ended before its deadline unwoken"
        );
        // Not `val`: at once (no deadline reached).
        wait_word_until(&WORD, 1, now_ns() + 60_000_000_000);
        // A wake from another thread ends a long wait (the test would hang without it).
        let t = std::thread::spawn(|| {
            std::thread::sleep(Duration::from_millis(20));
            WORD.store(1, Ordering::SeqCst);
            wake_word(&WORD);
        });
        while WORD.load(Ordering::SeqCst) == 0 {
            wait_word_until(&WORD, 0, now_ns() + 60_000_000_000);
        }
        t.join().unwrap();
    }

    #[test]
    fn parse_max_fps_values() {
        assert_eq!(parse_max_fps("0"), Some(MaxFps::Uncapped));
        assert_eq!(parse_max_fps(" 0 "), Some(MaxFps::Uncapped));
        assert_eq!(parse_max_fps("-10"), Some(MaxFps::Uncapped));
        assert_eq!(parse_max_fps("40"), Some(MaxFps::CapNs(25_000_000)));
        assert_eq!(parse_max_fps("45"), Some(MaxFps::CapNs(1_000_000_000 / 45)));
        assert_eq!(parse_max_fps("60"), Some(MaxFps::CapNs(1_000_000_000 / 60)));
        assert_eq!(parse_max_fps("90"), Some(MaxFps::CapNs(1_000_000_000 / 90)));
        assert_eq!(parse_max_fps("100"), Some(MaxFps::CapNs(10_000_000)));
        assert_eq!(
            parse_max_fps("59.94"),
            Some(MaxFps::CapNs((1e9 / 59.94) as u64))
        );
        assert_eq!(parse_max_fps(""), None);
        assert_eq!(parse_max_fps("abc"), None);
        assert_eq!(parse_max_fps("NaN"), None);
        assert_eq!(parse_max_fps("inf"), None);
    }

    #[test]
    fn resolve_frame_period_rules() {
        let disp_90 = || 1_000_000_000 / 90;
        let disp_60 = || 1_000_000_000 / 60;
        // Native windowed (Steam Deck LCD / OLED): paces to display refresh by default.
        assert_eq!(
            resolve_frame_period_ns(MaxFps::Default, false, false, false, disp_90),
            1_000_000_000 / 90
        );
        assert_eq!(
            resolve_frame_period_ns(MaxFps::Default, false, false, false, disp_60),
            1_000_000_000 / 60
        );
        // Headless / dummy / THESEUS_VSYNC=0 / vclock / THESEUS_MAX_FPS=0: zero-cost no-op (0).
        assert_eq!(
            resolve_frame_period_ns(MaxFps::Default, false, true, false, disp_60),
            0
        );
        assert_eq!(
            resolve_frame_period_ns(MaxFps::Default, false, false, true, disp_60),
            0
        );
        assert_eq!(
            resolve_frame_period_ns(MaxFps::Default, true, false, false, disp_60),
            0
        );
        assert_eq!(
            resolve_frame_period_ns(MaxFps::Uncapped, false, false, false, disp_60),
            0
        );
        // Explicit cap: overrides display refresh and vsync, works headless, still disabled under vclock.
        assert_eq!(
            resolve_frame_period_ns(MaxFps::CapNs(25_000_000), false, false, false, disp_90),
            25_000_000
        );
        assert_eq!(
            resolve_frame_period_ns(MaxFps::CapNs(10_000_000), false, true, true, disp_90),
            10_000_000
        );
        assert_eq!(
            resolve_frame_period_ns(MaxFps::CapNs(10_000_000), true, false, false, disp_90),
            0
        );
    }

    #[cfg(unix)]
    #[test]
    fn inter_frame_sleep_at_100_fps_does_not_spin() {
        let cpu_ns = || {
            let mut ts = libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            // SAFETY: valid timespec.
            unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
            (ts.tv_sec as u64) * 1_000_000_000 + (ts.tv_nsec as u64)
        };
        let period = 10_000_000u64; // 100 FPS = 10 ms
        let cpu_start = cpu_ns();
        let wall_start = now_ns();
        let mut deadline = wall_start;
        for _ in 0..4 {
            deadline += period;
            sleep_until(deadline);
            assert!(now_ns() >= deadline, "woke before absolute deadline");
        }
        let wall = now_ns() - wall_start;
        let cpu = cpu_ns() - cpu_start;
        assert!(wall >= 4 * period, "4 frames took only {wall} ns");
        assert!(
            cpu * 10 < wall,
            "sleep spun: {cpu} ns CPU in {wall} ns wall"
        );
    }
}
