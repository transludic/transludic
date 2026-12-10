//! Dialogs against Wine: expected values from Wine 12 (wtrace recordings, run under Wine 12) and
//! from Wine's implementation (dlls/user32/dialog.c), cited per test.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

// provenance: clean (Wine 12 wtrace recording, issue 0812) + wine-informed dlls/user32/dialog.c EndDialog (LGPL-2.1-or-later)
/// EndDialog on a window that isn't a dialog is FALSE: a fresh STATIC window, with results 0, 1,
/// 2 and 0x455 (Wine 12 recorded, issue 0812; dlls/user32/dialog.c EndDialog's
/// DIALOG_get_info check). A dialog CreateDialogParam made: TRUE, and it is hidden.
#[test]
fn end_dialog() {
    in_own_process(concat!(module_path!(), "::end_dialog"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        ON_CALLBACK.with(|c| {
            *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, _a| {
                ctx.cpu.regs.eax = 1;
            }))
        });
        let class = STR;
        crate::guest::write_bytes(&mut ctx.memory, class, b"static\0");
        let stat = CreateWindowExA(
            ctx,
            0,
            Ptr::new(class),
            Ptr::new(0),
            0x8000_0000,
            0,
            0,
            CW::from_abi(10),
            CW::from_abi(10),
            HWND::null(),
            0,
            0x40_0000,
            Ptr::new(0),
        );
        assert!(!stat.is_null());
        for result in [0, 1, 2, 0x455] {
            assert!(!EndDialog(ctx, stat, result), "{result:#x}");
        }
        assert!(!EndDialog(ctx, HWND::from_raw(0xdead_beef), 0));

        let dlg = CreateDialogParamA(ctx, 0x40_0000, 0, HWND::null(), CALLBACK_4, 0);
        assert!(!dlg.is_null());
        ShowWindow(ctx, dlg, 5);
        assert!(IsWindowVisible(ctx, dlg));
        assert!(EndDialog(ctx, dlg, 1));
        assert!(!IsWindowVisible(ctx, dlg));
    });
}
