//! Screen coordinates of top-level client areas (u32coord): a top-level window's client area is
//! at its window rect's origin plus the frame's inset, as on Windows (Wine:
//! dlls/win32u/window.c client_to_screen, map_window_points -> get_windows_offset; Wine's
//! dlls/user32/tests/win.c and dlls/ddraw/tests/ddraw7.c test_clipper_blt map a 10,10
//! WS_OVERLAPPEDWINDOW's client rect with MapWindowPoints and expect a nonzero offset). A
//! fullscreen WS_POPUP at (0,0) keeps client = screen. Frame insets are Windows 2000's metrics
//! (SM_CXFRAME 4, SM_CYCAPTION 19: an overlapped 648x507 window has a 640x480 client area).
//! Each test runs in a process of its own (user32's state is the process's).
// Test code ported from Wine (dlls/user32/tests/win.c, dlls/ddraw/tests/ddraw7.c),
// LGPL-2.1-or-later; attribution only.

use runtime::Context;

use crate::{
    FromABIParam, POINT, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const WS_OVERLAPPEDWINDOW: u32 = 0x00cf_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;

const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;
const P: u32 = 0x1_0a00;

/// An overlapped window's client inset (left, top) under Windows 2000's metrics.
const INSET: (i32, i32) = (4, 23);

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
            // WM_NCCREATE: TRUE; everything else 0.
            ctx.cpu.regs.eax = u32::from(a[1] == 0x0081);
        }))
    });
    ctx
}

fn cstr(ctx: &mut Context, at: u32, s: &str) -> u32 {
    crate::guest::write_bytes(&mut ctx.memory, at, s.as_bytes());
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
    at
}

fn create(ctx: &mut Context, style: u32, rect: [i32; 4], parent: u32) -> u32 {
    let name = cstr(ctx, STR + 0x400, "ScreenCoordsTest");
    let wcx: [u32; 12] = [48, 0x3, CALLBACK_4, 0, 8, 0x40_0000, 0, 0, 6, 0, name, 0];
    ctx.memory.write(WCX, wcx);
    RegisterClassExA(ctx, WCX);
    let [x, y, w, h] = rect;
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(name),
        Ptr::new(0),
        style,
        x,
        y,
        CW::from_abi(w as u32),
        CW::from_abi(h as u32),
        HWND::from_raw(parent),
        0,
        0x40_0000,
        Ptr::new(0),
    )
    .to_raw()
}

fn to_screen(ctx: &mut Context, h: u32, p: (i32, i32)) -> (i32, i32) {
    ctx.memory.write(P, POINT { x: p.0, y: p.1 });
    assert!(ClientToScreen(ctx, HWND::from_raw(h), P));
    let r: POINT = ctx.memory.read(P);
    (r.x, r.y)
}

fn to_client(ctx: &mut Context, h: u32, p: (i32, i32)) -> (i32, i32) {
    ctx.memory.write(P, POINT { x: p.0, y: p.1 });
    assert!(ScreenToClient(ctx, HWND::from_raw(h), P));
    let r: POINT = ctx.memory.read(P);
    (r.x, r.y)
}

/// MapWindowPoints of the rect [l, t, r, b] (two points): its result and the mapped rect.
fn map_rect(ctx: &mut Context, from: u32, to: u32, r: [i32; 4]) -> (i32, [i32; 4]) {
    ctx.memory.write(P, r);
    let ret = MapWindowPoints(
        ctx,
        HWND::from_raw(from),
        HWND::from_raw(to),
        Ptr::new(P),
        2,
    );
    (ret, ctx.memory.read(P))
}

fn makelong(x: i32, y: i32) -> i32 {
    ((y as u16 as u32) << 16 | x as u16 as u32) as i32
}

/// ddraw7.c test_clipper_blt's window: WS_OVERLAPPEDWINDOW at 10,10, 640x480. Its client area
/// is at (10 + 4, 10 + 23) on the screen; MapWindowPoints to the screen (NULL) returns that
/// offset (nonzero: the test's ok(ret)) and the reverse its negation.
#[test]
fn an_overlapped_windows_client_area_is_at_its_frame_inset() {
    in_own_process(
        concat!(
            module_path!(),
            "::an_overlapped_windows_client_area_is_at_its_frame_inset"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let h = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE, [10, 10, 640, 480], 0);
            assert_ne!(h, 0);
            let (ox, oy) = (10 + INSET.0, 10 + INSET.1);
            assert_eq!(to_screen(ctx, h, (0, 0)), (ox, oy));
            assert_eq!(to_screen(ctx, h, (5, 7)), (ox + 5, oy + 7));
            assert_eq!(to_client(ctx, h, (ox, oy)), (0, 0));
            assert_eq!(to_client(ctx, h, (0, 0)), (-ox, -oy));
            let (ret, r) = map_rect(ctx, h, 0, [0, 0, 632, 453]);
            assert_eq!(ret, makelong(ox, oy));
            assert_eq!(r, [ox, oy, ox + 632, oy + 453]);
            let desktop = GetDesktopWindow(ctx).to_raw();
            let (ret, r) = map_rect(ctx, desktop, h, [ox, oy, ox + 1, oy + 1]);
            assert_eq!(ret, makelong(-ox, -oy));
            assert_eq!(r, [0, 0, 1, 1]);
        },
    );
}

/// A child's client area: its position in its parent's client area plus the parent's offset.
#[test]
fn a_childs_client_area_adds_its_parents_screen_origin() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_childs_client_area_adds_its_parents_screen_origin"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let parent = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE, [10, 10, 640, 480], 0);
            let child = create(ctx, WS_CHILD | WS_VISIBLE, [20, 30, 100, 50], parent);
            assert_ne!(child, 0);
            let (ox, oy) = (10 + INSET.0 + 20, 10 + INSET.1 + 30);
            assert_eq!(to_screen(ctx, child, (0, 0)), (ox, oy));
            let (ret, r) = map_rect(ctx, child, parent, [0, 0, 1, 1]);
            assert_eq!(ret, makelong(20, 30));
            assert_eq!(r, [20, 30, 21, 31]);
        },
    );
}

/// The fullscreen case every game window that covers the screen relies on: a WS_POPUP at
/// (0,0) has no frame, so client = screen and MapWindowPoints' offset is 0.
#[test]
fn a_popup_at_the_origin_keeps_client_equal_to_screen() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_popup_at_the_origin_keeps_client_equal_to_screen"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let h = create(ctx, WS_POPUP | WS_VISIBLE, [0, 0, 640, 480], 0);
            assert_eq!(to_screen(ctx, h, (5, 7)), (5, 7));
            assert_eq!(to_client(ctx, h, (5, 7)), (5, 7));
            let (ret, r) = map_rect(ctx, h, 0, [0, 0, 640, 480]);
            assert_eq!(ret, 0);
            assert_eq!(r, [0, 0, 640, 480]);
        },
    );
}

/// Wine: dlls/win32u/window.c map_window_points: get_windows_offset fails for an invalid
/// window: 0, ERROR_INVALID_WINDOW_HANDLE, points unchanged.
#[test]
fn map_window_points_rejects_an_invalid_window() {
    in_own_process(
        concat!(
            module_path!(),
            "::map_window_points_rejects_an_invalid_window"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let _ = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE, [10, 10, 640, 480], 0);
            crate::kernel32::set_last_error(0);
            let (ret, r) = map_rect(ctx, 0xdead_0000, 0, [1, 2, 3, 4]);
            assert_eq!(ret, 0);
            assert_eq!(r, [1, 2, 3, 4]);
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_WINDOW_HANDLE);
        },
    );
}

/// The next mouse message (WM_MOUSEFIRST..WM_MOUSEWHEEL), removed: (message, lParam, pt).
fn take_mouse(ctx: &mut Context) -> (u32, i32, (i32, i32)) {
    const M: u32 = 0x1_0b00;
    assert!(PeekMessageA(
        ctx,
        Ptr::new(M),
        HWND::null(),
        0x0200,
        0x020a,
        1
    ));
    let m: [u32; 7] = ctx.memory.read(M);
    (m[1], m[3] as i32, (m[5] as i32, m[6] as i32))
}

fn cursor(ctx: &mut Context) -> (i32, i32) {
    assert!(GetCursorPos(ctx, Ptr::new(P)));
    let r: POINT = ctx.memory.read(P);
    (r.x, r.y)
}

fn canvas_cursor() -> (i32, i32) {
    let input = crate::user32::state().input.borrow();
    (input.mouse.x, input.mouse.y)
}

fn move_to(x: i32, y: i32) {
    let mouse = crate::user32::state().input.borrow().mouse.at(x, y);
    let mut queue = crate::user32::state().message_queue.borrow_mut();
    queue.enqueue_message(host::Message::MouseMove(mouse));
}

/// A windowed (overlapped, not mode-pinned) host window shows its client area on the canvas, so
/// the screen is the canvas moved by the client area's origin: GetCursorPos, MSG.pt and
/// GetMessagePos are the canvas position plus (14, 33), SetCursorPos round-trips through it,
/// WM_MOUSEMOVE's lParam stays in client (= canvas) coordinates and WM_MOUSEWHEEL's is the
/// screen position (MSDN WM_MOUSEWHEEL: "relative to the upper-left corner of the screen").
/// ScreenToClient(GetCursorPos) equals WM_MOUSEMOVE's lParam.
#[test]
fn a_windowed_host_puts_the_canvas_at_its_client_origin() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_windowed_host_puts_the_canvas_at_its_client_origin"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let h = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE, [10, 10, 640, 480], 0);
            assert_ne!(h, 0);
            let (ox, oy) = (10 + INSET.0, 10 + INSET.1);
            assert!(SetCursorPos(ctx, 100, 100));
            assert_eq!(canvas_cursor(), (100 - ox, 100 - oy));
            assert_eq!(cursor(ctx), (100, 100));
            move_to(5, 7);
            let (msg, lparam, pt) = take_mouse(ctx);
            assert_eq!(msg, 0x0200);
            assert_eq!(lparam, makelong(5, 7));
            assert_eq!(pt, (ox + 5, oy + 7));
            assert_eq!(GetMessagePos(ctx), makelong(ox + 5, oy + 7) as u32);
            let screen = cursor(ctx);
            assert_eq!(screen, (ox + 5, oy + 7));
            assert_eq!(to_client(ctx, h, screen), (5, 7));
            crate::user32::state()
                .message_queue
                .borrow_mut()
                .enqueue_message(host::Message::MouseWheel(120));
            let (msg, lparam, _) = take_mouse(ctx);
            assert_eq!(msg, 0x020a);
            assert_eq!(lparam, makelong(ox + 5, oy + 7));
        },
    );
}

/// The same window under a display mode (mode-pinned canvas: the canvas is the screen): the
/// canvas offset is 0, so GetCursorPos and MSG.pt are the canvas position, while WM_MOUSEMOVE's
/// lParam is in the window's client coordinates, the screen position less its client origin
/// (ScreenToClient(GetCursorPos) == lParam, as on Windows for a framed exclusive window).
#[test]
fn a_mode_pinned_canvas_is_the_screen() {
    in_own_process(
        concat!(module_path!(), "::a_mode_pinned_canvas_is_the_screen"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let h = create(ctx, WS_OVERLAPPEDWINDOW | WS_VISIBLE, [10, 10, 640, 480], 0);
            assert_ne!(h, 0);
            crate::user32::resize_host_window(ctx, 640, 480);
            let (ox, oy) = (10 + INSET.0, 10 + INSET.1);
            assert!(SetCursorPos(ctx, 100, 100));
            assert_eq!(canvas_cursor(), (100, 100));
            assert_eq!(cursor(ctx), (100, 100));
            move_to(50, 60);
            let (_, lparam, pt) = take_mouse(ctx);
            assert_eq!(pt, (50, 60));
            assert_eq!(lparam, makelong(50 - ox, 60 - oy));
            let screen = cursor(ctx);
            assert_eq!(to_client(ctx, h, screen), (50 - ox, 60 - oy));
        },
    );
}
