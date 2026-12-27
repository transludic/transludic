//! ClipCursor / GetClipCursor, and the holding of the cursor inside the clip rect: SetCursorPos,
//! injected input and the host's mouse all go through `hold_canvas`. Motion (DirectInput's, raw
//! input's) is the mouse's own and isn't shortened by it.

use runtime::Context;

use crate::{Ptr, RECT, user32::lock};

/// The cursor's clip rect (ClipCursor), None: not clipped, the virtual screen.
static CLIP_CURSOR: std::sync::Mutex<Option<RECT>> = std::sync::Mutex::new(None);

/// The virtual screen's rect (SM_XVIRTUALSCREEN... SM_CYVIRTUALSCREEN).
fn virtual_screen() -> RECT {
    use super::misc::system_metric as m;
    let (left, top) = (m(76), m(77));
    RECT {
        left,
        top,
        right: left.wrapping_add(m(78)),
        bottom: top.wrapping_add(m(79)),
    }
}

/// Where the clip rect holds the screen point (x, y). Microsoft's page of ClipCursor: a cursor
/// position outside the rect is adjusted to stay inside it. The right and bottom edges are
/// outside, and an empty rect puts a point left of it on its left edge and one at or past its
/// right edge one before that edge (Wine: dlls/user32/tests/input.c test_SetCursorPos, with
/// Windows' results on its todo_wine lines).
fn held(r: &RECT, x: i32, y: i32) -> (i32, i32) {
    let axis = |v: i32, low: i32, high: i32| {
        if v < low {
            low
        } else if v >= high {
            high.saturating_sub(1)
        } else {
            v
        }
    };
    (axis(x, r.left, r.right), axis(y, r.top, r.bottom))
}

fn clip_rect() -> Option<RECT> {
    *CLIP_CURSOR
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Where a cursor put at the canvas point (x, y) (as input.mouse keeps it; the clip rect is in
/// screen coordinates) is held. `origin`: window.rs canvas_origin_in, which the caller, holding
/// user32's lock, has at hand.
pub(crate) fn hold_canvas(origin: (i32, i32), x: i32, y: i32) -> (i32, i32) {
    let Some(r) = clip_rect() else {
        return (x, y);
    };
    let (ox, oy) = origin;
    let (sx, sy) = held(&r, x.saturating_add(ox), y.saturating_add(oy));
    (sx.saturating_sub(ox), sy.saturating_sub(oy))
}

/// Ends the clip: another program takes the foreground (activate.rs), or the display mode changes.
/// A display mode change resets the clip rect (Wine: server/window.c: the desktop window's
/// resize calls set_clip_rectangle(NULL, SET_CURSOR_NOCLIP, reset); dlls/user32/tests/monitor.c
/// "Resolution change resets clip rect").
pub(crate) fn reset_clip_cursor() {
    *CLIP_CURSOR
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

/// Wine: dlls/win32u/input.c NtUserClipCursor: a rect with left > right or top > bottom fails;
/// else (server/queue.c set_clip_rectangle) it's cut to the virtual screen, the whole virtual
/// screen when nothing is left; NULL: the virtual screen (no clip).
#[win32_derive::dllexport(nolock)]
pub fn ClipCursor(ctx: &mut Context, lpRect: Ptr<RECT>) -> bool {
    let new = if lpRect.addr == 0 {
        None
    } else {
        let Some(r) = lpRect.read(&ctx.memory) else {
            crate::guest::bad_pointer("ClipCursor", lpRect.addr);
            return false;
        };
        if r.left > r.right || r.top > r.bottom {
            return false;
        }
        if r.left == r.right || r.top == r.bottom {
            crate::faked::faked!(
                "user32",
                "ClipCursor: an empty rect isn't widened to a fullscreen foreground window"
            );
        }
        let v = virtual_screen();
        let c = RECT {
            left: r.left.max(v.left),
            top: r.top.max(v.top),
            right: r.right.min(v.right),
            bottom: r.bottom.min(v.bottom),
        };
        (c.left <= c.right && c.top <= c.bottom).then_some(c)
    };
    *CLIP_CURSOR
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = new;
    // The cursor comes inside at once (input.c 6401-6404).
    if new.is_some() {
        crate::faked::faked!(
            kind: "differs",
            "user32",
            "ClipCursor: without pointer lock the host's visible pointer isn't confined, only the cursor the program sees"
        );
        let mut st = lock();
        let origin = super::window::canvas_origin_in(&st);
        st.input.mouse.hold(origin);
    }
    true
}

/// Wine: dlls/win32u/input.c NtUserGetClipCursor (get_clip_cursor: the desktop's clip rect,
/// the virtual screen when unclipped); FALSE for a NULL rect.
#[win32_derive::dllexport(nolock)]
pub fn GetClipCursor(ctx: &mut Context, lpRect: Ptr<RECT>) -> bool {
    if lpRect.addr == 0 {
        return false;
    }
    let r = clip_rect().unwrap_or_else(virtual_screen);
    lpRect.write(&mut ctx.memory, r).is_some()
}
