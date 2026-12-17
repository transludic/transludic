//! DrawFrameControl and GetWindowRgn (CryScriptSystem.dll's imports). Expected values from
//! Wine's implementation: dlls/user32/uitools.c DrawFrameControl (a known type TRUE, any other
//! FALSE) and dlls/win32u/window.c NtUserGetWindowRgnEx (no region: ERROR; an invalid window:
//! ERROR with ERROR_INVALID_WINDOW_HANDLE). Wine's user32 tests have no checks of either result.

use crate::{
    Ptr,
    test_util::{context, in_own_process},
    user32::*,
};

const DFC_CAPTION: u32 = 1;
const DFC_MENU: u32 = 2;
const DFC_SCROLL: u32 = 3;
const DFC_BUTTON: u32 = 4;
const DFC_POPUPMENU: u32 = 5;

#[test]
fn draw_frame_control_types() {
    let mut ctx = context();
    let ctx = &mut ctx;
    ctx.memory.write::<[i32; 4]>(0x3000, [0, 0, 16, 16]);
    for t in [DFC_BUTTON, DFC_CAPTION, DFC_MENU, DFC_SCROLL] {
        assert!(DrawFrameControl(ctx, 0, 0x3000, t, 0), "type {t}");
    }
    // Wine: DFC_POPUPMENU is commented out (a FIXME), so it's a bad type, as 0 and 99.
    for t in [0, DFC_POPUPMENU, 99] {
        assert!(!DrawFrameControl(ctx, 0, 0x3000, t, 0), "type {t}");
    }
}

#[test]
fn get_window_rgn_without_region() {
    in_own_process(
        concat!(module_path!(), "::get_window_rgn_without_region"),
        || {
            let mut ctx = crate::test_util::context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let ctx = &mut ctx;
            crate::kernel32::set_last_error(0xdead_beef);
            assert_eq!(GetWindowRgn(ctx, HWND::from_raw(0x7777), 0), 0);
            assert_eq!(crate::kernel32::last_error(), 1400);
            crate::guest::write_bytes(&mut ctx.memory, 0x1_8000, b"static\0");
            let w = CreateWindowExA(
                ctx,
                0,
                Ptr::new(0x1_8000),
                Ptr::new(0),
                0x8000_0000,
                0,
                0,
                crate::FromABIParam::from_abi(50),
                crate::FromABIParam::from_abi(50),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!w.is_null());
            crate::kernel32::set_last_error(0xdead_beef);
            assert_eq!(GetWindowRgn(ctx, w, 0x1234), 0); // ERROR: no region
            assert_eq!(crate::kernel32::last_error(), 0xdead_beef);
        },
    );
}
