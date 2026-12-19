//! Sent messages that end without a normal reply (issue 2213, review round 1): a send that
//! times out while the receiver runs it, sends pending for a window that is destroyed, and
//! SMTO_ABORTIFHUNG against a thread that never pumped. Expected values: Wine's user32 tests
//! msg.c test_SendMessageTimeout (13552-13564: timed out during processing, the message still
//! ran) and Wine's server/queue.c (queue_cleanup_window 2844-2860 removes a destroyed window's
//! sent messages; free_message 989-1000 answers each sender 0 with STATUS_ACCESS_DENIED, which
//! store_message_result 968-976 turns into the callback's result for SendMessageCallback;
//! create_msg_queue 306 starts the hung clock; is_queue_hung 1272-1276, 5 s).

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU32, Ordering},
};

use runtime::Context;

use super::tests_sendmessage::{
    entries, install, join, log, main_context, spawn, wait_for, wait_hwnd, watchdog, window,
};
use crate::{
    Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, in_own_process},
    user32::*,
};

const WM_USER: u32 = 0x0400;
const QS_SENDMESSAGE: u32 = 0x0040;
const PM_REMOVE: u32 = 1;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_TIMEOUT: u32 = 1460;
const MSGP: u32 = 0x1_0800;
const RES: u32 = 0x1_0a00;
const MAIN: u32 = 1;
const WORKER: u32 = 2;

/// This thread pumps (PeekMessage, which runs sent messages) until `done`.
fn pump_until(ctx: &mut Context, done: &AtomicBool) {
    for _ in 0..4000 {
        PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE);
        if done.load(Ordering::SeqCst) {
            return;
        }
        crate::kernel32::Sleep(ctx, 5);
    }
    panic!("the other thread never got there");
}

/// msg.c 13552-13564: the procedure takes 200 ms, the send's timeout is 100 ms: the send fails
/// (0, ERROR_TIMEOUT) "but still get[s] the message": the procedure ran once, to the end.
#[test]
fn timeout_while_running_still_runs() {
    in_own_process(
        concat!(module_path!(), "::timeout_while_running_still_runs"),
        || {
            watchdog(120);
            crate::gil::first_thread();
            let mut ctx = main_context();
            let ctx = &mut ctx;
            let log = log();
            let finished = Arc::new(AtomicBool::new(false));
            let f = finished.clone();
            install(&log, move |ctx, _, _| {
                crate::kernel32::Sleep(ctx, 200);
                f.store(true, Ordering::SeqCst);
                5
            });
            let w = window(ctx);
            let done = Arc::new(AtomicBool::new(false));
            let outcome = Arc::new(Mutex::new([0u32; 2]));
            let o = outcome.clone();
            let t = spawn(WORKER, &done, move |ctx| {
                let r = SendMessageTimeoutA(ctx, HWND::from_raw(w), WM_USER, 0, 0, 0, 100, RES);
                *o.lock().unwrap() = [r, crate::kernel32::last_error()];
            });
            pump_until(ctx, &done);
            join(t);
            assert_eq!(*outcome.lock().unwrap(), [0, ERROR_TIMEOUT]);
            assert!(finished.load(Ordering::SeqCst));
            assert_eq!(entries(&log), vec![[MAIN, WM_USER, 0, ISMEX_SEND]]);
            assert!(!super::sent::waiting(MAIN));
        },
    );
}

/// The worker's window is destroyed with three messages from the main thread waiting for it:
/// a notify, a SendMessageCallback and a SendMessage. None runs, on the destroyed window or on
/// a new window that gets the same handle; the sender's SendMessage returns 0 with
/// ERROR_ACCESS_DENIED, its callback runs with result 0, and the worker's QS_SENDMESSAGE bits
/// are clear (server/queue.c queue_cleanup_window -> remove_queue_message -> free_message).
#[test]
fn destroying_a_window_fails_its_pending_sends() {
    in_own_process(
        concat!(
            module_path!(),
            "::destroying_a_window_fails_its_pending_sends"
        ),
        || {
            watchdog(120);
            crate::gil::first_thread();
            let mut ctx = main_context();
            let ctx = &mut ctx;
            // The callback (SENDASYNCPROC: hwnd, msg, data, result) on this thread.
            let callbacks = Arc::new(Mutex::new(Vec::<[u32; 5]>::new()));
            let cb = callbacks.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
                    cb.lock()
                        .unwrap()
                        .push([ctx.thread_id, a[0], a[1], a[2], a[3]]);
                }))
            });
            let log = log();
            let hwnd = Arc::new(AtomicU32::new(0));
            let reused = Arc::new(AtomicU32::new(0));
            let status = Arc::new(AtomicU32::new(u32::MAX));
            let done = Arc::new(AtomicBool::new(false));
            let (h, wl, re, st) = (hwnd.clone(), log.clone(), reused.clone(), status.clone());
            let t = spawn(WORKER, &done, move |ctx| {
                install(&wl, |_, _, _| 1);
                let w = window(ctx);
                h.store(w, Ordering::SeqCst);
                // (Sleep runs no sent message.)
                for _ in 0..4000 {
                    if super::sent::queued_for(WORKER) == 3 {
                        break;
                    }
                    crate::kernel32::Sleep(ctx, 5);
                }
                assert_eq!(super::sent::queued_for(WORKER), 3);
                assert!(DestroyWindow(ctx, HWND::from_raw(w)));
                st.store(GetQueueStatus(ctx, QS_SENDMESSAGE), Ordering::SeqCst);
                // A new window with the destroyed one's handle (handles wrap): nothing of the
                // old window's reaches it.
                super::state().windows.borrow_mut().next_hwnd = w.wrapping_sub(4);
                re.store(window(ctx), Ordering::SeqCst);
                for _ in 0..20 {
                    PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE);
                    crate::kernel32::Sleep(ctx, 5);
                }
            });
            let w = wait_hwnd(ctx, &hwnd);
            let h = HWND::from_raw(w);
            assert!(SendNotifyMessageA(ctx, h, WM_USER + 1, 0, 0));
            assert!(SendMessageCallbackA(
                ctx,
                h,
                WM_USER + 2,
                0,
                0,
                CALLBACK_4,
                0x77
            ));
            ctx.memory.write::<u32>(RES, 0xdead);
            let r = SendMessageTimeoutA(ctx, h, WM_USER + 3, 0, 0, 0, 0, RES);
            assert_eq!((r, crate::kernel32::last_error()), (0, ERROR_ACCESS_DENIED));
            for _ in 0..200 {
                PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE);
                if !callbacks.lock().unwrap().is_empty() {
                    break;
                }
                crate::kernel32::Sleep(ctx, 5);
            }
            wait_for(ctx, &done);
            join(t);
            assert_eq!(reused.load(Ordering::SeqCst), w, "the handle wasn't reused");
            assert!(entries(&log).is_empty(), "{:x?}", entries(&log));
            assert_eq!(
                *callbacks.lock().unwrap(),
                vec![[MAIN, w, WM_USER + 2, 0x77, 0]]
            );
            assert_eq!(status.load(Ordering::SeqCst), 0);
        },
    );
}

/// A thread that made its window and never looked at its messages is hung once a sent message
/// has waited 5 s from its queue's creation: SendMessageTimeout(SMTO_ABORTIFHUNG) fails at
/// once (0, ERROR_TIMEOUT), and that message never runs (server/queue.c create_msg_queue sets
/// access_time; send_message refuses with is_queue_hung before queueing).
#[test]
fn abort_if_hung_for_a_thread_that_never_pumped() {
    in_own_process(
        concat!(
            module_path!(),
            "::abort_if_hung_for_a_thread_that_never_pumped"
        ),
        || {
            watchdog(120);
            crate::gil::first_thread();
            let mut ctx = main_context();
            let ctx = &mut ctx;
            let log = log();
            let hwnd = Arc::new(AtomicU32::new(0));
            let go = Arc::new(AtomicBool::new(false));
            let done = Arc::new(AtomicBool::new(false));
            let (h, wl, g) = (hwnd.clone(), log.clone(), go.clone());
            let t = spawn(WORKER, &done, move |ctx| {
                install(&wl, |_, _, _| 1);
                h.store(window(ctx), Ordering::SeqCst);
                // No look at its messages until told (Sleep runs no sent message).
                wait_for(ctx, &g);
                for _ in 0..20 {
                    PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE);
                    crate::kernel32::Sleep(ctx, 5);
                }
            });
            let w = HWND::from_raw(wait_hwnd(ctx, &hwnd));
            assert!(SendNotifyMessageA(ctx, w, WM_USER + 1, 0, 0));
            for _ in 0..55 {
                crate::kernel32::Sleep(ctx, 100);
            }
            let r = SendMessageTimeoutA(ctx, w, WM_USER + 2, 0, 0, SMTO_ABORTIFHUNG, 0, RES);
            assert_eq!((r, crate::kernel32::last_error()), (0, ERROR_TIMEOUT));
            go.store(true, Ordering::SeqCst);
            wait_for(ctx, &done);
            join(t);
            assert_eq!(entries(&log), vec![[WORKER, WM_USER + 1, 0, ISMEX_NOTIFY]]);
        },
    );
}

/// A thread that waits in MsgWaitForMultipleObjects (for posted messages only, so it runs no
/// sent message) counts as looking at its queue: it isn't hung after 5 s, so
/// SendMessageTimeout(SMTO_ABORTIFHUNG) waits and gets the reply once the thread pumps
/// (server/queue.c set_queue_mask 3108 sets access_time; is_queue_hung 1272-1276).
#[test]
fn msg_wait_keeps_a_thread_from_being_hung() {
    const QS_POSTMESSAGE: u32 = 0x0008;
    in_own_process(
        concat!(module_path!(), "::msg_wait_keeps_a_thread_from_being_hung"),
        || {
            watchdog(120);
            crate::gil::first_thread();
            let mut ctx = main_context();
            let ctx = &mut ctx;
            let log = log();
            let hwnd = Arc::new(AtomicU32::new(0));
            let stop = Arc::new(AtomicBool::new(false));
            let done = Arc::new(AtomicBool::new(false));
            let (h, wl, st) = (hwnd.clone(), log.clone(), stop.clone());
            let t = spawn(WORKER, &done, move |ctx| {
                install(&wl, |_, _, _| 6);
                h.store(window(ctx), Ordering::SeqCst);
                // 6.5 s of waits that end only for posted messages, then it pumps.
                for _ in 0..65 {
                    MsgWaitForMultipleObjects(ctx, 0, Ptr::new(0), false, 100, QS_POSTMESSAGE);
                }
                while !st.load(Ordering::SeqCst) {
                    PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE);
                    crate::kernel32::Sleep(ctx, 5);
                }
            });
            let w = HWND::from_raw(wait_hwnd(ctx, &hwnd));
            assert!(SendNotifyMessageA(ctx, w, WM_USER + 1, 0, 0));
            for _ in 0..55 {
                crate::kernel32::Sleep(ctx, 100);
            }
            ctx.memory.write::<u32>(RES, 0xdead);
            let r = SendMessageTimeoutA(ctx, w, WM_USER + 2, 0, 0, SMTO_ABORTIFHUNG, 0, RES);
            assert_eq!((r, ctx.memory.read::<u32>(RES)), (1, 6));
            stop.store(true, Ordering::SeqCst);
            wait_for(ctx, &done);
            join(t);
            assert_eq!(
                entries(&log),
                vec![
                    [WORKER, WM_USER + 1, 0, ISMEX_NOTIFY],
                    [WORKER, WM_USER + 2, 0, ISMEX_SEND]
                ]
            );
        },
    );
}
