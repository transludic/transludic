//! ClipCursor / GetClipCursor: the cursor's clip rect, kept for GetClipCursor.

use runtime::Context;

use crate::{Ptr, RECT};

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
        crate::faked::faked!(
            "user32",
            "ClipCursor: the rect is kept for GetClipCursor; the cursor isn't held inside it, and an empty rect isn't widened to a fullscreen foreground window"
        );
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
    true
}

/// Wine: dlls/win32u/input.c NtUserGetClipCursor (get_clip_cursor: the desktop's clip rect,
/// the virtual screen when unclipped); FALSE for a NULL rect.
#[win32_derive::dllexport(nolock)]
pub fn GetClipCursor(ctx: &mut Context, lpRect: Ptr<RECT>) -> bool {
    if lpRect.addr == 0 {
        return false;
    }
    let r = CLIP_CURSOR
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .unwrap_or_else(virtual_screen);
    lpRect.write(&mut ctx.memory, r).is_some()
}
