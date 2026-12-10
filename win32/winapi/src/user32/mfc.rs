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

/// Wine: dlls/win32u/scroll.c set_scroll_info: the position clamped to min..=max - (page - 1).
fn clamp_pos(s: &mut [i32; 4]) {
    let [min, max, page, pos] = *s;
    let top = max.saturating_sub(page.saturating_sub(1).max(0)).max(min);
    s[3] = pos.max(min).min(top);
}

/// Wine: dlls/user32/scroll.c GetScrollPos.
#[win32_derive::dllexport]
pub fn GetScrollPos(_ctx: &mut Context, hWnd: HWND, nBar: i32) -> i32 {
    scroll_bar(hWnd, nBar, |s| s[3]).unwrap_or(0)
}

/// Wine: dlls/win32u/scroll.c NtUserSetScrollPos (set_scroll_info SIF_POS): the previous
/// position; the new one clamped.
#[win32_derive::dllexport]
pub fn SetScrollPos(_ctx: &mut Context, hWnd: HWND, nBar: i32, nPos: i32, _bRedraw: bool) -> i32 {
    scroll_bar(hWnd, nBar, |s| {
        let old = s[3];
        s[3] = nPos;
        clamp_pos(s);
        old
    })
    .unwrap_or(0)
}

/// Wine: dlls/user32/scroll.c SetScrollRange (set_scroll_info SIF_RANGE): TRUE; a range wider
/// than 0x7fffffff is ERROR_INVALID_SCROLLBAR_RANGE (1448) and FALSE.
#[win32_derive::dllexport]
pub fn SetScrollRange(
    _ctx: &mut Context,
    hWnd: HWND,
    nBar: i32,
    nMinPos: i32,
    nMaxPos: i32,
    _bRedraw: bool,
) -> bool {
    if i64::from(nMaxPos).saturating_sub(i64::from(nMinPos)) > 0x7fff_ffff {
        crate::kernel32::set_last_error(1448);
        return false;
    }
    scroll_bar(hWnd, nBar, |s| {
        s[0] = nMinPos;
        s[1] = nMaxPos;
        clamp_pos(s);
    })
    .is_some()
}

/// Wine: dlls/win32u/scroll.c set_scroll_info: SCROLLINFO's fields by fMask (SIF_RANGE 1,
/// SIF_PAGE 2, SIF_POS 4; the page at most the range's size), the new position.
#[win32_derive::dllexport]
pub fn SetScrollInfo(ctx: &mut Context, hwnd: HWND, nBar: i32, lpsi: u32, _redraw: bool) -> i32 {
    let Some(si) =
        crate::guest::user_bytes(&ctx.memory, lpsi, 28).and_then(|b| <[u8; 28]>::try_from(b).ok())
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
    let (mask, min, max, page, pos) = (w(1) as u32, w(2), w(3), w(4), w(5));
    scroll_bar(hwnd, nBar, |s| {
        if mask & 1 != 0 {
            s[0] = min;
            s[1] = max;
        }
        if mask & 2 != 0 {
            let size = i64::from(s[1])
                .saturating_sub(i64::from(s[0]))
                .saturating_add(1);
            s[2] = i32::try_from(i64::from(page.max(0)).min(size.max(0))).unwrap_or(0);
        }
        if mask & 4 != 0 {
            s[3] = pos;
        }
        clamp_pos(s);
        s[3]
    })
    .unwrap_or(0)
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

/// Wine: dlls/user32/dde_misc.c UnpackDDElParam: an unpacked lParam's low and high words; a
/// packed one's pair isn't read here (faked: FALSE).
#[win32_derive::dllexport]
pub fn UnpackDDElParam(ctx: &mut Context, msg: u32, lParam: u32, puiLo: u32, puiHi: u32) -> bool {
    if dde_packed(msg) {
        crate::faked::faked!(
            "user32",
            "UnpackDDElParam of a packed DDE lParam: not unpacked (FALSE)"
        );
        return false;
    }
    if puiLo != 0 {
        let _ = crate::guest::write_user(&mut ctx.memory, puiLo, &(lParam & 0xffff).to_le_bytes());
    }
    if puiHi != 0 {
        let _ = crate::guest::write_user(
            &mut ctx.memory,
            puiHi,
            &lParam.wrapping_shr(16).to_le_bytes(),
        );
    }
    true
}

/// Wine: dlls/user32/dde_misc.c ReuseDDElParam: PackDDElParam(msgOut, uiLo, uiHi); for an
/// unpacked message MAKELPARAM(uiLo, uiHi). A packed one isn't made here (faked: the lParam
/// unchanged).
#[win32_derive::dllexport]
pub fn ReuseDDElParam(
    _ctx: &mut Context,
    lParam: u32,
    _msgIn: u32,
    msgOut: u32,
    uiLo: u32,
    uiHi: u32,
) -> u32 {
    if dde_packed(msgOut) {
        crate::faked::faked!(
            "user32",
            "ReuseDDElParam to a packed DDE message: the lParam unchanged"
        );
        return lParam;
    }
    (uiLo & 0xffff) | uiHi.wrapping_shl(16)
}
