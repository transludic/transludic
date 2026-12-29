//! What a 64-bit program sees of a timer's id, of the structure a WH_CBT hook gets with
//! HCBT_ACTIVATE, and of TranslateMDISysAccel's MSG. Recorded:
//! testdata/rev_msg64{,.w64}.wine.txt (the 32-bit rows are the 32-bit tests' values).

#[cfg(feature = "x64")]
use std::{cell::RefCell, rc::Rc};

use runtime::Context;

#[cfg(feature = "x64")]
use crate::test_util::{CALLBACK_64, SEEN_64, call_win64};
use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const FILE32: &str = include_str!("testdata/rev_msg64.wine.txt");
#[cfg(feature = "x64")]
const FILE64: &str = include_str!("testdata/rev_msg64.w64.wine.txt");

const CLASS: u32 = 0x1_0000;
const CHILD_CLASS: u32 = 0x1_0020;
const MDICLIENT: u32 = 0x1_0040;
const TITLE: u32 = 0x1_0060;
const WCX: u32 = 0x1_0100;
#[cfg(feature = "x64")]
const CLIENT_CREATE: u32 = 0x1_0200;
#[cfg(feature = "x64")]
const KEYS: u32 = 0x1_0300;
const MSG_AT: u32 = 0x1_0500;
const HINSTANCE: u32 = 0x40_0000;

const WS_POPUP: u32 = 0x8000_0000;
#[cfg(feature = "x64")]
/// WS_CHILD | WS_VISIBLE
const CHILD: u32 = 0x5000_0000;
#[cfg(feature = "x64")]
/// WS_VISIBLE | WS_CAPTION | WS_SYSMENU
const FRAMED: u32 = 0x10c8_0000;
const WM_QUERYOPEN: u32 = 0x0013;
const WM_NCCREATE: u32 = 0x0081;
const WM_TIMER: u32 = 0x0113;

/// The rest of the first row that starts with `head` and has `key=`: the key's value.
fn field(file: &'static str, head: &str, key: &str) -> &'static str {
    let head = format!("{head} ");
    let key = format!("{key}=");
    file.lines()
        .filter_map(|row| row.strip_prefix(&head))
        .find_map(|rest| {
            rest.split_whitespace()
                .find_map(|token| token.strip_prefix(&key))
        })
        .unwrap_or_else(|| panic!("not recorded: {head}{key}"))
}

/// A field in hex; "hi:lo" is one value.
fn value(file: &'static str, head: &str, key: &str) -> u64 {
    let text = field(file, head, key).replace(':', "");
    u64::from_str_radix(&text, 16).unwrap_or_else(|_| panic!("{head} {key}={text}"))
}

fn context() -> Context {
    let mut ctx = context_of(0x40_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x20_0000);
    for (at, text) in [
        (CLASS, &b"RevTop\0"[..]),
        (CHILD_CLASS, b"RevChild\0"),
        (MDICLIENT, b"mdiclient\0"),
        (TITLE, b"t\0"),
    ] {
        assert!(crate::guest::write_bytes(&mut ctx.memory, at, text));
    }
    ctx
}

/// The 32-bit window procedures: DefMDIChildProc for a child of an MDI client, else the answers
/// creation and a restore need.
fn procedures_32() {
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _, a| {
            procedures_32();
            let [hwnd, msg, w, l, _] = a;
            let h = HWND::from_raw(hwnd);
            let parent = GetParent(ctx, h).to_raw();
            ctx.cpu.regs.eax = if super::mdi::is_client(parent) {
                DefMDIChildProcA(ctx, h, FromABIParam::from_abi(msg), w, l)
            } else {
                u32::from(msg == WM_NCCREATE || msg == WM_QUERYOPEN)
            };
        }))
    });
}

fn register(ctx: &mut Context, class: u32) {
    let fields = [48, 0, CALLBACK_4, 0, 0, HINSTANCE, 0, 0, 0, 0, class, 0];
    ctx.memory.write::<[u32; 12]>(WCX, fields);
    assert_ne!(RegisterClassExA(ctx, WCX), 0);
}

/// CreateWindowExA by a 32-bit caller.
fn create(ctx: &mut Context, class: u32, style: u32, parent: HWND, param: u32) -> HWND {
    let h = CreateWindowExA(
        ctx,
        0,
        Ptr::new(class),
        Ptr::new(TITLE),
        style,
        0,
        0,
        CW::from_abi(300),
        CW::from_abi(200),
        parent,
        0,
        HINSTANCE,
        Ptr::new(param),
    );
    assert!(!h.is_null());
    h
}

/// A program of 64-bit code from here on: `windows` get the 64-bit procedure, and `answer` gets
/// each call's four arguments (a window's or a hook's) and gives the result.
#[cfg(feature = "x64")]
fn go_64(
    ctx: &mut Context,
    windows: &[HWND],
    answer: impl Fn(&mut Context, [u64; 4]) -> u64 + 'static,
) {
    const GWL_WNDPROC: i32 = -4;
    for &h in windows {
        assert_ne!(SetWindowLongA(ctx, h, GWL_WNDPROC, CALLBACK_64), 0);
    }
    ctx.cpu.long_mode = true;
    ctx.cpu64.regs.rsp = 0x7000;
    ctx.cpu.regs.esp = 0x7000;
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _, _| {
            let args: [u64; 4] = ctx.memory.read(SEEN_64);
            ctx.cpu64.regs.rax = answer(ctx, args);
        }))
    });
}

/// Until `peek` takes the window's WM_TIMER. (A bound on the looks, not on the time: the timer is
/// due long before them.)
fn wait_timer(ctx: &mut Context, h: HWND, mut peek: impl FnMut(&mut Context) -> bool) {
    for _ in 0..2000 {
        if peek(ctx) {
            return;
        }
        crate::kernel32::Sleep(ctx, 5);
    }
    panic!("no WM_TIMER for {:#x}", h.to_raw());
}

/// A timer id with bit 31 set, an address above 2 GB for one, comes back as it was given: from
/// SetTimer, in WM_TIMER's wParam, to the timer procedure and to KillTimer.
#[cfg(feature = "x64")]
#[test]
fn a_timer_id_with_bit_31_64() {
    in_own_process(
        concat!(module_path!(), "::a_timer_id_with_bit_31_64"),
        || {
            const ID: u64 = 0x9000_0000;
            let mut ctx = context();
            let ctx = &mut ctx;
            procedures_32();
            register(ctx, CLASS);
            let h = create(ctx, CLASS, WS_POPUP, HWND::null(), 0);
            let ids: Rc<RefCell<Vec<u64>>> = Rc::default();
            let out = ids.clone();
            go_64(ctx, &[h], move |_, [_, msg, id, _]| {
                if msg == u64::from(WM_TIMER) {
                    out.borrow_mut().push(id);
                }
                0
            });
            let hwnd = crate::guest::handle64(h.to_raw());
            let timer = u64::from(WM_TIMER);
            let peek = [MSG_AT.into(), hwnd, timer, timer, 1];
            let expected = |key| value(FILE64, "timer bit31", key);

            let set = call_win64(ctx, SetTimer_win64, &[hwnd, ID, 10, 0]);
            assert_eq!(set, expected("set"));
            wait_timer(ctx, h, |ctx| {
                call_win64(ctx, PeekMessageA_win64, &peek) as u32 != 0
            });
            assert_eq!(ctx.memory.read::<u32>(MSG_AT + 8), WM_TIMER);
            assert_eq!(ctx.memory.read::<u64>(MSG_AT + 16), expected("w"));
            let killed = call_win64(ctx, KillTimer_win64, &[hwnd, ID]) as u32;
            assert_eq!(u64::from(killed), expected("kill"));

            let proc_ = u64::from(CALLBACK_64);
            call_win64(ctx, SetTimer_win64, &[hwnd, ID, 10, proc_]);
            wait_timer(ctx, h, |ctx| {
                call_win64(ctx, PeekMessageA_win64, &peek) as u32 != 0
            });
            call_win64(ctx, KillTimer_win64, &[hwnd, ID]);
            ids.borrow_mut().clear();
            call_win64(ctx, DispatchMessageA_win64, &[MSG_AT.into()]);
            let id = value(FILE64, "timer bit31 proc", "id");
            assert_eq!(ids.borrow().as_slice(), [id]);
        },
    );
}

/// The same id in a 32-bit program.
#[test]
fn a_timer_id_with_bit_31_32() {
    in_own_process(
        concat!(module_path!(), "::a_timer_id_with_bit_31_32"),
        || {
            const ID: u32 = 0x9000_0000;
            let mut ctx = context();
            let ctx = &mut ctx;
            procedures_32();
            register(ctx, CLASS);
            let h = create(ctx, CLASS, WS_POPUP, HWND::null(), 0);
            let expected = |key| value(FILE32, "timer bit31", key);
            let set = SetTimer(ctx, h, crate::Uptr::from(ID), 10, Ptr::new(0)).low();
            assert_eq!(u64::from(set), expected("set"));
            wait_timer(ctx, h, |ctx| {
                PeekMessageA(ctx, Ptr::new(MSG_AT), h, WM_TIMER, WM_TIMER, 1)
            });
            let w = ctx.memory.read::<u32>(MSG_AT + 8);
            assert_eq!(u64::from(w), expected("w"));
            assert_eq!(
                u64::from(KillTimer(ctx, h, crate::Uptr::from(ID))),
                expected("kill")
            );
        },
    );
}

/// A WH_CBT hook's HCBT_ACTIVATE: lParam is the program's CBTACTIVATESTRUCT, with hWndActive in
/// 8 bytes at 8.
#[cfg(feature = "x64")]
#[test]
fn hcbt_activate_structure_64() {
    in_own_process(
        concat!(module_path!(), "::hcbt_activate_structure_64"),
        || {
            const WH_CBT: i32 = 5;
            const HCBT_ACTIVATE: u64 = 5;
            let mut ctx = context();
            let ctx = &mut ctx;
            procedures_32();
            register(ctx, CLASS);
            let top = create(ctx, CLASS, WS_POPUP, HWND::null(), 0);
            let other = create(ctx, CLASS, WS_POPUP, HWND::null(), 0);
            SetActiveWindow(ctx, top);

            let at: u32 = field(FILE64, "CBTACTIVATESTRUCT", "hWndActive")
                .parse()
                .unwrap_or_else(|_| panic!("hWndActive's offset"));
            let seen: Rc<RefCell<Vec<(u64, u32, u64)>>> = Rc::default();
            let out = seen.clone();
            go_64(ctx, &[top, other], move |ctx, [code, w, l, _]| {
                // (One address for hook and windows: a window handle is no small number.)
                if code == HCBT_ACTIVATE {
                    let l = l as u32;
                    let active = ctx.memory.read::<u64>(l.wrapping_add(at));
                    out.borrow_mut()
                        .push((w, ctx.memory.read::<u32>(l), active));
                }
                0
            });
            let tid = ctx.thread_id;
            assert_ne!(SetWindowsHookExA(ctx, WH_CBT, CALLBACK_64, 0, tid), 0);
            for (window, previous, name) in [(other, top, "other"), (top, other, "top")] {
                // Nothing left on the stack passes for the structure.
                assert!(crate::guest::write_bytes(
                    &mut ctx.memory,
                    0x6e00,
                    &[0xcc; 0x200]
                ));
                seen.borrow_mut().clear();
                SetActiveWindow(ctx, window);
                let row = format!("activate window={name}");
                let mouse = value(FILE64, &row, "mouse") as u32;
                let handle = |h: HWND| crate::guest::handle64(h.to_raw());
                assert_eq!(
                    seen.borrow().as_slice(),
                    [(handle(window), mouse, handle(previous))],
                    "{row}"
                );
            }
        },
    );
}

/// TranslateMDISysAccel reads the program's MSG: its rows, with a 48-byte one. The windows are
/// made by 32-bit calls (the MDI structures are not what is tested).
#[cfg(feature = "x64")]
#[test]
fn mdi_accelerators_from_a_64_bit_msg() {
    in_own_process(
        concat!(module_path!(), "::mdi_accelerators_from_a_64_bit_msg"),
        || {
            const WM_KEYDOWN: u32 = 0x0100;
            const WM_KEYUP: u32 = 0x0101;
            const WM_SYSCOMMAND: u64 = 0x0112;
            const VK_CONTROL: u32 = 0x11;
            const VK_F4: u64 = 0x73;
            let mut ctx = context();
            let ctx = &mut ctx;
            procedures_32();
            register(ctx, CLASS);
            register(ctx, CHILD_CLASS);
            let top = create(ctx, CLASS, FRAMED, HWND::null(), 0);
            ctx.memory.write::<[u32; 2]>(CLIENT_CREATE, [0, 100]);
            let client = create(ctx, MDICLIENT, CHILD, top, CLIENT_CREATE);
            let child = CreateMDIWindowA(
                ctx,
                CHILD_CLASS,
                TITLE,
                FRAMED,
                0,
                0,
                100,
                80,
                client.to_raw(),
                HINSTANCE,
                0,
            );
            assert_ne!(child, 0);

            let sent: Rc<RefCell<Vec<(u64, u64)>>> = Rc::default();
            let out = sent.clone();
            let windows = [top, HWND::from_raw(child)];
            go_64(ctx, &windows, move |_, [_, msg, w, l]| {
                if msg == WM_SYSCOMMAND {
                    out.borrow_mut().push((w, l));
                }
                0
            });
            for (name, message, key, control) in [
                ("ctrl_f4", WM_KEYDOWN, VK_F4, true),
                ("f4", WM_KEYDOWN, VK_F4, false),
                ("ctrl_f4_up", WM_KEYUP, VK_F4, true),
                ("ctrl_a", WM_KEYDOWN, 0x41, true),
            ] {
                let mut keys = [0u8; 256];
                if let Some(k) = keys.get_mut(VK_CONTROL as usize) {
                    *k = if control { 0x80 } else { 0 };
                }
                assert!(crate::guest::write_bytes(&mut ctx.memory, KEYS, &keys));
                assert!(SetKeyboardState(ctx, KEYS));
                assert!(crate::guest::write_bytes(&mut ctx.memory, MSG_AT, &[0; 48]));
                let hwnd = |h: u32| crate::guest::handle64(h);
                ctx.memory.write::<u64>(MSG_AT, hwnd(child));
                ctx.memory.write::<u32>(MSG_AT + 8, message);
                ctx.memory.write::<u64>(MSG_AT + 16, key);
                ctx.memory.write::<u64>(MSG_AT + 24, 1);
                sent.borrow_mut().clear();
                let args = [hwnd(client.to_raw()), MSG_AT.into()];
                let r = call_win64(ctx, TranslateMDISysAccel_win64, &args) as u32;
                let row = format!("mdi {name}");
                assert_eq!(u64::from(r), value(FILE64, &row, "r"), "{row}");
                let sent = sent.borrow();
                assert_eq!(sent.len() as u64, value(FILE64, &row, "sent"), "{row}");
                if let Some(&got) = sent.first() {
                    let expected = (value(FILE64, &row, "w"), value(FILE64, &row, "l"));
                    assert_eq!(got, expected, "{row}");
                }
            }
        },
    );
}

/// An id above 32 bits is another id than its low half, and comes back whole
/// (testdata/user32_64_values.w64.wine.txt).
#[cfg(feature = "x64")]
#[test]
fn a_timer_id_above_32_bits_64() {
    in_own_process(
        concat!(module_path!(), "::a_timer_id_above_32_bits_64"),
        || {
            const VALUES: &str = include_str!("testdata/user32_64_values.w64.wine.txt");
            const ID: u64 = 0x1234_5678_0000_0051;
            let mut ctx = context();
            let ctx = &mut ctx;
            procedures_32();
            register(ctx, CLASS);
            let h = create(ctx, CLASS, WS_POPUP, HWND::null(), 0);
            go_64(ctx, &[h], |_, _| 0);
            let hwnd = crate::guest::handle64(h.to_raw());
            let timer = u64::from(WM_TIMER);
            let set = call_win64(ctx, SetTimer_win64, &[hwnd, ID, 10, 0]);
            assert_eq!(set, value(VALUES, "settimer.hwnd", "r"));
            let peek = [MSG_AT.into(), hwnd, timer, timer, 1];
            wait_timer(ctx, h, |ctx| {
                call_win64(ctx, PeekMessageA_win64, &peek) as u32 != 0
            });
            let w = ctx.memory.read::<u64>(MSG_AT + 16);
            assert_eq!(w, value(VALUES, "settimer.message", "w"));
            for (row, id) in [
                ("killtimer.low_only", ID as u32 as u64),
                ("killtimer.full", ID),
            ] {
                crate::kernel32::set_last_error(0x1234);
                let r = call_win64(ctx, KillTimer_win64, &[hwnd, id]) as u32;
                assert_eq!(u64::from(r), value(VALUES, row, "r"), "{row}");
                let error = u64::from(crate::kernel32::last_error());
                assert_eq!(error, value(VALUES, row, "err"), "{row}");
            }
        },
    );
}

/// What isn't done is refused with an error, and no size is left unset.
#[test]
fn a_devices_details_are_refused() {
    in_own_process(
        concat!(module_path!(), "::a_devices_details_are_refused"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            const RIDI_DEVICENAME: u32 = 0x2000_0007;
            ctx.memory.write::<u32>(MSG_AT, 0xcccc_cccc);
            let r = GetRawInputDeviceInfoA(ctx, 1, RIDI_DEVICENAME, 0, MSG_AT);
            assert_eq!((r, ctx.memory.read::<u32>(MSG_AT)), (u32::MAX, 0));
            assert_eq!(crate::kernel32::last_error(), 120);
        },
    );
}
