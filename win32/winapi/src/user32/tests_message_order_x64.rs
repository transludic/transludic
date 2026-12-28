//! The PM_QS_* masks, the filter windows and the broadcasts of tests_message_order.rs as a
//! 64-bit program calls them, through the Win64 wrappers: what each call returns. Sources as
//! there.
// Test code ported from Wine (dlls/user32/tests/msg.c), LGPL-2.1-or-later; attribution only.

use crate::{
    FromABIParam, Ptr,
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
const WS_POPUP: u32 = 0x8000_0000;
const WM_SETTEXT: u64 = 0x000c;
/// A registered message's number: one that broadcasts carry (WM_USER's are not).
const REGISTERED: u32 = 0xc123;
const STR: u32 = 0x1_0000;
const RESULT: u32 = 0x1_0a00;
const TEXT: u32 = 0x1_0b00;
const READ: u32 = 0x1_0c00;

/// A hidden top-level window of the calling thread with a built-in class's procedure (the test
/// callbacks are 32-bit ones, which a 64-bit caller can't run). Made before the first 64-bit call.
fn window(ctx: &mut runtime::Context) -> u32 {
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    crate::guest::write_bytes(&mut ctx.memory, STR, b"STATIC\0");
    let hwnd = CreateWindowExA(
        ctx,
        0,
        Ptr::new(STR),
        Ptr::new(0),
        WS_POPUP,
        0,
        0,
        CW::from_abi(100),
        CW::from_abi(100),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!hwnd.is_null());
    hwnd.to_raw()
}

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
            let hwnd = window(ctx);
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

            // Broadcasts: TRUE for either handle, posted and sent messages reach the window, and
            // a timed send stores 1.
            let registered = u64::from(REGISTERED);
            for to in [HWND_BROADCAST, HWND_TOPMOST] {
                // WM_USER's numbers are TRUE too, with or without a result, and reach nothing.
                assert_eq!(post(ctx, to, WM_USER), 1);
                let args = [msg, 0, WM_USER, WM_USER, PM_REMOVE];
                assert_eq!(call_win64(ctx, PeekMessageA_win64, &args) as u32, 0);
                let args = [to, WM_USER, 0, 0, 0, 2000, 0];
                assert_ne!(call_win64(ctx, SendMessageTimeoutA_win64, &args) as u32, 0);

                assert_eq!(post(ctx, to, registered), 1);
                let args = [msg, 0, registered, registered, PM_REMOVE];
                assert_eq!(call_win64(ctx, PeekMessageA_win64, &args) as u32, 1);
                // (The wrapper fills the 32-bit MSG: the window, then the message.)
                assert_eq!(ctx.memory.read::<u32>(MSGP), hwnd);
                assert_eq!(ctx.memory.read::<u32>(MSGP + 4), REGISTERED);
                assert_eq!(call_win64(ctx, PeekMessageA_win64, &args) as u32, 0);

                // A sent one: the window's text is what the broadcast set.
                let text = if to == HWND_BROADCAST {
                    b"all\0"
                } else {
                    b"top\0"
                };
                crate::guest::write_bytes(&mut ctx.memory, TEXT, text);
                ctx.memory.write::<u32>(RESULT, 0xdead_beef);
                let args = [
                    to,
                    WM_SETTEXT,
                    0,
                    u64::from(TEXT),
                    0,
                    2000,
                    u64::from(RESULT),
                ];
                assert_ne!(call_win64(ctx, SendMessageTimeoutA_win64, &args) as u32, 0);
                let args = [u64::from(hwnd), u64::from(READ), 16];
                assert_eq!(call_win64(ctx, GetWindowTextA_win64, &args) as u32, 3);
                assert_eq!(ctx.memory.read::<[u8; 4]>(READ), *text);
                // (testdata/user32_clip_release.wine.txt 48-49: 1 is stored.)
                assert_eq!(ctx.memory.read::<u32>(RESULT), 1);
            }
        },
    );
}
