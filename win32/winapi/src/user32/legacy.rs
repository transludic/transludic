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

// Wine: dlls/user32/uitools.c InflateRect (FALSE for a NULL rect; 32-bit arithmetic)
#[win32_derive::dllexport]
pub fn InflateRect(ctx: &mut Context, lprc: Ptr<RECT>, dx: i32, dy: i32) -> bool {
    let Some(mut r) = lprc.read(&ctx.memory) else {
        return false;
    };
    // Wrapping, as Windows' 32-bit arithmetic (Wine's InflateRect).
    r.left = r.left.wrapping_sub(dx);
    r.right = r.right.wrapping_add(dx);
    r.top = r.top.wrapping_sub(dy);
    r.bottom = r.bottom.wrapping_add(dy);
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
// Wine: dlls/kernelbase/string.c CharUpperA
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
        // A string running to the top of the address space ends there.
        let Some(next) = p.checked_add(1) else { break };
        p = next;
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
// Wine: dlls/user32/hook.c SetWindowsHookExA (hooks are installed and called there; here never
// called: faked)
#[win32_derive::dllexport]
pub fn SetWindowsHookExA(
    _ctx: &mut Context,
    idHook: i32,
    _lpfn: u32,
    _hmod: u32,
    _dwThreadId: u32,
) -> u32 {
    log::info!("SetWindowsHookExA({idHook}): accepted, not called");
    crate::faked::faked!(
        "user32",
        "SetWindowsHookExA: the hook is accepted and never called"
    );
    // A handle per hook type (WH_MIN is -1): never 0, which would be a failure.
    0x4802u32.wrapping_add(idHook as u32).max(1)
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

/// RegisterClipboardFormatA: a format number per name (MFC registers its own at start-up), an
/// atom of the user atom table, as RegisterWindowMessage's (not the global atom table's: user32
/// tests clipboard.c test_RegisterClipboardFormatA). Wine: dlls/user32/clipboard.c
/// RegisterClipboardFormatA -> RegisterClipboardFormatW (NtAddAtom).
#[win32_derive::dllexport]
pub fn RegisterClipboardFormatA(ctx: &mut Context, lpszFormat: u32) -> u32 {
    // (NULL converts to an empty string: ERROR_INVALID_NAME, as "".)
    let name = if lpszFormat == 0 {
        String::new()
    } else {
        ctx.memory.read_str(lpszFormat).to_string()
    };
    super::user_atom(&name).map_or(0, u32::from)
}

#[cfg(test)]
mod edge_tests {
    use super::*;

    /// InflateRect by amounts that overflow wraps as Windows' 32-bit arithmetic; CharUpperA of a
    /// string at the top of the address space stops there; SetWindowsHookExA of any hook type
    /// returns a handle that isn't 0.
    #[test]
    fn rects_strings_hooks_at_edges() {
        let mut ctx = crate::test_util::context();
        let r = Ptr::<RECT>::new(0x2000);
        r.write(
            &mut ctx.memory,
            RECT {
                left: i32::MIN,
                top: i32::MIN,
                right: i32::MAX,
                bottom: i32::MAX,
            },
        );
        assert!(InflateRect(&mut ctx, Ptr::new(0x2000), i32::MAX, i32::MIN));
        let r = r.read(&ctx.memory).unwrap();
        assert_eq!(r.left, i32::MIN.wrapping_sub(i32::MAX));
        assert_eq!(r.bottom, i32::MAX.wrapping_add(i32::MIN));
        // A character (high word zero), and a string whose last byte is at 4 GB - 1.
        assert_eq!(CharUpperA(&mut ctx, b'q' as u32), b'Q' as u32);
        ctx.memory.write::<u8>(u32::MAX, b'z');
        assert_eq!(CharUpperA(&mut ctx, u32::MAX), u32::MAX);
        assert_eq!(ctx.memory.read::<u8>(u32::MAX), b'Z');
        for id in [i32::MIN, -0x4802, -1, 0, 14, i32::MAX] {
            assert_ne!(SetWindowsHookExA(&mut ctx, id, 0, 0, 0), 0, "{id}");
        }
    }
}
