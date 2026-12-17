//! GetCursorInfo reports the global cursor (the foreground thread input's), not the caller's:
//! Wine 12 dlls/win32u/input.c NtUserGetCursorInfo (get_shared_input(0)). Expected values from
//! Wine's dlls/user32/tests/cursoricon.c test_SetCursor (lines 2451-2458, 2497-2504): without a
//! window, SetCursor changes GetCursor but GetCursorInfo's hCursor stays the global cursor; and
//! from NtUserGetCursorInfo with no foreground input (hCursor NULL, CURSOR_SHOWING).

use crate::{
    Ptr,
    user32::host_focus_tests::{Calls, context, pump, table_window, wndproc},
    user32::*,
};

const INFO: u32 = 0x1_2000;
const CURSOR_SHOWING: u32 = 1;
const IDC_ARROW: u32 = 32512;

/// GetCursorInfo's (hCursor, flags).
fn info(ctx: &mut runtime::Context) -> (u32, u32) {
    ctx.memory.write::<u32>(INFO, 20); // cbSize
    assert!(GetCursorInfo(ctx, INFO));
    (
        ctx.memory.read::<u32>(INFO + 8),
        ctx.memory.read::<u32>(INFO + 4),
    )
}

#[test]
fn global_cursor_without_window() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::global_cursor_without_window"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            assert!(GetForegroundWindow(ctx).is_null());
            let global = info(ctx);
            assert_eq!(global, (0, CURSOR_SHOWING), "no foreground input");
            let arrow = LoadCursorA(ctx, 0, Ptr::new(IDC_ARROW));
            SetCursor(ctx, arrow);
            assert_eq!(GetCursor(ctx), arrow);
            // "global cursor doesn't change since we don't have a window" (cursoricon.c 2458).
            assert_eq!(info(ctx), global);
            // A refused handle (cursoricon.c 2497-2504): still the global cursor.
            assert_eq!(SetCursor(ctx, 0xbadbad), 0);
            assert_eq!(info(ctx), global);
            // ShowCursor's count is the foreground input's: none, so CURSOR_SHOWING.
            ShowCursor(ctx, false);
            assert_eq!(info(ctx).1, CURSOR_SHOWING);
            assert!(!GetCursorInfo(ctx, 0));
        },
    );
}

#[test]
fn global_cursor_is_foreground_inputs() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::global_cursor_is_foreground_inputs"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let w = table_window(ctx);
            pump(ctx);
            assert_eq!(GetForegroundWindow(ctx).to_raw(), w);
            let arrow = LoadCursorA(ctx, 0, Ptr::new(IDC_ARROW));
            SetCursor(ctx, arrow);
            assert_eq!(info(ctx), (arrow, CURSOR_SHOWING));
            ShowCursor(ctx, false);
            assert_eq!(info(ctx), (arrow, 0));
        },
    );
}
