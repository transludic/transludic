//! THESEUS_D3D9_TRACE_ON's spec and window (trace_on.rs; issue 2170).

use super::trace_on::{arm_end, parse_spec};

#[test]
fn spec_substring_and_frames() {
    assert_eq!(parse_spec("death_00"), Some(("death_00".into(), 8)));
    assert_eq!(parse_spec("death_00:20"), Some(("death_00".into(), 20)));
    assert_eq!(parse_spec(" Death_00 : 3 "), Some(("death_00".into(), 3)));
    // A drive letter's colon is part of the path; separators match either way.
    assert_eq!(
        parse_spec(r"C:\Game\Death_00"),
        Some(("c:/game/death_00".into(), 8))
    );
    assert_eq!(parse_spec(r"c:\x:0"), Some(("c:/x".into(), 0)));
    assert_eq!(parse_spec(""), None);
    assert_eq!(parse_spec(":5"), None);
}

#[test]
fn window_covers_the_opening_frame_and_the_next_frames() {
    let spec = parse_spec("death_00:8").unwrap();
    // Opened in frame 5488: frames 5489..=5496 are traced by trace_frame (end is one past).
    assert_eq!(
        arm_end(&spec, r"Game\Sounds\DEATH_00.wav", 5488),
        Some(5497)
    );
    assert_eq!(arm_end(&spec, "game/sounds/death_01.wav", 5488), None);
    assert_eq!(arm_end(&spec, "death_00", u64::MAX), Some(u64::MAX));
}
