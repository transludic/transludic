//! Frame pacing. A DOS game of the Build engine's era draws frames as fast as the CPU allows (Duke
//! Nukem 3D shows its frame counter in the hundreds on a fast machine): it draws into memory, copies
//! the frame into video memory, and starts the next at once. Translated, that is thousands of frames
//! a second natively, of which the host shows one per display refresh; the rest keep a core (an
//! iPhone's) busy for nothing.
//!
//! So when the program finishes a frame (a whole-frame copy into video memory, or a VBE page flip:
//! runtime::dos::watch_frame_copies), the frame is presented then, and the program waits for the
//! display's next refresh before it draws another: on the web the page's animation frames
//! (host::refresh_count, phase-locked: each frame shows once), natively 60 a second. Nothing waits
//! if a refresh already came since the last frame (a slow frame).
//!
//! The program's time doesn't change. Waits end at the next timer tick (or 4 ms), when the due
//! interrupts are delivered as at any other point (the timer, the keyboard, the Sound Blaster, the
//! FM music), then waiting goes on; input is taken as always. The game's logic runs on timer ticks,
//! not frames (Build interpolates what it draws between them), so it does the same work: fewer
//! frames are drawn, not fewer ticks played. Duke's demos play out the same.
//!
//! THESEUS_DOS_IDLE=0 turns it off (frames as before: presented 70 times a second from the
//! video memory, the program never waits). THESEUS_DOS_FPS=N paces natively at N (default 60).

use std::cell::Cell;
use std::sync::OnceLock;
use std::time::Duration;

use runtime::Context;

use super::state;
use super::stats::{self, Stat};

pub fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| host::env_var("THESEUS_DOS_IDLE").is_none_or(|v| v != "0"))
}

/// The pace without a refresh count (natively): ns per frame.
fn interval_ns() -> u64 {
    static NS: OnceLock<u64> = OnceLock::new();
    *NS.get_or_init(|| {
        let fps = host::env_var("THESEUS_DOS_FPS")
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|&f| f > 0.0)
            .unwrap_or(60.0);
        (1e9 / fps) as u64
    })
}

/// The longest a frame waits for a refresh: a page whose animation frames stopped (hidden, but
/// not paused) still sees ~20 frames a second.
const MAX_WAIT_NS: u64 = 50_000_000;
/// The longest single wait: interrupts and input come due at least this often while waiting.
const STEP_NS: u64 = 4_000_000;

thread_local! {
    /// The refresh count when the last frame's wait ended, or (without a count) the host time
    /// (ns) the last frame was due.
    static SEEN: Cell<Option<u32>> = const { Cell::new(None) };
    static DUE_NS: Cell<u64> = const { Cell::new(0) };
    /// Waiting now (a frame finished in an interrupt handler run meanwhile doesn't wait again).
    static WAITING: Cell<bool> = const { Cell::new(false) };
}

/// `n` frames finished since the program's last call (runtime::dos::take_frames): present the
/// frame, then wait for the next refresh.
pub fn frames_done(ctx: &mut Context, n: u32) {
    stats::add(Stat::Drawn, n);
    if !on() {
        return;
    }
    let now_ms = host::host().time();
    super::hw::present_frame(ctx, now_ms);
    if WAITING.get() || !runtime::dos::interrupts_enabled() || state().in_irq {
        return;
    }
    WAITING.set(true);
    let start = host::host().time_ns();
    match host::refresh_count() {
        Some(count) => {
            if SEEN.get() != Some(count) {
                // A refresh came since the last frame: show this one at it, no wait.
                SEEN.set(Some(count));
            } else {
                let deadline = start + MAX_WAIT_NS;
                let next = wait(ctx, deadline, |now| {
                    let c = host::refresh_count().unwrap_or(count);
                    (c != count || now >= deadline).then_some(c)
                });
                if let Some(c) = next {
                    SEEN.set(Some(c));
                }
            }
        }
        None => {
            let due = DUE_NS.get() + interval_ns();
            if start >= due {
                DUE_NS.set(start);
            } else {
                wait(ctx, due, |now| (now >= due).then_some(0));
                DUE_NS.set(due);
            }
        }
    }
    let waited = host::host().time_ns().saturating_sub(start);
    stats::count(Stat::Waits);
    stats::add(Stat::WaitUs, (waited / 1000) as u32);
    WAITING.set(false);
}

/// Wait until `done` (given the host time in ns) says so, delivering what comes due meanwhile.
/// Each wait lasts until the next timer tick, at most STEP_NS and not past `until`.
fn wait<T>(ctx: &mut Context, until: u64, done: impl Fn(u64) -> Option<T>) -> Option<T> {
    loop {
        super::deliver_pending(ctx);
        let now = host::host().time_ns();
        if let Some(v) = done(now) {
            return Some(v);
        }
        // Interrupts off (a handler run meanwhile left them so) or the program gone: stop waiting.
        if !runtime::dos::interrupts_enabled() {
            return None;
        }
        let tick = state().hw.next_tick_ns().unwrap_or(u64::MAX);
        let end = until.min(tick).min(now + STEP_NS);
        let ns = end.saturating_sub(now).max(50_000);
        let seen = SEEN.get().unwrap_or(0);
        host::wait_refresh(seen, Duration::from_nanos(ns));
    }
}
