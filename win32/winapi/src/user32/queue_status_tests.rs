//! The message queue's status bits: GetQueueStatus and MsgWaitForMultipleObjects(Ex). Ported
//! from Wine's dlls/user32/tests/msg.c (test_PeekMessage's first GetQueueStatus checks,
//! test_MsgWaitForMultipleObjects, and flush_events' reliance on WAIT_TIMEOUT); the rest takes
//! its expected values from Wine's implementation (server/queue.c set_queue_bits and
//! get_message, dlls/win32u/message.c NtUserMsgWaitForMultipleObjectsEx), cited per test.
//!
//! Each test runs in a process of its own (user32's state is the process's).

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    kernel32::{last_error, set_last_error},
    test_util::{CALLBACK_1, CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const WS_POPUP: u32 = 0x8000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WM_NCCREATE: u32 = 0x0081;
const WM_CHAR: u32 = 0x0102;
const WM_TIMER: u32 = 0x0113;
const WM_USER: u32 = 0x0400;
const PM_NOREMOVE: u32 = 0;
const PM_REMOVE: u32 = 1;
const KEYEVENTF_KEYUP: u32 = 2;
const MWMO_ALERTABLE: u32 = 2;
const MWMO_INPUTAVAILABLE: u32 = 4;
const WAIT_OBJECT_0: u32 = 0;
const WAIT_TIMEOUT: u32 = 0x102;
const WAIT_IO_COMPLETION: u32 = 0xc0;
const ERROR_INVALID_FLAGS: u32 = 1004;
const DEADBEEF: u32 = 0xdead_beef;

const QS_KEY: u32 = 0x0001;
const QS_POSTMESSAGE: u32 = 0x0008;
const QS_TIMER: u32 = 0x0010;
const QS_PAINT: u32 = 0x0020;
const QS_ALLINPUT: u32 = 0x04ff;

const STR: u32 = 0x1_0000;
const MSGP: u32 = 0x1_0800;
const WCX: u32 = 0x1_0900;
const HANDLES: u32 = 0x1_0a00;

pub(super) fn makelong(lo: u32, hi: u32) -> u32 {
    lo | hi << 16
}

/// A context with a process heap (1 MB at 1 MB) for the window's pixels.
pub(super) fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

/// A shown popup window of a class whose procedure (CALLBACK_4) answers WM_NCCREATE with TRUE
/// and the rest with 0; validated, its queue emptied.
pub(super) fn window(ctx: &mut Context) -> HWND {
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
            ctx.cpu.regs.eax = (a[1] == WM_NCCREATE) as u32;
        }))
    });
    let name = STR + 0x400;
    crate::guest::write_bytes(&mut ctx.memory, name, b"QueueStatus\0");
    let wcx: [u32; 12] = [48, 0x3, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, name, 0];
    ctx.memory.write(WCX, wcx);
    assert_ne!(RegisterClassExA(ctx, WCX), 0);
    let hwnd = CreateWindowExA(
        ctx,
        0,
        Ptr::new(name),
        Ptr::new(0),
        WS_POPUP | WS_VISIBLE,
        100,
        100,
        CW::from_abi(200),
        CW::from_abi(200),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!hwnd.is_null());
    assert!(ValidateRect(ctx, hwnd, Ptr::new(0)));
    drain(ctx);
    hwnd
}

pub(super) fn peek(ctx: &mut Context, flags: u32) -> Option<u32> {
    PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, flags)
        .then(|| ctx.memory.read::<[u32; 7]>(MSGP)[1])
}

pub(super) fn drain(ctx: &mut Context) {
    for _ in 0..1000 {
        if peek(ctx, PM_REMOVE).is_none() {
            return;
        }
    }
}

fn msg_wait(ctx: &mut Context, ms: u32, mask: u32) -> u32 {
    MsgWaitForMultipleObjects(ctx, 0, Ptr::new(0), false, ms, mask)
}

fn msg_wait_ex(ctx: &mut Context, ms: u32, mask: u32, flags: u32) -> u32 {
    MsgWaitForMultipleObjectsEx(ctx, 0, Ptr::new(0), ms, mask, flags)
}

// provenance: wine-data dlls/user32/tests/msg.c test_PeekMessage
/// Wine: dlls/user32/tests/msg.c test_PeekMessage, its GetQueueStatus checks before the sent
/// message (none waits across threads here): an emptied queue is 0; flags outside QS_ALLINPUT
/// are 0 with ERROR_INVALID_FLAGS and a valid call leaves the last error alone; keys are
/// MAKELONG(QS_KEY, QS_KEY); a posted WM_CHAR adds QS_POSTMESSAGE, as new and waiting, while the
/// keys, already reported, stay only waiting; an invalidated window adds QS_PAINT the same way.
#[test]
fn get_queue_status() {
    in_own_process(concat!(module_path!(), "::get_queue_status"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let hwnd = window(ctx);

        let qstatus = GetQueueStatus(ctx, QS_ALLINPUT);
        assert_eq!(qstatus, 0, "wrong qstatus {qstatus:08x}");

        set_last_error(DEADBEEF);
        assert_eq!(GetQueueStatus(ctx, 0xffff_ffff), 0);
        assert_eq!(last_error(), ERROR_INVALID_FLAGS);
        set_last_error(DEADBEEF);
        assert_eq!(GetQueueStatus(ctx, QS_ALLINPUT), 0);
        assert_eq!(last_error(), DEADBEEF);

        keybd_event(ctx, b'N' as u32, 0, 0, 0.into());
        keybd_event(ctx, b'N' as u32, 0, KEYEVENTF_KEYUP, 0.into());
        assert_eq!(GetQueueStatus(ctx, QS_ALLINPUT), makelong(QS_KEY, QS_KEY));

        assert!(PostMessageA(ctx, hwnd, WM_CHAR, b'z' as u32, 0));
        assert_eq!(
            GetQueueStatus(ctx, QS_ALLINPUT),
            makelong(QS_POSTMESSAGE, QS_POSTMESSAGE | QS_KEY)
        );

        assert!(InvalidateRect(ctx, hwnd, Ptr::new(0), false));
        assert_eq!(
            GetQueueStatus(ctx, QS_ALLINPUT),
            makelong(QS_PAINT, QS_PAINT | QS_POSTMESSAGE | QS_KEY)
        );
    });
}

// provenance: wine-data dlls/user32/tests/msg.c test_MsgWaitForMultipleObjects
/// Wine: dlls/user32/tests/msg.c test_MsgWaitForMultipleObjects: a posted message ends the wait
/// until PeekMessage has looked at it (removed or not); a new one ends it again; with
/// MWMO_INPUTAVAILABLE one already seen does too. A queued APC ends only an alertable wait, and
/// a waiting message comes before it.
#[test]
fn msg_wait_for_multiple_objects() {
    in_own_process(
        concat!(module_path!(), "::msg_wait_for_multiple_objects"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let hwnd = window(ctx);

            assert_eq!(msg_wait(ctx, 0, QS_POSTMESSAGE), WAIT_TIMEOUT);
            assert!(PostMessageA(ctx, hwnd, WM_USER, 0, 0));
            assert_eq!(msg_wait(ctx, 0, QS_POSTMESSAGE), WAIT_OBJECT_0);
            assert_eq!(peek(ctx, PM_REMOVE), Some(WM_USER));
            assert_eq!(msg_wait(ctx, 0, QS_POSTMESSAGE), WAIT_TIMEOUT);

            assert!(PostMessageA(ctx, hwnd, WM_USER, 0, 0));
            assert_eq!(msg_wait(ctx, 0, QS_POSTMESSAGE), WAIT_OBJECT_0);
            assert_eq!(peek(ctx, PM_NOREMOVE), Some(WM_USER));
            // QS_POSTMESSAGE is cleared by the PeekMessage call.
            assert_eq!(msg_wait(ctx, 0, QS_POSTMESSAGE), WAIT_TIMEOUT);

            // A new message makes it signalled again.
            assert!(PostMessageA(ctx, hwnd, WM_USER, 0, 0));
            assert_eq!(msg_wait(ctx, 0, QS_POSTMESSAGE), WAIT_OBJECT_0);
            assert_eq!(peek(ctx, PM_REMOVE), Some(WM_USER));
            assert_eq!(peek(ctx, PM_REMOVE), Some(WM_USER));

            // MWMO_INPUTAVAILABLE: even a message already seen.
            assert!(PostMessageA(ctx, hwnd, WM_USER, 0, 0));
            assert_eq!(peek(ctx, PM_NOREMOVE), Some(WM_USER));
            assert_eq!(
                msg_wait_ex(ctx, 0, QS_POSTMESSAGE, MWMO_INPUTAVAILABLE),
                WAIT_OBJECT_0
            );
            assert_eq!(peek(ctx, PM_REMOVE), Some(WM_USER));

            // Without MWMO_ALERTABLE the result is never WAIT_IO_COMPLETION.
            let ran = std::rc::Rc::new(std::cell::Cell::new(0));
            let seen = ran.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |_, addr, _| {
                    if addr == CALLBACK_1 {
                        seen.set(seen.get() + 1);
                    }
                }))
            });
            let me = crate::kernel32::GetCurrentThread(ctx);
            assert_ne!(
                crate::kernel32::QueueUserAPC(ctx, CALLBACK_1, me, crate::Uptr(0)),
                0
            );
            assert_eq!(msg_wait_ex(ctx, 0, QS_POSTMESSAGE, 0), WAIT_TIMEOUT);

            // But even with MWMO_ALERTABLE window events are preferred.
            assert!(PostMessageA(ctx, hwnd, WM_USER, 0, 0));
            assert_eq!(
                msg_wait_ex(ctx, 0, QS_POSTMESSAGE, MWMO_ALERTABLE),
                WAIT_OBJECT_0
            );
            assert_eq!(peek(ctx, PM_REMOVE), Some(WM_USER));
            assert_eq!(ran.get(), 0);

            // The APC call is still queued.
            assert_eq!(
                msg_wait_ex(ctx, 0, QS_POSTMESSAGE, MWMO_ALERTABLE),
                WAIT_IO_COMPLETION
            );
            assert_eq!(ran.get(), 1);
        },
    );
}

// provenance: wine-data dlls/user32/tests/msg.c flush_events
/// Wine: dlls/user32/tests/msg.c flush_events waits MsgWaitForMultipleObjects(0, NULL, FALSE,
/// 100, QS_ALLINPUT) until it is WAIT_TIMEOUT: with nothing new in the queue the wait lasts its
/// timeout, then WAIT_TIMEOUT (it used to report input at once, so each flush spun 200 ms).
#[test]
fn msg_wait_times_out() {
    in_own_process(concat!(module_path!(), "::msg_wait_times_out"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        window(ctx);
        let start = std::time::Instant::now();
        assert_eq!(msg_wait(ctx, 50, QS_ALLINPUT), WAIT_TIMEOUT);
        let took = start.elapsed().as_millis();
        // The lower bound is the check (a wait that reported input at once); the upper one is
        // a hang guard only, as a loaded machine stretches the wait (issue 2569).
        assert!((45..60_000).contains(&took), "waited {took} ms");
    });
}

// provenance: wine-informed server/queue.c set_queue_bits
/// Wine: server/queue.c: an expiring SetTimer timer sets QS_TIMER (and a WM_TIMER is made when
/// it is asked for), so a wait for QS_TIMER ends when it is due, not at its own timeout.
#[test]
fn msg_wait_ends_for_a_timer() {
    in_own_process(
        concat!(module_path!(), "::msg_wait_ends_for_a_timer"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let hwnd = window(ctx);
            assert_ne!(
                SetTimer(ctx, hwnd, crate::Uptr(7), 20, Ptr::new(0)).low(),
                0
            );
            // The wait's own timeout (120 s) is past the hang guard (60 s), so a wait the timer
            // didn't end fails it, and a loaded machine that stretches the wait doesn't (issue
            // 2569).
            let start = std::time::Instant::now();
            assert_eq!(msg_wait(ctx, 120_000, QS_TIMER), WAIT_OBJECT_0);
            assert!(
                start.elapsed().as_secs() < 60,
                "the timer didn't end the wait"
            );
            assert_eq!(peek(ctx, PM_REMOVE), Some(WM_TIMER));
            assert!(KillTimer(ctx, hwnd, crate::Uptr(7)));
        },
    );
}

// provenance: wine-informed server/queue.c post_quit_message
/// Wine: server/queue.c post_quit_message sets QS_POSTMESSAGE|QS_ALLPOSTMESSAGE: PostQuitMessage
/// ends a wait for posted messages and is reported by GetQueueStatus.
#[test]
fn quit_is_a_posted_message() {
    in_own_process(
        concat!(module_path!(), "::quit_is_a_posted_message"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            window(ctx);
            PostQuitMessage(ctx, 0);
            assert_eq!(msg_wait(ctx, 0, QS_POSTMESSAGE), WAIT_OBJECT_0);
            assert_eq!(
                GetQueueStatus(ctx, QS_POSTMESSAGE),
                makelong(QS_POSTMESSAGE, QS_POSTMESSAGE)
            );
        },
    );
}

// provenance: wine-informed dlls/win32u/message.c NtUserMsgWaitForMultipleObjectsEx
/// Wine: NtUserMsgWaitForMultipleObjectsEx waits for the handles with the queue last: a
/// signalled handle is reported before a waiting message (WAIT_OBJECT_0 + its index), and more
/// than 63 handles is WAIT_FAILED with ERROR_INVALID_PARAMETER.
#[test]
fn handles_come_before_the_queue() {
    in_own_process(
        concat!(module_path!(), "::handles_come_before_the_queue"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let hwnd = window(ctx);
            let unset = crate::kernel32::CreateEventA(ctx, Ptr::new(0), true, false, Ptr::new(0));
            let set = crate::kernel32::CreateEventA(ctx, Ptr::new(0), true, true, Ptr::new(0));
            ctx.memory
                .write::<[u32; 2]>(HANDLES, [unset.to_raw(), set.to_raw()]);
            assert!(PostMessageA(ctx, hwnd, WM_USER, 0, 0));
            let r = MsgWaitForMultipleObjects(ctx, 2, Ptr::new(HANDLES), false, 0, QS_ALLINPUT);
            assert_eq!(r, WAIT_OBJECT_0 + 1);
            let r = MsgWaitForMultipleObjects(ctx, 1, Ptr::new(HANDLES), false, 0, QS_ALLINPUT);
            assert_eq!(
                r,
                WAIT_OBJECT_0 + 1,
                "the queue is the index after the handles"
            );

            set_last_error(DEADBEEF);
            let r = MsgWaitForMultipleObjects(ctx, 64, Ptr::new(HANDLES), false, 0, QS_ALLINPUT);
            assert_eq!(r, 0xffff_ffff);
            assert_eq!(last_error(), 87);
        },
    );
}
