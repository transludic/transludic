//! The input method calls Halo's ksimeui.dll makes (issue 0843). There's no IME. The expected
//! values come from Microsoft's documentation (ImmIsIME is FALSE for a layout without an IME;
//! ImmDisableTextFrameService is nonzero on success) and from Wine's dlls/imm32/imm.c (a context's
//! defaults from input_context_init: closed, modes 0, CANDIDATEFORM dwIndex ~0, a
//! COMPOSITIONSTRING of 96 bytes; FALSE/NULL for a handle that isn't a context; ImmGetVirtualKey
//! 0 for a context that took no key, VK_PROCESSKEY without one; ImmSimulateHotKey FALSE with
//! ERROR_CALL_NOT_IMPLEMENTED). None come from this implementation's own output.

use super::*;
use crate::test_util::in_own_process;

fn context() -> Context {
    let ctx = crate::test_util::context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

fn window(hwnd: u32) {
    let info = crate::user32::WndInfo {
        class: 0xc000,
        wndproc: 0x1234,
        unicode: false,
        style: 0,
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
        tid: 0,
    };
    crate::user32::state()
        .windows
        .borrow_mut()
        .windows
        .insert(hwnd, info);
}

fn rd(ctx: &Context, addr: u32) -> u32 {
    ctx.memory.read::<u32>(addr)
}

#[test]
fn ime_path_without_an_ime() {
    in_own_process(concat!(module_path!(), "::ime_path_without_an_ime"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let w = 0x10014;
        window(w);
        let himc = ImmGetContext(ctx, w);
        assert_ne!(himc, 0);

        // ImmIsIME(US English): FALSE.
        assert!(!ImmIsIME(ctx, 0x0409_0409));
        assert!(!ImmIsIME(ctx, 0));
        assert!(ImmDisableTextFrameService(ctx, 0xffff_ffff));

        // ImmLockIMC: the INPUTCONTEXT as input_context_init leaves it.
        let p = ImmLockIMC(ctx, himc);
        assert_ne!(p, 0);
        assert_eq!(rd(ctx, p + 4), 0, "fOpen");
        assert_eq!(
            (rd(ctx, p + 24), rd(ctx, p + 28)),
            (0, 0),
            "conversion, sentence"
        );
        for i in 0..4 {
            assert_eq!(rd(ctx, p + 152 + 32 * i), !0, "cfCandForm[{i}].dwIndex");
        }
        let comp = rd(ctx, p + 280);
        assert_ne!(comp, 0);
        let c = ImmLockIMCC(ctx, comp);
        assert_eq!(rd(ctx, c), 96, "COMPOSITIONSTRING.dwSize");
        // The last unlock of a GMEM_MOVEABLE block: FALSE, NO_ERROR (Wine: imm32 tests
        // imm32.c 2396-2400; kernel32 GlobalUnlock).
        crate::kernel32::set_last_error(0xdeadbeef);
        assert!(!ImmUnlockIMCC(ctx, comp));
        assert_eq!(crate::kernel32::last_error(), 0);
        let (cand, guide) = (rd(ctx, p + 284), rd(ctx, p + 288));
        let (cand, guide) = (ImmLockIMCC(ctx, cand), ImmLockIMCC(ctx, guide));
        assert_eq!(rd(ctx, cand), 144, "CANDIDATEINFO.dwSize");
        assert_eq!(rd(ctx, guide), 28, "GUIDELINE.dwSize");
        assert!(ImmUnlockIMC(ctx, himc));
        assert_eq!(ImmLockIMC(ctx, himc), p, "the same block");
        assert_eq!(ImmLockIMC(ctx, 0x1234), 0);
        assert!(!ImmUnlockIMC(ctx, 0x1234));

        // Open status and conversion modes are kept in the context.
        assert!(!ImmGetOpenStatus(ctx, himc));
        assert!(ImmSetOpenStatus(ctx, himc, true));
        assert!(ImmGetOpenStatus(ctx, himc));
        assert_eq!(rd(ctx, p + 4), 1);
        assert!(ImmSetOpenStatus(ctx, himc, false));
        assert!(!ImmGetOpenStatus(ctx, 0x1234));
        assert!(!ImmSetOpenStatus(ctx, 0x1234, true));
        let (conv, sent) = (0x1000, 0x1004);
        ctx.memory.write::<u32>(conv, 0xdead);
        ctx.memory.write::<u32>(sent, 0xdead);
        assert!(ImmGetConversionStatus(ctx, himc, conv, sent));
        assert_eq!((rd(ctx, conv), rd(ctx, sent)), (0, 0));
        assert!(ImmSetConversionStatus(ctx, himc, 0x9, 0x8));
        assert!(ImmGetConversionStatus(ctx, himc, conv, 0));
        assert_eq!(rd(ctx, conv), 0x9);
        assert!(ImmGetConversionStatus(ctx, himc, 0, sent));
        assert_eq!(rd(ctx, sent), 0x8);
        assert!(!ImmGetConversionStatus(ctx, 0x1234, conv, sent));
        assert!(!ImmSetConversionStatus(ctx, 0x1234, 0, 0));

        // Nothing composed, no candidates.
        assert_eq!(ImmGetCompositionStringA(ctx, himc, 0x800, 0x2000, 64), 0); // GCS_RESULTSTR
        assert_eq!(ImmGetCandidateListA(ctx, himc, 0, 0x2000, 64), 0);

        assert_eq!(ImmGetVirtualKey(ctx, w), 0);
        assert_eq!(ImmGetVirtualKey(ctx, 0xdead0), 0xe5);
        assert_eq!(ImmGetDefaultIMEWnd(ctx, w), 0);

        crate::kernel32::set_last_error(0);
        assert!(!ImmSimulateHotKey(ctx, w, 0x10));
        assert_eq!(crate::kernel32::last_error(), 120);

        // Created contexts: usable, associable, destroyable; the default one isn't destroyed.
        let h2 = ImmCreateContext(ctx);
        assert_ne!(h2, 0);
        assert_ne!(h2, himc);
        assert_ne!(ImmLockIMC(ctx, h2), 0);
        assert_eq!(ImmAssociateContext(ctx, w, h2), himc);
        assert_eq!(ImmGetContext(ctx, w), h2);
        assert_eq!(ImmAssociateContext(ctx, w, himc), h2);
        assert!(ImmDestroyContext(ctx, h2));
        assert!(!ImmDestroyContext(ctx, h2));
        assert!(!ImmDestroyContext(ctx, himc));
        assert_eq!(ImmLockIMC(ctx, h2), 0);

        // The W forms and the rest: no IME file for the US layout (0), no notification target
        // (FALSE; a NULL context sets ERROR_SUCCESS), nothing composed, no candidates.
        assert_eq!(ImmGetIMEFileNameA(ctx, 0x0409_0409, 0x2000, 64), 0);
        crate::kernel32::set_last_error(0xdead);
        assert!(!ImmNotifyIME(ctx, 0, 0x15, 0, 0));
        assert_eq!(crate::kernel32::last_error(), 0);
        assert!(!ImmNotifyIME(ctx, himc, 0x15, 0, 0));
        assert_eq!(ImmGetCompositionStringW(ctx, himc, 0x800, 0x2000, 64), 0);
        assert_eq!(ImmGetCandidateListW(ctx, himc, 0, 0x2000, 64), 0);
    });
}
