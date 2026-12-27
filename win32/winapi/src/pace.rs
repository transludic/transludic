//! Frame pacing for 2D programs that draw as fast as they can (THESEUS_PACE_2D=1).
//!
//! StarCraft redraws and presents its DirectDraw primary on every pass of its main loop: ~117
//! frames a second on an iPad, of which the display shows 60; the rest cost battery and heat.
//! Here a program that has shown a frame since its last look for messages waits, at its next
//! PeekMessage, for the display's next refresh (on the web the page's animation frames,
//! host::refresh_count; natively a clock at the display's refresh rate, host::refresh, which a
//! handheld such as the Steam Deck needs as much: host::pace_refresh_count). Pacing at the message
//! loop rather than at each present keeps a frame made of several blits to the primary to one
//! wait. Nothing waits if a refresh already came since the last frame (a slow frame).
//!
//! The program's time doesn't change: due timer callbacks run while waiting (its game logic runs
//! on timers and the clock, not on frames), the wait is at most a refresh (or MAX_WAIT_MS when
//! the page's animation frames stop), and the message it then looks for includes any input that
//! came meanwhile. The thread sleeps until the refresh or the next timer callback's due time,
//! whichever comes first: one wakeup per refresh plus one per callback, not a poll.

use std::cell::Cell;
use std::sync::OnceLock;

use runtime::Context;

pub(crate) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| host::env_var("THESEUS_PACE_2D").as_deref() == Some("1"))
}

/// The longest a frame waits for a refresh: a hidden page whose animation frames stopped still
/// runs ~20 frames a second.
const MAX_WAIT_MS: u32 = 50;
/// On the web, the least time between frames: a 60 Hz display's refreshes (16.7 ms apart) pass,
/// every other one of a 120 Hz display's (the page's refresh period isn't known here).
#[cfg(target_family = "wasm")]
const MIN_FRAME_MS: u32 = 12;

/// The least time between frames (ms): on the web MIN_FRAME_MS, natively from the display's
/// period (min_frame_ms_for).
fn min_frame_ms() -> u32 {
    #[cfg(target_family = "wasm")]
    return MIN_FRAME_MS;
    #[cfg(not(target_family = "wasm"))]
    min_frame_ms_for(host::refresh::period_ns())
}

/// The least time between frames (ms) on a display refreshing every `period_ns`: every k-th
/// refresh passes, for the largest k that still gives 60 frames a second or more (60 and 90 Hz:
/// every refresh, so a Steam Deck OLED's 90 Hz gives 90 unless the game draws slower; 120 and
/// 144 Hz: every other, 60 and 72; 240 Hz: every 4th). The time is halfway between the (k-1)-th
/// and the k-th refresh after the last frame, so host::time's whole ms can't move either across.
#[cfg_attr(target_family = "wasm", allow(dead_code))]
fn min_frame_ms_for(period_ns: u64) -> u32 {
    /// A hair over 1/60 s: a 59.94 Hz display's period still fits once.
    const FRAME_60_NS: u64 = 16_700_000;
    let p = period_ns.max(1);
    let k = FRAME_60_NS.div_euclid(p).max(1);
    let ms = k
        .saturating_mul(2)
        .saturating_sub(1)
        .saturating_mul(p)
        .div_euclid(2_000_000);
    u32::try_from(ms).unwrap_or(u32::MAX)
}
/// On the web, the longest single wait: the page's refresh wakes the wait, and this bounds how
/// late a timer callback set meanwhile runs (tuned on the iPad; natively the wait is to the
/// refresh or the next callback's due time, whichever comes first).
#[cfg(target_family = "wasm")]
const STEP_MS: u32 = 4;

thread_local! {
    /// A frame was presented since the last wait.
    static PRESENTED: Cell<bool> = const { Cell::new(false) };
    /// The refresh count when the last wait ended.
    static SEEN: Cell<Option<u32>> = const { Cell::new(None) };
    /// The time (host::time, ms) the last wait ended.
    static LAST: Cell<u32> = const { Cell::new(0) };
    /// Sleeps so far (for tests).
    static SLEEPS: Cell<u32> = const { Cell::new(0) };
    /// Native 3D/present pacer: the last frame's absolute deadline anchor (CLOCK_MONOTONIC ns).
    static FRAME_DEADLINE: Cell<Option<u64>> = const { Cell::new(None) };
    /// Native 3D/present pacer: sleeps performed so far (for tests).
    static FRAME_SLEEPS: Cell<u32> = const { Cell::new(0) };
}

/// Longest single sleep step when waiting for a frame deadline (ns). Every rate >= 20 FPS
/// (period <= 50 ms) sleeps in one single `clock_nanosleep(TIMER_ABSTIME)` wakeup when no timer
/// is due sooner; slower caps still check for newly registered timers at least every 50 ms.
#[cfg(not(target_family = "wasm"))]
const MAX_FRAME_STEP_NS: u64 = 50_000_000;

/// Compute the next inter-frame sleep target and deadline anchor (CLOCK_MONOTONIC ns).
///
/// - Uncapped (`period_ns == 0`) or first frame (`last_deadline == None`): no sleep, anchor at `now_ns`.
/// - Fast frame (`last + period_ns > now_ns`): sleep to `target = last + period_ns` and anchor at
///   `target` (absolute grid, zero drift).
/// - Slow frame (`last + period_ns <= now_ns`): no sleep, re-anchor at `now_ns` so a slow frame
///   never causes catch-up bursts or adds extra waits.
pub fn frame_deadline(
    last_deadline: Option<u64>,
    period_ns: u64,
    now_ns: u64,
) -> (Option<u64>, u64) {
    if period_ns == 0 {
        return (None, now_ns);
    }
    let Some(last) = last_deadline else {
        return (None, now_ns);
    };
    let target = last.saturating_add(period_ns);
    if target > now_ns {
        (Some(target), target)
    } else {
        (None, now_ns)
    }
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn frame_deadline_get() -> Option<u64> {
    FRAME_DEADLINE.get()
}

#[cfg(not(target_family = "wasm"))]
pub(crate) fn frame_deadline_set(v: Option<u64>) {
    FRAME_DEADLINE.set(v);
}

/// Sleep until CLOCK_MONOTONIC reaches `target` (ns) using `host::refresh::sleep_until`
/// (`clock_nanosleep(TIMER_ABSTIME)` — single wakeup, zero busy-spin, zero drift), running due
/// Win32 multimedia timers (`winmm`) on schedule and releasing the GIL while asleep.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn sleep_until_frame(ctx: &mut Context, target: u64) {
    crate::ddraw::without_api_lock(|| {
        loop {
            let timers = !crate::hooks::in_critical_section();
            if timers {
                crate::hooks::run_timers(ctx);
            }
            let now_ns = host::refresh::now_ns();
            if now_ns >= target {
                return;
            }
            let remaining = target.saturating_sub(now_ns);
            let mut step_ns = remaining.min(MAX_FRAME_STEP_NS);
            if timers {
                let now_ms = host::host().time();
                if let Some(due_ms) = crate::hooks::next_timer_in(now_ms) {
                    let due_ns = u64::from(due_ms.max(1) as u32).saturating_mul(1_000_000);
                    step_ns = step_ns.min(due_ns);
                }
            }
            let wake = now_ns.saturating_add(step_ns).min(target);
            FRAME_SLEEPS.set(FRAME_SLEEPS.get().wrapping_add(1));
            crate::gil::blocking(|| host::refresh::sleep_until(wake));
        }
    });
}

#[cfg(not(target_family = "wasm"))]
static SWAP_INTERVAL_ZERO: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
#[cfg(not(target_family = "wasm"))]
static SWAP_INTERVAL_ZERO_NOTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(not(target_family = "wasm"))]
fn note_swap_interval_zero_if_capped() {
    use std::sync::atomic::Ordering;
    if SWAP_INTERVAL_ZERO.load(Ordering::Relaxed)
        && !SWAP_INTERVAL_ZERO_NOTED.load(Ordering::Relaxed)
        && !SWAP_INTERVAL_ZERO_NOTED.swap(true, Ordering::Relaxed)
    {
        crate::faked::faked!(
            kind: "differs",
            "opengl32",
            "wglSwapIntervalEXT(0): SwapBuffers is still paced by the frame cap (Wine: swap interval 0)"
        );
    }
}

/// Current WGL swap interval (Wine: `dlls/win32u/window.c` initializes `win->swap_interval = 1`;
/// `dlls/win32u/opengl.c` `win32u_wglSwapIntervalEXT` stores any `int`, including negative
/// intervals, and `win32u_wglGetSwapIntervalEXT` returns it).
static WGL_SWAP_INTERVAL: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(1);

/// Store and record a WGL swap interval request (starting at 1; negative intervals stored as
/// Wine's `win32u_wglSwapIntervalEXT` does).
pub(crate) fn set_wgl_swap_interval(interval: i32) {
    WGL_SWAP_INTERVAL.store(interval, std::sync::atomic::Ordering::Relaxed);
    note_wgl_swap_interval(interval);
}

/// Return the stored WGL swap interval (defaults to 1).
pub(crate) fn wgl_swap_interval() -> i32 {
    WGL_SWAP_INTERVAL.load(std::sync::atomic::Ordering::Relaxed)
}

/// Record a WGL swap interval request. If the program asks for no wait (0) while native frame
/// pacing is active, keep the cap and log the difference once via `faked!`.
pub(crate) fn note_wgl_swap_interval(interval: i32) {
    #[cfg(target_family = "wasm")]
    let _ = interval;
    #[cfg(not(target_family = "wasm"))]
    {
        let zero = interval == 0;
        SWAP_INTERVAL_ZERO.store(zero, std::sync::atomic::Ordering::Relaxed);
        if zero && host::refresh::frame_cap_period_ns() != 0 {
            note_swap_interval_zero_if_capped();
        }
    }
}

/// Native frame-rate pacing before showing a presented frame (`D3D6/DDraw::Flip`, `SwapBuffers`;
/// `D3D9`/`D3D8` compose this with `PresentationInterval` in `d3d9::pacing`).
///
/// Zero-cost no-op on wasm, under `THESEUS_VCLOCK=1`, when `THESEUS_MAX_FPS=0`, when the display's
/// refresh rate is unknown, or in headless / `SDL_VIDEODRIVER=dummy` / `THESEUS_VSYNC=0` runs
/// without an explicit `THESEUS_MAX_FPS`.
pub fn before_present(ctx: &mut Context) {
    #[cfg(target_family = "wasm")]
    let _ = ctx;
    #[cfg(not(target_family = "wasm"))]
    {
        let period = host::refresh::frame_cap_period_ns();
        if period == 0 {
            return;
        }
        note_swap_interval_zero_if_capped();
        let now = host::refresh::now_ns();
        let (target, anchor) = frame_deadline(FRAME_DEADLINE.get(), period, now);
        FRAME_DEADLINE.set(Some(anchor));
        if let Some(t) = target {
            sleep_until_frame(ctx, t);
        }
    }
}

/// A frame went to the screen (DirectDraw: a flip, or a write to the primary).
pub fn presented() {
    if on() {
        PRESENTED.set(true);
    }
}

/// Whether a palettized frame about to be shown is the one shown last (`shown`, which then
/// becomes this one): a program that redraws an unchanged screen needn't send it to the
/// display again. Always false without pacing.
pub fn unchanged(shown: &mut Option<Vec<u8>>, pixels: &[u8], palette: &[u8; 1024]) -> bool {
    if !on() {
        return false;
    }
    let n = pixels.len();
    if let Some(last) = shown {
        if last.len() == n + palette.len() && last[..n] == *pixels && last[n..] == palette[..] {
            return true;
        }
    }
    let last = shown.get_or_insert_with(Vec::new);
    last.clear();
    last.extend_from_slice(pixels);
    last.extend_from_slice(palette);
    false
}

/// Before a look for messages: if a frame was shown since the last one, wait for the display's
/// next refresh that is at least min_frame_ms after the last frame (so ~60 a second on a 120 Hz
/// display too).
pub fn before_peek(ctx: &mut Context) {
    if !on() || !PRESENTED.get() {
        return;
    }
    PRESENTED.set(false);
    let Some(mut count) = host::pace_refresh_count() else {
        return;
    };
    let start = host::host().time();
    let min_frame = min_frame_ms();
    let ready = |count: u32, now: u32| {
        SEEN.get() != Some(count) && now.wrapping_sub(LAST.get()) >= min_frame
    };
    if ready(count, start) {
        // A refresh came since the last frame (a slow frame): no wait.
        SEEN.set(Some(count));
        LAST.set(start);
        return;
    }
    loop {
        let timers = !crate::hooks::in_critical_section();
        if timers {
            crate::hooks::run_timers(ctx);
        }
        // The time first, then the count: a count read after `now` is at least as new as it, so
        // the MAX_WAIT_MS exit below has seen every refresh up to `now` (issue 2671).
        let now = host::host().time();
        let c = host::pace_refresh_count().unwrap_or(count);
        let waited = now.wrapping_sub(start);
        if ready(c, now) || waited >= MAX_WAIT_MS {
            SEEN.set(Some(c));
            LAST.set(now);
            return;
        }
        if c != count {
            // A refresh too soon after the last frame (a fast display): wait for the next.
            SEEN.set(Some(c));
            count = c;
        }
        // Until the refresh, or the next timer callback's due time if that comes first (a timer
        // another thread sets meanwhile runs at the refresh, at most one refresh late).
        let due = timers
            .then(|| crate::hooks::next_timer_in(now))
            .flatten()
            .map(|d| d.max(0) as u32);
        let step = due.map_or(MAX_WAIT_MS, |d| d.min(MAX_WAIT_MS));
        #[cfg(target_family = "wasm")]
        let step = step.min(STEP_MS);
        let step = step.min(MAX_WAIT_MS - waited).max(1);
        SLEEPS.set(SLEEPS.get().wrapping_add(1));
        crate::gil::blocking(|| {
            host::pace_wait_refresh(count, std::time::Duration::from_millis(step as u64))
        });
    }
}

#[cfg(test)]
#[path = "pace_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "pace_tests_period.rs"]
mod tests_period;

#[cfg(test)]
#[path = "pace_tests_seen.rs"]
mod tests_seen;

#[cfg(all(test, not(target_family = "wasm")))]
#[path = "pace_tests_frame_cap.rs"]
mod tests_frame_cap;

#[cfg(all(test, not(target_family = "wasm")))]
#[path = "pace_perf_fix1_tests.rs"]
mod tests_perf_fix1_pace;
