//! The order GetMessage and PeekMessage retrieve in, the PM_QS_* masks, the filter windows that
//! stand for the thread, and broadcasts (issue 3508). Expected values: Microsoft's pages of
//! GetMessage (sent messages, posted messages, input, sent messages again, WM_PAINT,
//! WM_TIMER), PeekMessage (PM_QS_*), PostMessage, TranslateMessage and Window Features, and
//! Wine's dlls/user32/tests/msg.c test_PeekMessage, test_PostMessage and test_broadcast
//! (lines cited per test).
// Test code ported from Wine (dlls/user32/tests/msg.c), LGPL-2.1-or-later; attribution only.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, atomic::AtomicBool},
};

use runtime::Context;

use super::tests_sendmessage::{
    entries, install, join, log, main_context, spawn, wait_for, wait_for_sent, watchdog, window,
};
use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const MSGP: u32 = 0x1_0800;
const WCX: u32 = 0x1_0900;

const WS_CHILD: u32 = 0x4000_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WM_NCCREATE: u32 = 0x0081;
const WM_PAINT: u32 = 0x000f;
const WM_QUIT: u32 = 0x0012;
const WM_KEYDOWN: u32 = 0x0100;
const WM_KEYUP: u32 = 0x0101;
const WM_CHAR: u32 = 0x0102;
const WM_TIMER: u32 = 0x0113;
const WM_USER: u32 = 0x0400;
const PM_NOREMOVE: u32 = 0;
const PM_REMOVE: u32 = 1;
const PM_QS_INPUT: u32 = 0x0407 << 16;
const PM_QS_RAWINPUT: u32 = 0x0400 << 16;
const PM_QS_POSTMESSAGE: u32 = 0x0098 << 16;
const PM_QS_PAINT: u32 = 0x0020 << 16;
const QS_POSTMESSAGE: u32 = 0x0008;
const QS_ALLINPUT: u32 = 0x04ff;
const HWND_BROADCAST: u32 = 0xffff;
const HWND_TOPMOST: u32 = 0xffff_ffff;
const HWND_NOTOPMOST: u32 = 0xffff_fffe;
const HWND_MESSAGE: u32 = 0xffff_fffd;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

/// (hwnd, message, wParam) of each call of the window procedure.
type Calls = Rc<RefCell<Vec<[u32; 3]>>>;

fn wndproc(calls: &Calls) {
    let calls = calls.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            calls.borrow_mut().push([a[0], a[1], a[2]]);
            ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
        }))
    });
}

/// A window of the test's class, `style`, under `parent` (0: none).
fn create(ctx: &mut Context, style: u32, parent: u32) -> u32 {
    let name = STR + 0x400;
    crate::guest::write_bytes(&mut ctx.memory, name, b"OrderTest\0");
    let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, name, 0];
    ctx.memory.write(WCX, wcx);
    RegisterClassExA(ctx, WCX);
    let hwnd = CreateWindowExA(
        ctx,
        0,
        Ptr::new(name),
        Ptr::new(0),
        style,
        0,
        0,
        CW::from_abi(100),
        CW::from_abi(100),
        HWND::from_raw(parent),
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!hwnd.is_null());
    hwnd.to_raw()
}

fn peek(ctx: &mut Context, hwnd: u32, min: u32, max: u32, flags: u32) -> Option<[u32; 4]> {
    PeekMessageA(ctx, Ptr::new(MSGP), HWND::from_raw(hwnd), min, max, flags).then(|| read(ctx))
}

fn get(ctx: &mut Context, min: u32, max: u32) -> [u32; 4] {
    GetMessageA(ctx, Ptr::new(MSGP), HWND::from_raw(0), min, max);
    read(ctx)
}

/// (hwnd, message, wParam, lParam) of the MSG retrieved.
fn read(ctx: &Context) -> [u32; 4] {
    let m: [u32; 7] = ctx.memory.read(MSGP);
    [m[0], m[1], m[2], m[3]]
}

fn message(m: Option<[u32; 4]>) -> Option<u32> {
    m.map(|m| m[1])
}

/// Every message queued, taken, and `windows` validated.
fn settle(ctx: &mut Context, windows: &[u32]) {
    for &w in windows {
        ValidateRect(ctx, HWND::from_raw(w), Ptr::new(0));
    }
    for _ in 0..1000 {
        if peek(ctx, 0, 0, 0, PM_REMOVE).is_none() {
            break;
        }
    }
    GetQueueStatus(ctx, QS_ALLINPUT);
}

fn visible_window(ctx: &mut Context) -> u32 {
    let w = create(ctx, WS_POPUP | WS_VISIBLE, 0);
    settle(ctx, &[w]);
    w
}

fn key(ctx: &mut Context, up: bool) {
    keybd_event(ctx, b'N' as u32, 0x31, if up { 2 } else { 0 }, 0.into());
}

/// msg.c 14551-14592: a key pressed before a message is posted is retrieved after it; a range
/// reaches the key past the posted message.
#[test]
fn posted_messages_come_before_input() {
    in_own_process(
        concat!(module_path!(), "::posted_messages_come_before_input"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            wndproc(&Calls::default());
            let w = visible_window(ctx);
            let h = HWND::from_raw(w);

            key(ctx, false);
            assert!(PostMessageA(ctx, h, WM_CHAR, u32::from(b'z'), 0));
            assert_eq!(get(ctx, 0, 0)[1], WM_CHAR);
            assert_eq!(get(ctx, 0, 0)[1], WM_KEYDOWN);

            key(ctx, true);
            assert!(PostMessageA(ctx, h, WM_CHAR, u32::from(b'z'), 0));
            assert_eq!(get(ctx, WM_KEYDOWN, WM_KEYUP)[1], WM_KEYUP);
            assert_eq!(get(ctx, WM_CHAR, WM_CHAR)[1], WM_CHAR);
            assert_eq!(peek(ctx, 0, 0, 0, PM_REMOVE), None);
        },
    );
}

/// The GetMessage page's order: posted messages, input, WM_PAINT, WM_TIMER, whatever order they
/// came in; also a WM_TIMER already waiting goes after a WM_PAINT that came later.
#[test]
fn input_then_paint_then_timers() {
    in_own_process(
        concat!(module_path!(), "::input_then_paint_then_timers"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            wndproc(&Calls::default());
            let w = visible_window(ctx);
            let h = HWND::from_raw(w);

            assert_ne!(SetTimer(ctx, h, crate::Uptr(1), 10, Ptr::new(0)).low(), 0);
            std::thread::sleep(std::time::Duration::from_millis(30));
            // (A look at it would give it its place in the queue: tests_message_seen.rs.)
            assert_ne!(GetQueueStatus(ctx, 0x10) & 0x10, 0); // QS_TIMER
            assert!(InvalidateRect(ctx, h, Ptr::new(0), false));
            key(ctx, false);
            assert!(PostMessageA(ctx, h, WM_USER, 0, 0));

            assert_eq!(message(peek(ctx, 0, 0, 0, PM_REMOVE)), Some(WM_USER));
            assert_eq!(message(peek(ctx, 0, 0, 0, PM_REMOVE)), Some(WM_KEYDOWN));
            assert_eq!(message(peek(ctx, 0, 0, 0, PM_REMOVE)), Some(WM_PAINT));
            ValidateRect(ctx, h, Ptr::new(0));
            assert_eq!(message(peek(ctx, 0, 0, 0, PM_REMOVE)), Some(WM_TIMER));
            assert!(KillTimer(ctx, h, crate::Uptr(1)));
        },
    );
}

/// A pending WM_QUIT comes after the posted messages and before input, and a mask without the
/// posted kind doesn't see it.
// tools/wineprobe/quit_order.c
#[test]
fn quit_comes_after_posted_messages_and_before_input() {
    in_own_process(
        concat!(
            module_path!(),
            "::quit_comes_after_posted_messages_and_before_input"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            wndproc(&Calls::default());
            let w = visible_window(ctx);
            let h = HWND::from_raw(w);

            key(ctx, false);
            PostQuitMessage(ctx, 3);
            assert!(PostMessageA(ctx, h, WM_USER, 0, 0));
            assert_eq!(message(peek(ctx, 0, 0, 0, PM_REMOVE)), Some(WM_USER));
            assert_eq!(
                message(peek(ctx, 0, 0, 0, PM_REMOVE | PM_QS_INPUT)),
                Some(WM_KEYDOWN)
            );
            key(ctx, true);
            assert_eq!(message(peek(ctx, 0, 0, 0, PM_REMOVE)), Some(WM_QUIT));
            assert_eq!(message(peek(ctx, 0, 0, 0, PM_REMOVE)), Some(WM_KEYUP));
        },
    );
}

/// msg.c 14500-14537: GetQueueStatus around a pending WM_QUIT; once it is retrieved the queue
/// still says QS_POSTMESSAGE until it is looked at again (todo_wine there: Windows' answer).
#[test]
fn queue_status_around_a_quit_message() {
    in_own_process(
        concat!(module_path!(), "::queue_status_around_a_quit_message"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            wndproc(&Calls::default());
            let w = visible_window(ctx);
            let h = HWND::from_raw(w);
            let posted = QS_POSTMESSAGE;

            PostQuitMessage(ctx, 0x1234_abcd);
            assert_eq!(GetQueueStatus(ctx, QS_ALLINPUT), posted << 16 | posted);
            assert!(PostMessageA(ctx, h, WM_USER, 0, 0));
            assert_eq!(GetQueueStatus(ctx, QS_ALLINPUT), posted << 16 | posted);
            assert_eq!(message(peek(ctx, 0, 0, 0, PM_REMOVE)), Some(WM_USER));
            assert_eq!(GetQueueStatus(ctx, QS_ALLINPUT), posted << 16);
            let quit = peek(ctx, 0, 0, 0, PM_REMOVE).unwrap_or_default();
            assert_eq!(quit, [0, WM_QUIT, 0x1234_abcd, 0]);
            assert_eq!(GetQueueStatus(ctx, QS_ALLINPUT), posted << 16);
            assert_eq!(peek(ctx, 0, 0, 0, PM_REMOVE), None);
            assert_eq!(GetQueueStatus(ctx, QS_ALLINPUT), 0);
        },
    );
}

/// The PeekMessage page's masks, each taking only its kinds (msg.c 14346-14412).
#[test]
fn a_mask_takes_only_its_kinds() {
    in_own_process(
        concat!(module_path!(), "::a_mask_takes_only_its_kinds"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            wndproc(&Calls::default());
            let w = visible_window(ctx);
            let h = HWND::from_raw(w);

            key(ctx, false);
            key(ctx, true);
            assert!(PostMessageA(ctx, h, WM_CHAR, u32::from(b'z'), 0));
            assert!(InvalidateRect(ctx, h, Ptr::new(0), false));

            let paint = PM_REMOVE | PM_QS_PAINT;
            assert_eq!(message(peek(ctx, 0, 0, 0, paint)), Some(WM_PAINT));
            ValidateRect(ctx, h, Ptr::new(0));
            assert_eq!(peek(ctx, 0, 0, 0, paint), None);

            let raw = PM_REMOVE | PM_QS_RAWINPUT;
            assert_eq!(message(peek(ctx, 0, 0, 0, raw)), Some(WM_KEYDOWN));
            let input = PM_REMOVE | PM_QS_INPUT;
            assert_eq!(message(peek(ctx, 0, 0, 0, input)), Some(WM_KEYUP));
            assert_eq!(peek(ctx, 0, 0, 0, input), None);

            let posted = PM_REMOVE | PM_QS_POSTMESSAGE;
            key(ctx, false);
            assert_eq!(message(peek(ctx, 0, 0, 0, posted)), Some(WM_CHAR));
            assert_eq!(peek(ctx, 0, 0, 0, posted), None);

            // Timers are among the posted kinds ("including timers and hotkeys").
            assert_ne!(SetTimer(ctx, h, crate::Uptr(1), 10, Ptr::new(0)).low(), 0);
            std::thread::sleep(std::time::Duration::from_millis(30));
            assert_eq!(peek(ctx, 0, 0, 0, paint), None);
            assert_eq!(message(peek(ctx, 0, 0, 0, posted)), Some(WM_TIMER));
            assert!(KillTimer(ctx, h, crate::Uptr(1)));
            assert_eq!(message(peek(ctx, 0, 0, 0, PM_REMOVE)), Some(WM_KEYDOWN));
        },
    );
}

/// msg.c 14279-14344 and 14355-14372: while another thread's sent message waits, a masked
/// PeekMessage runs it and returns FALSE, though a message of its kind waits; the next call
/// returns that message. Without a mask one call does both.
#[test]
fn a_masked_peek_that_runs_a_sent_message_returns_false() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_masked_peek_that_runs_a_sent_message_returns_false"
        ),
        || {
            watchdog(120);
            crate::gil::first_thread();
            let mut ctx = main_context();
            let ctx = &mut ctx;
            let log = log();
            install(&log, |_, _, _| 0);
            let w = window(ctx);
            let h = HWND::from_raw(w);
            settle(ctx, &[w]);

            let send = || {
                let done = Arc::new(AtomicBool::new(false));
                let t = spawn(2, &done, move |ctx| {
                    SendMessageA(ctx, HWND::from_raw(w), WM_USER, 0, 0);
                });
                (t, done)
            };
            let mut ran = 0;
            for mask in [PM_QS_INPUT, PM_QS_POSTMESSAGE] {
                if mask == PM_QS_INPUT {
                    key(ctx, false);
                } else {
                    assert!(PostMessageA(ctx, h, WM_CHAR, u32::from(b'z'), 0));
                }
                let (t, done) = send();
                wait_for_sent(ctx);
                assert_eq!(peek(ctx, 0, 0, 0, PM_REMOVE | mask), None, "{mask:#x}");
                ran += 1;
                assert_eq!(entries(&log).len(), ran);
                let expected = if mask == PM_QS_INPUT {
                    WM_KEYDOWN
                } else {
                    WM_CHAR
                };
                assert_eq!(
                    message(peek(ctx, 0, 0, 0, PM_REMOVE | mask)),
                    Some(expected)
                );
                wait_for(ctx, &done);
                join(t);
            }

            let (t, done) = send();
            wait_for_sent(ctx);
            assert!(PostMessageA(ctx, h, WM_CHAR, u32::from(b'z'), 0));
            assert_eq!(
                message(peek(ctx, 0, WM_CHAR, WM_CHAR, PM_REMOVE)),
                Some(WM_CHAR)
            );
            assert_eq!(entries(&log).len(), 3);
            wait_for(ctx, &done);
            join(t);
        },
    );
}

/// The TranslateMessage page: the character message is posted to the queue, so it comes after
/// what was posted before and before input.
#[test]
fn translate_message_posts_its_character() {
    in_own_process(
        concat!(module_path!(), "::translate_message_posts_its_character"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            wndproc(&Calls::default());
            let w = visible_window(ctx);
            let h = HWND::from_raw(w);

            assert!(PostMessageA(ctx, h, WM_KEYDOWN, 0x41, 0x001e_0001));
            assert!(PostMessageA(ctx, h, WM_USER, 0, 0));
            key(ctx, false);
            assert_eq!(get(ctx, 0, 0)[1], WM_KEYDOWN);
            assert!(TranslateMessage(ctx, Ptr::new(MSGP)));
            assert_eq!(get(ctx, 0, 0)[1], WM_USER);
            assert_eq!(get(ctx, 0, 0)[1], WM_CHAR);
            assert_eq!(get(ctx, 0, 0)[1], WM_KEYDOWN);
        },
    );
}

/// msg.c 14612-14632 and test_PostMessage (18860-18940): the filter windows -1, 1 and 0xFFFF
/// stand for the thread's own messages; -2 and -3 are no window.
#[test]
fn filter_windows_that_stand_for_the_thread() {
    in_own_process(
        concat!(module_path!(), "::filter_windows_that_stand_for_the_thread"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            wndproc(&Calls::default());
            let w = visible_window(ctx);
            let h = HWND::from_raw(w);

            assert!(PostMessageA(ctx, h, WM_USER + 1, 1, 2));
            assert!(PostMessageA(ctx, HWND::from_raw(0), WM_USER + 2, 3, 4));
            for filter in [1, HWND_BROADCAST, HWND_TOPMOST] {
                assert_eq!(
                    peek(ctx, filter, 0, 0, PM_NOREMOVE),
                    Some([0, WM_USER + 2, 3, 4]),
                    "{filter:#x}"
                );
            }
            assert_eq!(
                peek(ctx, 0, 0, 0, PM_NOREMOVE),
                Some([w, WM_USER + 1, 1, 2])
            );
            for filter in [HWND_NOTOPMOST, HWND_MESSAGE, 0xdead_beef] {
                assert_eq!(peek(ctx, filter, 0, 0, PM_NOREMOVE), None, "{filter:#x}");
            }
            for filter in [1, HWND_BROADCAST, HWND_TOPMOST] {
                assert!(PostMessageA(ctx, HWND::from_raw(0), WM_USER, 0, 0));
                assert!(
                    GetMessageA(
                        ctx,
                        Ptr::new(MSGP),
                        HWND::from_raw(filter),
                        WM_USER,
                        WM_USER
                    ) > 0
                );
                assert_eq!(read(ctx)[..2], [0, WM_USER], "{filter:#x}");
            }
        },
    );
}

/// msg.c test_broadcast (18943-19085): the messages that go, and the windows they reach (a
/// child only with WS_POPUP). The Window Features page: a message-only window "does not
/// receive broadcast messages".
const BROADCASTS: [(u32, bool); 6] = [
    (WM_USER - 1, true),
    (WM_USER, false),
    (WM_USER + 1, false),
    (0xbfff, false),
    (0xc000, true),
    (0xffff, true),
];

/// The windows of the broadcast tests, and those a broadcast reaches, in handle order.
fn broadcast_windows(ctx: &mut Context) -> (Vec<u32>, Vec<u32>) {
    let top = create(ctx, WS_POPUP, 0);
    let overlapped = create(ctx, 0, top);
    let child = create(ctx, WS_CHILD, top);
    let child_popup = create(ctx, WS_CHILD | WS_POPUP, top);
    let popup = create(ctx, WS_POPUP, top);
    let message_only = create(ctx, 0, HWND_MESSAGE);
    let all = vec![top, overlapped, child, child_popup, popup, message_only];
    let mut reached = vec![top, overlapped, child_popup, popup];
    reached.sort_unstable();
    (all, reached)
}

#[test]
fn post_message_broadcasts() {
    in_own_process(concat!(module_path!(), "::post_message_broadcasts"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        wndproc(&Calls::default());
        let (all, reached) = broadcast_windows(ctx);
        settle(ctx, &all);

        for (msg, goes) in BROADCASTS {
            for to in [HWND_BROADCAST, HWND_TOPMOST] {
                assert!(PostMessageA(ctx, HWND::from_raw(to), msg, 7, 0));
                let mut got = Vec::new();
                while let Some(m) = peek(ctx, 0, msg, msg, PM_REMOVE) {
                    got.push(m[0]);
                }
                got.sort_unstable();
                let expected = if goes { reached.clone() } else { Vec::new() };
                assert_eq!(got, expected, "{msg:#x} to {to:#x}");
            }
        }
    });
}

#[test]
fn send_message_timeout_broadcasts() {
    in_own_process(
        concat!(module_path!(), "::send_message_timeout_broadcasts"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let (all, reached) = broadcast_windows(ctx);
            settle(ctx, &all);

            for (msg, goes) in BROADCASTS {
                for to in [HWND_BROADCAST, HWND_TOPMOST] {
                    calls.borrow_mut().clear();
                    let h = HWND::from_raw(to);
                    let ok = SendMessageTimeoutA(ctx, h, msg, 0xbaad_beef, 0, 0, 2000, 0);
                    assert_ne!(ok, 0, "{msg:#x} to {to:#x}");
                    let mut got: Vec<u32> = calls
                        .borrow()
                        .iter()
                        .filter(|c| c[1] == msg && c[2] == 0xbaad_beef)
                        .map(|c| c[0])
                        .collect();
                    got.sort_unstable();
                    let expected = if goes { reached.clone() } else { Vec::new() };
                    assert_eq!(got, expected, "{msg:#x} to {to:#x}");
                }
            }
        },
    );
}
