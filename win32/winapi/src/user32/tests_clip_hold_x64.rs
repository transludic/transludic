//! ClipCursor's hold (tests_clip_hold.rs, issue 3509) as a 64-bit program calls it, through the
//! Win64 wrappers: Microsoft's page of ClipCursor and Wine's dlls/user32/tests/input.c
//! test_SetCursorPos 6394-6422.
// Test code ported from Wine (dlls/user32/tests/input.c), LGPL-2.1-or-later; attribution only.

use runtime::Context;

use crate::{
    POINT,
    test_util::{call_win64, context_of, in_own_process},
    user32::*,
};

const R: u32 = 0x1_0000;
const P: u32 = 0x1_0100;
const MOVE: u64 = 0x0001;

fn get(ctx: &mut Context) -> (i32, i32) {
    assert_eq!(call_win64(ctx, GetCursorPos_win64, &[P.into()]) as u32, 1);
    let p: POINT = ctx.memory.read(P);
    (p.x, p.y)
}

#[test]
fn the_cursor_stays_inside_the_clip() {
    in_own_process(
        concat!(module_path!(), "::the_cursor_stays_inside_the_clip"),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::user32::set_mode(Some((640, 480, 32)));
            assert_eq!(call_win64(ctx, SetCursorPos_win64, &[49, 51]) as u32, 1);
            ctx.memory.write(R, [50i32, 50, 51, 51]);
            assert_eq!(call_win64(ctx, ClipCursor_win64, &[R.into()]) as u32, 1);
            assert_eq!(get(ctx), (50, 50));
            assert_eq!(call_win64(ctx, SetCursorPos_win64, &[52, 52]) as u32, 1);
            assert_eq!(get(ctx), (50, 50));
            call_win64(ctx, mouse_event_win64, &[MOVE, 10, 10, 0, 0]);
            assert_eq!(get(ctx), (50, 50));
            assert_eq!(call_win64(ctx, ClipCursor_win64, &[0]) as u32, 1);
            assert_eq!(call_win64(ctx, SetCursorPos_win64, &[10, 10]) as u32, 1);
            assert_eq!(get(ctx), (10, 10));
            crate::kernel32::set_last_error(0xdead_beef);
            assert_eq!(call_win64(ctx, GetCursorPos_win64, &[0]) as u32, 0);
            assert_eq!(crate::kernel32::last_error(), 998);
        },
    );
}
