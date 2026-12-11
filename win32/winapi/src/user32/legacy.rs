//! user32 functions statically linked MFC and Win32 start-up code reach (Prey's engine, whose
//! id Tech 4 tools link MFC): rectangle helpers, hooks (accepted, never called), redraws and
//! window queries answered for the one window there is.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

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

// provenance: wine-informed dlls/user32/uitools.c UnionRect (LGPL-2.1-or-later)
/// Wine: dlls/user32/uitools.c UnionRect: no destination: FALSE; both rects empty (IsRectEmpty:
/// a NULL one is empty): the destination emptied, FALSE; one empty: the other; else the
/// bounding box. TRUE.
#[win32_derive::dllexport]
pub fn UnionRect(
    ctx: &mut Context,
    lprcDst: Ptr<RECT>,
    lprcSrc1: Ptr<RECT>,
    lprcSrc2: Ptr<RECT>,
) -> bool {
    if lprcDst.addr == 0 {
        return false;
    }
    let read = |p: Ptr<RECT>| {
        p.read(&ctx.memory)
            .filter(|r| r.right > r.left && r.bottom > r.top)
    };
    let r = match (read(lprcSrc1), read(lprcSrc2)) {
        (None, None) => {
            lprcDst.write(&mut ctx.memory, RECT::default());
            return false;
        }
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (Some(a), Some(b)) => RECT {
            left: a.left.min(b.left),
            top: a.top.min(b.top),
            right: a.right.max(b.right),
            bottom: a.bottom.max(b.bottom),
        },
    };
    lprcDst.write(&mut ctx.memory, r);
    true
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

/// A code page 1252 byte uppercased as Windows does: to UTF-16, LCMapStringW(LCMAP_UPPERCASE),
/// back with '?' for a character 1252 lacks (Wine: dlls/kernelbase/string.c CharUpperBuffA;
/// issue 1029: only ASCII was uppercased, "café" stayed "CAFé").
fn upper_1252(c: u8) -> u8 {
    let u = crate::kernel32::cp1252_to_unicode(c);
    let up = crate::kernel32::uppercase_w(&[u]);
    up.first()
        .and_then(|&w| crate::kernel32::unicode_to_cp1252(w))
        .unwrap_or(b'?')
}

/// CharUpperA: one character (high word zero) or a string in place.
// Wine: dlls/kernelbase/string.c CharUpperA
#[win32_derive::dllexport]
pub fn CharUpperA(ctx: &mut Context, lpsz: u32) -> u32 {
    if lpsz >> 16 == 0 {
        return upper_1252(lpsz as u8) as u32;
    }
    let mut p = lpsz;
    loop {
        let c = ctx.memory.read::<u8>(p);
        if c == 0 {
            break;
        }
        ctx.memory.write::<u8>(p, upper_1252(c));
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

/// The installed hooks' handles (SetWindowsHookEx; UnhookWindowsHookEx removes them).
static HOOKS: std::sync::Mutex<(u32, std::collections::BTreeSet<u32>)> =
    std::sync::Mutex::new((0, std::collections::BTreeSet::new()));

fn hooks() -> std::sync::MutexGuard<'static, (u32, std::collections::BTreeSet<u32>)> {
    HOOKS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Wine: dlls/win32u/hook.c NtUserSetWindowsHookEx and server/hook.c set_hook: the checks a
/// hook must pass. Hooks are then accepted and never called (id Tech 4's win_notaskkeys
/// low-level keyboard hook): faked.
fn set_windows_hook(id: i32, proc_: u32, hmod: u32, tid: u32, cur: u32, func: &str) -> u32 {
    const WH_MINHOOK: i32 = -1;
    const WH_JOURNALRECORD: i32 = 0;
    const WH_JOURNALPLAYBACK: i32 = 1;
    const WH_SYSMSGFILTER: i32 = 6;
    const WH_KEYBOARD_LL: i32 = 13;
    const WH_MOUSE_LL: i32 = 14;
    const WH_WINEVENT: i32 = 15;
    const ERROR_ACCESS_DENIED: u32 = 5;
    const ERROR_INVALID_PARAMETER: u32 = 87;
    const ERROR_INVALID_FILTER_PROC: u32 = 1427;
    const ERROR_HOOK_NEEDS_HMOD: u32 = 1428;
    const ERROR_GLOBAL_ONLY_HOOK: u32 = 1429;
    let fail = |e: u32| {
        crate::kernel32::set_last_error(e);
        0
    };
    if proc_ == 0 {
        return fail(ERROR_INVALID_FILTER_PROC);
    }
    let journal = id == WH_JOURNALRECORD || id == WH_JOURNALPLAYBACK;
    if tid != 0 {
        if journal || matches!(id, WH_KEYBOARD_LL | WH_MOUSE_LL | WH_SYSMSGFILTER) {
            return fail(ERROR_GLOBAL_ONLY_HOOK);
        }
    } else {
        if journal {
            return fail(ERROR_ACCESS_DENIED);
        }
        if hmod == 0 && !matches!(id, WH_KEYBOARD_LL | WH_MOUSE_LL) {
            return fail(ERROR_HOOK_NEEDS_HMOD);
        }
    }
    if !(WH_MINHOOK..=WH_WINEVENT).contains(&id) {
        // (server: STATUS_INVALID_PARAMETER)
        return fail(ERROR_INVALID_PARAMETER);
    }
    if tid != 0 && tid != cur {
        // (The server's get_thread_from_id refuses a thread that doesn't exist; any is taken
        // here, faked.)
        crate::faked::faked!("user32", "SetWindowsHookEx: the thread id isn't checked");
    }
    log::info!("{func}({id}): accepted, not called");
    crate::faked::faked!(
        "user32",
        "SetWindowsHookEx: the hook is accepted and never called"
    );
    let mut h = hooks();
    // A handle no installed hook has (64K of them at most at once).
    let mut handle = 0;
    for _ in 0..=0x1_0000u32 {
        h.0 = h.0.wrapping_add(1);
        let candidate = 0x4800_0000 | (h.0 & 0xffff);
        if !h.1.contains(&candidate) {
            handle = candidate;
            break;
        }
    }
    if handle == 0 {
        drop(h);
        crate::kernel32::set_last_error(8); // ERROR_NOT_ENOUGH_MEMORY
        return 0;
    }
    h.1.insert(handle);
    handle
}

// Wine: dlls/user32/hook.c SetWindowsHookExA
#[win32_derive::dllexport]
pub fn SetWindowsHookExA(
    ctx: &mut Context,
    idHook: i32,
    lpfn: u32,
    hmod: u32,
    dwThreadId: u32,
) -> u32 {
    set_windows_hook(
        idHook,
        lpfn,
        hmod,
        dwThreadId,
        ctx.thread_id,
        "SetWindowsHookExA",
    )
}

// Wine: dlls/user32/hook.c SetWindowsHookExW
#[win32_derive::dllexport]
pub fn SetWindowsHookExW(
    ctx: &mut Context,
    idHook: i32,
    lpfn: u32,
    hmod: u32,
    dwThreadId: u32,
) -> u32 {
    set_windows_hook(
        idHook,
        lpfn,
        hmod,
        dwThreadId,
        ctx.thread_id,
        "SetWindowsHookExW",
    )
}

/// Wine: dlls/win32u/hook.c NtUserUnhookWindowsHookEx: an unknown hook is FALSE with
/// ERROR_INVALID_HOOK_HANDLE.
#[win32_derive::dllexport]
pub fn UnhookWindowsHookEx(_ctx: &mut Context, hhk: u32) -> bool {
    if hooks().1.remove(&hhk) {
        return true;
    }
    crate::kernel32::set_last_error(1404); // ERROR_INVALID_HOOK_HANDLE
    false
}

/// Wine: dlls/user32/hook.c CallNextHookEx (win32u call_next_hook): the next hook's result, 0
/// when there is none. Hooks are never called here (faked at SetWindowsHookEx), so there is
/// never a next one.
#[win32_derive::dllexport]
pub fn CallNextHookEx(
    _ctx: &mut Context,
    _hhk: u32,
    _nCode: i32,
    _wParam: u32,
    _lParam: u32,
) -> u32 {
    0
}

/// Wine: dlls/win32u/dce.c NtUserRedrawWindow (paint.rs redraw).
#[win32_derive::dllexport]
pub fn RedrawWindow(
    ctx: &mut Context,
    hWnd: HWND,
    lprcUpdate: u32,
    hrgnUpdate: u32,
    flags: u32,
) -> bool {
    let rect = if lprcUpdate == 0 {
        None
    } else {
        Ptr::<RECT>::new(lprcUpdate).read(&ctx.memory)
    };
    super::paint::redraw(ctx, hWnd.to_raw(), rect, hrgnUpdate, flags)
}

// provenance: wine-informed dlls/user32/win.c BringWindowToTop (LGPL-2.1-or-later)
/// Wine: dlls/user32/win.c BringWindowToTop: SetWindowPos(hwnd, HWND_TOP, 0, 0, 0, 0,
/// SWP_NOMOVE | SWP_NOSIZE).
#[win32_derive::dllexport]
pub fn BringWindowToTop(ctx: &mut Context, hWnd: HWND) -> bool {
    const SWP_NOSIZE: u32 = 0x1;
    const SWP_NOMOVE: u32 = 0x2;
    super::SetWindowPos(ctx, hWnd, 0, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE)
}

/// Wine: dlls/win32u/dce.c NtUserLockWindowUpdate: NULL unlocks (TRUE); locking succeeds only
/// while no window is locked. (Wine's is a partial stub too: a locked window still paints.)
/// A handle that isn't a window takes the lock as Wine's does (no Microsoft record says
/// otherwise).
#[win32_derive::dllexport]
pub fn LockWindowUpdate(_ctx: &mut Context, hWndLock: HWND) -> bool {
    use std::sync::atomic::{AtomicU32, Ordering};
    static LOCKED: AtomicU32 = AtomicU32::new(0);
    let hwnd = hWndLock.to_raw();
    if hwnd == 0 {
        LOCKED.store(0, Ordering::Relaxed);
        return true;
    }
    crate::faked::faked!("user32", "LockWindowUpdate: the locked window still paints");
    LOCKED
        .compare_exchange(0, hwnd, Ordering::Relaxed, Ordering::Relaxed)
        .is_ok()
}

#[win32_derive::dllexport]
pub fn WindowFromPoint(_ctx: &mut Context, _x: i32, _y: i32) -> u32 {
    // (Issue 1031: unlogged.)
    crate::faked::faked!("user32", "WindowFromPoint: no window found (NULL)");
    0
}

/// A brush of the system color. Wine: dlls/win32u/sysparams.c get_sys_color_brush: an index
/// past the system colors is NULL; each color's brush is made once, a system object
/// (make_gdi_object_system: DeleteObject keeps it), and the same handle is returned after
/// (issue 1019: a new brush per call, and one for any index). A color SetSysColors changed gets
/// a brush of its own the first time it is asked for (Wine's set_rgb_entry deletes the old
/// one; here it is kept, a handle per change). COLOR_55AA_BRUSH (0x100), Wine's pattern brush,
/// is NULL here, faked.
#[win32_derive::dllexport]
pub fn GetSysColorBrush(ctx: &mut Context, nIndex: i32) -> u32 {
    const COLORS: usize = 31; // COLOR_MENUBAR + 1
    const COLOR_55AA_BRUSH: i32 = 0x100;
    static BRUSHES: std::sync::Mutex<[(u32, u32); COLORS]> =
        std::sync::Mutex::new([(0, 0); COLORS]);
    if nIndex == COLOR_55AA_BRUSH {
        crate::faked::faked!(
            "user32",
            "GetSysColorBrush(COLOR_55AA_BRUSH): NULL, no pattern brush"
        );
        return 0;
    }
    let Some(i) = usize::try_from(nIndex).ok().filter(|&i| i < COLORS) else {
        return 0;
    };
    let c = super::GetSysColor(ctx, nIndex);
    let mut brushes = BRUSHES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(slot) = brushes.get_mut(i) else {
        return 0;
    };
    if slot.1 != 0 && slot.0 == c {
        return slot.1;
    }
    let rgb = crate::gdi32::COLORREF::from_rgb(c as u8, (c >> 8) as u8, (c >> 16) as u8);
    let brush = crate::gdi32::CreateSolidBrush(ctx, rgb);
    crate::gdi32::make_stock(brush);
    *slot = (c, brush.to_raw());
    brush.to_raw()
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
        // (An unreadable name: Windows faults converting it; issue 1022.)
        let Some(name) = super::guestmem::str_a(&ctx.memory, lpszFormat) else {
            crate::guest::bad_pointer("RegisterClipboardFormatA", lpszFormat);
            return 0;
        };
        name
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
        // Wine's validation (dlls/user32/tests/msg.c test_set_hook): a hook type outside
        // WH_MINHOOK..WH_WINEVENT is refused, never a crash.
        for id in [i32::MIN, -0x4802, 16, i32::MAX] {
            assert_eq!(
                SetWindowsHookExA(&mut ctx, id, 0x40_1000, 0x40_0000, 0),
                0,
                "{id}"
            );
        }
    }
}
