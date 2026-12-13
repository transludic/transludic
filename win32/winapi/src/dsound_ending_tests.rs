//! A one-shot the mixer has read to its end plays on until it is heard to its end (Buffer::ending):
//! GetStatus still reads PLAYING right after Play however short it is, and its end notification
//! comes once it reads stopped.
//!
//! Adapted from Wine's dlls/dsound/tests/dsound.c test_notify and test_notifications_noloop
//! (LGPL, attribution only: test expectations, Windows' values).

use super::edge_tests::buffer;
use super::*;
use crate::Ptr;
use crate::kernel32::{CreateEventA, WaitForSingleObject, init_state};
use crate::test_util::{context, in_own_process};

const THIS: u32 = 0x7400_0001;
const STATUS: u32 = 0x3000;
const DSBSTATUS_PLAYING: u32 = 1;
const WAIT_TIMEOUT: u32 = 0x102;

fn status(ctx: &mut Context) -> u32 {
    assert_eq!(IDirectSoundBuffer::GetStatus(ctx, THIS, STATUS), DS_OK);
    ctx.memory.read::<u32>(STATUS)
}

/// A 10 ms one-shot (test_duplicate's 441-byte 22050 Hz buffer) with a DSBPN_OFFSETSTOP event.
fn short_one_shot(ctx: &mut Context) -> u32 {
    init_state(0x40_0000, 0..0);
    init();
    let h = CreateEventA(ctx, Ptr::new(0), false, false, Ptr::new(0));
    let mut b = buffer(440, 1, 16);
    b.caps_flags = DSBCAPS_FLAGS::CTRLPOSITIONNOTIFY;
    b.notifies = vec![(DSBPN_OFFSETSTOP, h.to_raw())];
    lock().buffers.insert(THIS, b);
    h.to_raw()
}

/// dsound.c:1094-1117 (test_notify): Play, then GetStatus at once reads PLAYING though its pump
/// mixes the whole buffer; Stop reads stopped and signals DSBPN_OFFSETSTOP.
#[test]
fn short_one_shot_playing_until_stop() {
    in_own_process(
        concat!(module_path!(), "::short_one_shot_playing_until_stop"),
        || {
            let mut ctx = context();
            let h = short_one_shot(&mut ctx);
            assert_eq!(
                IDirectSoundBuffer::SetCurrentPosition(&mut ctx, THIS, 0),
                DS_OK
            );
            assert_eq!(IDirectSoundBuffer::Play(&mut ctx, THIS, 0, 0, 0), DS_OK);
            assert_eq!(status(&mut ctx), DSBSTATUS_PLAYING, "dsound.c:1108");
            assert!(
                lock().buffers[&THIS].ending.is_some(),
                "the pump read it to its end"
            );
            assert_eq!(IDirectSoundBuffer::Stop(&mut ctx, THIS), DS_OK);
            assert_eq!(status(&mut ctx), 0, "dsound.c:1111");
            let h = crate::HANDLE::from_raw(h);
            assert_eq!(WaitForSingleObject(&mut ctx, h, 0), 0, "dsound.c:1116");
            // Signalled once: Stop doesn't signal DSBPN_OFFSETSTOP again.
            assert_eq!(WaitForSingleObject(&mut ctx, h, 0), WAIT_TIMEOUT);
        },
    );
}

/// Left alone, it stops once heard to its end (at most PLAY_LAG_MS after the mixer read it), and
/// its DSBPN_OFFSETSTOP event comes then, not before.
#[test]
fn short_one_shot_stops_once_heard() {
    in_own_process(
        concat!(module_path!(), "::short_one_shot_stops_once_heard"),
        || {
            let mut ctx = context();
            let h = crate::HANDLE::from_raw(short_one_shot(&mut ctx));
            assert_eq!(IDirectSoundBuffer::Play(&mut ctx, THIS, 0, 0, 0), DS_OK);
            assert_eq!(status(&mut ctx), DSBSTATUS_PLAYING);
            assert_eq!(
                WaitForSingleObject(&mut ctx, h, 1000),
                0,
                "its end notified"
            );
            assert_eq!(status(&mut ctx), 0, "stopped once notified (dsound.c:1786)");
            let b = &lock().buffers[&THIS];
            assert!(b.ending.is_none() && !b.playing);
        },
    );
}

/// Play again while it is heard to its end starts it over: playing, and read by the mixer again.
#[test]
fn play_during_ending_starts_over() {
    in_own_process(
        concat!(module_path!(), "::play_during_ending_starts_over"),
        || {
            let mut ctx = context();
            let h = crate::HANDLE::from_raw(short_one_shot(&mut ctx));
            assert_eq!(IDirectSoundBuffer::Play(&mut ctx, THIS, 0, 0, 0), DS_OK);
            assert_eq!(status(&mut ctx), DSBSTATUS_PLAYING);
            assert_eq!(IDirectSoundBuffer::Play(&mut ctx, THIS, 0, 0, 0), DS_OK);
            // The first play's end was signalled as the second began.
            assert_eq!(WaitForSingleObject(&mut ctx, h, 0), 0);
            let b = &lock().buffers[&THIS];
            assert!(b.playing && b.ending.is_none() && b.mixed == 0.0);
        },
    );
}
