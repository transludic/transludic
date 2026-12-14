//! The foreground lock while another application has the foreground (issue 1799): after the
//! host's focus loss, a program's SetForegroundWindow of a window that was the foreground one
//! fails with ERROR_ACCESS_DENIED and sends nothing; the user switching back still activates it.
//! Wine: server/queue.c DECL_HANDLER(set_foreground_window) (a process that isn't the foreground
//! one, with no newer input, is refused for a window made foreground before).

use crate::{
    kernel32::{last_error, set_last_error},
    user32::host_focus_tests::{Calls, context, pump, table_window, wndproc},
    user32::*,
};

const WM_ACTIVATEAPP: u32 = 0x001c;
const ERROR_ACCESS_DENIED: u32 = 5;

// provenance: wine-informed server/queue.c DECL_HANDLER(set_foreground_window)
#[test]
fn set_foreground_refused_after_host_loss() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::set_foreground_refused_after_host_loss"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let w = table_window(ctx);
            pump(ctx);
            assert_eq!(GetForegroundWindow(ctx).to_raw(), w);

            super::input::inject_host(host::Message::Deactivate);
            pump(ctx);
            assert_ne!(GetForegroundWindow(ctx).to_raw(), w);

            calls.borrow_mut().clear();
            set_last_error(0xdead_beef);
            assert!(!SetForegroundWindow(ctx, HWND::from_raw(w)));
            assert_eq!(last_error(), ERROR_ACCESS_DENIED);
            pump(ctx);
            assert_ne!(GetForegroundWindow(ctx).to_raw(), w);
            assert!(GetActiveWindow(ctx).is_null());
            assert!(
                !calls.borrow().iter().any(|c| c[1] == WM_ACTIVATEAPP),
                "{:x?}",
                calls.borrow()
            );

            // The user switches back: the window is activated as before.
            calls.borrow_mut().clear();
            super::input::inject_host(host::Message::Activate);
            pump(ctx);
            assert!(calls.borrow().contains(&[w, WM_ACTIVATEAPP, 1, 0]));
            assert_eq!(GetForegroundWindow(ctx).to_raw(), w);
            // Back in the foreground, the program may set it again.
            assert!(SetForegroundWindow(ctx, HWND::from_raw(w)));
        },
    );
}

// provenance: wine-informed server/queue.c DECL_HANDLER(set_foreground_window)
/// A window first shown during the blur (a launcher's game window, a MessageBox) doesn't take
/// the foreground either (Microsoft's per-process rule; Wine's once-per-window pass isn't
/// followed); the return activates the window active at the loss.
#[test]
fn window_first_shown_in_background_stays_inactive() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::window_first_shown_in_background_stays_inactive"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let w = table_window(ctx);
            pump(ctx);
            super::input::inject_host(host::Message::Deactivate);
            pump(ctx);

            calls.borrow_mut().clear();
            let w2 = table_window(ctx);
            pump(ctx);
            assert_ne!(GetForegroundWindow(ctx).to_raw(), w2);
            set_last_error(0xdead_beef);
            assert!(!SetForegroundWindow(ctx, HWND::from_raw(w2)));
            assert_eq!(last_error(), ERROR_ACCESS_DENIED);
            assert!(
                !calls
                    .borrow()
                    .iter()
                    .any(|c| c[1] == WM_ACTIVATEAPP && c[2] == 1),
                "{:x?}",
                calls.borrow()
            );

            super::input::inject_host(host::Message::Activate);
            pump(ctx);
            assert_eq!(GetForegroundWindow(ctx).to_raw(), w);
        },
    );
}
