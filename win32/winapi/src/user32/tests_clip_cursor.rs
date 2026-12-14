//! ClipCursor / GetClipCursor (dlls/user32/tests/monitor.c 540-560): unclipped, the clip rect
//! is the virtual screen; a set rect reads back, an empty one too; left > right or top > bottom
//! fails; a rect is cut to the virtual screen (Wine: dlls/win32u/input.c NtUserClipCursor,
//! server/queue.c set_clip_rectangle); a display mode change resets it.
// Test code ported from Wine (dlls/user32/tests/monitor.c), LGPL-2.1-or-later; attribution only.

use runtime::Context;

use crate::{
    Ptr, RECT,
    test_util::{context_of, in_own_process},
    user32::*,
};

const R1: u32 = 0x1_0000;
const R: u32 = 0x1_0100;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    ctx
}

fn clip(ctx: &mut Context, r: Option<[i32; 4]>) -> bool {
    match r {
        Some(r) => {
            ctx.memory.write(R1, r);
            ClipCursor(ctx, Ptr::new(R1))
        }
        None => ClipCursor(ctx, Ptr::new(0)),
    }
}

fn get(ctx: &mut Context) -> [i32; 4] {
    assert!(GetClipCursor(ctx, Ptr::<RECT>::new(R)));
    ctx.memory.read(R)
}

/// The virtual screen of a 640x480 mode, and of an 800x600 one.
const V640: [i32; 4] = [0, 0, 640, 480];
const V800: [i32; 4] = [0, 0, 800, 600];

#[test]
fn clip_rect_reads_back() {
    in_own_process(concat!(module_path!(), "::clip_rect_reads_back"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        crate::user32::set_mode(Some((640, 480, 32)));
        // Unclipped (and after ClipCursor(NULL)): the whole virtual screen.
        assert_eq!(get(ctx), V640);
        assert!(clip(ctx, None));
        assert_eq!(get(ctx), V640);
        assert!(clip(ctx, Some([10, 10, 20, 20])));
        assert_eq!(get(ctx), [10, 10, 20, 20]);
        assert!(clip(ctx, Some([10, 10, 10, 10])));
        assert_eq!(get(ctx), [10, 10, 10, 10]);
        assert!(!clip(ctx, Some([10, 10, 10, 9])));
        assert!(!clip(ctx, Some([10, 10, 9, 10])));
        assert_eq!(get(ctx), [10, 10, 10, 10]);
        // (monitor.c: "Windows bug: further clipping fails once an empty rect is set", reset.)
        assert!(clip(ctx, None));
        // Cut to the virtual screen (NT; Windows 9x kept the rect whole: broken() in monitor.c).
        assert!(clip(ctx, Some([-10, -10, 660, 500])));
        assert_eq!(get(ctx), V640);
        assert!(clip(ctx, Some([-50, 5, 30, 530])));
        assert_eq!(get(ctx), [0, 5, 30, 480]);
        // Nothing of it on the screen: the whole virtual screen (server/queue.c set_clip_rectangle).
        assert!(clip(ctx, Some([650, 0, 660, 10])));
        assert_eq!(get(ctx), V640);
        assert!(!GetClipCursor(ctx, Ptr::<RECT>::new(0)));
        assert!(clip(ctx, None));
    });
}

/// "Resolution change resets clip rect" (monitor.c 539-541).
#[test]
fn mode_change_resets_the_clip() {
    in_own_process(
        concat!(module_path!(), "::mode_change_resets_the_clip"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::user32::set_mode(Some((640, 480, 32)));
            assert!(clip(ctx, Some([10, 10, 20, 20])));
            assert!(crate::user32::set_mode(Some((800, 600, 32))));
            assert_eq!(get(ctx), V800);
            assert!(clip(ctx, Some([10, 10, 20, 20])));
            crate::user32::set_mode(Some((640, 480, 32)));
            assert_eq!(get(ctx), V640);
        },
    );
}
