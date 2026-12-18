//! The difftest's window (THESEUS_JIT=2), for runs whose interesting part comes late (Crysis: the
//! level, after about 1000 s of loading, where comparing from the start never gets there inside a
//! smoke job's time cap).
//!
//! - THESEUS_JIT_DIFF_FROM=<n>: compare from the n-th presented frame on; `m<n>`: from n frames
//!   after THESEUS_INPUT's first pixel match (a level's "press any key", which loading speed
//!   doesn't move as it moves frame numbers). Until then the hook declines: the guest is
//!   interpreted, no region is compiled or run, so nothing runs uncompared.
//! - THESEUS_JIT_DIFF_UNTIL=<secs>: that many seconds after start, exit 0 (the report prints at
//!   exit), so a run under a time cap ends with its totals instead of a timeout's nothing.
//!
//! The report and the switch lines name the window's frames and times.

use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum From {
    /// The n-th presented frame.
    Frame(u64),
    /// n frames after the first pixel match.
    AfterMatch(u64),
}

pub(crate) fn parse_from(s: &str) -> Option<From> {
    let s = s.trim();
    match s.strip_prefix('m') {
        Some(n) => n.parse().ok().map(From::AfterMatch),
        None => s.parse().ok().map(From::Frame),
    }
}

/// Whether the window opens with `frames` presented and the first match at `matched`.
pub(crate) fn due(from: From, frames: u64, matched: Option<u64>) -> bool {
    match from {
        From::Frame(n) => frames >= n,
        From::AfterMatch(n) => matched.is_some_and(|m| frames >= m.saturating_add(n)),
    }
}

static FROM: OnceLock<Option<From>> = OnceLock::new();
static OPEN: AtomicBool = AtomicBool::new(false);
/// Seconds after start at which to exit (0: never).
static UNTIL: AtomicU64 = AtomicU64::new(0);
static START: OnceLock<Instant> = OnceLock::new();
/// Frame and seconds after start at which the window opened.
static OPENED: Mutex<Option<(u64, f64)>> = Mutex::new(None);
static ASKS: AtomicU64 = AtomicU64::new(0);
/// The deadline is checked every this many hook asks.
const TICK: u64 = 1 << 16;

fn secs() -> f64 {
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// From install (THESEUS_JIT=2 only).
pub(crate) fn configure() {
    START.get_or_init(Instant::now);
    let from = envvar::var("THESEUS_JIT_DIFF_FROM")
        .ok()
        .map(|v| match parse_from(&v) {
            Some(f) => f,
            None => {
                eprintln!(
                    "jit difftest: THESEUS_JIT_DIFF_FROM={v:?} isn't <n> or m<n>: from frame 0"
                );
                From::Frame(0)
            }
        });
    let _ = FROM.set(from);
    if let Some(u) = envvar::var("THESEUS_JIT_DIFF_UNTIL")
        .ok()
        .and_then(|v| v.trim().parse().ok())
    {
        UNTIL.store(u, Relaxed);
    }
    if let Some(f) = from {
        eprintln!(
            "jit difftest: window from {f:?}, exit at {} s",
            UNTIL.load(Relaxed)
        );
    }
}

/// Whether to compare now (the hook asks before anything else); also the deadline's check.
pub(crate) fn open() -> bool {
    if ASKS.fetch_add(1, Relaxed) % TICK == 0 {
        deadline();
    }
    if OPEN.load(Relaxed) {
        return true;
    }
    let from = match FROM.get() {
        Some(Some(f)) => *f,
        // No window asked for: compare everything (as before the window).
        _ => return true,
    };
    let frames = runtime::interrupt::frames_presented();
    let matched = runtime::interrupt::input_match_frame();
    if !due(from, frames, matched) {
        return false;
    }
    let mut o = OPENED.lock().unwrap_or_else(|e| e.into_inner());
    if o.is_none() {
        let t = secs();
        *o = Some((frames, t));
        eprintln!(
            "jit difftest: window open at frame {frames}, {t:.0} s after start (first input match at frame {})",
            matched.map_or("none".into(), |m| m.to_string())
        );
    }
    OPEN.store(true, Relaxed);
    true
}

/// Past THESEUS_JIT_DIFF_UNTIL: exit 0, so the report prints.
pub(crate) fn deadline() {
    let u = UNTIL.load(Relaxed);
    if u == 0 || secs() < u as f64 {
        return;
    }
    eprintln!(
        "jit difftest: THESEUS_JIT_DIFF_UNTIL {u} s reached at frame {}: exiting",
        runtime::interrupt::frames_presented()
    );
    std::process::exit(0);
}

/// The report's line: the window's frames and times (None without a window).
pub(crate) fn summary() -> Option<String> {
    FROM.get().copied().flatten()?;
    let (f1, t1) = (runtime::interrupt::frames_presented(), secs());
    let o = *OPENED.lock().unwrap_or_else(|e| e.into_inner());
    Some(match o {
        Some((f0, t0)) => format!(
            "jit difftest window: frames {f0}..{f1}, {t0:.0}..{t1:.0} s after start ({} frames, {:.0} s compared)",
            f1.saturating_sub(f0),
            t1 - t0
        ),
        None => format!(
            "jit difftest window: never opened (frame {f1}, {t1:.0} s after start): nothing compared"
        ),
    })
}
