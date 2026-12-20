//! A window procedure address that isn't code (a program's bad CreateDialogParam DLGPROC or
//! SetWindowLong(GWL_WNDPROC)): calling it is 0, logged with bad_pointer, not a host panic
//! (Windows faults in the program; a panic here aborts the wasm build).

use crate::{
    test_util::{context_of, in_own_process},
    user32::*,
};

#[test]
fn bad_window_procedure_is_not_a_panic() {
    in_own_process(
        concat!(module_path!(), "::bad_window_procedure_is_not_a_panic"),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let ctx = &mut ctx;
            // WM_INITDIALOG goes to the procedure at once.
            let dlg = CreateDialogParamA(ctx, 0, 0, HWND::null(), 0x00de_ad00, 0);
            assert!(!dlg.is_null());
            // (WM_USER + 0x10: 0x0400 is DM_GETDEFID, which DefDlgProc answers.)
            assert_eq!(SendMessageA(ctx, dlg, 0x0410, 1, 2), 0);
        },
    );
}
