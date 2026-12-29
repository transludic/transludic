//! Whole 64-bit WPARAM, LPARAM, LRESULT and callback data (issue 3526): sent, posted and
//! dispatched messages, window procedure calls and replies. A 32-bit caller's values stay 32
//! bits. Recorded: testdata/user32_64_values{,.w64}.wine.txt.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use runtime::Context;

use super::{
    tests_sendmessage::{join, main_context, spawn, watchdog},
    wide,
};
#[cfg(feature = "x64")]
use crate::test_util::{CALLBACK_64, SEEN_64, call_win64};
use crate::{
    FromABIParam, Ptr,
    dllexport::Uptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const FILE32: &str = include_str!("testdata/user32_64_values.wine.txt");
#[cfg(feature = "x64")]
const FILE64: &str = include_str!("testdata/user32_64_values.w64.wine.txt");

const CLASS: u32 = 0x1_0000;
const MSG_AT: u32 = 0x1_0400;
const RES: u32 = 0x1_0500;
const DATA_AT: u32 = 0x1_0600;
const HINSTANCE: u32 = 0x40_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WM_NCCREATE: u32 = 0x0081;
const WM_QUERYOPEN: u32 = 0x0013;
const WM_USER: u32 = 0x0400;

/// The probe's values (both halves differ).
const VW: u64 = 0x1234_5678_1122_3344;
const VL: u64 = 0x1234_5678_5566_7788;
const VR: u64 = 0x1234_5678_0bad_f00d;

/// (hwnd, message, wParam, lParam) of each call of the procedure, or of a callback.
type Log = Rc<RefCell<Vec<[u64; 4]>>>;

/// The bits of `v` that a caller of this width has.
fn cut(long: bool, v: u64) -> u64 {
    if long { v } else { v & 0xffff_ffff }
}

fn file(long: bool) -> &'static str {
    #[cfg(feature = "x64")]
    if long {
        return FILE64;
    }
    assert!(!long);
    FILE32
}

/// `key=` on the first of `rows` that starts with `label` and has it. "hi:lo" is one value.
fn field_in<'a>(rows: impl Iterator<Item = &'a str>, label: &str, key: &str) -> u64 {
    let head = format!("{label} ");
    let key = format!("{key}=");
    let found = rows
        .filter_map(|row| row.trim_start().strip_prefix(&head))
        .find_map(|rest| {
            rest.split_whitespace()
                .find_map(|token| token.strip_prefix(&key))
        })
        .and_then(|v| u64::from_str_radix(&v.replace(':', ""), 16).ok());
    found.unwrap_or_else(|| panic!("no {key} recorded for {label}"))
}

fn field(long: bool, label: &str, key: &str) -> u64 {
    field_in(file(long).lines(), label, key)
}

/// `key` of `row` under "convert `name`".
fn converted(long: bool, name: &str, row: &str, key: &str) -> u64 {
    let head = format!("convert {name}");
    let rows = file(long)
        .lines()
        .skip_while(|l| *l != head)
        .skip(1)
        .take_while(|l| l.starts_with(' '));
    field_in(rows, row, key)
}

/// From here on `ctx` is code of this width.
fn set_width(ctx: &mut Context, long: bool) {
    #[cfg(feature = "x64")]
    if long {
        ctx.cpu.long_mode = true;
        ctx.cpu64.regs.rsp = 0x7000;
    }
    let _ = (ctx, long);
}

/// The window procedure and result callbacks of this host thread: each call is logged and
/// answered by `answer(ctx, message)`.
fn install(long: bool, answer: impl Fn(&mut Context, u32) -> u64 + 'static) -> Log {
    let log: Log = Rc::default();
    let out = log.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            #[cfg(feature = "x64")]
            let args: [u64; 4] = if long {
                ctx.memory.read(SEEN_64)
            } else {
                a.first_chunk::<4>().map_or([0; 4], |a| a.map(u64::from))
            };
            #[cfg(not(feature = "x64"))]
            let args: [u64; 4] = a.first_chunk::<4>().map_or([0; 4], |a| a.map(u64::from));
            let message = args[1] as u32;
            let result = if message == WM_NCCREATE || message == WM_QUERYOPEN {
                1
            } else {
                log.borrow_mut().push(args);
                answer(ctx, message)
            };
            #[cfg(feature = "x64")]
            if long {
                ctx.cpu64.regs.rax = result;
                return;
            }
            let _ = long;
            ctx.cpu.regs.eax = result as u32;
        }))
    });
    out
}

/// The test's procedure as a window of this width takes it.
fn procedure(long: bool) -> u32 {
    #[cfg(feature = "x64")]
    if long {
        return CALLBACK_64;
    }
    let _ = long;
    CALLBACK_4
}

/// A window of the calling thread with the test's procedure, ANSI or Unicode.
fn window(ctx: &mut Context, long: bool, unicode: bool) -> HWND {
    crate::guest::write_bytes(&mut ctx.memory, CLASS, b"static\0");
    let h = CreateWindowExA(
        ctx,
        0,
        Ptr::new(CLASS),
        Ptr::new(0),
        WS_POPUP,
        0,
        0,
        CW::from_abi(1),
        CW::from_abi(1),
        HWND::null(),
        0,
        HINSTANCE,
        Ptr::new(0),
    );
    assert!(!h.is_null());
    while PeekMessageA(ctx, Ptr::new(MSG_AT), HWND::null(), 0, 0, 1) {}
    const GWL_WNDPROC: i32 = -4;
    // (SetWindowLong refuses GWL_WNDPROC to a 64-bit caller, which a second window's maker is.)
    let set = if unicode {
        SetWindowLongPtrW
    } else {
        SetWindowLongPtrA
    };
    set(ctx, h, GWL_WNDPROC, procedure(long).into());
    set_width(ctx, long);
    h
}

fn setup() -> Context {
    let ctx = context_of(0x40_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x20_0000);
    ctx
}

/// PeekMessageA or W into MSG_AT by a caller of this width.
fn peek(ctx: &mut Context, long: bool, unicode: bool, remove: bool) -> bool {
    #[cfg(feature = "x64")]
    if long {
        let f = if unicode {
            PeekMessageW_win64
        } else {
            PeekMessageA_win64
        };
        let args = [u64::from(MSG_AT), 0, 0, 0, u64::from(remove)];
        return call_win64(ctx, f, &args) as u32 != 0;
    }
    let _ = long;
    let at = Ptr::new(MSG_AT);
    if unicode {
        PeekMessageW(ctx, at, HWND::null(), 0, 0, remove.into())
    } else {
        PeekMessageA(ctx, at, HWND::null(), 0, 0, remove.into())
    }
}

/// (message, wParam, lParam) of the MSG at MSG_AT.
fn stored(ctx: &Context, long: bool) -> (u32, u64, u64) {
    if long {
        (
            ctx.memory.read(MSG_AT + 8),
            ctx.memory.read(MSG_AT + 16),
            ctx.memory.read(MSG_AT + 24),
        )
    } else {
        let [_, message, w, l]: [u32; 4] = ctx.memory.read(MSG_AT);
        (message, w.into(), l.into())
    }
}

/// The procedure saw the row's wParam and lParam, once, and the result is the row's.
fn check(long: bool, log: &Log, row: &str, result: u64) {
    assert_eq!(cut(long, result), field(long, row, "r"), "{row} r");
    let calls = std::mem::take(&mut *log.borrow_mut());
    assert_eq!(calls.len(), 1, "{row} {calls:x?}");
    let [_, _, w, l] = calls[0];
    assert_eq!(
        (w, l),
        (field(long, row, "w"), field(long, row, "l")),
        "{row}"
    );
}

fn sent_and_posted(long: bool) {
    let mut ctx = setup();
    let ctx = &mut ctx;
    let h = window(ctx, long, false);
    let log = install(long, |_, message| match message.checked_sub(WM_USER) {
        Some(1) => -5i64 as u64,
        Some(9) => 0x8000_0000,
        _ => VR,
    });
    let v = |x| Uptr(cut(long, x));

    for row in ["send.a", "send.w_to_a"] {
        let r = if row == "send.a" {
            wide::SendMessageA(ctx, h, WM_USER, v(VW), v(VL))
        } else {
            wide::SendMessageW(ctx, h, WM_USER, v(VW), v(VL))
        };
        check(long, &log, row, r.0);
    }
    let (w, l) = (v(-2i64 as u64), v(-3i64 as u64));
    let r = wide::SendMessageA(ctx, h, WM_USER + 1, w, l);
    check(long, &log, "send.negative", r.0);
    let both = v(0x8000_0000);
    let r = wide::SendMessageA(ctx, h, WM_USER + 9, both, both);
    check(long, &log, "send.bit31", r.0);

    // CallWindowProc with the program's own procedure.
    for row in ["callwndproc.a_pointer", "callwndproc.w_pointer"] {
        let proc_ = Uptr(procedure(long).into());
        let r = if row == "callwndproc.a_pointer" {
            wide::CallWindowProcA(ctx, proc_, h, WM_USER, v(VW), v(VL))
        } else {
            wide::CallWindowProcW(ctx, proc_, h, WM_USER, v(VW), v(VL))
        };
        check(long, &log, row, r.0);
    }

    // Posted: the queue keeps the values, and DispatchMessage hands them on.
    assert!(wide::PostMessageA(ctx, h, 0x402, v(VW), v(VL)));
    for (row, remove) in [("post.peek_noremove", false), ("post.getmessage", true)] {
        assert!(peek(ctx, long, false, remove), "{row}");
        let expected = (0x402, field(long, row, "w"), field(long, row, "l"));
        assert_eq!(stored(ctx, long), expected, "{row}");
    }
    let r = wide::DispatchMessageA(ctx, Ptr::new(MSG_AT));
    check(long, &log, "dispatch.a", r.0);
    assert!(wide::PostMessageW(ctx, h, 0x402, v(VW), v(VL)));
    assert!(peek(ctx, long, true, true));
    let r = wide::DispatchMessageW(ctx, Ptr::new(MSG_AT));
    check(long, &log, "dispatch.w_on_a", r.0);

    assert!(wide::PostMessageW(
        ctx,
        h,
        0x402,
        v(-2i64 as u64),
        v(-3i64 as u64)
    ));
    assert!(peek(ctx, long, true, true));
    let row = "post.negative.peekw";
    let expected = (0x402, field(long, row, "w"), field(long, row, "l"));
    assert_eq!(stored(ctx, long), expected, "{row}");

    let tid = ctx.thread_id;
    assert!(wide::PostThreadMessageA(ctx, tid, 0x403, v(VW), v(VL)));
    assert!(peek(ctx, long, false, true));
    let row = "postthread.peek";
    let expected = (0x403, field(long, row, "w"), field(long, row, "l"));
    assert_eq!(stored(ctx, long), expected, "{row}");
    // A thread message has no window: nothing is called.
    assert_eq!(wide::DispatchMessageA(ctx, Ptr::new(MSG_AT)).0, 0);
    assert!(log.borrow().is_empty());

    assert!(wide::SendNotifyMessageA(ctx, h, WM_USER, v(VW), v(VL)));
    check(long, &log, "notify.a", 1);
    assert!(wide::SendNotifyMessageW(ctx, h, WM_USER, v(VW), v(VL)));
    check(long, &log, "notify.w", 1);

    // lpdwResult is a pointer-sized store.
    for row in ["timeout.a", "timeout.w"] {
        ctx.memory.write(RES, [0xcccc_ccccu32; 4]);
        let r = if row == "timeout.a" {
            wide::SendMessageTimeoutA(ctx, h, WM_USER, v(VW), v(VL), 0, 5000, RES)
        } else {
            wide::SendMessageTimeoutW(ctx, h, WM_USER, v(VW), v(VL), 0, 5000, RES)
        };
        check(long, &log, row, r.into());
        let stored = if long {
            ctx.memory.read::<u64>(RES)
        } else {
            assert_eq!(ctx.memory.read::<u32>(RES + 4), 0xcccc_cccc);
            ctx.memory.read::<u32>(RES).into()
        };
        assert_eq!(stored, field(long, row, "result"), "{row}");
    }

    for row in ["callback.a", "callback.w"] {
        let data = field(long, row, "data");
        let callback = Uptr(procedure(long).into());
        let sent = if row == "callback.a" {
            wide::SendMessageCallbackA(ctx, h, WM_USER, v(VW), v(VL), callback, Uptr(data))
        } else {
            wide::SendMessageCallbackW(ctx, h, WM_USER, v(VW), v(VL), callback, Uptr(data))
        };
        assert!(sent, "{row}");
        let calls = std::mem::take(&mut *log.borrow_mut());
        assert_eq!(calls.len(), 2, "{row} {calls:x?}");
        let (w, l) = (field(long, row, "w"), field(long, row, "l"));
        assert_eq!((calls[0][2], calls[0][3]), (w, l), "{row}");
        let result = field(long, row, "result");
        assert_eq!((calls[1][2], calls[1][3]), (data, result), "{row}");
    }

    assert!(!wide::ReplyMessage(ctx, v(VR)));
    let r = wide::DefWindowProcA(ctx, h, Err(WM_USER), v(VW), v(VL));
    assert_eq!(r.0, field(long, "defproc.user", "r"));
    // WM_NCHITTEST with only upper halves in lParam: the point (0, 0).
    let l = v(0x1234_5678_0000_0000);
    let r = wide::DefWindowProcW(ctx, h, Err(0x0084), v(VW), l);
    assert_eq!(r.0, field(long, "defproc.nchittest_high_only", "r"));

    DestroyWindow(ctx, h);
    log.borrow_mut().clear();
    ctx.memory.write(RES, [0xcccc_ccccu32; 4]);
    let r = wide::SendMessageTimeoutA(ctx, h, WM_USER, v(VW), v(VL), 0, 5000, RES);
    assert_eq!(u64::from(r), field(long, "timeout.destroyed", "r"));
    assert_eq!(ctx.memory.read::<u32>(RES), 0);
    let high = if long { 0 } else { 0xcccc_cccc };
    assert_eq!(ctx.memory.read::<u32>(RES + 4), high);
    assert_eq!(wide::SendMessageA(ctx, h, WM_USER, v(VW), v(VL)).0, 0);
    assert!(!wide::PostMessageA(ctx, h, WM_USER, v(VW), v(VL)));
    assert!(log.borrow().is_empty());
}

#[test]
fn values_32() {
    in_own_process(concat!(module_path!(), "::values_32"), || {
        sent_and_posted(false)
    });
}

#[cfg(feature = "x64")]
#[test]
fn values_64() {
    in_own_process(concat!(module_path!(), "::values_64"), || {
        sent_and_posted(true)
    });
}

/// The A/W rows: a character message's wParam is mapped, every other bit is as recorded.
fn conversions(long: bool) {
    let mut ctx = setup();
    let ctx = &mut ctx;
    let ansi = window(ctx, long, false);
    let unicode = window(ctx, long, true);
    let log = install(long, |_, _| VR);
    let w = Uptr(cut(long, 0x1234_5678_0042_0041));
    let l = Uptr(cut(long, VL));
    for (name, message) in [
        ("char", 0x102),
        ("syschar", 0x106),
        ("deadchar", 0x103),
        ("sysdeadchar", 0x107),
        ("menuchar", 0x120),
        ("chartoitem", 0x2f),
        ("ime_char", 0x286),
        ("setpasswordchar", 0xcc),
    ] {
        for row in ["sendw_to_a", "senda_to_w"] {
            log.borrow_mut().clear();
            if row == "sendw_to_a" {
                wide::SendMessageW(ctx, ansi, message, w, l);
            } else {
                wide::SendMessageA(ctx, unicode, message, w, l);
            }
            let calls = log.borrow().clone();
            let got = calls
                .iter()
                .find(|c| c[1] == u64::from(message))
                .map(|c| (c[2], c[3]));
            let expected = (
                converted(long, name, row, "w"),
                converted(long, name, row, "l"),
            );
            assert_eq!(got, Some(expected), "{name} {row}");
        }
        for row in ["postw_peeka", "posta_peekw"] {
            let to_w = row == "posta_peekw";
            if to_w {
                assert!(wide::PostMessageA(ctx, ansi, message, w, l));
            } else {
                assert!(wide::PostMessageW(ctx, ansi, message, w, l));
            }
            assert!(peek(ctx, long, to_w, true), "{name} {row}");
            let expected = (
                message,
                converted(long, name, row, "w"),
                converted(long, name, row, "l"),
            );
            assert_eq!(stored(ctx, long), expected, "{name} {row}");
        }
    }
}

#[test]
fn conversions_32() {
    in_own_process(concat!(module_path!(), "::conversions_32"), || {
        conversions(false)
    });
}

#[cfg(feature = "x64")]
#[test]
fn conversions_64() {
    in_own_process(concat!(module_path!(), "::conversions_64"), || {
        conversions(true)
    });
}

/// Between threads: the sender's values, the receiver's result, ReplyMessage's value, the
/// timeout's stored result, a callback's data and result, and posts are all whole.
fn threads(long: bool) {
    const PLAIN: u32 = WM_USER + 0x10;
    const REPLY: u32 = WM_USER + 0x11;
    const POSTED: u32 = WM_USER + 0x12;
    const THREAD: u32 = WM_USER + 0x13;
    watchdog(120);
    let mut ctx = main_context();
    let ctx = &mut ctx;
    let h = window(ctx, long, false);
    let main = ctx.thread_id;
    let log = install(long, move |ctx, message| {
        if message == REPLY {
            let early = Uptr(cut(long, 0x1234_5678_0000_005a));
            wide::ReplyMessage(ctx, early);
            return 0x1234_5678_0000_0066;
        }
        VR
    });
    // What the worker saw: each result, then the callback's data and result.
    let seen: Arc<Mutex<Vec<u64>>> = Arc::default();
    let done = Arc::new(AtomicBool::new(false));
    let out = seen.clone();
    let raw = h.to_raw();
    let worker = spawn(2, &done, move |ctx| {
        set_width(ctx, long);
        let calls = install(long, |_, _| 0);
        let h = HWND::from_raw(raw);
        let (w, l) = (Uptr(cut(long, VW)), Uptr(cut(long, VL)));
        let push = |v| out.lock().unwrap().push(v);
        push(cut(long, wide::SendMessageA(ctx, h, PLAIN, w, l).0));
        push(cut(long, wide::SendMessageA(ctx, h, REPLY, w, l).0));
        ctx.memory.write(RES, [0u64; 1]);
        wide::SendMessageTimeoutA(ctx, h, PLAIN, w, l, 0, 60_000, RES);
        push(ctx.memory.read::<u64>(RES));
        let callback = Uptr(procedure(long).into());
        let data = Uptr(cut(long, 0x1234_5678_0000_7777));
        wide::SendMessageCallbackA(ctx, h, PLAIN, w, l, callback, data);
        for _ in 0..4000 {
            peek(ctx, long, false, true);
            if !calls.borrow().is_empty() {
                break;
            }
            crate::kernel32::Sleep(ctx, 5);
        }
        if let Some(c) = calls.borrow().first() {
            push(c[2]);
            push(c[3]);
        }
        wide::PostMessageA(ctx, h, POSTED, w, l);
        wide::PostThreadMessageA(ctx, main, THREAD, w, l);
    });
    let mut posted = Vec::new();
    for _ in 0..8000 {
        while peek(ctx, long, false, true) {
            let (message, w, l) = stored(ctx, long);
            if message == POSTED || message == THREAD {
                posted.push((message, w, l));
            }
        }
        if done.load(Ordering::SeqCst) && posted.len() >= 2 {
            break;
        }
        crate::kernel32::Sleep(ctx, 5);
    }
    join(worker);
    let expected = [
        field(long, "thread.send.a", "r"),
        field(long, "thread.replymessage", "r"),
        field(long, "thread.timeout", "result"),
        field(long, "thread.callback", "data"),
        field(long, "thread.callback", "result"),
    ];
    assert_eq!(seen.lock().unwrap().as_slice(), expected);
    let values = |row| (field(long, row, "w"), field(long, row, "l"));
    let (w, l) = values("thread.post");
    let (tw, tl) = values("thread.postthread");
    assert_eq!(posted, [(POSTED, w, l), (THREAD, tw, tl)]);
    let calls = log.borrow();
    assert!(!calls.is_empty());
    for c in calls.iter().filter(|c| c[1] >= u64::from(WM_USER)) {
        assert_eq!((c[2], c[3]), values("thread.send.a"));
    }
}

#[test]
fn threads_32() {
    in_own_process(concat!(module_path!(), "::threads_32"), || threads(false));
}

#[cfg(feature = "x64")]
#[test]
fn threads_64() {
    in_own_process(concat!(module_path!(), "::threads_64"), || threads(true));
}

/// A timer PeekMessage has shown a 64-bit program stays before what is posted afterwards.
#[cfg(feature = "x64")]
#[test]
fn a_seen_timer_keeps_its_place_for_a_64_bit_caller() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_seen_timer_keeps_its_place_for_a_64_bit_caller"
        ),
        || {
            const WM_TIMER: u32 = 0x0113;
            let mut ctx = setup();
            let ctx = &mut ctx;
            let h = window(ctx, true, false);
            SetTimer(ctx, h, crate::Uptr(7), 10, Ptr::new(0));
            let mut seen = false;
            for _ in 0..400 {
                if peek(ctx, true, false, false) {
                    seen = stored(ctx, true).0 == WM_TIMER;
                    break;
                }
                crate::kernel32::Sleep(ctx, 5);
            }
            assert!(seen, "no timer");
            assert!(wide::PostMessageA(ctx, h, WM_USER, Uptr(VW), Uptr(VL)));
            assert!(peek(ctx, true, false, true));
            assert_eq!(stored(ctx, true), (WM_TIMER, 7, 0));
            KillTimer(ctx, h, crate::Uptr(7));
            assert!(peek(ctx, true, false, true));
            assert_eq!(stored(ctx, true), (WM_USER, VW, VL));
        },
    );
}

/// TranslateAccelerator with a 64-bit MSG: the key's WM_COMMAND, nothing for a wParam that is
/// the key only in its low half, and nothing written past the MSG.
#[cfg(feature = "x64")]
#[test]
fn an_accelerator_from_a_64_bit_msg() {
    in_own_process(
        concat!(module_path!(), "::an_accelerator_from_a_64_bit_msg"),
        || {
            const WM_KEYDOWN: u32 = 0x0100;
            const VK_F5: u64 = 0x74;
            const FVIRTKEY: u8 = 1;
            let mut ctx = setup();
            let ctx = &mut ctx;
            let h = window(ctx, true, false);
            let log = install(true, |_, _| 0);
            let mut entry = vec![FVIRTKEY, 0];
            entry.extend_from_slice(&(VK_F5 as u16).to_le_bytes());
            entry.extend_from_slice(&0x8123u16.to_le_bytes());
            crate::guest::write_bytes(&mut ctx.memory, DATA_AT, &entry);
            let table = CreateAcceleratorTableA(ctx, DATA_AT, 1);
            assert_ne!(table, 0);
            let hwnd = crate::guest::handle64(h.to_raw());
            let args = [hwnd, u64::from(table), u64::from(MSG_AT)];
            for (row, w) in [("accel.f5", VK_F5), ("accel.f5_high", VW << 32 | VK_F5)] {
                ctx.memory.write(MSG_AT + 48, 0xcccc_ccccu32);
                assert!(wide::PostMessageA(ctx, h, WM_KEYDOWN, Uptr(w), Uptr(1)));
                assert!(peek(ctx, true, false, true));
                log.borrow_mut().clear();
                let r = call_win64(ctx, TranslateAcceleratorA_win64, &args) as u32;
                assert_eq!(u64::from(r), field(true, row, "r"), "{row}");
                let calls = log.borrow().clone();
                assert_eq!(calls.len() as u64, field(true, row, "calls"), "{row}");
                if let Some(c) = calls.first() {
                    let expected = (field(true, row, "w"), field(true, row, "l"));
                    assert_eq!((c[2], c[3]), expected, "{row}");
                }
                assert_eq!(ctx.memory.read::<u32>(MSG_AT + 48), 0xcccc_cccc);
            }
        },
    );
}

/// IsDialogMessage with a 64-bit MSG dispatches it whole and writes nothing past it.
#[cfg(feature = "x64")]
#[test]
fn is_dialog_message_from_a_64_bit_msg() {
    in_own_process(
        concat!(module_path!(), "::is_dialog_message_from_a_64_bit_msg"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let h = window(ctx, true, false);
            let log = install(true, |_, _| 0);
            ctx.memory.write(MSG_AT + 48, 0xcccc_ccccu32);
            assert!(wide::PostMessageA(ctx, h, WM_USER, Uptr(VW), Uptr(VL)));
            assert!(peek(ctx, true, false, true));
            let hwnd = crate::guest::handle64(h.to_raw());
            let args = [hwnd, u64::from(MSG_AT)];
            let r = call_win64(ctx, IsDialogMessageA_win64, &args) as u32;
            assert_eq!(r, 1);
            assert_eq!(
                log.borrow().as_slice(),
                [[hwnd, u64::from(WM_USER), VW, VL]]
            );
            assert_eq!(ctx.memory.read::<u32>(MSG_AT + 48), 0xcccc_cccc);
        },
    );
}

/// A modal dialog's loop run for a 64-bit program: a posted message reaches its window whole,
/// and EndDialog ends the loop.
#[cfg(feature = "x64")]
#[test]
fn a_modal_loop_for_a_64_bit_caller() {
    in_own_process(
        concat!(module_path!(), "::a_modal_loop_for_a_64_bit_caller"),
        || {
            const WM_ENTERIDLE: u32 = 0x0121;
            let mut ctx = setup();
            let ctx = &mut ctx;
            let h = window(ctx, true, false);
            let log = install(true, |ctx, message| {
                if message == WM_ENTERIDLE {
                    // lParam (SEEN_64's fourth slot) is the dialog.
                    let dialog = ctx.memory.read::<u64>(SEEN_64 + 24) as u32;
                    EndDialog(ctx, HWND::from_raw(dialog), 7);
                }
                0
            });
            // A DLGTEMPLATE with no controls, menu, class or title.
            let mut template = WS_POPUP.to_le_bytes().to_vec();
            template.resize(24, 0);
            template[14] = 100; // cx
            template[16] = 40; // cy
            crate::guest::write_bytes(&mut ctx.memory, DATA_AT, &template);
            assert!(wide::PostMessageA(ctx, h, WM_USER, Uptr(VW), Uptr(VL)));
            let r = DialogBoxIndirectParamA(ctx, HINSTANCE, DATA_AT, h, Ptr::new(0), 0);
            assert_eq!(r, 7);
            let posted = log
                .borrow()
                .iter()
                .find(|c| c[1] == u64::from(WM_USER))
                .map(|c| (c[2], c[3]));
            assert_eq!(posted, Some((VW, VL)));
        },
    );
}
