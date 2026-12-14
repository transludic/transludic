//! WM_WINDOWPOSCHANGED's SWP_NOCLIENTSIZE/SWP_NOCLIENTMOVE come from the client rects (issue
//! 1645). Wine: dlls/win32u/window.c calc_ncsize (with SWP_FRAMECHANGED or a size, the old and
//! new client rects' origin and size decide; otherwise only a move's client origin).
// Expected behaviour from Wine's dlls/win32u sources and dlls/user32/tests/msg.c; attribution only.

use runtime::Context;

use crate::{
    FromABIParam, Ptr, RECT,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;
const RC: u32 = 0x1_0a00;
const WS_POPUP: u32 = 0x8000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_OVERLAPPEDWINDOW: u32 = 0x00cf_0000;
const WM_WINDOWPOSCHANGED: u32 = 0x47;
const WM_NCCREATE: u32 = 0x81;
const SWP_NOSIZE: u32 = 0x1;
const SWP_NOMOVE: u32 = 0x2;
const SWP_NOZORDER: u32 = 0x4;
const SWP_NOACTIVATE: u32 = 0x10;
const SWP_FRAMECHANGED: u32 = 0x20;
const SWP_NOCLIENTSIZE: u32 = 0x0800;
const SWP_NOCLIENTMOVE: u32 = 0x1000;
const GWL_STYLE: i32 = -16;

/// Each call: [msg, wParam, the WINDOWPOS flags for WM_WINDOWPOSCHANGED, else lParam].
type Calls = std::rc::Rc<std::cell::RefCell<Vec<[u32; 3]>>>;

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
            let third = if a[1] == WM_WINDOWPOSCHANGED {
                ctx.memory.read::<u32>(a[3].wrapping_add(24))
            } else {
                a[3]
            };
            calls.borrow_mut().push([a[1], a[2], third]);
            ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
        }))
    });
}

fn create(ctx: &mut Context, style: u32) -> HWND {
    let name = STR + 0x400;
    crate::guest::write_bytes(&mut ctx.memory, name, b"PosClientTest\0");
    let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, name, 0];
    ctx.memory.write(WCX, wcx);
    RegisterClassExA(ctx, WCX);
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(name),
        Ptr::new(0),
        style,
        100,
        100,
        CW::from_abi(300),
        CW::from_abi(200),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    )
}

fn window_rect(ctx: &mut Context, hwnd: HWND) -> [i32; 4] {
    assert!(GetWindowRect(ctx, hwnd, Ptr::<RECT>::new(RC)));
    ctx.memory.read(RC)
}

/// set_window_pos_messages (an ordinary SetWindowPos with its messages): the
/// WM_WINDOWPOSCHANGED flags the procedure got.
fn move_with_messages(
    ctx: &mut Context,
    calls: &Calls,
    hwnd: HWND,
    rect: [i32; 4],
    flags: u32,
) -> u32 {
    calls.borrow_mut().clear();
    assert!(super::fullscreen::set_window_pos_messages(
        ctx,
        hwnd.to_raw(),
        0,
        rect,
        flags,
        false
    ));
    let calls = calls.borrow();
    calls
        .iter()
        .find(|c| c[0] == WM_WINDOWPOSCHANGED)
        .unwrap_or_else(|| panic!("no WM_WINDOWPOSCHANGED in {:x?}", *calls))[2]
}

/// Issue 1645: dropping WS_CAPTION then SWP_FRAMECHANGED keeps the window rect but grows the
/// client area and moves its origin: neither SWP_NOCLIENTSIZE nor SWP_NOCLIENTMOVE.
#[test]
fn frame_change_compares_client_rects() {
    in_own_process(
        concat!(module_path!(), "::frame_change_compares_client_rects"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let calls = Calls::default();
            wndproc(&calls);
            let hwnd = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE);
            let before = window_rect(ctx, hwnd);
            SetWindowLongA(ctx, hwnd, GWL_STYLE, WS_POPUP | WS_VISIBLE);
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
            let changed = move_with_messages(ctx, &calls, hwnd, [0; 4], flags);
            assert_eq!(window_rect(ctx, hwnd), before);
            assert_eq!(changed & SWP_NOCLIENTSIZE, 0, "{changed:#x}");
            assert_eq!(changed & SWP_NOCLIENTMOVE, 0, "{changed:#x}");
            // The same again: nothing changed now.
            let changed = move_with_messages(ctx, &calls, hwnd, [0; 4], flags);
            let both = SWP_NOCLIENTSIZE | SWP_NOCLIENTMOVE;
            assert_eq!(changed & both, both, "{changed:#x}");
        },
    );
}

/// A plain move (SWP_NOSIZE, no frame change) moves the client origin and keeps its size.
#[test]
fn move_keeps_client_size() {
    in_own_process(concat!(module_path!(), "::move_keeps_client_size"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        let calls = Calls::default();
        wndproc(&calls);
        let hwnd = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE);
        let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
        let changed = move_with_messages(ctx, &calls, hwnd, [150, 120, 0, 0], flags);
        assert_eq!(changed & SWP_NOCLIENTSIZE, SWP_NOCLIENTSIZE, "{changed:#x}");
        assert_eq!(changed & SWP_NOCLIENTMOVE, 0, "{changed:#x}");
    });
}
