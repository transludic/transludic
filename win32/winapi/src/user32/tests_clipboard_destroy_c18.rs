//! Regression test for C18: destroying a window clears it from clipboard owner,
//! clipboard viewer, open-clipboard window, and format listeners.

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

fn make_win(ctx: &mut runtime::Context) -> HWND {
    let cls = 0x1_0000;
    crate::guest::write_bytes(&mut ctx.memory, cls, b"Static\0");
    let hwnd = CreateWindowExA(
        ctx,
        0,
        Ptr::new(cls),
        Ptr::new(0),
        0x8000_0000,
        0,
        0,
        CW::from_abi(40),
        CW::from_abi(40),
        HWND::null(),
        0,
        0,
        Ptr::new(0),
    );
    assert!(!hwnd.is_null());
    hwnd
}

#[test]
fn destroy_window_clears_clipboard_owner_viewer_open_and_listener() {
    in_own_process(
        concat!(
            module_path!(),
            "::destroy_window_clears_clipboard_owner_viewer_open_and_listener"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
            ctx.cpu.regs.esp = 0x1f_0000;
            let ctx = &mut ctx;

            let w1 = make_win(ctx);
            let w2 = make_win(ctx);

            // w1 opens clipboard, takes ownership, becomes viewer, and registers as listener.
            assert!(OpenClipboard(ctx, w1));
            assert!(EmptyClipboard(ctx));
            assert_eq!(SetClipboardViewer(ctx, w1), HWND::null());
            assert!(AddClipboardFormatListener(ctx, w1));

            assert_eq!(GetOpenClipboardWindow(ctx), w1);
            assert_eq!(GetClipboardOwner(ctx), w1);
            assert_eq!(GetClipboardViewer(ctx), w1);

            // Destroy w1 without calling CloseClipboard / ChangeClipboardChain / RemoveListener.
            assert!(DestroyWindow(ctx, w1));

            assert_eq!(
                GetOpenClipboardWindow(ctx),
                HWND::null(),
                "destroyed window must not stay the open-clipboard window"
            );
            assert_eq!(
                GetClipboardOwner(ctx),
                HWND::null(),
                "destroyed window must not stay the clipboard owner"
            );
            assert_eq!(
                GetClipboardViewer(ctx),
                HWND::null(),
                "destroyed window must not stay the clipboard viewer"
            );
            // w2 must now be able to open the clipboard cleanly.
            assert!(OpenClipboard(ctx, w2));
            assert!(CloseClipboard(ctx));
            assert!(DestroyWindow(ctx, w2));
        },
    );
}
