//! 3DAh's vertical retrace timing (hw.rs Retrace, issue 1539) on an injected clock: 70 frames a
//! second, the retrace (bit 3, with bit 0) for the first 0.7 ms of each (IBM VGA Technical
//! Reference, Input Status Register One; 70 Hz in mode 13h).

use crate::flat::hw::Retrace;

const FRAME_NS: u64 = 14_285_714;

/// Poll every `step` ns from `from` until bit 3 is `want`: the time it was.
fn until(r: &Retrace, from: u64, step: u64, want: bool) -> u64 {
    let mut t = from;
    for _ in 0..1_000_000 {
        if (r.status(t) & 8 != 0) == want {
            return t;
        }
        t += step;
    }
    panic!("bit 3 never became {want}");
}

/// A program that stalls (or first polls long after its last read), then times retrace start to
/// retrace start as Earthworm Jim's refresh test does (wait for the retrace, for its end, then for
/// the next start): a whole frame, whatever the phase the stall ended at.
#[test]
fn retrace_after_a_stall_lasts_and_the_next_comes_a_frame_later() {
    for stall_end in [
        3 * FRAME_NS + 7_000_000,
        5 * FRAME_NS + 13_000_000,
        9 * FRAME_NS + 900_000,
    ] {
        let r = Retrace::new();
        // A read mid-frame that sees no retrace, then nothing until the stall ends.
        assert_eq!(r.status(5_000_000) & 8, 0);
        let start = until(&r, stall_end, 1_000, true);
        assert_eq!(start, stall_end, "the missed retrace is reported at once");
        assert_ne!(
            r.status(start + 100_000) & 8,
            0,
            "and lasts beyond one more read"
        );
        let end = until(&r, start, 1_000, false);
        assert!(end - start >= 600_000, "retrace {} ns", end - start);
        let next = until(&r, end, 1_000, true);
        let period = next - start;
        assert!(
            period.abs_diff(FRAME_NS) < 10_000,
            "stall to {stall_end}: retrace to retrace {period} ns, not a frame"
        );
    }
}

/// Polling with a coarse clock (a browser's 1 ms steps) still sees each frame's retrace once.
#[test]
fn coarse_clock_sees_one_retrace_a_frame() {
    let r = Retrace::new();
    let (mut seen, mut was) = (0, false);
    let mut t = 0;
    while t < 70 * FRAME_NS {
        let on = r.status(t) & 8 != 0;
        if on && !was {
            seen += 1;
        }
        was = on;
        t += 1_000_000;
    }
    assert!((69..=71).contains(&seen), "{seen} retraces in a second");
}
