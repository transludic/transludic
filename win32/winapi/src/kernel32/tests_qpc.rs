//! QueryPerformanceCounter/Frequency (issue 1856): the counter runs at the release-era Windows
//! rate (1.193182 MHz, the 8254 PIT: Windows 9x / NT uniprocessor HAL), not 1 kHz, and the
//! frequency never changes. Wine's kernelbase/tests/sync.c test_QueryPerformanceCounter (around
//! 180-220) measures 50 Sleep(1)s in counter ticks / frequency; Wine's own rate is 10 MHz.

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

#[test]
fn counter_ticks_faster_than_a_millisecond() {
    let mut ctx = context();
    let ctx = &mut ctx;
    let f = frequency(ctx);
    assert!(f >= 1_193_000, "{f}");
    let a = counter(ctx);
    std::thread::sleep(std::time::Duration::from_millis(1));
    let b = counter(ctx);
    // A millisecond is more than 1000 ticks (1 kHz gave 1 or 2).
    assert!(b - a > 1000, "{a} -> {b}");
    // Monotonic, and the frequency doesn't change.
    assert!(counter(ctx) >= b);
    assert_eq!(frequency(ctx), f);
}

/// Ticks from host nanoseconds: exact at whole seconds, no overflow for a long-running process
/// (the u64 nanosecond clock's whole range).
#[test]
fn ticks_from_host_time() {
    assert_eq!(time::qpc_ticks(0), 0);
    assert_eq!(time::qpc_ticks(1_000_000_000), time::QPC_FREQUENCY);
    assert_eq!(time::qpc_ticks(1_000_000), 1193);
    assert_eq!(
        time::qpc_ticks(3_600_000_000_000),
        3600 * time::QPC_FREQUENCY
    );
    assert!(time::qpc_ticks(u64::MAX) > 0);
}
