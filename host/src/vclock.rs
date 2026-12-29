//! `THESEUS_VCLOCK=1`: a virtual clock, for benchmarks. Time stands still while the program
//! computes and moves only when it waits: a sleep advances the clock by its length at once
//! instead of waiting. A program that paces itself with sleeps (a game server's tick loop) then
//! simulates the same time steps in every run, as fast as the machine allows, so two builds can
//! be compared on identical work. The wall clock starts at a fixed date, so a random seed taken
//! from the time repeats too. Clock queries move it on by QUERY_NS, so a program that waits for
//! the clock to change by reading it still gets there. (rdtsc advances by 1 per read between
//! clock reads, see runtime::rdtsc: deterministic as well.) Runtime interrupts' ticker
//! (Host::start_ticker) reads this clock too, checked as it moves (see `add_ticker`).

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{LazyLock, OnceLock};

static ON: LazyLock<bool> =
    LazyLock::new(|| crate::env_var("THESEUS_VCLOCK").is_some_and(|v| !v.is_empty() && v != "0"));

/// Where the virtual monotonic clock starts, in ns.
const START_NS: u64 = 1_000_000_000;
static NOW: AtomicU64 = AtomicU64::new(START_NS);

/// The wall clock at virtual time 0: 2000-01-01 00:00:00 UTC, in ms since the Unix epoch.
const EPOCH_MS: f64 = 946_684_800_000.0;

/// How far a clock query (QueryPerformanceCounter, timeGetTime, GetTickCount) moves the clock.
pub const QUERY_NS: u64 = 1000;

#[inline]
pub fn on() -> bool {
    *ON
}

pub fn now_ns() -> u64 {
    NOW.load(Ordering::Relaxed)
}

/// Virtual time since the clock started, in ns.
pub fn elapsed_ns() -> u64 {
    now_ns() - START_NS
}

/// Wall-clock time in ms since the Unix epoch.
pub fn wall_ms() -> f64 {
    EPOCH_MS + (elapsed_ns() / 1_000_000) as f64
}

pub fn advance(duration: std::time::Duration) {
    let ns = duration.as_nanos() as u64;
    let now = NOW.fetch_add(ns, Ordering::Relaxed) + ns;
    if let Some(t) = TICKER.get() {
        t.check(now);
    }
}

enum TickerAction {
    Zero(&'static AtomicU32),
    Call(fn()),
}

/// The runtime interrupts' ticker on this clock (see Host::start_ticker): `request` is stored 0
/// (or `on_tick` called) once the time in `due` (ms of this clock + 1, 0 for none) is
/// `grace_ms` past.
struct Ticker {
    action: TickerAction,
    due: &'static AtomicU32,
    grace_ms: u32,
}

static TICKER: OnceLock<Ticker> = OnceLock::new();

impl Ticker {
    fn check(&self, now_ns: u64) {
        let now = (now_ns / 1_000_000) as u32;
        let d = self.due.load(Ordering::Relaxed);
        if d != 0 && now.wrapping_sub(d.wrapping_sub(1)) as i32 >= self.grace_ms as i32 {
            match self.action {
                TickerAction::Zero(req) => req.store(0, Ordering::Relaxed),
                TickerAction::Call(f) => f(),
            }
        }
    }
}

/// Host::start_ticker on this clock. The hosts' tickers (a thread natively, the page on the web)
/// compare `due` with the real clock as it runs; this clock moves only when the program waits or
/// reads it, so the check is made there instead, on the thread that moves it: an interrupt then
/// comes at the same point of the program in every run.
pub fn add_ticker(request: &'static AtomicU32, due: &'static AtomicU32, grace_ms: u32) {
    let ticker = Ticker {
        action: TickerAction::Zero(request),
        due,
        grace_ms,
    };
    if TICKER.set(ticker).is_err() {
        log::warn!("vclock: a second ticker isn't supported");
    }
}

/// Host::start_ticker_fn on this clock.
pub fn add_ticker_fn(on_tick: fn(), due: &'static AtomicU32, grace_ms: u32) {
    let ticker = Ticker {
        action: TickerAction::Call(on_tick),
        due,
        grace_ms,
    };
    if TICKER.set(ticker).is_err() {
        log::warn!("vclock: a second ticker isn't supported");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// The ticker requests an interrupt when the clock passes the due time by the grace, at the
    /// advance that passes it, and not before.
    #[test]
    fn ticker_fires_as_the_clock_moves() {
        static REQUEST: AtomicU32 = AtomicU32::new(1);
        static DUE: AtomicU32 = AtomicU32::new(0);
        add_ticker(&REQUEST, &DUE, 8);
        let now_ms = (now_ns() / 1_000_000) as u32;
        DUE.store(now_ms + 10 + 1, Ordering::Relaxed); // due in 10 ms
        advance(Duration::from_millis(17));
        assert_eq!(REQUEST.load(Ordering::Relaxed), 1); // 7 ms past: within the grace
        advance(Duration::from_millis(1));
        assert_eq!(REQUEST.load(Ordering::Relaxed), 0);
        // Nothing due: no request.
        REQUEST.store(1, Ordering::Relaxed);
        DUE.store(0, Ordering::Relaxed);
        advance(Duration::from_secs(1));
        assert_eq!(REQUEST.load(Ordering::Relaxed), 1);
    }
}
