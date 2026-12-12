//! CreateWindowEx of a class nobody registered (issue 1445): NULL with
//! ERROR_CANNOT_FIND_WND_CLASS, not the single-window path's host window. Wine's test:
//! dlls/user32/tests/win.c test_CreateWindow "invalid class" (7103-7110), which takes
//! ERROR_CLASS_DOES_NOT_EXIST or ERROR_CANNOT_FIND_WND_CLASS; Windows gives the latter.

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const STATIC: u32 = 0x1_0000;
const INVALID: u32 = 0x1_0100;
const WS_CHILD: u32 = 0x4000_0000;
const WS_POPUP: u32 = 0x8000_0000;

fn create(ctx: &mut runtime::Context, class: u32, style: u32, parent: HWND) -> HWND {
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(class),
        Ptr::new(0),
        style,
        10,
        10,
        CW::from_abi(100),
        CW::from_abi(100),
        parent,
        0,
        0x40_0000,
        Ptr::new(0),
    )
}

#[test]
fn unregistered_class_fails() {
    in_own_process(
        concat!(module_path!(), "::unregistered_class_fails"),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let ctx = &mut ctx;
            crate::guest::write_bytes(&mut ctx.memory, STATIC, b"static\0");
            crate::guest::write_bytes(&mut ctx.memory, INVALID, b"INVALID_CLASS\0");
            let parent = create(ctx, STATIC, WS_POPUP, HWND::null());
            assert!(!parent.is_null());
            for parent in [parent, HWND::null()] {
                let style = if parent.is_null() { WS_POPUP } else { WS_CHILD };
                crate::kernel32::set_last_error(0xdead_beef);
                let h = create(ctx, INVALID, style, parent);
                assert!(h.is_null(), "CreateWindowEx succeeded: {h:?}");
                assert_eq!(crate::kernel32::GetLastError(ctx), 1407); // ERROR_CANNOT_FIND_WND_CLASS
            }
        },
    );
}
