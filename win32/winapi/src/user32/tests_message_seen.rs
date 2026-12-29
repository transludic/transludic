//! A WM_TIMER that PeekMessage returned without removing it keeps its place in line (issue
//! 3658). The sequences and Windows' answers are Wine's dlls/user32/tests/msg.c
//! test_PeekMessage3 (14752-14842); those with input, WM_PAINT and WM_QUIT are the "seen timer"
//! rows of testdata/user32_64_windows.wine.txt.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const CLASS: u32 = 0x1_0000;
const MSG_AT: u32 = 0x1_0400;
const WS_CHILD: u32 = 0x4000_0000;
const WS_POPUP: u32 = 0x8000_0000;
const PM_NOREMOVE: u32 = 0;
const PM_REMOVE: u32 = 1;
const WM_PAINT: u32 = 0x000f;
const WM_QUIT: u32 = 0x0012;
const WM_TIMER: u32 = 0x0113;
const WM_USER: u32 = 0x0400;

fn create(ctx: &mut Context, style: u32, parent: HWND) -> HWND {
    let h = CreateWindowExA(
        ctx,
        0,
        Ptr::new(CLASS),
        Ptr::new(0),
        style,
        0,
        0,
        CW::from_abi(1),
        CW::from_abi(1),
        parent,
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!h.is_null());
    h
}

fn setup() -> (Context, HWND) {
    let mut ctx = context_of(0x40_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x20_0000);
    crate::guest::write_bytes(&mut ctx.memory, CLASS, b"static\0");
    let parent = create(&mut ctx, WS_POPUP, HWND::null());
    let child = create(&mut ctx, WS_CHILD, parent);
    while peek(&mut ctx, HWND::null(), 0, PM_REMOVE).is_some() {}
    (ctx, child)
}

/// PeekMessage for `h` and the range `only` (0: all): the message.
fn peek(ctx: &mut Context, h: HWND, only: u32, how: u32) -> Option<u32> {
    PeekMessageA(ctx, Ptr::new(MSG_AT), h, only, only, how)
        .then(|| ctx.memory.read::<u32>(MSG_AT + 4))
}

fn get(ctx: &mut Context, h: HWND) -> u32 {
    assert!(GetMessageA(ctx, Ptr::new(MSG_AT), h, 0, 0) >= 0);
    ctx.memory.read::<u32>(MSG_AT + 4)
}

fn post(ctx: &mut Context, h: HWND, message: u32) {
    assert!(PostMessageA(ctx, h, message, 0, 0));
}

/// A new timer, waited for and left in the queue.
fn see_timer(ctx: &mut Context, h: HWND, only: u32) {
    SetTimer(ctx, h, crate::Uptr(1), 100, Ptr::new(0));
    let seen = (0..5000).find_map(|_| {
        let found = peek(ctx, h, only, PM_NOREMOVE);
        if found.is_none() {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        found
    });
    assert_eq!(seen, Some(WM_TIMER));
}

fn empty(ctx: &mut Context, h: HWND) {
    KillTimer(ctx, h, crate::Uptr(1));
    assert_eq!(peek(ctx, h, 0, PM_NOREMOVE), None);
}

#[test]
fn a_seen_timer_comes_before_later_posts() {
    in_own_process(
        concat!(module_path!(), "::a_seen_timer_comes_before_later_posts"),
        || {
            let (mut ctx, h) = setup();
            let ctx = &mut ctx;

            see_timer(ctx, h, 0);
            post(ctx, h, WM_USER);
            assert_eq!(peek(ctx, h, 0, PM_NOREMOVE), Some(WM_TIMER));
            assert_eq!(get(ctx, h), WM_TIMER);
            assert_eq!(get(ctx, h), WM_USER);
            empty(ctx, h);

            see_timer(ctx, h, 0);
            post(ctx, h, WM_USER);
            assert_eq!(peek(ctx, h, 0, PM_REMOVE), Some(WM_TIMER));
            assert_eq!(peek(ctx, h, 0, PM_REMOVE), Some(WM_USER));
            empty(ctx, h);

            // Seen through a range.
            see_timer(ctx, h, WM_TIMER);
            post(ctx, h, WM_USER);
            assert_eq!(get(ctx, h), WM_TIMER);
            assert_eq!(get(ctx, h), WM_USER);
            empty(ctx, h);
        },
    );
}

#[test]
fn posts_from_before_the_peek_stay_ahead() {
    in_own_process(
        concat!(module_path!(), "::posts_from_before_the_peek_stay_ahead"),
        || {
            let (mut ctx, h) = setup();
            let ctx = &mut ctx;

            post(ctx, h, WM_USER);
            see_timer(ctx, h, WM_TIMER);
            assert_eq!(get(ctx, h), WM_USER);
            assert_eq!(get(ctx, h), WM_TIMER);
            empty(ctx, h);

            post(ctx, h, WM_USER);
            see_timer(ctx, h, WM_TIMER);
            post(ctx, h, WM_USER + 1);
            assert_eq!(get(ctx, h), WM_USER);
            assert_eq!(get(ctx, h), WM_TIMER);
            assert_eq!(get(ctx, h), WM_USER + 1);
            empty(ctx, h);
        },
    );
}

#[test]
fn a_seen_timer_still_yields_to_paint_and_quit() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_seen_timer_still_yields_to_paint_and_quit"
        ),
        || {
            let (mut ctx, h) = setup();
            let ctx = &mut ctx;

            see_timer(ctx, h, 0);
            PostQuitMessage(ctx, 0);
            assert_eq!(peek(ctx, h, 0, PM_REMOVE), Some(WM_QUIT));
            assert_eq!(peek(ctx, h, 0, PM_REMOVE), Some(WM_TIMER));
            empty(ctx, h);

            // A visible window of its own, for a WM_PAINT.
            let shown = create(ctx, WS_POPUP | 0x1000_0000, HWND::null());
            while peek(ctx, HWND::null(), 0, PM_REMOVE).is_some_and(|m| m != WM_PAINT) {}
            ValidateRect(ctx, shown, Ptr::new(0));
            while peek(ctx, HWND::null(), 0, PM_REMOVE).is_some() {}
            see_timer(ctx, shown, WM_TIMER);
            assert!(InvalidateRect(ctx, shown, Ptr::new(0), false));
            assert_eq!(peek(ctx, shown, 0, PM_REMOVE), Some(WM_PAINT));
            ValidateRect(ctx, shown, Ptr::new(0));
            assert_eq!(peek(ctx, shown, 0, PM_REMOVE), Some(WM_TIMER));
        },
    );
}
