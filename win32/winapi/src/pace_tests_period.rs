//! The least time between frames natively follows the display's refresh period: every k-th
//! refresh, for the largest k that still gives 60 frames a second or more. A fixed 12 ms gave a
//! 90 Hz display (Steam Deck OLED, 11.1 ms) every other refresh: 45 frames a second.

use super::*;

/// The refreshes a frame flat out waits for at `hz`, with host::time's whole ms off by up to
/// 1 ms either way: the k-th refresh after the last frame always passes, the (k-1)-th never.
fn refreshes_per_frame(hz: f64) -> u64 {
    let p = (1e9 / hz) as u64;
    let min = min_frame_ms_for(p) as u64 * 1_000_000;
    let k = (1..=8).find(|k| min + 1_000_000 <= k * p).unwrap();
    assert!(
        k == 1 || (k - 1) * p + 1_000_000 < min,
        "{hz} Hz: the {}th refresh may pass too",
        k - 1
    );
    k
}

#[test]
fn every_refresh_at_60_and_90_hz() {
    assert_eq!(refreshes_per_frame(59.94), 1);
    assert_eq!(refreshes_per_frame(60.0), 1);
    assert_eq!(refreshes_per_frame(90.0), 1);
}

#[test]
fn faster_displays_still_get_60_or_more() {
    assert_eq!(refreshes_per_frame(120.0), 2); // 60 a second
    assert_eq!(refreshes_per_frame(144.0), 2); // 72
    assert_eq!(refreshes_per_frame(165.0), 2); // 82.5
    assert_eq!(refreshes_per_frame(240.0), 4); // 60
}

/// THESEUS_REFRESH_HZ (or the display's mode) sets the floor natively: `k` refreshes a frame.
fn floor_at(test: &str, hz: &str, k: u64) {
    crate::test_util::in_own_process(test, || {
        // SAFETY: this child process is single-threaded here; nothing reads the environment
        // meanwhile.
        unsafe { std::env::set_var("THESEUS_REFRESH_HZ", hz) };
        let p = host::refresh::period_ns();
        let min = min_frame_ms() as u64 * 1_000_000;
        assert!(
            min + 1_000_000 <= k * p,
            "{hz} Hz: {min} ns floor, period {p}"
        );
        assert!(k == 1 || (k - 1) * p < min, "{hz} Hz: {min} ns floor");
    });
}

/// 90 Hz (Steam Deck OLED): a frame per refresh, not every other.
#[test]
fn native_floor_at_90_hz() {
    floor_at(concat!(module_path!(), "::native_floor_at_90_hz"), "90", 1);
}

#[test]
fn native_floor_at_144_hz() {
    floor_at(
        concat!(module_path!(), "::native_floor_at_144_hz"),
        "144",
        2,
    );
}
