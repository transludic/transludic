//! The kernel32 wait hook (issue 1341): with no buffer to mix for a waiter, a wait behaves as
//! before (dsound::next_mix_in None, a timed wait on an unsignalled event times out, a signalled
//! one is taken at once) and leaves the buffers alone.

use super::edge_tests::buffer;
use super::*;
use crate::Ptr;
use crate::kernel32::{CreateEventA, SetEvent, WaitForSingleObject, init_state};
use crate::test_util::{context, in_own_process};

#[test]
fn wait_without_notify_buffers_as_before() {
    in_own_process(
        concat!(module_path!(), "::wait_without_notify_buffers_as_before"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            init();
            assert_eq!(next_mix_in(), None);
            // A playing buffer without notification positions: still nothing for a waiter.
            let mut b = buffer(64, 1, 16);
            b.playing = true;
            b.looping = true;
            lock().buffers.insert(0x7300_0001, b);
            assert_eq!(next_mix_in(), None);
            let h = CreateEventA(&mut ctx, Ptr::new(0), true, false, Ptr::new(0));
            assert_eq!(WaitForSingleObject(&mut ctx, h, 30), 0x102); // WAIT_TIMEOUT
            {
                let st = lock();
                let b = &st.buffers[&0x7300_0001];
                assert_eq!((b.cursor, b.mixed, b.events.len()), (0.0, 0.0, 0));
            }
            assert!(SetEvent(&mut ctx, h));
            assert_eq!(WaitForSingleObject(&mut ctx, h, 30), 0);
        },
    );
}

/// Issue 1341: a program's only thread waiting for a position notification of a playing
/// CTRLPOSITIONNOTIFY buffer gets it: the wait mixes (wait_pump) every next_mix_in ms, so the
/// buffer plays on past the notify offset and its event is signalled, as with Windows' mixer
/// thread (Wine: dlls/dsound/mixer.c DSOUND_CheckEvent from the mixer).
#[test]
fn wait_mixes_for_notifications() {
    in_own_process(
        concat!(module_path!(), "::wait_mixes_for_notifications"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            init();
            let h = CreateEventA(&mut ctx, Ptr::new(0), false, false, Ptr::new(0));
            let mut b = buffer(64, 1, 16); // 32 frames
            b.caps_flags = DSBCAPS_FLAGS::CTRLPOSITIONNOTIFY;
            b.notifies = vec![(32, h.to_raw())];
            b.playing = true;
            b.looping = true;
            lock().buffers.insert(0x7300_0001, b);
            assert_eq!(next_mix_in(), Some(10));
            assert_eq!(WaitForSingleObject(&mut ctx, h, 2000), 0, "notified");
            // Stopped: nothing to mix for a waiter again.
            if let Some(b) = lock().buffers.get_mut(&0x7300_0001) {
                b.playing = false;
            }
            assert_eq!(next_mix_in(), None);
        },
    );
}
