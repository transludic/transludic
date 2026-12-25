//! SetParent's special handles. Expected values from Wine: dlls/win32u/window.c NtUserSetParent
//! (is_broadcast, HWND_BROADCAST or HWND_TOPMOST, as either window: NULL with
//! ERROR_INVALID_PARAMETER; HWND_MESSAGE: the message-only parent, which here is the desktop,
//! faked, as CreateWindowEx's) and dlls/user32/tests/win.c test_SetParent (the old parent back).

use crate::{
    FromABIParam, Ptr,
    kernel32::{last_error, set_last_error},
    test_util::{context_of, in_own_process},
    user32::*,
};

const NAME: u32 = 0x1_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_POPUP: u32 = 0x8000_0000;
const HWND_BROADCAST: u32 = 0xffff;
const HWND_TOPMOST: u32 = 0xffff_ffff;
const HWND_MESSAGE: u32 = 0xffff_fffd;
const GA_PARENT: u32 = 1;
const ERROR_INVALID_PARAMETER: u32 = 87;

fn create(ctx: &mut runtime::Context, style: u32, parent: HWND) -> HWND {
    crate::guest::write_bytes(&mut ctx.memory, NAME, b"button\0");
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(NAME),
        Ptr::new(0),
        style,
        0,
        0,
        CW::from_abi(10),
        CW::from_abi(10),
        parent,
        0,
        0x40_0000,
        Ptr::new(0),
    )
}

#[test]
fn set_parent_special_handles() {
    in_own_process(
        concat!(module_path!(), "::set_parent_special_handles"),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let ctx = &mut ctx;
            let parent = create(ctx, WS_POPUP, HWND::null());
            let child = create(ctx, WS_CHILD, parent);
            assert!(!parent.is_null() && !child.is_null());

            for bad in [HWND_BROADCAST, HWND_TOPMOST] {
                set_last_error(0xdead_beef);
                assert!(
                    SetParent(ctx, child, HWND::from_raw(bad)).is_null(),
                    "parent {bad:#x}"
                );
                assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
                set_last_error(0xdead_beef);
                assert!(
                    SetParent(ctx, HWND::from_raw(bad), parent).is_null(),
                    "child {bad:#x}"
                );
                assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            }
            assert_eq!(GetAncestor(ctx, child, GA_PARENT), parent, "unchanged");

            // HWND_MESSAGE: the old parent back; the window's parent is the hidden Message parent.
            assert_eq!(SetParent(ctx, child, HWND::from_raw(HWND_MESSAGE)), parent);
            assert_eq!(GetAncestor(ctx, child, GA_PARENT).to_raw(), MESSAGE_HWND);
        },
    );
}
