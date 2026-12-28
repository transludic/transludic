//! ClipCursor's hold around what comes after it: a program that draws its own cursor from
//! WM_MOUSEMOVE distances while its window is the clip (host::Message::MouseTo), and a button
//! without motion after the clip was lifted (issue 3509). Sources:
//! - host::Message::MouseTo: "Put the program's cursor at (x, y)", for a program that draws its
//!   own cursor from relative motion too: the distances between the WM_MOUSEMOVEs it reads must
//!   take that cursor to (x, y), clipped or not.
//! - testdata/user32_clip_release.wine.txt: the positions recorded under Wine 12.

use runtime::Context;

use crate::{
    POINT, Ptr, RECT,
    test_util::{context_of, in_own_process},
    user32::*,
};

const R: u32 = 0x1_0000;
const P: u32 = 0x1_0100;
const MSG_AT: u32 = 0x1_0200;

const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const LEFTDOWN: u32 = 0x0002;
const LEFTUP: u32 = 0x0004;

/// A 640x480 screen with a 640x480 host window at its origin.
fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::user32::set_mode(Some((640, 480, 32)));
    create_host_window("clip", 640, 480);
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

fn get(ctx: &mut Context) -> (i32, i32) {
    assert!(GetCursorPos(ctx, Ptr::new(P)));
    let p: POINT = ctx.memory.read(P);
    (p.x, p.y)
}

/// Every queued mouse message (message, the lParam's x and y), removed.
fn mouse_messages(ctx: &mut Context) -> Vec<(u32, (i32, i32))> {
    ValidateRect(ctx, HWND::from_raw(1), Ptr::new(0));
    let mut out = Vec::new();
    while PeekMessageA(ctx, Ptr::new(MSG_AT), HWND::null(), WM_MOUSEMOVE, 0x020e, 1) {
        let m: [u32; 4] = ctx.memory.read(MSG_AT);
        let at = |v: u32| i32::from(v as u16 as i16);
        out.push((m[1], (at(m[3]), at(m[3] >> 16))));
    }
    out
}

/// A program that hides the system cursor, centres it once and moves a cursor of its own by the
/// distance between one WM_MOUSEMOVE and the next, kept on its 640x480 screen.
struct OwnCursor {
    last: (i32, i32),
    at: (i32, i32),
}

impl OwnCursor {
    fn new(ctx: &mut Context) -> OwnCursor {
        ShowCursor(ctx, false);
        assert!(SetCursorPos(ctx, 320, 240));
        assert!(crate::user32::lock().input.mouse.drives_own());
        OwnCursor {
            last: (320, 240),
            at: (320, 240),
        }
    }

    fn read(&mut self, ctx: &mut Context) {
        for (_, (x, y)) in mouse_messages(ctx) {
            self.at.0 = (self.at.0 + x - self.last.0).clamp(0, 639);
            self.at.1 = (self.at.1 + y - self.last.1).clamp(0, 479);
            self.last = (x, y);
        }
    }
}

fn mouse_to(x: i32, y: i32, home: bool) {
    crate::user32::enqueue_host_message(host::Message::MouseTo { x, y, home });
}

/// The pointer goes to the right edge and back, with the whole window as the clip: the
/// program's own cursor is under it each time, as it is without a clip.
#[test]
fn an_own_cursor_follows_the_pointer_while_its_window_is_the_clip() {
    in_own_process(
        concat!(
            module_path!(),
            "::an_own_cursor_follows_the_pointer_while_its_window_is_the_clip"
        ),
        || {
            for clipped in [false, true] {
                let mut ctx = context();
                let ctx = &mut ctx;
                clip(ctx, clipped.then_some([0, 0, 640, 480]));
                let mut own = OwnCursor::new(ctx);
                for (x, home) in [(5, true), (600, false), (300, false), (20, false)] {
                    mouse_to(x, 240, home);
                    own.read(ctx);
                    assert_eq!(own.at, (x, 240), "clipped {clipped}");
                }
            }
        },
    );
}

/// Two moves of the pointer before the program reads its messages.
#[test]
fn an_own_cursor_follows_two_moves_read_at_once() {
    in_own_process(
        concat!(
            module_path!(),
            "::an_own_cursor_follows_two_moves_read_at_once"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            clip(ctx, Some([0, 0, 640, 480]));
            let mut own = OwnCursor::new(ctx);
            mouse_to(100, 100, true);
            own.read(ctx);
            assert_eq!(own.at, (100, 100));
            mouse_to(500, 100, false);
            mouse_to(450, 100, false);
            own.read(ctx);
            assert_eq!(own.at, (450, 100));
        },
    );
}

/// Motion past the clip, then no clip, then a button: the cursor stays where the clip held it,
/// and the button's messages are there (user32_clip_release.wine.txt, "clip, absolute motion
/// past it, NULL, click").
#[test]
fn a_button_after_the_clip_is_lifted_is_at_the_cursor() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_button_after_the_clip_is_lifted_is_at_the_cursor"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            assert!(SetCursorPos(ctx, 300, 300));
            clip(ctx, Some([100, 100, 200, 200]));
            mouse_event(ctx, 0x8001, 32768, 100, 0, 0); // MOVE | ABSOLUTE
            assert_eq!(get(ctx), (199, 100));
            clip(ctx, None);
            assert_eq!(get(ctx), (199, 100));
            mouse_messages(ctx);
            mouse_event(ctx, LEFTDOWN, 0, 0, 0, 0);
            mouse_event(ctx, LEFTUP, 0, 0, 0, 0);
            assert_eq!(
                mouse_messages(ctx)
                    .into_iter()
                    .filter(|m| m.0 != WM_MOUSEMOVE)
                    .collect::<Vec<_>>(),
                [(WM_LBUTTONDOWN, (199, 100)), (WM_LBUTTONUP, (199, 100))]
            );
            assert_eq!(get(ctx), (199, 100));
        },
    );
}

/// Another program comes to the front (the host's focus loss): the clip is gone, and stays gone
/// when the user comes back (user32_clip_release.wine.txt, "foreground"; Wine's test
/// dlls/user32/tests/input.c 6239-6270 for another thread's window).
#[test]
fn the_clip_ends_when_another_program_comes_to_the_front() {
    in_own_process(
        concat!(
            module_path!(),
            "::the_clip_ends_when_another_program_comes_to_the_front"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            clip(ctx, Some([100, 100, 200, 200]));
            super::input::inject_host(host::Message::Deactivate);
            mouse_messages(ctx);
            assert!(GetClipCursor(ctx, Ptr::<RECT>::new(R)));
            let now: [i32; 4] = ctx.memory.read(R);
            assert_eq!(now, [0, 0, 640, 480]);
            super::input::inject_host(host::Message::Activate);
            mouse_messages(ctx);
            assert!(SetCursorPos(ctx, 300, 300));
            assert_eq!(get(ctx), (300, 300));
        },
    );
}
