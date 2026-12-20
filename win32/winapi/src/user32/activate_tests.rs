//! Activation and the foreground window (issue 1229), against Wine's conformance tests:
//! dlls/user32/tests/win.c test_SetActiveWindow and test_SetForegroundWindow (check_wnd_state's
//! active, foreground and focus windows), and the message order of dlls/user32/tests/msg.c
//! WmSWP_ShowOverlappedSeq (activation: WM_QUERYNEWPALETTE, WM_ACTIVATEAPP(1), WM_NCACTIVATE,
//! WM_ACTIVATE(1), WM_SETFOCUS) and the minimize sequence there (deactivation: WM_NCACTIVATE(0),
//! WM_ACTIVATE, WM_ACTIVATEAPP(0)). Another thread's window is made on a second host thread
//! that pumps, since activation sends to the other thread's windows (issue 2213).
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
            if a[1] == WM_NCACTIVATE && a[2] == 0 {
                let shown = IsWindowVisible(ctx, HWND::from_raw(a[0]));
                DEACTIVATED_SHOWN.with(|d| d.borrow_mut().push((a[0], shown)));
            }
            ctx.cpu.regs.eax = (a[1] == WM_NCCREATE) as u32;
            if a[1] == WM_CREATE && REFUSE_CREATE.with(|r| r.get()) {
                // WM_CREATE activates the window, then refuses its creation.
                SetActiveWindow(ctx, HWND::from_raw(a[0]));
                ctx.cpu.regs.eax = u32::MAX;
            }
        }))
    });
}

thread_local! {
    /// Each WM_NCACTIVATE(FALSE): the window, and whether it was visible then.
    static DEACTIVATED_SHOWN: std::cell::RefCell<Vec<(u32, bool)>> = Default::default();
    /// WM_CREATE activates the window and answers -1.
    static REFUSE_CREATE: std::cell::Cell<bool> = Default::default();
}

const WM_CREATE: u32 = 0x0001;
const WM_SHOWWINDOW: u32 = 0x0018;
const PM_REMOVE: u32 = 1;
const MSGP: u32 = 0x1_0800;
const WS_CHILD_POPUP_OWNED: u32 = WS_POPUP | WS_VISIBLE;

/// Every posted message taken: (hwnd, message) of the activation ones.
fn posted(ctx: &mut Context) -> Vec<[u32; 2]> {
    let mut out = vec![];
    for _ in 0..100 {
        if !PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE) {
            break;
        }
        let m: [u32; 2] = ctx.memory.read(MSGP);
        if matches!(
            m[1],
            WM_ACTIVATEAPP | WM_ACTIVATE | WM_SETFOCUS | WM_SHOWWINDOW
        ) {
            out.push(m);
        }
    }
    out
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
        use super::tests_sendmessage::{join, spawn, wait_for, watchdog};
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicU32, Ordering},
        };
        watchdog(120);
        crate::gil::first_thread();
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        register(ctx, "WineTestActivate");
        let main = ctx.thread_id;
        // (Thread main + 7 exists, as if CreateThread had made it.)
        crate::kernel32::lock().next_thread_id = main + 8;
        let w = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0);
        check(ctx, w, w, w);

        // The other thread, a real one: its window's activation sends this thread's window
        // WM_ACTIVATEAPP (Wine: win32u/input.c set_active_window sends it), which runs here
        // while this thread pumps. It pumps too until the test ends.
        let fg_made = Arc::new(AtomicU32::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicBool::new(false));
        let (made, st) = (fg_made.clone(), stop.clone());
        let t = spawn(main + 7, &done, move |ctx| {
            wndproc(&Calls::default());
            let fg = create(ctx, WS_POPUP | WS_VISIBLE, 0);
            assert_eq!(GetForegroundWindow(ctx).to_raw(), fg, "ddraw1.c:135");
            assert_eq!(GetActiveWindow(ctx).to_raw(), fg);
            made.store(fg, Ordering::SeqCst);
            while !st.load(Ordering::SeqCst) {
                PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, 0);
                crate::kernel32::Sleep(ctx, 5);
            }
        });
        let mut fg = 0;
        for _ in 0..4000 {
            PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, 0);
            fg = fg_made.load(Ordering::SeqCst);
            if fg != 0 || done.load(Ordering::SeqCst) {
                break;
            }
            crate::kernel32::Sleep(ctx, 5);
        }
        assert_ne!(fg, 0, "the other thread made no window");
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
        stop.store(true, Ordering::SeqCst);
        wait_for(ctx, &done);
        join(t);
    });
}

/// Review round 1 (a): ShowWindow of a shown window that isn't minimized or maximized with
/// SW_SHOWNORMAL, SW_RESTORE or SW_SHOWDEFAULT, and an unknown command, do nothing (Wine:
/// dlls/win32u/window.c show_window `goto done`): an active modeless window stays active.
#[test]
fn show_shown_window_keeps_activation() {
    in_own_process(
        concat!(module_path!(), "::show_shown_window_keeps_activation"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            register(ctx, "WineTestActivate");
            let main = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0);
            let dlg = create(ctx, WS_CHILD_POPUP_OWNED, main);
            check(ctx, dlg, dlg, dlg);
            for cmd in [1, 9, 10, 5, 12, 99] {
                ShowWindow(ctx, HWND::from_raw(main), cmd);
                check(ctx, dlg, dlg, dlg);
            }
            // SW_SHOWMAXIMIZED of one not maximized yet activates it.
            ShowWindow(ctx, HWND::from_raw(main), 3);
            assert_eq!(GetActiveWindow(ctx).to_raw(), main);
        },
    );
}

/// Review round 1 (b): SW_HIDE hides the window first, then activates another (Wine:
/// show_window: set_window_pos(SWP_HIDEWINDOW), then activate_other_window): the window is
/// already invisible when it is deactivated; the focus goes to the parent (none here).
#[test]
fn hide_then_activate_other() {
    in_own_process(
        concat!(module_path!(), "::hide_then_activate_other"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            register(ctx, "WineTestActivate");
            let main = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0);
            let pop = create(ctx, WS_CHILD_POPUP_OWNED, main);
            check(ctx, pop, pop, pop);
            DEACTIVATED_SHOWN.with(|d| d.borrow_mut().clear());
            ShowWindow(ctx, HWND::from_raw(pop), 0);
            let d = DEACTIVATED_SHOWN.with(|d| d.borrow().clone());
            assert_eq!(d, [(pop, false)], "hidden before it is deactivated");
            check(ctx, main, main, main);
        },
    );
}

/// Review round 1 (c): a child window can't be the foreground one (Wine: server/window.c
/// make_window_foreground refuses is_child): FALSE, ERROR_INVALID_WINDOW_HANDLE, unchanged.
#[test]
fn foreground_child_refused() {
    in_own_process(
        concat!(module_path!(), "::foreground_child_refused"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            register(ctx, "WineTestActivate");
            let main = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0);
            let child = create(ctx, WS_CHILD | WS_VISIBLE, main);
            check(ctx, main, main, main);
            set_last_error(DEADBEEF);
            assert!(!SetForegroundWindow(ctx, HWND::from_raw(child)));
            assert_eq!(last_error(), ERROR_INVALID_WINDOW_HANDLE);
            check(ctx, main, main, main);
        },
    );
}

/// Review round 1 (d) and (e): ShowWindow activating the host window still sends the old
/// active window its WM_NCACTIVATE(FALSE)/WM_ACTIVATE(WA_INACTIVE) and the old focus its
/// WM_KILLFOCUS; only the host's own activation messages are posted instead of sent, once, by
/// the call that activated it (none for SW_HIDE or a show that doesn't activate).
/// SetWindowPos activating the host sends them (it posts nothing).
#[test]
fn host_show_activation() {
    in_own_process(concat!(module_path!(), "::host_show_activation"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        register(ctx, "WineTestActivate");
        // (The host window: the first top-level one, shown.)
        let host = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0);
        let other = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0);
        check(ctx, other, other, other);
        posted(ctx);
        calls.borrow_mut().clear();
        ShowWindow(ctx, HWND::from_raw(host), 3); // SW_SHOWMAXIMIZED: activates
        check(ctx, host, host, host);
        let got = calls.borrow().clone();
        assert!(got.contains(&[other, WM_NCACTIVATE, 0, host]), "{got:x?}");
        assert!(got.contains(&[other, WM_ACTIVATE, 0, host]), "{got:x?}");
        assert!(got.contains(&[other, WM_KILLFOCUS, host, 0]), "{got:x?}");
        assert!(
            got.iter().all(|m| m[0] != host),
            "the host's are posted: {got:x?}"
        );
        let p = posted(ctx);
        for m in [WM_ACTIVATEAPP, WM_ACTIVATE, WM_SETFOCUS] {
            assert_eq!(p.iter().filter(|x| **x == [host, m]).count(), 1, "{p:x?}");
        }
        // Already active: nothing posted again; SW_HIDE posts no activation.
        ShowWindow(ctx, HWND::from_raw(host), 1);
        ShowWindow(ctx, HWND::from_raw(host), 0);
        let p = posted(ctx);
        assert!(
            p.iter()
                .all(|m| m[1] != WM_ACTIVATE && m[1] != WM_ACTIVATEAPP),
            "{p:x?}"
        );
        // SetWindowPos (no SWP_NOACTIVATE) activating the hidden host: sent, not posted.
        check(ctx, other, other, other);
        calls.borrow_mut().clear();
        SetWindowPos(
            ctx,
            HWND::from_raw(host),
            0,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE,
        );
        let got = calls.borrow().clone();
        assert!(got.contains(&[host, WM_ACTIVATE, 1, other]), "{got:x?}");
        assert!(
            posted(ctx).iter().all(|m| m[1] != WM_ACTIVATE),
            "nothing posted"
        );
    });
}

/// Review round 1 (f): a window activated in WM_CREATE whose creation is refused is
/// destroyed: another window is activated, the dead handle isn't left active.
#[test]
fn refused_creation_leaves_activation() {
    in_own_process(
        concat!(module_path!(), "::refused_creation_leaves_activation"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            register(ctx, "WineTestActivate");
            let main = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0);
            check(ctx, main, main, main);
            REFUSE_CREATE.with(|r| r.set(true));
            let dead = create(ctx, WS_OVERLAPPEDWINDOW, 0);
            REFUSE_CREATE.with(|r| r.set(false));
            assert_eq!(dead, 0, "refused");
            check(ctx, main, main, main);
        },
    );
}

/// Review round 1 (g): the window activated after a destroyed one is never a window it owns
/// (Wine destroys owned windows before activate_other_window).
#[test]
fn activate_other_skips_owned() {
    in_own_process(
        concat!(module_path!(), "::activate_other_skips_owned"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            register(ctx, "WineTestActivate");
            let main = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0);
            let b = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE, 0);
            let owned = create(ctx, WS_CHILD_POPUP_OWNED, b);
            check(ctx, owned, owned, owned);
            SetActiveWindow(ctx, HWND::from_raw(b));
            check(ctx, b, b, b);
            // `owned` is the newest window, but b owns it.
            DestroyWindow(ctx, HWND::from_raw(b));
            assert_eq!(GetActiveWindow(ctx).to_raw(), main);
        },
    );
}
