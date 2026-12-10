//! IsDialogMessage's keyboard handling (Wine: dlls/user32/dialog.c IsDialogMessageW).

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;
const MSG_AT: u32 = 0x1_0380;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

/// A key IsDialogMessageA takes for its dialog is translated, then dispatched: Wine's
/// IsDialogMessageW ends with TranslateMessage + DispatchMessageW, so a game whose loop hands
/// every message to IsDialogMessage (StarCraft) still gets its WM_CHAR (issue 1163). The
/// dialog navigation keys aren't translated.
#[test]
fn is_dialog_message_translates_keys() {
    in_own_process(
        concat!(module_path!(), "::is_dialog_message_translates_keys"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let c2 = calls.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
                    c2.borrow_mut().push((a[1], a[2]));
                    let msg = <Result<WM, u32> as FromABIParam>::from_abi(a[1]);
                    ctx.cpu.regs.eax = DefWindowProcA(ctx, HWND::from_raw(a[0]), msg, a[2], a[3]);
                }))
            });
            crate::guest::write_bytes(&mut ctx.memory, STR, b"dlg\0");
            let wcx: [u32; 12] = [48, 0x3, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, STR, 0];
            ctx.memory.write(WCX, wcx);
            assert_ne!(RegisterClassExA(ctx, WCX), 0);
            let dlg = CreateWindowExA(
                ctx,
                0,
                Ptr::new(STR),
                Ptr::new(0),
                0x8000_0000,
                0,
                0,
                CW::from_abi(16),
                CW::from_abi(16),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!dlg.is_null());
            calls.borrow_mut().clear();

            // WM_KEYDOWN 'A' (lParam: scan code 0x1e, repeat 1).
            ctx.memory
                .write::<[u32; 7]>(MSG_AT, [dlg.to_raw(), 0x0100, 0x41, 0x001e_0001, 0, 0, 0]);
            assert!(IsDialogMessageA(ctx, dlg, Ptr::new(MSG_AT)));
            assert!(
                calls
                    .borrow()
                    .iter()
                    .any(|&(m, w)| m == 0x0100 && w == 0x41),
                "the WM_KEYDOWN wasn't dispatched"
            );
            // The WM_CHAR TranslateMessage posted (PM_REMOVE, WM_CHAR only).
            const PEEKED: u32 = 0x1_0800;
            assert!(
                PeekMessageA(ctx, Ptr::new(PEEKED), HWND::null(), 0x0102, 0x0102, 1),
                "no WM_CHAR posted"
            );
            let m: [u32; 7] = ctx.memory.read(PEEKED);
            assert_eq!([m[0], m[1], m[2]], [dlg.to_raw(), 0x0102, u32::from(b'a')]);

            // Enter and Escape: Wine's IsDialogMessageW handles them (WM_COMMAND IDOK/IDCANCEL
            // when WM_GETDLGCODE, here DefWindowProcA's 0, doesn't ask for them) and returns
            // before TranslateMessage, so no WM_CHAR 0d/1b (issue 1173).
            for (vk, scan) in [(0x0d, 0x1c), (0x1b, 0x01)] {
                ctx.memory.write::<[u32; 7]>(
                    MSG_AT,
                    [dlg.to_raw(), 0x0100, vk, (scan << 16) | 1, 0, 0, 0],
                );
                assert!(IsDialogMessageA(ctx, dlg, Ptr::new(MSG_AT)));
                assert!(
                    !PeekMessageA(ctx, Ptr::new(PEEKED), HWND::null(), 0x0102, 0x0102, 1),
                    "a WM_CHAR posted for vk {vk:#x}"
                );
            }
        },
    );
}
