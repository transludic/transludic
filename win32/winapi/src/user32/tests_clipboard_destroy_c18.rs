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

/// R23: destroying a clipboard owner that holds delayed-render formats (`h == 0`) sends
/// `WM_RENDERALLFORMATS` before `WM_DESTROY` so the rendered data survives destruction.
#[test]
fn destroy_clipboard_owner_sends_wm_renderallformats() {
    use std::cell::Cell;

    use crate::test_util::{CALLBACK_4, ON_CALLBACK};

    const WM_RENDERALLFORMATS: u32 = 0x0306;
    const CF_TEXT: u32 = 1;

    in_own_process(
        concat!(
            module_path!(),
            "::destroy_clipboard_owner_sends_wm_renderallformats"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
            ctx.cpu.regs.esp = 0x1f_0000;
            let ctx = &mut ctx;

            thread_local! {
                static RENDERED: Cell<bool> = const { Cell::new(false) };
            }
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(|ctx: &mut runtime::Context, _addr, args| {
                    let hwnd = args[0];
                    let msg = args[1];
                    let w = args[2];
                    let l = args[3];
                    if msg == WM_RENDERALLFORMATS {
                        RENDERED.with(|r| r.set(true));
                        if OpenClipboard(ctx, HWND::from_raw(hwnd)) {
                            let hmem = crate::kernel32::GlobalAlloc(
                                ctx,
                                crate::FromABIParam::from_abi(0x0042),
                                16,
                            );
                            let p = crate::kernel32::GlobalLock(ctx, hmem);
                            crate::guest::write_bytes(&mut ctx.memory, p, b"rendered\0");
                            crate::kernel32::GlobalUnlock(ctx, hmem);
                            SetClipboardData(ctx, CF_TEXT, hmem);
                            CloseClipboard(ctx);
                        }
                        ctx.cpu.regs.eax = 0;
                        return;
                    }
                    ctx.cpu.regs.eax =
                        DefWindowProcA(ctx, HWND::from_raw(hwnd), msg.try_into(), w, l);
                }));
            });

            let cls = 0x1_0100;
            crate::guest::write_bytes(&mut ctx.memory, cls, b"ClipRenderCls\0");
            let wc = 0x1_0200;
            ctx.memory
                .write::<[u32; 12]>(wc, [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, cls, 0]);
            assert_ne!(RegisterClassExA(ctx, wc), 0);

            let owner = CreateWindowExA(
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
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!owner.is_null());

            assert!(OpenClipboard(ctx, owner));
            assert!(EmptyClipboard(ctx));
            // Register CF_TEXT with delayed rendering (hMem == 0).
            assert_eq!(SetClipboardData(ctx, CF_TEXT, 0), 0);
            assert!(CloseClipboard(ctx));

            RENDERED.with(|r| r.set(false));
            assert!(DestroyWindow(ctx, owner));
            assert!(
                RENDERED.with(|r| r.get()),
                "destroying clipboard owner with delayed format must send WM_RENDERALLFORMATS"
            );

            // The rendered clipboard data must remain available after owner destruction.
            let reader = make_win(ctx);
            assert!(OpenClipboard(ctx, reader));
            let hdata = GetClipboardData(ctx, CF_TEXT);
            assert_ne!(hdata, 0, "rendered CF_TEXT data must survive owner destroy");
            let ptr = crate::kernel32::GlobalLock(ctx, hdata);
            let got = crate::guest::bytes(&ctx.memory, ptr, 8).unwrap_or(&[]);
            assert_eq!(got, b"rendered");
            crate::kernel32::GlobalUnlock(ctx, hdata);
            assert!(CloseClipboard(ctx));
            assert!(DestroyWindow(ctx, reader));
        },
    );
}
