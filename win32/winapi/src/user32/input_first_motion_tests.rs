// SPDX-License-Identifier: Apache-2.0
//! The first relative mouse motion reaches DirectInput (issue 2287): a script's first `look:`
//! in Crysis turned nothing, because no mouse event had come before it.
// provenance-default: wine-informed (expected values: MS DIMOUSESTATE docs, Wine dlls/dinput/mouse.c)

use crate::test_util::{context, in_own_process};
use crate::user32::HWND;

fn window(w: u32, h: u32) {
    crate::user32::state().create_host_window(HWND::from_raw(1), "first-motion", 0, 0, w, h);
}

/// The first relative motion (pointer lock, a script's `look:`) is motion, even with no mouse
/// event before it: DirectInput's relative axes report every count the mouse moved since the last
/// read. Expected values: MS docs, DIMOUSESTATE lX/lY ("relative axis: the change since the last
/// read"); Wine: dlls/dinput/mouse.c dinput_mouse_rawinput_hook adds each raw lLastX/lLastY to
/// state->lX/lY with no first-event exception, and mouse_acquire only zeroes them. Crysis lost a
/// script's first look: (issue 2287). An absolute first position (MouseMove, MouseTo) is still no
/// motion: there is nothing to move from (`move_to`).
#[test]
fn first_relative_motion_is_read() {
    in_own_process(
        concat!(module_path!(), "::first_relative_motion_is_read"),
        || {
            let _ctx = context();
            window(640, 480);
            crate::user32::state().input.borrow_mut().mouse.dinput = true;
            crate::user32::state()
                .input
                .borrow_mut()
                .set_buffer_size(false, 64);
            let mut queue = crate::user32::state().message_queue.borrow_mut();
            let read = || {
                crate::user32::state()
                    .input
                    .borrow_mut()
                    .mouse
                    .take_state()
                    .0
            };
            let buffered = || {
                let (events, _) = crate::user32::state().input.borrow_mut().take_events(
                    false,
                    usize::MAX,
                    false,
                    false,
                );
                // DIMOFS_X 0, DIMOFS_Y 4 (dinput.h).
                events
                    .iter()
                    .map(|e| (e.ofs, e.data as i32))
                    .collect::<Vec<_>>()
            };
            queue.enqueue_message(host::Message::MouseMotion(0, 300));
            assert_eq!(read(), (0, 300), "the first motion: lY 300");
            assert_eq!(buffered(), vec![(4, 300)], "and its buffered event");
            queue.enqueue_message(host::Message::MouseMotion(200, 0));
            assert_eq!(read(), (200, 0), "the next: lX 200");
            assert_eq!(buffered(), vec![(0, 200)]);
        },
    );
}

/// The first relative motion, past the window's edge (user32's cursor starts at the top-left
/// corner): all of it reaches DirectInput, as in `first_relative_motion_is_read`.
#[test]
fn first_relative_motion_beyond_edge_is_read() {
    in_own_process(
        concat!(
            module_path!(),
            "::first_relative_motion_beyond_edge_is_read"
        ),
        || {
            let _ctx = context();
            window(640, 480);
            crate::user32::state().input.borrow_mut().mouse.dinput = true;
            let mut queue = crate::user32::state().message_queue.borrow_mut();
            queue.enqueue_message(host::Message::MouseMotion(-50, -20));
            let motion = crate::user32::state()
                .input
                .borrow_mut()
                .mouse
                .take_state()
                .0;
            assert_eq!(
                motion,
                (-50, -20),
                "the first motion, left and up of the corner"
            );
        },
    );
}

/// A first absolute position stays no motion (the counterpart of the two tests above).
#[test]
fn first_absolute_position_is_no_motion() {
    in_own_process(
        concat!(module_path!(), "::first_absolute_position_is_no_motion"),
        || {
            let _ctx = context();
            window(640, 480);
            crate::user32::state().input.borrow_mut().mouse.dinput = true;
            let mut queue = crate::user32::state().message_queue.borrow_mut();
            let mouse = crate::user32::state().input.borrow().mouse.at(300, 200);
            queue.enqueue_message(host::Message::MouseMove(mouse));
            let motion = crate::user32::state()
                .input
                .borrow_mut()
                .mouse
                .take_state()
                .0;
            assert_eq!(motion, (0, 0), "a first position is no motion");
        },
    );
}
