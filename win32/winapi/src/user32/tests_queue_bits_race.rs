//! GetQueueStatus against a thread that sends or posts at the same moment: the changed bits are
//! read and cleared in one step, so the first look that finds a message waiting also says that it
//! is new. (Read first and cleared later, a message arriving in between lost its changed bit.)

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, Ordering},
};

use runtime::Context;

use super::tests_sendmessage::{
    install, join, log, main_context, spawn, wait_hwnd, watchdog, window,
};
use crate::{Ptr, test_util::in_own_process, user32::*};

const WM_USER: u32 = 0x0400;
const QS_POSTMESSAGE: u32 = 0x0008;
const QS_SENDMESSAGE: u32 = 0x0040;
const PM_REMOVE: u32 = 1;
const MSGP: u32 = 0x1_0800;
const WORKER: u32 = 2;
const ROUNDS: u32 = 20_000;

/// Looks at the queue until a message of kind `qs` waits, asserts that it is reported as new,
/// takes it and counts it in `taken`; `ROUNDS` times.
fn look_and_take(ctx: &mut Context, qs: u32, taken: &AtomicU32) {
    for round in 0..ROUNDS {
        let mut looks = 0u32;
        let status = loop {
            let status = GetQueueStatus(ctx, qs);
            if status >> 16 != 0 {
                break status;
            }
            looks = looks.wrapping_add(1);
            if looks.is_multiple_of(256) {
                crate::kernel32::Sleep(ctx, 0); // (threads that take turns)
            }
        };
        assert_eq!(
            status,
            (qs << 16) | qs,
            "round {round}, after {looks} looks"
        );
        PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE);
        taken.store(round.saturating_add(1), Ordering::SeqCst);
    }
}

/// Calls `send` once the one before was taken; `ROUNDS` times, or until the reader is gone.
fn send_each(
    ctx: &mut Context,
    taken: &AtomicU32,
    gone: &AtomicBool,
    send: fn(&mut Context, HWND) -> bool,
    to: u32,
) {
    for round in 0..ROUNDS {
        let mut looks = 0u32;
        while taken.load(Ordering::SeqCst) < round {
            if gone.load(Ordering::SeqCst) {
                return;
            }
            looks = looks.wrapping_add(1);
            if looks.is_multiple_of(256) {
                crate::kernel32::Sleep(ctx, 0);
            }
        }
        assert!(send(ctx, HWND::from_raw(to)));
    }
}

/// Sets its flag when it is dropped, also by a failed assertion.
struct Gone(Arc<AtomicBool>);
impl Drop for Gone {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[test]
fn a_sent_message_is_new_at_the_first_look() {
    in_own_process(
        concat!(module_path!(), "::a_sent_message_is_new_at_the_first_look"),
        || {
            watchdog(600);
            crate::gil::first_thread();
            let mut ctx = main_context();
            let hwnd = Arc::new(AtomicU32::new(0));
            let taken = Arc::new(AtomicU32::new(0));
            let gone = Arc::new(AtomicBool::new(false));
            let done = Arc::new(AtomicBool::new(false));
            let (h, tk, g) = (hwnd.clone(), taken.clone(), gone.clone());
            let t = spawn(WORKER, &done, move |ctx| {
                let _gone = Gone(g);
                install(&log(), |_, _, _| 0);
                h.store(window(ctx), Ordering::SeqCst);
                look_and_take(ctx, QS_SENDMESSAGE, &tk);
            });
            let w = wait_hwnd(&mut ctx, &hwnd);
            let send = |ctx: &mut Context, h| SendNotifyMessageA(ctx, h, WM_USER, 0, 0);
            send_each(&mut ctx, &taken, &gone, send, w);
            join(t);
            assert_eq!(taken.load(Ordering::SeqCst), ROUNDS);
        },
    );
}

#[test]
fn a_posted_message_is_new_at_the_first_look() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_posted_message_is_new_at_the_first_look"
        ),
        || {
            watchdog(600);
            crate::gil::first_thread();
            let mut ctx = main_context();
            install(&log(), |_, _, _| 0);
            let w = window(&mut ctx);
            while PeekMessageA(&mut ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE) {}
            GetQueueStatus(&mut ctx, QS_POSTMESSAGE);
            let taken = Arc::new(AtomicU32::new(0));
            let gone = Arc::new(AtomicBool::new(false));
            let done = Arc::new(AtomicBool::new(false));
            let (tk, g) = (taken.clone(), gone.clone());
            let t = spawn(WORKER, &done, move |ctx| {
                let send = |ctx: &mut Context, h| PostMessageA(ctx, h, WM_USER, 0, 0);
                send_each(ctx, &tk, &g, send, w);
            });
            {
                let _gone = Gone(gone);
                look_and_take(&mut ctx, QS_POSTMESSAGE, &taken);
            }
            join(t);
        },
    );
}
