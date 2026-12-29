// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use runtime::Context;

use crate::{POINT, Ptr, RECT};

// Wine: dlls/user32/uitools.c OffsetRect
#[win32_derive::dllexport(nolock)]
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

#[win32_derive::dllexport(nolock)]
pub fn PtInRect(ctx: &mut Context, lprc: Ptr<RECT>, pt: u64) -> bool {
    // Wine: dlls/user32/uitools.c PtInRect: NULL is FALSE; it reads *rect (a bad pointer faults:
    // guest::bad_pointer).
    if lprc.addr == 0 {
        return false;
    }
    let Some(rect) = lprc.read(&ctx.memory) else {
        crate::guest::bad_pointer("PtInRect", lprc.addr);
        return false;
    };
    let (x, y) = crate::point_xy(pt);
    rect.contains(POINT { x, y })
}

#[win32_derive::dllexport(nolock)]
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

// Wine: dlls/user32/uitools.c IntersectRect
#[win32_derive::dllexport(nolock)]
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

/// Wine: dlls/user32/uitools.c SubtractRect: subtracts `lprcSrc2` from `lprcSrc1` when the
/// intersection completely spans `lprcSrc1` in either X or Y; returns FALSE (and empties
/// `lprcDst`) if `lprcSrc1` is empty or completely covered by `lprcSrc2`.
#[win32_derive::dllexport]
pub fn SubtractRect(
    ctx: &mut Context,
    lprcDst: Ptr<RECT>,
    lprcSrc1: Ptr<RECT>,
    lprcSrc2: Ptr<RECT>,
) -> bool {
    if lprcDst.addr == 0 {
        return false;
    }
    let is_empty = |r: RECT| r.left >= r.right || r.top >= r.bottom;
    let Some(s1) = (lprcSrc1.addr != 0)
        .then(|| lprcSrc1.read(&ctx.memory))
        .flatten()
    else {
        let _ = lprcDst.write(&mut ctx.memory, RECT::default());
        return false;
    };
    if is_empty(s1) {
        let _ = lprcDst.write(&mut ctx.memory, RECT::default());
        return false;
    }
    let Some(s2) = (lprcSrc2.addr != 0)
        .then(|| lprcSrc2.read(&ctx.memory))
        .flatten()
    else {
        return lprcDst.write(&mut ctx.memory, s1).is_some();
    };
    let tmp = RECT {
        left: s1.left.max(s2.left),
        top: s1.top.max(s2.top),
        right: s1.right.min(s2.right),
        bottom: s1.bottom.min(s2.bottom),
    };
    let mut out = s1;
    if !is_empty(tmp) {
        if tmp.left == s1.left
            && tmp.top == s1.top
            && tmp.right == s1.right
            && tmp.bottom == s1.bottom
        {
            let _ = lprcDst.write(&mut ctx.memory, RECT::default());
            return false;
        }
        if tmp.top == out.top && tmp.bottom == out.bottom {
            if tmp.left == out.left {
                out.left = tmp.right;
            } else if tmp.right == out.right {
                out.right = tmp.left;
            }
        } else if tmp.left == out.left && tmp.right == out.right {
            if tmp.top == out.top {
                out.top = tmp.bottom;
            } else if tmp.bottom == out.bottom {
                out.bottom = tmp.top;
            }
        }
    }
    if lprcDst.write(&mut ctx.memory, out).is_none() {
        crate::guest::bad_pointer("SubtractRect", lprcDst.addr);
        return false;
    }
    true
}

/// Wine: dlls/user32/uitools.c InvertRect: inverts the pixels inside `lprc` via PatBlt(DSTINVERT).
#[win32_derive::dllexport]
pub fn InvertRect(ctx: &mut Context, hDC: crate::gdi32::HDC, lprc: Ptr<RECT>) -> bool {
    const DSTINVERT: u32 = 0x0055_0009;
    if lprc.addr == 0 {
        return false;
    }
    let Some(r) = lprc.read(&ctx.memory) else {
        crate::guest::bad_pointer("InvertRect", lprc.addr);
        return false;
    };
    crate::gdi32::PatBlt(
        ctx,
        hDC,
        r.left,
        r.top,
        r.right.wrapping_sub(r.left),
        r.bottom.wrapping_sub(r.top),
        DSTINVERT,
    )
}
