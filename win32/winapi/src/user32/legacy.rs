//! user32 functions statically linked MFC and Win32 start-up code reach (Prey's engine, whose
//! id Tech 4 tools link MFC): rectangle helpers, hooks (installed: hooks.rs), redraws and
//! window queries answered for the one window there is.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

use super::HWND;
use crate::{Ptr, RECT};

// Wine: dlls/user32/uitools.c CopyRect
#[win32_derive::dllexport(nolock)]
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
#[win32_derive::dllexport(nolock)]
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

// Wine: dlls/user32/uitools.c IsRectEmpty
#[win32_derive::dllexport(nolock)]
pub fn IsRectEmpty(ctx: &mut Context, lprc: Ptr<RECT>) -> bool {
    lprc.read(&ctx.memory)
        .is_none_or(|r| r.right <= r.left || r.bottom <= r.top)
}

// Wine: dlls/user32/uitools.c InflateRect (FALSE for a NULL rect; 32-bit arithmetic)
#[win32_derive::dllexport(nolock)]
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

// Wine: dlls/user32/uitools.c EqualRect
#[win32_derive::dllexport(nolock)]
pub fn EqualRect(ctx: &mut Context, lprc1: Ptr<RECT>, lprc2: Ptr<RECT>) -> bool {
    match (lprc1.read(&ctx.memory), lprc2.read(&ctx.memory)) {
        (Some(a), Some(b)) => {
            a.left == b.left && a.top == b.top && a.right == b.right && a.bottom == b.bottom
        }
        _ => false,
    }
}

/// One ANSI (Windows-1252) byte through the default case map, as Wine's CharLowerBuffA and
/// CharUpperBuffA convert it: MultiByteToWideChar(CP_ACP), LCMapStringW's case map, then
/// WideCharToMultiByte(CP_ACP, 0). A mapping with no exact cp1252 byte keeps the original byte:
/// that flag-less conversion best-fits it back (0x83 'ƒ' -> U+0191 -> 0x83; Windows leaves 0x83
/// too), where '?' would stand only for a character with no best fit, and no cp1252 letter's
/// single-character case map is one.
pub(super) fn ansi_case(b: u8, lower: bool) -> u8 {
    let w = crate::kernel32::case_map(crate::kernel32::cp1252_to_unicode(b), lower);
    crate::kernel32::unicode_to_cp1252(w).unwrap_or(b)
}

/// CharLowerA/CharUpperA: one character (high word zero: IS_INTRESOURCE) mapped and returned,
/// or a string mapped in place. The string's length is measured first (Wine: strlen inside
/// __TRY), so a string running into unmapped memory changes nothing: ERROR_INVALID_PARAMETER,
/// NULL.
#[track_caller]
fn char_case_a(ctx: &mut Context, lpsz: u32, lower: bool, call: &str) -> u32 {
    if lpsz >> 16 == 0 {
        return ansi_case(lpsz as u8, lower) as u32;
    }
    let mut len: u32 = 0;
    loop {
        match crate::guest::user_bytes(&ctx.memory, lpsz.wrapping_add(len), 1) {
            Some([0]) => break,
            Some(_) => len = len.wrapping_add(1),
            None => {
                crate::guest::bad_pointer(call, lpsz.wrapping_add(len));
                crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
                return 0;
            }
        }
    }
    for i in 0..len {
        if let Some([b]) = crate::guest::user_bytes_mut(&mut ctx.memory, lpsz.wrapping_add(i), 1) {
            *b = ansi_case(*b, lower);
        }
    }
    lpsz
}

const ERROR_INVALID_PARAMETER: u32 = 87;

// Wine: dlls/kernelbase/string.c CharUpperA, CharUpperBuffA
#[win32_derive::dllexport(nolock)]
pub fn CharUpperA(ctx: &mut Context, lpsz: u32) -> u32 {
    char_case_a(ctx, lpsz, false, "CharUpperA")
}

// Wine: dlls/kernelbase/string.c CharLowerA, CharLowerBuffA
#[win32_derive::dllexport(nolock)]
pub fn CharLowerA(ctx: &mut Context, lpsz: u32) -> u32 {
    char_case_a(ctx, lpsz, true, "CharLowerA")
}

/// CharUpperW: single UTF-16 character when high word is 0, else in-place NUL-terminated
/// UTF-16 string uppercasing.
// Wine: dlls/kernelbase/string.c CharUpperW
#[win32_derive::dllexport]
pub fn CharUpperW(ctx: &mut Context, lpsz: u32) -> u32 {
    if lpsz >> 16 == 0 {
        return u32::from(crate::kernel32::case_map(lpsz as u16, false));
    }
    let mut at = lpsz;
    loop {
        let Some(bytes) = crate::guest::user_bytes_mut(&mut ctx.memory, at, 2) else {
            crate::guest::bad_pointer("CharUpperW", at);
            return 0;
        };
        let Ok(arr) = <[u8; 2]>::try_from(&*bytes) else {
            return 0;
        };
        let u = u16::from_le_bytes(arr);
        if u == 0 {
            break;
        }
        let mapped = crate::kernel32::case_map(u, false).to_le_bytes();
        for (d, s) in bytes.iter_mut().zip(mapped.iter()) {
            *d = *s;
        }
        at = at.wrapping_add(2);
    }
    lpsz
}

// provenance: wine-informed dlls/kernelbase/string.c CharLowerBuffA, CharUpperBuffA (LGPL-2.1-or-later)
/// CharLowerBuffA/CharUpperBuffA: `len` bytes mapped in place, NULs included (Wine: through
/// MultiByteToWideChar(CP_ACP), the Unicode case map and back; one byte per character in
/// Windows-1252). Returns the count mapped: `len`; 0 for a NULL buffer, and 0 with
/// ERROR_INVALID_PARAMETER for a zero length (MultiByteToWideChar refuses an empty source).
fn char_case_buff_a(ctx: &mut Context, lpsz: u32, len: u32, lower: bool, call: &str) -> u32 {
    if lpsz == 0 {
        return 0;
    }
    if len == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    // (Windows faults reading a bad buffer; nothing is mapped here.)
    let Some(bytes) = crate::guest::user_bytes_mut(&mut ctx.memory, lpsz, len as usize) else {
        crate::guest::bad_pointer(call, lpsz);
        return 0;
    };
    for b in bytes.iter_mut() {
        *b = ansi_case(*b, lower);
    }
    len
}

// provenance: wine-informed dlls/kernelbase/string.c CharLowerBuffW, CharUpperBuffW (LGPL-2.1-or-later)
/// CharLowerBuffW/CharUpperBuffW: `len` UTF-16 units mapped in place (Wine: LCMapStringW with
/// LCMAP_LOWERCASE/LCMAP_UPPERCASE); the same returns as the A functions.
fn char_case_buff_w(ctx: &mut Context, lpsz: u32, len: u32, lower: bool, call: &str) -> u32 {
    if lpsz == 0 {
        return 0;
    }
    if len == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let bytes = (len as usize).checked_mul(2);
    let Some(bytes) = bytes.and_then(|n| crate::guest::user_bytes_mut(&mut ctx.memory, lpsz, n))
    else {
        crate::guest::bad_pointer(call, lpsz);
        return 0;
    };
    let mut rest = bytes;
    while let Some((unit, tail)) = rest.split_first_chunk_mut::<2>() {
        let w = crate::kernel32::case_map(u16::from_le_bytes(*unit), lower);
        *unit = w.to_le_bytes();
        rest = tail;
    }
    len
}

// Wine: dlls/kernelbase/string.c CharLowerBuffA
#[win32_derive::dllexport(nolock)]
pub fn CharLowerBuffA(ctx: &mut Context, lpsz: u32, cchLength: u32) -> u32 {
    char_case_buff_a(ctx, lpsz, cchLength, true, "CharLowerBuffA")
}

// Wine: dlls/kernelbase/string.c CharUpperBuffA
#[win32_derive::dllexport(nolock)]
pub fn CharUpperBuffA(ctx: &mut Context, lpsz: u32, cchLength: u32) -> u32 {
    char_case_buff_a(ctx, lpsz, cchLength, false, "CharUpperBuffA")
}

// Wine: dlls/kernelbase/string.c CharLowerBuffW
#[win32_derive::dllexport(nolock)]
pub fn CharLowerBuffW(ctx: &mut Context, lpsz: u32, cchLength: u32) -> u32 {
    char_case_buff_w(ctx, lpsz, cchLength, true, "CharLowerBuffW")
}

// Wine: dlls/kernelbase/string.c CharUpperBuffW
#[win32_derive::dllexport(nolock)]
pub fn CharUpperBuffW(ctx: &mut Context, lpsz: u32, cchLength: u32) -> u32 {
    char_case_buff_w(ctx, lpsz, cchLength, false, "CharUpperBuffW")
}

// provenance: wine-informed dlls/kernelbase/string.c CharPrevExA (own structure: Wine walks
// forward from lpStart with CharNextExA; this looks back from lpCurrentChar)
/// CharPrevExA: the character before `lpCurrentChar`, searching back from it (it is taken not
/// to be a double-byte character's trail byte): itself at or before `lpStart`; two bytes back
/// when the byte two back leads a double-byte character in `CodePage`; else one byte back.
// Wine: dlls/kernelbase/string.c CharPrevExA
#[win32_derive::dllexport(nolock)]
pub fn CharPrevExA(
    ctx: &mut Context,
    CodePage: u32,
    lpStart: u32,
    lpCurrentChar: u32,
    _dwFlags: u32,
) -> u32 {
    if lpCurrentChar <= lpStart {
        return lpCurrentChar;
    }
    if lpCurrentChar.wrapping_sub(lpStart) >= 2 {
        let at = lpCurrentChar.wrapping_sub(2);
        let Some(&[b]) = crate::guest::user_bytes(&ctx.memory, at, 1) else {
            crate::guest::bad_pointer("CharPrevExA", at);
            return 0;
        };
        // (CodePage is a WORD in a 4-byte stack slot.)
        if crate::kernel32::IsDBCSLeadByteEx(ctx, CodePage & 0xffff, b as u32) {
            return at;
        }
    }
    lpCurrentChar.wrapping_sub(1)
}

// Wine: dlls/kernelbase/string.c CharPrevA (CharPrevExA in CP_ACP)
#[win32_derive::dllexport(nolock)]
pub fn CharPrevA(ctx: &mut Context, lpStart: u32, lpCurrentChar: u32) -> u32 {
    CharPrevExA(ctx, 0, lpStart, lpCurrentChar, 0)
}

/// CharNextA: the next character; the ANSI code page (GetACP: 1252) has no lead bytes, so one
/// byte on, and not past the terminator.
// Wine: dlls/kernelbase/string.c CharNextA, CharNextExA
#[win32_derive::dllexport(nolock)]
pub fn CharNextA(ctx: &mut Context, lpsz: u32) -> u32 {
    if ctx.memory.read::<u8>(lpsz) == 0 {
        lpsz
    } else {
        lpsz.wrapping_add(1)
    }
}

/// CharNextW: advances by one UTF-16 code unit unless already pointing at NUL.
// Wine: dlls/kernelbase/string.c CharNextW
#[win32_derive::dllexport]
pub fn CharNextW(ctx: &mut Context, lpsz: u32) -> u32 {
    let Some(bytes) = crate::guest::user_bytes(&ctx.memory, lpsz, 2) else {
        return lpsz;
    };
    let Ok(arr) = <[u8; 2]>::try_from(bytes) else {
        return lpsz;
    };
    if u16::from_le_bytes(arr) == 0 {
        lpsz
    } else {
        lpsz.wrapping_add(2)
    }
}

/// InternalGetWindowIcon (a Windows 10 export; Wine: dlls/win32u/window.c
/// NtUserInternalGetWindowIcon): returns a copy of the window's icon, its class's, or a
/// default icon; 0 + ERROR_INVALID_WINDOW_HANDLE / ERROR_INVALID_PARAMETER on invalid args.
#[win32_derive::dllexport(nolock)]
pub fn InternalGetWindowIcon(ctx: &mut Context, hwnd: HWND, iconType: u32) -> u32 {
    const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;
    const ICON_SMALL: u32 = 0;
    const ICON_BIG: u32 = 1;
    const ICON_SMALL2: u32 = 2;
    if !super::wnd::is_window(hwnd.to_raw()) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return 0;
    }
    if !matches!(iconType, ICON_SMALL | ICON_BIG | ICON_SMALL2) {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    super::cursoricon::internal_get_window_icon(ctx, hwnd.to_raw(), iconType)
}

/// Wine: dlls/win32u/hook.c NtUserSetWindowsHookEx and server/hook.c set_hook: the checks a
/// hook must pass. Then the hook joins its chain (hooks.rs). Only WH_CBT hooks, and WH_MOUSE_LL
/// hooks for injected mouse input, are called so far; others are accepted and never called (id
/// Tech 4's win_notaskkeys low-level keyboard hook): faked.
fn set_windows_hook(
    id: i32,
    proc_: u32,
    hmod: u32,
    tid: u32,
    cur: u32,
    unicode: bool,
    func: &str,
) -> u32 {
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
    const WH_CBT: i32 = 5;
    if id == WH_CBT {
        log::info!("{func}({id}): accepted");
        // (Wine's win32u calls WH_CBT hooks for HCBT_ACTIVATE, HCBT_SETFOCUS, HCBT_MINMAX,
        // HCBT_MOVESIZE, HCBT_CLICKSKIPPED, HCBT_KEYSKIPPED, HCBT_QS and HCBT_CREATEWND /
        // DESTROYWND / SYSCOMMAND; the last three and HCBT_ACTIVATE are called here.)
        crate::faked::faked!(
            "user32",
            "SetWindowsHookEx(WH_CBT): only HCBT_CREATEWND, HCBT_DESTROYWND, HCBT_SYSCOMMAND and HCBT_ACTIVATE are delivered (no HCBT_SETFOCUS, MINMAX, MOVESIZE, CLICKSKIPPED, KEYSKIPPED, QS)"
        );
    } else if id == WH_MOUSE_LL {
        log::info!("{func}({id}): accepted");
        // (input.rs inject_mouse calls it for mouse_event and SendInput mouse input.)
        crate::faked::faked!(
            "user32",
            "SetWindowsHookEx(WH_MOUSE_LL): called for injected mouse input only, not for the host's mouse"
        );
    } else if id == WH_KEYBOARD_LL {
        // (llkeys.rs calls it for the host's keys and injected ones.)
        log::info!("{func}({id}): accepted");
    } else {
        log::info!("{func}({id}): accepted, not called");
        crate::faked::faked!(
            "user32",
            "SetWindowsHookEx: a hook other than WH_CBT, WH_KEYBOARD_LL or WH_MOUSE_LL is accepted and never called"
        );
    }
    match super::hooks::install(id, proc_, tid, cur, unicode) {
        Some(handle) => handle,
        // (64K hooks installed at once.)
        None => {
            crate::kernel32::set_last_error(8); // ERROR_NOT_ENOUGH_MEMORY
            0
        }
    }
}

// Wine: dlls/user32/hook.c SetWindowsHookExA
#[win32_derive::dllexport(nolock)]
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
        false,
        "SetWindowsHookExA",
    )
}

// Wine: dlls/user32/hook.c SetWindowsHookExW
#[win32_derive::dllexport(nolock)]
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
        true,
        "SetWindowsHookExW",
    )
}

/// Wine: dlls/win32u/hook.c NtUserUnhookWindowsHookEx: an unknown hook is FALSE with
/// ERROR_INVALID_HOOK_HANDLE.
#[win32_derive::dllexport(nolock)]
pub fn UnhookWindowsHookEx(_ctx: &mut Context, hhk: u32) -> bool {
    if super::hooks::remove(hhk) {
        return true;
    }
    crate::kernel32::set_last_error(1404); // ERROR_INVALID_HOOK_HANDLE
    false
}

/// Wine: dlls/user32/hook.c CallNextHookEx (win32u NtUserCallNextHookEx): the next hook's
/// result, 0 when there is none (hooks.rs call_next; the handle passed is ignored, as Wine's).
#[allow(dead_code)]
pub fn CallNextHookEx(ctx: &mut Context, _hhk: u32, nCode: i32, wParam: u32, lParam: u32) -> u32 {
    super::hooks::call_next(ctx, nCode, wParam, lParam)
}

/// Wine: dlls/win32u/dce.c NtUserRedrawWindow (paint.rs redraw).
#[win32_derive::dllexport(nolock)]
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
#[win32_derive::dllexport(nolock)]
pub fn BringWindowToTop(ctx: &mut Context, hWnd: HWND) -> bool {
    const SWP_NOSIZE: u32 = 0x1;
    const SWP_NOMOVE: u32 = 0x2;
    super::SetWindowPos(ctx, hWnd, 0, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE)
}

/// Wine: dlls/win32u/dce.c NtUserLockWindowUpdate: NULL unlocks (TRUE); locking succeeds only
/// while no window is locked. (Wine's is a partial stub too: a locked window still paints.)
/// A handle that isn't a window takes the lock as Wine's does (no Microsoft record says
/// otherwise).
#[win32_derive::dllexport(nolock)]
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

#[win32_derive::dllexport(nolock)]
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
#[win32_derive::dllexport(nolock)]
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
#[win32_derive::dllexport(nolock)]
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
        // A character (high word zero), and a string running to 4 GB - 1 with no terminator:
        // no overflow; Wine's strlen faults inside __TRY: NULL, ERROR_INVALID_PARAMETER, the
        // string unchanged.
        assert_eq!(CharUpperA(&mut ctx, b'q' as u32), b'Q' as u32);
        ctx.memory.write::<u8>(u32::MAX, b'z');
        assert_eq!(CharUpperA(&mut ctx, u32::MAX), 0);
        assert_eq!(crate::kernel32::GetLastError(&mut ctx), 87);
        assert_eq!(ctx.memory.read::<u8>(u32::MAX), b'z');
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
