//! CreateWindowEx of Windows' builtin classes that user32 doesn't model yet (issue 1549):
//! user32's own ComboLBox, Message and IME (Wine: dlls/win32u/class.c builtin_classes, all
//! registered at start-up), and the comctl32 controls a program has after InitCommonControls.
//! They succeed, as on Windows; before issue 1445 they reached the single-window path's host
//! window, and after it they'd fail as unregistered.

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const NAME: u32 = 0x1_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_POPUP: u32 = 0x8000_0000;

fn create(ctx: &mut runtime::Context, class: &[u8], style: u32, parent: HWND) -> HWND {
    crate::guest::write_bytes(&mut ctx.memory, NAME, class);
    ctx.memory.write::<u8>(NAME + class.len() as u32, 0);
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(NAME),
        Ptr::new(0),
        style,
        0,
        0,
        CW::from_abi(100),
        CW::from_abi(20),
        parent,
        if parent.is_null() { 0 } else { 1 },
        0x40_0000,
        Ptr::new(0),
    )
}

#[test]
fn builtin_classes_create() {
    in_own_process(concat!(module_path!(), "::builtin_classes_create"), || {
        let mut ctx = context_of(0x20_0000);
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
        let ctx = &mut ctx;
        let parent = create(ctx, b"static", WS_POPUP, HWND::null());
        assert!(!parent.is_null());
        for class in [
            &b"ComboLBox"[..],
            b"Message",
            b"IME",
            b"msctls_statusbar32",
            b"ToolbarWindow32",
            b"msctls_updown32",
            b"SysHeader32",
            b"ReBarWindow32",
            b"msctls_hotkey32",
            b"SysAnimate32",
            b"SysDateTimePick32",
            b"SysMonthCal32",
            b"SysIPAddress32",
            b"ComboBoxEx32",
            b"SysPager",
            b"NativeFontCtl",
        ] {
            let h = create(ctx, class, WS_CHILD, parent);
            let name = String::from_utf8_lossy(class);
            assert!(!h.is_null(), "CreateWindowEx({name}) failed");
            assert_ne!(h.to_raw(), 1, "CreateWindowEx({name}): the host window");
            assert!(DestroyWindow(ctx, h));
        }
        // No silent stand-in: registering one is logged.
        assert!(
            crate::faked::snapshot()
                .iter()
                .any(|s| s.2.contains("DefWindowProc stand-in") && s.3 > 0),
            "the stand-in classes aren't logged as faked"
        );
    });
}
