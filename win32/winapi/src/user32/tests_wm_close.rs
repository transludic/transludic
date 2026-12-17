//! WM_CLOSE (issue 1463): DefWindowProc destroys the window, a window procedure that handles
//! WM_CLOSE itself keeps it, and a dialog's DefDlgProc turns it into WM_COMMAND(IDCANCEL) and
//! keeps it. Expected values: MS docs WM_CLOSE ("By default, the DefWindowProc function calls
//! the DestroyWindow function"); Wine dlls/win32u/defwnd.c default_window_proc (WM_CLOSE:
//! NtUserDestroyWindow), dlls/user32/defdlg.c DEFDLG_Proc (WM_CLOSE: PostMessage WM_COMMAND
//! IDCANCEL); Wine user32 tests cursoricon.c 465-468 (the child's window ends on WM_CLOSE).

use std::{cell::Cell, rc::Rc};

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, in_own_process},
    user32::host_focus_tests::{context, table_window},
    user32::*,
};

const WM_CLOSE: u32 = 0x0010;
const WM_COMMAND: u32 = 0x0111;
const IDCANCEL: u32 = 2;
const PEEKED: u32 = 0x1_0800;

#[test]
fn wm_close() {
    in_own_process(concat!(module_path!(), "::wm_close"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        // The window procedure (and dialog procedure): the kept window's WM_CLOSE is handled
        // (0), a dialog's messages aren't (FALSE: DefDlgProc's), the rest DefWindowProcA's.
        let keep = Rc::new(Cell::new(0u32));
        let kept = keep.clone();
        ON_CALLBACK.with(|c| {
            *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
                ctx.cpu.regs.eax =
                    if super::dialog::has_info(a[0]) || (a[1] == WM_CLOSE && a[0] == kept.get()) {
                        0
                    } else {
                        let m = <Result<WM, u32> as FromABIParam>::from_abi(a[1]);
                        DefWindowProcA(ctx, HWND::from_raw(a[0]), m, a[2], a[3])
                    };
            }))
        });

        let plain = HWND::from_raw(table_window(ctx));
        assert!(IsWindow(ctx, plain));
        assert_eq!(SendMessageA(ctx, plain, WM_CLOSE, 0, 0), 0);
        assert!(!IsWindow(ctx, plain));

        let own = HWND::from_raw(table_window(ctx));
        keep.set(own.to_raw());
        assert_eq!(SendMessageA(ctx, own, WM_CLOSE, 0, 0), 0);
        assert!(IsWindow(ctx, own));

        ctx.blocks =
            Box::leak(crate::reserved::with_reserved(ctx.blocks.to_vec()).into_boxed_slice());
        let dlg = CreateDialogParamA(ctx, 0, 0, HWND::null(), CALLBACK_4, 0);
        assert!(!dlg.is_null());
        assert_eq!(SendMessageA(ctx, dlg, WM_CLOSE, 0, 0), 0);
        assert!(IsWindow(ctx, dlg));
        assert!(PeekMessageA(
            ctx,
            Ptr::new(PEEKED),
            HWND::null(),
            WM_COMMAND,
            WM_COMMAND,
            1
        ));
        let m: [u32; 4] = ctx.memory.read(PEEKED);
        assert_eq!(m, [dlg.to_raw(), WM_COMMAND, IDCANCEL, 0]);
    });
}
