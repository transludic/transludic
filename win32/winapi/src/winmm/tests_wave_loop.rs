//! waveOut loop flags (wave_loop, issue 1784). Expected passes follow Wine's WOD_PushData:
//! loop_counter = dwLoops at the BEGINLOOP header, one off at each ENDLOOP, back to loop_start
//! while any are left, so the body plays dwLoops times, its headers done after the last pass
//! (WOD_MarkDoneHeaders); WINMM_Reset reports every queued header.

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
