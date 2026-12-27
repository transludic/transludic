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
//! The wait isn't where the frame is found (issue 1525): that is the program's first call after
//! its frame copy, systematically inside the code that drew the frame, and every interrupt the
//! wait delivers would find the program in that same state. X-COM's flip (402175) locks its timer
//! handler's mouse read ([461390]) around the cursor it draws and the copy, so with every tick
//! delivered there no click ever landed; on a real machine ticks come at any instruction. So the
//! frame is taken at once, but shown (natively that waits for the display) and waited for only
//! once the program has left the function it was in when the frame was found (its stack pointer above that call's), or for at most
//! MAX_DEFER more returns (a main loop that copies the frame itself never leaves). It is checked
//! each time the function the trampoline entered returns (runtime::interrupt::request_after_return);
//! a program whose code never goes through the trampoline so (dispatcher-form code) waits at its
//! next frame, as before.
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

/// A frame's wait is running (idle.rs doesn't wait inside it).
pub fn waiting() -> bool {
    WAITING.get()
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
    /// A wait owed (see the top): the program's ESP at the call where the frame was found, and
    /// the calls deferred so far.
    static OWED: Cell<Option<(u32, u32)>> = const { Cell::new(None) };
}

/// A fresh pace (svc_tests: each test starts with none primed, whichever clock ran before).
#[cfg(test)]
pub fn reset() {
    SEEN.set(None);
    DUE_NS.set(0);
    WAITING.set(false);
    OWED.set(None);
}

/// The most returns a frame's wait is deferred for while the program stays in the function that
/// finished the frame.
const MAX_DEFER: u32 = 64;

/// `n` frames finished since the program's last call (runtime::dos::take_frames): present the
/// frame, and owe the wait for the next refresh (serve_owed). A wait still owed from the frame
/// before is waited now.
pub fn frames_done(ctx: &mut Context, n: u32) {
    stats::add(Stat::Drawn, n);
    super::idle::progress();
    if !on() {
        return;
    }
    let now_ms = host::host().time();
    let waits = !WAITING.get() && runtime::dos::interrupts_enabled() && !state().in_irq;
    // The frame before's wait never came (a program without returns to serve it at): this one
    // is shown and waited for here.
    let unserved = waits && OWED.take().is_some();
    super::hw::present_frame(ctx, now_ms, waits && !unserved);
    if !waits {
        return;
    }
    if unserved {
        wait_refresh(ctx);
    }
    OWED.set(Some((ctx.cpu.regs.esp, 0)));
    // Back once the function being entered returns, to see whether the program has left.
    runtime::interrupt::request_after_return();
}

/// At the program's calls while a frame's wait is owed (serve_interrupts): wait once the program
/// has left the function it was in when the frame was found, or after MAX_DEFER returns; until
/// then, come back when the function being entered returns.
pub fn serve_owed(ctx: &mut Context) {
    let Some((esp, calls)) = OWED.get() else {
        return;
    };
    if WAITING.get() || state().in_irq {
        return;
    }
    // ESP at a call in that function is `esp` (+4 back in it after the call returned).
    if ctx.cpu.regs.esp > esp.saturating_add(4) || calls >= MAX_DEFER {
        OWED.set(None);
        // Showing the frame may itself wait for the display: the ticks that came due meanwhile
        // are delivered here, not at the program's next call, which may be in its next copy.
        state().vga.show();
        if runtime::dos::interrupts_enabled() {
            super::deliver_pending(ctx);
            wait_refresh(ctx);
        }
    } else {
        OWED.set(Some((esp, calls.saturating_add(1))));
        runtime::interrupt::request_after_return();
    }
}

/// Wait for the next refresh (at most MAX_WAIT_NS), delivering interrupts as they come due.
fn wait_refresh(ctx: &mut Context) {
    WAITING.set(true);
    let start = super::idle::clock_ns();
    match host::refresh_count() {
        Some(count) => {
            if SEEN.get() != Some(count) {
                // A refresh came since the last frame: show this one at it, no wait.
                SEEN.set(Some(count));
            } else {
                let deadline = start.saturating_add(MAX_WAIT_NS);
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
            let due = DUE_NS.get().saturating_add(interval_ns());
            if start >= due {
                DUE_NS.set(start);
            } else {
                wait(ctx, due, |now| (now >= due).then_some(0));
                DUE_NS.set(due);
            }
        }
    }
    let waited = super::idle::clock_ns().saturating_sub(start);
    stats::count(Stat::Waits);
    stats::add(
        Stat::WaitUs,
        waited.checked_div(1000).unwrap_or_default() as u32,
    );
    WAITING.set(false);
}

/// Wait until `done` (given the time in ns: idle.rs clock_ns, the host's) says so, delivering
/// what comes due meanwhile. Each wait lasts until the next timer tick, at most STEP_NS and not
/// past `until`.
fn wait<T>(ctx: &mut Context, until: u64, done: impl Fn(u64) -> Option<T>) -> Option<T> {
    loop {
        super::deliver_pending(ctx);
        let now = super::idle::clock_ns();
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
        wait_for(seen, ns);
    }
}

/// host::wait_refresh for `ns`, or on the svc tests' clock (idle.rs clock_ns, issue 1941) its
/// moving on by `ns`.
fn wait_for(seen: u32, ns: u64) {
    #[cfg(test)]
    if super::idle::test_clock_on() {
        super::idle::advance_test_clock(ns);
        return;
    }
    host::wait_refresh(seen, Duration::from_nanos(ns));
}
