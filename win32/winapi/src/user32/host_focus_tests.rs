//! The host's focus loss and return (issue 1626): host::Message::Deactivate and Activate reach
//! the program as Windows delivers another application taking the foreground and the user
//! switching back. Expected orders from Wine's conformance tests, which pass on Windows:
//! dlls/user32/tests/msg.c SetForegroundWindowSeq (the foreground leaves the window:
//! WM_NCACTIVATE(FALSE), WM_ACTIVATE(WA_INACTIVE), WM_ACTIVATEAPP(FALSE), WM_KILLFOCUS) and
//! WmSWP_ShowOverlappedSeq (the window activated: WM_QUERYNEWPALETTE, WM_ACTIVATEAPP(TRUE),
//! WM_NCACTIVATE, WM_ACTIVATE(WA_ACTIVE), WM_SETFOCUS). They are sent messages: none of them is
//! posted to the program's queue. The host's message enters as the host's input does (the
//! queue's poll), and is delivered at the program's next PeekMessage/GetMessage.
//!
//! Each test runs in a process of its own (user32's state is the process's).

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const WS_VISIBLE: u32 = 0x1000_0000;
const WS_OVERLAPPEDWINDOW: u32 = 0x00cf_0000;
const WM_NCCREATE: u32 = 0x0081;
const WM_ACTIVATE: u32 = 0x0006;
const WM_SETFOCUS: u32 = 0x0007;
const WM_KILLFOCUS: u32 = 0x0008;
const WM_ACTIVATEAPP: u32 = 0x001c;
const WM_NCACTIVATE: u32 = 0x0086;
const WM_QUERYNEWPALETTE: u32 = 0x030f;
const PM_REMOVE: u32 = 1;
const MSGP: u32 = 0x1_0800;
const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;

pub(super) fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

pub(super) type Calls = std::rc::Rc<std::cell::RefCell<Vec<[u32; 4]>>>;

/// The test window procedure: records the activation and focus messages it is sent.
pub(super) fn wndproc(calls: &Calls) {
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
            ctx.cpu.regs.eax = (a[1] == WM_NCCREATE || a[1] == WM_NCACTIVATE) as u32;
        }))
    });
}

fn cstr(ctx: &mut Context, at: u32, s: &str) -> u32 {
    crate::guest::write_bytes(&mut ctx.memory, at, s.as_bytes());
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
    at
}

/// A visible overlapped table window of a RegisterClassEx class (the class-windows path).
pub(super) fn table_window(ctx: &mut Context) -> u32 {
    let name = cstr(ctx, STR + 0x400, "WineTestHostFocus");
    let wcx: [u32; 12] = [48, 0x3, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, name, 0];
    ctx.memory.write(WCX, wcx);
    RegisterClassExA(ctx, WCX);
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(name),
        Ptr::new(0),
        WS_OVERLAPPEDWINDOW | WS_VISIBLE,
        0,
        0,
        CW::from_abi(100),
        CW::from_abi(100),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    )
    .to_raw()
}

/// The program's message loop goes round once: every queued message taken and dispatched.
/// Returns the activation and focus messages that came through the queue (posted ones).
pub(super) fn pump(ctx: &mut Context) -> Vec<[u32; 2]> {
    let mut out = vec![];
    for _ in 0..100 {
        if !PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE) {
            break;
        }
        let m: [u32; 2] = ctx.memory.read(MSGP);
        if matches!(
            m[1],
            WM_ACTIVATEAPP | WM_ACTIVATE | WM_SETFOCUS | WM_KILLFOCUS | WM_NCACTIVATE
        ) {
            out.push(m);
        }
        DispatchMessageA(ctx, Ptr::new(MSGP));
    }
    out
}

/// The host's focus loss and return reach a table window as Windows sends them, through the
/// program's PeekMessage; a second loss and an unpaired return change nothing.
#[test]
fn host_deactivate_activate_table_window() {
    in_own_process(
        concat!(module_path!(), "::host_deactivate_activate_table_window"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let w = table_window(ctx);
            pump(ctx);
            assert_eq!(GetActiveWindow(ctx).to_raw(), w);
            assert_eq!(GetFocus(ctx).to_raw(), w);

            // An activation with no loss before it: nothing (the window is the active one).
            calls.borrow_mut().clear();
            super::input::inject_host(host::Message::Activate);
            assert!(pump(ctx).is_empty(), "nothing posted");
            assert!(calls.borrow().is_empty(), "{:x?}", calls.borrow());

            calls.borrow_mut().clear();
            super::input::inject_host(host::Message::Deactivate);
            assert!(pump(ctx).is_empty(), "sent, not posted");
            let got = calls.borrow().clone();
            // msg.c SetForegroundWindowSeq. WM_ACTIVATEAPP's lParam: the thread taking the
            // activation, another process's (not one of the program's).
            assert_eq!(got.len(), 4, "{got:x?}");
            assert_eq!(got[0], [w, WM_NCACTIVATE, 0, 0]);
            assert_eq!(got[1], [w, WM_ACTIVATE, 0, 0]);
            assert_eq!(got[2][..3], [w, WM_ACTIVATEAPP, 0]);
            assert_ne!(got[2][3], 0);
            assert_ne!(got[2][3], ctx.thread_id);
            assert_eq!(got[3], [w, WM_KILLFOCUS, 0, 0]);
            assert!(GetActiveWindow(ctx).is_null());
            assert!(GetFocus(ctx).is_null());
            assert_ne!(GetForegroundWindow(ctx).to_raw(), w);

            // Lost again (a blur, then the page hidden): nothing more.
            calls.borrow_mut().clear();
            super::input::inject_host(host::Message::Deactivate);
            pump(ctx);
            assert!(calls.borrow().is_empty(), "{:x?}", calls.borrow());

            calls.borrow_mut().clear();
            super::input::inject_host(host::Message::Activate);
            assert!(pump(ctx).is_empty(), "sent, not posted");
            let got = calls.borrow().clone();
            // msg.c WmSWP_ShowOverlappedSeq's activation part.
            assert_eq!(
                got,
                [
                    [w, WM_QUERYNEWPALETTE, 0, 0],
                    [w, WM_ACTIVATEAPP, 1, 0],
                    [w, WM_NCACTIVATE, 1, 0],
                    [w, WM_ACTIVATE, 1, 0],
                    [w, WM_SETFOCUS, 0, 0],
                ],
                "{got:x?}"
            );
            assert_eq!(GetActiveWindow(ctx).to_raw(), w);
            assert_eq!(GetForegroundWindow(ctx).to_raw(), w);
            assert_eq!(GetFocus(ctx).to_raw(), w);
        },
    );
}

/// The legacy host window (RegisterClassA without THESEUS_CLASS_WINDOWS: no table window) gets
/// the same messages, from its class procedure.
#[test]
fn host_deactivate_activate_legacy_window() {
    in_own_process(
        concat!(module_path!(), "::host_deactivate_activate_legacy_window"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let wc: [u32; 10] = [0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, 0];
            ctx.memory.write(0x1_0900, wc);
            RegisterClassA(ctx, Ptr::new(0x1_0900));
            let w = create_host_window("t", 100, 100).to_raw();
            ShowWindow(ctx, HWND::from_raw(w), 5);
            pump(ctx);
            assert_eq!(GetActiveWindow(ctx).to_raw(), w);

            calls.borrow_mut().clear();
            super::input::inject_host(host::Message::Deactivate);
            assert!(pump(ctx).is_empty(), "sent, not posted");
            let got = calls.borrow().clone();
            assert_eq!(got.len(), 4, "{got:x?}");
            assert_eq!(got[0], [w, WM_NCACTIVATE, 0, 0]);
            assert_eq!(got[1], [w, WM_ACTIVATE, 0, 0]);
            assert_eq!(got[2][..3], [w, WM_ACTIVATEAPP, 0]);
            assert_eq!(got[3], [w, WM_KILLFOCUS, 0, 0]);
            assert!(GetActiveWindow(ctx).is_null());
            assert!(GetFocus(ctx).is_null());

            calls.borrow_mut().clear();
            super::input::inject_host(host::Message::Activate);
            assert!(pump(ctx).is_empty(), "sent, not posted");
            let got = calls.borrow().clone();
            assert_eq!(
                got,
                [
                    [w, WM_QUERYNEWPALETTE, 0, 0],
                    [w, WM_ACTIVATEAPP, 1, 0],
                    [w, WM_NCACTIVATE, 1, 0],
                    [w, WM_ACTIVATE, 1, 0],
                    [w, WM_SETFOCUS, 0, 0],
                ],
                "{got:x?}"
            );
            assert_eq!(GetActiveWindow(ctx).to_raw(), w);
            assert_eq!(GetFocus(ctx).to_raw(), w);
        },
    );
}

/// A program that waits in GetMessage hears the loss: the wait ends for it, and the next
/// message it gets is the one after (the sent messages aren't returned).
#[test]
fn host_deactivate_reaches_get_message() {
    in_own_process(
        concat!(module_path!(), "::host_deactivate_reaches_get_message"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let w = table_window(ctx);
            pump(ctx);
            calls.borrow_mut().clear();
            super::input::inject_host(host::Message::Deactivate);
            PostMessageA(ctx, HWND::from_raw(w), 0x0400, 7, 0); // WM_USER
            assert_eq!(GetMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0), 1);
            let m: [u32; 3] = ctx.memory.read(MSGP);
            assert_eq!(m, [w, 0x0400, 7]);
            assert_eq!(calls.borrow().len(), 4, "{:x?}", calls.borrow());
        },
    );
}

type Handler = std::rc::Rc<dyn Fn(&mut Context, [u32; 5])>;

thread_local! {
    static HANDLER: std::cell::RefCell<Option<Handler>> = const { std::cell::RefCell::new(None) };
}

/// Installs the trampoline to HANDLER as the test callback. test_util takes the callback out
/// while it runs, so a handler that pumps messages reinstalls it first: the messages sent
/// inside its own PeekMessage (nested, as Windows sends them) reach it too.
fn install_trampoline() {
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
            if let Some(h) = HANDLER.with(|h| h.borrow().clone()) {
                h(ctx, a);
            }
        }))
    });
}

fn record(calls: &Calls, a: [u32; 5]) {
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
}

/// Like wndproc, and on the message `on` (with wParam `wparam`) the procedure injects the host
/// focus change set in the returned cell and pumps the queue once, as a surface restore in a
/// WM_ACTIVATEAPP handler does. The injection is armed by setting the cell (after the window's
/// own activation at creation).
fn wndproc_pumping(
    calls: &Calls,
    on: u32,
    wparam: u32,
) -> std::rc::Rc<std::cell::Cell<Option<host::Message>>> {
    let calls = calls.clone();
    let armed = std::rc::Rc::new(std::cell::Cell::new(None));
    let inject = armed.clone();
    let h: Handler = std::rc::Rc::new(move |ctx: &mut Context, a| {
        record(&calls, a);
        if a[1] == on && a[2] == wparam {
            if let Some(m) = inject.take() {
                super::input::inject_host(m);
                install_trampoline();
                PeekMessageA(ctx, Ptr::new(MSGP + 0x40), HWND::null(), 0, 0, PM_REMOVE);
            }
        }
        ctx.cpu.regs.eax = (a[1] == WM_NCCREATE || a[1] == WM_NCACTIVATE) as u32;
    });
    HANDLER.with(|x| *x.borrow_mut() = Some(h));
    install_trampoline();
    armed
}

const LOSS_LEN: usize = 4;

fn assert_loss(got: &[[u32; 4]], w: u32) {
    assert_eq!(got.len(), LOSS_LEN, "{got:x?}");
    assert_eq!(got[0], [w, WM_NCACTIVATE, 0, 0]);
    assert_eq!(got[1], [w, WM_ACTIVATE, 0, 0]);
    assert_eq!(got[2][..3], [w, WM_ACTIVATEAPP, 0]);
    assert_eq!(got[3], [w, WM_KILLFOCUS, 0, 0]);
}

/// The return arrives while the loss is being delivered: WM_ACTIVATEAPP(FALSE)'s handler pumps
/// the queue. Windows delivers it there, nested (a sent message from another thread). Wine's
/// set_active_window order: the loss's WM_NCACTIVATE(FALSE), WM_ACTIVATE(WA_INACTIVE),
/// WM_ACTIVATEAPP(FALSE), and inside that the return's set_active_window(window):
/// WM_QUERYNEWPALETTE, WM_ACTIVATEAPP(TRUE), WM_NCACTIVATE(TRUE), WM_ACTIVATE(WA_ACTIVE), with
/// no WM_SETFOCUS (the focus never left the window: the focus window's root is the window).
/// The loss then leaves the focus alone (input.c set_active_window: "Do not change focus if the
/// window is no more active"): no WM_KILLFOCUS. The window ends active and focused.
#[test]
fn host_activate_during_deactivate_delivery() {
    in_own_process(
        concat!(module_path!(), "::host_activate_during_deactivate_delivery"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            let arm = wndproc_pumping(&calls, WM_ACTIVATEAPP, 0);
            let w = table_window(ctx);
            pump(ctx);
            arm.set(Some(host::Message::Activate));
            calls.borrow_mut().clear();
            super::input::inject_host(host::Message::Deactivate);
            assert!(pump(ctx).is_empty(), "sent, not posted");
            let got = calls.borrow().clone();
            assert_eq!(got.len(), 7, "{got:x?}");
            assert_eq!(got[..2], [[w, WM_NCACTIVATE, 0, 0], [w, WM_ACTIVATE, 0, 0]]);
            assert_eq!(got[2][..3], [w, WM_ACTIVATEAPP, 0]);
            assert_eq!(
                got[3..],
                [
                    [w, WM_QUERYNEWPALETTE, 0, 0],
                    [w, WM_ACTIVATEAPP, 1, 0],
                    [w, WM_NCACTIVATE, 1, 0],
                    [w, WM_ACTIVATE, 1, 0],
                ],
                "{got:x?}"
            );
            assert_eq!(GetActiveWindow(ctx).to_raw(), w);
            assert_eq!(GetFocus(ctx).to_raw(), w);
            assert_eq!(GetForegroundWindow(ctx).to_raw(), w);
            // A loss after that is a whole one again.
            calls.borrow_mut().clear();
            super::input::inject_host(host::Message::Deactivate);
            pump(ctx);
            assert_loss(&calls.borrow(), w);
        },
    );
}

/// The mirror: a loss arrives while the return is being delivered (WM_ACTIVATEAPP(TRUE)'s
/// handler pumps). It is delivered there, nested: the window's WM_NCACTIVATE(FALSE),
/// WM_ACTIVATE(WA_INACTIVE), WM_ACTIVATEAPP(FALSE) (no WM_KILLFOCUS: the focus left at the
/// first loss and hasn't come back). The return's set_active_window then goes on as Wine's
/// (dlls/win32u/input.c): WM_NCACTIVATE (FALSE: the window isn't the foreground one) and
/// WM_ACTIVATE(WA_ACTIVE) are still sent, but not the focus ("Do not change focus if the
/// window is no more active"): the window ends inactive, without the focus or the foreground.
#[test]
fn host_deactivate_during_activate_delivery() {
    in_own_process(
        concat!(module_path!(), "::host_deactivate_during_activate_delivery"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            let arm = wndproc_pumping(&calls, WM_ACTIVATEAPP, 1);
            let w = table_window(ctx);
            pump(ctx);
            super::input::inject_host(host::Message::Deactivate);
            pump(ctx);
            assert!(GetActiveWindow(ctx).is_null());
            arm.set(Some(host::Message::Deactivate));
            calls.borrow_mut().clear();
            super::input::inject_host(host::Message::Activate);
            assert!(pump(ctx).is_empty(), "sent, not posted");
            let got = calls.borrow().clone();
            assert_eq!(got.len(), 7, "{got:x?}");
            assert_eq!(
                got[..4],
                [
                    [w, WM_QUERYNEWPALETTE, 0, 0],
                    [w, WM_ACTIVATEAPP, 1, 0],
                    [w, WM_NCACTIVATE, 0, 0],
                    [w, WM_ACTIVATE, 0, 0],
                ],
                "{got:x?}"
            );
            assert_eq!(got[4][..3], [w, WM_ACTIVATEAPP, 0]);
            assert_eq!(got[5..], [[w, WM_NCACTIVATE, 0, 0], [w, WM_ACTIVATE, 1, 0]]);
            assert!(GetActiveWindow(ctx).is_null());
            assert!(GetFocus(ctx).is_null());
            assert_ne!(GetForegroundWindow(ctx).to_raw(), w);
            // The return after that is a whole one again.
            arm.set(None);
            calls.borrow_mut().clear();
            super::input::inject_host(host::Message::Activate);
            pump(ctx);
            assert_eq!(calls.borrow().len(), 5, "{:x?}", calls.borrow());
            assert_eq!(GetActiveWindow(ctx).to_raw(), w);
            assert_eq!(GetFocus(ctx).to_raw(), w);
        },
    );
}

/// An old game's pause loop: WM_ACTIVATEAPP(FALSE)'s handler pumps messages until its own
/// WM_ACTIVATEAPP(TRUE) handler says the program is active again. The user switches back while
/// it loops; Windows delivers the return inside the loop's PeekMessage, so the loop ends.
/// (Bounded: a regression fails instead of hanging.)
#[test]
fn host_pause_loop_waits_for_activate() {
    in_own_process(
        concat!(module_path!(), "::host_pause_loop_waits_for_activate"),
        || {
            const STEPS: u32 = 50;
            const RETURN_AT: u32 = 3;
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            let active = std::rc::Rc::new(std::cell::Cell::new(true));
            let armed = std::rc::Rc::new(std::cell::Cell::new(false));
            let steps = std::rc::Rc::new(std::cell::Cell::new(0u32));
            let h: Handler = {
                let (calls, active, armed, steps) =
                    (calls.clone(), active.clone(), armed.clone(), steps.clone());
                std::rc::Rc::new(move |ctx: &mut Context, a| {
                    record(&calls, a);
                    if a[1] == WM_ACTIVATEAPP {
                        active.set(a[2] != 0);
                        if a[2] == 0 && armed.replace(false) {
                            install_trampoline();
                            let at = MSGP + 0x40;
                            let mut n = 0;
                            while !active.get() && n < STEPS {
                                if n == RETURN_AT {
                                    super::input::inject_host(host::Message::Activate);
                                }
                                if PeekMessageA(ctx, Ptr::new(at), HWND::null(), 0, 0, PM_REMOVE) {
                                    DispatchMessageA(ctx, Ptr::new(at));
                                }
                                n += 1;
                            }
                            steps.set(n);
                        }
                    }
                    ctx.cpu.regs.eax = (a[1] == WM_NCCREATE || a[1] == WM_NCACTIVATE) as u32;
                })
            };
            HANDLER.with(|x| *x.borrow_mut() = Some(h));
            install_trampoline();
            let w = table_window(ctx);
            pump(ctx);
            armed.set(true);
            calls.borrow_mut().clear();
            super::input::inject_host(host::Message::Deactivate);
            pump(ctx);
            assert!(
                active.get(),
                "the pause loop never heard WM_ACTIVATEAPP(TRUE)"
            );
            assert_eq!(
                steps.get(),
                RETURN_AT + 1,
                "the return ends the loop at once"
            );
            let got = calls.borrow().clone();
            assert_eq!(got.len(), 7, "{got:x?}");
            assert_eq!(
                got[3..5],
                [[w, WM_QUERYNEWPALETTE, 0, 0], [w, WM_ACTIVATEAPP, 1, 0]]
            );
            assert_eq!(GetActiveWindow(ctx).to_raw(), w);
            assert_eq!(GetFocus(ctx).to_raw(), w);
        },
    );
}

/// A filtered PM_NOREMOVE peek (keyboard messages only) delivers a waiting loss, as Windows
/// processes sent messages on any peek, and returns no message: the internal marker is
/// consumed, never returned, and isn't left in the queue.
#[test]
fn host_deactivate_filtered_noremove_peek() {
    in_own_process(
        concat!(module_path!(), "::host_deactivate_filtered_noremove_peek"),
        || {
            const PM_NOREMOVE: u32 = 0;
            const WM_KEYFIRST: u32 = 0x0100;
            const WM_KEYLAST: u32 = 0x0109;
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let w = table_window(ctx);
            pump(ctx);
            calls.borrow_mut().clear();
            super::input::inject_host(host::Message::Deactivate);
            assert!(!PeekMessageA(
                ctx,
                Ptr::new(MSGP),
                HWND::null(),
                WM_KEYFIRST,
                WM_KEYLAST,
                PM_NOREMOVE
            ));
            assert_loss(&calls.borrow(), w);
            // No sent message waits (the marker's QS_SENDMESSAGE wake bit is gone with it).
            let qs = GetQueueStatus(ctx, super::message::QS_SENDMESSAGE);
            assert_eq!(qs, 0, "marker left in the queue: {qs:#x}");
            assert!(pump(ctx).is_empty());
            assert_eq!(calls.borrow().len(), LOSS_LEN, "{:x?}", calls.borrow());
        },
    );
}
