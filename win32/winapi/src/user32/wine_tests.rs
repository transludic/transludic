//! user32's windows, messages, focus, capture, clipboard, hotkeys, atoms and properties against
//! Wine: each test ports checks of Wine's conformance tests (dlls/user32/tests, cited per test),
//! or, where a test can't run here (it needs a dialog, another thread or process, a real
//! keyboard), takes its expected values from Wine's implementation, cited the same way. The
//! expected values never come from this implementation's own output.
//!
//! Each test runs in a process of its own (user32's state is the process's).

use runtime::Context;

use crate::{
    FromABIParam, POINT, Ptr,
    kernel32::{last_error, set_last_error},
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const WS_CHILD: u32 = 0x4000_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_DISABLED: u32 = 0x0800_0000;
const WS_OVERLAPPEDWINDOW: u32 = 0x00cf_0000;
const WM_CREATE: u32 = 0x0001;
const WM_SETFOCUS: u32 = 0x0007;
const WM_KILLFOCUS: u32 = 0x0008;
const WM_ENABLE: u32 = 0x000a;
const WM_PAINT: u32 = 0x000f;
const WM_QUIT: u32 = 0x0012;
const WM_CANCELMODE: u32 = 0x001f;
const WM_NCCREATE: u32 = 0x0081;
const WM_KEYDOWN: u32 = 0x0100;
const WM_KEYUP: u32 = 0x0101;
const WM_CHAR: u32 = 0x0102;
const WM_SYSKEYDOWN: u32 = 0x0104;
const WM_SYSCHAR: u32 = 0x0106;
const WM_TIMER: u32 = 0x0113;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_CAPTURECHANGED: u32 = 0x0215;
const WM_USER: u32 = 0x0400;
const PM_NOREMOVE: u32 = 0;
const PM_REMOVE: u32 = 1;
const PM_QS_SENDMESSAGE: u32 = 0x0040 << 16;
const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;
const ERROR_INVALID_INDEX: u32 = 1413;
const ERROR_CLASS_HAS_WINDOWS: u32 = 1412;
const ERROR_CLASS_DOES_NOT_EXIST: u32 = 1411;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INVALID_NAME: u32 = 123;
const ERROR_CLIPBOARD_NOT_OPEN: u32 = 1418;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_HOTKEY_ALREADY_REGISTERED: u32 = 1409;
const ERROR_HOTKEY_NOT_REGISTERED: u32 = 1419;
const DEADBEEF: u32 = 0xdead_beef;

/// Guest memory the tests use: strings, structures, a MSG. Above 0x10000: a string argument
/// there isn't taken for an atom.
const STR: u32 = 0x1_0000;
const MSGP: u32 = 0x1_0800;
const WCX: u32 = 0x1_0900;
const PT: u32 = 0x1_0a00;

/// A context with a process heap (1 MB at 1 MB) for the host window's pixels (GetDC,
/// BeginPaint).
fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

/// What the test window procedure (CALLBACK_4) was called with: (hwnd, msg, wParam, lParam).
type Calls = std::rc::Rc<std::cell::RefCell<Vec<[u32; 4]>>>;

/// The test window procedure: records each call; WM_NCCREATE answers TRUE (creation goes on),
/// WM_USER + 1 answers 0x1234 (a result DispatchMessage/SendMessage hand back), the rest 0.
fn wndproc(calls: &Calls) {
    let calls = calls.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            calls.borrow_mut().push([a[0], a[1], a[2], a[3]]);
            ctx.cpu.regs.eax = match a[1] {
                WM_NCCREATE => 1,
                m if m == WM_USER + 1 => 0x1234,
                _ => 0,
            };
        }))
    });
}

fn cstr(ctx: &mut Context, at: u32, s: &str) -> u32 {
    crate::guest::write_bytes(&mut ctx.memory, at, s.as_bytes());
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
    at
}

/// RegisterClassExA of `name` with the test window procedure and `cls_extra` bytes of class
/// data; its atom.
fn register(ctx: &mut Context, name: &str, cls_extra: u32) -> u16 {
    let name = cstr(ctx, STR + 0x400, name);
    let wcx: [u32; 12] = [
        48, 0x3, CALLBACK_4, cls_extra, 8, 0x40_0000, 0x11, 0x22, 6, 0, name, 0,
    ];
    ctx.memory.write(WCX, wcx);
    RegisterClassExA(ctx, WCX)
}

fn create(ctx: &mut Context, class: &str, style: u32, rect: [i32; 4], parent: u32, id: u32) -> u32 {
    let class = cstr(ctx, STR + 0x500, class);
    let [x, y, w, h] = rect;
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(class),
        Ptr::new(0),
        style,
        x,
        y,
        CW::from_abi(w as u32),
        CW::from_abi(h as u32),
        HWND::from_raw(parent),
        id,
        0x40_0000,
        Ptr::new(0),
    )
    .to_raw()
}

fn read_msg(ctx: &Context) -> [u32; 4] {
    let m: [u32; 7] = ctx.memory.read(MSGP);
    [m[0], m[1], m[2], m[3]]
}

fn peek(ctx: &mut Context, hwnd: u32, min: u32, max: u32, flags: u32) -> bool {
    PeekMessageA(ctx, Ptr::new(MSGP), HWND::from_raw(hwnd), min, max, flags)
}

/// Every message queued, taken.
fn drain(ctx: &mut Context) {
    for _ in 0..1000 {
        if !peek(ctx, 0, 0, 0, PM_REMOVE) {
            return;
        }
    }
}

/// Wine: dlls/user32/tests/msg.c test_quit_message (its first two parts; the dialog part needs
/// DialogBoxParam): WM_QUIT from PostQuitMessage comes after posted messages, one posted with
/// PostThreadMessage before them; GetMessage stores it and returns FALSE; PM_QS_SENDMESSAGE
/// alone doesn't see it.
#[test]
fn quit_message() {
    in_own_process(concat!(module_path!(), "::quit_message"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        drain(ctx);
        PostQuitMessage(ctx, 0xbeef);

        ctx.memory.write::<u32>(MSGP + 4, 0);
        assert!(
            !peek(ctx, 0, 0, 0, PM_QS_SENDMESSAGE),
            "PM_QS_SENDMESSAGE sees WM_QUIT"
        );

        assert!(peek(ctx, 0, 0, 0, PM_NOREMOVE));
        let m = read_msg(ctx);
        assert_eq!((m[1], m[2]), (WM_QUIT, 0xbeef));

        let tid = crate::kernel32::GetCurrentThreadId(ctx);
        assert!(PostThreadMessageA(ctx, tid, WM_USER, 0, 0));
        assert!(GetMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0) > 0);
        assert_eq!(read_msg(ctx)[1], WM_USER);
        // WM_QUIT after the WM_USER message.
        assert_eq!(GetMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0), 0);
        let m = read_msg(ctx);
        assert_eq!((m[1], m[2]), (WM_QUIT, 0xbeef));
        let again = peek(ctx, 0, 0, 0, PM_REMOVE);
        assert!(!again || read_msg(ctx)[1] != WM_QUIT, "WM_QUIT again");

        // PostThreadMessage(WM_QUIT): a posted message like any other, so first this time.
        assert!(PostThreadMessageA(ctx, tid, WM_QUIT, 0xdead, 0));
        assert!(peek(ctx, 0, 0, 0, PM_NOREMOVE));
        let m = read_msg(ctx);
        assert_eq!((m[1], m[2]), (WM_QUIT, 0xdead));
        assert!(PostThreadMessageA(ctx, tid, WM_USER, 0, 0));
        assert_eq!(GetMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0), 0);
        let m = read_msg(ctx);
        assert_eq!((m[1], m[2]), (WM_QUIT, 0xdead));
        assert!(GetMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0) > 0);
        assert_eq!(read_msg(ctx)[1], WM_USER);
    });
}

/// Wine: dlls/win32u/message.c NtUserTranslateMessage: FALSE outside WM_KEYFIRST..WM_KEYLAST;
/// TRUE for any key message (WM_KEYUP included); WM_KEYDOWN posts WM_CHAR, WM_SYSKEYDOWN
/// WM_SYSCHAR, with the key's character (VK 'A' unshifted: 'a', ToUnicodeEx) and the key
/// message's lParam; a key without a character posts nothing and is still TRUE.
#[test]
fn translate_message() {
    in_own_process(concat!(module_path!(), "::translate_message"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let hwnd = 0x1234;
        let msg = |ctx: &mut Context, m: u32, w: u32, l: u32| {
            ctx.memory.write::<[u32; 7]>(MSGP, [hwnd, m, w, l, 0, 0, 0]);
            TranslateMessage(ctx, Ptr::new(MSGP))
        };
        drain(ctx);
        assert!(!msg(ctx, WM_MOUSEMOVE, 0, 0));
        assert!(!msg(ctx, WM_USER, 0, 0));
        assert!(!msg(ctx, WM_KEYFIRST_BELOW, 0, 0));
        assert!(msg(ctx, WM_KEYUP, 0x41, 0xc01e_0001));
        assert!(msg(ctx, WM_CHAR, 0x61, 0x001e_0001));
        assert!(!peek(ctx, 0, 0, 0, PM_REMOVE), "nothing posted for those");

        assert!(msg(ctx, WM_KEYDOWN, 0x41, 0x001e_0001));
        assert!(peek(ctx, 0, 0, 0, PM_REMOVE));
        assert_eq!(read_msg(ctx), [hwnd, WM_CHAR, b'a' as u32, 0x001e_0001]);

        assert!(msg(ctx, WM_SYSKEYDOWN, 0x41, 0x201e_0001));
        assert!(peek(ctx, 0, 0, 0, PM_REMOVE));
        assert_eq!(read_msg(ctx), [hwnd, WM_SYSCHAR, b'a' as u32, 0x201e_0001]);

        // F1 has no character.
        assert!(msg(ctx, WM_KEYDOWN, 0x70, 0x003b_0001));
        assert!(!peek(ctx, 0, 0, 0, PM_REMOVE));
    });
}

const WM_KEYFIRST_BELOW: u32 = 0x00ff;

/// DispatchMessage calls the window's procedure with the message and returns its result;
/// a WM_TIMER with an lParam calls that instead (Wine: dlls/user32/message.c DispatchMessageA:
/// CallWindowProcA(lParam, hwnd, WM_TIMER, wParam, GetTickCount())). PostMessage to an invalid
/// window is FALSE with ERROR_INVALID_WINDOW_HANDLE (Wine: dlls/win32u/message.c
/// NtUserPostMessage); a null window posts to the thread. CallWindowProc calls the procedure
/// given, and a NULL one is 0, uncalled (dlls/user32/winproc.c CallWindowProcA).
#[test]
fn dispatch_and_post() {
    in_own_process(concat!(module_path!(), "::dispatch_and_post"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        assert_ne!(register(ctx, "WineTestDispatch", 0), 0);
        let hwnd = create(ctx, "WineTestDispatch", WS_POPUP, [0, 0, 100, 100], 0, 0);
        assert_ne!(hwnd, 0);
        drain(ctx);
        calls.borrow_mut().clear();

        assert!(PostMessageA(ctx, HWND::from_raw(hwnd), WM_USER + 1, 5, 6));
        assert!(peek(ctx, hwnd, WM_USER, WM_USER + 1, PM_REMOVE));
        assert_eq!(read_msg(ctx), [hwnd, WM_USER + 1, 5, 6]);
        assert_eq!(DispatchMessageA(ctx, Ptr::new(MSGP)), 0x1234);
        assert_eq!(calls.borrow().as_slice(), [[hwnd, WM_USER + 1, 5, 6]]);

        // WM_TIMER with a procedure in lParam: that procedure, not the window's.
        calls.borrow_mut().clear();
        ctx.memory
            .write::<[u32; 7]>(MSGP, [hwnd, WM_TIMER, 7, CALLBACK_4, 0, 0, 0]);
        DispatchMessageA(ctx, Ptr::new(MSGP));
        let c = calls.borrow()[0];
        assert_eq!(&c[..3], &[hwnd, WM_TIMER, 7]);
        assert_ne!(
            c[3], CALLBACK_4,
            "the 4th argument is the tick count, not lParam"
        );

        set_last_error(DEADBEEF);
        assert!(!PostMessageA(ctx, HWND::from_raw(0x5678), WM_USER, 0, 0));
        assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);
        // A null window: a thread message.
        assert!(PostMessageA(ctx, HWND::null(), WM_USER + 2, 1, 2));
        assert!(peek(ctx, 0, WM_USER + 2, WM_USER + 2, PM_REMOVE));
        assert_eq!(read_msg(ctx), [0, WM_USER + 2, 1, 2]);

        calls.borrow_mut().clear();
        assert_eq!(
            CallWindowProcA(ctx, CALLBACK_4, HWND::from_raw(hwnd), WM_USER + 1, 3, 4),
            0x1234
        );
        assert_eq!(calls.borrow().as_slice(), [[hwnd, WM_USER + 1, 3, 4]]);
        assert_eq!(
            CallWindowProcA(ctx, 0, HWND::from_raw(hwnd), WM_USER + 1, 3, 4),
            0
        );
        assert_eq!(calls.borrow().len(), 1, "a NULL procedure isn't called");
    });
}

/// DefWindowProc: WM_NCCREATE is TRUE (with a CREATESTRUCT), a message it doesn't handle 0 (Wine: dlls/win32u/defwnd.c
/// default_window_proc), WM_PAINT validates the window: its WM_PAINT is no longer pending
/// (BeginPaint/EndPaint; user32 tests msg.c test_paint_messages: no WM_PAINT after the window is
/// validated).
#[test]
fn def_window_proc() {
    in_own_process(concat!(module_path!(), "::def_window_proc"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        register(ctx, "WineTestDefProc", 0);
        let hwnd = create(
            ctx,
            "WineTestDefProc",
            WS_POPUP | WS_VISIBLE,
            [0, 0, 64, 64],
            0,
            0,
        );
        let h = HWND::from_raw(hwnd);
        // (defwnd.c:2415-2429: TRUE with a CREATESTRUCT, 0 without one.)
        let cs = STR + 0x300;
        ctx.memory.write::<[u32; 12]>(cs, [0; 12]);
        assert_eq!(DefWindowProcA(ctx, h, Err(WM_NCCREATE), 0, cs), 1);
        assert_eq!(DefWindowProcA(ctx, h, Err(WM_NCCREATE), 0, 0), 0);
        assert_eq!(DefWindowProcA(ctx, h, Err(WM_USER), 1, 2), 0);
        drain_but_paint(ctx);
        assert!(peek(ctx, 0, 0, 0, PM_NOREMOVE));
        assert_eq!(
            read_msg(ctx)[..2],
            [hwnd, WM_PAINT],
            "a new window needs painting"
        );
        assert_eq!(DefWindowProcA(ctx, h, Ok(WM::PAINT), 0, 0), 0);
        assert!(!peek(ctx, 0, 0, 0, PM_NOREMOVE), "validated");
    });
}

/// Every queued message but WM_PAINT (which stays until the window is validated).
fn drain_but_paint(ctx: &mut Context) {
    for _ in 0..1000 {
        if !peek(ctx, 0, 0, WM_PAINT - 1, PM_REMOVE)
            && !peek(ctx, 0, WM_PAINT + 1, 0xffff, PM_REMOVE)
        {
            return;
        }
    }
}

/// Wine: dlls/user32/tests/win.c test_SetFocus (its first checks): focus moves to a visible or
/// hidden window and to a child; SetFocus returns the old focus; WM_KILLFOCUS/WM_SETFOCUS carry
/// the other window (dlls/win32u/input.c set_focus_window); SetFocus(0) clears it; a disabled
/// window can't take it, and disabling the focus window takes it away (NtUserEnableWindow);
/// an invalid window is 0 with ERROR_INVALID_WINDOW_HANDLE. EnableWindow returns whether the
/// window was disabled, with WM_CANCELMODE before disabling and WM_ENABLE on a change.
#[test]
fn focus_and_enable() {
    in_own_process(concat!(module_path!(), "::focus_and_enable"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        register(ctx, "WineTestFocus", 0);
        let hwnd = create(
            ctx,
            "WineTestFocus",
            WS_OVERLAPPEDWINDOW,
            [0, 0, 100, 100],
            0,
            0,
        );
        let child = create(ctx, "WineTestFocus", WS_CHILD, [0, 0, 0, 0], hwnd, 1);
        let (h, c) = (HWND::from_raw(hwnd), HWND::from_raw(child));
        ShowWindow(ctx, h, 5); // SW_SHOW
        SetFocus(ctx, HWND::null());
        assert!(GetFocus(ctx).is_null(), "SetFocus(0) clears it");
        calls.borrow_mut().clear();
        assert!(SetFocus(ctx, h).is_null(), "the old focus: none");
        assert_eq!(GetFocus(ctx), h);
        assert_eq!(calls.borrow().as_slice(), [[hwnd, WM_SETFOCUS, 0, 0]]);
        ShowWindow(ctx, h, 0); // SW_HIDE
        SetFocus(ctx, HWND::null());
        SetFocus(ctx, h);
        assert_eq!(GetFocus(ctx), h, "focus to an invisible window");

        calls.borrow_mut().clear();
        assert_eq!(SetFocus(ctx, c), h);
        assert_eq!(GetFocus(ctx), c, "focus to an invisible child");
        assert_eq!(
            calls.borrow().as_slice(),
            [
                [hwnd, WM_KILLFOCUS, child, 0],
                [child, WM_SETFOCUS, hwnd, 0]
            ]
        );
        assert_eq!(
            SetFocus(ctx, c),
            c,
            "already the focus: the same window back"
        );

        set_last_error(DEADBEEF);
        assert!(SetFocus(ctx, HWND::from_raw(0x5678)).is_null());
        assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);
        assert_eq!(GetFocus(ctx), c, "unchanged");

        // EnableWindow: disabling the focus window takes the focus away.
        calls.borrow_mut().clear();
        assert!(!EnableWindow(ctx, c, false), "it wasn't disabled");
        assert!(GetWindowLongA(ctx, c, -16) & WS_DISABLED != 0);
        assert!(GetFocus(ctx).is_null());
        let msgs: Vec<u32> = calls.borrow().iter().map(|m| m[1]).collect();
        assert_eq!(msgs, [WM_CANCELMODE, WM_KILLFOCUS, WM_ENABLE]);
        assert_eq!(calls.borrow()[2][2], 0, "WM_ENABLE(FALSE)");
        assert!(
            SetFocus(ctx, c).is_null() && GetFocus(ctx).is_null(),
            "disabled: refused"
        );
        // Its parent disabled: refused too.
        assert!(EnableWindow(ctx, c, true), "it was disabled");
        assert!(!EnableWindow(ctx, h, false));
        assert!(SetFocus(ctx, c).is_null());
        assert!(EnableWindow(ctx, h, true));
        calls.borrow_mut().clear();
        assert!(
            !EnableWindow(ctx, h, true),
            "already enabled: FALSE, no WM_ENABLE"
        );
        assert!(calls.borrow().is_empty());
        assert!(SetFocus(ctx, c).is_null());
        assert_eq!(GetFocus(ctx), c);
        DestroyWindow(ctx, c);
        DestroyWindow(ctx, h);
    });
}

/// Wine: dlls/user32/tests/win.c test_capture_1 (GetCapture is 0, SetCapture returns the old
/// capture window) with dlls/win32u/input.c set_capture_window: the old capture window gets
/// WM_CAPTURECHANGED with the new one in lParam; ReleaseCapture is TRUE and clears it; a
/// destroyed capture window loses it; an invalid window fails, leaving it.
#[test]
fn capture() {
    in_own_process(concat!(module_path!(), "::capture"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        register(ctx, "WineTestCapture", 0);
        assert!(GetCapture(ctx).is_null());
        let a = create(
            ctx,
            "WineTestCapture",
            WS_POPUP | WS_VISIBLE,
            [0, 0, 10, 10],
            0,
            0,
        );
        let b = create(
            ctx,
            "WineTestCapture",
            WS_POPUP | WS_VISIBLE,
            [0, 0, 10, 10],
            0,
            0,
        );
        let (ha, hb) = (HWND::from_raw(a), HWND::from_raw(b));
        assert!(SetCapture(ctx, ha).is_null());
        assert_eq!(GetCapture(ctx), ha);
        calls.borrow_mut().clear();
        assert_eq!(SetCapture(ctx, hb), ha);
        assert_eq!(GetCapture(ctx), hb);
        assert_eq!(calls.borrow().as_slice(), [[a, WM_CAPTURECHANGED, 0, b]]);
        set_last_error(DEADBEEF);
        assert!(SetCapture(ctx, HWND::from_raw(0x5678)).is_null());
        assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);
        assert_eq!(GetCapture(ctx), hb, "unchanged");
        calls.borrow_mut().clear();
        assert!(ReleaseCapture(ctx));
        assert!(GetCapture(ctx).is_null());
        assert_eq!(calls.borrow().as_slice(), [[b, WM_CAPTURECHANGED, 0, 0]]);
        assert!(ReleaseCapture(ctx), "with no capture: TRUE");
        SetCapture(ctx, ha);
        DestroyWindow(ctx, ha);
        assert!(
            GetCapture(ctx).is_null(),
            "a destroyed window loses the capture"
        );
    });
}

/// GetParent: the parent of a child, the owner of a popup, 0 for an owned overlapped window
/// (Wine: dlls/win32u/window.c get_parent; user32 tests win.c test_parent_owner: "GetParent of
/// an owned top-level window is 0"); GetWindow's relations in z-order (children: the first
/// created on top, dialog.c test_GetDlgItem; top-level: the last created on top); GetTopWindow;
/// GetDlgItem (the first child with the id); IsChild; GetWindowThreadProcessId: this thread and
/// process, 0 with ERROR_INVALID_WINDOW_HANDLE for an invalid window (win.c
/// test_GetWindowThreadProcessId... dlls/win32u/window.c NtUserGetWindowThread); GetLastActivePopup
/// (win.c test_GetLastActivePopup).
#[test]
fn window_tree() {
    in_own_process(concat!(module_path!(), "::window_tree"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        register(ctx, "WineTestTree", 0);
        let main = create(
            ctx,
            "WineTestTree",
            WS_OVERLAPPEDWINDOW,
            [0, 0, 100, 100],
            0,
            0,
        );
        let popup = create(ctx, "WineTestTree", WS_POPUP, [0, 0, 10, 10], main, 0);
        let owned = create(
            ctx,
            "WineTestTree",
            WS_OVERLAPPEDWINDOW,
            [0, 0, 10, 10],
            main,
            0,
        );
        let child1 = create(
            ctx,
            "WineTestTree",
            WS_CHILD | WS_VISIBLE,
            [0, 0, 10, 10],
            main,
            0,
        );
        let child2 = create(
            ctx,
            "WineTestTree",
            WS_CHILD | WS_VISIBLE,
            [0, 0, 10, 10],
            main,
            0,
        );
        let grandchild = create(ctx, "WineTestTree", WS_CHILD, [0, 0, 1, 1], child2, 7);
        let w = HWND::from_raw;

        assert_eq!(GetParent(ctx, w(child1)).to_raw(), main);
        assert_eq!(GetParent(ctx, w(popup)).to_raw(), main, "a popup's owner");
        assert!(
            GetParent(ctx, w(owned)).is_null(),
            "an owned top-level window: 0"
        );
        assert!(GetParent(ctx, w(main)).is_null());
        set_last_error(DEADBEEF);
        assert!(GetParent(ctx, w(0x5678)).is_null());
        assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);

        // GW_HWNDFIRST 0, LAST 1, NEXT 2, PREV 3, GW_OWNER 4, GW_CHILD 5.
        assert_eq!(
            GetWindow(ctx, main, 5),
            child1,
            "the first child created is on top"
        );
        assert_eq!(GetTopWindow(ctx, main), child1);
        assert_eq!(GetWindow(ctx, child1, 2), child2);
        assert_eq!(GetWindow(ctx, child2, 3), child1);
        assert_eq!(GetWindow(ctx, child2, 2), 0);
        assert_eq!(GetWindow(ctx, child2, 0), child1);
        assert_eq!(GetWindow(ctx, child1, 1), child2);
        assert_eq!(GetWindow(ctx, child2, 5), grandchild);
        assert_eq!(GetWindow(ctx, owned, 4), main);
        assert_eq!(GetWindow(ctx, popup, 4), main);
        assert_eq!(GetWindow(ctx, child1, 4), 0, "a child has no owner");
        assert_eq!(
            GetTopWindow(ctx, 0),
            owned,
            "the last top-level window made is on top"
        );
        assert_eq!(GetWindow(ctx, owned, 2), popup);
        assert_eq!(GetWindow(ctx, popup, 2), main);
        set_last_error(DEADBEEF);
        assert_eq!(GetWindow(ctx, 0x5678, 5), 0);
        assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);

        assert_eq!(
            GetDlgItem(ctx, w(main), 0).to_raw(),
            child1,
            "the first with that id"
        );
        assert_eq!(GetDlgItem(ctx, w(child2), 7).to_raw(), grandchild);
        assert!(GetDlgItem(ctx, w(main), 7).is_null(), "not a grandchild");

        assert!(IsChild(ctx, w(main), w(child2)));
        assert!(IsChild(ctx, w(main), w(grandchild)));
        assert!(
            !IsChild(ctx, w(main), w(popup)),
            "an owned popup isn't a child"
        );
        assert!(!IsChild(ctx, w(child1), w(main)));
        assert!(!IsChild(ctx, w(main), w(main)));

        let pid_at = PT + 0x40;
        ctx.memory.write::<u32>(pid_at, DEADBEEF);
        let tid = GetWindowThreadProcessId(ctx, w(child1), pid_at);
        assert_eq!(tid, crate::kernel32::GetCurrentThreadId(ctx));
        assert_eq!(
            ctx.memory.read::<u32>(pid_at),
            crate::kernel32::GetCurrentProcessId(ctx)
        );
        set_last_error(DEADBEEF);
        assert_eq!(GetWindowThreadProcessId(ctx, w(0x5678), 0), 0);
        assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);

        // test_GetLastActivePopup: an owner chain of visible popups.
        let owner = create(
            ctx,
            "WineTestTree",
            WS_VISIBLE | WS_POPUP,
            [100, 100, 200, 200],
            0,
            0,
        );
        let p1 = create(
            ctx,
            "WineTestTree",
            WS_VISIBLE | WS_POPUP,
            [100, 100, 200, 200],
            owner,
            0,
        );
        let p2 = create(
            ctx,
            "WineTestTree",
            WS_VISIBLE | WS_POPUP,
            [100, 100, 200, 200],
            p1,
            0,
        );
        assert_eq!(GetLastActivePopup(ctx, w(owner)).to_raw(), p2);
        // Destroying the active popup activates its owner (Wine: dlls/win32u/window.c
        // activate_other_window), which becomes the last active popup; once that is gone too,
        // the owner is activated: itself.
        DestroyWindow(ctx, w(p2));
        assert_eq!(GetLastActivePopup(ctx, w(owner)).to_raw(), p1);
        DestroyWindow(ctx, w(p1));
        assert_eq!(
            GetLastActivePopup(ctx, w(owner)).to_raw(),
            owner,
            "gone: itself"
        );
        assert_eq!(GetLastActivePopup(ctx, w(0x5678)).to_raw(), 0x5678);
    });
}

/// Wine: dlls/win32u/window.c client_to_screen/screen_to_client: a null or invalid window is
/// FALSE with ERROR_INVALID_WINDOW_HANDLE; a child's client point moves by its position in its
/// parent; a borderless popup at the screen origin maps a point to itself.
#[test]
fn client_to_screen() {
    in_own_process(concat!(module_path!(), "::client_to_screen"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        register(ctx, "WineTestMap", 0);
        let top = create(
            ctx,
            "WineTestMap",
            WS_POPUP | WS_VISIBLE,
            [0, 0, 200, 200],
            0,
            0,
        );
        let child = create(ctx, "WineTestMap", WS_CHILD, [10, 20, 50, 50], top, 0);
        let inner = create(ctx, "WineTestMap", WS_CHILD, [3, 4, 5, 5], child, 0);
        let pt = |ctx: &mut Context, x: i32, y: i32| ctx.memory.write(PT, POINT { x, y });
        let get = |ctx: &Context| {
            let p: POINT = ctx.memory.read(PT);
            (p.x, p.y)
        };
        pt(ctx, 5, 6);
        assert!(ClientToScreen(ctx, HWND::from_raw(top), PT));
        assert_eq!(get(ctx), (5, 6));
        assert!(ClientToScreen(ctx, HWND::from_raw(child), PT));
        assert_eq!(get(ctx), (15, 26));
        assert!(ScreenToClient(ctx, HWND::from_raw(child), PT));
        assert_eq!(get(ctx), (5, 6));
        assert!(ClientToScreen(ctx, HWND::from_raw(inner), PT));
        assert_eq!(get(ctx), (18, 30));
        assert!(ScreenToClient(ctx, HWND::from_raw(inner), PT));
        assert_eq!(get(ctx), (5, 6));
        for h in [0, 0x5678] {
            set_last_error(DEADBEEF);
            assert!(!ClientToScreen(ctx, HWND::from_raw(h), PT));
            assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);
            set_last_error(DEADBEEF);
            assert!(!ScreenToClient(ctx, HWND::from_raw(h), PT));
            assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);
        }
        assert_eq!(get(ctx), (5, 6), "untouched by a failure");
    });
}

/// Wine: dlls/user32/tests/class.c ClassTest: GetClassLong reads the class's fields; its
/// cbClsExtra bytes start zeroed and take SetClassLong's values (the old value returned); an
/// offset past them is 0 with ERROR_INVALID_INDEX; GCL_CBCLSEXTRA can't be set
/// (ERROR_INVALID_PARAMETER: dlls/win32u/class.c set_class_long_size). UnregisterClass fails
/// while the class has windows (ERROR_CLASS_HAS_WINDOWS) and for a class that doesn't exist
/// (ERROR_CLASS_DOES_NOT_EXIST), and succeeds after (class.c ClassTest's UnregisterClassW).
#[test]
fn class_longs_and_unregister() {
    in_own_process(
        concat!(module_path!(), "::class_longs_and_unregister"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let atom = register(ctx, "WineTestClassLong", 12);
            assert_ne!(atom, 0);
            let hwnd = HWND::from_raw(create(
                ctx,
                "WineTestClassLong",
                WS_POPUP,
                [0, 0, 1, 1],
                0,
                0,
            ));
            // GCW_ATOM -32, GCL_STYLE -26, GCL_WNDPROC -24, GCL_CBCLSEXTRA -20, GCL_CBWNDEXTRA -18,
            // GCL_HMODULE -16, GCL_HICON -14, GCL_HCURSOR -12, GCL_HBRBACKGROUND -10.
            assert_eq!(GetClassLongA(ctx, hwnd, -32), atom as u32);
            assert_eq!(GetClassLongA(ctx, hwnd, -26), 0x3);
            assert_eq!(GetClassLongA(ctx, hwnd, -24), CALLBACK_4);
            assert_eq!(GetClassLongA(ctx, hwnd, -20), 12);
            assert_eq!(GetClassLongA(ctx, hwnd, -18), 8);
            assert_eq!(GetClassLongA(ctx, hwnd, -16), 0x40_0000);
            assert_eq!(GetClassLongA(ctx, hwnd, -14), 0x11);
            assert_eq!(GetClassLongA(ctx, hwnd, -12), 0x22);
            assert_eq!(GetClassLongA(ctx, hwnd, -10), 6);
            for i in [0, 4, 8] {
                assert_eq!(GetClassLongA(ctx, hwnd, i), 0, "class data starts zeroed");
                assert_eq!(SetClassLongA(ctx, hwnd, i, i as u32 + 1), 0);
            }
            for i in [0, 4, 8] {
                assert_eq!(GetClassLongA(ctx, hwnd, i), i as u32 + 1);
            }
            assert_eq!(
                GetClassLongA(ctx, hwnd, 2),
                0x0005_0000,
                "an unaligned DWORD of the bytes"
            );
            set_last_error(DEADBEEF);
            assert_eq!(GetClassLongA(ctx, hwnd, 9), 0);
            assert_eq!(last_error(), ERROR_INVALID_INDEX);
            set_last_error(DEADBEEF);
            assert_eq!(SetClassLongA(ctx, hwnd, 12, 1), 0);
            assert_eq!(last_error(), ERROR_INVALID_INDEX);
            set_last_error(DEADBEEF);
            assert_eq!(SetClassLongA(ctx, hwnd, -20, 40), 0);
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
            assert_eq!(GetClassLongA(ctx, hwnd, -20), 12);
            assert_eq!(SetClassLongA(ctx, hwnd, -12, 0x33), 0x22, "the old cursor");
            assert_eq!(GetClassLongA(ctx, hwnd, -12), 0x33);
            set_last_error(DEADBEEF);
            assert_eq!(GetClassLongA(ctx, HWND::from_raw(0x5678), -26), 0);
            assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);

            let name = cstr(ctx, STR, "WineTestClassLong");
            set_last_error(DEADBEEF);
            assert!(!UnregisterClassA(ctx, name, 0x40_0000));
            assert_eq!(last_error(), ERROR_CLASS_HAS_WINDOWS);
            DestroyWindow(ctx, hwnd);
            assert!(UnregisterClassA(ctx, name, 0x40_0000));
            set_last_error(DEADBEEF);
            assert!(!UnregisterClassA(ctx, name, 0x40_0000));
            assert_eq!(last_error(), ERROR_CLASS_DOES_NOT_EXIST);
            // Registered again: the same name, the same atom (the user atom table keeps it).
            assert_eq!(register(ctx, "WineTestClassLong", 0), atom);
        },
    );
}

/// Wine: dlls/user32/tests/clipboard.c test_RegisterClipboardFormatA: a format is an atom above
/// 0xc000 (the builtin classes' names come first), the same for any case, and not a global
/// atom (GlobalFindAtom doesn't find it). RegisterWindowMessage uses the same table (Wine:
/// dlls/win32u/class.c NtUserRegisterWindowMessage, add_user_atom): an empty name is 0 with
/// ERROR_INVALID_NAME; "#<n>" is the integer atom n; a name over 255 characters 0 with
/// ERROR_INVALID_PARAMETER.
#[test]
fn atoms() {
    in_own_process(concat!(module_path!(), "::atoms"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let a = cstr(ctx, STR, "my_cool_clipboard_format");
        let format = RegisterClipboardFormatA(ctx, a);
        assert!(format > 0xc000 && format < 0xffff, "{format:#x}");
        let b = cstr(ctx, STR + 0x100, "MY_COOL_CLIPBOARD_FORMAT");
        assert_eq!(RegisterClipboardFormatA(ctx, b), format);
        set_last_error(DEADBEEF);
        assert_eq!(
            crate::kernel32::GlobalFindAtomA(ctx, a),
            0,
            "not a global atom"
        );
        assert_eq!(last_error(), 2); // ERROR_FILE_NOT_FOUND

        assert_eq!(
            RegisterWindowMessageA(ctx, Ptr::new(b)),
            format,
            "one table"
        );
        let c = cstr(ctx, STR + 0x200, "WineTestMessage");
        let m = RegisterWindowMessageA(ctx, Ptr::new(c));
        assert!(m >= 0xc000 && m <= 0xffff && m != format);
        assert_eq!(RegisterWindowMessageA(ctx, Ptr::new(c)), m);
        let e = cstr(ctx, STR + 0x300, "");
        set_last_error(DEADBEEF);
        assert_eq!(RegisterWindowMessageA(ctx, Ptr::new(e)), 0);
        assert_eq!(last_error(), ERROR_INVALID_NAME);
        let n = cstr(ctx, STR + 0x300, "#1234");
        assert_eq!(RegisterWindowMessageA(ctx, Ptr::new(n)), 1234);
        let long = "x".repeat(256);
        let l = cstr(ctx, STR + 0x400, &long);
        set_last_error(DEADBEEF);
        assert_eq!(RegisterWindowMessageA(ctx, Ptr::new(l)), 0);
        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
    });
}

/// Wine: dlls/user32/tests/clipboard.c test_ClipboardOwner (its single-thread checks):
/// CloseClipboard when not open fails with ERROR_CLIPBOARD_NOT_OPEN; open with no window, then
/// with a window fails, again with none works; EmptyClipboard makes the window it was opened
/// with the owner; data set is available and readable while open; another window can't open
/// it meanwhile (ERROR_ACCESS_DENIED); the desktop window may open it. Server rules:
/// server/clipboard.c (set/get/empty need it open: ERROR_CLIPBOARD_NOT_OPEN).
#[test]
fn clipboard() {
    in_own_process(concat!(module_path!(), "::clipboard"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        register(ctx, "WineTestClip", 0);
        let w1 = HWND::from_raw(create(ctx, "WineTestClip", WS_POPUP, [0, 0, 10, 10], 0, 0));
        let w2 = HWND::from_raw(create(ctx, "WineTestClip", WS_POPUP, [0, 0, 10, 10], 0, 0));
        const CF_WAVE: u32 = 12;
        assert!(GetClipboardOwner(ctx).is_null());

        set_last_error(DEADBEEF);
        assert!(!CloseClipboard(ctx));
        assert_eq!(last_error(), ERROR_CLIPBOARD_NOT_OPEN);
        set_last_error(DEADBEEF);
        assert!(!EmptyClipboard(ctx));
        assert_eq!(last_error(), ERROR_CLIPBOARD_NOT_OPEN);
        set_last_error(DEADBEEF);
        assert_eq!(SetClipboardData(ctx, CF_WAVE, 0x1000), 0);
        assert_eq!(last_error(), ERROR_CLIPBOARD_NOT_OPEN);
        set_last_error(DEADBEEF);
        assert_eq!(GetClipboardData(ctx, CF_WAVE), 0);
        assert_eq!(last_error(), ERROR_CLIPBOARD_NOT_OPEN);

        assert!(OpenClipboard(ctx, HWND::null()));
        assert!(GetClipboardOwner(ctx).is_null(), "still not owned");
        assert!(!OpenClipboard(ctx, w1), "open already, with another window");
        assert!(
            OpenClipboard(ctx, HWND::null()),
            "again with the same: fine"
        );
        assert!(CloseClipboard(ctx));

        assert!(OpenClipboard(ctx, w1));
        assert!(!IsClipboardFormatAvailable(ctx, CF_WAVE));
        assert_eq!(GetClipboardData(ctx, CF_WAVE), 0);
        assert!(CloseClipboard(ctx));
        assert!(!CloseClipboard(ctx), "not open any more");
        assert!(OpenClipboard(ctx, w1));
        set_last_error(DEADBEEF);
        assert!(!OpenClipboard(ctx, w2));
        assert_eq!(last_error(), ERROR_ACCESS_DENIED);
        assert!(EmptyClipboard(ctx));
        assert_eq!(GetClipboardOwner(ctx), w1);
        assert_eq!(SetClipboardData(ctx, CF_WAVE, 0x1000), 0x1000);
        assert!(IsClipboardFormatAvailable(ctx, CF_WAVE));
        assert_ne!(GetClipboardData(ctx, CF_WAVE), 0);
        assert!(!IsClipboardFormatAvailable(ctx, 0));
        assert!(CloseClipboard(ctx));
        assert_eq!(GetClipboardOwner(ctx), w1, "still owned");
        assert!(
            IsClipboardFormatAvailable(ctx, CF_WAVE),
            "available while closed"
        );

        // Any window will do, even the desktop.
        let desktop = GetDesktopWindow(ctx);
        assert!(OpenClipboard(ctx, desktop));
        assert!(EmptyClipboard(ctx));
        assert_eq!(GetClipboardOwner(ctx), desktop);
        assert!(!IsClipboardFormatAvailable(ctx, CF_WAVE), "emptied");
        assert!(CloseClipboard(ctx));
        set_last_error(DEADBEEF);
        assert!(!OpenClipboard(ctx, HWND::from_raw(0x5678)));
        assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);
    });
}

/// Wine: dlls/user32/tests/msg.c test_hotkey (its registration checks; WM_HOTKEY delivery
/// isn't done here): UnregisterHotKey of one not registered fails with
/// ERROR_HOTKEY_NOT_REGISTERED; the same key combination again, with any id or window, fails
/// with ERROR_HOTKEY_ALREADY_REGISTERED; unregistered, it can be registered again.
#[test]
fn hotkeys() {
    in_own_process(concat!(module_path!(), "::hotkeys"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        register(ctx, "WineTestHotkey", 0);
        const MOD_WIN: u32 = 0x8;
        set_last_error(DEADBEEF);
        assert!(!UnregisterHotKey(ctx, HWND::null(), 0));
        assert_eq!(last_error(), ERROR_HOTKEY_NOT_REGISTERED);
        let w = HWND::from_raw(create(
            ctx,
            "WineTestHotkey",
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            [0, 0, 640, 480],
            0,
            0,
        ));
        set_last_error(DEADBEEF);
        assert!(!UnregisterHotKey(ctx, w, 0));
        assert_eq!(last_error(), ERROR_HOTKEY_NOT_REGISTERED);
        let key = b'A' as u32;
        assert!(RegisterHotKey(ctx, w, 5, MOD_WIN, key));
        // Another thread's window, the desktop's: ERROR_WINDOW_OF_OTHER_THREAD
        // (server/queue.c register_hotkey).
        set_last_error(DEADBEEF);
        let desktop = GetDesktopWindow(ctx);
        assert!(!RegisterHotKey(ctx, desktop, 7, MOD_WIN, key + 1));
        assert_eq!(last_error(), 1408);
        for (win, id) in [(w, 4), (HWND::null(), 5), (w, 5)] {
            set_last_error(DEADBEEF);
            assert!(!RegisterHotKey(ctx, win, id, MOD_WIN, key));
            assert_eq!(last_error(), ERROR_HOTKEY_ALREADY_REGISTERED);
        }
        assert!(
            RegisterHotKey(ctx, w, 6, MOD_WIN | 0x4, key),
            "another combination"
        );
        set_last_error(DEADBEEF);
        assert!(
            !UnregisterHotKey(ctx, HWND::null(), 5),
            "another window's id"
        );
        assert_eq!(last_error(), ERROR_HOTKEY_NOT_REGISTERED);
        assert!(UnregisterHotKey(ctx, w, 5));
        assert!(!UnregisterHotKey(ctx, w, 5));
        assert!(RegisterHotKey(ctx, HWND::null(), 5, MOD_WIN, key));
        assert!(UnregisterHotKey(ctx, HWND::null(), 5));
        set_last_error(DEADBEEF);
        assert!(!RegisterHotKey(ctx, HWND::from_raw(0x5678), 1, 0, key));
        assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);
    });
}

/// Wine: dlls/win32u/tests/win32u.c test_window_props: a property set by a global atom is
/// read by its name and the other way round, RemoveProp returns the value and leaves none;
/// names compare without case; properties of an integer atom never registered are distinct
/// (GetPropW(0xc001) after SetPropW(0xc000)); SetProp on an invalid window fails.
#[test]
fn props() {
    in_own_process(concat!(module_path!(), "::props"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        register(ctx, "WineTestProps", 0);
        let w = HWND::from_raw(create(ctx, "WineTestProps", WS_POPUP, [0, 0, 1, 1], 0, 0));
        let test = cstr(ctx, STR, "test");
        let atom = crate::kernel32::GlobalAddAtomA(ctx, test) as u32;
        assert!(SetPropA(ctx, w, atom, DEADBEEF));
        assert_eq!(GetPropA(ctx, w, test), DEADBEEF, "by name");
        assert_eq!(GetPropA(ctx, w, atom), DEADBEEF, "by atom");
        assert_eq!(RemovePropA(ctx, w, atom), DEADBEEF);
        assert_eq!(GetPropA(ctx, w, test), 0);
        assert_eq!(RemovePropA(ctx, w, test), 0, "gone");

        let name = cstr(ctx, STR + 0x100, "WineTestProp");
        let upper = cstr(ctx, STR + 0x200, "WINETESTPROP");
        assert!(SetPropA(ctx, w, name, 0x1111));
        assert_eq!(GetPropA(ctx, w, upper), 0x1111);
        assert!(SetPropA(ctx, w, upper, 0x2222), "the same property");
        assert_eq!(GetPropA(ctx, w, name), 0x2222);
        assert_eq!(RemovePropA(ctx, w, name), 0x2222);

        assert!(SetPropA(ctx, w, 0xc000, DEADBEEF));
        assert_eq!(GetPropA(ctx, w, 0xc000), DEADBEEF);
        assert_eq!(GetPropA(ctx, w, 0xc001), 0);
        set_last_error(DEADBEEF);
        assert!(!SetPropA(ctx, HWND::from_raw(0x5678), name, 1));
        assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);
        DestroyWindow(ctx, w);
        assert_eq!(
            GetPropA(ctx, w, 0xc000),
            0,
            "a destroyed window's properties go"
        );
    });
}

/// Wine: dlls/user32/tests/cursoricon.c test_ShowCursor: the display count from 0, up and down
/// by one, negative below 0.
#[test]
fn show_cursor() {
    in_own_process(concat!(module_path!(), "::show_cursor"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        assert_eq!(ShowCursor(ctx, true), 1);
        assert_eq!(ShowCursor(ctx, true), 2);
        assert_eq!(ShowCursor(ctx, false), 1);
        assert_eq!(ShowCursor(ctx, false), 0);
        assert_eq!(ShowCursor(ctx, false), -1);
        assert_eq!(ShowCursor(ctx, false), -2);
        assert_eq!(ShowCursor(ctx, false), -3);
        assert_eq!(ShowCursor(ctx, true), -2);
    });
}

/// MessageBox under THESEUS_DIALOG=fake (no one to answer it): its default button, as pressing Enter at once would
/// (Wine: dlls/user32/msgbox.c MSGBOX_OnInit: the (MB_DEFMASK >> 8)th button in buttonOrder;
/// user32 tests dialog.c test_MessageBox answers IDCANCEL to MB_OKCANCEL by pressing it, which
/// can't happen here).
#[test]
fn message_box_default_button() {
    in_own_process(
        concat!(module_path!(), "::message_box_default_button"),
        || {
            // SAFETY: in its own process (in_own_process), single-threaded here.
            unsafe { envvar::set_var("THESEUS_DIALOG", "fake") };
            let mut ctx = context();
            let ctx = &mut ctx;
            let text = cstr(ctx, STR, "Text");
            let caption = cstr(ctx, STR + 0x100, "MSGBOX caption");
            let mut ask =
                |ty: u32| MessageBoxA(ctx, HWND::null(), Ptr::new(text), Ptr::new(caption), ty);
            // IDOK 1, IDCANCEL 2, IDABORT 3, IDRETRY 4, IDIGNORE 5, IDYES 6, IDNO 7, IDHELP 9,
            // IDTRYAGAIN 10, IDCONTINUE 11.
            assert_eq!(ask(0x0), 1); // MB_OK
            assert_eq!(ask(0x1), 1); // MB_OKCANCEL
            assert_eq!(ask(0x1 | 0x100), 2); // MB_DEFBUTTON2
            assert_eq!(ask(0x2 | 0x200), 5); // MB_ABORTRETRYIGNORE, MB_DEFBUTTON3
            assert_eq!(ask(0x3 | 0x100), 7); // MB_YESNOCANCEL, MB_DEFBUTTON2
            assert_eq!(ask(0x4), 6); // MB_YESNO
            assert_eq!(ask(0x4 | 0x200), 6, "no third button: the first");
            assert_eq!(ask(0x5 | 0x100), 2); // MB_RETRYCANCEL, MB_DEFBUTTON2
            assert_eq!(ask(0x6 | 0x200), 11); // MB_CANCELTRYCONTINUE, MB_DEFBUTTON3
            assert_eq!(ask(0x0 | 0x4000 | 0x100), 9, "MB_HELP adds IDHELP");
            assert_eq!(
                ask(0x0 | 0x10 | 0x40000),
                1,
                "icons and modality don't matter"
            );
        },
    );
}

/// Wine: dlls/user32/tests/input.c test_get_async_key_state (a key out of range is 0) and
/// test_GetKeyState's main-thread case (check_get_key_state: once the program has taken the key
/// message, GetKeyState has the high bit set while the key is down and clear after it's up, with
/// bits 0x007e never set; another key isn't down). GetAsyncKeyState reads the physical state, down
/// as soon as the key is pressed (input.c's low-level hook checks: "key should be down").
#[test]
fn key_state() {
    in_own_process(concat!(module_path!(), "::key_state"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        // (A window to address the key messages to: input.c's test has one too.)
        let calls = Calls::default();
        wndproc(&calls);
        register(ctx, "WineTestKeys", 0);
        create(
            ctx,
            "WineTestKeys",
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            [0, 0, 100, 100],
            0,
            0,
        );
        assert_eq!(GetAsyncKeyState(ctx, 1_000_000), 0);
        assert_eq!(GetAsyncKeyState(ctx, -1_000_000i32 as u32), 0);
        let x = b'X' as u32;
        let c = b'C' as u32;
        drain(ctx);
        assert_eq!(GetKeyState(ctx, x) as u16 & 0x8000, 0);
        keybd_event(ctx, x, 0, 0, 0.into());
        assert_ne!(
            GetAsyncKeyState(ctx, x) as u16 & 0x8000,
            0,
            "physically down"
        );
        let mut saw = false;
        for _ in 0..16 {
            if !peek(ctx, 0, 0, 0, PM_REMOVE) {
                break;
            }
            saw |= read_msg(ctx)[1..3] == [WM_KEYDOWN, x];
        }
        assert!(saw, "WM_KEYDOWN for X");
        let s = GetKeyState(ctx, x) as u16;
        assert_ne!(s & 0x8000, 0, "down once its message is taken: {s:#x}");
        assert_eq!(s & 0x007e, 0, "undefined bits: {s:#x}");
        assert_eq!(GetKeyState(ctx, c) as u16 & 0x8000, 0);
        keybd_event(ctx, x, 0, 2, 0.into()); // KEYEVENTF_KEYUP
        drain(ctx);
        let s = GetKeyState(ctx, x) as u16;
        assert_eq!(s & 0x8000, 0, "up: {s:#x}");
        assert_eq!(s & 0x007e, 0);
        assert_eq!(GetAsyncKeyState(ctx, x) as u16 & 0x8000, 0, "physically up");
    });
}

/// Wine: dlls/user32/tests/msg.c register_classes (GetClassInfoA(0, "#32770") succeeds: the
/// dialog class is a system class) and class.c ClassTest's GetClassInfo checks (a registered
/// class's fields come back, the result is its atom; one that doesn't exist is FALSE with
/// ERROR_CLASS_DOES_NOT_EXIST; dlls/user32/class.c GetClassInfoExA: a NULL WNDCLASS is
/// ERROR_NOACCESS).
#[test]
fn class_info() {
    in_own_process(concat!(module_path!(), "::class_info"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        let atom = register(ctx, "WineTestClassInfo", 4);
        // A negative cbClsExtra is ERROR_INVALID_PARAMETER (dlls/win32u/class.c
        // NtUserRegisterClassExWOW).
        set_last_error(DEADBEEF);
        assert_eq!(register(ctx, "WineTestNegExtra", (-1i32) as u32), 0);
        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
        let out = STR + 0x800;
        let name = cstr(ctx, STR, "WineTestClassInfo");
        assert_eq!(GetClassInfoA(ctx, 0x40_0000, name, out), atom as u32);
        let wc: [u32; 10] = ctx.memory.read(out);
        assert_eq!(
            wc,
            [0x3, CALLBACK_4, 4, 8, 0x40_0000, 0x11, 0x22, 6, 0, name]
        );
        // GetClassInfoEx leaves cbSize as the caller set it, whatever it is (Wine class.c
        // 461, 1162-1178).
        for size in [DEADBEEF, 0, 47, 49] {
            ctx.memory.write::<u32>(out, size);
            assert_eq!(GetClassInfoExA(ctx, 0x40_0000, name, out), atom as u32);
            assert_eq!(ctx.memory.read::<u32>(out), size);
            assert_eq!(ctx.memory.read::<u32>(out + 4), 0x3, "style");
        }
        let dialog = cstr(ctx, STR + 0x100, "#32770");
        assert_ne!(GetClassInfoA(ctx, 0, dialog, out), 0, "the dialog class");
        let none = cstr(ctx, STR + 0x200, "WineTestNoSuchClass");
        set_last_error(DEADBEEF);
        assert_eq!(GetClassInfoA(ctx, 0, none, out), 0);
        assert_eq!(last_error(), ERROR_CLASS_DOES_NOT_EXIST);
        set_last_error(DEADBEEF);
        // GetClassInfoExA checks its WNDCLASSEX first (ERROR_NOACCESS); GetClassInfoA looks
        // the class up first (dlls/user32/class.c).
        assert_eq!(GetClassInfoExA(ctx, 0, name, 0), 0);
        assert_eq!(last_error(), 998); // ERROR_NOACCESS
        set_last_error(DEADBEEF);
        assert_eq!(GetClassInfoA(ctx, 0, none, 0), 0);
        assert_eq!(last_error(), ERROR_CLASS_DOES_NOT_EXIST);
    });
}

/// Wine's dlls/user32/tests/class.c checks of GetClassNameA (check_class_name_a: the name as
/// registered, by atom too; truncated to the buffer, test_instances' "__t" of 4) and
/// GetClassNameW's one-unit buffer (dlls/win32u/class.c NtUserGetClassName:
/// ERROR_INSUFFICIENT_BUFFER); a builtin class answers Wine's spelling (win32u/class.c
/// builtin_classes, "Static"); GetDlgCtrlID is the GWLP_ID (dlls/user32/dialog.c).
#[test]
fn class_name_and_ctrl_id() {
    in_own_process(concat!(module_path!(), "::class_name_and_ctrl_id"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        let atom = register(ctx, "WineTestClassName", 0);
        assert_ne!(atom, 0);
        let top = create(ctx, "winetestclassname", WS_POPUP, [0, 0, 10, 10], 0, 0);
        assert_ne!(top, 0);
        let buf = STR + 0x800;
        let name = |ctx: &mut Context| ctx.memory.read_str(buf).to_string();
        let a = |ctx: &mut Context, h: u32, n: i32| GetClassNameA(ctx, HWND::from_raw(h), buf, n);
        assert_eq!(a(ctx, top, 256), 17);
        assert_eq!(name(ctx), "WineTestClassName");
        assert_eq!(a(ctx, top, 4), 3);
        assert_eq!(name(ctx), "Win");
        assert_eq!(a(ctx, top, 0), 0);
        set_last_error(DEADBEEF);
        assert_eq!(GetClassNameW(ctx, HWND::from_raw(top), buf, 1), 0);
        assert_eq!(last_error(), 122); // ERROR_INSUFFICIENT_BUFFER
        assert_eq!(GetClassNameW(ctx, HWND::from_raw(top), buf, 256), 17);
        assert_eq!(
            ctx.memory.read_wstr(buf).to_string_lossy(),
            "WineTestClassName"
        );
        set_last_error(DEADBEEF);
        assert_eq!(a(ctx, 0xdead, 256), 0);
        assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);

        let child = create(ctx, "static", WS_CHILD, [0, 0, 5, 5], top, 0x77);
        assert_ne!(child, 0);
        assert_eq!(a(ctx, child, 256), 6);
        assert_eq!(name(ctx), "Static");
        assert_eq!(GetDlgCtrlID(ctx, HWND::from_raw(child)), 0x77);
        set_last_error(DEADBEEF);
        assert_eq!(GetDlgCtrlID(ctx, HWND::from_raw(0xdead)), 0);
        assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);
    });
}

/// Wine's dlls/user32/tests/msg.c test_set_hook: a thread hook needs no module, a global one
/// does (ERROR_HOOK_NEEDS_HMOD), journal hooks are refused (ERROR_ACCESS_DENIED, or
/// ERROR_GLOBAL_ONLY_HOOK for a thread), as are the low-level and WH_SYSMSGFILTER ones for a
/// thread; no procedure is ERROR_INVALID_FILTER_PROC; unhooking an unknown hook is
/// ERROR_INVALID_HOOK_HANDLE. Per hook id WH_MIN..WH_MAX with a module: set and unhooked.
#[test]
fn hooks_set_and_unhook() {
    in_own_process(concat!(module_path!(), "::hooks_set_and_unhook"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        const WH_CBT: i32 = 5;
        const WH_JOURNALRECORD: i32 = 0;
        const PROC: u32 = 0x40_1000;
        const HMOD: u32 = 0x40_0000;
        let tid = crate::kernel32::GetCurrentThreadId(ctx);
        let h = SetWindowsHookExA(ctx, WH_CBT, PROC, 0, tid);
        assert_ne!(h, 0, "a local hook needs no module");
        assert!(UnhookWindowsHookEx(ctx, h));
        set_last_error(DEADBEEF);
        assert_eq!(SetWindowsHookExA(ctx, WH_CBT, PROC, 0, 0), 0);
        assert_eq!(last_error(), 1428); // ERROR_HOOK_NEEDS_HMOD
        set_last_error(DEADBEEF);
        assert_eq!(SetWindowsHookExA(ctx, WH_JOURNALRECORD, PROC, 0, 0), 0);
        assert_eq!(last_error(), ERROR_ACCESS_DENIED);
        set_last_error(DEADBEEF);
        assert_eq!(SetWindowsHookExA(ctx, WH_CBT, 0, HMOD, tid), 0);
        assert_eq!(last_error(), 1427); // ERROR_INVALID_FILTER_PROC
        set_last_error(DEADBEEF);
        assert!(!UnhookWindowsHookEx(ctx, DEADBEEF));
        assert_eq!(last_error(), 1404); // ERROR_INVALID_HOOK_HANDLE
        for id in -1..=14 {
            set_last_error(DEADBEEF);
            let h = SetWindowsHookExA(ctx, id, PROC, HMOD, 0);
            if id == 0 || id == 1 {
                assert_eq!(h, 0, "{id}");
                assert_eq!(last_error(), ERROR_ACCESS_DENIED, "{id}");
            } else {
                assert_ne!(h, 0, "{id}");
                assert!(UnhookWindowsHookEx(ctx, h), "{id}");
            }
            set_last_error(DEADBEEF);
            let h = SetWindowsHookExA(ctx, id, PROC, HMOD, tid);
            if matches!(id, 0 | 1 | 6 | 13 | 14) {
                assert_eq!(h, 0, "{id}");
                assert_eq!(last_error(), 1429, "{id}"); // ERROR_GLOBAL_ONLY_HOOK
            } else {
                assert_ne!(h, 0, "{id}");
                assert!(UnhookWindowsHookEx(ctx, h), "{id}");
            }
        }
        // (Outside a hook, CallNextHookEx has no next hook: 0.)
        assert_eq!(CallNextHookEx(ctx, 0, 0, 0, 0), 0);
    });
}

const RDW_INVALIDATE: u32 = 0x0001;
const RDW_ERASE: u32 = 0x0004;
const RDW_VALIDATE: u32 = 0x0008;
const RDW_NOERASE: u32 = 0x0020;
const RDW_NOFRAME: u32 = 0x0800;
const RDW_INTERNALPAINT: u32 = 0x0002;
const WM_ERASEBKGND: u32 = 0x0014;
const SW_SHOW: u32 = 5;
const SW_HIDE: u32 = 0;

fn rect_at(ctx: &mut Context, at: u32, r: [i32; 4]) -> u32 {
    ctx.memory.write::<[i32; 4]>(at, r);
    at
}

/// GetUpdateRect's box (and its result).
fn update_rect(ctx: &mut Context, hwnd: u32) -> (bool, [i32; 4]) {
    let at = STR + 0xc00;
    ctx.memory.write::<[i32; 4]>(at, [-1; 4]);
    let ret = GetUpdateRect(ctx, HWND::from_raw(hwnd), Ptr::new(at), false);
    (ret, ctx.memory.read(at))
}

/// Wine's dlls/user32/tests/msg.c test_paint_messages, its RedrawWindow-with-a-rect part
/// (check_update_rgn compares regions; here their boxes, which is what GetUpdateRect reports):
/// a shown and updated window has no update region; RDW_INVALIDATE of a rect adds it, ordered
/// when its corners are swapped; an empty or zeroed rect adds nothing; RDW_VALIDATE |
/// RDW_NOFRAME | RDW_NOERASE validates everything. Two rects make one region whose box is
/// both (the rect part of test_paint_messages's 10,10-20,20 and 20,20-30,30).
#[test]
fn paint_redraw_rects() {
    in_own_process(concat!(module_path!(), "::paint_redraw_rects"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        register(ctx, "WinePaintClass", 0);
        let hwnd = create(
            ctx,
            "WinePaintClass",
            WS_OVERLAPPEDWINDOW,
            [100, 100, 200, 200],
            0,
            0,
        );
        assert_ne!(hwnd, 0);
        let h = HWND::from_raw(hwnd);
        ShowWindow(ctx, h, SW_SHOW);
        // (The test window procedure doesn't validate on WM_PAINT: validate as Wine's
        // flush_events leaves it, painted.)
        assert!(RedrawWindow(
            ctx,
            h,
            0,
            0,
            RDW_VALIDATE | RDW_NOFRAME | RDW_NOERASE
        ));
        drain(ctx);
        assert_eq!(update_rect(ctx, hwnd), (false, [0, 0, 0, 0]));

        let validate = |ctx: &mut Context| {
            assert!(RedrawWindow(
                ctx,
                h,
                0,
                0,
                RDW_VALIDATE | RDW_NOFRAME | RDW_NOERASE
            ));
        };
        let r = |ctx: &mut Context, v: [i32; 4]| rect_at(ctx, STR + 0xd00, v);

        let a = r(ctx, [10, 10, 20, 20]);
        assert!(RedrawWindow(ctx, h, a, 0, RDW_INVALIDATE));
        assert_eq!(update_rect(ctx, hwnd), (true, [10, 10, 20, 20]));
        let b = r(ctx, [20, 20, 30, 30]);
        assert!(RedrawWindow(ctx, h, b, 0, RDW_INVALIDATE));
        assert_eq!(update_rect(ctx, hwnd), (true, [10, 10, 30, 30]));
        assert!(RedrawWindow(ctx, h, 0, 0, RDW_VALIDATE));
        assert_eq!(update_rect(ctx, hwnd), (false, [0, 0, 0, 0]));

        for empty in [
            [10, 10, 10, 15],
            [0, 0, 0, 0],
            [5, 30, 5, 10],
            [17, 10, 5, 10],
        ] {
            validate(ctx);
            let e = r(ctx, empty);
            assert!(RedrawWindow(ctx, h, e, 0, RDW_INVALIDATE));
            assert_eq!(update_rect(ctx, hwnd), (false, [0, 0, 0, 0]), "{empty:?}");
        }
        for (given, ordered) in [
            ([10, 5, 17, 21], [10, 5, 17, 21]),
            ([21, 12, 7, 30], [7, 12, 21, 30]),
            ([7, 30, 21, 12], [7, 12, 21, 30]),
            ([21, 30, 7, 12], [7, 12, 21, 30]),
        ] {
            validate(ctx);
            let g = r(ctx, given);
            assert!(RedrawWindow(ctx, h, g, 0, RDW_INVALIDATE));
            assert_eq!(update_rect(ctx, hwnd), (true, ordered), "{given:?}");
        }
        set_last_error(DEADBEEF);
        assert!(!RedrawWindow(
            ctx,
            HWND::from_raw(0xdead),
            0,
            0,
            RDW_INVALIDATE
        ));
        assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);
    });
}

/// Wine's dlls/user32/tests/win.c test_GetUpdateRect (its first part): a child hidden in its
/// parent exposes the parent there (10,10-40,40: the child's rect in the parent's client
/// area), not the grandparent, and the WM_PAINT that follows goes to the parent only.
#[test]
fn paint_hidden_child_exposes_parent() {
    in_own_process(
        concat!(module_path!(), "::paint_hidden_child_exposes_parent"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let grandparent = create(ctx, "static", WS_OVERLAPPEDWINDOW, [0, 0, 100, 100], 0, 0);
            let parent = create(
                ctx,
                "static",
                WS_CHILD | WS_VISIBLE,
                [0, 0, 100, 100],
                grandparent,
                0,
            );
            let child = create(
                ctx,
                "static",
                WS_CHILD | WS_VISIBLE,
                [10, 10, 30, 30],
                parent,
                0,
            );
            assert!(grandparent != 0 && parent != 0 && child != 0);
            ShowWindow(ctx, HWND::from_raw(grandparent), SW_SHOW);
            UpdateWindow(ctx, HWND::from_raw(grandparent));
            drain(ctx);
            assert!(!update_rect(ctx, grandparent).0);

            ShowWindow(ctx, HWND::from_raw(child), SW_HIDE);
            assert_eq!(update_rect(ctx, grandparent), (false, [0, 0, 0, 0]));
            assert_eq!(update_rect(ctx, parent), (true, [10, 10, 40, 40]));

            let (mut parent_paint, mut grandparent_paint) = (false, false);
            for _ in 0..100 {
                if !peek(ctx, 0, 0, 0, PM_REMOVE) {
                    break;
                }
                let m = read_msg(ctx);
                if m[1] == WM_PAINT {
                    parent_paint |= m[0] == parent;
                    grandparent_paint |= m[0] == grandparent;
                }
                DispatchMessageA(ctx, Ptr::new(MSGP));
            }
            assert!(parent_paint, "WM_PAINT should have been received in parent");
            assert!(
                !grandparent_paint,
                "WM_PAINT should NOT have been received in grandparent"
            );
        },
    );
}

/// BeginPaint as Wine's NtUserBeginPaint: the update region is validated (no more WM_PAINT),
/// rcPaint is its box, WM_ERASEBKGND comes when the invalidation asked for an erase, and fErase
/// is TRUE when the procedure left it unhandled (dce.c send_erase: need_erase =
/// !WM_ERASEBKGND); with nothing to paint, rcPaint is empty and no WM_ERASEBKGND comes
/// (msg.c test_paint_messages: "BeginPaint with no update region"). An internal paint
/// (RDW_INTERNALPAINT) makes one WM_PAINT with no update region.
#[test]
fn paint_begin_end() {
    in_own_process(concat!(module_path!(), "::paint_begin_end"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        register(ctx, "WineBeginPaint", 0);
        let hwnd = create(
            ctx,
            "WineBeginPaint",
            WS_POPUP | WS_VISIBLE,
            [0, 0, 50, 40],
            0,
            0,
        );
        let h = HWND::from_raw(hwnd);
        assert!(RedrawWindow(
            ctx,
            h,
            0,
            0,
            RDW_VALIDATE | RDW_NOFRAME | RDW_NOERASE
        ));
        drain(ctx);
        let ps = STR + 0xe00;
        let r = rect_at(ctx, STR + 0xd00, [5, 6, 15, 16]);

        calls.borrow_mut().clear();
        assert!(InvalidateRect(ctx, h, Ptr::new(r), true));
        assert!(peek(ctx, 0, 0, 0, PM_NOREMOVE));
        assert_eq!(read_msg(ctx)[..2], [hwnd, WM_PAINT]);
        let hdc = BeginPaint(ctx, h, Ptr::new(ps));
        assert!(!hdc.is_null());
        let p: [u32; 6] = ctx.memory.read(ps);
        assert_eq!(p[0], hdc.to_raw());
        assert_eq!(p[1], 1, "fErase: WM_ERASEBKGND was left unhandled (0)");
        assert_eq!(p[2..6], [5, 6, 15, 16]);
        assert!(
            calls
                .borrow()
                .iter()
                .any(|c| c[1] == WM_ERASEBKGND && c[2] == hdc.to_raw())
        );
        assert!(EndPaint(ctx, h, Ptr::new(ps)));
        assert!(!update_rect(ctx, hwnd).0);
        assert!(!peek(ctx, 0, 0, 0, PM_NOREMOVE), "validated: no WM_PAINT");

        // Without bErase: no WM_ERASEBKGND, fErase FALSE.
        calls.borrow_mut().clear();
        assert!(InvalidateRect(ctx, h, Ptr::new(0), false));
        BeginPaint(ctx, h, Ptr::new(ps));
        let p: [u32; 6] = ctx.memory.read(ps);
        assert_eq!(p[1], 0);
        assert_eq!(p[2..6], [0, 0, 50, 40]);
        assert!(!calls.borrow().iter().any(|c| c[1] == WM_ERASEBKGND));
        EndPaint(ctx, h, Ptr::new(ps));

        // Nothing to paint: an empty rcPaint.
        BeginPaint(ctx, h, Ptr::new(ps));
        let p: [u32; 6] = ctx.memory.read(ps);
        assert_eq!(p[1..6], [0, 0, 0, 0, 0]);
        EndPaint(ctx, h, Ptr::new(ps));

        // RDW_INTERNALPAINT: one WM_PAINT, with no update region.
        assert!(RedrawWindow(ctx, h, 0, 0, RDW_INTERNALPAINT));
        assert!(!update_rect(ctx, hwnd).0);
        assert!(peek(ctx, 0, 0, 0, PM_REMOVE));
        assert_eq!(read_msg(ctx)[1], WM_PAINT);
        assert!(!peek(ctx, 0, 0, 0, PM_REMOVE));

        // ValidateRect of a band of the update box takes it off; of the rest, all of it.
        let r = rect_at(ctx, STR + 0xd00, [0, 0, 50, 10]);
        assert!(InvalidateRect(ctx, h, Ptr::new(0), false));
        assert!(ValidateRect(ctx, h, Ptr::new(r)));
        assert_eq!(update_rect(ctx, hwnd), (true, [0, 10, 50, 40]));
        assert!(ValidateRect(ctx, h, Ptr::new(0)));
        assert!(!update_rect(ctx, hwnd).0);
        let _ = RDW_ERASE;
    });
}

/// Wine: dlls/user32/tests/msg.c test_invalid_window: GetMessage with a handle that isn't a
/// window is -1, PeekMessage FALSE, both ERROR_INVALID_WINDOW_HANDLE (server/queue.c
/// get_message's get_user_full_handle check).
#[test]
fn invalid_window() {
    in_own_process(concat!(module_path!(), "::invalid_window"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        set_last_error(DEADBEEF);
        assert_eq!(
            GetMessageA(ctx, Ptr::new(MSGP), HWND::from_raw(DEADBEEF), 0, 0),
            -1
        );
        assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);
        set_last_error(DEADBEEF);
        assert!(!peek(ctx, DEADBEEF, 0, 0, PM_REMOVE));
        assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);
    });
}

/// A window-filtered GetMessage(hwnd, 0, 0), the common message loop. Expected values from
/// Wine's server/queue.c get_message (its test, msg.c test_quit_message, runs unfiltered):
/// posted messages first (get_posted_message, match_window: the window's and its children's);
/// then a pending WM_QUIT whatever the window and range (get_quit_message takes no filter);
/// then WM_PAINT when it is in the range, for the window or a child under it
/// (find_window_to_repaint(parent)); another window's paint isn't returned.
#[test]
fn filtered_get_message_order() {
    in_own_process(
        concat!(module_path!(), "::filtered_get_message_order"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            register(ctx, "WineFilterClass", 0);
            let parent = create(
                ctx,
                "WineFilterClass",
                WS_POPUP | WS_VISIBLE,
                [0, 0, 100, 100],
                0,
                0,
            );
            let child = create(
                ctx,
                "WineFilterClass",
                WS_CHILD | WS_VISIBLE,
                [10, 10, 20, 20],
                parent,
                1,
            );
            let other = create(
                ctx,
                "WineFilterClass",
                WS_POPUP | WS_VISIBLE,
                [200, 0, 50, 50],
                0,
                0,
            );
            for h in [parent, child, other] {
                assert!(ValidateRect(ctx, HWND::from_raw(h), Ptr::new(0)));
            }
            drain(ctx);
            let (p, c, o) = (
                HWND::from_raw(parent),
                HWND::from_raw(child),
                HWND::from_raw(other),
            );
            let get = |ctx: &mut Context, h: HWND| GetMessageA(ctx, Ptr::new(MSGP), h, 0, 0);

            // Paint pending (the child), a quit, then posted messages to the child and the window.
            assert!(InvalidateRect(ctx, c, Ptr::new(0), false));
            PostQuitMessage(ctx, 7);
            assert!(PostMessageA(ctx, c, WM_USER + 2, 0, 0));
            assert!(PostMessageA(ctx, p, WM_USER, 0, 0));
            assert!(get(ctx, p) > 0);
            assert_eq!(read_msg(ctx)[..2], [child, WM_USER + 2]);
            assert!(get(ctx, p) > 0);
            assert_eq!(read_msg(ctx)[..2], [parent, WM_USER]);
            assert_eq!(get(ctx, p), 0);
            let m = read_msg(ctx);
            assert_eq!((m[1], m[2]), (WM_QUIT, 7));
            assert!(get(ctx, p) > 0);
            assert_eq!(read_msg(ctx)[..2], [child, WM_PAINT]);
            // Out of range: no paint.
            assert!(!peek(ctx, parent, WM_USER, WM_USER, PM_NOREMOVE));
            assert!(ValidateRect(ctx, c, Ptr::new(0)));

            // A quit outside the range is still taken.
            PostQuitMessage(ctx, 8);
            assert!(peek(ctx, parent, WM_USER, WM_USER, PM_REMOVE));
            let m = read_msg(ctx);
            assert_eq!((m[1], m[2]), (WM_QUIT, 8));

            // Another window's paint isn't this window's; its own filter gets it.
            assert!(InvalidateRect(ctx, o, Ptr::new(0), false));
            assert!(!peek(ctx, parent, 0, 0, PM_NOREMOVE));
            assert!(!peek(ctx, child, 0, 0, PM_NOREMOVE));
            assert!(peek(ctx, other, 0, 0, PM_NOREMOVE));
            assert_eq!(read_msg(ctx)[..2], [other, WM_PAINT]);
            assert!(get(ctx, o) > 0);
            assert_eq!(read_msg(ctx)[..2], [other, WM_PAINT]);
            // The thread's messages only (-1): no window's paint.
            assert!(!peek(ctx, u32::MAX, 0, 0, PM_NOREMOVE));
            assert!(ValidateRect(ctx, o, Ptr::new(0)));
        },
    );
}

/// GetMessage with a window or range filter and a timer of the thread's (no window) due: only
/// matching messages come back (issue 490 asserted on the timer's hwnd). Wine: server/queue.c
/// get_message → get_posted_message/match_window and check_msg_filter; a thread timer's
/// WM_TIMER has no window, so a window filter doesn't take it (the -1 filter does).
#[test]
fn filtered_get_message_timer() {
    in_own_process(
        concat!(module_path!(), "::filtered_get_message_timer"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            register(ctx, "WineTimerFilter", 0);
            let hwnd = create(ctx, "WineTimerFilter", WS_POPUP, [0, 0, 10, 10], 0, 0);
            let h = HWND::from_raw(hwnd);
            drain(ctx);
            let id = SetTimer(ctx, HWND::null(), crate::Uptr(0), 1, Ptr::new(0)).low();
            assert_ne!(id, 0);
            std::thread::sleep(std::time::Duration::from_millis(20));
            assert!(PostMessageA(ctx, h, WM_USER + 5, 0, 0));
            assert!(PostMessageA(ctx, h, WM_USER + 6, 0, 0));
            assert!(GetMessageA(ctx, Ptr::new(MSGP), h, WM_USER + 6, WM_USER + 6) > 0);
            assert_eq!(read_msg(ctx)[..2], [hwnd, WM_USER + 6]);
            assert!(GetMessageA(ctx, Ptr::new(MSGP), h, 0, 0) > 0);
            assert_eq!(read_msg(ctx)[..2], [hwnd, WM_USER + 5]);
            assert!(!peek(ctx, hwnd, 0, 0, PM_NOREMOVE));
            assert!(GetMessageA(ctx, Ptr::new(MSGP), HWND::from_raw(u32::MAX), 0, 0) > 0);
            assert_eq!(read_msg(ctx)[..3], [0, WM_TIMER, id]);
            assert!(KillTimer(ctx, HWND::null(), crate::Uptr::from(id)));
        },
    );
}

/// DispatchMessage of a WM_TIMER whose lParam isn't code (issue 473 panicked): 0. Wine:
/// dlls/user32/message.c DispatchMessageW calls the lParam inside __TRY and its __EXCEPT_ALL
/// returns 0; the window procedure isn't called.
#[test]
fn dispatch_timer_not_code() {
    in_own_process(concat!(module_path!(), "::dispatch_timer_not_code"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        register(ctx, "WineTimerJunk", 0);
        let hwnd = create(ctx, "WineTimerJunk", WS_POPUP, [0, 0, 10, 10], 0, 0);
        drain(ctx);
        calls.borrow_mut().clear();
        let m: [u32; 7] = [hwnd, WM_TIMER, 1, 0x1234_5678, 0, 0, 0];
        ctx.memory.write(MSGP, m);
        assert_eq!(DispatchMessageA(ctx, Ptr::new(MSGP)), 0);
        assert!(calls.borrow().is_empty());
    });
}

/// MapWindowPoints from the desktop window to the screen (issue 486 panicked before any window
/// existed): the desktop's client origin is the screen's, so the points are unchanged and the
/// result is MAKELONG(0, 0). Wine: dlls/win32u/window.c map_window_points (the desktop's offset
/// is 0); dlls/user32/tests/win.c:1063 maps from a top-level's parent, the desktop, this way.
#[test]
fn map_window_points_desktop() {
    in_own_process(
        concat!(module_path!(), "::map_window_points_desktop"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            ctx.memory.write::<[i32; 4]>(PT, [3, 4, 5, 6]);
            let desktop = GetDesktopWindow(ctx);
            assert!(IsWindow(ctx, desktop)); // (win32u is_window: the desktop is a window)
            assert_eq!(
                MapWindowPoints(ctx, desktop, HWND::null(), Ptr::new(PT), 2),
                0
            );
            assert_eq!(ctx.memory.read::<[i32; 4]>(PT), [3, 4, 5, 6]);
            assert_eq!(
                MapWindowPoints(ctx, HWND::null(), desktop, Ptr::new(PT), 2),
                0
            );
            assert_eq!(ctx.memory.read::<[i32; 4]>(PT), [3, 4, 5, 6]);
        },
    );
}

/// The desktop window's rect is the screen's (issue 487: it stayed DESKTOP_SIZE while
/// GetSystemMetrics followed THESEUS_SCREEN). Wine: dlls/user32/tests/sysparams.c:3585-3597
/// (GetWindowRect(GetDesktopWindow()) == (0, 0, SM_CXSCREEN, SM_CYSCREEN)).
#[test]
fn desktop_rect_is_screen() {
    in_own_process(concat!(module_path!(), "::desktop_rect_is_screen"), || {
        // SAFETY: the test's own process, before any thread of it reads the environment.
        unsafe { std::env::set_var("THESEUS_SCREEN", "800x600") };
        let mut ctx = context();
        let ctx = &mut ctx;
        let desktop = GetDesktopWindow(ctx);
        let (cx, cy) = (GetSystemMetrics(ctx, 0), GetSystemMetrics(ctx, 1));
        assert_eq!((cx, cy), (800, 600));
        assert!(GetWindowRect(ctx, desktop, Ptr::new(PT)));
        assert_eq!(ctx.memory.read::<[i32; 4]>(PT), [0, 0, cx, cy]);
        assert!(GetClientRect(ctx, desktop, Ptr::new(PT)));
        assert_eq!(ctx.memory.read::<[i32; 4]>(PT), [0, 0, cx, cy]);
    });
}

/// MoveWindow(bRepaint) of a window of the program's (not only the host window): resized, a
/// class with CS_HREDRAW | CS_VREDRAW has its whole client area invalid; without bRepaint
/// (SWP_NOREDRAW) none. Wine: dlls/win32u/window.c NtUserMoveWindow → NtUserSetWindowPos
/// (SWP_NOREDRAW unless bRepaint); winpos.c get_valid_rects: CS_HREDRAW/CS_VREDRAW and a size
/// change leave nothing valid.
#[test]
fn move_window_repaint() {
    in_own_process(concat!(module_path!(), "::move_window_repaint"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        register(ctx, "WineMoveRepaint", 0); // (style 0x3: CS_VREDRAW | CS_HREDRAW)
        let hwnd = create(
            ctx,
            "WineMoveRepaint",
            WS_POPUP | WS_VISIBLE,
            [0, 0, 40, 30],
            0,
            0,
        );
        let h = HWND::from_raw(hwnd);
        assert!(ValidateRect(ctx, h, Ptr::new(0)));
        drain(ctx);
        assert!(MoveWindow(ctx, h, 5, 5, 50, 40, false));
        assert_eq!(update_rect(ctx, hwnd), (false, [0, 0, 0, 0]));
        assert!(MoveWindow(ctx, h, 5, 5, 60, 50, true));
        assert_eq!(update_rect(ctx, hwnd), (true, [0, 0, 60, 50]));
        assert!(ValidateRect(ctx, h, Ptr::new(0)));
    });
}

/// Wine: dlls/user32/tests/resource.c test_LoadStringW (a NULL buffer: 0, with a length of 0
/// or 128) and test_LoadStringA (MAKELONG(1, 0x8000) and MAKELONG(1, 0xffff) load string 1:
/// the id's low word; a 0-length buffer: -1), with a string table of one block built here.
#[test]
fn load_string() {
    in_own_process(concat!(module_path!(), "::load_string"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        // A resource section at R: type RT_STRING (6) → block 1 (ids 0..15) → language 0x409 →
        // data entry → the block: string 0 empty, string 1 "abc", the rest empty.
        const R: u32 = 0x1_8000;
        let dir = |n: u32| [0u32, 0, 0, n << 16]; // (16 bytes; n id entries)
        let mut s: Vec<u32> = Vec::new();
        s.extend(dir(1));
        s.extend([6, 0x8000_0000 | 24]);
        s.extend(dir(1));
        s.extend([1, 0x8000_0000 | 48]);
        s.extend(dir(1));
        s.extend([0x409, 72]);
        let block: Vec<u16> = [0u16, 3, b'a' as u16, b'b' as u16, b'c' as u16]
            .into_iter()
            .chain([0u16; 14])
            .collect();
        s.extend([R + 88, block.len() as u32 * 2, 0, 0]);
        for (i, v) in s.iter().enumerate() {
            ctx.memory.write::<u32>(R + i as u32 * 4, *v);
        }
        for (i, v) in block.iter().enumerate() {
            ctx.memory.write::<u16>(R + 88 + i as u32 * 2, *v);
        }
        crate::kernel32::init_state(0, R..R + 88 + block.len() as u32 * 2);

        assert_eq!(LoadStringW(ctx, 0, 1, Ptr::new(0), 0), 0);
        assert_eq!(LoadStringW(ctx, 0, 1, Ptr::new(0), 128), 0);
        let buf = STR + 0x600;
        assert_eq!(LoadStringA(ctx, 0, 1, buf, 16), 3);
        assert_eq!(ctx.memory.read::<[u8; 4]>(buf), *b"abc\0");
        for id in [0x8000_0001, 0xffff_0001] {
            ctx.memory.write::<u32>(buf, 0);
            assert_eq!(LoadStringA(ctx, 0, id, buf, 16), 3, "{id:#x}");
            assert_eq!(ctx.memory.read::<[u8; 4]>(buf), *b"abc\0");
        }
        assert_eq!(LoadStringA(ctx, 0, 0, buf, 0), -1);
        let wbuf = STR + 0x700;
        assert_eq!(LoadStringW(ctx, 0, 0xffff_0001, Ptr::new(wbuf), 16), 3);
        assert_eq!(
            ctx.memory.read::<[u16; 4]>(wbuf),
            [b'a' as u16, b'b' as u16, b'c' as u16, 0]
        );
    });
}

/// Wine: dlls/user32/tests/win.c test_gettext (its first checks; a STATIC window's procedure is
/// DefWindowProc's, as the test's MainWindowClass passes them on): CreateWindowEx's name is
/// the text (WM_NCCREATE); GetWindowTextA sends one WM_GETTEXT; the desktop's text is empty
/// (0, buffer emptied), and a count of 0 leaves the buffer alone. WM_GETTEXT copies at most
/// count - 1 characters (dlls/win32u/defwnd.c); WM_SETTEXT changes it; GetWindowTextLength is
/// WM_GETTEXTLENGTH (dlls/user32/win.c; wtrace: a STATIC titled "wtrace" is 6, issue 555).
#[test]
fn window_text() {
    in_own_process(concat!(module_path!(), "::window_text"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        let mk = |ctx: &mut Context, class: &str, name: &str| {
            let class = cstr(ctx, STR + 0x500, class);
            let name = cstr(ctx, STR + 0x580, name);
            CreateWindowExA(
                ctx,
                0,
                Ptr::new(class),
                Ptr::new(name),
                WS_POPUP,
                0,
                0,
                CW::from_abi(0),
                CW::from_abi(0),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            )
        };
        let h = mk(ctx, "static", "caption");
        assert!(!h.is_null());
        let buf = STR + 0x600;
        ctx.memory.write::<[u8; 32]>(buf, [0; 32]);
        assert_eq!(GetWindowTextA(ctx, h, buf, 32), 7);
        assert_eq!(ctx.memory.read::<[u8; 8]>(buf), *b"caption\0");
        assert_eq!(GetWindowTextLengthA(ctx, h), 7);
        assert_eq!(GetWindowTextLengthW(ctx, h), 7);

        let desktop = GetDesktopWindow(ctx);
        cstr(ctx, buf, "a");
        assert_eq!(GetWindowTextA(ctx, desktop, buf, 32), 0);
        assert_eq!(ctx.memory.read::<u8>(buf), 0);
        cstr(ctx, buf, "blah");
        assert_eq!(GetWindowTextA(ctx, desktop, buf, 0), 0);
        assert_eq!(ctx.memory.read::<[u8; 5]>(buf), *b"blah\0");
        ctx.memory.write::<u16>(buf, 0xcc);
        assert_eq!(GetWindowTextW(ctx, desktop, buf, 0), 0);
        assert_eq!(ctx.memory.read::<u16>(buf), 0xcc);

        // count - 1 characters and a NUL.
        ctx.memory.write::<[u8; 8]>(buf, [0xcc; 8]);
        assert_eq!(GetWindowTextA(ctx, h, buf, 4), 3);
        assert_eq!(ctx.memory.read::<[u8; 5]>(buf), *b"cap\0\xcc");

        let w = STR + 0x680;
        for (i, c) in "wtrace\0".encode_utf16().enumerate() {
            ctx.memory.write::<u16>(w + i as u32 * 2, c);
        }
        assert!(SetWindowTextW(ctx, h, Ptr::new(w)));
        assert_eq!(GetWindowTextLengthA(ctx, h), 6);
        let wbuf = STR + 0x700;
        assert_eq!(GetWindowTextW(ctx, h, wbuf, 16), 6);
        assert_eq!(
            ctx.memory.read::<[u16; 7]>(wbuf),
            [0x77, 0x74, 0x72, 0x61, 0x63, 0x65, 0]
        );

        // A program procedure (A, as the A function's) gets the WM_GETTEXT, once.
        register(ctx, "WineGetText", 0);
        let mine = mk(ctx, "WineGetText", "caption");
        calls.borrow_mut().clear();
        GetWindowTextA(ctx, mine, buf, 32);
        let gets: Vec<_> = calls
            .borrow()
            .iter()
            .filter(|c| c[1] == 0x000d)
            .copied()
            .collect();
        assert_eq!(gets, [[mine.to_raw(), 0x000d, 32, buf]]);

        // Not a window: 0, ERROR_INVALID_WINDOW_HANDLE.
        set_last_error(DEADBEEF);
        assert_eq!(GetWindowTextLengthA(ctx, HWND::from_raw(DEADBEEF)), 0);
        assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);

        // is_broadcast (win.c:96-100): HWND_BROADCAST and HWND_TOPMOST (-1) are FALSE,
        // ERROR_INVALID_PARAMETER; the desktop's WM_SETTEXT is sent: TRUE (win.c:1122-1135).
        let t = cstr(ctx, STR + 0x780, "x");
        for bad in [0xffff, u32::MAX] {
            set_last_error(DEADBEEF);
            assert!(!SetWindowTextA(ctx, HWND::from_raw(bad), Ptr::new(t)));
            assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
        }
        assert!(SetWindowTextA(ctx, desktop, Ptr::new(t)));

        // An IS_INTRESOURCE text: WM_SETTEXT FALSE, the text unchanged (defwnd.c:296).
        assert_eq!(SendMessageA(ctx, h, 0x000c, 0, 0x7f00), 0);
        assert_eq!(GetWindowTextLengthA(ctx, h), 6);

        // An A name is cp1252, as towstr: 0x80 is U+20AC, in the CreateWindowExA title too.
        // (cstr writes UTF-8: the byte itself here.)
        let name = STR + 0x7c0;
        ctx.memory.write::<[u8; 2]>(name, [0x80, 0]);
        let class = cstr(ctx, STR + 0x500, "static");
        let euro = CreateWindowExA(
            ctx,
            0,
            Ptr::new(class),
            Ptr::new(name),
            WS_POPUP,
            0,
            0,
            CW::from_abi(0),
            CW::from_abi(0),
            HWND::null(),
            0,
            0x40_0000,
            Ptr::new(0),
        );
        assert_eq!(GetWindowTextW(ctx, euro, wbuf, 16), 1);
        assert_eq!(ctx.memory.read::<[u16; 2]>(wbuf), [0x20ac, 0]);
        assert!(SetWindowTextA(ctx, euro, Ptr::new(t)));
        assert!(SetWindowTextA(ctx, euro, Ptr::new(name)));
        assert_eq!(GetWindowTextW(ctx, euro, wbuf, 16), 1);
        assert_eq!(ctx.memory.read::<[u16; 2]>(wbuf), [0x20ac, 0]);
    });
}

/// Wine: dlls/win32u/palette.c NtGdiSetSystemPaletteUse: a DC without RC_PALETTE (the
/// true-color screen's: dlls/win32u/driver.c nulldrv RASTERCAPS) is SYSPAL_ERROR (0) and the use
/// is unchanged (issue 556; wtrace: Wine on winex11 returned 0); NtGdiGetSystemPaletteUse is the
/// stored use, SYSPAL_STATIC.
#[test]
fn system_palette_use() {
    in_own_process(concat!(module_path!(), "::system_palette_use"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let hdc = GetDC(ctx, HWND::null());
        assert!(!hdc.is_null());
        assert_eq!(crate::gdi32::SetSystemPaletteUse(ctx, hdc, 1), 0);
        assert_eq!(crate::gdi32::SetSystemPaletteUse(ctx, hdc, 2), 0);
        assert_eq!(crate::gdi32::GetSystemPaletteUse(ctx, hdc), 1);
        ReleaseDC(ctx, HWND::null(), hdc);
    });
}

// provenance: wine-data dlls/user32/tests/win.c test_GetMessagePos
/// Wine: dlls/user32/tests/win.c test_GetMessagePos (its posted-message checks): the position
/// is the cursor's when the message taken was posted: unchanged by SetCursorPos or
/// SendMessage, updated by GetMessage. GetMessageTime is that message's time (input.c:2541-2560:
/// no later than GetTickCount, unchanged until a message is taken).
#[test]
fn get_message_pos() {
    in_own_process(concat!(module_path!(), "::get_message_pos"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        register(ctx, "WineMsgPos", 0);
        let hwnd = create(ctx, "WineMsgPos", WS_POPUP, [100, 100, 100, 100], 0, 0);
        let h = HWND::from_raw(hwnd);
        drain(ctx);
        const WM_APP: u32 = 0x8000;
        let makelong = |x: u32, y: u32| x | y << 16;
        let get = |ctx: &mut Context| {
            assert!(GetMessageA(ctx, Ptr::new(MSGP), h, 0, 0) > 0);
            read_msg(ctx)[1]
        };

        assert!(SetCursorPos(ctx, 120, 140));
        assert!(PostMessageA(ctx, h, WM_APP, 0, 0));
        assert_eq!(get(ctx), WM_APP);
        assert_eq!(GetMessagePos(ctx), makelong(120, 140));
        assert!(SetCursorPos(ctx, 340, 320));
        assert_eq!(GetMessagePos(ctx), makelong(120, 140));
        SendMessageA(ctx, h, WM_APP, 0, 0);
        assert_eq!(GetMessagePos(ctx), makelong(120, 140));

        assert!(PostMessageA(ctx, h, WM_APP, 0, 0));
        assert_eq!(get(ctx), WM_APP);
        assert_eq!(GetMessagePos(ctx), makelong(340, 320));

        assert!(PostMessageA(ctx, h, WM_APP, 0, 0));
        assert!(SetCursorPos(ctx, 350, 330));
        assert_eq!(get(ctx), WM_APP);
        assert_eq!(GetMessagePos(ctx), makelong(340, 320));

        assert!(PostMessageA(ctx, h, WM_APP, 0, 0));
        assert!(SetCursorPos(ctx, 320, 340));
        assert!(PostMessageA(ctx, h, WM_APP + 1, 0, 0));
        assert_eq!(GetMessagePos(ctx), makelong(340, 320));
        assert_eq!(get(ctx), WM_APP);
        assert_eq!(GetMessagePos(ctx), makelong(350, 330));
        let t1 = GetMessageTime(ctx);
        assert!(t1 <= crate::kernel32::GetTickCount(ctx));
        assert_eq!(get(ctx), WM_APP + 1);
        assert_eq!(GetMessagePos(ctx), makelong(320, 340));
        assert_eq!(read_msg_time(ctx), GetMessageTime(ctx));
    });
}

fn read_msg_time(ctx: &Context) -> u32 {
    let m: [u32; 7] = ctx.memory.read(MSGP);
    m[4]
}

// provenance: wine-informed dlls/user32/uitools.c UnionRect
/// UnionRect and CopyRect. Wine: dlls/user32/uitools.c UnionRect (no destination: FALSE; both
/// empty: the destination emptied, FALSE; one empty: the other; else the bounding box) and
/// CopyRect (FALSE for a NULL one).
#[test]
fn union_and_copy_rect() {
    // kernel32's state and process heap are process-wide: alone in a process (issue 2678).
    crate::test_util::in_own_process(
        concat!(module_path!(), "::union_and_copy_rect"),
        union_and_copy_rect_body,
    );
}

fn union_and_copy_rect_body() {
    let mut ctx = context();
    let ctx = &mut ctx;
    let (d, a, b) = (STR, STR + 0x10, STR + 0x20);
    ctx.memory.write::<[i32; 4]>(a, [0, 0, 10, 10]);
    ctx.memory.write::<[i32; 4]>(b, [5, -5, 20, 8]);
    assert!(UnionRect(ctx, Ptr::new(d), Ptr::new(a), Ptr::new(b)));
    assert_eq!(ctx.memory.read::<[i32; 4]>(d), [0, -5, 20, 10]);
    ctx.memory.write::<[i32; 4]>(b, [3, 3, 3, 9]); // empty
    assert!(UnionRect(ctx, Ptr::new(d), Ptr::new(a), Ptr::new(b)));
    assert_eq!(ctx.memory.read::<[i32; 4]>(d), [0, 0, 10, 10]);
    assert!(UnionRect(ctx, Ptr::new(d), Ptr::new(0), Ptr::new(a)));
    assert_eq!(ctx.memory.read::<[i32; 4]>(d), [0, 0, 10, 10]);
    ctx.memory.write::<[i32; 4]>(d, [1, 2, 3, 4]);
    assert!(!UnionRect(ctx, Ptr::new(d), Ptr::new(b), Ptr::new(0)));
    assert_eq!(ctx.memory.read::<[i32; 4]>(d), [0; 4]);
    assert!(!UnionRect(ctx, Ptr::new(0), Ptr::new(a), Ptr::new(b)));

    assert!(CopyRect(ctx, Ptr::new(d), Ptr::new(a)));
    assert_eq!(ctx.memory.read::<[i32; 4]>(d), [0, 0, 10, 10]);
    assert!(!CopyRect(ctx, Ptr::new(d), Ptr::new(0)));
    assert!(!CopyRect(ctx, Ptr::new(0), Ptr::new(a)));
}

// provenance: wine-informed dlls/user32/win.c IsZoomed
/// IsZoomed is WS_MAXIMIZE in the style (Wine: dlls/user32/win.c IsZoomed); BringWindowToTop is
/// SetWindowPos(HWND_TOP, SWP_NOMOVE | SWP_NOSIZE) (win.c): TRUE, the window unmoved; a handle
/// that isn't a window: FALSE.
#[test]
fn is_zoomed_bring_to_top() {
    in_own_process(concat!(module_path!(), "::is_zoomed_bring_to_top"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        register(ctx, "WineZoomed", 0);
        let hwnd = create(ctx, "WineZoomed", WS_POPUP, [10, 20, 30, 40], 0, 0);
        let h = HWND::from_raw(hwnd);
        assert!(!IsZoomed(ctx, h));
        let style = GetWindowLongA(ctx, h, -16);
        SetWindowLongA(ctx, h, -16, style | 0x0100_0000);
        assert!(IsZoomed(ctx, h));
        assert!(!IsZoomed(ctx, HWND::from_raw(DEADBEEF)));

        assert!(BringWindowToTop(ctx, h));
        assert!(GetWindowRect(ctx, h, Ptr::new(PT)));
        assert_eq!(ctx.memory.read::<[i32; 4]>(PT), [10, 20, 40, 60]);
        assert!(!BringWindowToTop(ctx, HWND::from_raw(DEADBEEF)));
    });
}

// provenance: wine-data dlls/win32u/sysparams.c system_colors
/// GetSysColor and SetSysColors. Wine: dlls/win32u/sysparams.c get_sys_color (indices 0-30;
/// COLOR_MENUBAR, 30, is RGB(212, 208, 200) and COLOR_HOTLIGHT, 26, RGB(0, 0, 200) by default;
/// 31 and -1: 0) and NtUserSetSysColors (each index in range set, others skipped; an
/// IS_INTRESOURCE array: FALSE; WM_SYSCOLORCHANGE to the top-level windows).
#[test]
fn sys_colors() {
    in_own_process(concat!(module_path!(), "::sys_colors"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        register(ctx, "WineSysColor", 0);
        let hwnd = create(ctx, "WineSysColor", WS_POPUP, [0, 0, 10, 10], 0, 0);
        assert_eq!(GetSysColor(ctx, 30), 0x00c8_d0d4);
        assert_eq!(GetSysColor(ctx, 26), 0x00c8_0000);
        assert_eq!(GetSysColor(ctx, 31), 0);
        assert_eq!(GetSysColor(ctx, -1), 0);

        let (ix, rgb) = (STR, STR + 0x40);
        ctx.memory.write::<[i32; 3]>(ix, [5, 40, 30]);
        ctx.memory
            .write::<[u32; 3]>(rgb, [0x123456, 0xabcdef, 0x010203]);
        calls.borrow_mut().clear();
        assert!(SetSysColors(ctx, 3, ix, rgb));
        assert_eq!(GetSysColor(ctx, 5), 0x123456);
        assert_eq!(GetSysColor(ctx, 30), 0x010203);
        assert_eq!(GetSysColor(ctx, 40), 0);
        assert!(calls.borrow().iter().any(|c| c[..2] == [hwnd, 0x0015]));
        assert!(!SetSysColors(ctx, 1, 5, rgb));
        assert_eq!(GetSysColor(ctx, 5), 0x123456);
    });
}
