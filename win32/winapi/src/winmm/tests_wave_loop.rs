//! waveOut loop flags (wave_loop, issue 1784). The expected values come from Microsoft's WAVEHDR
//! documentation (learn.microsoft.com, mmeapi WAVEHDR): dwLoops is "Number of times to play
//! the loop", the loop running from the WHDR_BEGINLOOP block through the WHDR_ENDLOOP one, so the
//! body plays dwLoops times, its headers done after the last pass; and from Microsoft's
//! waveOutBreakLoop doc: "The blocks making up the loop are played to the end before the loop is
//! terminated." Wine diverges: dlls/winmm/waveform.c WOD_PushData (wine-12.0-rc1 lines 1566-1576) re-arms
//! loop_counter = dwLoops each time the BEGINLOOP header is replayed, so a Wine loop of
//! dwLoops >= 2 never ends; its waveOutBreakLoop (loop_counter = 0) and WINMM_Reset (every
//! queued header done) agree with the docs. dwLoops 0 (Wine's DWORD wraps) loops until a reset.

use super::wave_loop::{Looper, Out, WHDR_BEGINLOOP, WHDR_ENDLOOP};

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
    assert_eq!(l.written(0xa, WHDR_BEGINLOOP, 3, 2, vec![1, 1]), out(0, 1));
    // Nothing replays before the ENDLOOP header comes.
    assert!(l.replay().is_none());
    assert_eq!(l.written(0xb, WHDR_ENDLOOP, 0, 2, vec![2, 2]), out(0, 2));
    assert_eq!(drain(&mut l), [(0, 1), (0, 2), (0xa, 1), (0xb, 2)]);
    // After the loop: played once.
    assert_eq!(l.written(0xc, 0, 0, 2, vec![3, 3]), out(0xc, 3));
}

#[test]
fn one_header_with_both_flags_loops_itself() {
    let mut l = Looper::default();
    let both = WHDR_BEGINLOOP | WHDR_ENDLOOP;
    assert_eq!(l.written(0xa, both, 2, 2, vec![1, 1]), out(0, 1));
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
    assert_eq!(l.written(0xa, both, 0, 2, vec![1, 1]), out(0, 1));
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

/// waveOutBreakLoop during a replayed loop: the passes handed over play out, no more come, and
/// the held headers are done.
#[test]
fn break_ends_the_loop_after_the_passes_handed_over() {
    let mut l = Looper::default();
    l.written(0xa, WHDR_BEGINLOOP, 0, 2, vec![1, 1]);
    l.written(0xb, WHDR_ENDLOOP, 0, 2, vec![2, 2]);
    assert_eq!(l.replay().expect("a pass"), [out(0, 1), out(0, 2)]);
    assert_eq!(l.finish(), [0xa, 0xb]);
    assert!(l.replay().is_none());
    assert_eq!(l.written(0xc, 0, 0, 2, vec![3, 3]), out(0xc, 3));
}

/// waveOutBreakLoop before the ENDLOOP came: the rest of the body plays once, with its headers.
#[test]
fn break_before_the_endloop_plays_the_rest_once() {
    let mut l = Looper::default();
    l.written(0xa, WHDR_BEGINLOOP, 5, 2, vec![1, 1]);
    assert_eq!(l.finish(), [0xa]);
    assert_eq!(l.written(0xb, WHDR_ENDLOOP, 0, 2, vec![2, 2]), out(0xb, 2));
    assert!(l.replay().is_none());
    assert_eq!(l.written(0xc, 0, 0, 2, vec![3, 3]), out(0xc, 3));
}

/// A BEGINLOOP with no ENDLOOP holds its headers back (a program waiting on them would freeze);
/// the mixer sees it open and plays it through (reset, faked!).
#[test]
fn a_loop_with_no_endloop_is_seen_open_and_plays_through() {
    let mut l = Looper::default();
    assert!(!l.open_without_end());
    l.written(0xa, WHDR_BEGINLOOP, 3, 2, vec![1, 1]);
    l.written(0xb, 0, 0, 2, vec![2, 2]);
    assert!(l.open_without_end());
    assert!(l.replay().is_none(), "no pass before an ENDLOOP");
    // The mixer plays it through with reset (its headers done), which clears the loop:
    assert_eq!(l.reset(), [0xa, 0xb]);
    assert!(!l.open_without_end());
    // a later 2-pass loop still loops.
    assert_eq!(l.written(0xc, WHDR_BEGINLOOP, 2, 2, vec![3, 3]), out(0, 3));
    assert_eq!(l.written(0xd, WHDR_ENDLOOP, 0, 2, vec![4, 4]), out(0, 4));
    assert_eq!(drain(&mut l), [(0xc, 3), (0xd, 4)]);
    // dwLoops 1 holds nothing back: never open.
    let mut l = Looper::default();
    l.written(0xa, WHDR_BEGINLOOP, 1, 2, vec![1, 1]);
    assert!(!l.open_without_end());
}

/// waveOutBreakLoop: MMSYSERR_INVALHANDLE (5) unless the device is open (Microsoft's doc and
/// Wine's WINMM_ValidateAndLock); with nothing looping "has no effect, and the function returns
/// zero" (Microsoft's doc).
#[test]
fn break_loop_export() {
    crate::test_util::in_own_process(concat!(module_path!(), "::break_loop_export"), || {
        use super::*;
        let mut ctx = crate::test_util::context_of(0x1000);
        let ctx = &mut ctx;
        assert_eq!(waveOutBreakLoop(ctx, 1), 5);
        let _paused = open_for_test();
        assert_eq!(waveOutBreakLoop(ctx, 1), 0);
        assert_eq!(waveOutBreakLoop(ctx, 2), 5);
    });
}
