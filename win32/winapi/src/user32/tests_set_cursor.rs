//! SetCursor of a handle that isn't a cursor, and GetCursor before any SetCursor. Expected
//! values ported from Wine's dlls/user32/tests/cursoricon.c test_SetCursor (cursoricon.c:2494:
//! NULL and ERROR_INVALID_CURSOR_HANDLE for 0xbadbad) and test_initial_cursor (cursoricon.c:754:
//! the IDC_WAIT cursor, last error untouched). Wine: dlls/win32u/cursoricon.c NtUserSetCursor,
//! NtUserGetCursor.

use crate::{
    Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const IDC_WAIT: u32 = 32514;
const IDC_ARROW: u32 = 32512;
const ERROR_INVALID_CURSOR_HANDLE: u32 = 1402;

#[test]
fn get_cursor_before_set_cursor_is_idc_wait() {
    in_own_process(
        concat!(module_path!(), "::get_cursor_before_set_cursor_is_idc_wait"),
        || {
            let mut ctx = context_of(0x10000);
            crate::kernel32::set_last_error(0xdead_beef);
            let wait = LoadCursorA(&mut ctx, 0, Ptr::new(IDC_WAIT));
            assert_eq!(GetCursor(&mut ctx), wait);
            assert_eq!(crate::kernel32::last_error(), 0xdead_beef);
            // The first SetCursor answers the previous cursor, none (Wine: the server's).
            let arrow = LoadCursorA(&mut ctx, 0, Ptr::new(IDC_ARROW));
            assert_eq!(SetCursor(&mut ctx, arrow), 0);
            assert_eq!(GetCursor(&mut ctx), arrow);
        },
    );
}

#[test]
fn set_cursor_of_a_bad_handle_fails() {
    in_own_process(
        concat!(module_path!(), "::set_cursor_of_a_bad_handle_fails"),
        || {
            let mut ctx = context_of(0x10000);
            let arrow = LoadCursorA(&mut ctx, 0, Ptr::new(IDC_ARROW));
            SetCursor(&mut ctx, arrow);
            crate::kernel32::set_last_error(0xdead_beef);
            assert_eq!(SetCursor(&mut ctx, 0x00ba_dbad), 0);
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_CURSOR_HANDLE);
            // The cursor is unchanged.
            assert_eq!(GetCursor(&mut ctx), arrow);
            // NULL hides the cursor and is no error.
            assert_eq!(SetCursor(&mut ctx, 0), arrow);
            assert_eq!(GetCursor(&mut ctx), 0);
        },
    );
}
