//! Structures and results of a 64-bit program (issue 3526): the WINDOWPOS the system sends and
//! DefWindowProc reads, PAINTSTRUCT, DefWindowProc's text messages, the image messages of static
//! and button controls, WM_NOTIFY and WM_COPYDATA, and dialogs. A 32-bit caller's layouts stay
//! as they were. Rows: testdata/user32_64_structs{,.w64}.wine.txt and, for dialogs,
//! testdata/user32_64_values{,.w64}.wine.txt; offsets: testdata/user32_64_layout.w64.wine.txt
//! (WINDOWPOS, PAINTSTRUCT, NMHDR, COPYDATASTRUCT) and MINMAXINFO's points (winuser.h).
//!
//! Not asserted: the rows of WM_NCCALCSIZE and WM_STYLECHANGING/ED (never sent here), of the
//! messages a plain SetWindowPos sends (it sends none), of another thread's WM_NOTIFY and
//! WM_COPYDATA, the dialogs' last errors, the owner-drawn controls, item data, menus, help, MDI
//! and the edit control's messages (outside this change).

use std::{cell::RefCell, rc::Rc};

use runtime::Context;

#[cfg(feature = "x64")]
use crate::test_util::{CALLBACK_64, SEEN_64, call_win64};
use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STRUCTS32: &str = include_str!("testdata/user32_64_structs.wine.txt");
#[cfg(feature = "x64")]
const STRUCTS64: &str = include_str!("testdata/user32_64_structs.w64.wine.txt");
const VALUES32: &str = include_str!("testdata/user32_64_values.wine.txt");
#[cfg(feature = "x64")]
const VALUES64: &str = include_str!("testdata/user32_64_values.w64.wine.txt");

const CLASS: u32 = 0x1_0000;
const ITEM_CLASS: u32 = 0x1_0010;
const EMPTY: u32 = 0x1_0020;
const HELLO: u32 = 0x1_0030;
const STATIC: u32 = 0x1_0040;
const BUTTON: u32 = 0x1_0050;
const WCX: u32 = 0x1_0100;
const BUF: u32 = 0x1_0200;
const DATA: u32 = 0x1_0300;
const TMPL: u32 = 0x1_1000;
const HINSTANCE: u32 = 0x40_0000;

const WS_POPUP: u32 = 0x8000_0000;
const WS_CHILD: u32 = 0x4000_0000;
#[cfg(feature = "x64")]
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_THICKFRAME: u32 = 0x0004_0000;
const WM_CREATE: u64 = 0x0001;
const WM_SETTEXT: u32 = 0x000c;
const WM_GETTEXT: u32 = 0x000d;
const WM_GETTEXTLENGTH: u32 = 0x000e;
const WM_QUERYOPEN: u64 = 0x0013;
const WM_GETMINMAXINFO: u64 = 0x0024;
const WM_WINDOWPOSCHANGING: u64 = 0x0046;
const WM_WINDOWPOSCHANGED: u64 = 0x0047;
const WM_COPYDATA: u32 = 0x004a;
const WM_NOTIFY: u32 = 0x004e;
const WM_NCCREATE: u64 = 0x0081;
const WM_INITDIALOG: u64 = 0x0110;
const WM_CTLCOLORSTATIC: u64 = 0x0138;
const WM_USER: u64 = 0x0400;
const DWLP_MSGRESULT: i32 = 0;
const GWLP_ID: i32 = -12;

fn structs(long: bool) -> &'static str {
    #[cfg(feature = "x64")]
    if long {
        return STRUCTS64;
    }
    assert!(!long);
    STRUCTS32
}

fn values(long: bool) -> &'static str {
    #[cfg(feature = "x64")]
    if long {
        return VALUES64;
    }
    assert!(!long);
    VALUES32
}

/// The first row from the line of `file` that starts with `section` on that starts with `head`.
fn recorded(file: &'static str, section: &str, head: &str) -> &'static str {
    file.lines()
        .skip_while(|l| !l.starts_with(section))
        .map(str::trim_start)
        .find(|l| l.starts_with(head))
        .unwrap_or_else(|| panic!("not recorded: {head}"))
}

/// The text after `key=` in a row.
fn text(row: &'static str, key: &str) -> &'static str {
    let key = format!("{key}=");
    row.split_whitespace()
        .find_map(|token| token.strip_prefix(&key))
        .unwrap_or_else(|| panic!("no {key} in {row}"))
}

/// `key=` of a row, in hex. "hi:lo" is one value.
fn value(row: &'static str, key: &str) -> u64 {
    u64::from_str_radix(&text(row, key).replace(':', ""), 16).unwrap_or_else(|_| panic!("{row}"))
}

/// `key=` of a row, in decimal.
fn number(row: &'static str, key: &str) -> i64 {
    text(row, key).parse().unwrap_or_else(|_| panic!("{row}"))
}

/// The two numbers of a "size W,H" row.
fn size(row: &'static str) -> (i32, i32) {
    let pair = row
        .strip_prefix("size ")
        .and_then(|r| r.split_once(','))
        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
    pair.unwrap_or_else(|| panic!("{row}"))
}

/// The probe's BIG(low): something above bit 31 in a 64-bit program, the low part alone in a
/// 32-bit one.
fn big(long: bool, low: u32) -> u64 {
    cut(long, 0x1234_5678_0000_0000 | u64::from(low))
}

/// The bits of `v` that a caller of this width has.
fn cut(long: bool, v: u64) -> u64 {
    if long { v } else { v & 0xffff_ffff }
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

/// A call through a Win64 wrapper, the stack put back; only the 64-bit tests get here.
#[cfg(feature = "x64")]
fn call64(ctx: &mut Context, f: fn(&mut Context) -> runtime::Cont, args: &[u64]) -> u64 {
    let (rsp, esp) = (ctx.cpu64.regs.rsp, ctx.cpu.regs.esp);
    let result = call_win64(ctx, f, args);
    ctx.cpu64.regs.rsp = rsp;
    ctx.cpu.regs.esp = esp;
    result
}

fn setup(long: bool) -> Context {
    let mut ctx = context_of(0x40_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x20_0000);
    for (at, string) in [
        (CLASS, &b"vS\0"[..]),
        (ITEM_CLASS, b"s\0"),
        (EMPTY, b"\0"),
        (HELLO, b"hello\0"),
        (STATIC, b"static\0"),
        (BUTTON, b"button\0"),
    ] {
        crate::guest::write_bytes(&mut ctx.memory, at, string);
    }
    set_width(&mut ctx, long);
    ctx
}

/// The test's procedures of this host thread (window and dialog procedures alike): `answer`
/// gets (hwnd, message, wParam, lParam).
fn install(long: bool, answer: impl Fn(&mut Context, [u64; 4]) -> u64 + 'static) {
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _, a| {
            #[cfg(feature = "x64")]
            if long {
                let args: [u64; 4] = ctx.memory.read(SEEN_64);
                ctx.cpu64.regs.rax = answer(ctx, args);
                return;
            }
            let _ = long;
            let args = a.first_chunk::<4>().map_or([0; 4], |a| a.map(u64::from));
            ctx.cpu.regs.eax = answer(ctx, args) as u32;
        }))
    });
}

/// What a window procedure answers when the test doesn't say.
fn usual(message: u64) -> u64 {
    u64::from(message == WM_NCCREATE || message == WM_QUERYOPEN)
}

/// The address of the test's procedure for a caller of this width.
fn callback(long: bool) -> u32 {
    #[cfg(feature = "x64")]
    if long {
        return CALLBACK_64;
    }
    assert!(!long);
    CALLBACK_4
}

/// RegisterClassExA of the class named at `name`, with the test's procedure.
fn register(ctx: &mut Context, long: bool, name: u32) {
    #[cfg(feature = "x64")]
    if long {
        crate::guest::write_bytes(&mut ctx.memory, WCX, &[0; 80]);
        ctx.memory.write::<u32>(WCX, 80);
        ctx.memory.write::<u64>(WCX + 8, CALLBACK_64.into());
        ctx.memory.write::<u64>(WCX + 24, HINSTANCE.into());
        ctx.memory.write::<u64>(WCX + 64, name.into());
        assert_ne!(call64(ctx, RegisterClassExA_win64, &[WCX.into()]) as u16, 0);
        return;
    }
    let _ = long;
    let fields = [48, 0, CALLBACK_4, 0, 0, HINSTANCE, 0, 0, 0, 0, name, 0];
    ctx.memory.write::<[u32; 12]>(WCX, fields);
    assert_ne!(RegisterClassExA(ctx, WCX), 0);
}

/// CreateWindowExA at (0, 0) by a caller of this width.
#[allow(clippy::too_many_arguments)]
fn create(
    ctx: &mut Context,
    long: bool,
    class: u32,
    title: u32,
    style: u32,
    (cx, cy): (u32, u32),
    parent: u32,
) -> u32 {
    #[cfg(feature = "x64")]
    if long {
        let args = [
            0,
            class.into(),
            title.into(),
            style.into(),
            0,
            0,
            cx.into(),
            cy.into(),
            parent.into(),
            0,
            HINSTANCE.into(),
            0,
        ];
        return call64(ctx, CreateWindowExA_win64, &args) as u32;
    }
    let _ = long;
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(class),
        Ptr::new(title),
        style,
        0,
        0,
        CW::from_abi(cx),
        CW::from_abi(cy),
        HWND::from_raw(parent),
        0,
        HINSTANCE,
        Ptr::new(0),
    )
    .to_raw()
}

fn send(ctx: &mut Context, long: bool, hwnd: u32, msg: u32, w: u64, l: u64) -> u64 {
    #[cfg(feature = "x64")]
    if long {
        let args = [hwnd.into(), msg.into(), w, l];
        return call64(ctx, SendMessageA_win64, &args);
    }
    let _ = long;
    SendMessageA(ctx, HWND::from_raw(hwnd), msg, w as u32, l as u32).into()
}

fn def_window_proc(ctx: &mut Context, long: bool, hwnd: u32, msg: u32, w: u64, l: u64) -> u64 {
    #[cfg(feature = "x64")]
    if long {
        let args = [hwnd.into(), msg.into(), w, l];
        return call64(ctx, DefWindowProcA_win64, &args);
    }
    let _ = long;
    let msg = <Result<WM, u32>>::from_abi(msg);
    DefWindowProcA(ctx, HWND::from_raw(hwnd), msg, w as u32, l as u32).into()
}

fn window_size(ctx: &mut Context, hwnd: u32) -> (i32, i32) {
    assert!(GetWindowRect(ctx, HWND::from_raw(hwnd), Ptr::new(BUF)));
    let [left, top, right, bottom]: [i32; 4] = ctx.memory.read(BUF);
    (right.saturating_sub(left), bottom.saturating_sub(top))
}

/// A WINDOWPOS as a procedure of this width reads it: hwnd, hwndInsertAfter, then x, y, cx, cy
/// and flags.
fn window_pos(ctx: &Context, long: bool, at: u32) -> (u64, u64, [i32; 5]) {
    if long {
        (
            ctx.memory.read(at),
            ctx.memory.read(at.wrapping_add(8)),
            ctx.memory.read(at.wrapping_add(16)),
        )
    } else {
        (
            ctx.memory.read::<u32>(at).into(),
            ctx.memory.read::<u32>(at.wrapping_add(4)).into(),
            ctx.memory.read(at.wrapping_add(8)),
        )
    }
}

/// A row's x, y, cx, cy and flags.
fn row_pos(row: &'static str) -> [i64; 5] {
    [
        number(row, "x"),
        number(row, "y"),
        number(row, "cx"),
        number(row, "cy"),
        value(row, "flags") as i64,
    ]
}

/// The WINDOWPOS the system sends: what the procedure reads, and that its changes move the
/// window.
fn window_pos_sent(long: bool) {
    let mut ctx = setup(long);
    let file = structs(long);
    let section = "setwindowpos changing modified";
    let changing = recorded(file, section, "changing ");
    let changed = recorded(file, section, "changed ");
    let after_size = size(recorded(file, section, "size "));

    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    install(long, move |ctx, [_, msg, _, l]| {
        if msg == WM_WINDOWPOSCHANGING || msg == WM_WINDOWPOSCHANGED {
            let at = l as u32;
            log.borrow_mut().push((msg, window_pos(ctx, long, at)));
            if msg == WM_WINDOWPOSCHANGING {
                // The probe's change: cx + 7, y + 3.
                let x_at = at.wrapping_add(if long { 16 } else { 8 });
                let (y_at, cx_at) = (x_at.wrapping_add(4), x_at.wrapping_add(8));
                let y: i32 = ctx.memory.read(y_at);
                ctx.memory.write::<i32>(y_at, y.wrapping_add(3));
                let cx: i32 = ctx.memory.read(cx_at);
                ctx.memory.write::<i32>(cx_at, cx.wrapping_add(7));
            }
            return 0;
        }
        usual(msg)
    });
    register(&mut ctx, long, CLASS);
    let style = WS_POPUP | WS_THICKFRAME;
    let hwnd = create(&mut ctx, long, CLASS, EMPTY, style, (100, 80), 0);
    assert_ne!(hwnd, 0);
    seen.borrow_mut().clear();

    let [x, y, cx, cy, flags] = row_pos(changing).map(|v| v as i32);
    assert!(super::fullscreen::set_window_pos_messages(
        &mut ctx,
        hwnd,
        0,
        [x, y, cx, cy],
        flags as u32,
        false,
    ));
    let seen = seen.borrow().clone();
    assert_eq!(seen.len(), 2, "{seen:x?}");
    for ((msg, (window, after, numbers)), (expected_msg, row)) in seen.into_iter().zip([
        (WM_WINDOWPOSCHANGING, changing),
        (WM_WINDOWPOSCHANGED, changed),
    ]) {
        assert_eq!(msg, expected_msg);
        assert_eq!(window, u64::from(hwnd), "{row}"); // same_hwnd=1
        assert_eq!(after, value(row, "after"), "{row}");
        assert_eq!(numbers.map(i64::from), row_pos(row), "{row}");
    }
    assert_eq!(window_size(&mut ctx, hwnd), after_size);
}

/// DefWindowProc's WM_WINDOWPOSCHANGING holds the WINDOWPOS's size, at the program's offsets, to
/// what WM_GETMINMAXINFO says (the probe's limits, and the sizes its windows got).
fn window_pos_held(long: bool) {
    let mut ctx = setup(long);
    let file = structs(long);
    install(long, move |ctx, [_, msg, _, l]| {
        if msg == WM_GETMINMAXINFO {
            // ptMinTrackSize at 24, ptMaxTrackSize at 32.
            let at = (l as u32).wrapping_add(24);
            ctx.memory.write::<[i32; 4]>(at, [60, 50, 200, 150]);
            return 0;
        }
        usual(msg)
    });
    register(&mut ctx, long, CLASS);
    let style = WS_POPUP | WS_THICKFRAME;
    let hwnd = create(&mut ctx, long, CLASS, EMPTY, style, (100, 80), 0);
    assert_ne!(hwnd, 0);

    let section = "minmax modified";
    let mut sizes = file
        .lines()
        .skip_while(|l| !l.starts_with(section))
        .map(str::trim_start)
        .filter(|l| l.starts_with("size "));
    for asked in [500i32, 1] {
        let row = sizes.next().unwrap_or_else(|| panic!("not recorded: size"));
        let len: u32 = if long { 40 } else { 28 };
        crate::guest::write_bytes(&mut ctx.memory, BUF, &[0; 40]);
        let x_at = BUF + if long { 16 } else { 8 };
        ctx.memory.write::<u32>(BUF, hwnd);
        ctx.memory.write::<[i32; 4]>(x_at, [0, 0, asked, asked]);
        ctx.memory.write::<u32>(x_at + 16, 0x16); // NOMOVE | NOZORDER | NOACTIVATE
        let before: [u32; 4] = ctx.memory.read(BUF);
        def_window_proc(&mut ctx, long, hwnd, 0x46, 0, BUF.into());
        let [x, y, cx, cy]: [i32; 4] = ctx.memory.read(x_at);
        assert_eq!((x, y), (0, 0));
        assert_eq!((cx, cy), size(row), "{row} ({len} bytes)");
        assert_eq!(ctx.memory.read::<[u32; 4]>(BUF), before);
    }
}

/// BeginPaint stores 72 bytes for a 64-bit program, with the DC at 0 in 8 bytes.
#[cfg(feature = "x64")]
fn paint_struct() {
    let mut ctx = setup(true);
    install(true, |_, [_, msg, _, _]| usual(msg));
    register(&mut ctx, true, CLASS);
    let style = WS_POPUP | WS_VISIBLE;
    let hwnd = create(&mut ctx, true, CLASS, EMPTY, style, (5, 5), 0);
    assert_ne!(hwnd, 0);
    assert!(InvalidateRect(
        &mut ctx,
        HWND::from_raw(hwnd),
        Ptr::new(0),
        true
    ));
    crate::guest::write_bytes(&mut ctx.memory, BUF, &[0xcc; 80]);
    let hdc = call64(&mut ctx, BeginPaint_win64, &[hwnd.into(), BUF.into()]);
    assert_ne!(hdc as u32, 0);
    assert_eq!(ctx.memory.read::<u64>(BUF) as u32, hdc as u32);
    // rcPaint at 12: the invalid region's box, here the whole client area.
    assert_eq!(ctx.memory.read::<[i32; 4]>(BUF + 12), [0, 0, 5, 5]);
    // Nothing is stored past the structure.
    assert_eq!(ctx.memory.read::<[u32; 2]>(BUF + 72), [0xcccc_cccc; 2]);
    assert_ne!(
        call64(&mut ctx, EndPaint_win64, &[hwnd.into(), BUF.into()]),
        0
    );
}

/// DefWindowProc's WM_GETTEXT and WM_SETTEXT with a 64-bit program's values.
fn text_messages(long: bool) {
    let mut ctx = setup(long);
    let file = structs(long);
    install(long, |_, [_, msg, _, _]| usual(msg));
    register(&mut ctx, long, CLASS);
    let hwnd = create(&mut ctx, long, CLASS, EMPTY, WS_POPUP, (1, 1), 0);
    assert_ne!(hwnd, 0);
    // (The test's procedure stores no text of its own: DefWindowProc is given it.)
    def_window_proc(&mut ctx, long, hwnd, WM_SETTEXT, 0, HELLO.into());
    for n in [0u32, 1, 4, 8] {
        let row = recorded(file, "text", &format!("gettext {n} "));
        crate::guest::write_bytes(&mut ctx.memory, BUF, &[0xcc; 16]);
        let r = def_window_proc(&mut ctx, long, hwnd, WM_GETTEXT, n.into(), BUF.into());
        assert_eq!(r, value(row, "r"), "{row}");
        let expected: Vec<u8> = row
            .split_once("bytes ")
            .map(|(_, bytes)| {
                bytes
                    .split_whitespace()
                    .filter_map(|b| u8::from_str_radix(b, 16).ok())
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(expected.len(), 6, "{row}");
        let got: [u8; 6] = ctx.memory.read(BUF);
        assert_eq!(got.as_slice(), expected.as_slice(), "{row}");
    }
    let row = recorded(file, "text", "settext_null ");
    let r = def_window_proc(&mut ctx, long, hwnd, WM_SETTEXT, 0, 0);
    assert_eq!(r, value(row, "r"), "{row}");
    let len = def_window_proc(&mut ctx, long, hwnd, WM_GETTEXTLENGTH, 0, 0);
    assert_eq!(len as i64, number(row, "len"), "{row}");
}

/// STM_SETIMAGE/GETIMAGE, STM_SETICON/GETICON and BM_SETIMAGE/GETIMAGE hand the handles through.
fn images(long: bool) {
    const SS_ICON: u32 = 3;
    const SS_BITMAP: u32 = 0xe;
    const BS_BITMAP: u32 = 0x80;
    const STM_SETICON: u32 = 0x170;
    const STM_GETICON: u32 = 0x171;
    const STM_SETIMAGE: u32 = 0x172;
    const STM_GETIMAGE: u32 = 0x173;
    const BM_GETIMAGE: u32 = 0xf6;
    const BM_SETIMAGE: u32 = 0xf7;
    let mut ctx = setup(long);
    let file = structs(long);
    install(long, |_, [_, msg, _, _]| usual(msg));
    register(&mut ctx, long, CLASS);
    let parent = create(&mut ctx, long, CLASS, EMPTY, WS_POPUP, (100, 80), 0);
    let bitmap = u64::from(crate::gdi32::CreateBitmap(&mut ctx, 4, 4, 1, 32, 0).to_raw());
    let icon = u64::from(LoadIconA(&mut ctx, 0, Ptr::new(32512)));
    assert_ne!(bitmap, 0);
    assert_ne!(icon, 0);
    let row = |head: &str| recorded(file, "static.", head);

    let style = WS_CHILD | SS_BITMAP;
    let child = create(&mut ctx, long, STATIC, EMPTY, style, (40, 20), parent);
    let r = send(&mut ctx, long, child, STM_SETIMAGE, 0, bitmap);
    assert_eq!(r, value(row("static.setimage prev="), "prev"));
    let r = send(&mut ctx, long, child, STM_GETIMAGE, 0, 0);
    let expected = number(row("static.getimage "), "is_bitmap");
    assert_eq!(i64::from(r == bitmap), expected);
    let r = send(&mut ctx, long, child, STM_SETIMAGE, 0, bitmap);
    let expected = number(row("static.setimage prev_is_bitmap="), "prev_is_bitmap");
    assert_eq!(i64::from(r == bitmap), expected);

    let style = WS_CHILD | SS_ICON;
    let child = create(&mut ctx, long, STATIC, EMPTY, style, (40, 40), parent);
    let r = send(&mut ctx, long, child, STM_SETICON, icon, 0);
    assert_eq!(r, value(row("static.seticon "), "prev"));
    let r = send(&mut ctx, long, child, STM_GETICON, 0, 0);
    let expected = number(row("static.geticon "), "is_icon");
    assert_eq!(i64::from(r == icon), expected);

    let style = WS_CHILD | BS_BITMAP;
    let child = create(&mut ctx, long, BUTTON, EMPTY, style, (40, 20), parent);
    let r = send(&mut ctx, long, child, BM_SETIMAGE, 0, bitmap);
    assert_eq!(r, value(row("button.setimage "), "prev"));
    let r = send(&mut ctx, long, child, BM_GETIMAGE, 0, 0);
    let expected = number(row("button.getimage "), "is_bitmap");
    assert_eq!(i64::from(r == bitmap), expected);
}

/// WM_NOTIFY and WM_COPYDATA to a window of the sending thread: the pointer, wParam and the
/// result whole.
fn notify_and_copy_data(long: bool) {
    let mut ctx = setup(long);
    let file = structs(long);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let log = seen.clone();
    install(long, move |_, [_, msg, w, l]| {
        if msg == u64::from(WM_NOTIFY) {
            log.borrow_mut().push((w, l));
            return big(long, 0x0a0a);
        }
        if msg == u64::from(WM_COPYDATA) {
            log.borrow_mut().push((w, l));
            return big(long, 0x0b0b);
        }
        usual(msg)
    });
    register(&mut ctx, long, CLASS);
    let parent = create(&mut ctx, long, CLASS, EMPTY, WS_POPUP, (1, 1), 0);
    let hwnd = create(&mut ctx, long, CLASS, EMPTY, WS_POPUP, (1, 1), 0);
    assert_ne!(hwnd, 0);
    let row = |head: &str| recorded(file, "notify.same_thread", head);

    let notify = row("notify.same_thread ");
    let code_at = big(long, 0x89);
    let r = send(&mut ctx, long, hwnd, WM_NOTIFY, code_at, DATA.into());
    assert_eq!(r, value(notify, "r"), "{notify}");
    assert_eq!(
        seen.borrow_mut().drain(..).collect::<Vec<_>>(),
        [(value(notify, "w"), DATA.into())], // lp_same=1
        "{notify}"
    );

    for (head, w) in [
        ("copydata.same_thread ", u64::from(parent)),
        ("copydata.same_thread.empty ", 0),
    ] {
        let row = row(head);
        let r = send(&mut ctx, long, hwnd, WM_COPYDATA, w, DATA.into());
        assert_eq!(r, value(row, "r"), "{row}");
        assert_eq!(
            seen.borrow_mut().drain(..).collect::<Vec<_>>(),
            [(w, DATA.into())],
            "{row}"
        );
    }
}

/// The offset of DWLP_DLGPROC and of DWLP_USER for a caller of this width.
fn dialog_offsets(long: bool) -> (i32, i32) {
    if long { (8, 16) } else { (4, 8) }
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

fn end_dialog(ctx: &mut Context, long: bool, hwnd: u32, result: u64) {
    #[cfg(feature = "x64")]
    if long {
        assert_ne!(call64(ctx, EndDialog_win64, &[hwnd.into(), result]), 0);
        return;
    }
    let _ = long;
    assert!(EndDialog(ctx, HWND::from_raw(hwnd), result as i32));
}

/// DialogBoxIndirectParamA of the template at TMPL; its result as the caller reads it.
fn dialog_box_of(ctx: &mut Context, long: bool, param: u64) -> u64 {
    #[cfg(feature = "x64")]
    if long {
        let args = [0, TMPL.into(), 0, callback(long).into(), param];
        return call64(ctx, DialogBoxIndirectParamA_win64, &args);
    }
    let proc = Ptr::new(callback(long));
    let r = DialogBoxIndirectParamA(ctx, 0, TMPL, HWND::null(), proc, param as u32);
    u64::from(r as u32)
}

/// CreateDialogIndirectParamA of the template at TMPL.
fn create_dialog_of(ctx: &mut Context, long: bool, hinstance: u32, param: u64) -> u32 {
    #[cfg(feature = "x64")]
    if long {
        let args = [
            hinstance.into(),
            TMPL.into(),
            0,
            callback(long).into(),
            param,
        ];
        return call64(ctx, CreateDialogIndirectParamA_win64, &args) as u32;
    }
    let proc = Ptr::new(callback(long));
    CreateDialogIndirectParamA(ctx, hinstance, TMPL, HWND::null(), proc, param as u32).to_raw()
}

fn def_dlg_proc_of(ctx: &mut Context, long: bool, hwnd: u32, msg: u32, w: u64, l: u64) -> u64 {
    #[cfg(feature = "x64")]
    if long {
        let args = [hwnd.into(), msg.into(), w, l];
        return call64(ctx, DefDlgProcA_win64, &args);
    }
    let _ = long;
    DefDlgProcA(ctx, HWND::from_raw(hwnd), msg, w as u32, l as u32).into()
}

/// A modal dialog's result and dwInitParam, then a modeless dialog's DWLP_MSGRESULT, DefDlgProc
/// and extra bytes.
fn dialogs(long: bool) {
    let mut ctx = setup(long);
    let file = values(long);
    let row = |head: &str| recorded(file, "dialogbox.", head);
    // A DLGTEMPLATE: WS_POPUP, no items, 100 by 50 dialog units.
    crate::guest::write_bytes(&mut ctx.memory, TMPL, &[0; 32]);
    ctx.memory.write::<u32>(TMPL, WS_POPUP);
    ctx.memory.write::<[u16; 2]>(TMPL + 14, [100, 50]);

    // (What the procedure ends the dialog with in WM_INITDIALOG, its lParam, what it puts in
    // DWLP_MSGRESULT, what WM_USER + 21 returns, and the last message's values.)
    #[derive(Default)]
    struct State {
        end: Option<u64>,
        init: u64,
        reply: u64,
        returns: u64,
        got: Vec<(u64, u64)>,
    }
    let state = Rc::new(RefCell::new(State::default()));
    let shared = state.clone();
    install(long, move |ctx, [hwnd, msg, w, l]| {
        let hwnd = hwnd as u32;
        match msg {
            WM_INITDIALOG => {
                let end = {
                    let mut s = shared.borrow_mut();
                    s.init = l;
                    s.end
                };
                if let Some(end) = end {
                    end_dialog(ctx, long, hwnd, end);
                }
                1
            }
            m if m == WM_USER + 20 || m == WM_USER + 21 => {
                let (value, returns) = {
                    let mut s = shared.borrow_mut();
                    s.got.push((w, l));
                    if m == WM_USER + 20 {
                        (s.reply, 1)
                    } else {
                        (cut(long, 0x1234_5678_0000_3333), s.returns)
                    }
                };
                let h = HWND::from_raw(hwnd);
                if long {
                    SetWindowLongPtrA(ctx, h, DWLP_MSGRESULT, value);
                } else {
                    SetWindowLongA(ctx, h, DWLP_MSGRESULT, value as u32);
                }
                returns
            }
            WM_CTLCOLORSTATIC => {
                let mut s = shared.borrow_mut();
                s.got.push((w, l));
                s.reply
            }
            _ => 0,
        }
    });

    let init = big(long, 0x1217);
    for (name, end) in [
        ("big", big(long, 0x77)),
        ("minus5", cut(long, -5i64 as u64)),
        ("bit31", 0x8000_0000),
        ("low_ffffffff", 0xffff_ffff),
        ("high_only", big(long, 0)),
    ] {
        let row = row(&format!("dialogbox.{name} "));
        state.borrow_mut().end = Some(end);
        state.borrow_mut().init = 0xeeee;
        let r = dialog_box_of(&mut ctx, long, init);
        assert_eq!(r, value(row, "r"), "{row}");
        assert_eq!(state.borrow().init, value(row, "initdialog_l"), "{row}");
    }

    state.borrow_mut().end = None;
    let created = recorded(file, "createdialog", "createdialog ");
    let param = cut(long, -3i64 as u64);
    let dlg = create_dialog_of(&mut ctx, long, 0, param);
    assert_eq!(i64::from(dlg != 0), number(created, "made"), "{created}");
    assert_eq!(
        state.borrow().init,
        value(created, "initdialog_l"),
        "{created}"
    );

    let (w, l) = (big(long, 0x1122_3344), big(long, 0x5566_7788));
    let minus = (cut(long, -2i64 as u64), cut(long, -3i64 as u64));
    let result = big(long, 0x0bad_f00d);
    for (head, msg, (w, l), reply) in [
        ("dialog.msgresult ", WM_USER + 20, (w, l), result),
        (
            "dialog.msgresult_negative ",
            WM_USER + 20,
            minus,
            cut(long, -5i64 as u64),
        ),
        ("dialog.returns_high_only ", WM_USER + 21, (w, l), result),
        (
            "dialog.ctlcolor_returns ",
            WM_CTLCOLORSTATIC,
            (w, l),
            result,
        ),
    ] {
        let row = recorded(file, "dialog.", head);
        {
            let mut s = state.borrow_mut();
            s.reply = reply;
            s.returns = big(long, 0);
            s.got.clear();
        }
        let r = send(&mut ctx, long, dlg, msg as u32, w, l);
        assert_eq!(r, value(row, "r"), "{row}");
        let got = state.borrow().got.clone();
        assert_eq!(got, [(value(row, "w"), value(row, "l"))], "{row}");
    }

    let row = recorded(file, "dialog.", "dialog.defdlgproc ");
    state.borrow_mut().reply = result;
    state.borrow_mut().got.clear();
    let msg = (WM_USER + 20) as u32;
    let r = def_dlg_proc_of(&mut ctx, long, dlg, msg, w, l);
    assert_eq!(r, value(row, "r"), "{row}");

    let (proc_offset, user_offset) = dialog_offsets(long);
    let row = recorded(file, "dialog.", "dialog.dwlp_user=");
    let h = HWND::from_raw(dlg);
    let stored = big(long, 0x99);
    if long {
        SetWindowLongPtrA(&mut ctx, h, user_offset, stored);
    } else {
        SetWindowLongA(&mut ctx, h, user_offset, stored as u32);
    }
    let got = get_long_ptr(&mut ctx, long, dlg, user_offset);
    assert_eq!(got, value(row, "dialog.dwlp_user"), "{row}");
    let row = recorded(file, "dialog.", "dialog.dwlp_dlgproc_is_proc=");
    let got = get_long_ptr(&mut ctx, long, dlg, proc_offset);
    let expected = number(row, "dialog.dwlp_dlgproc_is_proc");
    assert_eq!(
        i64::from(got == u64::from(callback(long))),
        expected,
        "{row}"
    );
}

/// A template item's id and creation data reach the control's CREATESTRUCT and GWLP_ID: a
/// DLGTEMPLATEEX's DWORD id with its sign.
fn template_ids(long: bool) {
    let mut ctx = setup(long);
    let file = structs(long);
    let created = Rc::new(RefCell::new(None));
    let log = created.clone();
    install(long, move |ctx, [hwnd, msg, _, l]| {
        if msg == WM_CREATE {
            // lpCreateParams at 0, hMenu after hInstance.
            let at = l as u32;
            let (param, menu): (u64, u64) = if long {
                (ctx.memory.read(at), ctx.memory.read(at + 16))
            } else {
                (
                    ctx.memory.read::<u32>(at).into(),
                    ctx.memory.read::<u32>(at + 8).into(),
                )
            };
            *log.borrow_mut() = Some((hwnd as u32, param, menu));
        }
        // (The dialog procedure's messages too: it answers none, the items' class creates.)
        usual(msg)
    });
    register(&mut ctx, long, ITEM_CLASS);

    let classic = || {
        let mut t = [0u16; 64];
        // style WS_POPUP, one item, 100 by 50; at byte 24 the item: WS_CHILD, 10 by 10, id
        // 0xffff, class "s", six bytes of data.
        for (i, v) in [
            (1, 0x8000),
            (4, 1),
            (7, 100),
            (8, 50),
            (13, 0x4000),
            (18, 10),
            (19, 10),
            (20, 0xffff),
            (21, u16::from(b's')),
            (24, 6),
            (25, 0x1111),
            (26, 0x2222),
        ] {
            if let Some(word) = t.get_mut(i) {
                *word = v;
            }
        }
        t
    };
    let extended = |id: u32| {
        let mut t = [0u16; 64];
        for (i, v) in [
            (0, 1),
            (1, 0xffff),
            (7, 0x8000), // style WS_POPUP, at byte 12
            (8, 1),
            (11, 100),
            (12, 50),
            (21, 0x4000), // the item's style WS_CHILD, at byte 40
            (24, 10),
            (25, 10),
            (26, id as u16),
            (27, (id >> 16) as u16),
            (28, u16::from(b's')),
            (31, 4),
            (32, 0x3333),
            (33, 0x4444),
        ] {
            if let Some(word) = t.get_mut(i) {
                *word = v;
            }
        }
        t
    };
    for (name, template, id_low, words) in [
        (
            "dialog template id ffff",
            classic(),
            -1i32,
            [6u16, 0x1111, 0x2222],
        ),
        (
            "dialog templateex id ffffffff",
            extended(0xffff_ffff),
            -1,
            [4, 0x3333, 0x4444],
        ),
        (
            "dialog templateex id 89abcdef",
            extended(0x89ab_cdef),
            0x89ab_cdefu32 as i32,
            [4, 0x3333, 0x4444],
        ),
    ] {
        let item = recorded(file, name, "item create ");
        let ids = recorded(file, name, "getdlgctrlid=");
        ctx.memory.write::<[u16; 64]>(TMPL, template);
        *created.borrow_mut() = None;
        let dlg = create_dialog_of(&mut ctx, long, HINSTANCE, 0);
        assert_ne!(dlg, 0, "{name}");
        let Some((hwnd, param, menu)) = *created.borrow() else {
            panic!("{name}: no item");
        };
        let offset = (param as i64).wrapping_sub(i64::from(TMPL));
        assert_eq!(offset, number(item, "offset"), "{name}");
        assert_eq!(menu, value(item, "hmenu"), "{name}");
        assert_eq!(ctx.memory.read::<[u16; 3]>(param as u32), words, "{name}");
        let ctrl_id = u64::from(GetDlgCtrlID(&mut ctx, HWND::from_raw(hwnd)) as u32);
        assert_eq!(ctrl_id, value(ids, "getdlgctrlid"), "{name}");
        let got = get_long_ptr(&mut ctx, long, hwnd, GWLP_ID);
        assert_eq!(got, value(ids, "gwlp_id"), "{name}");
        let found = GetDlgItem(&mut ctx, HWND::from_raw(dlg), id_low).to_raw() == hwnd;
        assert_eq!(i64::from(found), number(ids, "getdlgitem_finds"), "{name}");
        DestroyWindow(&mut ctx, HWND::from_raw(dlg));
    }
}

macro_rules! own_process {
    ($name:ident, $run:expr) => {
        #[test]
        fn $name() {
            in_own_process(concat!(module_path!(), "::", stringify!($name)), || $run);
        }
    };
}

own_process!(window_pos_sent_32, window_pos_sent(false));
own_process!(window_pos_held_32, window_pos_held(false));
own_process!(text_messages_32, text_messages(false));
own_process!(images_32, images(false));
own_process!(notify_and_copy_data_32, notify_and_copy_data(false));
own_process!(dialogs_32, dialogs(false));
own_process!(template_ids_32, template_ids(false));
#[cfg(feature = "x64")]
own_process!(window_pos_sent_64, window_pos_sent(true));
#[cfg(feature = "x64")]
own_process!(window_pos_held_64, window_pos_held(true));
#[cfg(feature = "x64")]
own_process!(paint_struct_64, paint_struct());
#[cfg(feature = "x64")]
own_process!(text_messages_64, text_messages(true));
#[cfg(feature = "x64")]
own_process!(images_64, images(true));
#[cfg(feature = "x64")]
own_process!(notify_and_copy_data_64, notify_and_copy_data(true));
#[cfg(feature = "x64")]
own_process!(dialogs_64, dialogs(true));
#[cfg(feature = "x64")]
own_process!(template_ids_64, template_ids(true));
