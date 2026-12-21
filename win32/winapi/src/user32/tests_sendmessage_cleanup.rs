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
///
/// Here the procedure runs until the send has come back, instead of for 200 ms: a loaded
/// machine that didn't run the sender during the 200 ms found the reply there when it did, and
/// the send succeeded (issue 2569). Nor can a loaded machine be relied on to take the message
/// within the 100 ms: a send that timed out still queued (it never runs:
/// send_message_timeout_times_out) is sent again. A send that never timed out fails the
/// procedure's 60 s hang guard, and a message never taken the sender's.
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
            let returned = Arc::new(AtomicBool::new(false));
            let started = Arc::new(AtomicBool::new(false));
            let (f, r, s) = (finished.clone(), returned.clone(), started.clone());
            install(&log, move |_, _, _| {
                s.store(true, Ordering::SeqCst);
                // The turn is handed over meanwhile, so the sender runs.
                let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
                crate::gil::blocking(|| {
                    while !r.load(Ordering::SeqCst) {
                        assert!(
                            std::time::Instant::now() < end,
                            "the send didn't time out in 60 s"
                        );
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                });
                f.store(true, Ordering::SeqCst);
                5
            });
            let w = window(ctx);
            let done = Arc::new(AtomicBool::new(false));
            let outcome = Arc::new(Mutex::new([0u32; 2]));
            let o = outcome.clone();
            let t = spawn(WORKER, &done, move |ctx| {
                let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
                loop {
                    let r = SendMessageTimeoutA(ctx, HWND::from_raw(w), WM_USER, 0, 0, 0, 100, RES);
                    if started.load(Ordering::SeqCst) {
                        *o.lock().unwrap() = [r, crate::kernel32::last_error()];
                        break;
                    }
                    assert!(
                        std::time::Instant::now() < end,
                        "the main thread didn't take a send in 60 s"
                    );
                }
                returned.store(true, Ordering::SeqCst);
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

/// Main's SendMessageTimeout (30 s) to the worker's window, after the worker's thread ended
/// (`end`): it must return 0 with ERROR_ACCESS_DENIED at once, woken by the end itself, not by
/// timing out. The worker stays blocked until main's send has returned, so nothing but the
/// thread's end can answer or wake it. The procedure ran only if `inside_procedure`.
fn send_to_a_receiver_that_ends(name: &str, inside_procedure: bool) {
    in_own_process(name, move || {
        watchdog(120);
        crate::gil::first_thread();
        let mut ctx = main_context();
        let ctx = &mut ctx;
        let log = log();
        let hwnd = Arc::new(AtomicU32::new(0));
        let ended = Arc::new(AtomicBool::new(false));
        let returned = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let (h, wl, e, r) = (hwnd.clone(), log.clone(), ended.clone(), returned.clone());
        let t = spawn(WORKER, &done, move |ctx| {
            // Blocks (turn handed over, no signal) until main's send has returned.
            let hold = |r: &AtomicBool| {
                crate::gil::blocking(|| {
                    while !r.load(Ordering::SeqCst) {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                })
            };
            let (e2, r2) = (e.clone(), r.clone());
            install(&wl, move |ctx, _, _| {
                // ExitThread inside the procedure (kernel32 end_thread): windows, then queue;
                // the procedure never returns while the sender waits.
                crate::user32::thread_ended(ctx, WORKER);
                crate::user32::thread_exited(WORKER);
                e2.store(true, Ordering::SeqCst);
                hold(&r2);
                1
            });
            h.store(window(ctx), Ordering::SeqCst);
            if inside_procedure {
                for _ in 0..4000 {
                    PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE);
                    if e.load(Ordering::SeqCst) {
                        return;
                    }
                    crate::kernel32::Sleep(ctx, 5);
                }
                panic!("the sent message never arrived");
            } else {
                // TerminateThread (kernel32 terminate_other): only the queue goes, the
                // window outlives the thread, and the message was never taken.
                super::tests_sendmessage::wait_for_sent(ctx);
                crate::user32::thread_exited(WORKER);
                e.store(true, Ordering::SeqCst);
                hold(&r);
            }
        });
        let w = HWND::from_raw(wait_hwnd(ctx, &hwnd));
        // The send's own timeout (90 s) is past the hang guard below (60 s) and short of the
        // watchdog (120 s), so a sender the thread's end didn't wake fails the guard, and a
        // loaded machine slow to run the thread doesn't (issue 2569).
        let start = std::time::Instant::now();
        let res = SendMessageTimeoutA(ctx, w, WM_USER, 0, 0, 0, 90_000, RES);
        let err = crate::kernel32::last_error();
        let took = start.elapsed();
        returned.store(true, Ordering::SeqCst);
        wait_for(ctx, &done);
        join(t);
        assert!(ended.load(Ordering::SeqCst));
        assert_eq!(
            (res, err),
            (0, ERROR_ACCESS_DENIED),
            "the ended thread's send"
        );
        assert!(
            took < std::time::Duration::from_secs(60),
            "the sender wasn't woken when the thread ended (returned after {took:?})"
        );
        assert!(
            !super::sent::waiting(WORKER),
            "still queued for the ended thread"
        );
        let ran = if inside_procedure {
            vec![[WORKER, WM_USER, 0, ISMEX_SEND]]
        } else {
            vec![]
        };
        assert_eq!(entries(&log), ran);
    });
}

/// The receiver ends (ExitThread) inside the procedure for a message another thread sent it:
/// the sender's SendMessage fails at once, 0 with ERROR_ACCESS_DENIED. Wine: server/queue.c
/// msg_queue_destroy 1302 -> cleanup_results 1268-1269 replies to the message being received with
/// STATUS_ACCESS_DENIED (reply_message -> store_message_result 979-981 sets the sender's
/// QS_SMRESULT, waking it); win32u message.c retrieve_reply 3850-3851 makes that
/// ERROR_ACCESS_DENIED and FALSE. Destroying its windows leaves a message being run alone
/// (queue_cleanup_window), so this is the thread's end alone (sent.rs receiver_gone).
#[test]
fn receiver_ending_inside_the_procedure_fails_the_send() {
    send_to_a_receiver_that_ends(
        concat!(
            module_path!(),
            "::receiver_ending_inside_the_procedure_fails_the_send"
        ),
        true,
    );
}

/// The receiver is terminated (TerminateThread) with a sent message it hasn't taken, its window
/// left behind: the sender fails at once, 0 with ERROR_ACCESS_DENIED, and the message never
/// runs. Wine: server/queue.c msg_queue_destroy 1303 -> empty_msg_list 1240-1249 -> free_message
/// 989-998 stores STATUS_ACCESS_DENIED (store_message_result 979-981 wakes the sender);
/// win32u message.c retrieve_reply 3850-3851.
#[test]
fn receiver_terminated_with_a_queued_send_fails_it() {
    send_to_a_receiver_that_ends(
        concat!(
            module_path!(),
            "::receiver_terminated_with_a_queued_send_fails_it"
        ),
        false,
    );
}

/// Main's SendMessageCallback to the worker's window, then the worker's thread ends (`end`, as
/// in send_to_a_receiver_that_ends) without replying: the callback still runs on main, once,
/// with result 0. The worker stays blocked until main has seen it, so only the thread's end can
/// answer it.
fn callback_to_a_receiver_that_ends(name: &str, inside_procedure: bool) {
    in_own_process(name, move || {
        watchdog(120);
        crate::gil::first_thread();
        let mut ctx = main_context();
        let ctx = &mut ctx;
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
        let ended = Arc::new(AtomicBool::new(false));
        let seen = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let (h, wl, e, sn) = (hwnd.clone(), log.clone(), ended.clone(), seen.clone());
        let t = spawn(WORKER, &done, move |ctx| {
            let hold = |r: &AtomicBool| {
                crate::gil::blocking(|| {
                    while !r.load(Ordering::SeqCst) {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                })
            };
            let (e2, s2) = (e.clone(), sn.clone());
            install(&wl, move |ctx, _, _| {
                crate::user32::thread_ended(ctx, WORKER);
                crate::user32::thread_exited(WORKER);
                e2.store(true, Ordering::SeqCst);
                hold(&s2);
                1
            });
            h.store(window(ctx), Ordering::SeqCst);
            if inside_procedure {
                for _ in 0..4000 {
                    PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE);
                    if e.load(Ordering::SeqCst) {
                        return;
                    }
                    crate::kernel32::Sleep(ctx, 5);
                }
                panic!("the sent message never arrived");
            } else {
                super::tests_sendmessage::wait_for_sent(ctx);
                crate::user32::thread_exited(WORKER);
                e.store(true, Ordering::SeqCst);
                hold(&sn);
            }
        });
        let w = wait_hwnd(ctx, &hwnd);
        assert!(SendMessageCallbackA(
            ctx,
            HWND::from_raw(w),
            WM_USER,
            0,
            0,
            CALLBACK_4,
            0x55
        ));
        for _ in 0..2000 {
            PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE);
            if !callbacks.lock().unwrap().is_empty() {
                break;
            }
            crate::kernel32::Sleep(ctx, 5);
        }
        seen.store(true, Ordering::SeqCst);
        wait_for(ctx, &done);
        join(t);
        // (The procedure's late return, inside_procedure, answers nobody.)
        for _ in 0..10 {
            PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE);
        }
        assert!(ended.load(Ordering::SeqCst));
        assert_eq!(
            *callbacks.lock().unwrap(),
            vec![[MAIN, w, WM_USER, 0x55, 0]],
            "the callback of a SendMessageCallback to an ended thread"
        );
        let ran = if inside_procedure {
            vec![[WORKER, WM_USER, 0, ISMEX_CALLBACK]]
        } else {
            vec![]
        };
        assert_eq!(entries(&log), ran);
    });
}

/// SendMessageCallback to a thread that ends (ExitThread) inside the procedure: the callback
/// runs on the sender with result 0. Wine: server/queue.c msg_queue_destroy -> cleanup_results
/// -> reply_message(STATUS_ACCESS_DENIED) -> store_message_result 968-976 queues the callback.
#[test]
fn callback_to_a_receiver_ending_inside_the_procedure() {
    callback_to_a_receiver_that_ends(
        concat!(
            module_path!(),
            "::callback_to_a_receiver_ending_inside_the_procedure"
        ),
        true,
    );
}

/// SendMessageCallback to a thread terminated before it took the message (its window left
/// behind): the callback runs on the sender with result 0. Wine: server/queue.c
/// msg_queue_destroy -> empty_msg_list -> free_message 989-998 -> store_message_result.
#[test]
fn callback_to_a_terminated_receiver() {
    callback_to_a_receiver_that_ends(
        concat!(module_path!(), "::callback_to_a_terminated_receiver"),
        false,
    );
}

/// d3d8/d3d9 device.c test_wndproc: the main thread has the focus and waits
/// (WaitForSingleObject, which runs no sent message) for a thread that makes a window and
/// calls SetForegroundWindow on it. That thread must not wait on the main thread: Wine's focus
/// is per thread input (server/queue.c set_focus_window 3846), so its WM_KILLFOCUS (win32u
/// input.c set_focus_window 2095) never goes to the main thread's window from there.
#[test]
fn other_thread_set_foreground_doesnt_wait_for_the_old_focus_thread() {
    in_own_process(
        concat!(
            module_path!(),
            "::other_thread_set_foreground_doesnt_wait_for_the_old_focus_thread"
        ),
        || {
            watchdog(120);
            crate::gil::first_thread();
            let mut ctx = main_context();
            let ctx = &mut ctx;
            let log = log();
            install(&log, |_, _, _| 0);
            let mine = HWND::from_raw(window(ctx));
            SetFocus(ctx, mine);
            assert_eq!(GetFocus(ctx), mine);
            let done = Arc::new(AtomicBool::new(false));
            let fg = Arc::new(AtomicU32::new(0));
            let theirs = Arc::new(AtomicU32::new(0));
            let (wl, f, th) = (log.clone(), fg.clone(), theirs.clone());
            let t = spawn(WORKER, &done, move |ctx| {
                install(&wl, |_, _, _| 0);
                let w = HWND::from_raw(window(ctx));
                th.store(w.to_raw(), Ordering::SeqCst);
                f.store(SetForegroundWindow(ctx, w) as u32, Ordering::SeqCst);
            });
            // No pumping here: Sleep runs no sent message.
            wait_for(ctx, &done);
            join(t);
            assert_eq!(fg.load(Ordering::SeqCst), 1);
            // The focus moved from this thread's window to theirs: the path whose WM_KILLFOCUS
            // to this thread's window would have waited on this thread was taken.
            assert_eq!(
                super::wnd::focus_window(),
                theirs.load(Ordering::SeqCst),
                "the other thread's window didn't take the focus"
            );
            assert!(
                !super::sent::waiting(MAIN),
                "a send to the main thread is pending"
            );
        },
    );
}

/// SendNotifyMessage(HWND_BROADCAST) returns at once although a top-level window's thread
/// doesn't pump: this thread's window runs it now, the other thread's has it queued and runs it
/// when that thread looks (review round 2, finding 1). Wine: dlls/win32u/message.c
/// broadcast_message sends MSG_NOTIFY per top-level window (send_notify_message), and
/// send_inter_thread_message doesn't wait for a notify.
#[test]
fn broadcast_notify_doesnt_wait_for_a_thread_that_doesnt_pump() {
    in_own_process(
        concat!(
            module_path!(),
            "::broadcast_notify_doesnt_wait_for_a_thread_that_doesnt_pump"
        ),
        || {
            watchdog(120);
            crate::gil::first_thread();
            let mut ctx = main_context();
            let ctx = &mut ctx;
            const MSG: u32 = 0xc0de; // a registered message's range: broadcast
            let log = log();
            install(&log, |_, _, _| 0);
            let _mine = window(ctx);
            let wlog = super::tests_sendmessage::log();
            let hwnd = Arc::new(AtomicU32::new(0));
            let go = Arc::new(AtomicBool::new(false));
            let done = Arc::new(AtomicBool::new(false));
            let (h, wl, g) = (hwnd.clone(), wlog.clone(), go.clone());
            let t = spawn(WORKER, &done, move |ctx| {
                install(&wl, |_, _, _| 0);
                h.store(window(ctx), Ordering::SeqCst);
                // Not pumping (turn handed over) until main's broadcast has returned.
                crate::gil::blocking(|| {
                    while !g.load(Ordering::SeqCst) {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                });
                for _ in 0..2000 {
                    PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE);
                    if !entries(&wl).is_empty() {
                        break;
                    }
                    crate::kernel32::Sleep(ctx, 5);
                }
            });
            wait_hwnd(ctx, &hwnd);
            assert!(SendNotifyMessageA(ctx, HWND::from_raw(0xffff), MSG, 3, 0));
            assert_eq!(entries(&log), vec![[MAIN, MSG, 3, ISMEX_NOSEND]]);
            assert!(
                super::sent::waiting(WORKER),
                "nothing queued for the worker's window"
            );
            go.store(true, Ordering::SeqCst);
            wait_for(ctx, &done);
            join(t);
            assert_eq!(entries(&wlog), vec![[WORKER, MSG, 3, ISMEX_NOTIFY]]);
        },
    );
}

/// DestroyWindow of another thread's window fails at once, FALSE with ERROR_ACCESS_DENIED, and
/// the window stays, while its thread doesn't pump (review round 2, finding 3). Wine:
/// dlls/win32u/window.c NtUserDestroyWindow 5576 (is_current_thread_window).
#[test]
fn destroy_window_of_another_threads_window_is_refused() {
    in_own_process(
        concat!(
            module_path!(),
            "::destroy_window_of_another_threads_window_is_refused"
        ),
        || {
            watchdog(120);
            crate::gil::first_thread();
            let mut ctx = main_context();
            let ctx = &mut ctx;
            let log = log();
            install(&log, |_, _, _| 0);
            let mine = window(ctx);
            let got = Arc::new(Mutex::new((true, 0u32)));
            let done = Arc::new(AtomicBool::new(false));
            let g = got.clone();
            let t = spawn(WORKER, &done, move |ctx| {
                crate::kernel32::set_last_error(0xdead);
                let r = DestroyWindow(ctx, HWND::from_raw(mine));
                *g.lock().unwrap() = (r, crate::kernel32::last_error());
            });
            // No pumping here: Sleep runs no sent message.
            wait_for(ctx, &done);
            join(t);
            assert_eq!(*got.lock().unwrap(), (false, ERROR_ACCESS_DENIED));
            assert!(super::wnd::is_window(mine), "the window was destroyed");
            assert!(
                !super::sent::waiting(MAIN),
                "a send to the main thread is pending"
            );
        },
    );
}

/// The main thread pumping GetMessage (posted messages only, for over 5 s) isn't hung: a
/// worker's SendMessageTimeout(SMTO_ABORTIFHUNG) to its window, with another send already
/// waiting there, is queued and answered, not failed at once (review round 2, finding 4).
/// Wine: server/queue.c get_message sets the queue's access_time on every call; is_queue_hung.
#[test]
fn main_get_message_keeps_it_from_being_hung() {
    in_own_process(
        concat!(
            module_path!(),
            "::main_get_message_keeps_it_from_being_hung"
        ),
        || {
            watchdog(120);
            crate::gil::first_thread();
            let mut ctx = main_context();
            let ctx = &mut ctx;
            let log = log();
            install(&log, |_, _, _| 7);
            let mine = window(ctx);
            let go = Arc::new(AtomicBool::new(false));
            let queued = Arc::new(AtomicBool::new(false));
            let got = Arc::new(Mutex::new((0u32, 0u32, 0u32)));
            let done = Arc::new(AtomicBool::new(false));
            let (g, q, gt) = (go.clone(), queued.clone(), got.clone());
            let t = spawn(WORKER, &done, move |ctx| {
                crate::gil::blocking(|| {
                    while !g.load(Ordering::SeqCst) {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                });
                let h = HWND::from_raw(mine);
                assert!(SendNotifyMessageA(ctx, h, WM_USER + 1, 0, 0));
                q.store(true, Ordering::SeqCst);
                // (Still this thread's turn: main hasn't looked since.)
                ctx.memory.write::<u32>(RES, 0xdead);
                crate::kernel32::set_last_error(0);
                let r = SendMessageTimeoutA(
                    ctx,
                    h,
                    WM_USER + 2,
                    0,
                    0,
                    super::sent::SMTO_ABORTIFHUNG,
                    0,
                    RES,
                );
                *gt.lock().unwrap() = (
                    r,
                    crate::kernel32::last_error(),
                    ctx.memory.read::<u32>(RES),
                );
            });
            // GetMessage returns a posted message each time, for 5.5 s.
            let start = std::time::Instant::now();
            while start.elapsed() < std::time::Duration::from_millis(5500) {
                assert!(PostMessageA(ctx, HWND::from_raw(mine), WM_USER + 9, 0, 0));
                assert_eq!(GetMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0), 1);
                crate::kernel32::Sleep(ctx, 20);
            }
            go.store(true, Ordering::SeqCst);
            crate::gil::blocking(|| {
                while !queued.load(Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
            });
            pump_until(ctx, &done);
            join(t);
            assert_eq!(*got.lock().unwrap(), (1, 0, 7), "the SMTO_ABORTIFHUNG send");
            let ran: Vec<u32> = entries(&log)
                .iter()
                .filter(|e| e[1] != WM_USER + 9)
                .map(|e| e[1])
                .collect();
            assert_eq!(ran, vec![WM_USER + 1, WM_USER + 2]);
        },
    );
}

/// SendMessageTimeout(SMTO_BLOCK): while it waits, a message the receiver sends back to it
/// doesn't run, so that send times out (review round 2, finding 5); without SMTO_BLOCK it runs
/// (a_waiting_sender_runs_sends_to_it). Wine: dlls/win32u/message.c wait_message_reply
/// (process_sent_messages only without SMTO_BLOCK); MS docs SendMessageTimeout SMTO_BLOCK.
#[test]
fn smto_block_runs_no_sent_message_while_it_waits() {
    in_own_process(
        concat!(
            module_path!(),
            "::smto_block_runs_no_sent_message_while_it_waits"
        ),
        || {
            watchdog(120);
            crate::gil::first_thread();
            let mut ctx = main_context();
            let ctx = &mut ctx;
            let log = log();
            install(&log, |_, _, _| 1);
            let mine = window(ctx);
            let wlog = super::tests_sendmessage::log();
            let hwnd = Arc::new(AtomicU32::new(0));
            let inner = Arc::new(Mutex::new((u32::MAX, 0u32)));
            let returned = Arc::new(AtomicBool::new(false));
            let done = Arc::new(AtomicBool::new(false));
            let (h, wl, inr, rt) = (hwnd.clone(), wlog.clone(), inner.clone(), returned.clone());
            let t = spawn(WORKER, &done, move |ctx| {
                let inr2 = inr.clone();
                install(&wl, move |ctx, _, _| {
                    // Back to the waiting sender's window, 300 ms at most.
                    let r = SendMessageTimeoutA(
                        ctx,
                        HWND::from_raw(mine),
                        WM_USER + 2,
                        0,
                        0,
                        0,
                        300,
                        RES,
                    );
                    *inr2.lock().unwrap() = (r, crate::kernel32::last_error());
                    5
                });
                h.store(window(ctx), Ordering::SeqCst);
                pump_until(ctx, &rt);
            });
            let w = HWND::from_raw(wait_hwnd(ctx, &hwnd));
            ctx.memory.write::<u32>(RES, 0xdead);
            let r = SendMessageTimeoutA(ctx, w, WM_USER + 1, 0, 0, super::sent::SMTO_BLOCK, 0, RES);
            assert_eq!((r, ctx.memory.read::<u32>(RES)), (1, 5));
            assert!(
                entries(&log).is_empty(),
                "a sent message ran during SMTO_BLOCK"
            );
            returned.store(true, Ordering::SeqCst);
            wait_for(ctx, &done);
            join(t);
            assert_eq!(*inner.lock().unwrap(), (0, ERROR_TIMEOUT));
            // The timed-out message was taken off this thread's queue: it never runs.
            for _ in 0..10 {
                PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE);
            }
            assert!(entries(&log).is_empty(), "{:x?}", entries(&log));
        },
    );
}
