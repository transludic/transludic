//! user32 functions MFC code reaches (Hitman: Blood Money's encvag.dll and id Tech 4's tools;
//! the strict import gate flagged them): deferred window positions, scroll bar state, the menu
//! check mark's size, DDE lParam packing. What isn't drawn here (scroll bars, gray strings) is
//! logged with faked!.
// provenance-default: wine-informed dlls/user32/win.c, dlls/win32u/scroll.c, dlls/user32/dde_misc.c

use runtime::Context;

use crate::{Ptr, RECT, user32::HWND};

/// Wine: dlls/win32u/window.c NtUserBeginDeferWindowPos: a negative count is
/// ERROR_INVALID_PARAMETER and NULL; else a handle the positions are added to.
#[win32_derive::dllexport]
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
#[win32_derive::dllexport]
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
#[win32_derive::dllexport]
pub fn EndDeferWindowPos(_ctx: &mut Context, hWinPosInfo: u32) -> bool {
    hWinPosInfo != 0
}

/// Wine: dlls/user32/menu.c GetMenuCheckMarkDimensions: MAKELONG(SM_CXMENUCHECK,
/// SM_CYMENUCHECK).
#[win32_derive::dllexport]
pub fn GetMenuCheckMarkDimensions(ctx: &mut Context) -> u32 {
    let cx = super::GetSystemMetrics(ctx, 71) as u32 & 0xffff;
    let cy = super::GetSystemMetrics(ctx, 72) as u32 & 0xffff;
    cx | cy.wrapping_shl(16)
}

/// Dialogs here have no controls: no next tab item (faked: NULL).
#[win32_derive::dllexport]
pub fn GetNextDlgTabItem(_ctx: &mut Context, _hDlg: HWND, _hCtl: HWND, _bPrevious: bool) -> HWND {
    crate::faked::faked!(
        "user32",
        "GetNextDlgTabItem: dialogs have no controls (NULL)"
    );
    HWND::null()
}

/// Wine: dlls/user32/text.c GrayStringA (draws the string grayed, through the callback or
/// TextOut). Not drawn here: FALSE (faked).
#[win32_derive::dllexport]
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

/// A destroyed window's scroll bars go with it.
pub(crate) fn forget_scroll_bars(hwnd: u32) {
    SCROLL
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
            all.push((key, [0, 100, 0, 0]));
            all.len().saturating_sub(1)
        }
    };
    all.get_mut(i).map(|(_, s)| f(s))
}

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
#[win32_derive::dllexport]
pub fn GetScrollPos(_ctx: &mut Context, hWnd: HWND, nBar: i32) -> i32 {
    scroll_bar(hWnd, nBar, |s| s[3]).unwrap_or(0)
}

/// Wine: dlls/win32u/scroll.c NtUserSetScrollPos (set_scroll_info SIF_POS | SIF_RETURNPREV):
/// the previous position; the new one clamped.
#[win32_derive::dllexport]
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
#[win32_derive::dllexport]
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

/// Wine: dlls/win32u/scroll.c NtUserSetScrollInfo (set_scroll_info): 0 for a SCROLLINFO whose
/// cbSize is neither 28 nor 24 or whose fMask has unknown bits (validate_scroll_info); else
/// the new position.
#[win32_derive::dllexport]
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

/// Scroll bars aren't drawn here (faked: TRUE).
#[win32_derive::dllexport]
pub fn ShowScrollBar(_ctx: &mut Context, hWnd: HWND, wBar: i32, _bShow: bool) -> bool {
    crate::faked::faked!("user32", "ShowScrollBar: no scroll bar is drawn");
    super::wnd::is_window(hWnd.to_raw()) && (0..=3).contains(&wBar)
}

/// Wine: dlls/user32/win.c ScrollWindow (ScrollWindowEx with SW_INVALIDATE | SW_ERASE): the
/// window's pixels aren't moved here; all of it is invalidated, so it repaints (faked).
#[win32_derive::dllexport]
pub fn ScrollWindow(
    _ctx: &mut Context,
    hWnd: HWND,
    _xAmount: i32,
    _yAmount: i32,
    _lpRect: Ptr<RECT>,
    _lpClipRect: Ptr<RECT>,
) -> bool {
    if !super::wnd::is_window(hWnd.to_raw()) {
        return false;
    }
    crate::faked::faked!(
        "user32",
        "ScrollWindow: the pixels aren't moved; the window is repainted"
    );
    super::paint::invalidate_all(hWnd.to_raw());
    true
}

/// Owned popups aren't shown or hidden as a group here (faked: TRUE).
#[win32_derive::dllexport]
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
#[win32_derive::dllexport]
pub fn UnpackDDElParam(ctx: &mut Context, msg: u32, lParam: u32, puiLo: u32, puiHi: u32) -> bool {
    const WM_DDE_EXECUTE: u32 = 0x3e8;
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
#[win32_derive::dllexport]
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
