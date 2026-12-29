//! WH_KEYBOARD_LL hooks. Expected values: the recorded rows "hook.ll_keyboard ..." of
//! testdata/user32_64_input{,.w64}.wine.txt; Microsoft's "LowLevelKeyboardProc callback function"
//! and "KBDLLHOOKSTRUCT structure"; Wine's dlls/user32/tests/input.c (lines cited per test).
//! Each test runs in its own process: a keyboard hook holds every key of the process.
//! Recorded too: testdata/doom_llkeys.wine.txt (probe doom_llkeys.c, SendInput keys).

use std::{cell::RefCell, rc::Rc};

use runtime::Context;

use super::tests_sendmessage::{main_context, window};
#[cfg(feature = "x64")]
use crate::test_util::{CALLBACK_64, SEEN_64, call_win64};
use crate::{
    Ptr,
    test_util::{CALLBACK_3, CALLBACK_4, ON_CALLBACK, in_own_process},
    user32::*,
};

const FILE32: &str = include_str!("testdata/user32_64_input.wine.txt");
#[cfg(feature = "x64")]
const FILE64: &str = include_str!("testdata/user32_64_input.w64.wine.txt");

const LLKEYS: &str = include_str!("testdata/doom_llkeys.wine.txt");

/// The rows of `case` in doom_llkeys.c's recording that start with `kind`.
fn recorded_rows(case: &str, kind: &str) -> Vec<&'static str> {
    let head = format!("case {case}");
    LLKEYS
        .lines()
        .skip_while(|l| *l != head)
        .skip(1)
        .take_while(|l| !l.starts_with("case "))
        .filter(|l| l.starts_with(kind))
        .collect()
}

/// The hexadecimal field `key` of a recorded row.
fn field(row: &str, key: &str) -> u32 {
    row.split(' ')
        .find_map(|f| f.strip_prefix(key)?.strip_prefix("=0x"))
        .and_then(|v| u32::from_str_radix(v, 16).ok())
        .unwrap_or_else(|| panic!("no {key} in {row}"))
}

const WH_KEYBOARD_LL: i32 = 13;
const INPUTS: u32 = 0x1_0200;
const MSGP: u32 = 0x1_0800;
const HINSTANCE: u32 = 0x40_0000;
const WM_NCCREATE: u32 = 0x81;
const WM_KEYDOWN: u32 = 0x100;
const WM_KEYUP: u32 = 0x101;
const WM_SYSKEYDOWN: u32 = 0x104;
const KEYUP: u32 = 0x2;
const VK_TAB: u32 = 0x09;
const VK_LMENU: u32 = 0xa4;
const PM_REMOVE: u32 = 1;

/// One hook call: wParam, the KBDLLHOOKSTRUCT, and GetAsyncKeyState of its key meanwhile.
#[derive(Clone, Copy, Debug)]
struct Seen {
    w: u64,
    vk: u32,
    scan: u32,
    flags: u32,
    extra: u64,
    down_before: bool,
}

type Calls = Rc<RefCell<Vec<Seen>>>;

/// A window, and a hook that records each call and swallows the keys in `swallow`, passing the
/// others on with CallNextHookEx.
fn setup(long: bool, swallow: &'static [u32]) -> (Context, Calls, u32) {
    let mut ctx = main_context();
    let calls = Calls::default();
    let out = calls.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, a| {
            if addr == CALLBACK_4 {
                ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
                return;
            }
            #[cfg(feature = "x64")]
            let (w, at) = if addr == CALLBACK_64 {
                (
                    ctx.memory.read::<u64>(SEEN_64 + 8),
                    ctx.memory.read::<u64>(SEEN_64 + 16) as u32,
                )
            } else {
                (u64::from(a[1]), a[2])
            };
            #[cfg(not(feature = "x64"))]
            let (w, at) = (u64::from(a[1]), a[2]);
            let long = addr != CALLBACK_3;
            let vk = ctx.memory.read::<u32>(at);
            let down_before = GetAsyncKeyState(ctx, vk) < 0;
            out.borrow_mut().push(Seen {
                w,
                vk,
                scan: ctx.memory.read::<u32>(at + 4),
                flags: ctx.memory.read::<u32>(at + 8),
                extra: if long {
                    ctx.memory.read::<u64>(at + 16)
                } else {
                    u64::from(ctx.memory.read::<u32>(at + 16))
                },
                down_before,
            });
            let swallowed = swallow.contains(&vk);
            #[cfg(feature = "x64")]
            if long {
                ctx.cpu64.regs.rax = u64::from(swallowed);
                return;
            }
            ctx.cpu.regs.eax = if swallowed {
                1
            } else {
                CallNextHookEx(ctx, 0, a[0] as i32, a[1], a[2])
            };
        }))
    });
    let hwnd = window(&mut ctx);
    while peek_key(&mut ctx).is_some() {}
    #[cfg(feature = "x64")]
    if long {
        ctx.cpu.long_mode = true;
        ctx.cpu64.regs.rsp = 0x7000;
        ctx.cpu.regs.esp = 0x7000;
    }
    #[cfg(feature = "x64")]
    let proc = if long { CALLBACK_64 } else { CALLBACK_3 };
    #[cfg(not(feature = "x64"))]
    let proc = {
        assert!(!long);
        CALLBACK_3
    };
    assert_ne!(
        SetWindowsHookExA(&mut ctx, WH_KEYBOARD_LL, proc, HINSTANCE, 0),
        0
    );
    (ctx, calls, hwnd)
}

/// The next keyboard message (WM_KEYDOWN to WM_SYSDEADCHAR), taken: (message, wParam).
fn peek_key(ctx: &mut Context) -> Option<(u32, u32)> {
    let hwnd = HWND::from_raw(0);
    if !PeekMessageA(ctx, Ptr::new(MSGP), hwnd, 0x100, 0x107, PM_REMOVE) {
        return None;
    }
    // MSG: hwnd, message, wParam; 8 bytes apart in a 64-bit program.
    let step = if ctx.cpu.long_mode() { 8 } else { 4 };
    Some((
        ctx.memory.read::<u32>(MSGP + step),
        ctx.memory.read::<u32>(MSGP + 2 * step),
    ))
}

/// INPUT number `i`, a KEYBDINPUT.
fn key_input(ctx: &mut Context, i: u32, vk: u32, flags: u32, extra: u64) {
    let long = ctx.cpu.long_mode();
    let size = if long { 40 } else { 28 };
    let at = INPUTS + i * size;
    for k in 0..size {
        ctx.memory.write::<u8>(at + k, 0);
    }
    ctx.memory.write::<u32>(at, 1);
    let union = at + if long { 8 } else { 4 };
    ctx.memory.write::<u32>(union, vk);
    ctx.memory.write::<u32>(union + 4, flags);
    if long {
        ctx.memory.write::<u64>(union + 16, extra);
    } else {
        ctx.memory.write::<u32>(union + 12, extra as u32);
    }
}

fn send(ctx: &mut Context, keys: &[(u32, u32)]) -> u32 {
    for (i, &(vk, flags)) in (0u32..).zip(keys) {
        key_input(ctx, i, vk, flags, 0);
    }
    let size = if ctx.cpu.long_mode() { 40 } else { 28 };
    SendInput(ctx, keys.len() as u32, INPUTS, size)
}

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

/// The recorded rows of "three key releases in one call": the hook sees each before SendInput
/// returns, with the extra info whole (64 bits in a 64-bit program, at 16).
fn recorded_releases(long: bool) {
    let (mut ctx, calls, _) = setup(long, &[]);
    let ctx = &mut ctx;
    let high = if long { 0x1234_5678u64 << 32 } else { 0 };
    for i in 0..3u32 {
        key_input(ctx, i, 0x87 - i, KEYUP, high | u64::from(0x5a01 + i));
    }
    let size = if long { 40 } else { 28 };
    assert_eq!(SendInput(ctx, 3, INPUTS, size), 3);
    let hx = |v: u64| format!("{:08x}:{:08x}", v >> 32, v as u32);
    let ours: Vec<String> = calls
        .borrow()
        .iter()
        .map(|s| {
            format!(
                "hook.ll_keyboard w={} vk={:x} scan={} flags={:x} extra={}",
                hx(s.w),
                s.vk,
                s.scan,
                s.flags,
                hx(s.extra)
            )
        })
        .collect();
    #[cfg(feature = "x64")]
    let file = if long { FILE64 } else { FILE32 };
    #[cfg(not(feature = "x64"))]
    let file = FILE32;
    let recorded: Vec<&str> = file
        .lines()
        .skip_while(|l| *l != "three key releases in one call")
        .map(str::trim_start)
        .filter(|l| l.starts_with("hook.ll_keyboard "))
        .take(3)
        .collect();
    assert_eq!(ours, recorded);
}

#[test]
fn recorded_releases_32() {
    in_own_process(concat!(module_path!(), "::recorded_releases_32"), || {
        recorded_releases(false)
    });
}

#[cfg(feature = "x64")]
#[test]
fn recorded_releases_64() {
    in_own_process(concat!(module_path!(), "::recorded_releases_64"), || {
        recorded_releases(true)
    });
}

/// A key the hook swallows posts no message and leaves the key state (LowLevelKeyboardProc:
/// nonzero keeps it from "the rest of the hook chain or the target window procedure"), and
/// SendInput still counts it (input.c test_keyboard_ll_hook_blocking). Inside the hook
/// GetAsyncKeyState has the state before the key.
fn swallowed_and_passed(long: bool) {
    let (mut ctx, calls, _) = setup(long, &[VK_TAB]);
    let ctx = &mut ctx;
    // Recorded, "case swallowed": no message and GetAsyncKeyState up after each SendInput.
    // The host's keys.
    host_key(VK_TAB, 0x0f, true);
    host_key(0x41, 0x1e, true);
    assert_eq!(peek_key(ctx), Some((WM_KEYDOWN, 0x41)));
    assert_eq!(peek_key(ctx), None);
    assert!(GetAsyncKeyState(ctx, VK_TAB) == 0 && GetKeyState(ctx, VK_TAB) == 0);
    assert!(GetAsyncKeyState(ctx, 0x41) < 0);
    {
        let seen = calls.borrow();
        assert_eq!(seen.len(), 2);
        assert_eq!((seen[0].vk, seen[0].scan, seen[0].flags), (VK_TAB, 0x0f, 0));
        assert_eq!((seen[1].vk, seen[1].scan, seen[1].flags), (0x41, 0x1e, 0));
        assert!(!seen[0].down_before && !seen[1].down_before);
    }
    calls.borrow_mut().clear();
    // Injected ones.
    assert_eq!(send(ctx, &[(0x41, KEYUP), (VK_TAB, 0), (VK_TAB, KEYUP)]), 3);
    assert_eq!(peek_key(ctx), Some((WM_KEYUP, 0x41)));
    assert_eq!(peek_key(ctx), None);
    assert!(GetAsyncKeyState(ctx, VK_TAB) == 0);
    let seen = calls.borrow();
    assert_eq!(
        seen.iter().map(|s| (s.vk, s.flags)).collect::<Vec<_>>(),
        [(0x41, 0x90), (VK_TAB, 0x10), (VK_TAB, 0x90)]
    );
    assert!(seen[0].down_before);
    assert!(!seen[2].down_before, "the swallowed press set no state");
    // The swallowed key's injected press and release have the recorded flags.
    let flags: Vec<_> = recorded_rows("swallowed", "hook ")
        .iter()
        .map(|row| field(row, "flags"))
        .collect();
    assert_eq!(flags, [seen[1].flags, seen[2].flags]);
}

#[test]
fn swallowed_and_passed_32() {
    in_own_process(concat!(module_path!(), "::swallowed_and_passed_32"), || {
        swallowed_and_passed(false)
    });
}

#[cfg(feature = "x64")]
#[test]
fn swallowed_and_passed_64() {
    in_own_process(concat!(module_path!(), "::swallowed_and_passed_64"), || {
        swallowed_and_passed(true)
    });
}

/// Alt+Tab, the keys queued before the hook's thread looks: each key's Alt is that of its turn.
/// (input.c's lmenu_vkey rows, from line 838: Alt's own press has WM_SYSKEYDOWN and
/// LLKHF_ALTDOWN, and the key after it too.)
#[test]
fn alt_tab_is_seen_with_alt_down() {
    in_own_process(
        concat!(module_path!(), "::alt_tab_is_seen_with_alt_down"),
        || {
            let (mut ctx, calls, _) = setup(false, &[VK_TAB]);
            let ctx = &mut ctx;
            host_key(VK_LMENU, 0x38, true);
            host_key(VK_TAB, 0x0f, true);
            assert!(calls.borrow().is_empty(), "held until the thread looks");
            let window = recorded_rows("alt_tab_swallowed", "msg ")[0];
            // "msg 0x104 vk=0x12 ...": the window's message and wParam.
            let message = window
                .split(' ')
                .nth(1)
                .unwrap()
                .strip_prefix("0x")
                .unwrap();
            let recorded = (
                u32::from_str_radix(message, 16).unwrap(),
                field(window, "vk"),
            );
            assert_eq!(recorded, (WM_SYSKEYDOWN, 0x12));
            assert_eq!(peek_key(ctx), Some((WM_SYSKEYDOWN, 0x12)));
            assert_eq!(peek_key(ctx), None);
            let seen: Vec<_> = calls
                .borrow()
                .iter()
                .map(|s| (s.w as u32, s.vk, s.flags))
                .collect();
            // LLKHF_ALTDOWN (0x20) is set, by Microsoft's KBDLLHOOKSTRUCT page. That differs
            // from the recording on purpose: its rows have it clear (flags 0x10, the injected
            // bit alone; these are the host's keys, not injected ones).
            let expected: Vec<_> = recorded_rows("alt_tab_swallowed", "hook ")
                .iter()
                .take(2)
                .map(|row| {
                    assert_eq!(field(row, "flags"), 0x10);
                    (field(row, "msg"), field(row, "vk"), 0x20)
                })
                .collect();
            assert_eq!(seen, expected);
            assert_eq!(expected.len(), 2);
        },
    );
}

/// A thread that doesn't look for messages doesn't keep its keys: past the time limit they go on
/// unseen (LowLevelKeyboardProc, "LowLevelHooksTimeout": 1000 ms at most).
#[test]
fn keys_go_on_after_the_time_limit() {
    in_own_process(
        concat!(module_path!(), "::keys_go_on_after_the_time_limit"),
        || {
            let (mut ctx, calls, _) = setup(false, &[VK_TAB]);
            let ctx = &mut ctx;
            host_key(VK_TAB, 0x0f, true);
            assert!(GetAsyncKeyState(ctx, VK_TAB) == 0);
            std::thread::sleep(std::time::Duration::from_millis(
                u64::from(super::llkeys::TIMEOUT_MS) + 100,
            ));
            assert_eq!(peek_key(ctx), Some((WM_KEYDOWN, VK_TAB)));
            assert!(calls.borrow().is_empty());
        },
    );
}

/// With the hook removed, what it held goes on.
#[test]
fn unhooking_lets_held_keys_go() {
    in_own_process(
        concat!(module_path!(), "::unhooking_lets_held_keys_go"),
        || {
            let mut ctx = main_context();
            let ctx = &mut ctx;
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, addr, a| {
                    assert_eq!(addr, CALLBACK_4);
                    ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
                }))
            });
            window(ctx);
            let hook = SetWindowsHookExA(ctx, WH_KEYBOARD_LL, CALLBACK_3, HINSTANCE, 0);
            host_key(VK_TAB, 0x0f, true);
            assert!(UnhookWindowsHookEx(ctx, hook));
            assert_eq!(peek_key(ctx), Some((WM_KEYDOWN, VK_TAB)));
        },
    );
}

/// keybd_event's dwExtraInfo is a ULONG_PTR: a 64-bit program's arrives whole.
#[cfg(feature = "x64")]
#[test]
fn keybd_event_extra_info_is_8_bytes() {
    in_own_process(
        concat!(module_path!(), "::keybd_event_extra_info_is_8_bytes"),
        || {
            let (mut ctx, calls, _) = setup(true, &[]);
            let ctx = &mut ctx;
            let extra = 0x1234_5678_9abc_def0u64;
            call_win64(ctx, keybd_event_win64, &[0x41, 0x1e, 0, extra]);
            assert_eq!(calls.borrow().len(), 1);
            assert_eq!(calls.borrow()[0].extra, extra);
            assert_eq!((calls.borrow()[0].vk, calls.borrow()[0].scan), (0x41, 0x1e));
        },
    );
}
