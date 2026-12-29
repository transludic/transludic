//! Thread inputs (thread_input.rs): each thread's key state, ShowCursor count and
//! AttachThreadInput.
//!
//! Key state: expected values ported from Wine's
//! dlls/user32/tests/input.c test_GetKeyState (attribution only): get_key_state_tests cases 0
//! (the thread has no queue until its first GetKeyState), 1 (a queue from the start: GetKeyState
//! catches a key press GetKeyboardState misses until GetKeyState has run) and 6
//! (SetKeyboardState in the thread and in the main thread), checked as get_key_state_thread and
//! the main thread's loop check them.
//!
//! ShowCursor: the counts of Wine's dlls/user32/tests/cursoricon.c test_ShowCursor (attribution
//! only), with show_cursor_thread's queue, AttachThreadInput to the main thread (parent_id) and
//! exit played out on Input directly. AttachThreadInput's errors: Wine's server/queue.c
//! DECL_HANDLER(attach_thread_input) and detach_thread_input.

use runtime::Context;

use crate::{
    Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const MAIN: u32 = 1;
const OTHER: u32 = 2;
const KEYS: u32 = 0x1_0000;
const MSGP: u32 = 0x1_0200;
const KEYEVENTF_KEYUP: u32 = 2;
const X: u8 = b'X';
const C: u8 = b'C';

fn on(ctx: &mut Context, thread: u32) -> &mut Context {
    ctx.thread_id = thread;
    ctx
}

/// (X down, C down) by GetKeyboardState on `thread`.
fn keyboard(ctx: &mut Context, thread: u32) -> (bool, bool) {
    assert!(GetKeyboardState(on(ctx, thread), KEYS));
    let keys = ctx.memory.read::<[u8; 256]>(KEYS);
    (keys[X as usize] & 0x80 != 0, keys[C as usize] & 0x80 != 0)
}

/// (X down, C down) by GetKeyState on `thread`; the undefined bits 0x7e are never set.
fn key_state(ctx: &mut Context, thread: u32) -> (bool, bool) {
    let x = GetKeyState(on(ctx, thread), u32::from(X)) as u16;
    let c = GetKeyState(on(ctx, thread), u32::from(C)) as u16;
    assert_eq!((x & 0x7e, c & 0x7e), (0, 0));
    (x & 0x8000 != 0, c & 0x8000 != 0)
}

fn set_keyboard(ctx: &mut Context, thread: u32, c: bool) {
    let mut keys = [0u8; 256];
    keys[C as usize] = if c { 0xff } else { 0 };
    ctx.memory.write(KEYS, keys);
    assert!(SetKeyboardState(on(ctx, thread), KEYS));
}

fn press_x(ctx: &mut Context, down: bool) {
    let flags = if down { 0 } else { KEYEVENTF_KEYUP };
    keybd_event(on(ctx, MAIN), u32::from(X), 0x2d, flags, 0.into());
}

fn setup() -> Context {
    let mut ctx = context_of(0x20_0000);
    ctx.thread_id = MAIN;
    create_host_window("keys", 100, 100);
    ctx
}

/// Case 0: no queue in the thread. Its first GetKeyState makes one, with the desktop's state
/// (X already down) as synced, so X reads up until it changes again; from then on GetKeyState
/// follows the desktop. The main thread, which hasn't taken the key messages, sees X up.
#[test]
fn thread_without_queue_misses_the_first_press() {
    in_own_process(
        concat!(
            module_path!(),
            "::thread_without_queue_misses_the_first_press"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            for j in 0..4 {
                let expect_x = j != 0;
                press_x(ctx, true);
                assert_eq!(
                    keyboard(ctx, MAIN),
                    (false, false),
                    "{j}: main before peeking"
                );
                assert_eq!(
                    key_state(ctx, MAIN),
                    (false, false),
                    "{j}: main before peeking"
                );
                assert_eq!(keyboard(ctx, OTHER), (false, false), "{j}");
                assert_eq!(key_state(ctx, OTHER), (expect_x, false), "{j}");
                assert_eq!(keyboard(ctx, OTHER), (expect_x, false), "{j}");
                press_x(ctx, false);
                assert_eq!(keyboard(ctx, OTHER), (expect_x, false), "{j}");
                assert_eq!(key_state(ctx, OTHER), (false, false), "{j}");
                assert_eq!(keyboard(ctx, OTHER), (false, false), "{j}");
            }
        },
    );
}

/// Case 1: the thread peeked first (so it has a queue): GetKeyboardState misses the press
/// until GetKeyState has synced the thread's state.
#[test]
fn thread_with_queue_catches_the_press_at_get_key_state() {
    in_own_process(
        concat!(
            module_path!(),
            "::thread_with_queue_catches_the_press_at_get_key_state"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            crate::gil::first_thread();
            assert!(!PeekMessageA(
                on(ctx, OTHER),
                Ptr::new(MSGP),
                HWND::null(),
                0,
                0,
                1
            ));
            for j in 0..4 {
                press_x(ctx, true);
                assert_eq!(keyboard(ctx, OTHER), (false, false), "{j}");
                assert_eq!(key_state(ctx, OTHER), (true, false), "{j}");
                assert_eq!(keyboard(ctx, OTHER), (true, false), "{j}");
                press_x(ctx, false);
                assert_eq!(keyboard(ctx, OTHER), (true, false), "{j}");
                assert_eq!(key_state(ctx, OTHER), (false, false), "{j}");
                assert_eq!(keyboard(ctx, OTHER), (false, false), "{j}");
            }
        },
    );
}

/// Case 6: SetKeyboardState in the thread (C down) and in the main thread: each thread keeps
/// its own, and the thread's C stays down while X follows the desktop.
#[test]
fn set_keyboard_state_is_per_thread() {
    in_own_process(
        concat!(module_path!(), "::set_keyboard_state_is_per_thread"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            for j in 0..4 {
                set_keyboard(ctx, OTHER, true);
                press_x(ctx, true);
                set_keyboard(ctx, MAIN, true);
                assert_eq!(key_state(ctx, MAIN), (false, true), "{j}: main");
                assert_eq!(keyboard(ctx, OTHER), (false, true), "{j}");
                assert_eq!(key_state(ctx, OTHER), (true, true), "{j}");
                assert_eq!(keyboard(ctx, OTHER), (true, true), "{j}");
                press_x(ctx, false);
                set_keyboard(ctx, MAIN, false);
                assert_eq!(key_state(ctx, MAIN), (false, false), "{j}: main");
                assert_eq!(keyboard(ctx, OTHER), (true, true), "{j}");
                assert_eq!(key_state(ctx, OTHER), (false, true), "{j}");
                assert_eq!(keyboard(ctx, OTHER), (false, true), "{j}");
            }
        },
    );
}

/// A thread's key state goes when it ends: GetKeyboardState on a thread with no queue is all up.
#[test]
fn key_state_goes_with_the_thread() {
    in_own_process(
        concat!(module_path!(), "::key_state_goes_with_the_thread"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            set_keyboard(ctx, OTHER, true);
            assert_eq!(keyboard(ctx, OTHER), (false, true));
            thread_exited(OTHER);
            assert_eq!(keyboard(ctx, OTHER), (false, false));
        },
    );
}

/// ShowCursor on `thread` through Input (the main thread's when `thread` is MAIN).
fn show(input: &mut super::input::Input, thread: u32, on: bool) -> i32 {
    input.show_cursor(thread, thread == MAIN, if on { 1 } else { -1 })
}

/// show_cursor_thread: a queue (PeekMessage), joined to the main thread's input if `parent`,
/// then ShowCursor(FALSE) once (count 0) or ShowCursor(TRUE) `count` times; its last result.
fn show_cursor_thread(input: &mut super::input::Input, tid: u32, parent: bool, count: u32) -> i32 {
    input.thread_has_queue(tid);
    if parent {
        assert_eq!(
            input.attach_thread_input((tid, MAIN), true, tid, MAIN),
            Ok(())
        );
    }
    if count == 0 {
        show(input, tid, false)
    } else {
        (0..count)
            .map(|_| show(input, tid, true))
            .last()
            .unwrap_or(0)
    }
}

#[test]
fn show_cursor_counts_per_thread_input() {
    let mut input = super::input::Input::default();
    let input = &mut input;
    for (on, want) in [
        (true, 1),
        (true, 2),
        (false, 1),
        (false, 0),
        (false, -1),
        (false, -2),
    ] {
        assert_eq!(show(input, MAIN, on), want);
    }
    // Threads with inputs of their own.
    assert_eq!(show_cursor_thread(input, 2, false, 0), -1);
    assert_eq!(show(input, MAIN, false), -3);
    input.thread_exited(2);
    assert_eq!(show(input, MAIN, false), -4);
    assert_eq!(show_cursor_thread(input, 3, false, 1), 1);
    assert_eq!(show(input, MAIN, true), -3);
    input.thread_exited(3);
    assert_eq!(show(input, MAIN, true), -2);
    // Threads joined to the main thread's input: one count, and a thread's part leaves with it.
    assert_eq!(show_cursor_thread(input, 4, true, 0), -3);
    assert_eq!(show(input, MAIN, true), -2);
    input.thread_exited(4);
    assert_eq!(show(input, MAIN, false), -2);
    assert_eq!(show_cursor_thread(input, 5, true, 3), 1);
    assert_eq!(show(input, MAIN, true), 2);
    input.thread_exited(5);
    assert_eq!(show(input, MAIN, false), -2);
    assert_eq!(show(input, MAIN, true), -1);
    assert_eq!(show(input, MAIN, true), 0);
}

#[test]
fn attach_thread_input_errors_and_parting() {
    use super::thread_input::AttachError::*;
    let mut input = super::input::Input::default();
    let input = &mut input;
    // Thread 2 has no queue and isn't the caller.
    assert_eq!(
        input.attach_thread_input((2, MAIN), true, MAIN, MAIN),
        Err(NoQueue)
    );
    // The caller gets a queue; a thread with itself is access denied.
    assert_eq!(
        input.attach_thread_input((2, 2), true, 2, MAIN),
        Err(AccessDenied)
    );
    // Parting threads never joined.
    assert_eq!(
        input.attach_thread_input((2, MAIN), false, 2, MAIN),
        Err(InvalidParameter)
    );
    assert_eq!(show(input, 2, false), -1);
    assert_eq!(input.attach_thread_input((2, MAIN), true, 2, MAIN), Ok(()));
    assert_eq!(show(input, MAIN, false), -2);
    // Parted: thread 2 takes its own count (-1) along.
    assert_eq!(input.attach_thread_input((2, MAIN), false, 2, MAIN), Ok(()));
    assert_eq!(show(input, MAIN, true), 0);
    assert_eq!(show(input, 2, true), 0);
}

/// Joining clears the joined input's key state (Wine: assign_thread_input), and the joined
/// threads then share one.
#[test]
fn attach_thread_input_shares_and_clears_key_state() {
    let mut input = super::input::Input::default();
    let input = &mut input;
    let mut keys = [0u8; 256];
    keys[C as usize] = 0x80;
    input.set_thread_keys(2, keys);
    input.set_thread_keys(3, keys);
    assert_eq!(input.thread_keys(2)[C as usize], 0x80);
    assert_eq!(input.attach_thread_input((2, 3), true, 2, MAIN), Ok(()));
    assert_eq!(input.thread_keys(2)[C as usize], 0);
    input.set_thread_keys(3, keys);
    assert_eq!(input.thread_keys(2)[C as usize], 0x80);
}

/// Wine user32/tests/input.c test_AttachThreadInput "thread input attachments are refcounted"
/// (4931-4962): the thread joins the main thread to itself once, the main thread joins them
/// twice each way, and five partings in either order all succeed; only the last parts them.
/// One more parting has nothing left (Wine detach_thread_input: ERROR_INVALID_PARAMETER).
#[test]
fn attach_thread_input_is_counted() {
    use super::thread_input::AttachError::*;
    let mut input = super::input::Input::default();
    let input = &mut input;
    let mut c_down = [0u8; 256];
    c_down[C as usize] = 0x80;
    input.thread_has_queue(OTHER);
    assert_eq!(show(input, OTHER, false), -1);
    assert_eq!(
        input.attach_thread_input((MAIN, OTHER), true, OTHER, MAIN),
        Ok(())
    );
    for threads in [(MAIN, OTHER), (MAIN, OTHER), (OTHER, MAIN), (OTHER, MAIN)] {
        assert_eq!(input.attach_thread_input(threads, true, MAIN, MAIN), Ok(()));
    }
    input.set_thread_keys(OTHER, c_down);
    assert_eq!(input.main_keys_and_inputs(), (c_down, 0));
    let mut count = -1;
    for threads in [(MAIN, OTHER), (OTHER, MAIN), (OTHER, MAIN), (OTHER, MAIN)] {
        assert_eq!(
            input.attach_thread_input(threads, false, MAIN, MAIN),
            Ok(())
        );
        // Still one input: one key state, one cursor count, no new input made.
        assert_eq!(input.thread_keys(OTHER)[C as usize], 0x80);
        assert_eq!(input.main_keys_and_inputs(), (c_down, 0));
        count -= 1;
        assert_eq!(show(input, MAIN, false), count);
        count += 1;
        assert_eq!(show(input, OTHER, true), count);
    }
    assert_eq!(
        input.attach_thread_input((OTHER, MAIN), false, MAIN, MAIN),
        Ok(())
    );
    // Parted: the thread has an input of its own (fresh keys) with its queue's count.
    assert_eq!(input.thread_keys(OTHER)[C as usize], 0);
    assert_eq!(input.main_keys_and_inputs(), (c_down, 1));
    // The main thread's queue took -4 while joined, the thread's -1 then +4.
    assert_eq!(show(input, MAIN, true), -3);
    assert_eq!(show(input, OTHER, true), 4);
    assert_eq!(
        input.attach_thread_input((OTHER, MAIN), false, MAIN, MAIN),
        Err(InvalidParameter)
    );
    assert_eq!(input.main_keys_and_inputs(), (c_down, 1));
}
