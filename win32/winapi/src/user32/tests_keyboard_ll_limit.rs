//! WH_KEYBOARD_LL hooks that don't return for a long time, keys behind other input while hooks
//! are slow, and the messages of keys pressed with Ctrl and Alt. Expected values: the recordings
//! of probes ll_block.c, ll_r2.c and ll_more.c (32-bit and 64-bit the same; the cases are named
//! per test) and Microsoft's "LowLevelKeyboardProc callback function" (the system waits at most
//! 1000 ms for a hook). Each test runs in its own process.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use runtime::Context;

use super::tests_sendmessage::{main_context, spawn, wait_for, watchdog, window};
use crate::{
    Ptr,
    kernel32::Object,
    test_util::{CALLBACK_3, CALLBACK_4, ON_CALLBACK, in_own_process},
    user32::*,
};

const WH_KEYBOARD_LL: i32 = 13;
const MSGP: u32 = 0x1_0800;
const HINSTANCE: u32 = 0x40_0000;
const WM_NCCREATE: u32 = 0x81;
const WM_KEYDOWN: u32 = 0x100;
const WM_KEYUP: u32 = 0x101;
const WM_SYSKEYDOWN: u32 = 0x104;
const WM_SYSKEYUP: u32 = 0x105;
const PM_REMOVE: u32 = 1;

/// Run `hook(ctx, wParam, vkCode)` for each call of the keyboard hook on this host thread,
/// which passes the key on; the window procedure does nothing.
fn on_hook(mut hook: impl FnMut(&mut Context, u32, u32) + 'static) {
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, a| {
            if addr == CALLBACK_4 {
                ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
                return;
            }
            assert_eq!(addr, CALLBACK_3);
            let vk = ctx.memory.read::<u32>(a[2]);
            hook(ctx, a[1], vk);
            ctx.cpu.regs.eax = CallNextHookEx(ctx, 0, a[0] as i32, a[1], a[2]);
        }))
    });
}

fn set_hook(ctx: &mut Context) {
    let hook = SetWindowsHookExA(ctx, WH_KEYBOARD_LL, CALLBACK_3, HINSTANCE, 0);
    assert_ne!(hook, 0);
}

/// The next keyboard message (WM_KEYDOWN to WM_SYSDEADCHAR), taken: (message, wParam).
fn peek_key(ctx: &mut Context) -> Option<(u32, u32)> {
    let hwnd = HWND::from_raw(0);
    PeekMessageA(ctx, Ptr::new(MSGP), hwnd, 0x100, 0x107, PM_REMOVE).then(|| {
        (
            ctx.memory.read::<u32>(MSGP + 4),
            ctx.memory.read::<u32>(MSGP + 8),
        )
    })
}

/// The main thread with a window, its queue read empty.
fn main_with_window() -> Context {
    watchdog(120);
    let mut ctx = main_context();
    window(&mut ctx);
    while peek_key(&mut ctx).is_some() {}
    ctx
}

/// A key of the host's.
fn host_key(vkey: u32, scancode: u8, down: bool) {
    let key = host::KeyMessage {
        scancode,
        vkey: vkey as u8,
        extended: false,
        repeat: false,
        time: None,
    };
    super::message::enqueue_host_message(if down {
        host::Message::KeyDown(key)
    } else {
        host::Message::KeyUp(key)
    });
}

fn is_down(ctx: &mut Context, vk: u32) -> bool {
    GetAsyncKeyState(ctx, vk) < 0
}

/// The handle of a running thread `tid`, as CreateThread leaves it.
fn thread_object(tid: u32) -> crate::HANDLE {
    let mut k = crate::kernel32::lock();
    k.next_thread_id = k.next_thread_id.max(tid + 1);
    k.objects.add(Object::thread(tid, false))
}

/// Three keys, each held for a hook for 1000 ms at most, have gone on after this.
const ALL_LATE: Duration = Duration::from_secs(8);

/// Read keyboard messages until there are `n` or `limit` has passed.
fn keys_within(ctx: &mut Context, n: usize, limit: Duration) -> Vec<(u32, u32)> {
    let end = Instant::now() + limit;
    let mut messages = Vec::new();
    while messages.len() < n && Instant::now() < end {
        match peek_key(ctx) {
            Some(m) => messages.push(m),
            None => crate::kernel32::Sleep(ctx, 5),
        }
    }
    messages
}

/// The hook of another thread waits for something and doesn't return. The key it has goes on
/// without it, then the keys behind that one, in order and once each; its return changes
/// nothing any more. Recording: ll_block, case other_thread_passes.
#[test]
fn a_hook_that_does_not_return_holds_no_input() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_hook_that_does_not_return_holds_no_input"
        ),
        || {
            const OTHER: u32 = 3;
            on_hook(|_, _, _| panic!("the hook runs on its own thread"));
            let mut ctx = main_with_window();
            let ctx = &mut ctx;
            thread_object(OTHER);
            let flag = || Arc::new(AtomicBool::new(false));
            let (ready, inside, release, returned) = (flag(), flag(), flag(), flag());
            let (set, entered) = (ready.clone(), inside.clone());
            let (go, left) = (release.clone(), returned.clone());
            // (Never set: the thread reads messages to the end.)
            let done = flag();
            spawn(OTHER, &done, move |ctx| {
                on_hook(move |ctx, _, _| {
                    if !entered.swap(true, Ordering::SeqCst) {
                        while !go.load(Ordering::SeqCst) {
                            crate::kernel32::Sleep(ctx, 5);
                        }
                        left.store(true, Ordering::SeqCst);
                    }
                });
                set_hook(ctx);
                set.store(true, Ordering::SeqCst);
                loop {
                    peek_key(ctx);
                    crate::kernel32::Sleep(ctx, 5);
                }
            });
            wait_for(ctx, &ready);
            for (vk, scan, down) in [(0x42, 0x30, true), (0x42, 0x30, false), (0x43, 0x2e, true)] {
                host_key(vk, scan, down);
            }
            wait_for(ctx, &inside);
            assert_eq!(
                keys_within(ctx, 3, ALL_LATE),
                [(WM_KEYDOWN, 0x42), (WM_KEYUP, 0x42), (WM_KEYDOWN, 0x43)],
                "while the hook is still in the first key"
            );
            assert!(is_down(ctx, 0x43));
            release.store(true, Ordering::SeqCst);
            wait_for(ctx, &returned);
            let late = keys_within(ctx, 1, Duration::from_millis(1500));
            assert!(late.is_empty(), "passed on again: {late:x?}");
            assert!(is_down(ctx, 0x43));
        },
    );
}

/// The hook reads messages itself until its box is answered, as a message box shown from it
/// does. The keys arrive in that loop. Recording: ll_block, case own_thread_pumps.
#[test]
fn a_message_loop_inside_the_hook_gets_the_keys() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_message_loop_inside_the_hook_gets_the_keys"
        ),
        || {
            let inner = Rc::new(RefCell::new(Vec::new()));
            let seen = inner.clone();
            let mut first = true;
            on_hook(move |ctx, _, _| {
                if std::mem::take(&mut first) {
                    // (The hook as it is called again from its own loop: it passes the key on.)
                    on_hook(|_, _, _| {});
                    *seen.borrow_mut() = keys_within(ctx, 3, ALL_LATE);
                }
            });
            let mut ctx = main_with_window();
            let ctx = &mut ctx;
            set_hook(ctx);
            for (vk, scan, down) in [(0x42, 0x30, true), (0x42, 0x30, false), (0x43, 0x2e, true)] {
                host_key(vk, scan, down);
            }
            let after = keys_within(ctx, 1, Duration::from_millis(500));
            assert_eq!(
                *inner.borrow(),
                [(WM_KEYDOWN, 0x42), (WM_KEYUP, 0x42), (WM_KEYDOWN, 0x43)],
                "in the hook's own loop; after it: {after:x?}"
            );
            assert!(after.is_empty());
            assert!(is_down(ctx, 0x43));
        },
    );
}

/// Three keys with a mouse move behind each of the first two; the hook takes 700 ms for each,
/// within its time limit. It is told of all three. Recording: ll_r2, case
/// keys_and_mouse_behind_slow_hooks.
#[test]
fn a_slow_hook_is_told_of_the_keys_behind_mouse_input() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_slow_hook_is_told_of_the_keys_behind_mouse_input"
        ),
        || {
            let had = Rc::new(RefCell::new(Vec::new()));
            let seen = had.clone();
            on_hook(move |_, _, vk| {
                seen.borrow_mut().push(vk);
                std::thread::sleep(Duration::from_millis(700));
            });
            let mut ctx = main_with_window();
            let ctx = &mut ctx;
            set_hook(ctx);
            let mouse = |x| {
                super::message::enqueue_host_message(host::Message::MouseMove(host::MouseMessage {
                    x,
                    y: 10,
                    button: host::MouseButton::empty(),
                    buttons: host::MouseButton::empty(),
                    time: None,
                }))
            };
            host_key(0x41, 0x1e, true);
            mouse(20);
            host_key(0x42, 0x30, true);
            mouse(30);
            host_key(0x43, 0x2e, true);
            let messages = keys_within(ctx, 3, ALL_LATE);
            assert_eq!(
                messages,
                [(WM_KEYDOWN, 0x41), (WM_KEYDOWN, 0x42), (WM_KEYDOWN, 0x43)]
            );
            assert_eq!(
                *had.borrow(),
                [0x41, 0x42, 0x43],
                "what the hook was told of"
            );
        },
    );
}

/// Each of `keys` (virtual and scan code, down, message) in turn: the message the hook is told
/// and the posted one.
fn told_and_posted(keys: &[((u32, u8), bool, u32)]) {
    let calls = Rc::new(RefCell::new(Vec::new()));
    let seen = calls.clone();
    on_hook(move |_, w, _| seen.borrow_mut().push(w));
    let mut ctx = main_with_window();
    set_hook(&mut ctx);
    let mut posted = Vec::new();
    for &((vk, scan), down, _) in keys {
        host_key(vk, scan, down);
        while let Some((message, _)) = peek_key(&mut ctx) {
            posted.push(message);
        }
    }
    let expected: Vec<u32> = keys.iter().map(|k| k.2).collect();
    assert_eq!(*calls.borrow(), expected, "told");
    assert_eq!(posted, expected, "posted");
}

const ALT: (u32, u8) = (0xa4, 0x38);
const CTRL: (u32, u8) = (0xa2, 0x1d);
const A: (u32, u8) = (0x41, 0x1e);

/// Ctrl and Alt together, as AltGr is on many keyboards: no system key.
/// Recording: ll_more, case ctrl_alt_a.
#[test]
fn a_key_with_ctrl_and_alt_is_no_system_key() {
    in_own_process(
        concat!(module_path!(), "::a_key_with_ctrl_and_alt_is_no_system_key"),
        || {
            told_and_posted(&[
                (CTRL, true, WM_KEYDOWN),
                (ALT, true, WM_KEYDOWN),
                (A, true, WM_KEYDOWN),
                (A, false, WM_KEYUP),
                (ALT, false, WM_KEYUP),
                (CTRL, false, WM_KEYUP),
            ]);
        },
    );
}

/// Ctrl pressed and let go while Alt is down. Recording: ll_more, case alt_ctrl.
#[test]
fn ctrl_while_alt_is_down() {
    in_own_process(concat!(module_path!(), "::ctrl_while_alt_is_down"), || {
        told_and_posted(&[
            (ALT, true, WM_SYSKEYDOWN),
            (CTRL, true, WM_KEYDOWN),
            (CTRL, false, WM_SYSKEYUP),
            (ALT, false, WM_KEYUP),
        ]);
    });
}

/// The same with Alt let go first. Recording: ll_r2, case alt_ctrl_alt_let_go_first.
#[test]
fn alt_let_go_while_ctrl_is_down() {
    in_own_process(
        concat!(module_path!(), "::alt_let_go_while_ctrl_is_down"),
        || {
            told_and_posted(&[
                (ALT, true, WM_SYSKEYDOWN),
                (CTRL, true, WM_KEYDOWN),
                (ALT, false, WM_SYSKEYUP),
                (CTRL, false, WM_KEYUP),
            ]);
        },
    );
}

/// Every row of testdata/doom_llalt.wine.txt (probe doom_llalt.c; 64-bit the same): keys with
/// Alt, Shift, Ctrl and F10 in several orders. Each row lets go of all its keys.
#[test]
fn the_recorded_orders_of_alt() {
    in_own_process(
        concat!(module_path!(), "::the_recorded_orders_of_alt"),
        || {
            let mut keys = Vec::new();
            for line in include_str!("testdata/doom_llalt.wine.txt").lines() {
                let Some(row) = line.strip_prefix(" hook ") else {
                    continue;
                };
                for key in row.split_whitespace() {
                    let (vk, message) = key.split_once(':').unwrap();
                    let vk = u32::from_str_radix(vk, 16).unwrap();
                    let message = u32::from_str_radix(message, 16).unwrap();
                    let scan = match vk {
                        0x41 => 0x1e,
                        0x73 => 0x3e,
                        0x79 => 0x44,
                        0xa0 => 0x2a,
                        0xa2 => 0x1d,
                        0xa4 => 0x38,
                        _ => panic!("key {vk:#x}"),
                    };
                    let down = matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN);
                    keys.push(((vk, scan), down, message));
                }
            }
            assert_eq!(keys.len(), 64);
            told_and_posted(&keys);
        },
    );
}

/// Recording: ll_r3, row "alt ctrl a a_up alt_up ctrl_up".
#[test]
fn alt_ctrl_a_then_alt_up_ctrl_up() {
    in_own_process(
        concat!(module_path!(), "::alt_ctrl_a_then_alt_up_ctrl_up"),
        || {
            told_and_posted(&[
                (ALT, true, WM_SYSKEYDOWN),
                (CTRL, true, WM_KEYDOWN),
                (A, true, WM_KEYDOWN),
                (A, false, WM_KEYUP),
                (ALT, false, WM_SYSKEYUP),
                (CTRL, false, WM_KEYUP),
            ]);
        },
    );
}

/// Recording: ll_r3, row "lalt ralt lalt_up ralt_up".
#[test]
fn left_alt_right_alt_let_go_in_order() {
    in_own_process(
        concat!(module_path!(), "::left_alt_right_alt_let_go_in_order"),
        || {
            const RIGHT_ALT: (u32, u8) = (0xa5, 0x38);
            told_and_posted(&[
                (ALT, true, WM_SYSKEYDOWN),
                (RIGHT_ALT, true, WM_SYSKEYDOWN),
                (ALT, false, WM_SYSKEYUP),
                (RIGHT_ALT, false, WM_KEYUP),
            ]);
        },
    );
}
