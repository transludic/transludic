//! WH_KEYBOARD_LL hooks: a slow hook, a hook whose thread is gone, the message a hook is told,
//! and the queue status while a key waits for it. Expected values: the recordings
//! of probe ll_more.c (32-bit and 64-bit the same; the cases are named per test) and
//! Microsoft's "LowLevelKeyboardProc callback function", "WM_SYSKEYDOWN message" and
//! "GetQueueStatus function". Each test runs in its own process.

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
/// Longer than the longest time limit of a hook (Microsoft: 1000 ms).
const SLOW: Duration = Duration::from_millis(1300);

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

/// Press `vk`; whether it is down within the probe's 500 ms.
fn down_soon(ctx: &mut Context, vk: u32) -> bool {
    host_key(vk, 0x21, true);
    let end = Instant::now() + Duration::from_millis(500);
    loop {
        if is_down(ctx, vk) {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        crate::kernel32::Sleep(ctx, 5);
    }
}

/// The wParam the hook is given for each of `keys` (virtual key, scan code, down), the queue
/// read after each.
fn told(keys: &[(u32, u8, bool)]) -> Vec<u32> {
    let calls = Rc::new(RefCell::new(Vec::new()));
    let seen = calls.clone();
    on_hook(move |_, w, _| seen.borrow_mut().push(w));
    let mut ctx = main_with_window();
    set_hook(&mut ctx);
    for &(vk, scan, down) in keys {
        host_key(vk, scan, down);
        while peek_key(&mut ctx).is_some() {}
    }
    calls.borrow().clone()
}

const QS_SENDMESSAGE: u32 = 0x40;
const QS_ALLINPUT: u32 = 0x4ff;

/// GetQueueStatus(QS_ALLINPUT): the bits that are set or have changed.
fn status(ctx: &mut Context) -> u32 {
    let s = GetQueueStatus(ctx, QS_ALLINPUT);
    (s >> 16) | (s & 0xffff)
}

/// Press and release wait while the hook takes long over the press and then asks for the key
/// state (which reads the input). The messages stay in order and the key is up at the end.
/// Recording: case slow_hook.
#[test]
fn a_release_stays_behind_its_press_in_a_slow_hook() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_release_stays_behind_its_press_in_a_slow_hook"
        ),
        || {
            let mut slept = false;
            on_hook(move |ctx, _, vk| {
                if !std::mem::replace(&mut slept, true) {
                    std::thread::sleep(SLOW);
                    // (Past the time limit: the key may have gone on already.)
                    is_down(ctx, vk);
                }
            });
            let mut ctx = main_with_window();
            let ctx = &mut ctx;
            set_hook(ctx);
            host_key(0x42, 0x30, true);
            host_key(0x42, 0x30, false);
            let mut messages = Vec::new();
            while let Some(m) = peek_key(ctx) {
                messages.push(m);
            }
            // (The first call after a tap tells of the tap: input.rs async_key_state. A key that
            // is stuck stays down.)
            is_down(ctx, 0x42);
            assert!(!is_down(ctx, 0x42), "the key is stuck down: {messages:x?}");
            assert_eq!(messages, [(WM_KEYDOWN, 0x42), (WM_KEYUP, 0x42)]);
        },
    );
}

/// Alt let go after it was used with another key. Recording: case alt_a.
#[test]
fn letting_alt_go_after_another_key_is_told_as_a_keyup() {
    in_own_process(
        concat!(
            module_path!(),
            "::letting_alt_go_after_another_key_is_told_as_a_keyup"
        ),
        || {
            let keys = [
                (0xa4, 0x38, true),
                (0x41, 0x1e, true),
                (0x41, 0x1e, false),
                (0xa4, 0x38, false),
            ];
            assert_eq!(
                told(&keys),
                [WM_SYSKEYDOWN, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_KEYUP]
            );
        },
    );
}

/// F10 is a system key without Alt (WM_SYSKEYDOWN). Recording: case f10.
#[test]
fn f10_is_told_as_a_system_key() {
    in_own_process(
        concat!(module_path!(), "::f10_is_told_as_a_system_key"),
        || {
            let keys = [(0x79, 0x44, true), (0x79, 0x44, false)];
            assert_eq!(told(&keys), [WM_SYSKEYDOWN, WM_SYSKEYUP]);
        },
    );
}

/// A program that looks at GetQueueStatus before it calls PeekMessage learns that something
/// waits for it. Recording: case queue_status (QS_SENDMESSAGE, and the hook isn't called yet).
#[test]
fn a_key_that_waits_for_the_hook_shows_in_the_queue_status() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_key_that_waits_for_the_hook_shows_in_the_queue_status"
        ),
        || {
            let calls = Rc::new(RefCell::new(0));
            let seen = calls.clone();
            on_hook(move |_, _, _| *seen.borrow_mut() += 1);
            let mut ctx = main_with_window();
            let ctx = &mut ctx;
            set_hook(ctx);
            status(ctx);
            assert_eq!(status(ctx) & QS_SENDMESSAGE, 0, "nothing waits yet");
            host_key(0x43, 0x2e, true);
            let bits = status(ctx);
            assert_eq!(*calls.borrow(), 0);
            assert_eq!(bits & QS_SENDMESSAGE, QS_SENDMESSAGE, "bits {bits:#x}");
            assert_eq!(peek_key(ctx), Some((WM_KEYDOWN, 0x43)));
            assert_eq!(*calls.borrow(), 1);
        },
    );
}

/// The thread that installed the hook was ended by TerminateThread. Recording: case terminated.
#[test]
fn a_terminated_threads_hook_keeps_no_key() {
    in_own_process(
        concat!(module_path!(), "::a_terminated_threads_hook_keeps_no_key"),
        || {
            on_hook(|_, _, _| panic!("a hook of a thread that is gone"));
            let mut ctx = main_with_window();
            let ctx = &mut ctx;
            const OTHER: u32 = 3;
            let thread = thread_object(OTHER);
            let me = ctx.thread_id;
            ctx.thread_id = OTHER;
            set_hook(ctx);
            ctx.thread_id = me;
            assert!(crate::kernel32::TerminateThread(ctx, thread, 7));
            assert!(down_soon(ctx, 0x47), "the first key after it");
            assert!(down_soon(ctx, 0x4b), "the next one");
        },
    );
}

/// The hook's thread calls ExitThread inside the hook. Recording: case ended_in_the_hook.
#[test]
fn a_thread_that_ends_in_its_hook_keeps_no_key() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_thread_that_ends_in_its_hook_keeps_no_key"
        ),
        || {
            const OTHER: u32 = 3;
            on_hook(|_, _, _| panic!("the hook runs on its own thread"));
            let mut ctx = main_with_window();
            let ctx = &mut ctx;
            let thread = thread_object(OTHER);
            let raw = thread.to_raw();
            let ready = Arc::new(AtomicBool::new(false));
            let set = ready.clone();
            // (Never set: ExitThread doesn't return.)
            let returned = Arc::new(AtomicBool::new(false));
            spawn(OTHER, &returned, move |ctx| {
                ctx.thread_handle = raw;
                on_hook(|ctx, _, _| crate::kernel32::ExitThread(ctx, 5));
                set_hook(ctx);
                set.store(true, Ordering::SeqCst);
                loop {
                    peek_key(ctx);
                    crate::kernel32::Sleep(ctx, 5);
                }
            });
            wait_for(ctx, &ready);
            host_key(0x45, 0x12, true);
            assert_eq!(
                crate::kernel32::WaitForSingleObject(ctx, thread, 60_000),
                0,
                "the thread ends in its hook"
            );
            assert!(down_soon(ctx, 0x46), "the first key after it");
            assert!(down_soon(ctx, 0x4a), "the next one");
        },
    );
}
