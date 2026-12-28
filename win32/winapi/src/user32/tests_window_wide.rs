//! Window creation by a 64-bit program (issue 3526): WNDCLASS(EX), CreateWindowEx and its
//! CREATESTRUCT, the WH_CBT hook's CBT_CREATEWND, extra bytes, window ids and properties. A
//! 32-bit caller's layouts stay as they were. Rows: testdata/user32_64_values{,.w64}.wine.txt;
//! offsets: testdata/user32_64_layout.w64.wine.txt (CREATESTRUCTA, WNDCLASSA, WNDCLASSEXA,
//! CBT_CREATEWNDA).
//!
//! Not asserted: the create rows' last error (578 on success too), getprop.gone's last error
//! (a removed property's name keeps its atom here), the id rows' getmenu (GetMenu of a child is
//! 32 bits), getdlgitem_low_finds (GetDlgItem compares 32 bits) and command (a built-in
//! button), and enumprops/enumpropsex (not implemented).

use std::{cell::RefCell, rc::Rc};

use runtime::Context;

#[cfg(feature = "x64")]
use crate::test_util::{CALLBACK_64, SEEN_64, call_win64};
use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_3, CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const FILE32: &str = include_str!("testdata/user32_64_values.wine.txt");
#[cfg(feature = "x64")]
const FILE64: &str = include_str!("testdata/user32_64_values.w64.wine.txt");

const NAME_A: u32 = 0x1_0000;
const NAME_C: u32 = 0x1_0010;
const EMPTY: u32 = 0x1_0020;
const P1: u32 = 0x1_0030;
const P2: u32 = 0x1_0038;
const EDIT: u32 = 0x1_0040;
const LISTBOX: u32 = 0x1_0050;
const TITLE: u32 = 0x1_0060;
const WCX: u32 = 0x1_0100;
const OUT: u32 = 0x1_0200;
const HINSTANCE: u32 = 0x40_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WM_CREATE: u64 = 0x0001;
const WM_QUERYOPEN: u64 = 0x0013;
const WM_NCCREATE: u64 = 0x0081;
const WH_CBT: i32 = 5;
const HCBT_CREATEWND: u64 = 3;
const GWLP_ID: i32 = -12;
const GWLP_USERDATA: i32 = -21;

/// The probe's BIG(low): something above bit 31 in a 64-bit program, the low part alone in a
/// 32-bit one.
fn big(long: bool, low: u32) -> u64 {
    cut(long, 0x1234_5678_0000_0000 | u64::from(low))
}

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

/// The first recorded row from the line that starts with `section` on that starts with `head`.
fn recorded(long: bool, section: &str, head: &str) -> &'static str {
    file(long)
        .lines()
        .skip_while(|l| !l.starts_with(section))
        .map(str::trim_start)
        .find(|l| l.starts_with(head))
        .unwrap_or_else(|| panic!("not recorded: {head}"))
}

/// `key=` of a row. "hi:lo" is one value.
fn value(row: &str, key: &str) -> u64 {
    let key = format!("{key}=");
    row.split_whitespace()
        .find_map(|token| token.strip_prefix(&key))
        .and_then(|v| u64::from_str_radix(&v.replace(':', ""), 16).ok())
        .unwrap_or_else(|| panic!("no {key} in {row}"))
}

/// From here on `ctx` is code of this width.
fn set_width(ctx: &mut Context, long: bool) {
    #[cfg(feature = "x64")]
    if long {
        ctx.cpu.long_mode = true;
        ctx.cpu64.regs.rsp = 0x7000;
        ctx.cpu.regs.esp = 0x7000;
    }
    let _ = (ctx, long);
}

/// A call through a Win64 wrapper; only the 64-bit tests get here.
#[cfg(feature = "x64")]
fn call64(ctx: &mut Context, f: fn(&mut Context) -> runtime::Cont, args: &[u64]) -> u64 {
    let rsp = ctx.cpu64.regs.rsp;
    let result = call_win64(ctx, f, args);
    ctx.cpu64.regs.rsp = rsp;
    result
}

fn setup(long: bool) -> Context {
    let mut ctx = context_of(0x40_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x20_0000);
    for (at, text) in [
        (NAME_A, &b"vA\0"[..]),
        (NAME_C, b"vC\0"),
        (EMPTY, b"\0"),
        (P1, b"p1\0"),
        (P2, b"p2\0"),
    ] {
        crate::guest::write_bytes(&mut ctx.memory, at, text);
    }
    set_width(&mut ctx, long);
    ctx
}

/// The test's procedures of this host thread: `answer(ctx, hook, args)` gets a window
/// procedure's (hwnd, message, wParam, lParam), or with `hook` a hook's (code, wParam, lParam).
fn install(long: bool, answer: impl Fn(&mut Context, bool, [u64; 4]) -> u64 + 'static) {
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, addr, a| {
            let slots: [u64; 4] = a.first_chunk::<4>().map_or([0; 4], |a| a.map(u64::from));
            #[cfg(feature = "x64")]
            if long {
                let args: [u64; 4] = ctx.memory.read(SEEN_64);
                // One address for both: a window handle is at least 0x10000, a hook code small.
                let hook = args[0] < 0x100;
                ctx.cpu64.regs.rax = answer(ctx, hook, args);
                return;
            }
            let _ = long;
            ctx.cpu.regs.eax = answer(ctx, addr == CALLBACK_3, slots) as u32;
        }))
    });
}

/// What a window procedure answers when the test doesn't say.
fn usual(message: u64) -> u64 {
    u64::from(message == WM_NCCREATE || message == WM_QUERYOPEN)
}

/// The pointer-sized value at `at`, for a caller of this width.
fn pointer(ctx: &Context, long: bool, at: u64) -> u64 {
    if long {
        ctx.memory.read(at as u32)
    } else {
        ctx.memory.read::<u32>(at as u32).into()
    }
}

/// The offset of CREATESTRUCT's field `i` (in its order) for a caller of this width, and whether
/// it is 8 bytes.
fn cs_field(long: bool, i: usize) -> (u64, bool) {
    const WIDE: [(u64, bool); 12] = [
        (0, true),
        (8, true),
        (16, true),
        (24, true),
        (32, false),
        (36, false),
        (40, false),
        (44, false),
        (48, false),
        (56, true),
        (64, true),
        (72, false),
    ];
    if long {
        WIDE.get(i).copied().unwrap_or((0, false))
    } else {
        ((i as u64).saturating_mul(4), false)
    }
}

/// CREATESTRUCT's field `i` of the one at `at`.
fn cs_value(ctx: &Context, long: bool, at: u64, i: usize) -> u64 {
    let (offset, whole) = cs_field(long, i);
    let from = at.wrapping_add(offset) as u32;
    if whole {
        ctx.memory.read(from)
    } else {
        ctx.memory.read::<u32>(from).into()
    }
}

/// RegisterClassExA of the class named at `name`, with the test's procedure and `extra` bytes
/// for both the class and each window.
fn register(ctx: &mut Context, long: bool, name: u32, extra: u32) {
    #[cfg(feature = "x64")]
    if long {
        crate::guest::write_bytes(&mut ctx.memory, WCX, &[0; 80]);
        ctx.memory.write::<u32>(WCX, 80);
        ctx.memory.write::<u64>(WCX + 8, CALLBACK_64.into());
        ctx.memory.write::<u32>(WCX + 16, extra);
        ctx.memory.write::<u32>(WCX + 20, extra);
        ctx.memory.write::<u64>(WCX + 24, HINSTANCE.into());
        ctx.memory.write::<u64>(WCX + 64, name.into());
        assert_ne!(call64(ctx, RegisterClassExA_win64, &[WCX.into()]) as u16, 0);
        return;
    }
    let _ = long;
    let fields = [
        48, 0, CALLBACK_4, extra, extra, HINSTANCE, 0, 0, 0, 0, name, 0,
    ];
    ctx.memory.write::<[u32; 12]>(WCX, fields);
    assert_ne!(RegisterClassExA(ctx, WCX), 0);
}

/// CreateWindowExA of a 5 by 5 window at (0, 0) by a caller of this width.
#[allow(clippy::too_many_arguments)]
fn create_named(
    ctx: &mut Context,
    long: bool,
    name: u32,
    class: u32,
    style: u32,
    parent: u32,
    menu: u64,
    param: u64,
) -> u32 {
    #[cfg(feature = "x64")]
    if long {
        let args = [
            0,
            class.into(),
            name.into(),
            style.into(),
            0,
            0,
            5,
            5,
            parent.into(),
            menu,
            HINSTANCE.into(),
            param,
        ];
        return call64(ctx, CreateWindowExA_win64, &args) as u32;
    }
    let _ = long;
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(class),
        Ptr::new(name),
        style,
        0,
        0,
        CW::from_abi(5),
        CW::from_abi(5),
        HWND::from_raw(parent),
        menu as u32,
        HINSTANCE,
        Ptr::new(param as u32),
    )
    .to_raw()
}

/// create_named with an empty title.
fn create(
    ctx: &mut Context,
    long: bool,
    class: u32,
    style: u32,
    parent: u32,
    menu: u64,
    param: u64,
) -> u32 {
    create_named(ctx, long, EMPTY, class, style, parent, menu, param)
}

fn get_long_ptr(ctx: &mut Context, long: bool, hwnd: u32, index: i32) -> u64 {
    #[cfg(feature = "x64")]
    if long {
        let args = [u64::from(hwnd), i64::from(index) as u64];
        return call64(ctx, GetWindowLongPtrA_win64, &args);
    }
    let _ = long;
    GetWindowLongA(ctx, HWND::from_raw(hwnd), index).into()
}

fn set_long_ptr(ctx: &mut Context, long: bool, hwnd: u32, index: i32, v: u64) -> u64 {
    #[cfg(feature = "x64")]
    if long {
        let args = [u64::from(hwnd), i64::from(index) as u64, v];
        return call64(ctx, SetWindowLongPtrA_win64, &args);
    }
    let _ = long;
    SetWindowLongA(ctx, HWND::from_raw(hwnd), index, v as u32).into()
}

fn get_class_ptr(ctx: &mut Context, long: bool, hwnd: u32, index: i32) -> u64 {
    #[cfg(feature = "x64")]
    if long {
        let args = [u64::from(hwnd), i64::from(index) as u64];
        return call64(ctx, GetClassLongPtrA_win64, &args);
    }
    let _ = long;
    GetClassLongA(ctx, HWND::from_raw(hwnd), index).into()
}

fn set_class_ptr(ctx: &mut Context, long: bool, hwnd: u32, index: i32, v: u64) -> u64 {
    #[cfg(feature = "x64")]
    if long {
        let args = [u64::from(hwnd), i64::from(index) as u64, v];
        return call64(ctx, SetClassLongPtrA_win64, &args);
    }
    let _ = long;
    SetClassLongA(ctx, HWND::from_raw(hwnd), index, v as u32).into()
}

/// `call` leaves the row's `key` and its last error (0x1234: it set none).
fn check(ctx: &mut Context, row: &str, key: &str, call: impl FnOnce(&mut Context) -> u64) {
    crate::kernel32::SetLastError(ctx, 0x1234);
    let result = call(ctx);
    let error = crate::kernel32::GetLastError(ctx);
    assert_eq!(result, value(row, key), "{row}");
    assert_eq!(u64::from(error), value(row, "err"), "{row}");
}

fn creation(long: bool) {
    let mut ctx = setup(long);
    let ctx = &mut ctx;
    register(ctx, long, NAME_C, 0);
    // (What NCCREATE and CREATE answer; the lpCreateParams each saw.)
    let answers: Rc<RefCell<[u64; 2]>> = Rc::default();
    let seen: Rc<RefCell<[u64; 2]>> = Rc::default();
    let (a, s) = (answers.clone(), seen.clone());
    install(long, move |ctx, _, [_, message, _, l]| {
        let which = match message {
            WM_NCCREATE => 0,
            WM_CREATE => 1,
            _ => return usual(message),
        };
        s.borrow_mut()[which] = pointer(ctx, long, l);
        a.borrow()[which]
    });
    let cases = [
        ("plain", 1, 0),
        ("create_minus1", 1, cut(long, u64::MAX)),
        ("create_low_ffffffff", 1, 0xffff_ffff),
        ("create_high_low_ffffffff", 1, big(long, 0xffff_ffff)),
        ("create_high_only", 1, big(long, 0)),
        ("nccreate_high_only", big(long, 0), 0),
        ("nccreate_zero", 0, 0),
    ];
    for (name, nc, cr) in cases {
        let head = format!("create.{name} ");
        let row = recorded(long, &head, &head);
        *answers.borrow_mut() = [nc, cr];
        *seen.borrow_mut() = [0xeeee, 0xeeee];
        let h = create(ctx, long, NAME_C, WS_POPUP, 0, 0, big(long, 0xc0ffee));
        assert_eq!(u64::from(h != 0), value(row, "made"), "{row}");
        let expected = [value(row, "nccreate_param"), value(row, "create_param")];
        assert_eq!(*seen.borrow(), expected, "{row}");
        if h != 0 {
            assert!(DestroyWindow(ctx, HWND::from_raw(h)), "{row}");
        }
    }
}

/// The WH_CBT hook sees the call's arguments in the program's own CBT_CREATEWND and
/// CREATESTRUCT, and creation goes on from what the hook left there (as tests_cbt_review.rs
/// asserts for a 32-bit caller, from Wine's dlls/win32u/window.c NtUserCreateWindowEx).
fn cbt_hook(long: bool) {
    let mut ctx = setup(long);
    let ctx = &mut ctx;
    register(ctx, long, NAME_A, 0);
    let seen: Rc<RefCell<Vec<[u64; 12]>>> = Rc::default();
    let after: Rc<RefCell<Vec<u64>>> = Rc::default();
    let x_at_nccreate: Rc<RefCell<Option<u64>>> = Rc::default();
    let (s, a, x) = (seen.clone(), after.clone(), x_at_nccreate.clone());
    install(long, move |ctx, hook, args| {
        if hook {
            let [code, _, cbt, _] = args;
            if code == HCBT_CREATEWND {
                let lpcs = pointer(ctx, long, cbt);
                let next = cbt.wrapping_add(if long { 8 } else { 4 });
                a.borrow_mut().push(pointer(ctx, long, next));
                let cs = std::array::from_fn(|i| cs_value(ctx, long, lpcs, i));
                s.borrow_mut().push(cs);
                let x_at = lpcs.wrapping_add(cs_field(long, 7).0) as u32;
                ctx.memory.write::<u32>(x_at, 7);
            }
            return 0;
        }
        let [_, message, _, l] = args;
        if message == WM_NCCREATE {
            *x.borrow_mut() = Some(cs_value(ctx, long, l, 7));
        }
        usual(message)
    });
    let hook_proc = if long { hook_address() } else { CALLBACK_3 };
    let tid = ctx.thread_id;
    assert_ne!(SetWindowsHookExA(ctx, WH_CBT, hook_proc, 0, tid), 0);
    let param = big(long, 0xc0ffee);
    let h = create(ctx, long, NAME_A, WS_POPUP, 0, 0, param);
    assert_ne!(h, 0);
    assert_eq!(*after.borrow(), [0]); // HWND_TOP
    let seen = seen.borrow();
    let [cs] = seen.as_slice() else {
        panic!("{seen:x?}")
    };
    let [
        p,
        instance,
        menu,
        parent,
        cy,
        cx,
        y,
        x,
        style,
        name,
        class,
        _,
    ] = *cs;
    assert_eq!(
        [p, instance, menu, parent, cy, cx, y, x],
        [param, HINSTANCE.into(), 0, 0, 5, 5, 0, 0]
    );
    assert_ne!(style & u64::from(WS_POPUP), 0);
    // The strings are the call's (Wine's dlls/user32/tests/win.c:2281 compares lpszClass).
    assert_eq!(ctx.memory.read::<u8>(name as u32), 0);
    assert_eq!(&ctx.memory.read::<[u8; 3]>(class as u32), b"vA\0");
    assert_eq!(*x_at_nccreate.borrow(), Some(7));
}

/// The hook procedure of a 64-bit caller.
fn hook_address() -> u32 {
    #[cfg(feature = "x64")]
    return CALLBACK_64;
    #[cfg(not(feature = "x64"))]
    unreachable!("64-bit callers are tested with x64 only")
}

fn extra_bytes(long: bool) {
    let mut ctx = setup(long);
    let ctx = &mut ctx;
    register(ctx, long, NAME_A, 24);
    install(long, |_, _, [_, message, _, _]| usual(message));
    let wa = create(ctx, long, NAME_A, WS_POPUP, 0, 0, 0);
    assert_ne!(wa, 0);
    let offsets = [0, 1, 4, 8, 12, 16, 17, 20, 24];
    for o in offsets {
        let row = |what: &str| {
            let head = format!("windowextra {o} {what} ");
            recorded(long, &head, &head)
        };
        let v = big(long, 0x100 + o as u32);
        check(ctx, row("set"), "prev", |ctx| {
            set_long_ptr(ctx, long, wa, o, v)
        });
        check(ctx, row("get"), "r", |ctx| get_long_ptr(ctx, long, wa, o));
        check(ctx, row("get32"), "r", |ctx| {
            GetWindowLongA(ctx, HWND::from_raw(wa), o).into()
        });
    }
    for o in offsets {
        let row = |what: &str| {
            let head = format!("classextra {o} {what} ");
            recorded(long, &head, &head)
        };
        let v = big(long, 0x200 + o as u32);
        check(ctx, row("set"), "prev", |ctx| {
            set_class_ptr(ctx, long, wa, o, v)
        });
        check(ctx, row("get"), "r", |ctx| get_class_ptr(ctx, long, wa, o));
    }
    let row = recorded(long, "userdata set ", "userdata set ");
    check(ctx, row, "prev", |ctx| {
        set_long_ptr(ctx, long, wa, GWLP_USERDATA, big(long, 0x300))
    });
    let row = recorded(long, "userdata get ", "userdata get ");
    check(ctx, row, "r", |ctx| {
        get_long_ptr(ctx, long, wa, GWLP_USERDATA)
    });
}

fn ids(long: bool) {
    let mut ctx = setup(long);
    let ctx = &mut ctx;
    register(ctx, long, NAME_A, 0);
    register(ctx, long, NAME_C, 0);
    let cs_menu: Rc<RefCell<u64>> = Rc::default();
    let seen = cs_menu.clone();
    install(long, move |ctx, _, [_, message, _, l]| {
        if message == WM_NCCREATE {
            *seen.borrow_mut() = cs_value(ctx, long, l, 2);
        }
        usual(message)
    });
    let wa = create(ctx, long, NAME_A, WS_POPUP, 0, 0, 0);
    assert_ne!(wa, 0);
    for (name, id) in [
        ("minus1", u64::MAX),
        ("big", 0x1234_5678_0000_1234),
        ("bit31", 0x8000_0001),
    ] {
        let section = format!("id.{name} ");
        let row = |head: &str| recorded(long, &section, head);
        *cs_menu.borrow_mut() = 0xeeee;
        let c = create(ctx, long, NAME_C, WS_CHILD, wa, cut(long, id), 0);
        let made = row(&section);
        assert_eq!(u64::from(c != 0), value(made, "made"), "{made}");
        assert_eq!(*cs_menu.borrow(), value(made, "cs_hMenu"), "{made}");
        let child = HWND::from_raw(c);
        check(ctx, row("getdlgctrlid="), "getdlgctrlid", |ctx| {
            u64::from(GetDlgCtrlID(ctx, child) as u32)
        });
        check(ctx, row("gwlp_id="), "gwlp_id", |ctx| {
            get_long_ptr(ctx, long, c, GWLP_ID)
        });
        check(ctx, row("gwl_id_32="), "gwl_id_32", |ctx| {
            GetWindowLongA(ctx, child, GWLP_ID).into()
        });
        check(ctx, row("set_gwlp_id "), "prev", |ctx| {
            set_long_ptr(ctx, long, c, GWLP_ID, big(long, 0x4321))
        });
        let after = row("after:");
        let low = GetDlgCtrlID(ctx, child) as u32;
        assert_eq!(u64::from(low), value(after, "getdlgctrlid"), "{after}");
        let whole = get_long_ptr(ctx, long, c, GWLP_ID);
        assert_eq!(whole, value(after, "gwlp_id"), "{after}");
        assert!(DestroyWindow(ctx, child));
    }
}

fn set_property(ctx: &mut Context, long: bool, hwnd: u32, name: u32, data: u64) -> u64 {
    #[cfg(feature = "x64")]
    if long {
        let args = [u64::from(hwnd), u64::from(name), data];
        return u64::from(call64(ctx, SetPropA_win64, &args) as u32);
    }
    let _ = long;
    SetPropA(ctx, HWND::from_raw(hwnd), name, data as u32).into()
}

fn get_property(ctx: &mut Context, long: bool, hwnd: u32, name: u32) -> u64 {
    #[cfg(feature = "x64")]
    if long {
        let args = [u64::from(hwnd), u64::from(name)];
        return call64(ctx, GetPropA_win64, &args);
    }
    let _ = long;
    GetPropA(ctx, HWND::from_raw(hwnd), name).into()
}

fn remove_property(ctx: &mut Context, long: bool, hwnd: u32, name: u32) -> u64 {
    #[cfg(feature = "x64")]
    if long {
        let args = [u64::from(hwnd), u64::from(name)];
        return call64(ctx, RemovePropA_win64, &args);
    }
    let _ = long;
    RemovePropA(ctx, HWND::from_raw(hwnd), name).into()
}

fn properties(long: bool) {
    let mut ctx = setup(long);
    let ctx = &mut ctx;
    register(ctx, long, NAME_A, 0);
    install(long, |_, _, [_, message, _, _]| usual(message));
    let wa = create(ctx, long, NAME_A, WS_POPUP, 0, 0, 0);
    assert_ne!(wa, 0);
    let row = |head: &str| recorded(long, head, head);
    check(ctx, row("setprop "), "r", |ctx| {
        set_property(ctx, long, wa, P1, big(long, 0xabc))
    });
    check(ctx, row("getprop "), "r", |ctx| {
        get_property(ctx, long, wa, P1)
    });
    check(ctx, row("removeprop "), "r", |ctx| {
        remove_property(ctx, long, wa, P1)
    });
    let gone = row("getprop.gone ");
    assert_eq!(get_property(ctx, long, wa, P1), value(gone, "r"));
    set_property(ctx, long, wa, P2, cut(long, u64::MAX));
    check(ctx, row("getprop.minus1 "), "r", |ctx| {
        get_property(ctx, long, wa, P2)
    });
}

/// The built-in edit and list box get their CREATESTRUCT from a caller of either width: the
/// edit starts with the title, both are children of the parent with their ids.
fn built_in_controls(long: bool) {
    let mut ctx = setup(long);
    let ctx = &mut ctx;
    register(ctx, long, NAME_A, 0);
    install(long, |_, _, [_, message, _, _]| usual(message));
    crate::guest::write_bytes(&mut ctx.memory, EDIT, b"edit\0");
    crate::guest::write_bytes(&mut ctx.memory, LISTBOX, b"listbox\0");
    crate::guest::write_bytes(&mut ctx.memory, TITLE, b"hello\0");
    let wa = create(ctx, long, NAME_A, WS_POPUP, 0, 0, 0);
    assert_ne!(wa, 0);
    // (The last has no title at all.)
    for (class, title, id) in [(EDIT, TITLE, 5), (LISTBOX, TITLE, 6), (LISTBOX, 0, 7)] {
        let c = create_named(ctx, long, title, class, WS_CHILD, wa, id, 0);
        assert_ne!(c, 0);
        let child = HWND::from_raw(c);
        assert_eq!(GetDlgCtrlID(ctx, child) as u64, id);
        assert_eq!(GetParent(ctx, child).to_raw(), wa);
        if class == EDIT {
            assert_eq!(GetWindowTextLengthA(ctx, child), 5);
        }
        assert!(DestroyWindow(ctx, child));
    }
}

/// A 64-bit program's WNDCLASSA (72 bytes) and WNDCLASSEXA (80) in and out.
#[cfg(feature = "x64")]
fn class_structures() {
    let mut ctx = setup(true);
    let ctx = &mut ctx;
    let proc_ = u64::from(CALLBACK_64);
    crate::guest::write_bytes(&mut ctx.memory, WCX, &[0; 72]);
    ctx.memory.write::<u32>(WCX, 3); // CS_HREDRAW | CS_VREDRAW
    ctx.memory.write::<u64>(WCX + 8, proc_);
    ctx.memory.write::<u32>(WCX + 16, 8);
    ctx.memory.write::<u32>(WCX + 20, 16);
    // hInstance, hIcon, hCursor, hbrBackground, lpszMenuName, lpszClassName
    let pointers = [
        u64::from(HINSTANCE),
        0x1_1110,
        0x2_2220,
        6,
        0x77,
        u64::from(NAME_C),
    ];
    for (k, v) in (0u32..).zip(pointers) {
        ctx.memory.write::<u64>(WCX + 24 + 8 * k, v);
    }
    assert_ne!(call64(ctx, RegisterClassA_win64, &[WCX.into()]) as u16, 0);

    let args = [HINSTANCE.into(), NAME_C.into(), OUT.into()];
    for (ex, len) in [(false, 72u32), (true, 80)] {
        crate::guest::write_bytes(&mut ctx.memory, OUT, &[0xcc; 88]);
        if ex {
            ctx.memory.write::<u32>(OUT, 80);
        }
        let f = if ex {
            GetClassInfoExA_win64
        } else {
            GetClassInfoA_win64
        };
        assert_ne!(call64(ctx, f, &args) as u32, 0, "ex={ex}");
        let style_at = if ex { OUT + 4 } else { OUT };
        assert_eq!(ctx.memory.read::<u32>(style_at), 3, "ex={ex}");
        assert_eq!(ctx.memory.read::<u64>(OUT + 8), proc_, "ex={ex}");
        assert_eq!(ctx.memory.read::<[u32; 2]>(OUT + 16), [8, 16], "ex={ex}");
        for (k, v) in (0u32..).zip(pointers) {
            let at = OUT + 24 + 8 * k;
            assert_eq!(ctx.memory.read::<u64>(at), v, "ex={ex} at {}", at - OUT);
        }
        // Nothing is stored past the structure.
        assert_eq!(ctx.memory.read::<u32>(OUT + len), 0xcccc_cccc, "ex={ex}");
    }
    assert_eq!(ctx.memory.read::<u32>(OUT), 80); // cbSize stays the program's
}

macro_rules! own_process {
    ($name:ident, $run:expr) => {
        #[test]
        fn $name() {
            in_own_process(concat!(module_path!(), "::", stringify!($name)), || $run);
        }
    };
}

own_process!(creation_32, creation(false));
own_process!(cbt_hook_32, cbt_hook(false));
own_process!(extra_bytes_32, extra_bytes(false));
own_process!(ids_32, ids(false));
own_process!(properties_32, properties(false));
own_process!(built_in_controls_32, built_in_controls(false));
#[cfg(feature = "x64")]
own_process!(creation_64, creation(true));
#[cfg(feature = "x64")]
own_process!(cbt_hook_64, cbt_hook(true));
#[cfg(feature = "x64")]
own_process!(extra_bytes_64, extra_bytes(true));
#[cfg(feature = "x64")]
own_process!(ids_64, ids(true));
#[cfg(feature = "x64")]
own_process!(properties_64, properties(true));
#[cfg(feature = "x64")]
own_process!(built_in_controls_64, built_in_controls(true));
#[cfg(feature = "x64")]
own_process!(class_structures_64, class_structures());
