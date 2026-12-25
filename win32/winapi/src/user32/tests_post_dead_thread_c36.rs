//! Regression test for C36 / R29: PostMessage to a window whose owning thread has ended (or
//! has not started) returns FALSE with ERROR_INVALID_WINDOW_HANDLE (1400) instead of silently
//! dropping the message while reporting TRUE.

use crate::{
    test_util::{context_of, in_own_process},
    user32::*,
};

const WM_CLOSE: u32 = 0x0010;
const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;

#[test]
fn post_message_to_window_of_dead_thread_returns_false() {
    in_own_process(
        concat!(
            module_path!(),
            "::post_message_to_window_of_dead_thread_returns_false"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
            ctx.cpu.regs.esp = 0x1f_0000;
            ctx.thread_id = 1;
            let ctx = &mut ctx;

            // Register a window owned by worker thread id 42, which is not alive.
            let hwnd = 0x2_0042;
            let info = WndInfo {
                class: 0xc000,
                wndproc: 0x1234,
                unicode: false,
                style: 0x00cf_0000,
                ex_style: 0,
                parent: 0,
                owner: 0,
                id: 0,
                hinstance: 0,
                userdata: 0,
                extra: vec![],
                rect: crate::RECT::default(),
                visible: false,
                style_hidden: false,
                tid: 42,
            };
            state().windows.borrow_mut().windows.insert(hwnd, info);

            crate::kernel32::set_last_error(0);
            assert!(
                !PostMessageA(ctx, HWND::from_raw(hwnd), WM_CLOSE, 0, 0),
                "PostMessage to a window whose thread is gone must return FALSE"
            );
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_WINDOW_HANDLE);

            crate::kernel32::set_last_error(0);
            assert!(
                !PostMessageW(ctx, HWND::from_raw(hwnd), WM_CLOSE, 0, 0),
                "PostMessageW to a window whose thread is gone must return FALSE"
            );
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_WINDOW_HANDLE);
        },
    );
}
