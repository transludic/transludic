//! host::Message::MouseTo's paths for a program that draws its own cursor, under a clip smaller
//! than the screen, on both axes. Sources:
//! - host::Message::MouseTo: "Put the program's cursor at (x, y)", for a program that draws its
//!   own cursor from relative motion too.
//! - Microsoft's ClipCursor page: the cursor stays inside the rectangle.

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
const CLIP: [i32; 4] = [100, 100, 200, 200];

/// The program: a 640x480 window on a screen of that size, the system cursor hidden and centred
/// once, and a cursor of its own moved by the distances between its WM_MOUSEMOVEs.
struct OwnCursor {
    last: (i32, i32),
    at: (i32, i32),
}

impl OwnCursor {
    fn new() -> (Context, OwnCursor) {
        let mut ctx = context_of(0x20_0000);
        crate::kernel32::init_state(0, 0..0);
        crate::user32::set_mode(Some((640, 480, 32)));
        create_host_window("clip path", 640, 480);
        ShowCursor(&mut ctx, false);
        assert!(SetCursorPos(&mut ctx, 320, 240));
        let own = OwnCursor {
            last: (320, 240),
            at: (320, 240),
        };
        (ctx, own)
    }

    fn read(&mut self, ctx: &mut Context) {
        ValidateRect(ctx, HWND::from_raw(1), Ptr::new(0));
        while PeekMessageA(
            ctx,
            Ptr::new(MSG_AT),
            HWND::null(),
            WM_MOUSEMOVE,
            WM_MOUSEMOVE,
            1,
        ) {
            let lparam = ctx.memory.read::<[u32; 4]>(MSG_AT)[3];
            let x = i32::from(lparam as u16 as i16);
            let y = i32::from((lparam >> 16) as u16 as i16);
            let moved = |at: i32, to: i32, from: i32, size: i32| {
                at.saturating_add(to.saturating_sub(from))
                    .clamp(0, size - 1)
            };
            self.at = (
                moved(self.at.0, x, self.last.0, 640),
                moved(self.at.1, y, self.last.1, 480),
            );
            self.last = (x, y);
        }
    }
}

fn clip(ctx: &mut Context, r: Option<[i32; 4]>) {
    let at = match r {
        Some(r) => {
            ctx.memory.write(R, r);
            R
        }
        None => 0,
    };
    assert!(ClipCursor(ctx, Ptr::<RECT>::new(at)));
}

fn cursor(ctx: &mut Context) -> (i32, i32) {
    assert!(GetCursorPos(ctx, Ptr::new(P)));
    let p: POINT = ctx.memory.read(P);
    (p.x, p.y)
}

fn inside(ctx: &mut Context, r: [i32; 4]) {
    let (x, y) = cursor(ctx);
    assert!(
        (r[0]..r[2]).contains(&x) && (r[1]..r[3]).contains(&y),
        "({x}, {y}) outside {r:?}"
    );
}

fn mouse_to(x: i32, y: i32, home: bool) {
    crate::user32::enqueue_host_message(host::Message::MouseTo { x, y, home });
}

#[test]
fn paths_to_targets_on_every_side_of_a_small_clip() {
    in_own_process(
        concat!(
            module_path!(),
            "::paths_to_targets_on_every_side_of_a_small_clip"
        ),
        || {
            let (mut ctx, mut own) = OwnCursor::new();
            let ctx = &mut ctx;
            clip(ctx, Some(CLIP));
            let targets = [(50, 50), (600, 400), (620, 20), (10, 470), (150, 150)];
            for (i, to) in targets.into_iter().enumerate() {
                mouse_to(to.0, to.1, i == 0);
                own.read(ctx);
                assert_eq!(own.at, to);
                inside(ctx, CLIP);
            }
            // Two paths before the program reads.
            mouse_to(600, 50, false);
            mouse_to(30, 300, false);
            own.read(ctx);
            assert_eq!(own.at, (30, 300));
            inside(ctx, CLIP);
        },
    );
}

#[test]
fn paths_across_a_lifted_and_a_new_clip() {
    in_own_process(
        concat!(module_path!(), "::paths_across_a_lifted_and_a_new_clip"),
        || {
            let (mut ctx, mut own) = OwnCursor::new();
            let ctx = &mut ctx;
            clip(ctx, Some(CLIP));
            mouse_to(600, 400, true);
            own.read(ctx);
            assert_eq!(own.at, (600, 400));
            clip(ctx, None);
            mouse_to(40, 60, false);
            own.read(ctx);
            assert_eq!(own.at, (40, 60));
            let other = [300, 300, 400, 350];
            clip(ctx, Some(other));
            mouse_to(500, 100, false);
            own.read(ctx);
            assert_eq!(own.at, (500, 100));
            inside(ctx, other);
        },
    );
}
