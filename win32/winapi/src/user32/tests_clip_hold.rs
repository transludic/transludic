//! ClipCursor holds the cursor: SetCursorPos, mouse_event and SendInput, the host's mouse (issue
//! 3509). Sources:
//! - Microsoft's pages of ClipCursor ("If a subsequent cursor position (set by the SetCursorPos
//!   function or the mouse) lies outside the rectangle, the system automatically adjusts the
//!   position to keep the cursor inside the rectangular area") and SetCursorPos.
//! - Wine's test dlls/user32/tests/input.c test_SetCursorPos, 6355-6494: the positions, the
//!   right and bottom edges (a 1x1 rect holds one point) and, on its todo_wine lines, Windows'
//!   positions for an empty rect.
//! - DIMOUSESTATE's relative axes and RAWMOUSE's lLastX/lLastY report the mouse's motion, which
//!   a clip doesn't shorten (the ticket's acceptance).
// Test code ported from Wine (dlls/user32/tests/input.c), LGPL-2.1-or-later; attribution only.

use runtime::Context;

use crate::{
    FromABIParam, POINT, Ptr, RECT,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const R: u32 = 0x1_0000;
const P: u32 = 0x1_0100;
const MSG_AT: u32 = 0x1_0200;
const INPUTS: u32 = 0x1_0300;
const DEVS: u32 = 0x1_0400;
const SIZE: u32 = 0x1_0500;
const DATA: u32 = 0x1_0600;

const MOVE: u32 = 0x0001;
const ABSOLUTE: u32 = 0x8000;
const ERROR_NOACCESS: u32 = 998;
const WM_INPUT: u32 = 0x00ff;
const WM_MOUSEMOVE: u32 = 0x0200;
const RID_INPUT: u32 = 0x1000_0003;

/// A 640x480 screen with a 640x480 host window at its origin, DirectInput's mouse acquired.
fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::user32::set_mode(Some((640, 480, 32)));
    create_host_window("clip", 640, 480);
    crate::user32::state().input.borrow_mut().mouse.dinput = true;
    ctx
}

fn clip(ctx: &mut Context, r: Option<[i32; 4]>) {
    match r {
        Some(r) => {
            ctx.memory.write(R, r);
            assert!(ClipCursor(ctx, Ptr::<RECT>::new(R)));
        }
        None => assert!(ClipCursor(ctx, Ptr::<RECT>::new(0))),
    }
}

fn set(ctx: &mut Context, x: i32, y: i32) {
    assert!(SetCursorPos(ctx, x, y));
}

fn get(ctx: &mut Context) -> (i32, i32) {
    assert!(GetCursorPos(ctx, Ptr::new(P)));
    let p: POINT = ctx.memory.read(P);
    (p.x, p.y)
}

fn event(ctx: &mut Context, flags: u32, dx: i32, dy: i32) {
    mouse_event(ctx, flags, dx as u32, dy as u32, 0, 0);
}

/// What DirectInput's GetDeviceState reports next: the motion since its last read.
fn motion() -> (i32, i32) {
    crate::user32::state()
        .input
        .borrow_mut()
        .mouse
        .take_motion()
}

fn host_move(x: i32, y: i32) {
    let mouse = crate::user32::state().input.borrow().mouse.at(x, y);
    let mut queue = crate::user32::state().message_queue.borrow_mut();
    queue.enqueue_message(host::Message::MouseMove(mouse));
}

/// Relative motion, as the page sends it under pointer lock.
fn host_motion(dx: i32, dy: i32) {
    let mut queue = crate::user32::state().message_queue.borrow_mut();
    queue.enqueue_message(host::Message::MouseMotion(dx, dy));
}

/// Every queued mouse or raw input message (message, lParam), removed.
fn messages(ctx: &mut Context) -> Vec<(u32, u32)> {
    ValidateRect(ctx, HWND::from_raw(1), Ptr::new(0));
    let mut out = Vec::new();
    for _ in 0..1000 {
        if !PeekMessageA(ctx, Ptr::new(MSG_AT), HWND::null(), 0, 0, 1) {
            break;
        }
        let m: [u32; 4] = ctx.memory.read(MSG_AT);
        if m[1] == WM_INPUT || (0x0200..=0x020e).contains(&m[1]) {
            out.push((m[1], m[3]));
        }
    }
    out
}

fn lparam(x: i32, y: i32) -> u32 {
    u32::from(y as u16) << 16 | u32::from(x as u16)
}

#[test]
fn get_cursor_pos_of_null_is_noaccess() {
    in_own_process(
        concat!(module_path!(), "::get_cursor_pos_of_null_is_noaccess"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::kernel32::set_last_error(0xdead_beef);
            assert!(!GetCursorPos(ctx, Ptr::new(0)));
            assert_eq!(crate::kernel32::last_error(), ERROR_NOACCESS);
        },
    );
}

/// input.c 6394-6422: a rect of one point holds the cursor there.
#[test]
fn set_cursor_pos_and_mouse_event_stay_inside() {
    in_own_process(
        concat!(
            module_path!(),
            "::set_cursor_pos_and_mouse_event_stay_inside"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            set(ctx, 49, 51);
            // ClipCursor itself brings the cursor in.
            clip(ctx, Some([50, 50, 51, 51]));
            assert_eq!(get(ctx), (50, 50));
            for (x, y) in [
                (49, 49),
                (50, 50),
                (48, 48),
                (51, 51),
                (52, 52),
                (49, 51),
                (51, 49),
            ] {
                set(ctx, x, y);
                assert_eq!(get(ctx), (50, 50), "SetCursorPos({x}, {y})");
            }
            for (dx, dy) in [(-1, 0), (0, 1), (1, 0), (0, -1)] {
                event(ctx, MOVE, dx, dy);
                assert_eq!(get(ctx), (50, 50), "mouse_event({dx}, {dy})");
            }
        },
    );
}

/// input.c 6428-6491: an empty rect. A position left of (above) it goes to its left (top), one
/// at or past its right (bottom) edge to one before that edge.
#[test]
fn an_empty_rect_holds_as_windows_does() {
    in_own_process(
        concat!(module_path!(), "::an_empty_rect_holds_as_windows_does"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            set(ctx, 50, 50);
            clip(ctx, Some([50, 50, 50, 50]));
            assert_eq!(get(ctx), (49, 49));
            for ((x, y), want) in [
                ((49, 49), (50, 50)),
                ((50, 50), (49, 49)),
                ((48, 48), (50, 50)),
                ((51, 51), (49, 49)),
                ((52, 52), (49, 49)),
                ((49, 51), (50, 49)),
                ((51, 49), (49, 50)),
            ] {
                set(ctx, x, y);
                assert_eq!(get(ctx), want, "SetCursorPos({x}, {y})");
            }
            for ((dx, dy), want) in [
                ((-10, 0), (50, 49)),
                ((0, 10), (49, 49)),
                ((10, 0), (49, 50)),
                ((0, -10), (50, 50)),
            ] {
                event(ctx, MOVE, dx, dy);
                assert_eq!(get(ctx), want, "mouse_event({dx}, {dy})");
            }
        },
    );
}

/// Relative motion at the clip's edge: the cursor stops, DirectInput and the buffered events get
/// all of it.
#[test]
fn relative_motion_keeps_its_size_at_the_edge() {
    in_own_process(
        concat!(
            module_path!(),
            "::relative_motion_keeps_its_size_at_the_edge"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::user32::state()
                .input
                .borrow_mut()
                .set_buffer_size(false, 64);
            clip(ctx, Some([100, 100, 200, 200]));
            set(ctx, 199, 150);
            motion();
            host_motion(30, 0);
            assert_eq!(get(ctx), (199, 150));
            assert_eq!(motion(), (30, 0));
            host_motion(30, 5);
            assert_eq!(get(ctx), (199, 155));
            assert_eq!(motion(), (30, 5));
            host_motion(-10, 0);
            assert_eq!(get(ctx), (189, 155));
            assert_eq!(motion(), (-10, 0));
            let (events, _) = crate::user32::state().input.borrow_mut().take_events(
                false,
                usize::MAX,
                false,
                false,
            );
            // DIMOFS_X 0, DIMOFS_Y 4 (dinput.h).
            let sum = |ofs: u32| -> i32 {
                events
                    .iter()
                    .filter(|e| e.ofs == ofs)
                    .map(|e| e.data as i32)
                    .sum()
            };
            assert_eq!((sum(0), sum(4)), (50, 5));
            // Injected relative motion too.
            set(ctx, 199, 150);
            motion();
            event(ctx, MOVE, 40, 0);
            assert_eq!(get(ctx), (199, 150));
            assert_eq!(motion(), (40, 0));
        },
    );
}

/// A host that reports positions (no pointer lock): the motion is the host pointer's own, however
/// far outside the rect it is, and the messages have the held position.
#[test]
fn host_positions_are_held_and_motion_is_the_pointers() {
    in_own_process(
        concat!(
            module_path!(),
            "::host_positions_are_held_and_motion_is_the_pointers"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            clip(ctx, Some([100, 100, 200, 200]));
            host_move(150, 150);
            motion();
            messages(ctx);
            host_move(300, 150);
            assert_eq!(get(ctx), (199, 150));
            assert_eq!(motion(), (150, 0));
            assert_eq!(messages(ctx), [(WM_MOUSEMOVE, lparam(199, 150))]);
            host_move(310, 150);
            assert_eq!(get(ctx), (199, 150));
            assert_eq!(motion(), (10, 0));
            host_move(150, 150);
            assert_eq!(get(ctx), (150, 150));
            assert_eq!(motion(), (-160, 0));
            // A button pressed while the pointer is outside moves nothing.
            host_move(300, 150);
            motion();
            event(ctx, 0x0002, 0, 0);
            event(ctx, 0x0004, 0, 0);
            assert_eq!(get(ctx), (199, 150));
            assert_eq!(motion(), (0, 0));
        },
    );
}

/// Raw input's lLastX/lLastY at the edge: the whole motion (RAWMOUSE).
#[test]
fn raw_motion_keeps_its_size_at_the_edge() {
    in_own_process(
        concat!(module_path!(), "::raw_motion_keeps_its_size_at_the_edge"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            super::rawinput::reset();
            // RAWINPUTDEVICE: usage page 1, usage 2 (mouse).
            ctx.memory.write::<[u32; 3]>(DEVS, [0x0002_0001, 0, 0]);
            assert!(RegisterRawInputDevices(ctx, DEVS, 1, 12));
            clip(ctx, Some([100, 100, 200, 200]));
            set(ctx, 199, 150);
            messages(ctx);
            for injected in [false, true] {
                if injected {
                    event(ctx, MOVE, 30, 0);
                } else {
                    host_motion(30, 0);
                }
                let got = messages(ctx);
                let input = got.iter().find(|m| m.0 == WM_INPUT).expect("a WM_INPUT");
                ctx.memory.write::<u32>(SIZE, 40);
                assert_eq!(GetRawInputData(ctx, input.1, RID_INPUT, DATA, SIZE, 16), 40);
                let r: [u32; 10] = ctx.memory.read(DATA);
                assert_eq!((r[7] as i32, r[8] as i32), (30, 0), "injected: {injected}");
            }
            assert_eq!(get(ctx), (199, 150));
        },
    );
}

/// An absolute SendInput past the clip is held; ClipCursor(NULL) frees the cursor again.
#[test]
fn absolute_input_is_held_until_the_clip_ends() {
    in_own_process(
        concat!(
            module_path!(),
            "::absolute_input_is_held_until_the_clip_ends"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            clip(ctx, Some([100, 100, 200, 200]));
            // INPUT { type INPUT_MOUSE, MOUSEINPUT { dx, dy, data, flags, time, extra } }, the
            // screen's right bottom corner.
            ctx.memory
                .write::<[u32; 7]>(INPUTS, [0, 65535, 65535, 0, MOVE | ABSOLUTE, 0, 0]);
            assert_eq!(SendInput(ctx, 1, INPUTS, 28), 1);
            assert_eq!(get(ctx), (199, 199));
            event(ctx, MOVE | ABSOLUTE, 0, 0);
            assert_eq!(get(ctx), (100, 100));
            clip(ctx, None);
            set(ctx, 10, 10);
            assert_eq!(get(ctx), (10, 10));
        },
    );
}

/// ClipCursor moves the cursor without motion, and relative motion goes on from there.
#[test]
fn clipping_moves_the_cursor_without_motion() {
    in_own_process(
        concat!(module_path!(), "::clipping_moves_the_cursor_without_motion"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            host_move(10, 10);
            motion();
            clip(ctx, Some([50, 50, 60, 60]));
            assert_eq!(get(ctx), (50, 50));
            assert_eq!(motion(), (0, 0));
            host_motion(1, 1);
            assert_eq!(get(ctx), (51, 51));
            assert_eq!(motion(), (1, 1));
        },
    );
}

/// The clip rect is in screen coordinates: under a windowed host, whose canvas is the window's
/// client area, the held position is moved by the client area's origin (tests_screen_coords.rs).
#[test]
fn a_windowed_hosts_clip_is_in_screen_coordinates() {
    const WCX: u32 = 0x1_0900;
    const NAME: u32 = 0x1_0a00;
    const WS_OVERLAPPEDWINDOW_VISIBLE: u32 = 0x10cf_0000;
    in_own_process(
        concat!(
            module_path!(),
            "::a_windowed_hosts_clip_is_in_screen_coordinates"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
                    ctx.cpu.regs.eax = u32::from(a[1] == 0x0081); // WM_NCCREATE: TRUE
                }))
            });
            ctx.memory.write::<[u8; 8]>(NAME, *b"ClipWnd\0");
            let wcx: [u32; 12] = [48, 0x3, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, NAME, 0];
            ctx.memory.write(WCX, wcx);
            RegisterClassExA(ctx, WCX);
            let window = CreateWindowExA(
                ctx,
                0,
                Ptr::new(NAME),
                Ptr::new(0),
                WS_OVERLAPPEDWINDOW_VISIBLE,
                10,
                10,
                CW::from_abi(320),
                CW::from_abi(240),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!window.is_null());
            ctx.memory.write(P, POINT { x: 0, y: 0 });
            assert!(ClientToScreen(ctx, window, P));
            let origin: POINT = ctx.memory.read(P);
            assert_ne!((origin.x, origin.y), (0, 0));
            clip(ctx, Some([100, 100, 200, 200]));
            set(ctx, 0, 0);
            assert_eq!(get(ctx), (100, 100));
            host_move(300, 220);
            assert_eq!(get(ctx), (199, 199));
        },
    );
}
