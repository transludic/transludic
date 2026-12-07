//! user32 functions statically linked MFC and Win32 start-up code reach (Prey's engine, whose
//! id Tech 4 tools link MFC): rectangle helpers, hooks (accepted, never called), redraws and
//! window queries answered for the one window there is.

use runtime::Context;

use super::HWND;
use crate::{Ptr, RECT};

#[win32_derive::dllexport]
pub fn CopyRect(ctx: &mut Context, lprcDst: Ptr<RECT>, lprcSrc: Ptr<RECT>) -> bool {
    let Some(r) = lprcSrc.read(&ctx.memory) else {
        return false;
    };
    lprcDst.write(&mut ctx.memory, r).is_some()
}

#[win32_derive::dllexport]
pub fn IsRectEmpty(ctx: &mut Context, lprc: Ptr<RECT>) -> bool {
    lprc.read(&ctx.memory)
        .is_none_or(|r| r.right <= r.left || r.bottom <= r.top)
}

#[win32_derive::dllexport]
pub fn InflateRect(ctx: &mut Context, lprc: Ptr<RECT>, dx: i32, dy: i32) -> bool {
    let Some(mut r) = lprc.read(&ctx.memory) else {
        return false;
    };
    r.left -= dx;
    r.right += dx;
    r.top -= dy;
    r.bottom += dy;
    lprc.write(&mut ctx.memory, r).is_some()
}

#[win32_derive::dllexport]
pub fn EqualRect(ctx: &mut Context, lprc1: Ptr<RECT>, lprc2: Ptr<RECT>) -> bool {
    match (lprc1.read(&ctx.memory), lprc2.read(&ctx.memory)) {
        (Some(a), Some(b)) => {
            a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
        }
        _ => false,
    }
}

/// CharUpperA: one character (high word zero) or a string in place.
#[win32_derive::dllexport]
pub fn CharUpperA(ctx: &mut Context, lpsz: u32) -> u32 {
    if lpsz >> 16 == 0 {
        return (lpsz as u8).to_ascii_uppercase() as u32;
    }
    let mut p = lpsz;
    loop {
        let c = ctx.memory.read::<u8>(p);
        if c == 0 {
            break;
        }
        ctx.memory.write::<u8>(p, c.to_ascii_uppercase());
        p += 1;
    }
    lpsz
}

/// CharNextA: the next character; the ANSI code page (GetACP: 1252) has no lead bytes, so one
/// byte on, and not past the terminator.
// Wine: dlls/kernelbase/string.c CharNextA, CharNextExA
#[win32_derive::dllexport]
pub fn CharNextA(ctx: &mut Context, lpsz: u32) -> u32 {
    if ctx.memory.read::<u8>(lpsz) == 0 {
        lpsz
    } else {
        lpsz.wrapping_add(1)
    }
}

/// Hooks are accepted and never called (id Tech 4's win_notaskkeys low-level keyboard hook).
#[win32_derive::dllexport]
pub fn SetWindowsHookExA(
    _ctx: &mut Context,
    idHook: i32,
    _lpfn: u32,
    _hmod: u32,
    _dwThreadId: u32,
) -> u32 {
    log::info!("SetWindowsHookExA({idHook}): accepted, not called");
    0x4800 + idHook as u32 + 2
}

#[win32_derive::dllexport]
pub fn RedrawWindow(
    _ctx: &mut Context,
    _hWnd: HWND,
    _lprcUpdate: u32,
    _hrgnUpdate: u32,
    _flags: u32,
) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn BringWindowToTop(_ctx: &mut Context, _hWnd: HWND) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn LockWindowUpdate(_ctx: &mut Context, _hWndLock: HWND) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn IsChild(_ctx: &mut Context, _hWndParent: HWND, _hWnd: HWND) -> bool {
    false
}

#[win32_derive::dllexport]
pub fn WindowFromPoint(_ctx: &mut Context, _x: i32, _y: i32) -> u32 {
    0
}

#[win32_derive::dllexport]
pub fn GetMessagePos(_ctx: &mut Context) -> u32 {
    0
}

/// A brush of the system color.
#[win32_derive::dllexport]
pub fn GetSysColorBrush(ctx: &mut Context, nIndex: i32) -> u32 {
    let c = super::GetSysColor(ctx, nIndex);
    let rgb = crate::gdi32::COLORREF::from_rgb(c as u8, (c >> 8) as u8, (c >> 16) as u8);
    crate::gdi32::CreateSolidBrush(ctx, rgb).to_raw()
}

/// RegisterClipboardFormatA: a format number per name (MFC registers its own at start-up).
#[win32_derive::dllexport]
pub fn RegisterClipboardFormatA(ctx: &mut Context, lpszFormat: u32) -> u32 {
    crate::kernel32::GlobalAddAtomA(ctx, lpszFormat) as u32
}
