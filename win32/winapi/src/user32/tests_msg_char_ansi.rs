//! A posted character message's wParam is kept as Unicode (PostMessageA converts its ANSI
//! character) and GetMessageA/PeekMessageA hand it back in the ANSI code page (Windows-1252
//! here). Expected values ported from Wine's dlls/user32/tests/dialog.c test_IsDialogMessage
//! (dialog.c:896: PostMessageW(WM_CHAR, 0x5b57) is read by GetMessageA as '?', 0x3f, outside a
//! CJK locale) and Wine's dlls/user32/message.c map_wparam_AtoW (PostMessageA) and
//! map_wparam_WtoA (GetMessageA, PeekMessageA); the 1252 table's 0x80 is U+20AC.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;
const MSGP: u32 = 0x1_0b00;
const WM_NCCREATE: u32 = 0x81;
const WM_CHAR: u32 = 0x102;
const WM_SYSCHAR: u32 = 0x106;
const WM_IME_CHAR: u32 = 0x286;
const WM_USER: u32 = 0x400;
const WS_POPUP: u32 = 0x8000_0000;
const PM_REMOVE: u32 = 1;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

fn window(ctx: &mut Context) -> HWND {
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
            ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
        }))
    });
    let name = STR + 0x400;
    crate::guest::write_bytes(&mut ctx.memory, name, b"CharAnsiTest\0");
    let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, name, 0];
    ctx.memory.write(WCX, wcx);
    RegisterClassExA(ctx, WCX);
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(name),
        Ptr::new(0),
        WS_POPUP,
        0,
        0,
        CW::from_abi(10),
        CW::from_abi(10),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    )
}

/// [message, wParam, lParam] of the next message for `hwnd`, by GetMessageA, GetMessageW or
/// PeekMessageA (PM_REMOVE).
fn next(ctx: &mut Context, hwnd: HWND, how: u8) -> [u32; 3] {
    match how {
        0 => assert!(GetMessageA(ctx, Ptr::new(MSGP), hwnd, 0, 0) > 0),
        1 => assert!(GetMessageW(ctx, Ptr::new(MSGP), hwnd, 0, 0) > 0),
        _ => assert!(PeekMessageA(ctx, Ptr::new(MSGP), hwnd, 0, 0, PM_REMOVE)),
    }
    let m: [u32; 4] = ctx.memory.read(MSGP);
    [m[1], m[2], m[3]]
}

#[test]
fn posted_char_messages_map_between_ansi_and_unicode() {
    in_own_process(
        concat!(
            module_path!(),
            "::posted_char_messages_map_between_ansi_and_unicode"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let hwnd = window(ctx);
            assert!(!hwnd.is_null());
            // Drop what creation posted.
            while PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE) {}

            // dialog.c:896: a CJK character posted as Unicode reads as '?' through GetMessageA.
            assert!(PostMessageW(ctx, hwnd, WM_CHAR, 0x5b57, 1));
            assert_eq!(next(ctx, hwnd, 0), [WM_CHAR, 0x3f, 1]);
            // U+20AC is 0x80 in 1252, both ways.
            assert!(PostMessageW(ctx, hwnd, WM_CHAR, 0x20ac, 1));
            assert_eq!(next(ctx, hwnd, 2), [WM_CHAR, 0x80, 1]);
            assert!(PostMessageA(ctx, hwnd, WM_CHAR, 0x80, 1));
            assert_eq!(next(ctx, hwnd, 1), [WM_CHAR, 0x20ac, 1]);
            assert!(PostMessageA(ctx, hwnd, WM_SYSCHAR, 0x80, 1));
            assert_eq!(next(ctx, hwnd, 0), [WM_SYSCHAR, 0x80, 1]);
            // ASCII is unchanged; WM_IME_CHAR keeps its high word.
            assert!(PostMessageW(ctx, hwnd, WM_CHAR, u32::from(b'a'), 1));
            assert_eq!(next(ctx, hwnd, 0), [WM_CHAR, u32::from(b'a'), 1]);
            assert!(PostMessageW(ctx, hwnd, WM_IME_CHAR, 0x0005_20ac, 1));
            assert_eq!(next(ctx, hwnd, 0), [WM_IME_CHAR, 0x0005_0080, 1]);
            // PostThreadMessageA converts too (a thread message: no window).
            assert!(PostThreadMessageA(ctx, ctx.thread_id, WM_CHAR, 0x80, 0));
            assert_eq!(next(ctx, HWND::null(), 1), [WM_CHAR, 0x20ac, 0]);
            // Other messages are untouched.
            assert!(PostMessageW(ctx, hwnd, WM_USER, 0x5b57, 1));
            assert_eq!(next(ctx, hwnd, 0), [WM_USER, 0x5b57, 1]);
        },
    );
}

/// Review of 131755b7 (round 1): PostMessage with a null window posts to the thread through
/// the W post, mapping only once. Wine: dlls/win32u/message.c NtUserPostMessage (a null hwnd:
/// NtUserPostThreadMessage, no mapping) and dlls/user32/message.c PostMessageA (map_wparam_AtoW).
/// Also BroadcastSystemMessageA/ExA map the character before posting (Wine: message.c
/// BroadcastSystemMessageExA, map_wparam_AtoW then the W broadcast).
#[test]
fn null_window_and_broadcast_posts_map_once() {
    in_own_process(
        concat!(module_path!(), "::null_window_and_broadcast_posts_map_once"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let hwnd = window(ctx);
            assert!(!hwnd.is_null());
            while PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE) {}

            assert!(PostMessageA(ctx, HWND::null(), WM_CHAR, 0x80, 0));
            assert_eq!(next(ctx, HWND::null(), 0), [WM_CHAR, 0x80, 0]);
            assert!(PostMessageA(ctx, HWND::null(), WM_CHAR, 0x80, 0));
            assert_eq!(next(ctx, HWND::null(), 1), [WM_CHAR, 0x20ac, 0]);
            assert!(PostMessageW(ctx, HWND::null(), WM_CHAR, 0x20ac, 0));
            assert_eq!(next(ctx, HWND::null(), 1), [WM_CHAR, 0x20ac, 0]);

            const BSF_POSTMESSAGE: u32 = 0x10;
            const RECIPS: u32 = 0x1_0a00;
            ctx.memory.write::<u32>(RECIPS, 0x8); // BSM_APPLICATIONS
            assert_eq!(
                BroadcastSystemMessageA(ctx, BSF_POSTMESSAGE, RECIPS, WM_CHAR, 0x80, 0),
                1
            );
            assert_eq!(next(ctx, hwnd, 1), [WM_CHAR, 0x20ac, 0]);
            assert_eq!(
                BroadcastSystemMessageExA(ctx, BSF_POSTMESSAGE, RECIPS, WM_CHAR, 0x80, 0, 0),
                1
            );
            assert_eq!(next(ctx, hwnd, 0), [WM_CHAR, 0x80, 0]);
            assert_eq!(
                BroadcastSystemMessageW(ctx, BSF_POSTMESSAGE, RECIPS, WM_CHAR, 0x20ac, 0),
                1
            );
            assert_eq!(next(ctx, hwnd, 1), [WM_CHAR, 0x20ac, 0]);
        },
    );
}
