//! Play on a one-shot still being heard to its end (Buffer::ending) starts it over without its
//! old DSBPN_OFFSETSTOP (issue 1779): signalled after the restart, a notify thread would read
//! "stopped" for a playing buffer and Stop or reuse it, cutting the new shot off. Position events
//! its last mix passed still come.
//!
//! Setup adapted from dsound_ending_tests (Wine's dlls/dsound/tests/dsound.c test_notify, LGPL,
//! attribution only). Wine's own Play leaves a STATE_STOPPING buffer to stop (buffer.c
//! IDirectSoundBufferImpl_Play changes only STATE_STOPPED); our ending is a stopped buffer still
//! being heard, so Play restarts it, and the restarted buffer hasn't stopped.

use super::edge_tests::buffer;
use super::*;
use crate::Ptr;
use crate::kernel32::{CreateEventA, WaitForSingleObject, init_state};
use crate::test_util::{context, in_own_process};

const THIS: u32 = 0x7400_0001;
const WAIT_TIMEOUT: u32 = 0x102;
const T0: u32 = 5_000;

#[test]
fn replay_during_the_ending_drops_the_old_stop() {
    in_own_process(
        concat!(
            module_path!(),
            "::replay_during_the_ending_drops_the_old_stop"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            init_state(0x40_0000, 0..0);
            init();
            test_clock::set(T0);
            let stop = CreateEventA(ctx, Ptr::new(0), false, false, Ptr::new(0));
            let at0 = CreateEventA(ctx, Ptr::new(0), false, false, Ptr::new(0));
            let mut b = buffer(440, 1, 16);
            b.caps_flags = DSBCAPS_FLAGS::CTRLPOSITIONNOTIFY;
            b.notifies = vec![(DSBPN_OFFSETSTOP, stop.to_raw()), (0, at0.to_raw())];
            lock().buffers.insert(THIS, b);
            assert_eq!(IDirectSoundBuffer::Play(ctx, THIS, 0, 0, 0), DS_OK);
            // GetStatus's pump reads it to its end; it still reads PLAYING (dsound.c:1108).
            assert_eq!(IDirectSoundBuffer::GetStatus(ctx, THIS, 0x3000), DS_OK);
            let held = lock().buffers[&THIS]
                .ending
                .as_ref()
                .map(|e| e.events.clone())
                .expect("being heard to its end");
            assert!(held.contains(&stop.to_raw()));
            assert_eq!(IDirectSoundBuffer::Play(ctx, THIS, 0, 0, 0), DS_OK);
            assert_eq!(
                WaitForSingleObject(ctx, stop, 0),
                WAIT_TIMEOUT,
                "no stop for the restarted shot"
            );
            if held.contains(&at0.to_raw()) {
                assert_eq!(WaitForSingleObject(ctx, at0, 0), 0, "position event kept");
            }
            assert!(lock().buffers[&THIS].playing);
        },
    );
}

/// A position event that shares the DSBPN_OFFSETSTOP event's handle is still signalled when Play
/// restarts the ending shot (issue 1779 review: the filter dropped it by handle), logged faked!.
#[test]
fn replay_keeps_a_position_event_sharing_the_stop_handle() {
    in_own_process(
        concat!(
            module_path!(),
            "::replay_keeps_a_position_event_sharing_the_stop_handle"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            init_state(0x40_0000, 0..0);
            init();
            test_clock::set(T0);
            let shared = CreateEventA(ctx, Ptr::new(0), false, false, Ptr::new(0));
            let mut b = buffer(440, 1, 16);
            b.caps_flags = DSBCAPS_FLAGS::CTRLPOSITIONNOTIFY;
            b.notifies = vec![(DSBPN_OFFSETSTOP, shared.to_raw()), (100, shared.to_raw())];
            lock().buffers.insert(THIS, b);
            assert_eq!(IDirectSoundBuffer::Play(ctx, THIS, 0, 0, 0), DS_OK);
            assert_eq!(IDirectSoundBuffer::GetStatus(ctx, THIS, 0x3000), DS_OK);
            let held = lock().buffers[&THIS]
                .ending
                .as_ref()
                .map(|e| e.events.clone())
                .expect("being heard to its end");
            // The offset-100 crossing and the stop: the same handle, twice.
            assert_eq!(held, [shared.to_raw(), shared.to_raw()]);
            assert_eq!(IDirectSoundBuffer::Play(ctx, THIS, 0, 0, 0), DS_OK);
            assert_eq!(
                WaitForSingleObject(ctx, shared, 0),
                0,
                "the position event is kept"
            );
            let logged = crate::faked::snapshot()
                .into_iter()
                .any(|(_, _, w, n)| w.contains("shares the DSBPN_OFFSETSTOP") && n > 0);
            assert!(logged, "shared handle logged faked!");
            assert!(lock().buffers[&THIS].playing);
        },
    );
}
