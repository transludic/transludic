//! The host's focus changes are the queue's sent messages (issue 1626); PeekMessage with
//! PM_QS_SENDMESSAGE delivers them, and one waiting holds no SetTimer timer back (issue 1802).
//! Wine: dlls/win32u/message.c peek_message processes sent messages whatever the mask;
//! server/queue.c get_message: timers are looked at whatever sent messages wait.

use crate::{
    Ptr,
    test_util::in_own_process,
    user32::host_focus_tests::{Calls, context, pump, table_window, wndproc},
    user32::*,
};

const WM_ACTIVATEAPP: u32 = 0x001c;
const QS_TIMER: u32 = 0x0010;
const QS_SENDMESSAGE: u32 = 0x0040;
const PM_QS_SENDMESSAGE: u32 = QS_SENDMESSAGE << 16;
const MSGP: u32 = 0x1_0800;

// provenance: wine-informed dlls/win32u/message.c peek_message
#[test]
fn peek_qs_sendmessage_delivers_host_focus() {
    in_own_process(
        concat!(module_path!(), "::peek_qs_sendmessage_delivers_host_focus"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let w = table_window(ctx);
            pump(ctx);
            calls.borrow_mut().clear();
            super::input::inject_host(host::Message::Deactivate);
            assert_ne!(GetQueueStatus(ctx, QS_SENDMESSAGE) >> 16, 0);
            assert!(!PeekMessageA(
                ctx,
                Ptr::new(MSGP),
                HWND::null(),
                0,
                0,
                PM_QS_SENDMESSAGE
            ));
            assert!(
                calls
                    .borrow()
                    .iter()
                    .any(|c| c[..3] == [w, WM_ACTIVATEAPP, 0]),
                "{:x?}",
                calls.borrow()
            );
            assert_eq!(GetQueueStatus(ctx, QS_SENDMESSAGE) >> 16, 0);
        },
    );
}

// provenance: wine-informed server/queue.c get_message
#[test]
fn host_focus_marker_holds_no_timer_back() {
    in_own_process(
        concat!(module_path!(), "::host_focus_marker_holds_no_timer_back"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let w = table_window(ctx);
            pump(ctx);
            assert_ne!(
                SetTimer(ctx, HWND::from_raw(w), crate::Uptr(7), 1, Ptr::new(0)).low(),
                0
            );
            super::input::inject_host(host::Message::Deactivate);
            std::thread::sleep(std::time::Duration::from_millis(30));
            let status = GetQueueStatus(ctx, QS_TIMER | QS_SENDMESSAGE);
            assert_eq!(status >> 16, QS_TIMER | QS_SENDMESSAGE, "{status:08x}");
        },
    );
}
