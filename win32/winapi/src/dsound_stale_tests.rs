//! Issue 1394: two Wine dsound.c checks reached once the suite stopped crashing.
//!
//! Adapted from Wine's dlls/dsound/tests/dsound.c (LGPL, attribution only: test expectations,
//! Windows' values).

use super::dsound_lock_regions_tests::{lock_one, unlock_one, with_buffer};
use super::edge_tests::buffer;
use super::*;
use crate::test_util::{context, in_own_process};

const OK: u32 = DS_OK;
const INVAL: u32 = DSERR_INVALIDPARAM;
const NONE: DSBLOCK = DSBLOCK::empty();

/// dsound.c:1912 then 1957-1962 in one buffer, as test_lock runs them: the zero-length Lock at
/// 24000 (DS_OK, the Galaxy divergence) leaves an empty region there, which only an Unlock of 0
/// bytes there takes, so once the real regions are unlocked an Unlock of 24000 bytes at 24000 is
/// DSERR_INVALIDPARAM as on Windows (dsound.c:1961).
#[test]
fn zero_length_lock_does_not_outlive_a_real_lock() {
    with_buffer(
        concat!(
            module_path!(),
            "::zero_length_lock_does_not_outlive_a_real_lock"
        ),
        |c| {
            lock_one(c, 1912, 24000, 0, NONE, OK, 24000, 0, -1, 0);
            lock_one(c, 1957, 24000, 48000, NONE, OK, 24000, 24000, 0, 24000);
            unlock_one(c, 1958, 24000, 48000, -1, 0, OK);
            unlock_one(c, 1959, 0, 0xDEAD_BEEF, -1, 0, OK);
            unlock_one(c, 1961, 24000, 24000, -1, 0, INVAL);
            unlock_one(c, 1962, 0, 24000, -1, 0, INVAL);
            // Galaxy's own Unlock of its empty lock still works.
            unlock_one(c, 0, 24000, 0, -1, 0, OK);
            assert!(lock().buffers[&0x7100_0001].locks.is_empty());
        },
    );
}

/// Review of 1394 (b): an empty lock and a real one at the same start, in either order, are both
/// open until their own Unlocks (0 bytes for the empty one), and the real one keeps the buffer
/// locked meanwhile.
#[test]
fn empty_and_real_lock_at_one_start_both_open() {
    with_buffer(
        concat!(
            module_path!(),
            "::empty_and_real_lock_at_one_start_both_open"
        ),
        |c| {
            let this = 0x7100_0001;
            lock_one(c, 0, 4000, 0, NONE, OK, 4000, 0, -1, 0);
            lock_one(c, 0, 4000, 100, NONE, OK, 4000, 100, -1, 0);
            unlock_one(c, 0, 4000, 0, -1, 0, OK);
            assert!(is_locked(this), "the real region is still held");
            unlock_one(c, 0, 4000, 100, -1, 0, OK);
            assert!(!is_locked(this));
            // The other order: the real region first, then the empty one.
            lock_one(c, 0, 4000, 100, NONE, OK, 4000, 100, -1, 0);
            lock_one(c, 0, 4000, 0, NONE, OK, 4000, 0, -1, 0);
            unlock_one(c, 0, 4000, 0, -1, 0, OK);
            assert!(is_locked(this), "the real region is still held");
            unlock_one(c, 0, 4000, 100, -1, 0, OK);
            assert!(lock().buffers[&this].locks.is_empty());
        },
    );
}

/// dsound.c:1108 (test_duplicate's test_notify): after Play, GetStatus of a short one-shot says
/// DSBSTATUS_PLAYING until the output has played it, though the mixer (each GetStatus pumps it)
/// ran it to its end at once: two calls, both playing. Stop ends that at once (dsound.c:1117).
/// 50 ms (22050 Hz mono 16-bit, 2205 bytes) rather than the test's 10 ms, so a loaded test host
/// taking a few ms between the calls still reads it inside its tail.
#[test]
fn short_one_shot_reads_playing_until_heard() {
    in_own_process(
        concat!(module_path!(), "::short_one_shot_reads_playing_until_heard"),
        || {
            let mut ctx = context();
            init();
            let this = 0x7000_0201;
            let status_at = 0x2000;
            lock().buffers.insert(this, buffer(2205, 1, 16));
            assert_eq!(IDirectSoundBuffer::Play(&mut ctx, this, 0, 0, 0), DS_OK);
            for call in 0..2 {
                assert_eq!(
                    IDirectSoundBuffer::GetStatus(&mut ctx, this, status_at),
                    DS_OK
                );
                assert_eq!(
                    ctx.memory.read::<u32>(status_at),
                    1,
                    "dsound.c:1108 call {call}"
                );
            }
            // (The guard is dropped before Stop, which locks again.)
            let (playing, mixed) = {
                let state = lock();
                (state.buffers[&this].playing, state.buffers[&this].mixed)
            };
            assert!(!playing && mixed > 0.0, "the pump mixed it to its end");
            assert_eq!(IDirectSoundBuffer::Stop(&mut ctx, this), DS_OK);
            assert_eq!(
                IDirectSoundBuffer::GetStatus(&mut ctx, this, status_at),
                DS_OK
            );
            assert_eq!(ctx.memory.read::<u32>(status_at), 0, "dsound.c:1117");
        },
    );
}

/// A one-shot that has been heard reads stopped: the mixer's tail is a time, not a call count.
#[test]
fn heard_one_shot_reads_stopped() {
    let mut b = buffer(441, 1, 16);
    b.heard_until = Some(1000);
    assert!(b.still_heard(999));
    assert!(!b.still_heard(1000));
    assert!(!b.still_heard(5000));
    // Host ms wrap around.
    b.heard_until = Some(5);
    assert!(b.still_heard(u32::MAX - 5));
}
