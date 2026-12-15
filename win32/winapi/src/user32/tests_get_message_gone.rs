//! GetMessage filtered on a window that a message sent during the wait destroys returns -1
//! with ERROR_INVALID_WINDOW_HANDLE (issue 1803: it looped forever). Wine: server/queue.c
//! get_message checks the filter window on each request (get_user_full_handle of a gone
//! window: STATUS_INVALID_HANDLE); dlls/win32u/message.c NtUserGetMessage returns -1.

use runtime::Context;

use crate::{
    Ptr,
    kernel32::last_error,
    test_util::{ON_CALLBACK, in_own_process},
    user32::host_focus_tests::{context, pump, table_window},
    user32::*,
};

const WM_NCCREATE: u32 = 0x0081;
const WM_ACTIVATEAPP: u32 = 0x001c;
const MSGP: u32 = 0x1_0800;

// provenance: wine-informed server/queue.c get_message
#[test]
fn filtered_get_message_window_destroyed_while_waiting() {
    in_own_process(
        concat!(
            module_path!(),
            "::filtered_get_message_window_destroyed_while_waiting"
        ),
        || {
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_secs(20));
                eprintln!("deadlocked: GetMessage never returned");
                std::process::exit(3);
            });
            let mut ctx = context();
            let ctx = &mut ctx;
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
                    if a[1] == WM_ACTIVATEAPP && a[2] == 0 {
                        DestroyWindow(ctx, HWND::from_raw(a[0]));
                    }
                    ctx.cpu.regs.eax = (a[1] == WM_NCCREATE) as u32;
                }))
            });
            let w = table_window(ctx);
            pump(ctx);
            // The page loses the focus: WM_ACTIVATEAPP(FALSE), sent inside GetMessage, destroys
            // the window the loop waits on.
            super::input::inject_host(host::Message::Deactivate);
            let ret = GetMessageA(ctx, Ptr::new(MSGP), HWND::from_raw(w), 0, 0);
            assert_eq!(ret, -1);
            assert_eq!(last_error(), 1400);
            assert!(!IsWindow(ctx, HWND::from_raw(w)));
        },
    );
}
