//! A one-shot the mixer has read to its end plays on until it is heard to its end (Buffer::ending):
//! GetStatus still reads PLAYING right after Play however short it is, and its end notification
//! comes once it reads stopped.
//!
//! The ending is timed against `test_clock`, held still and stepped by each test: a loaded machine
//! taking more than PLAY_LAG_MS between two calls can't end it under them (issue 1656).
//! The waits for notifications advance the virtual host clock. Their timeout still catches
//! a lost notification even when the machine pauses before the wait can pump the mixer.
//!
//! Adapted from Wine's dlls/dsound/tests/dsound.c test_notify and test_notifications_noloop
//! (LGPL, attribution only: test expectations, Windows' values).

use super::edge_tests::buffer;
use super::*;
use crate::Ptr;
use crate::kernel32::{CreateEventA, WaitForSingleObject, init_state};
use crate::test_util::context;

const THIS: u32 = 0x7400_0001;
const STATUS: u32 = 0x3000;
const DSBSTATUS_PLAYING: u32 = 1;
const WAIT_TIMEOUT: u32 = 0x102;
/// Where each test holds `test_clock` until it steps it.
const T0: u32 = 5_000;

/// When the one-shot being heard to its end stops (`Ending::at`), checked to be within
/// PLAY_LAG_MS of T0, when the mixer read it.
fn ending_at() -> u32 {
    let at = lock().buffers[&THIS]
        .ending
        .as_ref()
        .expect("being heard to its end")
        .at;
    let lag = at.wrapping_sub(T0);
    assert!(
        (1..=PLAY_LAG_MS as u32).contains(&lag),
        "heard to its end {lag} ms after the mixer read it"
    );
    at
}

fn status(ctx: &mut Context) -> u32 {
    assert_eq!(IDirectSoundBuffer::GetStatus(ctx, THIS, STATUS), DS_OK);
    ctx.memory.read::<u32>(STATUS)
}

/// A 10 ms one-shot (test_duplicate's 441-byte 22050 Hz buffer) with a DSBPN_OFFSETSTOP event.
fn short_one_shot(ctx: &mut Context) -> u32 {
    init_state(0x40_0000, 0..0);
    init();
    test_clock::set(T0);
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
    test_clock::run(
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
/// its DSBPN_OFFSETSTOP event comes then, not before: a millisecond short of it, it still reads
/// PLAYING with the event unsignalled.
#[test]
fn short_one_shot_stops_once_heard() {
    test_clock::run(
        concat!(module_path!(), "::short_one_shot_stops_once_heard"),
        || {
            let mut ctx = context();
            let h = crate::HANDLE::from_raw(short_one_shot(&mut ctx));
            assert_eq!(IDirectSoundBuffer::Play(&mut ctx, THIS, 0, 0, 0), DS_OK);
            assert_eq!(status(&mut ctx), DSBSTATUS_PLAYING);
            let at = ending_at();
            test_clock::set(at - 1);
            assert_eq!(
                status(&mut ctx),
                DSBSTATUS_PLAYING,
                "not yet heard to its end"
            );
            assert_eq!(
                WaitForSingleObject(&mut ctx, h, 0),
                WAIT_TIMEOUT,
                "not before"
            );
            test_clock::set(at);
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
    test_clock::run(
        concat!(module_path!(), "::play_during_ending_starts_over"),
        || {
            let mut ctx = context();
            let h = crate::HANDLE::from_raw(short_one_shot(&mut ctx));
            assert_eq!(IDirectSoundBuffer::Play(&mut ctx, THIS, 0, 0, 0), DS_OK);
            assert_eq!(status(&mut ctx), DSBSTATUS_PLAYING);
            let _ = ending_at(); // Play must actually interrupt an ending.
            assert_eq!(IDirectSoundBuffer::Play(&mut ctx, THIS, 0, 0, 0), DS_OK);
            // The first play's DSBPN_OFFSETSTOP is dropped: signalled after the restart it
            // would read as the new shot stopping (issue 1779, dsound_restart_tests).
            assert_eq!(WaitForSingleObject(&mut ctx, h, 0), WAIT_TIMEOUT);
            let b = &lock().buffers[&THIS];
            assert!(b.playing && b.ending.is_none() && b.mixed == 0.0);
        },
    );
}

/// A 400-frame 44100 Hz mono one-shot with a notify 4 bytes before its end (as
/// test_notifications_noloop's) and a DSBPN_OFFSETSTOP one, at its first frame.
fn near_end_one_shot() -> Buffer {
    let mut b = buffer(800, 1, 16);
    b.format.rate = HOST_RATE;
    b.orig_rate = HOST_RATE;
    b.caps_flags = DSBCAPS_FLAGS::CTRLPOSITIONNOTIFY;
    b.notifies = vec![(796, 0x11), (DSBPN_OFFSETSTOP, 0x22)];
    b.playing = true;
    b
}

/// dsound.c:1786: a mixer chunk that ends between the notify 4 bytes before the end and the end
/// itself reads the one-shot to its end in that same chunk, so the notify and the stop come
/// together: Windows reads it stopped once that notify fired.
#[test]
fn chunk_ending_just_short_of_the_end_ends_it() {
    let mut b = near_end_one_shot();
    let mem = runtime::Memory::leak_new(1 << 20);
    let filter = Filter::new(HOST_RATE, HOST_RATE);
    let mut scratch = Default::default();
    let mut out = vec![(0f32, 0f32); 399];
    b.mix(&mem, &mut out, &filter, &mut scratch);
    assert!(
        b.events.contains(&0x11),
        "the notify 4 bytes before the end"
    );
    assert!(!b.playing, "read to its end with that notify");
    assert!(b.events.contains(&0x22), "its DSBPN_OFFSETSTOP with it");
}

/// A chunk ending exactly at the end reads it to its end then, not in the next chunk.
#[test]
fn chunk_ending_at_the_end_ends_it() {
    let mut b = near_end_one_shot();
    let mem = runtime::Memory::leak_new(1 << 20);
    let filter = Filter::new(HOST_RATE, HOST_RATE);
    let mut scratch = Default::default();
    let mut out = vec![(0f32, 0f32); 400];
    b.mix(&mem, &mut out, &filter, &mut scratch);
    assert!(!b.playing && b.cursor == 0.0);
    assert_eq!(b.events, vec![0x11, 0x22]);
}

/// Well short of the end it plays on, and the notify near the end waits.
#[test]
fn chunk_well_short_of_the_end_plays_on() {
    let mut b = near_end_one_shot();
    let mem = runtime::Memory::leak_new(1 << 20);
    let filter = Filter::new(HOST_RATE, HOST_RATE);
    let mut scratch = Default::default();
    let mut out = vec![(0f32, 0f32); 300];
    b.mix(&mem, &mut out, &filter, &mut scratch);
    assert!(b.playing && b.events.is_empty());
}

/// Resampled (the 22050 Hz default): a chunk ending exactly at its end reads it to its end then.
#[test]
fn resampled_chunk_ending_at_the_end_ends_it() {
    let mut b = near_end_one_shot();
    b.format.rate = 22050;
    b.orig_rate = 22050;
    let mem = runtime::Memory::leak_new(1 << 20);
    let filter = Filter::new(22050, HOST_RATE);
    let mut scratch = Default::default();
    let mut out = vec![(0f32, 0f32); 800];
    b.mix(&mem, &mut out, &filter, &mut scratch);
    assert!(!b.playing && b.cursor == 0.0);
    assert_eq!(b.events, vec![0x11, 0x22]);
}

/// dsound.c:1777-1786 at the mixer: a chunk that passes the notify 4 bytes before the end, one
/// frame short of it, doesn't let that notify go while the buffer reads PLAYING; it comes once
/// the buffer reads stopped.
#[test]
fn near_end_notify_waits_for_the_stop() {
    test_clock::run(
        concat!(module_path!(), "::near_end_notify_waits_for_the_stop"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            init();
            test_clock::set(T0);
            let h = CreateEventA(&mut ctx, Ptr::new(0), false, false, Ptr::new(0));
            let mut b = near_end_one_shot();
            b.notifies = vec![(796, h.to_raw())];
            lock().buffers.insert(THIS, b);
            {
                let mut state = lock();
                state.mix_chunk(&ctx.memory, 399, false);
                let events = state.take_events();
                assert!(!events.contains(&h.to_raw()), "held to its stop");
                assert!(state.buffers[&THIS].ending.is_some(), "read to its end");
            }
            assert_eq!(status(&mut ctx), DSBSTATUS_PLAYING);
            let at = ending_at();
            test_clock::set(at - 1);
            assert_eq!(status(&mut ctx), DSBSTATUS_PLAYING);
            assert_eq!(
                WaitForSingleObject(&mut ctx, h, 0),
                WAIT_TIMEOUT,
                "held to its stop"
            );
            test_clock::set(at);
            assert_eq!(WaitForSingleObject(&mut ctx, h, 1000), 0, "its notify");
            assert_eq!(status(&mut ctx), 0, "dsound.c:1786");
        },
    );
}
