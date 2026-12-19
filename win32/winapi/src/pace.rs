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
/// The least time between frames: a 60 Hz display's refreshes (16.7 ms apart) pass, every
/// other one of a 120 Hz display's.
const MIN_FRAME_MS: u32 = 12;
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
/// next refresh that is at least MIN_FRAME_MS after the last frame (so ~60 a second on a 120 Hz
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
    let ready = |count: u32, now: u32| {
        SEEN.get() != Some(count) && now.wrapping_sub(LAST.get()) >= MIN_FRAME_MS
    };
    if ready(count, start) {
        // A refresh came since the last frame (a slow frame): no wait.
        SEEN.set(Some(count));
        LAST.set(start);
        return;
    }
    loop {
        let timers = !crate::kernel32::in_critical_section();
        if timers {
            crate::winmm::run_timers(ctx);
        }
        let c = host::pace_refresh_count().unwrap_or(count);
        let now = host::host().time();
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
            .then(|| crate::winmm::next_timer_in(now))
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
