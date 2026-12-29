//! user32 functions MFC code reaches (Hitman: Blood Money's encvag.dll and id Tech 4's tools;
//! the strict import gate flagged them): deferred window positions, scroll bar state, the menu
//! check mark's size, DDE lParam packing. What isn't drawn here (scroll bars, gray strings) is
//! logged with faked!.
// provenance-default: wine-informed dlls/user32/win.c, dlls/win32u/scroll.c, dlls/user32/dde_misc.c

use runtime::Context;

use crate::{Ptr, RECT, user32::HWND};

/// Wine: dlls/win32u/window.c NtUserBeginDeferWindowPos: a negative count is
/// ERROR_INVALID_PARAMETER and NULL; else a handle the positions are added to.
#[win32_derive::dllexport(nolock)]
pub fn BeginDeferWindowPos(_ctx: &mut Context, nNumWindows: i32) -> u32 {
    if nNumWindows < 0 {
        crate::kernel32::set_last_error(87);
        return 0;
    }
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    0xe_0000 | (NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) & 0xffff)
}

/// Wine: dlls/win32u/window.c NtUserDeferWindowPosAndBand: the position kept for
/// EndDeferWindowPos (NULL for a window that isn't one). Here it is applied at once (faked:
/// the windows move one by one, not together).
#[win32_derive::dllexport(nolock)]
pub fn DeferWindowPos(
    ctx: &mut Context,
    hWinPosInfo: u32,
    hWnd: HWND,
    hWndInsertAfter: u32,
    x: i32,
    y: i32,
    cx: i32,
    cy: i32,
    uFlags: u32,
) -> u32 {
    if hWinPosInfo == 0 || !super::wnd::is_window(hWnd.to_raw()) {
        crate::kernel32::set_last_error(1400); // ERROR_INVALID_WINDOW_HANDLE
        return 0;
    }
    crate::faked::faked!(
        "user32",
        "DeferWindowPos: applied at once, not together at EndDeferWindowPos"
    );
    super::SetWindowPos(ctx, hWnd, hWndInsertAfter, x, y, cx, cy, uFlags);
    hWinPosInfo
}

/// Wine: dlls/win32u/window.c NtUserEndDeferWindowPos: TRUE (the positions were applied by
/// DeferWindowPos here); FALSE for NULL.
#[win32_derive::dllexport(nolock)]
pub fn EndDeferWindowPos(_ctx: &mut Context, hWinPosInfo: u32) -> bool {
    hWinPosInfo != 0
}

/// Dialogs here have no controls: no next tab item (faked: NULL).
#[win32_derive::dllexport(nolock)]
pub fn GetNextDlgTabItem(_ctx: &mut Context, _hDlg: HWND, _hCtl: HWND, _bPrevious: bool) -> HWND {
    crate::faked::faked!(
        "user32",
        "GetNextDlgTabItem: dialogs have no controls (NULL)"
    );
    HWND::null()
}

/// Wine: dlls/user32/text.c GrayStringA (draws the string grayed, through the callback or
/// TextOut). Not drawn here: FALSE (faked).
#[win32_derive::dllexport(nolock)]
pub fn GrayStringA(
    _ctx: &mut Context,
    _hDC: u32,
    _hBrush: u32,
    _lpOutputFunc: u32,
    _lpData: u32,
    _nCount: i32,
    _x: i32,
    _y: i32,
    _nWidth: i32,
    _nHeight: i32,
) -> bool {
    crate::faked::faked!("user32", "GrayStringA: nothing drawn (FALSE)");
    false
}

/// A scroll bar's state: (hwnd, bar) -> (min, max, page, pos). Wine: dlls/win32u/scroll.c
/// (SCROLLBAR_INFO), the defaults 0..100, page 0, pos 0.
static SCROLL: std::sync::Mutex<Vec<((u32, i32), [i32; 4])>> = std::sync::Mutex::new(Vec::new());
/// Per-bar EnableScrollBar arrow flags (`ESB_*`, 0..=3).
static SCROLL_FLAGS: std::sync::Mutex<Vec<((u32, i32), u32)>> = std::sync::Mutex::new(Vec::new());

/// A destroyed window's scroll bars go with it.
pub(crate) fn forget_scroll_bars(hwnd: u32) {
    SCROLL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|((h, _), _)| *h != hwnd);
    SCROLL_FLAGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|((h, _), _)| *h != hwnd);
}

fn scroll_bar<R>(hwnd: HWND, bar: i32, f: impl FnOnce(&mut [i32; 4]) -> R) -> Option<R> {
    // SB_HORZ, SB_VERT, SB_CTL.
    if !(0..=2).contains(&bar) || !super::wnd::is_window(hwnd.to_raw()) {
        crate::kernel32::set_last_error(1400);
        return None;
    }
    crate::faked::faked!(
        "user32",
        "scroll bars: their state is kept, nothing is drawn"
    );
    let mut all = SCROLL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let key = (hwnd.to_raw(), bar);
    let i = match all.iter().position(|(k, _)| *k == key) {
        Some(i) => i,
        None => {
            // A window's bars start at 0..100 (Wine: get_scroll_info_ptr's defaults); a scroll
            // bar control's at 0..0 (create_scroll_bar callocs its state).
            let max = if bar == SB_CTL { 0 } else { 100 };
            all.push((key, [0, max, 0, 0]));
            all.len().saturating_sub(1)
        }
    };
    all.get_mut(i).map(|(_, s)| f(s))
}

const SB_CTL: i32 = 2;
const SIF_RANGE: u32 = 0x1;
const SIF_PAGE: u32 = 0x2;
const SIF_POS: u32 = 0x4;
const SIF_DISABLENOSCROLL: u32 = 0x8;
const SIF_TRACKPOS: u32 = 0x10;
const SIF_RETURNPREV: u32 = 0x1000;

/// A scroll bar's new state `[min, max, page, pos]` after a SetScrollInfo with `mask`; the new
/// position, or with SIF_RETURNPREV the previous one. Wine: dlls/win32u/scroll.c
/// set_scroll_info's rules: a range that is inverted or 0x80000000 wide or more is (0, 0); the
/// page is within 0..=the range's size; the position within min..=the last full page's start.
fn set_scroll(s: &mut [i32; 4], mask: u32, min: i32, max: i32, page: i32, pos: i32) -> i32 {
    let [old_min, old_max, old_page, old_pos] = *s;
    let width = i64::from(max).saturating_sub(i64::from(min));
    let range_ok = (0..0x8000_0000).contains(&width);
    let (lo, hi) = match (mask & SIF_RANGE != 0, range_ok) {
        (false, _) => (old_min, old_max),
        (true, true) => (min, max),
        (true, false) => (0, 0),
    };
    let want_page = if mask & SIF_PAGE != 0 { page } else { old_page };
    let want_pos = if mask & SIF_POS != 0 { pos } else { old_pos };
    let span = i64::from(hi)
        .saturating_sub(i64::from(lo))
        .saturating_add(1);
    let new_page = i32::try_from(i64::from(want_page).max(0).min(span)).unwrap_or(i32::MAX);
    let last = i64::from(hi)
        .saturating_sub(i64::from(new_page.max(1)))
        .saturating_add(1);
    let new_pos = i32::try_from(i64::from(want_pos).min(last).max(i64::from(lo))).unwrap_or(lo);
    *s = [lo, hi, new_page, new_pos];
    if mask & SIF_RETURNPREV != 0 {
        old_pos
    } else {
        new_pos
    }
}

/// Wine: dlls/user32/scroll.c GetScrollPos.
#[win32_derive::dllexport(nolock)]
pub fn GetScrollPos(_ctx: &mut Context, hWnd: HWND, nBar: i32) -> i32 {
    scroll_bar(hWnd, nBar, |s| s[3]).unwrap_or(0)
}

/// Wine: dlls/win32u/scroll.c NtUserSetScrollPos (set_scroll_info SIF_POS | SIF_RETURNPREV):
/// the previous position; the new one clamped.
#[win32_derive::dllexport(nolock)]
pub fn SetScrollPos(_ctx: &mut Context, hWnd: HWND, nBar: i32, nPos: i32, _bRedraw: bool) -> i32 {
    scroll_bar(hWnd, nBar, |s| {
        set_scroll(s, SIF_POS | SIF_RETURNPREV, 0, 0, 0, nPos)
    })
    .unwrap_or(0)
}

/// Wine: dlls/user32/scroll.c SetScrollRange: set_scroll_info SIF_RANGE (an inverted range
/// becomes (0, 0)) and TRUE. Microsoft documents that nMaxPos - nMinPos must not be more than
/// MAXLONG: a wider range is FALSE, ERROR_INVALID_SCROLLBAR_RANGE (1448), nothing set
/// (Microsoft first; Wine sets (0, 0) there too).
#[win32_derive::dllexport(nolock)]
pub fn SetScrollRange(
    _ctx: &mut Context,
    hWnd: HWND,
    nBar: i32,
    nMinPos: i32,
    nMaxPos: i32,
    _bRedraw: bool,
) -> bool {
    const ERROR_INVALID_SCROLLBAR_RANGE: u32 = 1448;
    if i64::from(nMaxPos).saturating_sub(i64::from(nMinPos)) > i64::from(i32::MAX) {
        crate::kernel32::set_last_error(ERROR_INVALID_SCROLLBAR_RANGE);
        return false;
    }
    let _ = scroll_bar(hWnd, nBar, |s| {
        set_scroll(s, SIF_RANGE, nMinPos, nMaxPos, 0, 0)
    });
    true
}

/// Wine: dlls/user32/scroll.c GetScrollRange: reads [min, max] for `nBar` (0..0 if the window
/// has no scroll info for that bar; FALSE + ERROR_INVALID_WINDOW_HANDLE for an invalid window).
#[win32_derive::dllexport]
pub fn GetScrollRange(
    ctx: &mut Context,
    hWnd: HWND,
    nBar: i32,
    lpMinPos: Ptr<i32>,
    lpMaxPos: Ptr<i32>,
) -> bool {
    let h = hWnd.to_raw();
    if !super::wnd::is_window(h) {
        crate::kernel32::set_last_error(1400); // ERROR_INVALID_WINDOW_HANDLE
        return false;
    }
    let (min, max) = match nBar {
        0 | 1 => {
            if has_window_scroll_info(h) {
                scroll_bar(hWnd, nBar, |s| (s[0], s[1])).unwrap_or((0, 0))
            } else {
                (0, 0)
            }
        }
        SB_CTL => {
            if is_scroll_bar_control(h) {
                scroll_bar(hWnd, SB_CTL, |s| (s[0], s[1])).unwrap_or((0, 0))
            } else {
                (0, 0)
            }
        }
        _ => (0, 0),
    };
    if lpMinPos.addr != 0 && lpMinPos.write(&mut ctx.memory, min).is_none() {
        crate::guest::bad_pointer("GetScrollRange", lpMinPos.addr);
        return false;
    }
    if lpMaxPos.addr != 0 && lpMaxPos.write(&mut ctx.memory, max).is_none() {
        crate::guest::bad_pointer("GetScrollRange", lpMaxPos.addr);
        return false;
    }
    true
}

/// Wine: dlls/win32u/scroll.c NtUserEnableScrollBar: updates `ESB_*` arrow disable flags for
/// SB_HORZ/SB_VERT/SB_CTL/SB_BOTH; for SB_CTL requires a ScrollBar control and toggles window
/// enabled state on ESB_ENABLE_BOTH / ESB_DISABLE_BOTH.
#[win32_derive::dllexport]
pub fn EnableScrollBar(ctx: &mut Context, hWnd: HWND, wSBflags: u32, wArrows: u32) -> bool {
    const SB_HORZ: i32 = 0;
    const SB_VERT: i32 = 1;
    const SB_BOTH: u32 = 3;
    const ESB_ENABLE_BOTH: u32 = 0;
    const ESB_DISABLE_BOTH: u32 = 3;
    const ERROR_INVALID_PARAMETER: u32 = 87;
    const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;

    let h = hWnd.to_raw();
    if !super::wnd::is_window(h) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return false;
    }
    if wSBflags > SB_BOTH {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let flags = wArrows & ESB_DISABLE_BOTH;
    let set_one = |bar: i32| -> bool {
        let mut all = SCROLL_FLAGS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let key = (h, bar);
        if let Some((_, old)) = all.iter_mut().find(|(k, _)| *k == key) {
            let changed = *old != flags;
            *old = flags;
            changed
        } else {
            let changed = flags != 0;
            all.push((key, flags));
            changed
        }
    };
    if wSBflags == SB_BOTH {
        let _ = scroll_bar(hWnd, SB_VERT, |_| ());
        let _ = scroll_bar(hWnd, SB_HORZ, |_| ());
        let c1 = set_one(SB_VERT);
        let c2 = set_one(SB_HORZ);
        return c1 || c2;
    }
    let bar = wSBflags as i32;
    if bar == SB_CTL {
        if !is_scroll_bar_control(h) {
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        }
        let _ = scroll_bar(hWnd, SB_CTL, |_| ());
        let _ = set_one(SB_CTL);
        if flags == ESB_DISABLE_BOTH {
            super::EnableWindow(ctx, hWnd, false);
        } else if flags == ESB_ENABLE_BOTH {
            super::EnableWindow(ctx, hWnd, true);
        }
        return true;
    }
    let _ = scroll_bar(hWnd, bar, |_| ());
    set_one(bar)
}

/// Wine: dlls/win32u/scroll.c NtUserSetScrollInfo (set_scroll_info): 0 for a SCROLLINFO whose
/// cbSize is neither 28 nor 24 or whose fMask has unknown bits (validate_scroll_info); else
/// the new position.
#[win32_derive::dllexport(nolock)]
pub fn SetScrollInfo(ctx: &mut Context, hwnd: HWND, nBar: i32, lpsi: u32, _redraw: bool) -> i32 {
    let Some(si) =
        crate::guest::user_bytes(&ctx.memory, lpsi, 24).and_then(|b| <[u8; 24]>::try_from(b).ok())
    else {
        crate::guest::bad_pointer("SetScrollInfo", lpsi);
        return 0;
    };
    let w = |i: usize| {
        let at = i.saturating_mul(4);
        si.get(at..at.saturating_add(4))
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map_or(0, i32::from_le_bytes)
    };
    let (cb, mask) = (w(0) as u32, w(1) as u32);
    let all = SIF_RANGE | SIF_PAGE | SIF_POS | SIF_TRACKPOS;
    if mask & !(all | SIF_DISABLENOSCROLL | SIF_RETURNPREV) != 0 || (cb != 28 && cb != 24) {
        return 0;
    }
    scroll_bar(hwnd, nBar, |s| set_scroll(s, mask, w(2), w(3), w(4), w(5))).unwrap_or(0)
}

/// Update a window's scroll bar state from a builtin control (e.g. ListBox vertical scroll).
// Wine: dlls/user32/listbox.c LISTBOX_UpdateScroll
pub(crate) fn update_scroll_bar(hwnd: u32, bar: i32, min: i32, max: i32, page: u32, pos: i32) {
    let mask = SIF_RANGE | SIF_PAGE | SIF_POS;
    let _ = scroll_bar(HWND::from_raw(hwnd), bar, |s| {
        set_scroll(s, mask, min, max, page as i32, pos)
    });
}

/// Whether `hwnd`'s window scroll bars (SB_HORZ, SB_VERT) have state: one of them was set, or
/// the window has WS_HSCROLL or WS_VSCROLL (Wine: DefWindowProc's WM_NCCREATE sets both bars
/// for those; a window whose procedure skips it has none on Wine, faked here as having it).
fn has_window_scroll_info(hwnd: u32) -> bool {
    const WS_HSCROLL: u32 = 0x0010_0000;
    const WS_VSCROLL: u32 = 0x0020_0000;
    let set = SCROLL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .any(|((h, b), _)| *h == hwnd && (*b == 0 || *b == 1));
    set || super::wnd::with_window(HWND::from_raw(hwnd), |w| {
        w.style & (WS_HSCROLL | WS_VSCROLL) != 0
    })
    .unwrap_or(false)
}

/// Whether `hwnd` is a scroll bar control (class "ScrollBar"), whose state SB_CTL names.
fn is_scroll_bar_control(hwnd: u32) -> bool {
    super::wnd::class_name_of(hwnd).is_some_and(|c| c.eq_ignore_ascii_case("scrollbar"))
}

/// Wine: dlls/win32u/scroll.c get_scroll_info: FALSE for an invalid SCROLLINFO
/// (validate_scroll_info) or a bar without state (get_scroll_info_ptr without alloc); else
/// the fMask fields are filled (nTrackPos only in the 28-byte struct: the position, no drag
/// going on here) and the result is whether fMask asked for any.
fn get_scroll_info(ctx: &mut Context, hwnd: HWND, bar: i32, lpsi: u32) -> bool {
    let Some(si) =
        crate::guest::user_bytes(&ctx.memory, lpsi, 8).and_then(|b| <[u8; 8]>::try_from(b).ok())
    else {
        crate::guest::bad_pointer("GetScrollInfo", lpsi);
        return false;
    };
    let cb = u32::from_le_bytes([si[0], si[1], si[2], si[3]]);
    let mask = u32::from_le_bytes([si[4], si[5], si[6], si[7]]);
    let all = SIF_RANGE | SIF_PAGE | SIF_POS | SIF_TRACKPOS;
    if mask & !(all | SIF_DISABLENOSCROLL | SIF_RETURNPREV) != 0 || (cb != 28 && cb != 24) {
        return false;
    }
    let h = hwnd.to_raw();
    let exists = match bar {
        0 | 1 => has_window_scroll_info(h),
        SB_CTL => is_scroll_bar_control(h),
        _ => false,
    };
    if !exists || !super::wnd::is_window(h) {
        return false;
    }
    let Some([min, max, page, pos]) = scroll_bar(hwnd, bar, |s| *s) else {
        return false;
    };
    let mut put = |field: u32, v: i32| {
        // (Fields 2..=6: nMin, nMax, nPage, nPos, nTrackPos.)
        ctx.memory
            .write::<u32>(lpsi.wrapping_add(field.saturating_mul(4)), v as u32);
    };
    if mask & SIF_PAGE != 0 {
        put(4, page);
    }
    if mask & SIF_POS != 0 {
        put(5, pos);
    }
    if mask & SIF_TRACKPOS != 0 && cb == 28 {
        put(6, pos);
    }
    if mask & SIF_RANGE != 0 {
        put(2, min);
        put(3, max);
    }
    mask & all != 0
}

/// Wine: dlls/user32/scroll.c GetScrollInfo: SB_CTL is asked of the window itself
/// (SBM_GETSCROLLINFO; TRUE whatever it does), the window's bars of win32u's get_scroll_info.
#[win32_derive::dllexport(nolock)]
pub fn GetScrollInfo(ctx: &mut Context, hwnd: HWND, nBar: i32, lpsi: u32) -> bool {
    const SBM_GETSCROLLINFO: u32 = 0x00ea;
    if nBar == SB_CTL {
        super::wnd::send_message(ctx, hwnd.to_raw(), SBM_GETSCROLLINFO, 0, lpsi);
        return true;
    }
    get_scroll_info(ctx, hwnd, nBar, lpsi)
}

/// The scroll bar control's SBM_GETSCROLLINFO (DefWindowProc of a "ScrollBar" window here;
/// Wine: win32u/scroll.c scroll_bar_window_proc -> get_scroll_info(SB_CTL)); None for another
/// window.
pub(crate) fn scroll_bar_get_info(ctx: &mut Context, hwnd: HWND, lpsi: u32) -> Option<u32> {
    is_scroll_bar_control(hwnd.to_raw()).then(|| get_scroll_info(ctx, hwnd, SB_CTL, lpsi) as u32)
}

/// Scroll bars aren't drawn here (faked: TRUE).
#[win32_derive::dllexport(nolock)]
pub fn ShowScrollBar(_ctx: &mut Context, hWnd: HWND, wBar: i32, _bShow: bool) -> bool {
    crate::faked::faked!("user32", "ShowScrollBar: no scroll bar is drawn");
    super::wnd::is_window(hWnd.to_raw()) && (0..=3).contains(&wBar)
}

/// Wine: dlls/user32/win.c ScrollWindow: NtUserScrollWindowEx with SW_INVALIDATE | SW_ERASE |
/// SW_NODCCACHE (the window DC's logical units), and SW_SCROLLCHILDREN without a scroll
/// rectangle (dce.rs scroll_window_ex, which says what is faked).
#[win32_derive::dllexport(nolock)]
pub fn ScrollWindow(
    ctx: &mut Context,
    hWnd: HWND,
    xAmount: i32,
    yAmount: i32,
    lpRect: Ptr<RECT>,
    lpClipRect: Ptr<RECT>,
) -> bool {
    use super::dce::*;
    if !super::wnd::is_window(hWnd.to_raw()) {
        return false;
    }
    let rect = lpRect.read(&ctx.memory);
    let clip = lpClipRect.read(&ctx.memory);
    let flags = SW_INVALIDATE
        | SW_ERASE
        | SW_NODCCACHE
        | if rect.is_none() { SW_SCROLLCHILDREN } else { 0 };
    scroll_window_ex(ctx, hWnd.to_raw(), xAmount, yAmount, rect, clip, flags);
    true
}

/// Owned popups aren't shown or hidden as a group here (faked: TRUE).
#[win32_derive::dllexport(nolock)]
pub fn ShowOwnedPopups(_ctx: &mut Context, _hWnd: HWND, _fShow: bool) -> bool {
    crate::faked::faked!("user32", "ShowOwnedPopups: the popups are left as they are");
    true
}

/// The DDE messages whose lParam is a packed pair (a global handle): WM_DDE_ACK, WM_DDE_ADVISE,
/// WM_DDE_DATA, WM_DDE_POKE. Wine: dlls/user32/dde_misc.c dde_is_packed... (UnpackDDElParam).
fn dde_packed(msg: u32) -> bool {
    matches!(msg, 0x3e4 | 0x3e2 | 0x3e5 | 0x3e7)
}

/// Wine: dlls/user32/dde_misc.c UnpackDDElParam: WM_DDE_EXECUTE's lParam is its data
/// (*puiLo 0, *puiHi the lParam); another unpacked lParam's low and high words; a packed one's
/// pair isn't read here (faked: FALSE, both outputs 0, as Wine's failure path).
#[win32_derive::dllexport(nolock)]
pub fn UnpackDDElParam(ctx: &mut Context, msg: u32, lParam: u32, puiLo: u32, puiHi: u32) -> bool {
    const WM_DDE_EXECUTE: u32 = 0x3e8;
    if ctx.cpu.long_mode() {
        crate::faked::faked!(
            "user32",
            "UnpackDDElParam of a 64-bit program: the lParam's low half, written as 4-byte results"
        );
    }
    let (lo, hi, ok) = if dde_packed(msg) {
        crate::faked::faked!(
            "user32",
            "UnpackDDElParam of a packed DDE lParam: not unpacked (FALSE)"
        );
        (0, 0, false)
    } else if msg == WM_DDE_EXECUTE {
        (0, lParam, true)
    } else {
        (lParam & 0xffff, lParam.wrapping_shr(16), true)
    };
    if puiLo != 0 {
        let _ = crate::guest::write_user(&mut ctx.memory, puiLo, &lo.to_le_bytes());
    }
    if puiHi != 0 {
        let _ = crate::guest::write_user(&mut ctx.memory, puiHi, &hi.to_le_bytes());
    }
    ok
}

/// Wine: dlls/user32/dde_misc.c ReuseDDElParam: to WM_DDE_EXECUTE, uiHi (its data); to another
/// unpacked message, MAKELPARAM(uiLo, uiHi); to a packed one (a global pair), not made here
/// (faked: the lParam unchanged when it was packed, else 0).
#[win32_derive::dllexport(nolock)]
pub fn ReuseDDElParam(
    _ctx: &mut Context,
    lParam: u32,
    msgIn: u32,
    msgOut: u32,
    uiLo: u32,
    uiHi: u32,
) -> u32 {
    const WM_DDE_EXECUTE: u32 = 0x3e8;
    if msgOut == WM_DDE_EXECUTE {
        return uiHi;
    }
    if dde_packed(msgOut) {
        crate::faked::faked!(
            "user32",
            "ReuseDDElParam to a packed DDE message: no global pair made"
        );
        return if dde_packed(msgIn) { lParam } else { 0 };
    }
    (uiLo & 0xffff) | uiHi.wrapping_shl(16)
}
