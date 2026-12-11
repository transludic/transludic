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
/// 24000 (DS_OK, the Galaxy divergence) leaves an empty region there, and a later real Lock at
/// the same start supersedes it, so once the real regions are unlocked an Unlock at 24000 is
/// DSERR_INVALIDPARAM as on Windows (dsound.c:1961), not a match for the stale empty region.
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
            assert!(lock().buffers[&0x7100_0001].locks.is_empty());
        },
    );
}

/// dsound.c:1108 (test_duplicate's test_notify): right after Play, GetStatus of a 10 ms one-shot
/// (22050 Hz mono 16-bit, 441 bytes) says DSBSTATUS_PLAYING, however far ahead the mixer runs.
#[test]
fn short_one_shot_reads_playing_after_play() {
    in_own_process(
        concat!(module_path!(), "::short_one_shot_reads_playing_after_play"),
        || {
            let mut ctx = context();
            init();
            let this = 0x7000_0201;
            let status_at = 0x2000;
            lock().buffers.insert(this, buffer(441, 1, 16));
            assert_eq!(IDirectSoundBuffer::Play(&mut ctx, this, 0, 0, 0), DS_OK);
            assert_eq!(
                IDirectSoundBuffer::GetStatus(&mut ctx, this, status_at),
                DS_OK
            );
            assert_eq!(ctx.memory.read::<u32>(status_at), 1, "dsound.c:1108");
            assert_eq!(IDirectSoundBuffer::Stop(&mut ctx, this), DS_OK);
            assert_eq!(
                IDirectSoundBuffer::GetStatus(&mut ctx, this, status_at),
                DS_OK
            );
            assert_eq!(ctx.memory.read::<u32>(status_at), 0, "dsound.c:1117");
        },
    );
}
