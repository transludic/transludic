//! `THESEUS_VCLOCK=1`: a virtual clock, for benchmarks. Time stands still while the program
//! computes and moves only when it waits: a sleep advances the clock by its length at once
//! instead of waiting. A program that paces itself with sleeps (a game server's tick loop) then
//! simulates the same time steps in every run, as fast as the machine allows, so two builds can
//! be compared on identical work. The wall clock starts at a fixed date, so a random seed taken
//! from the time repeats too. Clock queries move it on by QUERY_NS, so a program that waits for
//! the clock to change by reading it still gets there. (rdtsc advances 1 ns per read between
//! clock reads, see runtime::rdtsc: deterministic as well.)

use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};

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
    NOW.fetch_add(duration.as_nanos() as u64, Ordering::Relaxed);
}
