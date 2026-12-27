//! The PM_QS_* masks, the filter windows and the broadcasts of tests_message_order.rs as a
//! 64-bit program calls them, through the Win64 wrappers: what each call returns. Sources as
//! there.
// Test code ported from Wine (dlls/user32/tests/msg.c), LGPL-2.1-or-later; attribution only.

use crate::{
    test_util::{call_win64, context_of, in_own_process},
    user32::*,
};

const MSGP: u32 = 0x1_0800;
const WM_CHAR: u64 = 0x0102;
const WM_USER: u64 = 0x0400;
const PM_REMOVE: u64 = 1;
const PM_QS_INPUT: u64 = 0x0407 << 16;
const PM_QS_POSTMESSAGE: u64 = 0x0098 << 16;
const HWND_BROADCAST: u64 = 0xffff;
const HWND_TOPMOST: u64 = u64::MAX;

#[test]
fn masks_filters_and_broadcasts_from_64_bit_code() {
    in_own_process(
        concat!(
            module_path!(),
            "::masks_filters_and_broadcasts_from_64_bit_code"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            let msg = u64::from(MSGP);
            let peek = |ctx: &mut runtime::Context, hwnd: u64, flags: u64| {
                call_win64(ctx, PeekMessageA_win64, &[msg, hwnd, 0, 0, flags]) as u32
            };
            let post = |ctx: &mut runtime::Context, hwnd: u64, message: u64| {
                call_win64(ctx, PostMessageA_win64, &[hwnd, message, 0, 0]) as u32
            };

            // A thread message, seen through the filters that stand for the thread.
            assert_eq!(post(ctx, 0, WM_CHAR), 1);
            assert_eq!(peek(ctx, 0, PM_QS_INPUT), 0);
            for filter in [1, HWND_BROADCAST, HWND_TOPMOST] {
                assert_eq!(peek(ctx, filter, 0), 1, "{filter:#x}");
            }
            assert_eq!(peek(ctx, 0, PM_REMOVE | PM_QS_POSTMESSAGE), 1);
            assert_eq!(peek(ctx, 0, PM_REMOVE), 0);

            // Broadcasts, with no window to reach: TRUE for either handle and any message.
            for to in [HWND_BROADCAST, HWND_TOPMOST] {
                assert_eq!(post(ctx, to, WM_USER), 1);
                let args = [to, WM_USER, 0, 0, 0, 2000, 0];
                assert_ne!(call_win64(ctx, SendMessageTimeoutA_win64, &args) as u32, 0);
            }
        },
    );
}
