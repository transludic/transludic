//! GetWindowInfo, ported from Wine's dlls/user32/tests/win.c test_window_info and
//! verify_window_info: each field matches the query it mirrors; hwnd 0 fails with
//! ERROR_INVALID_WINDOW_HANDLE.

use crate::{Ptr, test_util::in_own_process, user32::*};

#[test]
fn get_window_info_matches_queries() {
    in_own_process(
        concat!(module_path!(), "::get_window_info_matches_queries"),
        || {
            let mut ctx = crate::test_util::context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let ctx = &mut ctx;
            let info = 0x1_9000;
            // Wine: hwnd 0 with a buffer fails, ERROR_INVALID_WINDOW_HANDLE.
            crate::kernel32::set_last_error(0xdead_beef);
            assert!(!GetWindowInfo(ctx, HWND::null(), info));
            assert_eq!(crate::kernel32::last_error(), 1400);
            assert!(!GetWindowInfo(ctx, HWND::from_raw(0x7777), info));
            crate::guest::write_bytes(&mut ctx.memory, 0x1_8000, b"static\0");
            // WS_POPUP | WS_CAPTION | WS_VISIBLE.
            let w = CreateWindowExA(
                ctx,
                0,
                Ptr::new(0x1_8000),
                Ptr::new(0),
                0x80c0_0000 | 0x1000_0000,
                10,
                20,
                crate::FromABIParam::from_abi(200),
                crate::FromABIParam::from_abi(100),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!w.is_null());
            // A NULL WINDOWINFO: FALSE (Wine's !info check).
            assert!(!GetWindowInfo(ctx, w, 0));
            ctx.memory.write::<u32>(info, 60);
            assert!(GetWindowInfo(ctx, w, info));
            let (rw, rc) = (0x1_a000, 0x1_a010);
            assert!(GetWindowRect(ctx, w, Ptr::new(rw)));
            assert!(GetClientRect(ctx, w, Ptr::new(rc)));
            MapWindowPoints(ctx, w, HWND::null(), Ptr::new(rc), 2);
            let rect = |ctx: &mut runtime::Context, at: u32| ctx.memory.read::<[i32; 4]>(at);
            let (window, client) = (rect(ctx, rw), rect(ctx, rc));
            assert_eq!(rect(ctx, info + 4), window, "rcWindow");
            assert_eq!(rect(ctx, info + 20), client, "rcClient");
            assert_eq!(
                ctx.memory.read::<u32>(info + 36),
                GetWindowLongA(ctx, w, -16),
                "dwStyle"
            );
            assert_eq!(
                ctx.memory.read::<u32>(info + 40),
                GetWindowLongA(ctx, w, -20),
                "dwExStyle"
            );
            let status = if GetActiveWindow(ctx) == w { 1 } else { 0 };
            assert_eq!(ctx.memory.read::<u32>(info + 44), status, "dwWindowStatus");
            let [wl, _, _, wb] = window;
            let [cl, _, _, cb] = client;
            assert_eq!(
                ctx.memory.read::<i32>(info + 48),
                cl - wl,
                "cxWindowBorders"
            );
            assert_eq!(
                ctx.memory.read::<i32>(info + 52),
                wb - cb,
                "cyWindowBorders"
            );
            assert_eq!(
                u32::from(ctx.memory.read::<u16>(info + 56)),
                GetClassLongA(ctx, w, -32) & 0xffff,
                "atomWindowType"
            );
            assert_eq!(
                ctx.memory.read::<u16>(info + 58),
                0x0400,
                "wCreatorVersion (XP)"
            );
            assert_eq!(ctx.memory.read::<u32>(info), 60, "cbSize left alone");
            // A pointer into the null page: FALSE, nothing written (Windows faults there), and
            // not blamed on the window (refused as a bad pointer before the window is looked at).
            crate::kernel32::set_last_error(0xdead_beef);
            assert!(!GetWindowInfo(ctx, w, 0x10), "null-page pwi");
            assert_ne!(
                crate::kernel32::last_error(),
                1400,
                "not ERROR_INVALID_WINDOW_HANDLE"
            );
            assert_eq!(
                ctx.memory.read::<[u8; 60]>(0x10),
                [0u8; 60],
                "null page untouched"
            );
        },
    );
}
