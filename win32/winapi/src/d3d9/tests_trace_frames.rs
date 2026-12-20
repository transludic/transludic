//! THESEUS_D3D9_TRACE's frame forms (mod.rs trace_frames): `<frame>` traces that frame and the
//! next, `<from>-<to>` an inclusive range (issue 2170: the death view's frame moves between runs).
// provenance: clean

use super::trace_frames;

#[test]
fn a_single_frame_traces_it_and_the_next() {
    assert_eq!(trace_frames("6290"), Some(6290..=6291));
    assert_eq!(trace_frames(" 0 "), Some(0..=1));
    assert_eq!(
        trace_frames(&u64::MAX.to_string()),
        Some(u64::MAX..=u64::MAX)
    );
}

#[test]
fn a_range_is_inclusive() {
    let frames = trace_frames("5800-6700").expect("a range");
    assert_eq!(frames, 5800..=6700);
    assert!(frames.contains(&5800) && frames.contains(&6700));
    assert!(!frames.contains(&5799) && !frames.contains(&6701));
    assert_eq!(trace_frames("7-7"), Some(7..=7));
    assert_eq!(trace_frames("10 - 20"), Some(10..=20));
}

#[test]
fn malformed_specs_trace_nothing() {
    for spec in ["", "x", "6700-5800", "-5", "5-", "1-2-3", "1.5", "-"] {
        assert_eq!(trace_frames(spec), None, "{spec:?}");
    }
}
