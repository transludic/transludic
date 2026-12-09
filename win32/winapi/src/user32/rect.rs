// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use runtime::Context;

use super::HWND;
use crate::{POINT, Ptr, RECT};

#[win32_derive::dllexport]
pub fn OffsetRect(ctx: &mut Context, lprc: Ptr<RECT>, dx: i32, dy: i32) -> bool {
    let Some(mut rect) = lprc.read(&ctx.memory) else {
        return false;
    };
    rect.left += dx;
    rect.right += dx;
    rect.top += dy;
    rect.bottom += dy;
    lprc.write(&mut ctx.memory, rect).is_some()
}

#[win32_derive::dllexport]
pub fn ClientToScreen(_ctx: &mut Context, _hWnd: HWND, _lpPoint: Ptr<POINT>) -> bool {
    // The window's client area sits at the screen origin.
    true
}

#[win32_derive::dllexport]
pub fn PtInRect(ctx: &mut Context, lprc: Ptr<RECT>, x: i32, y: i32) -> bool {
    // Wine: dlls/user32/uitools.c PtInRect: NULL is FALSE; it reads *rect (a bad pointer faults:
    // guest::bad_pointer).
    if lprc.addr == 0 {
        return false;
    }
    let Some(rect) = lprc.read(&ctx.memory) else {
        crate::guest::bad_pointer("PtInRect", lprc.addr);
        return false;
    };
    let point = POINT { x, y };
    rect.contains(point)
}

#[win32_derive::dllexport]
pub fn SetRect(
    ctx: &mut Context,
    lprc: Ptr<RECT>,
    xLeft: i32,
    yTop: i32,
    xRight: i32,
    yBottom: i32,
) -> bool {
    // Wine: dlls/user32/uitools.c SetRect: NULL is FALSE; it stores *rect (a bad pointer faults:
    // guest::bad_pointer).
    if lprc.addr == 0 {
        return false;
    }
    let rect = RECT {
        left: xLeft,
        top: yTop,
        right: xRight,
        bottom: yBottom,
    };
    if lprc.write(&mut ctx.memory, rect).is_none() {
        crate::guest::bad_pointer("SetRect", lprc.addr);
        return false;
    }
    true
}

#[win32_derive::dllexport]
pub fn IntersectRect(
    ctx: &mut Context,
    lprcDst: Ptr<RECT>,
    lprcSrc1: Ptr<RECT>,
    lprcSrc2: Ptr<RECT>,
) -> bool {
    let (Some(a), Some(b)) = (lprcSrc1.read(&ctx.memory), lprcSrc2.read(&ctx.memory)) else {
        return false;
    };
    let r = RECT {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    };
    let empty = r.left >= r.right || r.top >= r.bottom;
    let r = if empty {
        RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        }
    } else {
        r
    };
    lprcDst.write(&mut ctx.memory, r);
    !empty
}
