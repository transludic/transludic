//! QueryPerformanceCounter/Frequency (issue 1856): the counter runs at the release-era Windows
//! rate (1.193182 MHz, the 8254 PIT: Windows 9x / NT uniprocessor HAL), not 1 kHz, and the
//! frequency never changes. Wine's kernelbase/tests/sync.c test_Sleep (179-221) times 50
//! Sleep(1)s in counter ticks / frequency and bounds the result by the timer resolution; Wine's
//! own rate is 10 MHz. Every wait here is a Sleep, so the tests hold on the virtual clock
//! (THESEUS_VCLOCK=1) too, where a Sleep moves the clock by its length.
// provenance: wine-data dlls/kernelbase/tests/sync.c test_Sleep (the 50 Sleep(1)s and the bounds)

use super::*;
use crate::Ptr;
use crate::test_util::context;

fn counter(ctx: &mut runtime::Context) -> u64 {
    assert!(QueryPerformanceCounter(ctx, Ptr::new(0x2000)));
    ctx.memory.read::<u64>(0x2000)
}

fn frequency(ctx: &mut runtime::Context) -> u64 {
    assert!(QueryPerformanceFrequency(ctx, Ptr::new(0x2008)));
    ctx.memory.read::<u64>(0x2008)
}

/// Wine test_Sleep: 50 Sleep(1)s measured with the counter take between 0.7 x min and
/// 1 s + max, min and max being 50 x the timer resolution (NtQueryTimerResolution's current
/// one, 100 ns units). Here the resolution is 1 ms (10000): Sleep(1) sleeps a millisecond, as
/// on Windows after timeBeginPeriod(1) (Windows' default 15.625 ms makes each Sleep(1) longer;
/// we have no NtQueryTimerResolution). The frequency doesn't change, and a millisecond is more
/// than 1000 ticks (1 kHz gave 1 or 2).
#[test]
fn sleep_measured_by_the_counter() {
    let mut ctx = context();
    let ctx = &mut ctx;
    let f = frequency(ctx);
    let t1 = counter(ctx);
    for _ in 0..50 {
        Sleep(ctx, 1);
    }
    let t2 = counter(ctx);
    let elapsed = (t2 - t1) as f64 / f as f64;
    // r1 = r2: the resolution before and after.
    let (r1, r2) = (10_000.0f64, 10_000.0f64);
    let (min, max) = (50.0 * r1.min(r2) / 1e7, 50.0 * r1.max(r2) / 1e7);
    assert!(
        0.7 * min <= elapsed && elapsed <= 1.0 + max,
        "got {elapsed}, expected between {min} and {max}"
    );
    // At least 1000 ticks per millisecond slept.
    assert!(t2 - t1 >= 50 * 1000, "{t1} -> {t2}");
    assert!(counter(ctx) >= t2);
    assert_eq!(frequency(ctx), f);
}

/// The frequency is the 8254 PIT's input clock in Hz, rounded: the PC's 14.31818 MHz crystal
/// (4 x the NTSC colour subcarrier, 315/88 MHz) divided by 12 is 1193181.8 (time.rs
/// QPC_FREQUENCY cites it); and a counter value converts back to host time within a
/// tick: whole seconds exactly, no overflow for the u64 nanosecond clock's whole range.
#[test]
fn ticks_from_host_time() {
    let mut ctx = context();
    let f = frequency(&mut ctx);
    assert_eq!(f, (315e6 / 22.0 / 12.0f64).round() as u64);
    assert_eq!(time::qpc_ticks(0), 0);
    assert_eq!(time::qpc_ticks(1_000_000_000), f);
    assert_eq!(time::qpc_ticks(3_600_000_000_000), 3600 * f);
    // An hour and a millisecond: the conversion never runs ahead of host time, nor a tick behind.
    let ns = 3_600_001_000_000u64;
    let exact = ns as f64 * f as f64 / 1e9;
    let t = time::qpc_ticks(ns) as f64;
    assert!(t <= exact && exact - t < 1.0, "{t} vs {exact}");
    assert!(time::qpc_ticks(u64::MAX) > 0);
}
