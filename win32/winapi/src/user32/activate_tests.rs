//! Activation and the foreground window (issue 1229), against Wine's conformance tests:
//! dlls/user32/tests/win.c test_SetActiveWindow and test_SetForegroundWindow (check_wnd_state's
//! active, foreground and focus windows), and the message order of dlls/user32/tests/msg.c
//! WmSWP_ShowOverlappedSeq (activation: WM_QUERYNEWPALETTE, WM_ACTIVATEAPP(1), WM_NCACTIVATE,
//! WM_ACTIVATE(1), WM_SETFOCUS) and the minimize sequence there (deactivation: WM_NCACTIVATE(0),
//! WM_ACTIVATE, WM_ACTIVATEAPP(0)). Another thread's window is made with the context's
//! thread_id set to that thread, as CreateWindowEx on it would.
//!
//! Each test runs in a process of its own (user32's state is the process's).

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    kernel32::{last_error, set_last_error},
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const WS_CHILD: u32 = 0x4000_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_OVERLAPPEDWINDOW: u32 = 0x00cf_0000;
const WM_NCCREATE: u32 = 0x0081;
const WM_ACTIVATE: u32 = 0x0006;
const WM_SETFOCUS: u32 = 0x0007;
const WM_KILLFOCUS: u32 = 0x0008;
const WM_ACTIVATEAPP: u32 = 0x001c;
const WM_NCACTIVATE: u32 = 0x0086;
const WM_QUERYNEWPALETTE: u32 = 0x030f;
const SWP_NOSIZE: u32 = 0x1;
const SWP_NOMOVE: u32 = 0x2;
const SWP_NOZORDER: u32 = 0x4;
const SWP_NOACTIVATE: u32 = 0x10;
const SWP_SHOWWINDOW: u32 = 0x40;
const SWP_HIDEWINDOW: u32 = 0x80;
const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;
const DEADBEEF: u32 = 0xdead_beef;
const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

type Calls = std::rc::Rc<std::cell::RefCell<Vec<[u32; 4]>>>;

/// The test window procedure: records the activation and focus messages.
fn wndproc(calls: &Calls) {
    let calls = calls.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            if matches!(
                a[1],
                WM_ACTIVATE
                    | WM_SETFOCUS
                    | WM_KILLFOCUS
                    | WM_ACTIVATEAPP
                    | WM_NCACTIVATE
                    | WM_QUERYNEWPALETTE
            ) {
                calls.borrow_mut().push([a[0], a[1], a[2], a[3]]);
            }
            ctx.cpu.regs.eax = (a[1] == WM_NCCREATE) as u32;
        }))
    });
}

fn cstr(ctx: &mut Context, at: u32, s: &str) -> u32 {
    crate::guest::write_bytes(&mut ctx.memory, at, s.as_bytes());
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
    at
}

fn register(ctx: &mut Context, name: &str) {
    let name = cstr(ctx, STR + 0x400, name);
    let wcx: [u32; 12] = [48, 0x3, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, name, 0];
    ctx.memory.write(WCX, wcx);
    RegisterClassExA(ctx, WCX);
}

fn create(ctx: &mut Context, style: u32, parent: u32) -> u32 {
    let class = cstr(ctx, STR + 0x500, "WineTestActivate");
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(class),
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
    )
    .to_raw()
}

/// win.c check_wnd_state: the active, foreground and focus windows.
#[track_caller]
fn check(ctx: &mut Context, active: u32, foreground: u32, focus: u32) {
    assert_eq!(GetActiveWindow(ctx).to_raw(), active, "active");
    assert_eq!(GetForegroundWindow(ctx).to_raw(), foreground, "foreground");
    assert_eq!(GetFocus(ctx).to_raw(), focus, "focus");
}

fn swp(ctx: &mut Context, hwnd: u32, flags: u32) {
    SetWindowPos(ctx, HWND::from_raw(hwnd), 0, 0, 0, 0, 0, flags);
}

/// Wine: dlls/user32/tests/win.c test_SetActiveWindow.
#[test]
fn set_active_window() {
    in_own_process(concat!(module_path!(), "::set_active_window"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        register(ctx, "WineTestActivate");
        let hwnd = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0);
        let h = HWND::from_raw(hwnd);
        check(ctx, hwnd, hwnd, hwnd);

        ShowWindow(ctx, h, 0); // SW_HIDE
        check(ctx, 0, 0, 0);
        ShowWindow(ctx, h, 5); // SW_SHOW
        check(ctx, hwnd, hwnd, hwnd);
        let still = SWP_NOZORDER | SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        swp(ctx, hwnd, still | SWP_HIDEWINDOW);
        check(ctx, hwnd, hwnd, hwnd);
        swp(ctx, hwnd, still | SWP_SHOWWINDOW);
        check(ctx, hwnd, hwnd, hwnd);
        ShowWindow(ctx, h, 0);
        check(ctx, 0, 0, 0);

        // An invisible window.
        SetActiveWindow(ctx, h);
        check(ctx, hwnd, hwnd, hwnd);
        ShowWindow(ctx, h, 5);
        check(ctx, hwnd, hwnd, hwnd);

        let hwnd2 = create(ctx, WS_POPUP | WS_VISIBLE, hwnd);
        check(ctx, hwnd2, hwnd2, hwnd2);
        SetActiveWindow(ctx, h);
        check(ctx, hwnd, hwnd, hwnd);
        DestroyWindow(ctx, HWND::from_raw(hwnd2));
        check(ctx, hwnd, hwnd, hwnd);

        let hwnd2 = create(ctx, WS_POPUP | WS_VISIBLE, hwnd);
        check(ctx, hwnd2, hwnd2, hwnd2);
        swp(ctx, hwnd2, still | SWP_HIDEWINDOW);
        check(ctx, hwnd2, hwnd2, hwnd2);
        DestroyWindow(ctx, HWND::from_raw(hwnd2));
        check(ctx, hwnd, hwnd, hwnd);

        // The desktop: NULL, the last error untouched (Windows; Wine's todo).
        set_last_error(DEADBEEF);
        assert!(SetActiveWindow(ctx, HWND::from_raw(DESKTOP_HWND)).is_null());
        assert_eq!(last_error(), DEADBEEF);
        check(ctx, hwnd, hwnd, hwnd);

        // A child: the active window stays and is returned.
        let child = create(ctx, WS_CHILD, hwnd);
        check(ctx, hwnd, hwnd, hwnd);
        assert_eq!(SetActiveWindow(ctx, HWND::from_raw(child)), h);
        check(ctx, hwnd, hwnd, hwnd);

        // Not a window: NULL, ERROR_INVALID_WINDOW_HANDLE.
        set_last_error(DEADBEEF);
        assert!(SetActiveWindow(ctx, HWND::from_raw(0x5678)).is_null());
        assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);
    });
}

/// Wine: dlls/user32/tests/win.c test_SetForegroundWindow (its single-thread part).
#[test]
fn set_foreground_window() {
    in_own_process(concat!(module_path!(), "::set_foreground_window"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        register(ctx, "WineTestActivate");
        let hwnd = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0);
        let h = HWND::from_raw(hwnd);
        ShowWindow(ctx, h, 0);
        check(ctx, 0, 0, 0);
        ShowWindow(ctx, h, 5);
        check(ctx, hwnd, hwnd, hwnd);
        assert!(SetForegroundWindow(ctx, h));
        check(ctx, hwnd, hwnd, hwnd);

        set_last_error(DEADBEEF);
        assert!(!SetForegroundWindow(ctx, HWND::null()));
        assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);
        check(ctx, hwnd, hwnd, hwnd);

        let still = SWP_NOZORDER | SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
        swp(ctx, hwnd, still | SWP_HIDEWINDOW);
        check(ctx, hwnd, hwnd, hwnd);
        swp(ctx, hwnd, still | SWP_SHOWWINDOW);
        check(ctx, hwnd, hwnd, hwnd);

        assert_eq!(GetForegroundWindow(ctx), h);
        assert!(SetForegroundWindow(ctx, HWND::from_raw(DESKTOP_HWND)));
        assert_ne!(GetForegroundWindow(ctx), h);

        ShowWindow(ctx, h, 0);
        check(ctx, 0, 0, 0);
        // An invisible window.
        assert!(SetForegroundWindow(ctx, h));
        check(ctx, hwnd, hwnd, hwnd);
        ShowWindow(ctx, h, 5);
        check(ctx, hwnd, hwnd, hwnd);

        let hwnd2 = create(ctx, WS_POPUP | WS_VISIBLE, hwnd);
        check(ctx, hwnd2, hwnd2, hwnd2);
        DestroyWindow(ctx, HWND::from_raw(hwnd2));
        check(ctx, hwnd, hwnd, hwnd);
    });
}

/// The messages of an activation and a deactivation within the thread, in Windows' order
/// (msg.c WmSWP_ShowOverlappedSeq; Wine: dlls/win32u/input.c set_active_window): the old
/// active window gets WM_NCACTIVATE(FALSE, new) and WM_ACTIVATE(WA_INACTIVE, new); the new one
/// WM_QUERYNEWPALETTE, WM_NCACTIVATE(TRUE, old), WM_ACTIVATE(WA_ACTIVE, old), then the focus.
/// WM_ACTIVATEAPP only when the activation moves between threads (none here).
#[test]
fn activation_messages() {
    in_own_process(concat!(module_path!(), "::activation_messages"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        register(ctx, "WineTestActivate");
        let a = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0);
        let b = create(ctx, WS_OVERLAPPEDWINDOW, 0);
        check(ctx, a, a, a);
        calls.borrow_mut().clear();
        assert_eq!(SetActiveWindow(ctx, HWND::from_raw(b)).to_raw(), a);
        assert_eq!(
            calls.borrow().as_slice(),
            [
                [a, WM_NCACTIVATE, 0, b],
                [a, WM_ACTIVATE, 0, b],
                [b, WM_QUERYNEWPALETTE, 0, 0],
                [b, WM_NCACTIVATE, 1, a],
                [b, WM_ACTIVATE, 1, a],
                [a, WM_KILLFOCUS, b, 0],
                [b, WM_SETFOCUS, a, 0],
            ]
        );
        check(ctx, b, b, b);

        // Deactivated (the desktop made the foreground window): the thread loses the
        // activation, so its top-level windows get WM_ACTIVATEAPP(FALSE).
        calls.borrow_mut().clear();
        assert!(SetForegroundWindow(ctx, HWND::from_raw(DESKTOP_HWND)));
        let got = calls.borrow().clone();
        assert_eq!(got[0], [b, WM_NCACTIVATE, 0, 0]);
        assert_eq!(got[1], [b, WM_ACTIVATE, 0, 0]);
        let apps: Vec<u32> = got
            .iter()
            .filter(|m| m[1] == WM_ACTIVATEAPP)
            .map(|m| {
                assert_eq!(m[2], 0, "WM_ACTIVATEAPP(FALSE)");
                m[0]
            })
            .collect();
        assert_eq!(
            apps.len(),
            2,
            "each top-level window, shown or not: {apps:x?}"
        );
        assert!(apps.contains(&a) && apps.contains(&b));
        assert_eq!(got.last(), Some(&[b, WM_KILLFOCUS, 0, 0]));
        check(ctx, 0, 0, 0);

        // Activated again: WM_ACTIVATEAPP(TRUE) to each, before WM_NCACTIVATE.
        calls.borrow_mut().clear();
        assert!(SetForegroundWindow(ctx, HWND::from_raw(b)));
        let got = calls.borrow().clone();
        let first_nc = got.iter().position(|m| m[1] == WM_NCACTIVATE).unwrap();
        let apps: Vec<_> = got[..first_nc]
            .iter()
            .filter(|m| m[1] == WM_ACTIVATEAPP)
            .collect();
        assert_eq!(apps.len(), 2);
        assert!(apps.iter().all(|m| m[2] == 1));
        assert_eq!(got[first_nc], [b, WM_NCACTIVATE, 1, 0]);
        check(ctx, b, b, b);
    });
}

/// Another thread's window (ddraw's tests make the foreground window on a thread of their own,
/// ddraw1.c create_foreground_window): shown, it is the foreground window and this thread has
/// no active window; this thread taking the foreground back gets WM_ACTIVATEAPP(TRUE), and
/// giving it to that window WM_NCACTIVATE(FALSE), WM_ACTIVATE(WA_INACTIVE),
/// WM_ACTIVATEAPP(FALSE, that thread) and WM_KILLFOCUS (Wine: set_foreground_window's
/// set_active_window(0, new thread)).
#[test]
fn other_thread_foreground() {
    in_own_process(concat!(module_path!(), "::other_thread_foreground"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        register(ctx, "WineTestActivate");
        let main = ctx.thread_id;
        let w = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0);
        check(ctx, w, w, w);

        ctx.thread_id = main + 7;
        let fg = create(ctx, WS_POPUP | WS_VISIBLE, 0);
        assert_eq!(GetForegroundWindow(ctx).to_raw(), fg, "ddraw1.c:135");
        assert_eq!(GetActiveWindow(ctx).to_raw(), fg);
        ctx.thread_id = main;
        assert!(
            GetActiveWindow(ctx).is_null(),
            "this thread lost the activation"
        );
        assert_eq!(GetForegroundWindow(ctx).to_raw(), fg);

        calls.borrow_mut().clear();
        assert!(SetForegroundWindow(ctx, HWND::from_raw(w)));
        let got = calls.borrow().clone();
        assert!(got.contains(&[w, WM_ACTIVATEAPP, 1, 0]), "{got:x?}");
        assert!(got.contains(&[w, WM_ACTIVATE, 1, 0]), "{got:x?}");
        assert_eq!(GetForegroundWindow(ctx).to_raw(), w);
        assert_eq!(GetActiveWindow(ctx).to_raw(), w);

        calls.borrow_mut().clear();
        assert!(SetForegroundWindow(ctx, HWND::from_raw(fg)));
        let got: Vec<_> = calls
            .borrow()
            .iter()
            .filter(|m| m[0] == w)
            .copied()
            .collect();
        assert_eq!(
            got,
            [
                [w, WM_NCACTIVATE, 0, 0],
                [w, WM_ACTIVATE, 0, 0],
                [w, WM_ACTIVATEAPP, 0, main + 7],
                [w, WM_KILLFOCUS, 0, 0],
            ]
        );
        assert_eq!(GetForegroundWindow(ctx).to_raw(), fg);
        assert!(GetActiveWindow(ctx).is_null());
    });
}
