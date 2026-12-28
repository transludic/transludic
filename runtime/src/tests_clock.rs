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
