// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// GrayStringW and DrawIconEx follow Wine's dlls/user32/text.c and dlls/win32u/cursoricon.c;
// the rest is this project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/user32/text.c:
//   Copyright 1993, 1994 Alexandre Julliard
//   Copyright 2002 Bill Medland
// Wine 12.0-rc1 dlls/win32u/cursoricon.c:
//   Copyright 1995 Alexandre Julliard
//   Copyright 1996 Martin Von Loewis
//   Copyright 1997 Alex Korobka
//   Copyright 1998 Turchanov Sergey
//   Copyright 2007 Henri Verbeet
//   Copyright 2009 Vincent Povirk for CodeWeavers
//   Copyright 2016 Dmitry Timoshkov
// Wine 12.0-rc1 dlls/user32/uitools.c:
//   Copyright 1997 Dimitrie O. Paun
//   Copyright 1997 Bertho A. Stultiens
// Wine 12.0-rc1 dlls/user32/win.c:
//   Copyright 1993, 1994 Alexandre Julliard
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! The rest of the user32 surface Unreal's Window.dll and WinDrv.dll import: menus, text,
//! class longs, clipboard and hotkeys. None of it is visible here (there's no window chrome
//! or text rendering), so these keep the application's bookkeeping consistent and do
//! nothing.

use runtime::Context;

use crate::{
    Iptr, Ptr, RECT,
    gdi32::{self, HDC},
    user32::{
        HWND,
        clipboard_data::{
            CF_LOCALE, Entry, add_made, drop_promises, locale_data, made_data, made_handles,
            set_data,
        },
    },
};

// Wine: dlls/win32u/window.c NtUserSetParent: the old parent (the desktop for a top-level
// window), 0 for a handle that isn't a window. Refused (0) before anything changes:
// HWND_BROADCAST either side or `hWndChild` its own parent (ERROR_INVALID_PARAMETER); a new
// parent that isn't a window (ERROR_INVALID_WINDOW_HANDLE); a new parent that is a WS_CHILD
// descendant of `hWndChild` ("Some applications try to set a child as a parent": is_child,
// ERROR_INVALID_PARAMETER; Wine win.c test_SetParent), or `hWndChild` itself or any
// descendant of it whatever the styles (server set_parent_window walks the new parent's
// ancestors). A NULL parent is the desktop.
#[win32_derive::dllexport(nolock)]
pub fn SetParent(ctx: &mut Context, hWndChild: HWND, hWndNewParent: HWND) -> HWND {
    const HWND_BROADCAST: u32 = 0xffff;
    const HWND_TOPMOST: u32 = 0xffff_ffff;
    const HWND_MESSAGE: u32 = 0xffff_fffd;
    const ERROR_INVALID_PARAMETER: u32 = 87;
    const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;
    // Wine: dlls/win32u/win32u_private.h is_broadcast (HWND_BROADCAST or HWND_TOPMOST).
    let is_broadcast = |h: u32| h == HWND_BROADCAST || h == HWND_TOPMOST;
    let (child, parent) = (hWndChild.to_raw(), hWndNewParent.to_raw());
    if is_broadcast(child) || is_broadcast(parent) {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return HWND::null();
    }
    let parent = match parent {
        0 => super::DESKTOP_HWND,
        HWND_MESSAGE => super::wnd::ensure_message_parent(),
        p => p,
    };
    if parent != super::DESKTOP_HWND
        && (!super::wnd::is_window(parent) || super::wnd::is_destroying(parent))
    {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return HWND::null();
    }
    if super::IsChild(ctx, hWndChild, HWND::from_raw(parent)) {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return HWND::null();
    }
    // (Another thread may destroy or move either window meanwhile: they are looked at again and
    // linked under one lock.)
    let linked = {
        let mut st = super::lock();
        if !super::wnd::is_live_window_in(&st, child)
            || (parent != super::DESKTOP_HWND && !super::wnd::is_live_window_in(&st, parent))
        {
            Err(ERROR_INVALID_WINDOW_HANDLE)
        } else {
            super::wnd::link_parent(&mut st, child, parent).ok_or(ERROR_INVALID_PARAMETER)
        }
    };
    match linked {
        Ok(old) => HWND::from_raw(old),
        Err(error) => {
            crate::kernel32::set_last_error(error);
            HWND::null()
        }
    }
}

/// Wine: dlls/user32/win.c enum_windows over NtUserBuildHwndList: `proc(hwnd, lParam)` for
/// each window of the list until it returns FALSE; the result is the last call's, starting
/// TRUE for EnumWindows and FALSE for EnumChildWindows (an empty list). The list is made first:
/// the callback may create or destroy windows; one destroyed meanwhile is passed over.
fn enum_windows(
    ctx: &mut Context,
    list: Vec<u32>,
    func: u32,
    lparam: Iptr,
    children: bool,
) -> bool {
    let mut ret = !children;
    for h in list {
        if !super::wnd::is_window(h) {
            continue;
        }
        // (A NULL or untranslated callback: Windows faults calling it; FALSE here, logged.)
        let Some(f) = ctx.try_indirect32(func) else {
            crate::guest::bad_pointer("EnumWindows/EnumChildWindows callback", func);
            return false;
        };
        let args = [crate::guest::handle64(h), lparam.0 as u64];
        ret = super::wide::call_whole(ctx, f, args) as u32 != 0;
        if !ret {
            break;
        }
    }
    ret
}

/// Wine: dlls/user32/win.c EnumChildWindows (every descendant, depth first, each level in
/// z-order: wnd.rs children). Issue 1031: TRUE
/// without a callback.
#[win32_derive::dllexport(nolock)]
pub fn EnumChildWindows(
    ctx: &mut Context,
    hWndParent: HWND,
    lpEnumFunc: u32,
    lParam: Iptr,
) -> bool {
    let parent = hWndParent.to_raw();
    let parent = if parent == super::DESKTOP_HWND {
        0
    } else {
        parent
    };
    let mut list = Vec::new();
    let mut stack: Vec<u32> = super::wnd::children(parent).into_iter().rev().collect();
    while let Some(h) = stack.pop() {
        if list.len() >= 0x1_0000 || list.contains(&h) {
            break;
        }
        list.push(h);
        stack.extend(super::wnd::children(h).into_iter().rev());
    }
    enum_windows(ctx, list, lpEnumFunc, lParam, true)
}

/// Wine: dlls/user32/win.c EnumWindows: the top-level windows (the desktop's children, top
/// first), the
/// legacy host window among them. Strict import gate (StarCraft): it was unimplemented.
#[win32_derive::dllexport(nolock)]
pub fn EnumWindows(ctx: &mut Context, lpEnumFunc: u32, lParam: Iptr) -> bool {
    enum_windows(ctx, top_level_windows(), lpEnumFunc, lParam, false)
}

/// Wine: dlls/user32/win.c EnumThreadWindows: top-level windows belonging to `dwThreadId`.
#[win32_derive::dllexport]
pub fn EnumThreadWindows(ctx: &mut Context, dwThreadId: u32, lpfn: u32, lParam: Iptr) -> bool {
    let list: Vec<u32> = top_level_windows()
        .into_iter()
        .filter(|&h| {
            super::wnd::with_window(HWND::from_raw(h), |w| w.tid)
                .unwrap_or(super::message::MAIN_THREAD_ID)
                == dwThreadId
        })
        .collect();
    enum_windows(ctx, list, lpfn, lParam, false)
}

/// The top-level windows, top first, the legacy host window among them (EnumWindows's, and
/// BroadcastSystemMessage's recipients), excluding the hidden Message parent window.
pub(crate) fn top_level_windows() -> Vec<u32> {
    let mut list = Vec::new();
    let host = super::wnd::LEGACY_HOST_HWND;
    if super::wnd::is_window(host) && !super::lock().windows.windows.contains_key(&host) {
        list.push(host);
    }
    list.extend(
        super::wnd::children(0)
            .into_iter()
            .filter(|&h| h != super::wnd::MESSAGE_HWND),
    );
    list
}

/// Wine: dlls/win32u/dce.c NtUserGetUpdateRgn: the window's update region into `hRgn` (here its
/// bounding rectangle: the update area is kept as one, paint.rs) and its type; ERROR for a
/// window or region that isn't one.
#[win32_derive::dllexport(nolock)]
pub fn GetUpdateRgn(ctx: &mut Context, hWnd: HWND, hRgn: u32, bErase: bool) -> i32 {
    let hrgn = crate::gdi32::HRGN::from_raw(hRgn);
    if crate::gdi32::GetObjectType(ctx, hrgn) != 8 {
        return crate::gdi32::RGN_ERROR; // (not a region)
    }
    let Some((rect, pending)) = super::paint::get_update_rect(ctx, hWnd.to_raw(), bErase) else {
        return crate::gdi32::RGN_ERROR;
    };
    let (l, t, r, b) = if pending {
        (rect.left, rect.top, rect.right, rect.bottom)
    } else {
        (0, 0, 0, 0)
    };
    crate::gdi32::SetRectRgn(ctx, hrgn, l, t, r, b);
    if pending && rect.left < rect.right && rect.top < rect.bottom {
        crate::gdi32::SIMPLEREGION
    } else {
        crate::gdi32::NULLREGION
    }
}

#[win32_derive::dllexport(nolock)]
pub fn GetUpdateRect(ctx: &mut Context, hWnd: HWND, lpRect: Ptr<RECT>, bErase: bool) -> bool {
    // Wine: dlls/win32u/dce.c NtUserGetUpdateRect (paint.rs get_update_rect): the update box,
    // empty with none, TRUE while there is one. (WC2's WM_PAINT handler reads it and skips its
    // paint block, and the ValidateRect in it, on FALSE.)
    let Some((rect, pending)) = super::paint::get_update_rect(ctx, hWnd.to_raw(), bErase) else {
        return false;
    };
    if lpRect.addr != 0 {
        lpRect.write(&mut ctx.memory, rect);
    }
    pending
}

/// FillRect. Wine: dlls/user32/uitools.c FillRect: a brush handle up to COLOR_MAX + 1 is the
/// brush of system color (handle - 1) (GetSysColorBrush; 0 gives NULL, so the DC's own brush
/// fills, as uitools.c test_FillRect checks); the brush is selected, the rectangle PatBlt'd with
/// PATCOPY (device units of the rectangle as given: right and bottom excluded), and the DC's
/// brush selected back when the select worked. 1 in every case. An unreadable rectangle, which
/// faults on Windows and in Wine, is 0 here (faked).
#[win32_derive::dllexport(nolock)]
pub fn FillRect(ctx: &mut Context, hDC: HDC, lprc: Ptr<RECT>, hbr: u32) -> i32 {
    const COLOR_MAX: u32 = 30; // COLOR_MENUBAR
    const PATCOPY: u32 = 0x00f0_0021;
    let Some(r) = lprc.read(&ctx.memory) else {
        crate::faked::faked!(
            "user32",
            "FillRect with an unreadable rectangle: 0, not an access violation"
        );
        return 0;
    };
    let hbr = if hbr <= COLOR_MAX + 1 {
        super::GetSysColorBrush(ctx, (hbr as i32).wrapping_sub(1))
    } else {
        hbr
    };
    let prev = gdi32::SelectObject(ctx, hDC, gdi32::HGDIOBJ::from_raw(hbr));
    gdi32::PatBlt(
        ctx,
        hDC,
        r.left,
        r.top,
        r.right.wrapping_sub(r.left),
        r.bottom.wrapping_sub(r.top),
        PATCOPY,
    );
    if !prev.is_null() {
        gdi32::SelectObject(ctx, hDC, prev);
    }
    1
}

/// FrameRect: draws a 1-pixel border around `lprc` using `hbr` without filling the interior.
// Wine: dlls/user32/uitools.c FrameRect
// provenance: wine-port dlls/user32/uitools.c FrameRect (LGPL-2.1-or-later)
#[win32_derive::dllexport(nolock)]
pub fn FrameRect(ctx: &mut Context, hDC: HDC, lprc: Ptr<RECT>, hbr: u32) -> i32 {
    const PATCOPY: u32 = 0x00f0_0021;
    let Some(r) = lprc.read(&ctx.memory) else {
        return 0;
    };
    if r.left >= r.right || r.top >= r.bottom {
        return 0;
    }
    let prev = gdi32::SelectObject(ctx, hDC, gdi32::HGDIOBJ::from_raw(hbr));
    if prev.is_null() {
        return 0;
    }
    let w = r.right.wrapping_sub(r.left);
    let h = r.bottom.wrapping_sub(r.top);
    gdi32::PatBlt(ctx, hDC, r.left, r.top, 1, h, PATCOPY);
    gdi32::PatBlt(ctx, hDC, r.right.wrapping_sub(1), r.top, 1, h, PATCOPY);
    gdi32::PatBlt(ctx, hDC, r.left, r.top, w, 1, PATCOPY);
    gdi32::PatBlt(ctx, hDC, r.left, r.bottom.wrapping_sub(1), w, 1, PATCOPY);
    gdi32::SelectObject(ctx, hDC, prev);
    1
}

/// GrayStringW: draws grayed text (or custom output via `lpOutputFunc`) into `hDC` using an
/// offscreen monochrome bitmap and `hBrush`.
// provenance: wine-port dlls/user32/text.c GrayStringW, TEXT_GrayString (LGPL-2.1-or-later)
// Wine: dlls/user32/text.c GrayStringW
#[win32_derive::dllexport(nolock)]
pub fn GrayStringW(
    ctx: &mut Context,
    hDC: HDC,
    hBrush: u32,
    lpOutputFunc: u32,
    lpData: u32,
    nCount: i32,
    X: i32,
    Y: i32,
    nWidth: i32,
    nHeight: i32,
) -> bool {
    const OBJ_FONT: u32 = 6;
    const PATCOPY: u32 = 0x00f0_0021;
    const ROP_DSPDXAX: u32 = 0x00e2_0746;
    if hDC.is_null() {
        return false;
    }
    let mut units: Vec<u16> = Vec::new();
    let cch = if nCount == 0 && lpData != 0 {
        let mut at = lpData;
        while let Some(pair) = crate::guest::user_bytes(&ctx.memory, at, 2) {
            let Ok(b) = <[u8; 2]>::try_from(pair) else {
                break;
            };
            let u = u16::from_le_bytes(b);
            if u == 0 {
                break;
            }
            units.push(u);
            at = at.wrapping_add(2);
            if units.len() >= 0x1_0000 {
                break;
            }
        }
        units.len() as i32
    } else {
        if nCount > 0 && lpData != 0 {
            for i in 0..(nCount as u32).min(0x1_0000) {
                let Some(pair) = crate::guest::user_bytes(
                    &ctx.memory,
                    lpData.wrapping_add(i.wrapping_mul(2)),
                    2,
                ) else {
                    break;
                };
                if let Ok(b) = <[u8; 2]>::try_from(pair) {
                    units.push(u16::from_le_bytes(b));
                }
            }
        }
        nCount
    };
    let mut cx = nWidth;
    let mut cy = nHeight;
    if (cx == 0 || cy == 0) && cch != -1 {
        if cx == 0 {
            let cps: Vec<u32> = units.iter().map(|&u| u32::from(u)).collect();
            cx = super::text::text_width(hDC, &cps).max(1);
        }
        if cy == 0 {
            cy = gdi32::dc_text_metrics(hDC)
                .map(|m| m.height)
                .unwrap_or(16)
                .max(1);
        }
    }
    let mem_dc = gdi32::CreateCompatibleDC(ctx, hDC);
    if mem_dc.is_null() {
        return false;
    }
    let bmp_w = cx.max(1);
    let bmp_h = cy.max(1);
    let hbm = gdi32::CreateBitmap(ctx, bmp_w, bmp_h, 1, 1, 0);
    let old_bm = gdi32::SelectObject(ctx, mem_dc, hbm);
    let black = gdi32::GetStockObject(ctx, crate::FromABIParam::from_abi(4)); // BLACK_BRUSH
    let old_br = gdi32::SelectObject(ctx, mem_dc, black);
    gdi32::PatBlt(ctx, mem_dc, 0, 0, bmp_w, bmp_h, PATCOPY);
    if !old_br.is_null() {
        gdi32::SelectObject(ctx, mem_dc, old_br);
    }
    gdi32::SetTextColor(ctx, mem_dc, 0x00ff_ffff);
    gdi32::SetBkColor(ctx, mem_dc, 0);
    let font = gdi32::GetCurrentObject(ctx, hDC, OBJ_FONT);
    let old_font = if !font.is_null() {
        gdi32::SelectObject(ctx, mem_dc, font)
    } else {
        gdi32::HGDIOBJ::null()
    };
    let retval = if lpOutputFunc != 0 {
        let f = ctx.indirect32(lpOutputFunc);
        ctx.call_guest(f, &[mem_dc.to_raw(), lpData, cch as u32]) != 0
    } else if lpData != 0 && cch > 0 {
        gdi32::TextOutW(ctx, mem_dc, 0, 0, lpData, cch)
    } else {
        true
    };
    if !old_font.is_null() {
        gdi32::SelectObject(ctx, mem_dc, old_font);
    }
    let prev_br = if hBrush != 0 {
        gdi32::SelectObject(ctx, hDC, gdi32::HGDIOBJ::from_raw(hBrush))
    } else {
        gdi32::HGDIOBJ::null()
    };
    let fg = gdi32::SetTextColor(ctx, hDC, 0);
    let bg = gdi32::SetBkColor(ctx, hDC, 0x00ff_ffff);
    crate::faked::faked!(
        "user32",
        "GrayStringW: draws solid text with brush/DC colors without 55AA dither pattern pass"
    );
    gdi32::BitBlt(ctx, hDC, X, Y, bmp_w, bmp_h, mem_dc, 0, 0, ROP_DSPDXAX);
    gdi32::SetTextColor(ctx, hDC, fg);
    gdi32::SetBkColor(ctx, hDC, bg);
    if !prev_br.is_null() {
        gdi32::SelectObject(ctx, hDC, prev_br);
    }
    if !old_bm.is_null() {
        gdi32::SelectObject(ctx, mem_dc, old_bm);
    }
    gdi32::DeleteObject(ctx, hbm);
    gdi32::DeleteDC(ctx, mem_dc);
    retval
}

/// AnimateWindow: shows or hides `hWnd` without visual animation frames, matching Wine's
/// validation (invalid window or already in target visibility -> ERROR_INVALID_PARAMETER).
// Wine: dlls/user32/win.c AnimateWindow
// provenance: wine-port dlls/user32/win.c AnimateWindow (LGPL-2.1-or-later)
#[win32_derive::dllexport(nolock)]
pub fn AnimateWindow(ctx: &mut Context, hWnd: HWND, _dwTime: u32, dwFlags: u32) -> bool {
    const AW_HIDE: u32 = 0x0001_0000;
    const AW_ACTIVATE: u32 = 0x0002_0000;
    const SW_HIDE: u32 = 0;
    const SW_SHOW: u32 = 5;
    const SW_SHOWNA: u32 = 8;
    const ERROR_INVALID_PARAMETER: u32 = 87;

    let hide = dwFlags & AW_HIDE != 0;
    if !super::wnd::is_window(hWnd.to_raw()) || (!hide == super::IsWindowVisible(ctx, hWnd)) {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let cmd = if hide {
        SW_HIDE
    } else if dwFlags & AW_ACTIVATE != 0 {
        SW_SHOW
    } else {
        SW_SHOWNA
    };
    crate::faked::faked!(
        "user32",
        "AnimateWindow: shows/hides immediately without timed visual animation frames"
    );
    super::ShowWindow(ctx, hWnd, cmd);
    true
}

// Wine: dlls/user32/uitools.c DrawEdge (nothing is drawn here)
#[win32_derive::dllexport(nolock)]
pub fn DrawEdge(_ctx: &mut Context, _hdc: u32, _qrc: u32, _edge: u32, _grfFlags: u32) -> bool {
    true
}

// Wine: dlls/user32/cursoricon.c DrawIcon (nothing is drawn here)
#[win32_derive::dllexport(nolock)]
pub fn DrawIcon(_ctx: &mut Context, _hDC: u32, _X: i32, _Y: i32, _hIcon: u32) -> bool {
    true
}

/// DrawIconEx: draws an icon or cursor into `hdc`, optionally filling a background brush and
/// scaling to `(cxWidth, cyWidth)`. Real icons from CreateIconIndirect are blitted via GDI
/// StretchBlt; stand-in resource handles fill the background brush if given and return TRUE.
// provenance: wine-port dlls/win32u/cursoricon.c NtUserDrawIconEx (LGPL-2.1-or-later)
// Wine: dlls/win32u/cursoricon.c NtUserDrawIconEx
#[win32_derive::dllexport(nolock)]
pub fn DrawIconEx(
    ctx: &mut Context,
    hdc: HDC,
    xLeft: i32,
    yTop: i32,
    hIcon: u32,
    cxWidth: i32,
    cyWidth: i32,
    _istepIfAniCur: u32,
    hbrFlickerFreeDraw: u32,
    diFlags: u32,
) -> bool {
    const DI_MASK: u32 = 0x0001;
    const DI_IMAGE: u32 = 0x0002;
    const DI_DEFAULTSIZE: u32 = 0x0008;
    const SRCCOPY: u32 = 0x00cc_0020;
    const SRCAND: u32 = 0x0088_00c6;
    const SRCINVERT: u32 = 0x0066_0046;
    const PATCOPY: u32 = 0x00f0_0021;
    const ERROR_INVALID_CURSOR_HANDLE: u32 = 1402;

    let real = super::cursoricon::icon_bitmaps(hIcon);
    let standin = real.is_none() && super::cursoricon::is_standin_icon(hIcon);
    if real.is_none() && !standin {
        crate::kernel32::set_last_error(ERROR_INVALID_CURSOR_HANDLE);
        return false;
    }

    let mem_dc = gdi32::CreateCompatibleDC(ctx, hdc);
    if mem_dc.is_null() {
        return false;
    }

    let (src_w, src_h) = match real {
        Some((_, _, bw, bh)) => (bw, bh),
        None => (
            super::misc::system_metric(11),
            super::misc::system_metric(12),
        ),
    };
    let width = if cxWidth != 0 {
        cxWidth
    } else if diFlags & DI_DEFAULTSIZE != 0 {
        super::misc::system_metric(11)
    } else {
        src_w
    };
    let height = if cyWidth != 0 {
        cyWidth
    } else if diFlags & DI_DEFAULTSIZE != 0 {
        super::misc::system_metric(12)
    } else {
        src_h
    };

    if hbrFlickerFreeDraw != 0 {
        let is_brush = matches!(
            gdi32::lock()
                .objects
                .get(gdi32::HGDIOBJ::from_raw(hbrFlickerFreeDraw)),
            Some(gdi32::Object::Brush(_))
        );
        if is_brush {
            let prev = gdi32::SelectObject(ctx, hdc, gdi32::HGDIOBJ::from_raw(hbrFlickerFreeDraw));
            gdi32::PatBlt(ctx, hdc, xLeft, yTop, width, height, PATCOPY);
            if !prev.is_null() {
                gdi32::SelectObject(ctx, hdc, prev);
            }
        }
    }

    if let Some((mask, color, bw, bh)) = real {
        let prev_fg = gdi32::SetTextColor(ctx, hdc, 0);
        let prev_bg = gdi32::SetBkColor(ctx, hdc, 0x00ff_ffff);
        if diFlags & DI_MASK != 0 && mask != 0 {
            let rop = if diFlags & DI_IMAGE != 0 {
                SRCAND
            } else {
                SRCCOPY
            };
            let prev = gdi32::SelectObject(ctx, mem_dc, gdi32::HGDIOBJ::from_raw(mask));
            gdi32::StretchBlt(
                ctx, hdc, xLeft, yTop, width, height, mem_dc, 0, 0, bw, bh, rop,
            );
            if !prev.is_null() {
                gdi32::SelectObject(ctx, mem_dc, prev);
            }
        }
        if diFlags & DI_IMAGE != 0 {
            let rop = if diFlags & DI_MASK != 0 {
                SRCINVERT
            } else {
                SRCCOPY
            };
            let (bmp, sy) = if color != 0 { (color, 0) } else { (mask, bh) };
            if bmp != 0 {
                let prev = gdi32::SelectObject(ctx, mem_dc, gdi32::HGDIOBJ::from_raw(bmp));
                gdi32::StretchBlt(
                    ctx, hdc, xLeft, yTop, width, height, mem_dc, 0, sy, bw, bh, rop,
                );
                if !prev.is_null() {
                    gdi32::SelectObject(ctx, mem_dc, prev);
                }
            }
        }
        gdi32::SetTextColor(ctx, hdc, prev_fg);
        gdi32::SetBkColor(ctx, hdc, prev_bg);
    } else {
        crate::faked::faked!(
            "user32",
            "DrawIconEx: stand-in resource icon has no bitmap pixels to draw (TRUE)"
        );
    }

    gdi32::DeleteDC(ctx, mem_dc);
    true
}

/// PlaySoundEvent: legacy Windows 9x/NT internal user32 sound-event trigger; no host system
/// event audio is played.
// Wine: dlls/user32/user32.spec PlaySoundEvent (stub)
#[win32_derive::dllexport(nolock)]
pub fn PlaySoundEvent(_ctx: &mut Context, _idEvent: u32) -> bool {
    crate::faked::faked!(
        "user32",
        "PlaySoundEvent: no system event audio playback (TRUE)"
    );
    true
}

// ---- clipboard and hotkeys

/// The clipboard, within the program (the host's isn't reached): who has it open, who owns it,
/// and what is on it (clipboard_data.rs).
struct Clipboard {
    /// Open: by this thread, with this window (0: none).
    open: Option<(u32, u32)>,
    owner: u32,
    formats: Vec<Entry>,
    /// The formats the owner is being asked for (WM_RENDERFORMAT), outermost first, each with
    /// the thread asking.
    rendering: Vec<(u32, u32)>,
    seq: u32,
    changed: bool,
    viewer: u32,
    listeners: Vec<u32>,
}

/// Whom a changed clipboard's closing tells: the viewer, the owner it is told, the listeners.
type Notify = (u32, u32, Vec<u32>);

static CLIPBOARD: std::sync::Mutex<Clipboard> = std::sync::Mutex::new(Clipboard {
    open: None,
    owner: 0,
    formats: Vec::new(),
    rendering: Vec::new(),
    seq: 0,
    changed: false,
    viewer: 0,
    listeners: Vec::new(),
});

fn with_clipboard<R>(f: impl FnOnce(&mut Clipboard) -> R) -> R {
    f(&mut CLIPBOARD.lock().unwrap_or_else(|e| e.into_inner()))
}

impl Clipboard {
    /// Open by the calling thread (server/clipboard.c: clipboard->open_thread == current).
    fn open_here(&self, thread: u32) -> Option<u32> {
        self.open.filter(|&(t, _)| t == thread).map(|(_, w)| w)
    }

    /// Whether `thread` may set data: it has the clipboard open; or the window it is open with
    /// is the owner (none and none too); or the owner is being asked to render, and doesn't
    /// open it itself. (clipboard.c set_clipboard_data_thread and test_messages; Microsoft's
    /// SetClipboardData and "Delayed Rendering".)
    fn may_set(&self, thread: u32) -> bool {
        self.open
            .is_some_and(|(t, w)| t == thread || w == self.owner || !self.rendering.is_empty())
    }

    /// No longer open: what changed gets the formats made of it, and whom to tell comes back.
    fn close(&mut self) -> Option<Notify> {
        self.open = None;
        if !self.changed {
            return None;
        }
        self.changed = false;
        let added = add_made(&mut self.formats);
        self.seq = self.seq.wrapping_add(added);
        Some((self.viewer, self.owner, self.listeners.clone()))
    }

    fn entry(&self, format: u32) -> Option<Entry> {
        self.formats.iter().find(|e| e.format == format).copied()
    }

    /// What GetClipboardData by `thread` has to do for `format`.
    fn look(&self, thread: u32, format: u32) -> Look {
        if self.open_here(thread).is_none() {
            return Look::NotOpen;
        }
        let Some(entry) = self.entry(format) else {
            return Look::Absent;
        };
        let source = match entry.from {
            Some(CF_LOCALE) if entry.handle == 0 => return Look::Locale,
            // A made format not made yet: its source's data is what counts.
            Some(source) if entry.handle == 0 => match self.entry(source) {
                Some(source) => source,
                None => return Look::Ready(0),
            },
            _ => entry,
        };
        if source.is_promise() {
            if self.owner == 0 || self.rendering.iter().any(|&(_, f)| f == source.format) {
                return Look::Ready(0);
            }
            return Look::Render {
                owner: self.owner,
                format: source.format,
            };
        }
        if entry.from.is_some() && entry.handle == 0 {
            return Look::Make {
                source: source.format,
                handle: source.handle,
            };
        }
        Look::Ready(entry.handle)
    }
}

/// GetClipboardData's next step.
enum Look {
    NotOpen,
    Absent,
    /// The data, or 0 for data there is no way to get.
    Ready(u32),
    Render {
        owner: u32,
        format: u32,
    },
    Make {
        source: u32,
        handle: u32,
    },
    Locale,
}

/// WM_DRAWCLIPBOARD to the viewer and WM_CLIPBOARDUPDATE to the listeners. A thread that is
/// ending doesn't wait for the viewer.
fn tell_changed(ctx: &mut Context, notify: Option<Notify>, wait: bool) {
    const WM_DRAWCLIPBOARD: u32 = 0x0308;
    const WM_CLIPBOARDUPDATE: u32 = 0x031d;
    let Some((viewer, owner, listeners)) = notify else {
        return;
    };
    if viewer != 0 {
        if wait {
            super::wnd::send_message(ctx, viewer, WM_DRAWCLIPBOARD, owner, 0);
        } else {
            super::SendNotifyMessageW(ctx, HWND::from_raw(viewer), WM_DRAWCLIPBOARD, owner, 0);
        }
    }
    for listener in listeners {
        super::PostMessageW(ctx, HWND::from_raw(listener), WM_CLIPBOARDUPDATE, 0, 0);
    }
}

/// Free data the system made. (With no lock held: GlobalFree takes kernel32's.)
fn free_made(ctx: &mut Context, handles: Vec<(u32, u32)>) {
    const CF_BITMAP: u32 = 2;
    for (format, h) in handles {
        if format == CF_BITMAP {
            crate::gdi32::DeleteObject(ctx, crate::gdi32::HGDIOBJ::from_raw(h));
        } else {
            crate::kernel32::GlobalFree(ctx, crate::Ptr::new(h));
        }
    }
}

const ERROR_CLIPBOARD_NOT_OPEN: u32 = 1418;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;
const ERROR_NOT_FOUND: u32 = 1168;

/// A window handle a clipboard or hotkey call may name: a window of the program or the desktop
/// window (user32 tests clipboard.c test_ClipboardOwner: "any window will do").
fn valid_window(ctx: &mut Context, hwnd: HWND) -> bool {
    hwnd.to_raw() == super::DESKTOP_HWND
        || super::IsWindow(ctx, hwnd)
        || super::lock()
            .window
            .as_ref()
            .is_some_and(|w| w.hwnd == hwnd)
}

/// Wine: server/clipboard.c open_clipboard: an invalid window fails
/// (ERROR_INVALID_WINDOW_HANDLE); open with another window fails (STATUS_INVALID_LOCK_SEQUENCE:
/// ERROR_ACCESS_DENIED); opening it again with the same window succeeds, and the calling thread
/// then has it open.
#[win32_derive::dllexport(nolock)]
pub fn OpenClipboard(ctx: &mut Context, hWndNewOwner: HWND) -> bool {
    let win = hWndNewOwner.to_raw();
    if win != 0 && !valid_window(ctx, hWndNewOwner) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return false;
    }
    let thread = ctx.thread_id;
    with_clipboard(|c| match c.open {
        Some((_, open)) if open != win => {
            crate::kernel32::set_last_error(ERROR_ACCESS_DENIED);
            false
        }
        _ => {
            c.open = Some((thread, win));
            true
        }
    })
}

/// Wine: server/clipboard.c close_clipboard: not open is FALSE with ERROR_CLIPBOARD_NOT_OPEN.
#[win32_derive::dllexport(nolock)]
pub fn CloseClipboard(ctx: &mut Context) -> bool {
    let notify = with_clipboard(|c| {
        if c.open_here(ctx.thread_id).is_none() {
            crate::kernel32::set_last_error(ERROR_CLIPBOARD_NOT_OPEN);
            return None;
        }
        Some(c.close())
    });
    let Some(notify) = notify else {
        return false;
    };
    tell_changed(ctx, notify, true);
    true
}

/// Wine: server/clipboard.c empty_clipboard: not open is FALSE with ERROR_CLIPBOARD_NOT_OPEN;
/// else the formats go and the window it was opened with owns it.
#[win32_derive::dllexport(nolock)]
pub fn EmptyClipboard(ctx: &mut Context) -> bool {
    const WM_DESTROYCLIPBOARD: u32 = 0x0307;
    let prev_owner = with_clipboard(|c| {
        if c.open_here(ctx.thread_id).is_none() {
            crate::kernel32::set_last_error(ERROR_CLIPBOARD_NOT_OPEN);
            return None;
        }
        Some(c.owner)
    });
    let Some(prev_owner) = prev_owner else {
        return false;
    };
    if prev_owner != 0 {
        super::wnd::send_message(ctx, prev_owner, WM_DESTROYCLIPBOARD, 0, 0);
    }
    let made = with_clipboard(|c| {
        let Some(open) = c.open_here(ctx.thread_id) else {
            crate::kernel32::set_last_error(ERROR_CLIPBOARD_NOT_OPEN);
            return None;
        };
        let made = made_handles(&c.formats);
        c.formats.clear();
        c.owner = open;
        c.seq = c.seq.wrapping_add(1);
        c.changed = true;
        Some(made)
    });
    let Some(made) = made else {
        return false;
    };
    free_made(ctx, made);
    true
}

/// Wine: server/clipboard.c get_clipboard_data: not open is 0 with ERROR_CLIPBOARD_NOT_OPEN; a
/// format it doesn't have is 0 with ERROR_NOT_FOUND (clipboard.c test_synthesized). A promise is
/// asked of the owner (WM_RENDERFORMAT, no lock held: its window procedure sets the data), and a
/// format the system makes is made on the first call.
#[win32_derive::dllexport(nolock)]
pub fn GetClipboardData(ctx: &mut Context, uFormat: u32) -> u32 {
    const WM_RENDERFORMAT: u32 = 0x0305;
    let thread = ctx.thread_id;
    // The owner is asked once a call: what it leaves unrendered is NULL.
    let mut asked = false;
    loop {
        match with_clipboard(|c| c.look(thread, uFormat)) {
            Look::NotOpen => {
                crate::kernel32::set_last_error(ERROR_CLIPBOARD_NOT_OPEN);
                return 0;
            }
            Look::Absent => {
                crate::kernel32::set_last_error(ERROR_NOT_FOUND);
                return 0;
            }
            Look::Ready(h) => return h,
            Look::Render { owner, format } => {
                if asked {
                    return 0;
                }
                asked = true;
                with_clipboard(|c| c.rendering.push((thread, format)));
                super::wnd::send_message(ctx, owner, WM_RENDERFORMAT, format, 0);
                with_clipboard(|c| {
                    if let Some(i) = c.rendering.iter().rposition(|&r| r == (thread, format)) {
                        c.rendering.remove(i);
                    }
                });
            }
            Look::Make { source, handle } => {
                warn_own_locale(ctx);
                let made = made_data(ctx, source, handle, uFormat);
                return keep_made(ctx, uFormat, made);
            }
            Look::Locale => {
                let made = locale_data(ctx);
                return keep_made(ctx, uFormat, made);
            }
        }
    }
}

/// The text conversions use code pages 1252 and 437, whatever CF_LOCALE the program set.
fn warn_own_locale(ctx: &mut Context) {
    let own = with_clipboard(|c| {
        c.entry(CF_LOCALE)
            .filter(|e| e.from.is_none() && e.handle != 0)
    });
    if let Some(entry) = own {
        let p = crate::kernel32::GlobalLock(ctx, entry.handle);
        let locale = crate::guest::bytes(&ctx.memory, p, 2).map(<[u8]>::to_vec);
        crate::kernel32::GlobalUnlock(ctx, entry.handle);
        if locale.as_deref() != Some(&[0x09, 0x04]) {
            crate::faked::faked!(
                kind: "differs",
                "user32",
                "GetClipboardData: text is converted with code pages 1252 and 437, not those of the CF_LOCALE set"
            );
        }
    }
}

/// Keep `made` as the data of the made format `format`; returns the data it then has.
fn keep_made(ctx: &mut Context, format: u32, made: u32) -> u32 {
    let kept = with_clipboard(|c| {
        match c
            .formats
            .iter_mut()
            .find(|e| e.format == format && e.from.is_some())
        {
            Some(e) => {
                if e.handle == 0 {
                    e.handle = made;
                }
                e.handle
            }
            None => 0,
        }
    });
    if made != 0 && kept != made {
        free_made(ctx, vec![(format, made)]);
    }
    kept
}

/// Wine: server/clipboard.c set_clipboard_data: format 0, or a caller that may not
/// (Clipboard::may_set), is 0 with ERROR_CLIPBOARD_NOT_OPEN; else the format's data is replaced.
/// The handle is returned (Wine: dlls/user32/clipboard.c SetClipboardData,
/// NtUserSetClipboardData's data handle).
#[win32_derive::dllexport(nolock)]
pub fn SetClipboardData(ctx: &mut Context, uFormat: u32, hMem: u32) -> u32 {
    let thread = ctx.thread_id;
    let stale = with_clipboard(|c| {
        if uFormat == 0 || !c.may_set(thread) {
            crate::kernel32::set_last_error(ERROR_CLIPBOARD_NOT_OPEN);
            return None;
        }
        let stale = set_data(&mut c.formats, uFormat, hMem);
        // (What is set while a format is rendered is no change, another format beside it
        // included: testdata/clip_rules.wine.txt, render_beside.)
        if c.rendering.is_empty() {
            c.seq = c.seq.wrapping_add(1);
            c.changed = true;
        }
        Some(stale)
    });
    let Some(stale) = stale else {
        return 0;
    };
    free_made(ctx, stale);
    // (A null handle is a delayed-rendering promise: SetClipboardData returns it, 0.)
    hMem
}

/// Wine: dlls/win32u/clipboard.c NtUserIsClipboardFormatAvailable: format 0 is FALSE; else
/// whether the clipboard has it (open or not).
#[win32_derive::dllexport(nolock)]
pub fn IsClipboardFormatAvailable(_ctx: &mut Context, format: u32) -> bool {
    format != 0 && with_clipboard(|c| c.entry(format).is_some())
}

/// Wine: dlls/win32u/clipboard.c NtUserEnumClipboardFormats, server/clipboard.c
/// enum_clipboard_formats: not open by this thread is 0 with ERROR_CLIPBOARD_NOT_OPEN; else the
/// format after `format` in the list (the first for 0), 0 past the last or for a format the
/// clipboard hasn't, with ERROR_SUCCESS. The formats the system makes are on the list, after
/// those set.
// provenance: wine-informed dlls/win32u/clipboard.c NtUserEnumClipboardFormats
#[win32_derive::dllexport(nolock)]
pub fn EnumClipboardFormats(ctx: &mut Context, format: u32) -> u32 {
    with_clipboard(|c| {
        if c.open_here(ctx.thread_id).is_none() {
            crate::kernel32::set_last_error(ERROR_CLIPBOARD_NOT_OPEN);
            return 0;
        }
        let next = if format == 0 {
            c.formats.first()
        } else {
            c.formats
                .iter()
                .position(|e| e.format == format)
                .and_then(|i| c.formats.get(i.saturating_add(1)))
        };
        crate::kernel32::set_last_error(0);
        next.map_or(0, |e| e.format)
    })
}

/// Wine: dlls/win32u/clipboard.c NtUserGetClipboardOwner (server get_clipboard_info).
#[win32_derive::dllexport(nolock)]
pub fn GetClipboardOwner(_ctx: &mut Context) -> HWND {
    HWND::from_raw(with_clipboard(|c| c.owner))
}

/// Wine: dlls/win32u/clipboard.c NtUserGetClipboardSequenceNumber.
#[win32_derive::dllexport]
pub fn GetClipboardSequenceNumber(_ctx: &mut Context) -> u32 {
    with_clipboard(|c| c.seq)
}

/// Wine: dlls/win32u/clipboard.c NtUserCountClipboardFormats.
#[win32_derive::dllexport]
pub fn CountClipboardFormats(_ctx: &mut Context) -> i32 {
    with_clipboard(|c| i32::try_from(c.formats.len()).unwrap_or(i32::MAX))
}

/// Wine: dlls/win32u/clipboard.c NtUserGetOpenClipboardWindow.
#[win32_derive::dllexport]
pub fn GetOpenClipboardWindow(_ctx: &mut Context) -> HWND {
    HWND::from_raw(with_clipboard(|c| c.open.map_or(0, |(_, w)| w)))
}

/// If `hwnd` owns the clipboard and holds delayed-rendered formats (`h == 0`), ask it to render
/// them via `WM_RENDERALLFORMATS` before `WM_DESTROY` tears the window down.
// Wine: dlls/win32u/clipboard.c release_clipboard_owner
pub(crate) fn render_clipboard_on_destroy(ctx: &mut Context, hwnd: u32) {
    const WM_RENDERALLFORMATS: u32 = 0x0306;
    let needs_render =
        with_clipboard(|c| c.owner == hwnd && c.formats.iter().any(Entry::is_promise));
    if needs_render {
        super::wnd::send_message(ctx, hwnd, WM_RENDERALLFORMATS, 0, 0);
    }
}

/// Clean up clipboard state when `hwnd` is destroyed: drop listener registration, clear viewer,
/// clear owner (and any still-unrendered delayed formats), and close the clipboard if `hwnd`
/// holds it open.
// Wine: server/clipboard.c cleanup_clipboard_window
pub(crate) fn forget_clipboard_window(ctx: &mut Context, hwnd: u32) {
    let notify = with_clipboard(|c| {
        c.listeners.retain(|&h| h != hwnd);
        if c.viewer == hwnd {
            c.viewer = 0;
        }
        if c.owner == hwnd {
            c.owner = 0;
            if drop_promises(&mut c.formats) {
                c.seq = c.seq.wrapping_add(1);
                c.changed = true;
            }
        }
        if c.open.is_some_and(|(_, w)| w == hwnd) {
            return c.close();
        }
        None
    });
    tell_changed(ctx, notify, true);
}

/// Thread `thread` ends: a clipboard it left open is closed (clipboard.c test_ClipboardOwner's
/// open_and_empty_clipboard_thread).
pub(crate) fn close_clipboard_of(ctx: &mut Context, thread: u32) {
    let notify = with_clipboard(|c| {
        c.rendering.retain(|&(t, _)| t != thread);
        c.open_here(thread).and_then(|_| c.close())
    });
    tell_changed(ctx, notify, false);
}

/// `close_clipboard_of` for a thread that runs no more (TerminateThread): nobody is told.
pub(crate) fn release_clipboard(thread: u32) {
    with_clipboard(|c| {
        c.rendering.retain(|&(t, _)| t != thread);
        if c.open_here(thread).is_some() {
            c.close();
        }
    });
}

/// Wine: dlls/win32u/clipboard.c NtUserGetUpdatedClipboardFormats.
#[win32_derive::dllexport]
pub fn GetUpdatedClipboardFormats(
    ctx: &mut Context,
    lpuiFormats: u32,
    cFormats: u32,
    pcFormatsOut: u32,
) -> bool {
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    const ERROR_NOACCESS: u32 = 998;
    if pcFormatsOut == 0 {
        crate::kernel32::set_last_error(ERROR_NOACCESS);
        return false;
    }
    let fmts: Vec<u32> = with_clipboard(|c| c.formats.iter().map(|e| e.format).collect());
    let count = fmts.len() as u32;
    if !crate::guest::write_user(&mut ctx.memory, pcFormatsOut, &count.to_le_bytes()) {
        crate::kernel32::set_last_error(ERROR_NOACCESS);
        return false;
    }
    if count == 0 {
        return true;
    }
    if lpuiFormats == 0 {
        crate::kernel32::set_last_error(ERROR_NOACCESS);
        return false;
    }
    if cFormats < count {
        crate::kernel32::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return false;
    }
    let mut out = Vec::with_capacity((count as usize).saturating_mul(4));
    for f in &fmts {
        out.extend_from_slice(&f.to_le_bytes());
    }
    if !crate::guest::write_user(&mut ctx.memory, lpuiFormats, &out) {
        crate::kernel32::set_last_error(ERROR_NOACCESS);
        return false;
    }
    true
}

/// Wine: dlls/win32u/clipboard.c NtUserGetPriorityClipboardFormat.
#[win32_derive::dllexport]
pub fn GetPriorityClipboardFormat(
    ctx: &mut Context,
    paFormatPriorityList: u32,
    cFormats: i32,
) -> i32 {
    if with_clipboard(|c| c.formats.is_empty()) {
        return 0;
    }
    if cFormats <= 0 || paFormatPriorityList == 0 {
        return -1;
    }
    let n = (cFormats as u32).min(4096);
    for i in 0..n {
        let at = paFormatPriorityList.wrapping_add(i.wrapping_mul(4));
        let Some(raw) =
            crate::guest::user_bytes(&ctx.memory, at, 4).and_then(|b| <[u8; 4]>::try_from(b).ok())
        else {
            break;
        };
        let fmt = u32::from_le_bytes(raw);
        if fmt != 0 && with_clipboard(|c| c.entry(fmt).is_some()) {
            return fmt as i32;
        }
    }
    -1
}

/// Wine: dlls/user32/clipboard.c RegisterClipboardFormatW.
#[win32_derive::dllexport]
pub fn RegisterClipboardFormatW(ctx: &mut Context, lpszFormat: u32) -> u32 {
    let name = if lpszFormat == 0 {
        String::new()
    } else {
        let Some(name) = super::guestmem::str_w(&ctx.memory, lpszFormat) else {
            crate::guest::bad_pointer("RegisterClipboardFormatW", lpszFormat);
            return 0;
        };
        name
    };
    super::user_atom(&name).map_or(0, u32::from)
}

/// Wine: dlls/user32/clipboard.c GetClipboardFormatNameA.
#[win32_derive::dllexport]
pub fn GetClipboardFormatNameA(
    ctx: &mut Context,
    format: u32,
    lpszFormatName: u32,
    cchMaxCount: i32,
) -> i32 {
    const ERROR_INVALID_PARAMETER: u32 = 87;
    if cchMaxCount <= 0 || lpszFormatName == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let Some(name) = super::wnd::user_atom_name(format) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    };
    let bytes: Vec<u8> = name
        .encode_utf16()
        .map(|u| crate::kernel32::unicode_to_cp1252(u).unwrap_or(b'?'))
        .collect();
    let cap = (cchMaxCount as usize).saturating_sub(1);
    let n = bytes.len().min(cap);
    let mut out = Vec::with_capacity(n.saturating_add(1));
    out.extend_from_slice(bytes.get(..n).unwrap_or(&[]));
    out.push(0);
    if !crate::guest::write_user(&mut ctx.memory, lpszFormatName, &out) {
        return 0;
    }
    n as i32
}

/// Wine: dlls/user32/clipboard.c GetClipboardFormatNameW.
#[win32_derive::dllexport]
pub fn GetClipboardFormatNameW(
    ctx: &mut Context,
    format: u32,
    lpszFormatName: u32,
    cchMaxCount: i32,
) -> i32 {
    const ERROR_INVALID_PARAMETER: u32 = 87;
    if cchMaxCount <= 0 || lpszFormatName == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let Some(name) = super::wnd::user_atom_name(format) else {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    };
    let units: Vec<u16> = name.encode_utf16().collect();
    let cap = (cchMaxCount as usize).saturating_sub(1);
    let n = units.len().min(cap);
    let mut out = Vec::with_capacity(n.saturating_add(1).saturating_mul(2));
    for u in units.get(..n).unwrap_or(&[]) {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out.extend_from_slice(&[0, 0]);
    if !crate::guest::write_user(&mut ctx.memory, lpszFormatName, &out) {
        return 0;
    }
    n as i32
}

/// Wine: dlls/win32u/clipboard.c NtUserSetClipboardViewer.
#[win32_derive::dllexport]
pub fn SetClipboardViewer(ctx: &mut Context, hWndNewViewer: HWND) -> HWND {
    const WM_DRAWCLIPBOARD: u32 = 0x0308;
    let win = hWndNewViewer.to_raw();
    if win != 0 && !valid_window(ctx, hWndNewViewer) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return HWND::null();
    }
    let (prev, owner) = with_clipboard(|c| {
        let prev = std::mem::replace(&mut c.viewer, win);
        (prev, c.owner)
    });
    if win != 0 {
        super::wnd::send_message(ctx, win, WM_DRAWCLIPBOARD, owner, 0);
    }
    HWND::from_raw(prev)
}

/// Wine: dlls/win32u/clipboard.c NtUserGetClipboardViewer.
#[win32_derive::dllexport]
pub fn GetClipboardViewer(_ctx: &mut Context) -> HWND {
    HWND::from_raw(with_clipboard(|c| c.viewer))
}

/// Wine: dlls/win32u/clipboard.c NtUserChangeClipboardChain.
#[win32_derive::dllexport]
pub fn ChangeClipboardChain(ctx: &mut Context, hWndRemove: HWND, hWndNext: HWND) -> bool {
    const WM_CHANGECBCHAIN: u32 = 0x030d;
    let rem = hWndRemove.to_raw();
    let next = hWndNext.to_raw();
    if rem == 0 {
        return false;
    }
    enum Action {
        Done,
        Forward(u32),
        None,
    }
    let act = with_clipboard(|c| {
        if c.viewer == rem {
            c.viewer = next;
            Action::Done
        } else if c.viewer != 0 {
            Action::Forward(c.viewer)
        } else {
            Action::None
        }
    });
    match act {
        Action::Done => true,
        Action::Forward(viewer) => {
            super::wnd::send_message(ctx, viewer, WM_CHANGECBCHAIN, rem, next) == 0
        }
        Action::None => false,
    }
}

/// Wine: dlls/win32u/clipboard.c NtUserAddClipboardFormatListener.
#[win32_derive::dllexport]
pub fn AddClipboardFormatListener(ctx: &mut Context, hwnd: HWND) -> bool {
    const ERROR_INVALID_PARAMETER: u32 = 87;
    let win = hwnd.to_raw();
    if win == 0 || !valid_window(ctx, hwnd) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return false;
    }
    with_clipboard(|c| {
        if c.listeners.contains(&win) {
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            return false;
        }
        c.listeners.push(win);
        true
    })
}

/// Wine: dlls/win32u/clipboard.c NtUserRemoveClipboardFormatListener.
#[win32_derive::dllexport]
pub fn RemoveClipboardFormatListener(ctx: &mut Context, hwnd: HWND) -> bool {
    const ERROR_INVALID_PARAMETER: u32 = 87;
    let win = hwnd.to_raw();
    if win == 0 || !valid_window(ctx, hwnd) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return false;
    }
    with_clipboard(|c| {
        if let Some(pos) = c.listeners.iter().position(|&h| h == win) {
            c.listeners.remove(pos);
            true
        } else {
            crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
            false
        }
    })
}

/// A registered hotkey: (window, id, modifiers, virtual key).
static HOTKEYS: std::sync::Mutex<Vec<(u32, i32, u32, u32)>> = std::sync::Mutex::new(Vec::new());
const MOD_MASK: u32 = 0x1 | 0x2 | 0x4 | 0x8; // MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN

/// Wine: server/queue.c register_hotkey: an invalid window fails (ERROR_INVALID_WINDOW_HANDLE);
/// a key and modifier combination already registered (by any window or id) fails with
/// ERROR_HOTKEY_ALREADY_REGISTERED; the same window and id again replaces its key. Faked: the
/// hotkey is kept, but no WM_HOTKEY is posted when it's pressed.
#[win32_derive::dllexport(nolock)]
pub fn RegisterHotKey(ctx: &mut Context, hWnd: HWND, id: i32, fsModifiers: u32, vk: u32) -> bool {
    const ERROR_HOTKEY_ALREADY_REGISTERED: u32 = 1409;
    let win = hWnd.to_raw();
    if win != 0 && !valid_window(ctx, hWnd) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return false;
    }
    // Wine: server/queue.c register_hotkey: a window of another thread (the desktop's is) is
    // ERROR_WINDOW_OF_OTHER_THREAD.
    if win == super::DESKTOP_HWND {
        crate::kernel32::set_last_error(1408); // ERROR_WINDOW_OF_OTHER_THREAD
        return false;
    }
    let mut keys = HOTKEYS.lock().unwrap_or_else(|e| e.into_inner());
    if keys
        .iter()
        .any(|&(_, _, m, k)| k == vk && m & MOD_MASK == fsModifiers & MOD_MASK)
    {
        crate::kernel32::set_last_error(ERROR_HOTKEY_ALREADY_REGISTERED);
        return false;
    }
    crate::faked::faked!(
        "user32",
        "RegisterHotKey: the hotkey is registered, but pressing it posts no WM_HOTKEY"
    );
    match keys.iter_mut().find(|(w, i, ..)| *w == win && *i == id) {
        Some(k) => *k = (win, id, fsModifiers, vk),
        None => keys.push((win, id, fsModifiers, vk)),
    }
    true
}

/// Wine: server/queue.c unregister_hotkey: an invalid window fails
/// (ERROR_INVALID_WINDOW_HANDLE); a (window, id) not registered fails with
/// ERROR_HOTKEY_NOT_REGISTERED.
#[win32_derive::dllexport(nolock)]
pub fn UnregisterHotKey(ctx: &mut Context, hWnd: HWND, id: i32) -> bool {
    const ERROR_HOTKEY_NOT_REGISTERED: u32 = 1419;
    let win = hWnd.to_raw();
    if win != 0 && !valid_window(ctx, hWnd) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return false;
    }
    let mut keys = HOTKEYS.lock().unwrap_or_else(|e| e.into_inner());
    let Some(i) = keys.iter().position(|&(w, i, ..)| w == win && i == id) else {
        crate::kernel32::set_last_error(ERROR_HOTKEY_NOT_REGISTERED);
        return false;
    };
    keys.remove(i);
    true
}

/// GetKeyboardType: an IBM enhanced (101/102-key) keyboard (type 4, 12 function keys).
// Wine: dlls/user32/input.c GetKeyboardType
#[win32_derive::dllexport(nolock)]
pub fn GetKeyboardType(_ctx: &mut Context, nTypeFlag: i32) -> i32 {
    match nTypeFlag {
        0 => 4,
        2 => 12,
        _ => 0,
    }
}

// Wine: dlls/user32/uitools.c SetRectEmpty
#[win32_derive::dllexport(nolock)]
pub fn SetRectEmpty(ctx: &mut Context, lprc: Ptr<RECT>) -> bool {
    if lprc.addr == 0 {
        return false;
    }
    ctx.memory.write::<[i32; 4]>(lprc.addr, [0; 4]);
    true
}

// provenance: wine-informed dlls/user32/winhelp.c WinHelpA (LGPL-2.1-or-later)
/// Wine: dlls/user32/winhelp.c WinHelpA starts winhlp32.exe and sends it the request; there
/// is no help viewer here, so it fails as Wine's does when winhlp32 can't be started: FALSE
/// (faked).
#[win32_derive::dllexport(nolock)]
pub fn WinHelpA(
    _ctx: &mut Context,
    _hWndMain: HWND,
    _lpszHelp: u32,
    _uCommand: u32,
    _dwData: u32,
) -> bool {
    crate::faked::faked!("user32", "WinHelp: no help viewer (winhlp32), FALSE");
    false
}
