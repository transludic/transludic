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

#[test]
fn minimize_drops_the_focus_before_the_move() {
    in_own_process(
        concat!(module_path!(), "::minimize_drops_the_focus_before_the_move"),
        || {
            for cmd in [SW_MINIMIZE, SW_SHOWMINIMIZED] {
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
                // SW_SHOWMINIMIZED activates again (show_window's set_window_pos), which may
                // set the focus back; SW_MINIMIZE leaves it on no window.
                if cmd == SW_MINIMIZE {
                    assert_eq!(super::wnd::focus_window(), 0);
                }
            }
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
