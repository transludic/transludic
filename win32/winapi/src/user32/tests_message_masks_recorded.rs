//! PeekMessage's PM_QS masks of one posted kind, and what a broadcast SendMessageTimeout stores
//! (issue 3508). Expected values: testdata/user32_clip_release.wine.txt ("masks", "broadcast"),
//! recorded under Wine 12 (tools/wineprobe/user32_clip_release.c).

use runtime::Context;

use crate::{
    Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const MSG_AT: u32 = 0x1_0200;
const RESULT: u32 = 0x1_0300;
const WM_QUIT: u32 = 0x0012;
const WM_HOTKEY: u32 = 0x0312;
const WM_APP: u32 = 0x8000;
const QS_HOTKEY: u32 = 0x0080;
const QS_ALLPOSTMESSAGE: u32 = 0x0100;
const HWND_BROADCAST: u32 = 0xffff;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::user32::set_mode(Some((640, 480, 32)));
    create_host_window("masks", 640, 480);
    ctx
}

/// The message PeekMessage(PM_REMOVE) takes with the mask `qs` (0: none).
fn peek(ctx: &mut Context, qs: u32) -> Option<u32> {
    ValidateRect(ctx, HWND::from_raw(1), Ptr::new(0));
    PeekMessageA(ctx, Ptr::new(MSG_AT), HWND::null(), 0, 0, 1 | qs << 16).then(|| {
        let m: [u32; 4] = ctx.memory.read(MSG_AT);
        m[1]
    })
}

/// QS_HOTKEY alone takes a posted WM_HOTKEY and no other posted message, nor WM_QUIT;
/// QS_ALLPOSTMESSAGE alone takes none of them.
#[test]
fn a_hotkey_mask_takes_only_hotkeys() {
    in_own_process(
        concat!(module_path!(), "::a_hotkey_mask_takes_only_hotkeys"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            while peek(ctx, 0).is_some() {}
            let w = HWND::from_raw(1);
            let mut got = Vec::new();
            for qs in [QS_HOTKEY, QS_ALLPOSTMESSAGE] {
                assert!(PostMessageA(ctx, w, WM_APP + 1, 5, 6));
                got.push(peek(ctx, qs));
                while peek(ctx, 0).is_some() {}
                PostQuitMessage(ctx, 3);
                got.push(peek(ctx, qs));
                while peek(ctx, 0).is_some_and(|m| m != WM_QUIT) {}
                while peek(ctx, 0).is_some() {}
                assert!(PostMessageA(ctx, w, WM_HOTKEY, 1, 2));
                got.push(peek(ctx, qs));
                while peek(ctx, 0).is_some() {}
            }
            assert_eq!(got, [None, None, Some(WM_HOTKEY), None, None, None]);
        },
    );
}

/// A broadcast stores 1, whatever the windows' procedures return.
#[test]
fn a_broadcast_send_stores_one() {
    in_own_process(
        concat!(module_path!(), "::a_broadcast_send_stores_one"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            for msg in [0xc123, WM_APP + 1] {
                ctx.memory.write::<u32>(RESULT, 0xdead_beef);
                let all = HWND::from_raw(HWND_BROADCAST);
                let r = SendMessageTimeoutA(ctx, all, msg, 0, 0, 0, 1000, RESULT);
                assert_eq!((r, ctx.memory.read::<u32>(RESULT)), (1, 1), "{msg:#x}");
            }
        },
    );
}
