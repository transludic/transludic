//! waveOut loop flags (wave_loop, issue 1784). The expected values come from Microsoft's WAVEHDR
//! documentation (learn.microsoft.com, mmeapi WAVEHDR): dwLoops is "Number of times to play
//! the loop", the loop running from the WHDR_BEGINLOOP block through the WHDR_ENDLOOP one, so the
//! body plays dwLoops times, its headers done after the last pass. A loop with no ENDLOOP and
//! waveOutBreakLoop aren't emulated (faked!; open follow-up). Wine diverges: dlls/winmm/waveform.c WOD_PushData (wine-12.0-rc1 lines 1566-1576) re-arms
//! loop_counter = dwLoops each time the BEGINLOOP header is replayed, so a Wine loop of
//! dwLoops >= 2 never ends; its WINMM_Reset (every queued header done) agrees with the docs. dwLoops 0 (Wine's DWORD wraps) loops until a reset.

use super::wave_loop::{BODY_CAP, Looper, Out, WHDR_BEGINLOOP, WHDR_ENDLOOP};

fn out(addr: u32, s: u8) -> Out {
    Out {
        addr,
        len: 2,
        samples: vec![s, s],
    }
}

/// Every pass handed to the stream: (header or 0, first sample).
fn drain(l: &mut Looper) -> Vec<(u32, u8)> {
    let mut v = Vec::new();
    while let Some(pass) = l.replay() {
        v.extend(pass.into_iter().map(|o| (o.addr, o.samples[0])));
    }
    v
}

#[test]
fn plain_blocks_play_once() {
    let mut l = Looper::default();
    assert_eq!(l.written(0x10, 0, 5, 2, vec![1, 1]), out(0x10, 1));
    // An ENDLOOP with no loop begun: played once.
    assert_eq!(
        l.written(0x20, WHDR_ENDLOOP, 0, 2, vec![2, 2]),
        out(0x20, 2)
    );
    assert!(l.replay().is_none());
}

#[test]
fn a_two_block_loop_plays_dw_loops_times_headers_on_the_last() {
    let mut l = Looper::default();
    assert_eq!(
        l.written(0xa, WHDR_BEGINLOOP, 3, 2, vec![1, 1]),
        out(0xa, 1)
    );
    // Nothing replays before the ENDLOOP header comes.
    assert!(l.replay().is_none());
    assert_eq!(l.written(0xb, WHDR_ENDLOOP, 0, 2, vec![2, 2]), out(0xb, 2));
    // The first pass, still playing when the ENDLOOP came: its headers held for the last.
    assert!(!l.played(0xa) && !l.played(0xb));
    assert_eq!(drain(&mut l), [(0, 1), (0, 2), (0xa, 1), (0xb, 2)]);
    assert!(l.played(0xa) && l.played(0xb));
    // After the loop: played once.
    assert_eq!(l.written(0xc, 0, 0, 2, vec![3, 3]), out(0xc, 3));
}

#[test]
fn one_header_with_both_flags_loops_itself() {
    let mut l = Looper::default();
    let both = WHDR_BEGINLOOP | WHDR_ENDLOOP;
    assert_eq!(l.written(0xa, both, 2, 2, vec![1, 1]), out(0xa, 1));
    assert_eq!(drain(&mut l), [(0xa, 1)]);
}

#[test]
fn dw_loops_one_plays_once() {
    let mut l = Looper::default();
    assert_eq!(
        l.written(0xa, WHDR_BEGINLOOP, 1, 2, vec![1, 1]),
        out(0xa, 1)
    );
    assert_eq!(l.written(0xb, WHDR_ENDLOOP, 0, 2, vec![2, 2]), out(0xb, 2));
    assert!(l.replay().is_none());
}

#[test]
fn dw_loops_zero_loops_until_reset() {
    let mut l = Looper::default();
    let both = WHDR_BEGINLOOP | WHDR_ENDLOOP;
    assert_eq!(l.written(0xa, both, 0, 2, vec![1, 1]), out(0xa, 1));
    for _ in 0..1000 {
        let pass = l.replay().expect("still looping");
        assert_eq!(pass, [out(0, 1)]);
    }
    assert_eq!(l.reset(), [0xa]);
    assert!(l.replay().is_none());
}

#[test]
fn reset_mid_loop_reports_its_headers() {
    let mut l = Looper::default();
    l.written(0xa, WHDR_BEGINLOOP, 4, 2, vec![1, 1]);
    l.written(0xb, 0, 0, 2, vec![2, 2]);
    assert_eq!(l.reset(), [0xa, 0xb]);
    // The next block plays once.
    assert_eq!(l.written(0xc, WHDR_ENDLOOP, 0, 2, vec![3, 3]), out(0xc, 3));
}

#[test]
fn an_empty_body_does_not_spin() {
    let mut l = Looper::default();
    let both = WHDR_BEGINLOOP | WHDR_ENDLOOP;
    l.written(0xa, both, 0, 0, Vec::new());
    let pass = l.replay().expect("one pass");
    assert_eq!(pass[0].addr, 0xa);
    assert!(l.replay().is_none());
}

fn faked(what: &str) -> bool {
    crate::faked::snapshot()
        .into_iter()
        .any(|(_, area, w, _)| area == "winmm" && w.contains(what))
}

/// A BEGINLOOP with no ENDLOOP isn't emulated (faked! once, when the loop starts): each header
/// is done as its block plays, as with no loop handling, with no reset; nothing replays. A
/// header so done isn't done again: a late ENDLOOP replays the body, reporting only the rest.
#[test]
fn a_loop_with_no_endloop_completes_its_headers_as_they_play() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::a_loop_with_no_endloop_completes_its_headers_as_they_play"
        ),
        || {
            let started = || {
                crate::faked::snapshot()
                    .into_iter()
                    .find(|(_, area, w, _)| *area == "winmm" && w.contains("no WHDR_ENDLOOP"))
                    .map_or(0, |(_, _, _, n)| n)
            };
            let mut l = Looper::default();
            assert_eq!(started(), 0);
            assert_eq!(
                l.written(0xa, WHDR_BEGINLOOP, 3, 2, vec![1, 1]),
                out(0xa, 1)
            );
            assert_eq!(started(), 1, "logged when the loop starts");
            assert_eq!(l.written(0xb, 0, 0, 2, vec![2, 2]), out(0xb, 2));
            assert_eq!(started(), 1, "once per loop");
            // The blocks play: both headers done, no reset.
            assert!(l.played(0xa));
            assert!(l.played(0xb));
            assert!(l.replay().is_none(), "no pass before an ENDLOOP");
            // A late ENDLOOP: the body replays; only its own header is left to report.
            assert_eq!(l.written(0xc, WHDR_ENDLOOP, 0, 2, vec![3, 3]), out(0xc, 3));
            assert!(!l.played(0xc));
            assert_eq!(
                drain(&mut l),
                [(0, 1), (0, 2), (0, 3), (0, 1), (0, 2), (0xc, 3)]
            );
            assert!(l.played(0xc));
            // A reset after its headers played reports none again.
            let mut l = Looper::default();
            l.written(0xa, WHDR_BEGINLOOP, 0, 2, vec![1, 1]);
            assert_eq!(started(), 2, "a new loop logs again");
            assert!(l.played(0xa));
            assert_eq!(l.reset(), Vec::<u32>::new());
        },
    );
}

/// waveOutBreakLoop is a no-op (faked!): MMSYSERR_INVALHANDLE (5) unless the device is open
/// (Microsoft's doc and Wine's WINMM_ValidateAndLock), else 0, logged.
#[test]
fn break_loop_export_is_a_faked_no_op() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::break_loop_export_is_a_faked_no_op"),
        || {
            use super::*;
            let mut ctx = crate::test_util::context_of(0x1000);
            let ctx = &mut ctx;
            assert_eq!(waveOutBreakLoop(ctx, 1), 5);
            assert!(!faked("waveOutBreakLoop"));
            let _paused = open_for_test();
            assert_eq!(waveOutBreakLoop(ctx, 1), 0);
            assert!(faked("waveOutBreakLoop"), "the no-op is logged");
            assert_eq!(waveOutBreakLoop(ctx, 2), 5);
        },
    );
}

/// A dwLoops 2 block queued for both passes (first and last carry its header) before a
/// waveOutReset: the reset reports it once, not twice (one WHDR_DONE and WOM_DONE).
#[test]
fn a_reset_reports_a_header_queued_twice_once() {
    let mut l = Looper::default();
    let mut b = super::Blocks::default();
    let both = WHDR_BEGINLOOP | WHDR_ENDLOOP;
    let o = l.written(0xa, both, 2, 2, vec![1, 1]);
    b.push(o.addr, o.len, o.samples.len() as u32);
    for o in l.replay().expect("the last pass") {
        b.push(o.addr, o.len, o.samples.len() as u32);
    }
    let mut taken = b.reset(0);
    for addr in l.reset() {
        if !taken.contains(&addr) {
            taken.push(addr);
        }
    }
    assert_eq!(taken, [0xa]);
}

/// A loop body past BODY_CAP with no ENDLOOP yet isn't kept (with no loop handling nothing is):
/// the loop is dropped, logged faked!, and it and what follows play through once.
#[test]
fn a_body_past_the_cap_is_dropped_and_plays_through() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::a_body_past_the_cap_is_dropped_and_plays_through"
        ),
        || {
            let mut l = Looper::default();
            let half = vec![1u8; BODY_CAP / 2];
            l.written(0xa, WHDR_BEGINLOOP, 3, 2, half.clone());
            l.written(0xb, 0, 0, 2, half.clone());
            assert!(!faked("over 4 MB"));
            let o = l.written(0xc, 0, 0, 2, vec![2, 2]);
            assert_eq!(o, out(0xc, 2));
            assert!(faked("over 4 MB"), "the dropped loop is logged");
            // Nothing is held: every header is done as it plays, nothing replays.
            assert!(l.played(0xa) && l.played(0xb) && l.played(0xc));
            assert_eq!(l.written(0xd, WHDR_ENDLOOP, 0, 2, vec![3, 3]), out(0xd, 3));
            assert!(l.played(0xd));
            assert!(l.replay().is_none());
            assert_eq!(l.reset(), Vec::<u32>::new());
        },
    );
}
