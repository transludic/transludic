//! ShowWindow's minimize of the focus window drops the focus before its SetWindowPos: WM_KILLFOCUS
//! comes before the minimize's WM_WINDOWPOSCHANGING, and the focus is the parent for a child,
//! else none. Wine: dlls/win32u/window.c window_min_maximize (get_focus() == hwnd ->
//! NtUserSetFocus(parent or 0), before WS_MINIMIZE is set); ddraw2.c test_coop_level_mode_set
//! exclusive_focus_loss_messages (WM_KILLFOCUS, then the "Window minimized"
//! WM_WINDOWPOSCHANGING; ddraw2.c:3367, ddraw1.c:3285). Issue 2412.
// Expected order from Wine's dlls/ddraw/tests/ddraw2.c; attribution only.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;
const WS_OVERLAPPEDWINDOW: u32 = 0x00cf_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WM_KILLFOCUS: u32 = 0x8;
const WM_WINDOWPOSCHANGING: u32 = 0x46;
const WM_NCCREATE: u32 = 0x81;
const SW_SHOWMINIMIZED: u32 = 2;
const SW_MINIMIZE: u32 = 6;

/// (window, message, whether the window was minimized as it arrived).
type Calls = std::rc::Rc<std::cell::RefCell<Vec<(u32, u32, bool)>>>;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

fn wndproc(calls: &Calls) {
    let calls = calls.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut Context, _addr, a| {
            let iconic =
                super::wnd::with_window(HWND::from_raw(a[0]), |w| w.style & 0x2000_0000 != 0)
                    .unwrap_or(false);
            calls.borrow_mut().push((a[0], a[1], iconic));
            ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
        }))
    });
}

fn create(ctx: &mut Context, style: u32, parent: HWND) -> HWND {
    let name = STR + 0x400;
    crate::guest::write_bytes(&mut ctx.memory, name, b"MinimizeFocusTest\0");
    let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, name, 0];
    ctx.memory.write(WCX, wcx);
    RegisterClassExA(ctx, WCX);
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(name),
        Ptr::new(0),
        style,
        10,
        10,
        CW::from_abi(300),
        CW::from_abi(200),
        parent,
        0,
        0x40_0000,
        Ptr::new(0),
    )
}

/// The minimize's WM_KILLFOCUS reaches the window before it is minimized and before the
/// minimize's WM_WINDOWPOSCHANGING.
fn killfocus_first(calls: &Calls, w: u32) {
    let c = calls.borrow();
    let kill = c.iter().position(|m| m.0 == w && m.1 == WM_KILLFOCUS);
    let changing = c
        .iter()
        .position(|m| m.0 == w && m.1 == WM_WINDOWPOSCHANGING);
    let (Some(kill), Some(changing)) = (kill, changing) else {
        panic!("no WM_KILLFOCUS or WM_WINDOWPOSCHANGING: {c:x?}");
    };
    assert!(kill < changing, "{c:x?}");
    assert!(!c[kill].2, "minimized before WM_KILLFOCUS: {c:x?}");
}

/// SW_SHOWMINIMIZED (2), SW_MINIMIZE (6), SW_SHOWMINNOACTIVE (7) and SW_FORCEMINIMIZE (11)
/// all leave the focus on no window; SW_SHOWMINIMIZED's activation of the already active
/// window doesn't give it back (Windows: dlls/user32/tests/win.c test_minimize_window
/// 12029-12031, check_active_state(hwnd2, hwnd2, 0); test_SetFocus 3797-3801).
#[test]
fn minimize_drops_the_focus_before_the_move() {
    in_own_process(
        concat!(module_path!(), "::minimize_drops_the_focus_before_the_move"),
        || {
            for cmd in [SW_SHOWMINIMIZED, SW_MINIMIZE, 7, 11] {
                let mut ctx = context();
                let ctx = &mut ctx;
                let calls: Calls = Default::default();
                wndproc(&calls);
                let w = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE, HWND::null());
                assert!(!w.is_null());
                SetFocus(ctx, w);
                assert_eq!(super::wnd::focus_window(), w.to_raw());
                calls.borrow_mut().clear();
                ShowWindow(ctx, w, cmd);
                killfocus_first(&calls, w.to_raw());
                assert_eq!(super::wnd::focus_window(), 0, "cmd {cmd}");
            }
        },
    );
}

/// A window already minimized keeps the focus: Wine's window_min_maximize returns for an
/// iconic window before the focus change (no WM_KILLFOCUS). Issue 2489.
#[test]
fn minimizing_a_minimized_focus_window_keeps_the_focus() {
    in_own_process(
        concat!(
            module_path!(),
            "::minimizing_a_minimized_focus_window_keeps_the_focus"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls: Calls = Default::default();
            wndproc(&calls);
            let w = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE, HWND::null());
            SetFocus(ctx, w);
            assert_eq!(super::wnd::focus_window(), w.to_raw());
            // SetFocus refuses a minimized window (Wine: NtUserSetFocus), so the focus window
            // is minimized under it: WS_MINIMIZE put in its style.
            super::wnd::with_window(w, |w| w.style |= 0x2000_0000);
            calls.borrow_mut().clear();
            ShowWindow(ctx, w, SW_MINIMIZE);
            assert_eq!(super::wnd::focus_window(), w.to_raw());
            let c = calls.borrow();
            assert!(!c.iter().any(|m| m.1 == WM_KILLFOCUS), "{c:x?}");
        },
    );
}

/// The window's procedure: counts its WM_WINDOWPOSCHANGING with SWP_STATECHANGED and
/// minimizes the window on WM_KILLFOCUS. Each nested guest callback runs with ON_CALLBACK
/// taken: a copy is put back for it.
fn minimize_on_killfocus(
    window: u32,
    state_changes: std::rc::Rc<std::cell::Cell<u32>>,
) -> crate::test_util::OnCallback {
    const SWP_STATECHANGED: u32 = 0x8000;
    Box::new(move |ctx: &mut Context, _addr, a| {
        ON_CALLBACK
            .with(|c| *c.borrow_mut() = Some(minimize_on_killfocus(window, state_changes.clone())));
        if a[0] == window && a[1] == WM_WINDOWPOSCHANGING {
            let flags = ctx.memory.read::<u32>(a[3].wrapping_add(24));
            if flags & SWP_STATECHANGED != 0 {
                state_changes.set(state_changes.get() + 1);
            }
        }
        if a[0] == window && a[1] == WM_KILLFOCUS {
            ShowWindow(ctx, HWND::from_raw(window), SW_MINIMIZE);
        }
        ctx.cpu.regs.eax = 0;
    })
}

/// A WM_KILLFOCUS handler that minimizes the window itself: the outer ShowWindow sees the
/// window minimized after the focus change (Wine's old_style, set_window_style_bits after
/// the focus change), so only one move carries SWP_STATECHANGED. Issue 2490.
#[test]
fn killfocus_handler_minimizing_makes_one_state_change() {
    in_own_process(
        concat!(
            module_path!(),
            "::killfocus_handler_minimizing_makes_one_state_change"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls: Calls = Default::default();
            wndproc(&calls);
            let w = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE, HWND::null());
            SetFocus(ctx, w);
            let state_changes: std::rc::Rc<std::cell::Cell<u32>> = Default::default();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(minimize_on_killfocus(w.to_raw(), state_changes.clone()))
            });
            ShowWindow(ctx, w, SW_MINIMIZE);
            assert_eq!(state_changes.get(), 1);
            assert_eq!(super::wnd::focus_window(), 0);
        },
    );
}

#[test]
fn minimizing_a_focused_child_focuses_its_parent() {
    in_own_process(
        concat!(
            module_path!(),
            "::minimizing_a_focused_child_focuses_its_parent"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls: Calls = Default::default();
            wndproc(&calls);
            let parent = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE, HWND::null());
            let child = create(ctx, WS_CHILD | WS_VISIBLE, parent);
            assert!(!child.is_null());
            SetFocus(ctx, child);
            assert_eq!(super::wnd::focus_window(), child.to_raw());
            calls.borrow_mut().clear();
            ShowWindow(ctx, child, SW_MINIMIZE);
            killfocus_first(&calls, child.to_raw());
            assert_eq!(super::wnd::focus_window(), parent.to_raw());
        },
    );
}
