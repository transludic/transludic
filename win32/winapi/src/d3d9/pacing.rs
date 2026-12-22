//! Present pacing (battery on handhelds): the game thread sleeps before showing a frame,
//! instead of starting the next one at once.
//!
//! - PresentationInterval (D3DPRESENT_PARAMETERS): ONE (and DEFAULT) .. FOUR show a frame every
//!   n display refreshes, IMMEDIATE as soon as it is done. Natively the display's vblank is the
//!   refresh source: the SDL renderer presents with vsync (host sdl.rs, unless THESEUS_VSYNC=0).
//!   The sleep here ends half a refresh before the n-th refresh after the last frame shown, so the
//!   vsync'd present that follows lands on that refresh and nothing waits by spinning. Headless
//!   runs and THESEUS_VSYNC=0 have no vblank: the interval doesn't wait there (today's behaviour).
//!   **Opt-in (THESEUS_D3D9_PACE=1):** the refresh comes from FullScreen_RefreshRateInHz, which
//!   D3D requires to be 0 when windowed, so a windowed device would be paced at an assumed 60 Hz
//!   and a game on a 120/144 Hz display would drop to 60/72 fps. Until the display's period is
//!   known here (the pace lane's host refresh clock, `host::refresh::period_ns` on pace-fixes,
//!   reads SDL's display mode), the default is vsync alone: every frame on the next refresh at
//!   the display's real rate, as wined3d's swap interval 1 does.
//!   Wine: dlls/d3d9/device.c wined3dswapinterval_from_d3d (IMMEDIATE 0, DEFAULT/ONE 1 .. FOUR
//!   4) and dlls/wined3d/swapchain.c swapchain_gl_set_swap_interval (wglSwapIntervalEXT): the
//!   driver's swap interval on the real display, never a sleep. Where we differ (the default:
//!   TWO..FOUR shown every refresh, IMMEDIATE still vsync'd natively; headless and
//!   THESEUS_VSYNC=0: no vblank at all) a faked!(differs) says so.
//! - THESEUS_FPS_CAP=<n>: at most n frames a second, headless too: deadlines `1/n` apart.
//!
//! The sleep is to an absolute deadline (clock_nanosleep TIMER_ABSTIME on CLOCK_MONOTONIC), in
//! steps of at most STEP_NS with due timer callbacks run between steps, as pace.rs does for 2D;
//! the game's clock is untouched. A frame that is late already (its deadline passed) never waits,
//! and the next deadline restarts from it, so a slow frame never adds a wait.

use runtime::Context;
use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

/// D3DPRESENT_INTERVAL_IMMEDIATE.
pub const INTERVAL_IMMEDIATE: u32 = 0x8000_0000;
/// The longest single sleep: timer callbacks come due at least this often while waiting.
const STEP_NS: u64 = 4_000_000;
const SEC: u64 = 1_000_000_000;

/// Display refreshes between frames for a PresentationInterval (DEFAULT 0 and ONE: 1, TWO: 2,
/// THREE: 3, FOUR: 4); 0 for IMMEDIATE (and an invalid value, which CreateDevice refused).
pub fn refreshes(interval: u32) -> u64 {
    match interval {
        0 | 1 => 1,
        2 => 2,
        4 => 3,
        8 => 4,
        _ => 0,
    }
}

/// The frame period THESEUS_FPS_CAP asks for (0: no cap).
pub fn cap_period(cap: Option<u32>) -> u64 {
    match cap {
        Some(n) => SEC.checked_div(u64::from(n)).unwrap_or(0),
        _ => 0,
    }
}

/// When the next frame may be shown: the cap's deadline (`last_deadline + cap`) and the
/// interval's (`last_shown + (n - 1/2) refreshes`, vsync then ends it on the n-th refresh); the
/// later of them, or None when neither applies. `refresh` is a refresh in ns.
pub fn deadline(
    last_deadline: Option<u64>,
    last_shown: Option<u64>,
    cap: u64,
    refreshes: u64,
    refresh: u64,
) -> Option<u64> {
    let by_cap = last_deadline
        .filter(|_| cap != 0)
        .map(|d| d.saturating_add(cap));
    let by_vblank = last_shown
        .filter(|_| refreshes != 0 && refresh != 0)
        .map(|s| {
            s.saturating_add(
                refreshes
                    .saturating_mul(refresh)
                    .saturating_sub(refresh >> 1),
            )
        });
    by_cap.max(by_vblank)
}

/// How long to wait at `now` for `target`: None when it has passed (a slow frame never waits).
pub fn wait(target: Option<u64>, now: u64) -> Option<u64> {
    target.and_then(|t| t.checked_sub(now)).filter(|&d| d != 0)
}

/// The cap's next deadline chain point: the deadline waited for, or `now` for a late frame (so
/// a slow frame doesn't make the next ones hurry to catch up).
pub fn next_anchor(target: Option<u64>, now: u64) -> u64 {
    target.filter(|&t| t > now).unwrap_or(now)
}

fn env_cap() -> u64 {
    static CAP: OnceLock<u64> = OnceLock::new();
    *CAP.get_or_init(|| {
        cap_period(host::env_var("THESEUS_FPS_CAP").and_then(|v| v.trim().parse().ok()))
    })
}

/// THESEUS_D3D9_PACE=1: pace PresentationInterval by sleeping (see the module comment).
#[cfg(not(target_family = "wasm"))]
fn interval_pacing() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| host::env_var("THESEUS_D3D9_PACE").as_deref() == Some("1"))
}

/// True for the first Present of `device` with `interval` (`noted` holds the last pair seen):
/// note_interval_differs runs once per device and interval, not every Present (issue 2389:
/// every headless D3D9 smoke's faked tally counted every Present).
#[cfg_attr(target_family = "wasm", allow(dead_code))]
pub(crate) fn first_present_of(noted: &AtomicU64, device: u32, interval: u32) -> bool {
    let key = ((device as u64) << 32) | interval as u64;
    noted.swap(key, Ordering::Relaxed) != key
}

/// The interval this Present gets differs from the driver swap interval Wine sets.
#[cfg(not(target_family = "wasm"))]
fn note_interval_differs(interval: u32, vblank: bool) {
    if !vblank {
        if interval != INTERVAL_IMMEDIATE {
            crate::faked::faked!(
                kind: "differs",
                "d3d9",
                "Present: PresentationInterval not waited for (headless or THESEUS_VSYNC=0: no vblank; Wine: the driver's swap interval)"
            );
        }
    } else if interval == INTERVAL_IMMEDIATE {
        crate::faked::faked!(
            kind: "differs",
            "d3d9",
            "Present: D3DPRESENT_INTERVAL_IMMEDIATE still waits for the host's vsync (Wine: swap interval 0)"
        );
    } else if refreshes(interval) > 1 && !interval_pacing() {
        crate::faked::faked!(
            kind: "differs",
            "d3d9",
            "Present: PresentationInterval TWO..FOUR shown every refresh (Wine: swap interval 2..4; THESEUS_D3D9_PACE=1 sleeps for it)"
        );
    }
}

/// A vsync'd display to pace the interval against (natively: not headless, THESEUS_VSYNC != 0).
fn vblank() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        !cfg!(target_family = "wasm")
            && host::env_var("THESEUS_VSYNC").as_deref() != Some("0")
            && host::env_var("THESEUS_HEADLESS").as_deref() != Some("1")
    })
}

#[cfg(not(target_family = "wasm"))]
fn now_ns() -> u64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: clock_gettime writes the timespec it is given.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    (ts.tv_sec as u64)
        .saturating_mul(SEC)
        .saturating_add(ts.tv_nsec as u64)
}

#[cfg(not(target_family = "wasm"))]
fn sleep_until(t: u64) {
    let ts = libc::timespec {
        tv_sec: t.checked_div(SEC).unwrap_or(0) as libc::time_t,
        tv_nsec: t.checked_rem(SEC).unwrap_or(0) as libc::c_long,
    };
    // Apple platforms have no clock_nanosleep: a relative nanosleep to the same monotonic deadline.
    #[cfg(target_vendor = "apple")]
    {
        let _ = ts;
        let left = t.saturating_sub(now_ns());
        if left > 0 {
            let rel = libc::timespec {
                tv_sec: left.checked_div(SEC).unwrap_or(0) as libc::time_t,
                tv_nsec: left.checked_rem(SEC).unwrap_or(0) as libc::c_long,
            };
            // SAFETY: a relative sleep; EINTR just ends this step early.
            unsafe { libc::nanosleep(&rel, std::ptr::null_mut()) };
        }
    }
    // SAFETY: an absolute sleep on the monotonic clock; EINTR just ends this step early.
    #[cfg(not(target_vendor = "apple"))]
    unsafe {
        libc::clock_nanosleep(
            libc::CLOCK_MONOTONIC,
            libc::TIMER_ABSTIME,
            &ts,
            std::ptr::null_mut(),
        )
    };
}

thread_local! {
    static LAST_DEADLINE: Cell<Option<u64>> = const { Cell::new(None) };
    static LAST_SHOWN: Cell<Option<u64>> = const { Cell::new(None) };
}

/// Before showing a frame (Present, with the device state unlocked): sleep until it is due.
/// `device` is the presenting device, `interval` the PresentationInterval, `hz` the
/// display's refresh rate (0: 60; used only with THESEUS_D3D9_PACE=1).
pub fn before_show(ctx: &mut Context, device: u32, interval: u32, hz: u32) {
    #[cfg(target_family = "wasm")]
    {
        let _ = (ctx, device, interval, hz);
    }
    #[cfg(not(target_family = "wasm"))]
    {
        static NOTED: AtomicU64 = AtomicU64::new(u64::MAX);
        let cap = env_cap();
        let vb = vblank();
        if first_present_of(&NOTED, device, interval) {
            note_interval_differs(interval, vb);
        }
        // Opt-in only: the windowed refresh rate isn't known here (module comment).
        let n = if vb && interval_pacing() {
            refreshes(interval)
        } else {
            0
        };
        if cap == 0 && n == 0 {
            return;
        }
        // hz 0 (unknown): 60 Hz.
        let refresh = SEC.checked_div(u64::from(hz)).unwrap_or(16_666_666);
        let target = deadline(LAST_DEADLINE.get(), LAST_SHOWN.get(), cap, n, refresh);
        let start = now_ns();
        LAST_DEADLINE.set(Some(next_anchor(target, start)));
        let Some(t) = target.filter(|_| wait(target, start).is_some()) else {
            return;
        };
        loop {
            if !crate::kernel32::in_critical_section() {
                crate::winmm::run_timers(ctx);
            }
            let now = now_ns();
            if now >= t {
                break;
            }
            let step = t.min(now.saturating_add(STEP_NS));
            crate::gil::blocking(|| sleep_until(step));
        }
    }
}

/// After the frame was shown (the vsync'd present returned): the interval counts from here.
pub fn after_show() {
    #[cfg(not(target_family = "wasm"))]
    if (vblank() && interval_pacing()) || env_cap() != 0 {
        LAST_SHOWN.set(Some(now_ns()));
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
#[path = "pacing_tests_sleep.rs"]
mod tests_sleep;

#[cfg(test)]
mod tests {
    use super::*;

    const R: u64 = SEC / 60;

    #[test]
    fn immediate_never_waits() {
        assert_eq!(refreshes(INTERVAL_IMMEDIATE), 0);
        let t = deadline(Some(0), Some(0), 0, refreshes(INTERVAL_IMMEDIATE), R);
        assert_eq!(t, None);
        assert_eq!(wait(t, 1), None);
    }

    /// Issue 2389: the interval note once per device and interval, again for another of either.
    #[test]
    fn interval_noted_once_per_device() {
        let noted = AtomicU64::new(u64::MAX);
        assert!(first_present_of(&noted, 0x1000, 1));
        assert!(!first_present_of(&noted, 0x1000, 1));
        assert!(!first_present_of(&noted, 0x1000, 1));
        assert!(first_present_of(&noted, 0x2000, 1));
        assert!(first_present_of(&noted, 0x2000, 0x8000_0000));
        assert!(!first_present_of(&noted, 0x2000, 0x8000_0000));
    }

    #[test]
    fn deadline_math() {
        assert_eq!(cap_period(Some(60)), 16_666_666);
        assert_eq!(cap_period(Some(0)), 0);
        assert_eq!(cap_period(None), 0);
        // Cap: the previous deadline plus the period, absolute (not now + period).
        assert_eq!(deadline(Some(1_000), None, 10_000, 0, R), Some(11_000));
        assert_eq!(wait(Some(11_000), 4_000), Some(7_000));
        // Interval ONE: half a refresh after the last frame shown; TWO: one and a half.
        assert_eq!(deadline(None, Some(0), 0, refreshes(1), R), Some(R - R / 2));
        assert_eq!(
            deadline(None, Some(0), 0, refreshes(2), R),
            Some(2 * R - R / 2)
        );
        assert_eq!(refreshes(8), 4);
        // Both: the later.
        assert_eq!(
            deadline(Some(0), Some(0), 20_000_000, 1, R),
            Some(20_000_000)
        );
        // First frame: nothing to count from.
        assert_eq!(deadline(None, None, 10_000, 1, R), None);
    }

    #[test]
    fn slow_frame_never_adds_a_wait() {
        let t = deadline(Some(0), Some(0), cap_period(Some(60)), 1, R);
        // The frame took 30 ms: past both deadlines.
        assert_eq!(wait(t, 30_000_000), None);
        // And the next deadline counts from it, not from the missed one.
        assert_eq!(next_anchor(t, 30_000_000), 30_000_000);
        // An early frame anchors on the deadline it waited for.
        assert_eq!(next_anchor(t, 1_000), t.unwrap());
    }
}
