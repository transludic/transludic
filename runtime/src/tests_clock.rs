//! The emulated clocks (lib.rs): rdtsc and the ports' nanoseconds. Each test runs on a thread of
//! its own, whose clock state is its own; no time source is installed in this test process.

use super::*;

fn on_a_thread(f: impl FnOnce() + Send + 'static) {
    assert!(std::thread::spawn(f).join().is_ok());
}

/// Port 3DAh is on a 60 Hz frame of 16,666,667 ns whose first 1,400,000 are the retrace, and
/// reading it leaves the time stamp counter alone.
#[test]
fn the_retrace_port_has_its_own_clock() {
    on_a_thread(|| {
        const FRAME: u64 = 16_666_667;
        // Calls 1 to 31 after a clock read add 1.
        for (last, retrace) in [
            (5 * FRAME - 1, true),
            (5 * FRAME + 1_399_998, true),
            (5 * FRAME + 1_399_999, false),
            (6 * FRAME - 2, false),
        ] {
            set_tsc_state((1, last));
            let want = if retrace { 0x09 } else { 0x00 };
            assert_eq!(port_in(0x3da), want, "{last}");
            assert_eq!(tsc_state(), (1, last));
            set_tsc_state((1, last));
            assert_eq!(rdtsc(), last + 1);
            assert_eq!(port_in(0x3ba), want, "{last}, after rdtsc");
        }
    });
}

/// A reading: the source on every 32nd call, never less than the last value plus 1.
#[test]
fn readings_follow_the_source_and_never_go_back() {
    assert_eq!(next_reading((0, 7), || 1000), (1, 1000));
    assert_eq!(next_reading((1, 1000), || 5000), (2, 1001));
    assert_eq!(next_reading((31, 1030), || 5000), (32, 1031));
    assert_eq!(next_reading((32, 1031), || 5000), (33, 5000));
    // The source went back, or stood still.
    assert_eq!(next_reading((0, 5000), || 3000), (1, 5001));
    assert_eq!(next_reading((0, 5000), || 5000), (1, 5001));
}

/// Nanoseconds to ticks: exact for every whole microsecond, rounded down between, the same as
/// 128-bit arithmetic up to an uptime of 150 years.
#[test]
fn ticks_at_each_rate() {
    const YEAR_NS: u64 = 365 * 86_400 * 1_000_000_000;
    for mhz in [1000u32, 1500, 2000, 3000] {
        assert_eq!(ticks(0, mhz), 0);
        assert_eq!(ticks(1_000, mhz), u64::from(mhz));
        assert_eq!(ticks(1_000_000_000, mhz), u64::from(mhz) * 1_000_000);
        // ns * mhz passes u64 here at every rate.
        for ns in [
            999,
            1_001,
            u64::MAX / u64::from(mhz),
            u64::MAX / u64::from(mhz) + 1,
            YEAR_NS,
            150 * YEAR_NS + 1_234_567_891,
        ] {
            let exact = u128::from(ns) * u128::from(mhz) / 1000;
            assert_eq!(u128::from(ticks(ns, mhz)), exact, "{ns} ns at {mhz} MHz");
        }
    }
    assert_eq!(ticks(999, 1500), 1498);
    // Past what 64 bits hold it stays at the top.
    assert_eq!(ticks(u64::MAX, 3000), u64::MAX);
    assert_eq!(next_reading((0, u64::MAX), || u64::MAX), (1, u64::MAX));
}

/// The ports' clock is restored from the ticks to the moment they were read at, whatever the rate.
#[test]
fn ticks_back_to_nanoseconds() {
    assert_eq!(nanoseconds(0x1234_5678_9abc, 1000), 0x1234_5678_9abc);
    assert_eq!(nanoseconds(3_000_000_000, 3000), 1_000_000_000);
    assert_eq!(nanoseconds(3_002, 3000), 1_000);
    for mhz in [1000u32, 1500, 2000, 3000] {
        for ns in [0, 1_000, 16_666_667_000, 100 * 86_400 * 1_000_000_000] {
            assert_eq!(nanoseconds(ticks(ns, mhz), mhz), ns, "{mhz} MHz");
        }
        let exact = u128::from(u64::MAX) * 1000 / u128::from(mhz);
        let want = u64::try_from(exact).unwrap_or(u64::MAX);
        assert_eq!(nanoseconds(u64::MAX, mhz), want, "{mhz} MHz");
    }
}

/// The frozen and restored state is in ticks: the rate doesn't touch it.
#[test]
fn a_restored_state_is_kept_as_it_is() {
    on_a_thread(|| {
        set_tsc_state((1, 0x12_ffff_fffe));
        assert_eq!((rdtsc(), rdtsc()), (0x12_ffff_ffff, 0x13_0000_0000));
        assert_eq!(tsc_state(), (3, 0x13_0000_0000));
    });
}
