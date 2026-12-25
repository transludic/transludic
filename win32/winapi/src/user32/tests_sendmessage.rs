//! SendMessage to a window of another thread (issue 2213): the message is queued for the
//! window's thread (QS_SENDMESSAGE), the sender waits, and the window's thread runs the window
//! procedure inside its own GetMessage/PeekMessage (or its own send's wait) and replies.
//! Expected values: Wine's user32 tests msg.c test_SendMessage_other_thread (20642-20730:
//! the GetQueueStatus values, sent before posted, MsgWaitForMultipleObjects doesn't run them),
//! insendmessage_wnd_proc / test_InSendMessage (InSendMessageEx flags per kind, ReplyMessage
//! results), and Microsoft's docs: SendMessage ("If the specified window was created by a
//! different thread, the system switches to that thread and calls the appropriate window
//! procedure. Messages sent between threads are processed only when the receiving thread
//! executes message retrieval code. The sending thread is blocked until the receiving thread
//! processes the message"), ReplyMessage, SendMessageTimeout (ERROR_TIMEOUT), InSendMessageEx.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU32, Ordering},
};

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const WM_USER: u32 = 0x0400;
const WM_NCCREATE: u32 = 0x0081;
const QS_POSTMESSAGE: u32 = 0x0008;
const QS_SENDMESSAGE: u32 = 0x0040;
const QS_ALLINPUT: u32 = 0x04ff;
const PM_REMOVE: u32 = 1;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_TIMEOUT: u32 = 1460;
const MSGP: u32 = 0x1_0800;
const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;
const RES: u32 = 0x1_0a00;
const MAIN: u32 = 1;
const WORKER: u32 = 2;

/// Ends the test process if it deadlocks (120 s: a loaded full run isn't read as one).
pub(super) fn watchdog(secs: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(secs));
        eprintln!("deadlocked");
        std::process::exit(3);
    });
}

/// (thread, message, wParam, InSendMessageEx) of each WM_USER+n the procedure ran.
pub(super) type Log = Arc<Mutex<Vec<[u32; 4]>>>;

pub(super) fn log() -> Log {
    Arc::new(Mutex::new(Vec::new()))
}

pub(super) fn entries(log: &Log) -> Vec<[u32; 4]> {
    log.lock().unwrap().clone()
}

/// The window procedure on this host thread (ON_CALLBACK is per thread): WM_NCCREATE TRUE,
/// other system messages 0, WM_USER+n logged and answered by `on_user(ctx, msg, wParam)`.
pub(super) fn install(log: &Log, on_user: impl Fn(&mut Context, u32, u32) -> u32 + 'static) {
    let log = log.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            ctx.cpu.regs.eax = if a[1] == WM_NCCREATE {
                1
            } else if a[1] >= WM_USER {
                let flags = InSendMessageEx(ctx, 0);
                log.lock().unwrap().push([ctx.thread_id, a[1], a[2], flags]);
                on_user(ctx, a[1], a[2])
            } else {
                0
            };
        }))
    });
}

fn cstr(ctx: &mut Context, at: u32, s: &str) -> u32 {
    crate::guest::write_bytes(&mut ctx.memory, at, s.as_bytes());
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
    at
}

/// A hidden top-level window of the calling thread whose procedure is CALLBACK_4.
pub(super) fn window(ctx: &mut Context) -> u32 {
    let name = cstr(ctx, STR, "SendMessageTest");
    let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, name, 0];
    ctx.memory.write(WCX, wcx);
    RegisterClassExA(ctx, WCX);
    let hwnd = CreateWindowExA(
        ctx,
        0,
        Ptr::new(name),
        Ptr::new(0),
        0,
        0,
        0,
        CW::from_abi(100),
        CW::from_abi(100),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!hwnd.is_null());
    hwnd.to_raw()
}

pub(super) fn main_context() -> Context {
    let mut ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    crate::kernel32::lock().next_thread_id = 4;
    ctx.thread_id = MAIN;
    ctx
}

/// Start guest thread `tid` running `body` (with a context of its own); `done` is set when it
/// returns.
pub(super) fn spawn(
    tid: u32,
    done: &Arc<AtomicBool>,
    body: impl FnOnce(&mut Context) + Send + 'static,
) -> std::thread::JoinHandle<()> {
    let ticket = crate::gil::thread_created();
    let done = done.clone();
    std::thread::spawn(move || {
        crate::gil::thread_body(ticket, || {
            let mut ctx = context_of(0x20_0000);
            ctx.thread_id = tid;
            body(&mut ctx);
            done.store(true, Ordering::SeqCst);
        })
    })
}

/// This thread lets the others run (Sleep, which runs no sent message) until `done`.
pub(super) fn wait_for(ctx: &mut Context, done: &AtomicBool) {
    for _ in 0..2000 {
        if done.load(Ordering::SeqCst) {
            return;
        }
        crate::kernel32::Sleep(ctx, 5);
    }
    panic!("the other thread never got there");
}

/// The window the other thread made, once it has.
pub(super) fn wait_hwnd(ctx: &mut Context, hwnd: &AtomicU32) -> u32 {
    for _ in 0..2000 {
        let h = hwnd.load(Ordering::SeqCst);
        if h != 0 {
            return h;
        }
        crate::kernel32::Sleep(ctx, 5);
    }
    panic!("the other thread made no window");
}

pub(super) fn join(t: std::thread::JoinHandle<()>) {
    crate::gil::blocking(|| t.join().unwrap());
}

/// GetQueueStatus(QS_SENDMESSAGE) until a sent message has arrived (msg.c 20694-20701).
pub(super) fn wait_for_sent(ctx: &mut Context) {
    for _ in 0..2000 {
        if GetQueueStatus(ctx, QS_SENDMESSAGE) == (QS_SENDMESSAGE << 16) | QS_SENDMESSAGE {
            return;
        }
        crate::kernel32::Sleep(ctx, 5);
    }
    panic!("no sent message arrived");
}

/// The worker sends to the main thread's window: the sender waits (the procedure doesn't run
/// on it, nor before the main thread looks), the main thread's PeekMessage runs it on the main
/// thread with InSendMessageEx ISMEX_SEND, and the sender gets the procedure's result.
fn send_waits_for_the_receivers_peek() {
    let mut ctx = main_context();
    let ctx = &mut ctx;
    let log = log();
    install(&log, |_, _, _| 0x1234);
    let w = window(ctx);
    assert_eq!(GetQueueStatus(ctx, QS_SENDMESSAGE), 0);
    let result = Arc::new(AtomicU32::new(0));
    let done = Arc::new(AtomicBool::new(false));
    let r = result.clone();
    let wl = log.clone();
    let t = spawn(WORKER, &done, move |ctx| {
        // (A procedure run here, on the sender, would show in the log as thread 2.)
        install(&wl, |_, _, _| 0xbad);
        let v = SendMessageA(ctx, HWND::from_raw(w), WM_USER, 7, 0);
        r.store(v, Ordering::SeqCst);
    });
    wait_for_sent(ctx);
    assert!(entries(&log).is_empty(), "ran before the receiver looked");
    assert!(!done.load(Ordering::SeqCst), "the sender didn't wait");
    assert!(!PeekMessageA(
        ctx,
        Ptr::new(MSGP),
        HWND::null(),
        0,
        0,
        PM_REMOVE
    ));
    assert_eq!(entries(&log), vec![[MAIN, WM_USER, 7, ISMEX_SEND]]);
    wait_for(ctx, &done);
    join(t);
    assert_eq!(result.load(Ordering::SeqCst), 0x1234);
    assert_eq!(GetQueueStatus(ctx, QS_SENDMESSAGE), 0);
}

#[test]
fn send_waits_for_the_receivers_peek_turns() {
    in_own_process(
        concat!(module_path!(), "::send_waits_for_the_receivers_peek_turns"),
        || {
            watchdog(120);
            // SAFETY: private process before any guest thread starts.
            unsafe { envvar::set_var("THESEUS_THREADS", "turn") };
            crate::gil::first_thread();
            assert!(!crate::gil::parallel() && !crate::gil::deterministic());
            send_waits_for_the_receivers_peek();
        },
    );
}

#[test]
fn send_waits_for_the_receivers_peek_parallel() {
    in_own_process(
        concat!(
            module_path!(),
            "::send_waits_for_the_receivers_peek_parallel"
        ),
        || {
            watchdog(120);
            unsafe { envvar::set_var("THESEUS_THREADS", "parallel") };
            crate::gil::install();
            crate::gil::first_thread();
            assert!(crate::gil::parallel());
            send_waits_for_the_receivers_peek();
        },
    );
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn send_waits_for_the_receivers_peek_parked() {
    in_own_process(
        concat!(module_path!(), "::send_waits_for_the_receivers_peek_parked"),
        || {
            watchdog(120);
            crate::tfork::enable();
            crate::gil::first_thread();
            assert!(crate::gil::deterministic());
            send_waits_for_the_receivers_peek();
        },
    );
}

/// msg.c 20689-20712: two posts, then a send; GetQueueStatus shows the send's arrival, then
/// (its changed bit read) the posts' changed bit and both wake bits; GetMessage runs the sent
/// message first and returns the first posted one.
#[test]
fn get_message_runs_sent_before_posted() {
    in_own_process(
        concat!(module_path!(), "::get_message_runs_sent_before_posted"),
        || {
            watchdog(120);
            crate::gil::first_thread();
            let mut ctx = main_context();
            let ctx = &mut ctx;
            let log = log();
            install(&log, |_, _, _| 0);
            let w = window(ctx);
            GetQueueStatus(ctx, QS_ALLINPUT);
            let done = Arc::new(AtomicBool::new(false));
            let t = spawn(WORKER, &done, move |ctx| {
                let h = HWND::from_raw(w);
                assert!(PostMessageA(ctx, h, WM_USER, 0, 0));
                assert!(PostMessageA(ctx, h, WM_USER + 1, 0, 0));
                SendMessageA(ctx, h, WM_USER + 2, 0, 0);
            });
            wait_for_sent(ctx);
            assert_eq!(
                GetQueueStatus(ctx, QS_SENDMESSAGE | QS_POSTMESSAGE),
                ((QS_SENDMESSAGE | QS_POSTMESSAGE) << 16) | QS_POSTMESSAGE
            );
            assert!(GetMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0) > 0);
            let m: [u32; 2] = ctx.memory.read(MSGP);
            assert_eq!(m, [w, WM_USER]);
            assert_eq!(entries(&log), vec![[MAIN, WM_USER + 2, 0, ISMEX_SEND]]);
            wait_for(ctx, &done);
            join(t);
        },
    );
}

/// msg.c 20714-20730: MsgWaitForMultipleObjects ends for the sent message (the queue's
/// WAIT_OBJECT_0 + 0) but doesn't run it (Wine: wait_message processes driver events only);
/// the next PeekMessage does, then returns the posted message.
#[test]
fn msg_wait_ends_for_a_send_without_running_it() {
    in_own_process(
        concat!(
            module_path!(),
            "::msg_wait_ends_for_a_send_without_running_it"
        ),
        || {
            watchdog(120);
            crate::gil::first_thread();
            let mut ctx = main_context();
            let ctx = &mut ctx;
            let log = log();
            install(&log, |_, _, _| 0);
            let w = window(ctx);
            GetQueueStatus(ctx, QS_ALLINPUT);
            let done = Arc::new(AtomicBool::new(false));
            let t = spawn(WORKER, &done, move |ctx| {
                let h = HWND::from_raw(w);
                assert!(PostMessageA(ctx, h, WM_USER + 1, 0, 0));
                SendMessageA(ctx, h, WM_USER + 3, 0, 0);
            });
            assert_eq!(
                MsgWaitForMultipleObjects(ctx, 0, Ptr::new(0), false, 5000, QS_SENDMESSAGE),
                0
            );
            assert!(entries(&log).is_empty());
            assert_eq!(
                GetQueueStatus(ctx, QS_SENDMESSAGE | QS_POSTMESSAGE) >> 16,
                QS_SENDMESSAGE | QS_POSTMESSAGE
            );
            assert!(PeekMessageA(
                ctx,
                Ptr::new(MSGP),
                HWND::null(),
                0,
                0,
                PM_REMOVE
            ));
            let m: [u32; 2] = ctx.memory.read(MSGP);
            assert_eq!(m, [w, WM_USER + 1]);
            assert_eq!(entries(&log), vec![[MAIN, WM_USER + 3, 0, ISMEX_SEND]]);
            wait_for(ctx, &done);
            join(t);
        },
    );
}

/// ReplyMessage inside the sent message: TRUE, the sender goes on with its value while the
/// procedure still runs, InSendMessageEx gains ISMEX_REPLIED (msg.c insendmessage_wnd_proc),
/// and the procedure's own result is dropped. Outside a sent message: FALSE.
#[test]
fn reply_message_unblocks_the_sender_early() {
    in_own_process(
        concat!(module_path!(), "::reply_message_unblocks_the_sender_early"),
        || {
            watchdog(120);
            crate::gil::first_thread();
            let mut ctx = main_context();
            let ctx = &mut ctx;
            let done = Arc::new(AtomicBool::new(false));
            let seen = Arc::new(AtomicBool::new(false));
            let (d, s) = (done.clone(), seen.clone());
            let log = log();
            install(&log, move |ctx, _, _| {
                assert!(ReplyMessage(ctx, 55));
                assert_eq!(InSendMessageEx(ctx, 0), ISMEX_SEND | ISMEX_REPLIED);
                assert!(InSendMessage(ctx));
                // The sender returns while this procedure is still running.
                wait_for(ctx, &d);
                s.store(true, Ordering::SeqCst);
                99
            });
            let w = window(ctx);
            assert!(!ReplyMessage(ctx, 1));
            assert!(!InSendMessage(ctx));
            let result = Arc::new(AtomicU32::new(0));
            let r = result.clone();
            let t = spawn(WORKER, &done, move |ctx| {
                r.store(
                    SendMessageA(ctx, HWND::from_raw(w), WM_USER, 0, 0),
                    Ordering::SeqCst,
                );
            });
            wait_for_sent(ctx);
            PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE);
            assert!(seen.load(Ordering::SeqCst));
            join(t);
            assert_eq!(result.load(Ordering::SeqCst), 55);
            assert_eq!(InSendMessageEx(ctx, 0), ISMEX_NOSEND);
        },
    );
}

/// msg.c test_InSendMessage: SendMessage, SendNotifyMessage and SendMessageCallback from
/// another thread arrive as ISMEX_SEND, ISMEX_NOTIFY and ISMEX_CALLBACK; ReplyMessage is TRUE
/// for each, a notify's flags stay ISMEX_NOTIFY, a callback's gain ISMEX_REPLIED; the
/// notify and callback sends return TRUE at once, and the callback runs on the sender, in its
/// own message retrieval, with the reply (msg_callback: result == WM_USER + 2).
#[test]
fn in_send_message_flags_per_kind() {
    in_own_process(
        concat!(module_path!(), "::in_send_message_flags_per_kind"),
        || {
            watchdog(120);
            crate::gil::first_thread();
            let mut ctx = main_context();
            let ctx = &mut ctx;
            let after = log();
            let a = after.clone();
            let log = log();
            install(&log, move |ctx, msg, _| {
                assert!(ReplyMessage(ctx, msg));
                a.lock().unwrap().push([0, msg, 0, InSendMessageEx(ctx, 0)]);
                0
            });
            let w = window(ctx);
            let done = Arc::new(AtomicBool::new(false));
            let callbacks = log_callbacks();
            let cb = callbacks.clone();
            let t = spawn(WORKER, &done, move |ctx| {
                let h = HWND::from_raw(w);
                // The callback (SENDASYNCPROC: hwnd, msg, data, result) on this thread.
                let ran = cb.clone();
                ON_CALLBACK.with(|c| {
                    *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
                        cb.lock()
                            .unwrap()
                            .push([ctx.thread_id, a[0], a[1], a[2], a[3]]);
                    }))
                });
                SendMessageA(ctx, h, WM_USER, 0, 0);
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
                for _ in 0..2000 {
                    PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE);
                    if !ran.lock().unwrap().is_empty() {
                        return;
                    }
                    crate::kernel32::Sleep(ctx, 5);
                }
                panic!("the callback never ran");
            });
            for _ in 0..2000 {
                PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE);
                if done.load(Ordering::SeqCst) {
                    break;
                }
                crate::kernel32::Sleep(ctx, 5);
            }
            join(t);
            assert_eq!(
                entries(&log),
                vec![
                    [MAIN, WM_USER, 0, ISMEX_SEND],
                    [MAIN, WM_USER + 1, 0, ISMEX_NOTIFY],
                    [MAIN, WM_USER + 2, 0, ISMEX_CALLBACK],
                ]
            );
            assert_eq!(
                entries(&after),
                vec![
                    [0, WM_USER, 0, ISMEX_SEND | ISMEX_REPLIED],
                    [0, WM_USER + 1, 0, ISMEX_NOTIFY],
                    [0, WM_USER + 2, 0, ISMEX_CALLBACK | ISMEX_REPLIED],
                ]
            );
            assert_eq!(
                *callbacks.lock().unwrap(),
                vec![[WORKER, w, WM_USER + 2, 0x77, WM_USER + 2]]
            );
        },
    );
}

type Callbacks = Arc<Mutex<Vec<[u32; 5]>>>;

fn log_callbacks() -> Callbacks {
    Arc::new(Mutex::new(Vec::new()))
}

/// SendMessageTimeout to a thread that doesn't look at its queue in time: FALSE, ERROR_TIMEOUT,
/// the result not stored; the message is taken off the receiver's queue and never runs (Wine:
/// server/queue.c result_timeout removes a message not yet received; msg.c
/// test_SendMessageTimeout 13497-13507 expects WmEmptySeq).
#[test]
fn send_message_timeout_times_out() {
    in_own_process(
        concat!(module_path!(), "::send_message_timeout_times_out"),
        || {
            watchdog(120);
            crate::gil::first_thread();
            let mut ctx = main_context();
            let ctx = &mut ctx;
            let log = log();
            install(&log, |_, _, _| 3);
            let w = window(ctx);
            let done = Arc::new(AtomicBool::new(false));
            let outcome = Arc::new(Mutex::new([0u32; 3]));
            let o = outcome.clone();
            let t = spawn(WORKER, &done, move |ctx| {
                ctx.memory.write::<u32>(RES, 0xdead);
                let r = SendMessageTimeoutA(ctx, HWND::from_raw(w), WM_USER, 0, 0, 0, 50, RES);
                *o.lock().unwrap() = [r, crate::kernel32::last_error(), ctx.memory.read(RES)];
            });
            wait_for(ctx, &done);
            join(t);
            assert_eq!(*outcome.lock().unwrap(), [0, ERROR_TIMEOUT, 0xdead]);
            assert!(entries(&log).is_empty());
            // The timed-out message left the queue, and its QS_SENDMESSAGE bits with it
            // (Wine: result_timeout -> remove_queue_message -> clear_queue_bits).
            assert_eq!(GetQueueStatus(ctx, QS_SENDMESSAGE), 0);
            // It never runs (msg.c test_SendMessageTimeout 13497-13507: WmEmptySeq).
            PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE);
            assert!(entries(&log).is_empty(), "the timed-out send ran");
        },
    );
}

/// The window's thread ends before it runs the message: the waiting sender returns (FALSE,
/// ERROR_ACCESS_DENIED: Wine server/queue.c free_message), the procedure never ran, and a
/// send after that finds no window.
#[test]
fn receiver_that_ends_unblocks_the_sender() {
    in_own_process(
        concat!(module_path!(), "::receiver_that_ends_unblocks_the_sender"),
        || {
            watchdog(120);
            crate::gil::first_thread();
            let mut ctx = main_context();
            let ctx = &mut ctx;
            let log = log();
            let hwnd = Arc::new(AtomicU32::new(0));
            let done = Arc::new(AtomicBool::new(false));
            let (h, wl) = (hwnd.clone(), log.clone());
            let t = spawn(WORKER, &done, move |ctx| {
                install(&wl, |_, _, _| 1);
                h.store(window(ctx), Ordering::SeqCst);
                wait_for_sent(ctx);
                // The thread ends as kernel32's end_thread ends it: windows, then queue.
                crate::user32::thread_ended(ctx, WORKER);
                crate::user32::thread_exited(WORKER);
            });
            let w = HWND::from_raw(wait_hwnd(ctx, &hwnd));
            let r = SendMessageTimeoutA(ctx, w, WM_USER, 0, 0, 0, 0, RES);
            assert_eq!((r, crate::kernel32::last_error()), (0, ERROR_ACCESS_DENIED));
            wait_for(ctx, &done);
            join(t);
            assert!(entries(&log).is_empty());
            assert_eq!(SendMessageA(ctx, w, WM_USER, 0, 0), 0);
        },
    );
}

/// A send to the thread's own window is a direct call: the procedure runs at once, with
/// InSendMessageEx ISMEX_NOSEND, nothing queued; SendMessageCallback's callback runs at once
/// with the result.
#[test]
fn same_thread_send_is_a_direct_call() {
    in_own_process(
        concat!(module_path!(), "::same_thread_send_is_a_direct_call"),
        || {
            watchdog(120);
            crate::gil::first_thread();
            let mut ctx = main_context();
            let ctx = &mut ctx;
            let log = log();
            install(&log, |_, msg, w| msg + w);
            let w = window(ctx);
            assert_eq!(
                SendMessageA(ctx, HWND::from_raw(w), WM_USER, 1, 0),
                WM_USER + 1
            );
            assert_eq!(entries(&log), vec![[MAIN, WM_USER, 1, ISMEX_NOSEND]]);
            assert_eq!(GetQueueStatus(ctx, QS_SENDMESSAGE), 0);
            assert!(SendMessageCallbackA(
                ctx,
                HWND::from_raw(w),
                WM_USER + 5,
                0,
                0,
                CALLBACK_4,
                9
            ));
            // The procedure, then the callback (hwnd, msg, data 9, result), both CALLBACK_4.
            assert_eq!(
                entries(&log),
                vec![
                    [MAIN, WM_USER, 1, ISMEX_NOSEND],
                    [MAIN, WM_USER + 5, 0, ISMEX_NOSEND],
                    [MAIN, WM_USER + 5, 9, ISMEX_NOSEND],
                ]
            );
        },
    );
}

/// Two threads sending to each other: the main thread, waiting in its send to the worker's
/// window, runs the worker's send to its own window meanwhile (Wine: wait_message_reply's
/// process_sent_messages), so neither waits forever.
#[test]
fn a_waiting_sender_runs_sends_to_it() {
    in_own_process(
        concat!(module_path!(), "::a_waiting_sender_runs_sends_to_it"),
        || {
            watchdog(120);
            crate::gil::first_thread();
            let mut ctx = main_context();
            let ctx = &mut ctx;
            let log = log();
            install(&log, |_, _, _| 10);
            let main_w = window(ctx);
            let hwnd = Arc::new(AtomicU32::new(0));
            let done = Arc::new(AtomicBool::new(false));
            let stop = Arc::new(AtomicBool::new(false));
            let (h, wl, st) = (hwnd.clone(), log.clone(), stop.clone());
            let t = spawn(WORKER, &done, move |ctx| {
                install(&wl, move |ctx, _, _| {
                    SendMessageA(ctx, HWND::from_raw(main_w), WM_USER + 1, 0, 0) + 1
                });
                h.store(window(ctx), Ordering::SeqCst);
                for _ in 0..4000 {
                    PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE);
                    if st.load(Ordering::SeqCst) {
                        return;
                    }
                    crate::kernel32::Sleep(ctx, 5);
                }
                panic!("never told to stop");
            });
            let w = HWND::from_raw(wait_hwnd(ctx, &hwnd));
            assert_eq!(SendMessageA(ctx, w, WM_USER, 0, 0), 11);
            assert_eq!(
                entries(&log),
                vec![
                    [WORKER, WM_USER, 0, ISMEX_SEND],
                    [MAIN, WM_USER + 1, 0, ISMEX_SEND],
                ]
            );
            stop.store(true, Ordering::SeqCst);
            wait_for(ctx, &done);
            join(t);
        },
    );
}

/// THESEUS_THREADS=parallel, three threads sending to the main thread's window while it pumps
/// (and sends to it itself): every call of the window procedure runs on the main thread and
/// no two ever overlap. Before issue 2213 each sender ran the procedure on its own host thread,
/// with winapi's lock let go while it ran.
#[test]
fn one_window_procedure_at_a_time_under_parallel() {
    in_own_process(
        concat!(
            module_path!(),
            "::one_window_procedure_at_a_time_under_parallel"
        ),
        || {
            watchdog(120);
            unsafe { envvar::set_var("THESEUS_THREADS", "parallel") };
            crate::gil::install();
            crate::gil::first_thread();
            assert!(crate::gil::parallel());
            let mut ctx = main_context();
            let ctx = &mut ctx;
            const SENDS: u32 = 200;
            let inside = Arc::new(AtomicU32::new(0));
            let overlaps = Arc::new(AtomicU32::new(0));
            let off_thread = Arc::new(AtomicU32::new(0));
            let calls = Arc::new(AtomicU32::new(0));
            // The same checking procedure on every thread: a run on a sender shows.
            let proc_ = {
                let (inside, overlaps, off_thread, calls) = (
                    inside.clone(),
                    overlaps.clone(),
                    off_thread.clone(),
                    calls.clone(),
                );
                move || {
                    let (inside, overlaps, off_thread, calls) = (
                        inside.clone(),
                        overlaps.clone(),
                        off_thread.clone(),
                        calls.clone(),
                    );
                    ON_CALLBACK.with(|c| {
                        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
                            if a[1] == WM_NCCREATE {
                                ctx.cpu.regs.eax = 1;
                                return;
                            }
                            if a[1] < WM_USER {
                                ctx.cpu.regs.eax = 0;
                                return;
                            }
                            if inside.fetch_add(1, Ordering::SeqCst) != 0 {
                                overlaps.fetch_add(1, Ordering::SeqCst);
                            }
                            if ctx.thread_id != MAIN {
                                off_thread.fetch_add(1, Ordering::SeqCst);
                            }
                            // Long enough for another thread to come in, if it could.
                            for _ in 0..200 {
                                std::hint::spin_loop();
                            }
                            std::thread::yield_now();
                            calls.fetch_add(1, Ordering::SeqCst);
                            inside.fetch_sub(1, Ordering::SeqCst);
                            ctx.cpu.regs.eax = a[2];
                        }))
                    });
                }
            };
            proc_();
            let w = window(ctx);
            crate::kernel32::lock().next_thread_id = 5;
            let mut threads = Vec::new();
            let mut dones = Vec::new();
            for tid in 2..=4 {
                let done = Arc::new(AtomicBool::new(false));
                let p = proc_.clone();
                let bad = off_thread.clone();
                threads.push(spawn(tid, &done, move |ctx| {
                    p();
                    for i in 0..SENDS {
                        if SendMessageA(ctx, HWND::from_raw(w), WM_USER, i, 0) != i {
                            bad.fetch_add(1000, Ordering::SeqCst);
                        }
                    }
                }));
                dones.push(done);
            }
            let mut own = 0;
            for _ in 0..200_000 {
                PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE);
                if own < SENDS {
                    SendMessageA(ctx, HWND::from_raw(w), WM_USER, own, 0);
                    own += 1;
                }
                if own >= SENDS && dones.iter().all(|d| d.load(Ordering::SeqCst)) {
                    break;
                }
                crate::gil::sleep(0);
            }
            for t in threads {
                join(t);
            }
            // (One assertion, so a failure shows all three: off-thread runs, overlaps, calls.)
            assert_eq!(
                (
                    off_thread.load(Ordering::SeqCst),
                    overlaps.load(Ordering::SeqCst),
                    calls.load(Ordering::SeqCst)
                ),
                (0, 0, 4 * SENDS)
            );
        },
    );
}

/// After ReplyMessage the procedure's own return value is dropped: the sender gets the
/// replied value even when the procedure returns at once (MS docs: ReplyMessage "the value
/// returned by the window procedure is ignored"; Wine: reply_message only while receive_info
/// is still unreplied).
#[test]
fn reply_message_result_wins_over_the_return() {
    in_own_process(
        concat!(
            module_path!(),
            "::reply_message_result_wins_over_the_return"
        ),
        || {
            watchdog(120);
            crate::gil::first_thread();
            let mut ctx = main_context();
            let ctx = &mut ctx;
            let log = log();
            install(&log, |ctx, _, _| {
                assert!(ReplyMessage(ctx, 55));
                99
            });
            let w = window(ctx);
            let done = Arc::new(AtomicBool::new(false));
            let result = Arc::new(AtomicU32::new(0));
            let r = result.clone();
            let t = spawn(WORKER, &done, move |ctx| {
                r.store(
                    SendMessageA(ctx, HWND::from_raw(w), WM_USER, 0, 0),
                    Ordering::SeqCst,
                );
            });
            wait_for_sent(ctx);
            PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE);
            wait_for(ctx, &done);
            join(t);
            assert_eq!(result.load(Ordering::SeqCst), 55);
        },
    );
}

/// QS_SENDMESSAGE is the receiving thread's alone: a notify the main thread sends to the
/// worker's window doesn't show in the main thread's GetQueueStatus; and once the worker has
/// run every sent message, both its QS_SENDMESSAGE bits are clear without a GetQueueStatus
/// in between (Wine: server/queue.c send_message sets the receiver's bits; receive_message
/// clear_queue_bits once its SEND_MESSAGE list is empty; msg.c 20725-20728).
#[test]
fn sent_bits_belong_to_the_receiver_and_clear_when_handled() {
    in_own_process(
        concat!(
            module_path!(),
            "::sent_bits_belong_to_the_receiver_and_clear_when_handled"
        ),
        || {
            watchdog(120);
            crate::gil::first_thread();
            let mut ctx = main_context();
            let ctx = &mut ctx;
            let log = log();
            let hwnd = Arc::new(AtomicU32::new(0));
            let go = Arc::new(AtomicBool::new(false));
            let before = Arc::new(AtomicU32::new(u32::MAX));
            let after = Arc::new(AtomicU32::new(u32::MAX));
            let done = Arc::new(AtomicBool::new(false));
            let (h, wl, g, a) = (hwnd.clone(), log.clone(), go.clone(), after.clone());
            let b = before.clone();
            let t = spawn(WORKER, &done, move |ctx| {
                install(&wl, |_, _, _| 0);
                h.store(window(ctx), Ordering::SeqCst);
                // (Sleep runs no sent message.)
                wait_for(ctx, &g);
                b.store(GetQueueStatus(ctx, QS_SENDMESSAGE), Ordering::SeqCst);
                PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE);
                a.store(GetQueueStatus(ctx, QS_SENDMESSAGE), Ordering::SeqCst);
            });
            let w = HWND::from_raw(wait_hwnd(ctx, &hwnd));
            assert!(SendNotifyMessageA(ctx, w, WM_USER + 1, 3, 0));
            assert!(
                entries(&log).is_empty(),
                "a notify to another thread ran at once"
            );
            assert_eq!(GetQueueStatus(ctx, QS_SENDMESSAGE), 0);
            go.store(true, Ordering::SeqCst);
            wait_for(ctx, &done);
            join(t);
            assert_eq!(entries(&log), vec![[WORKER, WM_USER + 1, 3, ISMEX_NOTIFY]]);
            // The worker's own bits, wake and changed, while the notify waited (msg.c
            // 20694-20701: MAKELONG(QS_SENDMESSAGE, QS_SENDMESSAGE)).
            assert_eq!(
                before.load(Ordering::SeqCst),
                (QS_SENDMESSAGE << 16) | QS_SENDMESSAGE
            );
            assert_eq!(after.load(Ordering::SeqCst), 0);
        },
    );
}

/// A window whose thread has ended (it outlived it): SendMessage returns 0 at once and
/// SendNotifyMessage FALSE, nothing runs (Wine: process_message's is_exiting_thread).
#[test]
fn send_to_a_window_whose_thread_ended() {
    in_own_process(
        concat!(module_path!(), "::send_to_a_window_whose_thread_ended"),
        || {
            watchdog(120);
            crate::gil::first_thread();
            let mut ctx = main_context();
            let ctx = &mut ctx;
            let log = log();
            install(&log, |_, _, _| 7);
            let w = window(ctx);
            // Thread 9 was never made (next_thread_id is 4): not alive.
            super::state()
                .windows
                .borrow_mut()
                .windows
                .get_mut(&w)
                .unwrap()
                .tid = 9;
            // Nothing is queued for the ended thread (the notify first: it doesn't wait).
            assert!(!SendNotifyMessageA(ctx, HWND::from_raw(w), WM_USER, 0, 0));
            assert!(!super::sent::waiting(9), "queued for an ended thread");
            // A send with a timeout returns at once, not by timing out.
            crate::kernel32::set_last_error(0xdead);
            let r = SendMessageTimeoutA(ctx, HWND::from_raw(w), WM_USER, 0, 0, 0, 5000, RES);
            assert_eq!(r, 0);
            assert_ne!(crate::kernel32::last_error(), ERROR_TIMEOUT);
            assert!(!super::sent::waiting(9));
            assert_eq!(SendMessageA(ctx, HWND::from_raw(w), WM_USER, 0, 0), 0);
            assert!(entries(&log).is_empty());
        },
    );
}

/// The sender's kind travels with the message: SendMessageW of WM_CHAR '€' (U+20AC) from
/// another thread reaches the window's ANSI procedure as the ANSI character (cp1252 0x80),
/// as a same-thread SendMessageW does (Wine: WINPROC_CallProcWtoA map_wparam_char_WtoA).
#[test]
fn a_sent_message_keeps_its_kind() {
    in_own_process(
        concat!(module_path!(), "::a_sent_message_keeps_its_kind"),
        || {
            watchdog(120);
            crate::gil::first_thread();
            let mut ctx = main_context();
            let ctx = &mut ctx;
            const WM_CHAR: u32 = 0x102;
            let chars = Arc::new(Mutex::new(Vec::new()));
            let c = chars.clone();
            ON_CALLBACK.with(|cb| {
                *cb.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
                    if a[1] == WM_CHAR {
                        c.lock().unwrap().push((ctx.thread_id, a[2]));
                    }
                    ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
                }))
            });
            let w = window(ctx);
            let done = Arc::new(AtomicBool::new(false));
            let t = spawn(WORKER, &done, move |ctx| {
                SendMessageW(ctx, HWND::from_raw(w), WM_CHAR, 0x20ac, 0);
            });
            wait_for_sent(ctx);
            PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE);
            wait_for(ctx, &done);
            join(t);
            assert_eq!(*chars.lock().unwrap(), vec![(MAIN, 0x80)]);
        },
    );
}

/// SendMessageTimeout(SMTO_ABORTIFHUNG) to a thread that has had a sent message waiting
/// and hasn't looked at its messages for over 5 seconds fails at once, ERROR_TIMEOUT, even
/// with no timeout, and the message isn't queued (MS docs SMTO_ABORTIFHUNG; Wine:
/// server/queue.c send_message's is_queue_hung, 5 s).
#[test]
fn abort_if_hung_fails_at_once() {
    in_own_process(
        concat!(module_path!(), "::abort_if_hung_fails_at_once"),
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
                PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE);
                // Hung: 6 s without a look at its messages, then it pumps until told.
                for _ in 0..60 {
                    crate::kernel32::Sleep(ctx, 100);
                }
                loop {
                    PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE);
                    if g.load(Ordering::SeqCst) {
                        break;
                    }
                    crate::kernel32::Sleep(ctx, 5);
                }
            });
            let w = HWND::from_raw(wait_hwnd(ctx, &hwnd));
            assert!(SendNotifyMessageA(ctx, w, WM_USER + 1, 0, 0));
            for _ in 0..52 {
                crate::kernel32::Sleep(ctx, 100);
            }
            assert!(!done.load(Ordering::SeqCst));
            let r = SendMessageTimeoutA(ctx, w, WM_USER + 2, 0, 0, SMTO_ABORTIFHUNG, 0, RES);
            assert_eq!((r, crate::kernel32::last_error()), (0, ERROR_TIMEOUT));
            assert!(entries(&log).is_empty());
            go.store(true, Ordering::SeqCst);
            wait_for(ctx, &done);
            join(t);
            assert_eq!(entries(&log), vec![[WORKER, WM_USER + 1, 0, ISMEX_NOTIFY]]);
        },
    );
}
