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
            let b = &lock().buffers[&0x7300_0001];
            assert_eq!((b.cursor, b.mixed, b.events.len()), (0.0, 0.0, 0));
            assert!(SetEvent(&mut ctx, h));
            assert_eq!(WaitForSingleObject(&mut ctx, h, 30), 0);
        },
    );
}
