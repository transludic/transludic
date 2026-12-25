//! DDSCL_SETFOCUSWINDOW after DDSCL_EXCLUSIVE | DDSCL_FULLSCREEN returns DDERR_HWNDALREADYSET.

use super::*;
use crate::test_util::{context, in_own_process};

const HWND: u32 = 1;
const OUT: u32 = 0x2000;
const EXCLUSIVE_FULLSCREEN: u32 = 0x10 | 0x1;
const NORMAL: u32 = 0x8;
const SETFOCUSWINDOW: u32 = 0x80;

#[test]
fn setfocuswindow_rejected_while_exclusive_window_set() {
    in_own_process(
        concat!(
            module_path!(),
            "::setfocuswindow_rejected_while_exclusive_window_set"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
            crate::user32::create_host_window("t", 640, 480);
            unsafe {
                IDirectDraw::VTABLE = 0x8100;
            }

            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = ctx.memory.read::<u32>(OUT);

            // Before exclusive mode, DDSCL_SETFOCUSWINDOW succeeds.
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, SETFOCUSWINDOW),
                DD::OK
            );

            // Enter exclusive fullscreen mode with a destination window.
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, EXCLUSIVE_FULLSCREEN),
                DD::OK
            );

            // Setting focus window while exclusive dest_window is set must fail with
            // DDERR_HWNDALREADYSET (Wine: ddrawmodes.c:924).
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, SETFOCUSWINDOW),
                DD::ERR_HWNDALREADYSET
            );

            // Returning to DDSCL_NORMAL allows DDSCL_SETFOCUSWINDOW again.
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, NORMAL),
                DD::OK
            );
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, HWND, SETFOCUSWINDOW),
                DD::OK
            );
        },
    );
}
