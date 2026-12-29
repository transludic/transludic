//! Stop leaves the play cursor where it is and moves the write cursor back to it (issue 2147).
//! Expected values are Wine's behaviour: dlls/dsound/buffer.c IDirectSoundBufferImpl_Stop sets
//! sec_mixpos = sec_playpos, and IDirectSoundBufferImpl_GetCurrentPosition reports sec_playpos
//! and sec_mixpos, so a stopped buffer reads play = write = the play cursor it had at Stop, and
//! Play resumes mixing from there. Before, our Stop left the mixer's cursor where it was, and
//! the play cursor jumped forward at Stop by what the host still held.

use super::edge_tests::buffer;
use super::*;
use crate::test_util::{context, in_own_process};

const THIS: u32 = 0x7500_0001;
/// One second of 16-bit stereo at 22050 Hz.
const SIZE: u32 = 22050 * 4;

fn playing() -> Buffer {
    let mut b = buffer(SIZE, 2, 16);
    (b.playing, b.looping) = (true, true);
    b.cursor = 5000.0;
    b.mixed = 5000.0;
    b
}

/// Stopped with 100 ms queued at the host: the play cursor reported just before Stop is both
/// cursors after it, whatever the host's queue does then, and the frames between it and the
/// mixer's old cursor are unread again.
#[test]
fn stop_keeps_the_play_cursor() {
    let mut b = playing();
    b.ahead = 100.0;
    let (play, write) = b.report_positions(4410);
    assert!(play < write, "playing: play {play} behind write {write}");
    b.stop(4410);
    assert!(!b.playing);
    assert_eq!(b.positions(4410), (play, play));
    assert_eq!(
        b.positions(0),
        (play, play),
        "the host's queue no longer counts"
    );
    let back = 5000.0 - f64::from(play / 4);
    assert_eq!(b.cursor, f64::from(play / 4));
    assert_eq!(b.ahead, 100.0 + back, "rewound frames are unread again");
}

/// Across the loop's end: the play cursor is still behind the wrapped mixer's cursor.
#[test]
fn stop_keeps_the_play_cursor_across_the_wrap() {
    let mut b = playing();
    b.cursor = 3.0;
    let (play, _) = b.report_positions(4410);
    assert!(play / 4 > 20000, "play {play} is before the wrap");
    b.stop(4410);
    assert_eq!(b.positions(0), (play, play));
    assert!(b.ahead <= b.frame_count());
}

/// Stopping a stopped buffer changes nothing (Wine's Stop only acts on a buffer not stopped).
#[test]
fn stop_when_stopped_leaves_the_cursor() {
    let mut b = playing();
    b.playing = false;
    b.stop(4410);
    assert_eq!(b.cursor, 5000.0);
    assert_eq!(b.positions(4410), (20000, 20000));
}

/// Through the export: a 22050 Hz buffer's play cursor is behind its mixer's cursor by the
/// resampler's history even with nothing queued at the host. GetCurrentPosition after Stop reads
/// that play cursor for both.
#[test]
fn stop_export_reports_the_play_cursor() {
    in_own_process(
        concat!(module_path!(), "::stop_export_reports_the_play_cursor"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            init();
            let b = playing();
            let (play, write) = b.positions(0);
            assert!(play < write, "play {play} behind write {write}");
            lock().buffers.insert(THIS, b);
            assert_eq!(IDirectSoundBuffer::Stop(ctx, THIS), DS_OK);
            assert_eq!(lock().buffers[&THIS].positions(0), (play, play));
            let (pp, wp) = (0x100, 0x104);
            assert_eq!(
                IDirectSoundBuffer::GetCurrentPosition(ctx, THIS, pp, wp),
                DS_OK
            );
            assert_eq!(ctx.memory.read::<u32>(pp), play);
            assert_eq!(ctx.memory.read::<u32>(wp), play);
        },
    );
}
