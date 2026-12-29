// SPDX-License-Identifier: Apache-2.0
// The Lock expectations restate Wine's test data (dlls/dsound/tests/dsound.c, Windows results);
// the rest is this project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/dsound/tests/dsound.c:
//   Copyright (c) 2002-2004 Francois Gouget
//   Copyright (c) 2007 Maarten Lankhorst
//! A playing buffer's play cursor only moves forward (issue 2147), whatever the host's queue
//! does: a queue that restarts empty (the page's audio stopped or plays again, a hidden tab) and
//! then fills while the buffer's cursor stands (a stream held to what the program wrote). COMI's
//! SMUSH player counts the loops of its buffer from the play cursor and sizes each Lock from
//! them: a backward step counted as a loop, and it locked more than the buffer.

use super::edge_tests::buffer;
use super::*;
use crate::test_util::{context, in_own_process};

const RATE: u32 = 22050;
/// One second of 16-bit stereo at 22050 Hz.
const SIZE: u32 = RATE * 4;

/// The host's queue (host frames) as the page's audio stops, then a held stream: full, empty at
/// the switch, then filling again while the buffer's cursor stands. Between polls the mixer
/// advances the cursor by `advance` source frames.
const QUEUE: [(u32, f64); 12] = [
    (4410, 300.0),
    (4410, 300.0),
    (4410, 300.0),
    (0, 0.0),
    (0, 0.0),
    (60, 0.0),
    (200, 0.0),
    (441, 0.0),
    (4410, 0.0),
    (4410, 150.0),
    (0, 300.0),
    (4410, 0.0),
];

fn playing() -> Buffer {
    let mut b = buffer(SIZE, 2, 16);
    b.format.rate = RATE;
    b.orig_rate = RATE;
    (b.playing, b.looping) = (true, true);
    b
}

/// The mixer moving the cursor on by `frames` source frames (and counting them mixed).
fn advance(b: &mut Buffer, frames: f64) {
    b.cursor = (b.cursor + frames).rem_euclid(b.frame_count());
    b.mixed += frames;
}

/// Each play cursor GetCurrentPosition reports is at or ahead of the last, in the loop: through a
/// queue that empties at a switch and refills while the cursor stands.
#[test]
fn play_cursor_never_steps_back() {
    let mut b = playing();
    advance(&mut b, 5000.0);
    let mut last = b.report_positions(4410).0;
    for (i, &(queued, frames)) in QUEUE.iter().cycle().take(5 * QUEUE.len()).enumerate() {
        advance(&mut b, frames);
        let (play, write) = b.report_positions(queued);
        // Forward by less than half the buffer: a step back would read as nearly a whole loop.
        let forward = play.wrapping_sub(last).wrapping_add(SIZE) % SIZE;
        assert!(
            forward < SIZE / 2,
            "poll {i}, queued {queued}: play {play} after {last} (write {write})"
        );
        assert!(play < SIZE && write < SIZE, "poll {i}: {play} {write}");
        last = play;
    }
}

/// Play restarts the count: a buffer stopped and played again from 0 reports from 0, not from
/// where it was before.
#[test]
fn play_restarts_the_floor() {
    in_own_process(concat!(module_path!(), "::play_restarts_the_floor"), || {
        let mut ctx = context();
        init();
        let this = 0x7000_0021;
        let mut b = playing();
        advance(&mut b, 9000.0);
        b.report_positions(0);
        lock().buffers.insert(this, b);
        IDirectSoundBuffer::Stop(&mut ctx, this);
        IDirectSoundBuffer::SetCurrentPosition(&mut ctx, this, 0);
        IDirectSoundBuffer::Play(&mut ctx, this, 0, 0, 1);
        let mut state = lock();
        let b = state.buffers.get_mut(&this).unwrap();
        assert_eq!(b.played, 0.0);
        advance(b, 1000.0);
        // As a buffer just played: nothing reported before this Play holds it.
        let mut fresh = playing();
        advance(&mut fresh, 1000.0);
        assert_eq!(b.report_positions(200), fresh.positions(200));
        state.buffers.remove(&this);
    });
}

/// Through IDirectSoundBuffer::GetCurrentPosition itself (as a timer callback, so it reads without
/// mixing first): with the host's queue full, then restarted empty, then full again while the
/// buffer's cursor stands, the play cursor reported never steps back, and `played` follows it.
#[test]
fn get_current_position_never_steps_back() {
    in_own_process(
        concat!(module_path!(), "::get_current_position_never_steps_back"),
        || {
            let mut ctx = context();
            init();
            let this = 0x7000_0023;
            let mut b = playing();
            advance(&mut b, 3000.0);
            lock().buffers.insert(this, b);
            let full = vec![0u8; 4410 * HOST_FRAME_BYTES as usize];
            let (pplay, pwrite) = (0x2000, 0x2004);
            let mut poll = |ctx: &mut Context| {
                winmm_leaf::winmm::as_timer(1, || {
                    assert_eq!(
                        IDirectSoundBuffer::GetCurrentPosition(ctx, this, pplay, pwrite),
                        DS_OK
                    );
                });
                (ctx.memory.read::<u32>(pplay), lock().buffers[&this].played)
            };
            lock().stream().put_data(&full);
            let (first, played_first) = poll(&mut ctx);
            // The page's audio stops: the queue restarts empty (host::RingQueue).
            lock().stream = None;
            let (second, played_second) = poll(&mut ctx);
            // It fills while this buffer's cursor stands (a stream held to what was written).
            lock().stream().put_data(&full);
            let (third, played_third) = poll(&mut ctx);
            assert!(second > first, "{first} then {second}");
            assert!(third >= second, "stepped back: {first} {second} {third}");
            assert!(played_first > 0.0 && played_second > played_first);
            assert!(played_third >= played_second);
            lock().buffers.remove(&this);
        },
    );
}

/// A looping buffer polled across its end: after the wrap the play cursor is still the usual
/// PLAY_LAG_MS behind the mixer's cursor, as a buffer that never wrapped.
#[test]
fn lag_holds_across_the_loop() {
    let mut b = playing();
    let frames = b.frame_count();
    advance(&mut b, frames - 250.0);
    let mut polls = vec![b.report_positions(4410)];
    // Past the end: the cursor at 100, the play cursor still in the last loop.
    for step in [350.0, 300.0, 300.0, 5000.0] {
        advance(&mut b, step);
        polls.push(b.report_positions(4410));
        let mut fresh = playing();
        (fresh.cursor, fresh.mixed) = (b.cursor, b.mixed);
        assert_eq!(*polls.last().unwrap(), fresh.positions(4410), "{polls:?}");
    }
    let lag = (RATE as f64 * PLAY_LAG_MS / 1000.0).ceil() as u32;
    let (play, _) = *polls.last().unwrap();
    assert_eq!(b.cursor as u32 - play / 4, lag, "{polls:?}");
}

/// SetCurrentPosition while playing reports the position set, not the queue's lag behind it
/// (Wine: buffer.c IDirectSoundBufferImpl_SetCurrentPosition sets sec_playpos to it).
#[test]
fn set_position_while_playing_reports_it() {
    in_own_process(
        concat!(module_path!(), "::set_position_while_playing_reports_it"),
        || {
            let mut ctx = context();
            init();
            let this = 0x7000_0024;
            let mut b = playing();
            advance(&mut b, 9000.0);
            b.report_positions(4410);
            lock().buffers.insert(this, b);
            let at = 2000 * 4;
            assert_eq!(
                IDirectSoundBuffer::SetCurrentPosition(&mut ctx, this, at),
                DS_OK
            );
            let mut state = lock();
            let b = state.buffers.get_mut(&this).unwrap();
            assert_eq!(b.report_positions(4410), (at, b.positions(0).1));
            state.buffers.remove(&this);
        },
    );
}

/// COMI's SMUSH writer (COMI.EXE 0x4458e0, 0x445710): it counts a loop whenever the play cursor
/// reads lower than at the last poll, and locks min(queued sound - 0x400, played - written +
/// size - 0x1000) bytes at written % size. Through the hidden-tab queue above, every Lock it
/// makes succeeds; then Lock's own rules, as Windows answers them. Not a regression test for
/// issue 2147: it passes without the play cursor's floor too (one false loop still sizes a Lock
/// within the buffer); play_cursor_never_steps_back and get_current_position_never_steps_back are.
#[test]
fn smush_writer_through_a_hidden_tab() {
    in_own_process(
        concat!(module_path!(), "::smush_writer_through_a_hidden_tab"),
        || {
            let mut ctx = context();
            init();
            let this = 0x7000_0022;
            lock().buffers.insert(this, playing());
            let (p1, n1, p2, n2) = (0x2000, 0x2004, 0x2008, 0x200c);
            let (mut loops, mut last, mut written) = (0u64, 0u32, (SIZE - 0x1000) as u64);
            for &(queued, frames) in QUEUE.iter().cycle().take(5 * QUEUE.len()) {
                let play = {
                    let mut state = lock();
                    let b = state.buffers.get_mut(&this).unwrap();
                    advance(b, frames);
                    b.report_positions(queued).0
                };
                if play < last {
                    loops += 1;
                }
                last = play;
                let played = loops * SIZE as u64 + play as u64;
                let free = (played + SIZE as u64 - 0x1000) as i64 - written as i64;
                let len = free.min(2 * SIZE as i64 - 0x400);
                if len <= 0 {
                    continue;
                }
                let offset = (written % SIZE as u64) as u32;
                let hr = IDirectSoundBuffer::Lock(
                    &mut ctx,
                    this,
                    offset,
                    len as u32,
                    p1,
                    n1,
                    p2,
                    n2,
                    DSBLOCK::empty(),
                );
                assert_eq!(hr, DS_OK, "Lock of {len} B at {offset}, play {play}");
                let (a1, b1) = (ctx.memory.read::<u32>(p1), ctx.memory.read::<u32>(n1));
                let (a2, b2) = (ctx.memory.read::<u32>(p2), ctx.memory.read::<u32>(n2));
                assert_eq!(b1 + b2, len as u32);
                IDirectSoundBuffer::Unlock(&mut ctx, this, a1, b1, a2, b2);
                written += len as u64;
            }

            // Windows (tests/dsound.c:1912, todo_wine): zero bytes without DSBLOCK_ENTIREBUFFER
            // is DSERR_INVALIDPARAM, the results null and 0.
            let lock_at = |ctx: &mut Context, offset, bytes, flags| {
                IDirectSoundBuffer::Lock(ctx, this, offset, bytes, p1, n1, p2, n2, flags)
            };
            assert_eq!(
                lock_at(&mut ctx, SIZE / 2, 0, DSBLOCK::empty()),
                DSERR_INVALIDPARAM
            );
            assert_eq!(ctx.memory.read::<u32>(p1), 0);
            assert_eq!(ctx.memory.read::<u32>(n1), 0);
            // tests/dsound.c:1896-1898: DSBLOCK_ENTIREBUFFER with 0 bytes locks it all.
            assert_eq!(lock_at(&mut ctx, 0, 0, DSBLOCK::ENTIREBUFFER), DS_OK);
            assert_eq!(ctx.memory.read::<u32>(n1), SIZE);
            let a1 = ctx.memory.read::<u32>(p1);
            IDirectSoundBuffer::Unlock(&mut ctx, this, a1, SIZE, 0, 0);
            // tests/dsound.c:1913-1916: past the end, or more than the buffer: refused.
            for (offset, bytes) in [(SIZE, 0), (SIZE, 8), (0, SIZE + 8)] {
                assert_eq!(
                    lock_at(&mut ctx, offset, bytes, DSBLOCK::empty()),
                    DSERR_INVALIDPARAM,
                    "{offset} {bytes}"
                );
            }
            lock().buffers.remove(&this);
        },
    );
}
