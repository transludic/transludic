//! THESEUS_STALL_SECS=<n> (native runs): when no frame has been presented for `n` seconds (after
//! the first one), log a THESEUS_STALL line with each guest thread's latest winapi call, as the
//! web page's watchdog reports it when frames stop (web/watchdog.ts, trace::LAST_CALLS), and
//! again every `n` seconds while the stall lasts. It turns the call notes on (THESEUS_LAST_CALLS).
//!
//! Issue 2186: the first native run of translated Crysis stopped presenting after 20 minutes while
//! its other threads went on calling winapi, and its log said nothing about which thread was
//! stuck where. Per thread the line gives: the last call and where it returns to in guest code,
//! the calls made since the previous report (a thread whose count no longer moves is stuck in its
//! own code or in that call), its state (running, waiting for its turn, blocked in a wait) and
//! for how long, and its marked spin-wait loops. Unlike THESEUS_STUCK (stuck.rs) it changes
//! nothing in the run: no interrupts, so winmm's timers stay on.

use std::fmt::Write;
use std::sync::atomic::Ordering;

use crate::trace::{LAST_CALL_SLOTS, LAST_CALLS};

/// THESEUS_STALL_SECS's value: seconds above 0, else None (unset, 0 or not a number).
pub(crate) fn parse_secs(value: Option<&str>) -> Option<u64> {
    value?.trim().parse::<u64>().ok().filter(|&n| n > 0)
}

/// The once-a-second decision: whether a report is due.
#[derive(Default)]
pub(crate) struct Watch {
    /// Frames presented when last seen.
    frames: u64,
    /// When `frames` last changed (ms).
    since_ms: u64,
    /// When the current stall was last reported (ms).
    reported_ms: Option<u64>,
}

impl Watch {
    /// `frames` presented so far, at `now_ms` (a monotonic clock): Some(how long no frame came,
    /// in ms) when a report is due: `secs` after the last frame, then every `secs` while no new
    /// one comes. Before the first frame there is no stall (start-up, a loading screen not drawn).
    pub(crate) fn tick(&mut self, frames: u64, now_ms: u64, secs: u64) -> Option<u64> {
        if frames != self.frames {
            self.frames = frames;
            self.since_ms = now_ms;
            self.reported_ms = None;
            return None;
        }
        if frames == 0 {
            return None;
        }
        let period = secs.saturating_mul(1000);
        let from = self.reported_ms.unwrap_or(self.since_ms);
        if now_ms.saturating_sub(from) < period {
            return None;
        }
        self.reported_ms = Some(now_ms);
        Some(now_ms.saturating_sub(self.since_ms))
    }
}

// 1 is a wait for the turn (turn mode) or for the lock (parallel mode): gil.rs.
const STATES: [&str; 3] = ["running", "waiting", "blocked"];

/// One line per used slot of trace::LAST_CALLS: `t<id> <function> ret=<addr> calls=<n> (+<since
/// the previous report>) <state> for <ms> spins=<n>`. `prev` keeps each slot's call count between
/// reports; `now_ms` is host time, as LastCall::at.
pub(crate) fn table(prev: &mut [u32; LAST_CALL_SLOTS], now_ms: u32) -> String {
    let mut out = String::new();
    for (s, p) in LAST_CALLS.iter().zip(prev.iter_mut()) {
        let thread = s.thread.load(Ordering::Relaxed);
        if thread == 0 {
            continue;
        }
        let calls = s.calls.load(Ordering::Relaxed);
        let state = s.state.load(Ordering::Relaxed);
        let state = STATES
            .get(state as usize)
            .map_or_else(|| state.to_string(), |s| (*s).to_string());
        let at = s.at.load(Ordering::Relaxed);
        let _ = write!(
            out,
            "\n  t{thread} {} ret={:#x} calls={calls} (+{}) {state}",
            crate::trace::last_call_name(s).unwrap_or("?"),
            s.ret.load(Ordering::Relaxed),
            calls.wrapping_sub(*p),
        );
        if at != 0 {
            let _ = write!(out, " for {} ms", now_ms.wrapping_sub(at));
        }
        let _ = write!(out, " spins={}", s.spins.load(Ordering::Relaxed));
        *p = calls;
    }
    out
}

/// Start the watch (program::run, native): a host thread looking at the frame count once a
/// second.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn start(secs: u64) {
    crate::trace::enable_last_calls();
    let t0 = std::time::Instant::now();
    let spawned = std::thread::Builder::new()
        .name("theseus-stall".into())
        .spawn(move || {
            let mut watch = Watch::default();
            let mut prev = [0u32; LAST_CALL_SLOTS];
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                let frames = crate::user32::script::FRAMES.load(Ordering::Relaxed);
                let now = u64::try_from(t0.elapsed().as_millis()).unwrap_or(u64::MAX);
                if let Some(ms) = watch.tick(frames, now, secs) {
                    log::warn!(
                        "THESEUS_STALL: no frame for {} s (after frame {frames}); each guest thread's last winapi call:{}",
                        std::time::Duration::from_millis(ms).as_secs(),
                        table(&mut prev, host::host().time()),
                    );
                }
            }
        });
    if let Err(e) = spawned {
        log::warn!("THESEUS_STALL_SECS: no watch thread: {e}");
    }
}
