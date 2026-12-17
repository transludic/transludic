//! MsgWaitForMultipleObjects(Ex) and GetQueueStatus after the uiqs review (issue 1301's
//! round-1 findings): standard and unwaitable handles, MWMO_WAITALL with the queue, QS_TOUCH and
//! QS_POINTER, and QS_PAINT's changed bit on each window's paint start. Expected values from
//! Wine's implementation (dlls/win32u/message.c NtUserMsgWaitForMultipleObjectsEx,
//! server/queue.c, include/winuser.h), cited per test.
//!
//! Each test runs in a process of its own (user32's state is the process's).

use super::queue_status_tests::{context, makelong, peek, window};
use crate::{
    Ptr,
    kernel32::{CreateEventA, WaitForSingleObject, last_error, set_last_error},
    test_util::in_own_process,
    user32::*,
};

const WM_PAINT: u32 = 0x000f;
const WM_USER: u32 = 0x0400;
const PM_REMOVE: u32 = 1;
const MWMO_WAITALL: u32 = 1;
const WAIT_OBJECT_0: u32 = 0;
const WAIT_TIMEOUT: u32 = 0x102;
const DEADBEEF: u32 = 0xdead_beef;
const QS_PAINT: u32 = 0x0020;
const QS_POSTMESSAGE: u32 = 0x0008;
const QS_ALLINPUT: u32 = 0x04ff;
const RDW_INTERNALPAINT: u32 = 0x0002;
const STD_INPUT_HANDLE: u32 = 0xffff_fff6;
const HANDLES: u32 = 0x1_0a00;

// provenance: wine-informed dlls/win32u/message.c NtUserMsgWaitForMultipleObjectsEx
/// Wine: NtUserMsgWaitForMultipleObjectsEx passes each handle through normalize_std_handle, so
/// STD_INPUT_HANDLE is the process's standard input, not an invalid handle: a poll with it is
/// WAIT_TIMEOUT, not WAIT_FAILED. A handle that isn't waitable here (faked!: never signalled)
/// keeps the others' indexes: a signalled event after it is WAIT_OBJECT_0 + its own index.
#[test]
fn std_and_unwaitable_handles() {
    in_own_process(
        concat!(module_path!(), "::std_and_unwaitable_handles"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            window(ctx);
            ctx.memory.write::<u32>(HANDLES, STD_INPUT_HANDLE);
            set_last_error(DEADBEEF);
            let r = MsgWaitForMultipleObjects(ctx, 1, Ptr::new(HANDLES), false, 0, QS_ALLINPUT);
            assert_eq!(r, WAIT_TIMEOUT);
            assert_eq!(last_error(), DEADBEEF);

            let set = CreateEventA(ctx, Ptr::new(0), true, true, Ptr::new(0));
            ctx.memory
                .write::<[u32; 2]>(HANDLES, [STD_INPUT_HANDLE, set.to_raw()]);
            let r = MsgWaitForMultipleObjects(ctx, 2, Ptr::new(HANDLES), false, 0, QS_ALLINPUT);
            assert_eq!(r, WAIT_OBJECT_0 + 1);
        },
    );
}

// provenance: wine-informed dlls/win32u/message.c NtUserMsgWaitForMultipleObjectsEx
/// Wine: the queue is the last handle of the wait, so MWMO_WAITALL waits for every handle AND
/// queue input: a signalled auto-reset event with no input is WAIT_TIMEOUT and stays signalled;
/// input with an unsignalled event is WAIT_TIMEOUT too (never WAIT_OBJECT_0 + nCount); both
/// together are WAIT_OBJECT_0, and the event is then taken (reset).
#[test]
fn wait_all_includes_the_queue() {
    in_own_process(
        concat!(module_path!(), "::wait_all_includes_the_queue"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let hwnd = window(ctx);
            let auto = CreateEventA(ctx, Ptr::new(0), false, true, Ptr::new(0));
            ctx.memory.write::<u32>(HANDLES, auto.to_raw());
            let r = MsgWaitForMultipleObjectsEx(
                ctx,
                1,
                Ptr::new(HANDLES),
                0,
                QS_ALLINPUT,
                MWMO_WAITALL,
            );
            assert_eq!(r, WAIT_TIMEOUT, "all handles but no input");
            assert_eq!(
                WaitForSingleObject(ctx, auto, 0),
                WAIT_OBJECT_0,
                "the event stayed set"
            );

            assert!(PostMessageA(ctx, hwnd, WM_USER, 0, 0));
            let r = MsgWaitForMultipleObjectsEx(
                ctx,
                1,
                Ptr::new(HANDLES),
                0,
                QS_ALLINPUT,
                MWMO_WAITALL,
            );
            assert_eq!(r, WAIT_TIMEOUT, "input but not every handle");

            assert!(PostMessageA(ctx, hwnd, WM_USER, 0, 0));
            assert!(crate::kernel32::SetEvent(ctx, auto));
            let r = MsgWaitForMultipleObjectsEx(
                ctx,
                1,
                Ptr::new(HANDLES),
                0,
                QS_ALLINPUT,
                MWMO_WAITALL,
            );
            assert_eq!(r, WAIT_OBJECT_0);
            assert_eq!(
                WaitForSingleObject(ctx, auto, 0),
                WAIT_TIMEOUT,
                "the wait took the event"
            );
        },
    );
}

// provenance: wine-data include/winuser.h QS_TOUCH QS_POINTER QS_ALLINPUT
/// Wine: include/winuser.h QS_INPUT has QS_TOUCH (0x800) and QS_POINTER (0x1000), so the
/// QS_ALLINPUT of a Win8+ SDK build is 0x1cff: GetQueueStatus takes it (NtUserGetQueueStatus
/// refuses only bits outside QS_ALLINPUT|QS_ALLPOSTMESSAGE|QS_SMRESULT).
#[test]
fn touch_and_pointer_are_input() {
    in_own_process(
        concat!(module_path!(), "::touch_and_pointer_are_input"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let hwnd = window(ctx);
            assert!(PostMessageA(ctx, hwnd, WM_USER, 0, 0));
            set_last_error(DEADBEEF);
            assert_eq!(
                GetQueueStatus(ctx, 0x1cff),
                makelong(QS_POSTMESSAGE, QS_POSTMESSAGE)
            );
            assert_eq!(last_error(), DEADBEEF);
        },
    );
}

// provenance: wine-informed server/queue.c inc_queue_paint_count
/// Wine: server/window.c inc_window_paint_count -> inc_queue_paint_count sets QS_PAINT's
/// changed bit on each window's 0 -> 1, seen or not: a window validated and invalidated again
/// with no status read between ends a wait for new QS_PAINT (no MWMO_INPUTAVAILABLE).
#[test]
fn paint_start_sets_the_changed_bit() {
    in_own_process(
        concat!(module_path!(), "::paint_start_sets_the_changed_bit"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let hwnd = window(ctx);
            assert!(InvalidateRect(ctx, hwnd, Ptr::new(0), false));
            assert_eq!(GetQueueStatus(ctx, QS_PAINT), makelong(QS_PAINT, QS_PAINT));
            assert_eq!(GetQueueStatus(ctx, QS_PAINT), makelong(0, QS_PAINT));
            assert!(ValidateRect(ctx, hwnd, Ptr::new(0)));
            assert!(InvalidateRect(ctx, hwnd, Ptr::new(0), false));
            let r = MsgWaitForMultipleObjects(ctx, 0, Ptr::new(0), false, 0, QS_PAINT);
            assert_eq!(r, WAIT_OBJECT_0);
        },
    );
}

// provenance: wine-informed server/queue.c get_queue_status
/// Wine: get_queue_status only reads the bits; the internal paint (RDW_INTERNALPAINT) is
/// cleared when WM_PAINT is fetched (server/window.c get_update_region via get_message): status
/// reads before PeekMessage still leave its WM_PAINT.
#[test]
fn status_reads_leave_the_internal_paint() {
    in_own_process(
        concat!(module_path!(), "::status_reads_leave_the_internal_paint"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let hwnd = window(ctx);
            assert!(RedrawWindow(ctx, hwnd, 0, 0, RDW_INTERNALPAINT));
            assert_eq!(GetQueueStatus(ctx, QS_PAINT) >> 16, QS_PAINT);
            assert_eq!(GetQueueStatus(ctx, QS_PAINT) >> 16, QS_PAINT);
            assert_eq!(peek(ctx, PM_REMOVE), Some(WM_PAINT));
        },
    );
}

static PULSED_EVENT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Pulses PULSED_EVENT once, from the message pump: as another thread would while this one
/// runs a timer callback between its looks at the handles.
fn pulse_once(ctx: &mut runtime::Context) {
    let h = PULSED_EVENT.swap(0, std::sync::atomic::Ordering::SeqCst);
    if h != 0 {
        assert!(crate::kernel32::PulseEvent(ctx, crate::HANDLE::from_raw(h)));
    }
}

// provenance: wine-informed dlls/win32u/message.c NtUserMsgWaitForMultipleObjectsEx
/// The thread waits on the event for the whole call (Wine: one server select over the handles
/// and the queue), so a PulseEvent while it pumps (runs timer callbacks) releases it (Wine:
/// server/event.c event_op PULSE_EVENT). It used to count as a waiter only within each slice of the
/// wait and missed the pulse.
#[test]
fn a_pulse_while_pumping_ends_the_wait() {
    in_own_process(
        concat!(module_path!(), "::a_pulse_while_pumping_ends_the_wait"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            ctx.thread_id = super::message::MAIN_THREAD_ID;
            window(ctx);
            let ev = CreateEventA(ctx, Ptr::new(0), false, false, Ptr::new(0));
            ctx.memory.write::<u32>(HANDLES, ev.to_raw());
            PULSED_EVENT.store(ev.to_raw(), std::sync::atomic::Ordering::SeqCst);
            super::message::add_pump_hook(pulse_once);
            let r = MsgWaitForMultipleObjects(ctx, 1, Ptr::new(HANDLES), false, 500, 0);
            assert_eq!(r, WAIT_OBJECT_0);
            assert_eq!(WaitForSingleObject(ctx, ev, 0), WAIT_TIMEOUT);
        },
    );
}
