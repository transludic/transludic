//! TranslateMessage's WM_CHAR carries the time it was posted at, never 0. Expected values from
//! Wine's tests/input.c empty_message_queue (line 624: every keyboard or mouse message a program
//! takes, the translated WM_CHAR included, has a nonzero time) and dlls/win32u/message.c
//! NtUserTranslateMessage, which posts it like any posted message (get_message_defaults: the
//! tick count and the cursor position).

use crate::{
    Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const MSGP: u32 = 0x1_0800;
const PTP: u32 = 0x1_0900;

/// GetTickCount's clock (message_stamp's), in milliseconds.
fn clock_ms() -> u32 {
    (crate::idle::clock_ns() / 1_000_000) as u32
}
const WM_KEYDOWN: u32 = 0x0100;
const WM_CHAR: u32 = 0x0102;
const PM_REMOVE: u32 = 1;

#[test]
fn translated_char_has_a_time() {
    in_own_process(
        concat!(module_path!(), "::translated_char_has_a_time"),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            // A clock past 0, so a time of 0 can't pass as "posted at the start".
            for _ in 0..500 {
                if clock_ms() > 0 {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            let before = clock_ms();
            assert!(before > 0);
            while PeekMessageA(ctx, Ptr::new(MSGP), HWND::from_raw(0), 0, 0, PM_REMOVE) {}
            ctx.memory
                .write::<[u32; 7]>(MSGP, [0x1234, WM_KEYDOWN, 0x41, 0x001e_0001, 0, 0, 0]);
            // A cursor away from (0,0), so a pt left 0 can't pass.
            assert!(SetCursorPos(ctx, 37, 41));
            assert!(TranslateMessage(ctx, Ptr::new(MSGP)));
            assert!(PeekMessageA(
                ctx,
                Ptr::new(MSGP),
                HWND::from_raw(0),
                0,
                0,
                PM_REMOVE
            ));
            let m: [u32; 7] = ctx.memory.read(MSGP);
            assert_eq!(m[1], WM_CHAR);
            let after = clock_ms();
            assert!(
                before <= m[4] && m[4] <= after,
                "time {} not in {before}..={after}",
                m[4]
            );
            assert!(GetCursorPos(ctx, Ptr::new(PTP)));
            let pt: [i32; 2] = ctx.memory.read(PTP);
            assert_eq!([m[5] as i32, m[6] as i32], pt, "the cursor position");
        },
    );
}
