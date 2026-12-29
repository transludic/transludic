// SPDX-License-Identifier: Apache-2.0
//! GetWindowInfo and SetWindowPlacement, built on the window functions the program can call
//! itself (GetWindowRect, GetClientRect, MapWindowPoints, SetWindowPos, ShowWindow), so what
//! they report or do matches those.

use runtime::Context;

use super::HWND;
use crate::{POINT, Ptr, RECT};

const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;
const GWL_STYLE: i32 = -16;
const GWL_EXSTYLE: i32 = -20;
const GCW_ATOM: i32 = -32;
const WS_ACTIVECAPTION: u32 = 0x0001;
const WS_MINIMIZE: u32 = 0x2000_0000;
const WS_MAXIMIZE: u32 = 0x0100_0000;
const SWP_NOSIZE: u32 = 0x0001;
const SWP_NOZORDER: u32 = 0x0004;
const SWP_NOACTIVATE: u32 = 0x0010;
const WPF_SETMINPOSITION: u32 = 0x0001;
const WPF_RESTORETOMAXIMIZED: u32 = 0x0002;
/// sizeof(WINDOWINFO) and sizeof(WINDOWPLACEMENT).
const WINDOWINFO_SIZE: u32 = 60;
const WINDOWPLACEMENT_SIZE: u32 = 44;

fn read_rect(ctx: &Context, at: u32) -> Option<RECT> {
    Ptr::<RECT>::new(at).read(&ctx.memory)
}

// provenance: wine-informed dlls/win32u/window.c get_window_info (LGPL-2.1-or-later)
/// GetWindowInfo: a WINDOWINFO (60 bytes; its cbSize is neither read nor checked, as Windows
/// ignores it): rcWindow and rcClient in screen coordinates, the style and extended style,
/// WS_ACTIVECAPTION when the window is the active one, the border widths (client left less window
/// left; window bottom less client bottom), the class atom and creator version 0x0400. An invalid
/// window (NULL included): FALSE with ERROR_INVALID_WINDOW_HANDLE. A NULL WINDOWINFO is checked
/// first: FALSE with no error of its own. The legacy host window (no frame, its client area at
/// the screen origin) has rcWindow and rcClient both its client rect.
// Wine: dlls/win32u/window.c get_window_info (NtUserGetWindowInfo)
#[win32_derive::dllexport(nolock)]
pub fn GetWindowInfo(ctx: &mut Context, hwnd: HWND, pwi: u32) -> bool {
    // Wine's get_window_info: `if (!info || !get_window_rects(...)) return FALSE`.
    if pwi == 0 {
        return false;
    }
    if !super::IsWindow(ctx, hwnd) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return false;
    }
    // (Windows faults on an unwritable WINDOWINFO; FALSE here.)
    if crate::guest::user_bytes(&ctx.memory, pwi, WINDOWINFO_SIZE as usize).is_none() {
        crate::guest::bad_pointer("GetWindowInfo", pwi);
        return false;
    }
    let window_at = pwi.wrapping_add(4);
    let client_at = pwi.wrapping_add(20);
    if !super::GetClientRect(ctx, hwnd, Ptr::new(client_at)) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return false;
    }
    if !super::GetWindowRect(ctx, hwnd, Ptr::new(window_at)) {
        // A window IsWindow knows but the window table doesn't: the legacy host window, which
        // has no frame and whose client area is at the screen origin (wnd::client_offset), so
        // its window rect is its client rect (GetClientRect's, client_rect_of).
        let Some(client) = read_rect(ctx, client_at) else {
            return false;
        };
        if Ptr::<RECT>::new(window_at)
            .write(&mut ctx.memory, client)
            .is_none()
        {
            return false;
        }
    }
    // The client rect to screen coordinates, as the program would (MapWindowPoints(hwnd, 0)).
    super::MapWindowPoints(ctx, hwnd, HWND::null(), Ptr::<POINT>::new(client_at), 2);
    let (Some(window), Some(client)) = (read_rect(ctx, window_at), read_rect(ctx, client_at))
    else {
        return false;
    };
    let style = super::GetWindowLongA(ctx, hwnd, GWL_STYLE);
    let ex_style = super::GetWindowLongA(ctx, hwnd, GWL_EXSTYLE);
    let status = if super::GetActiveWindow(ctx) == hwnd {
        WS_ACTIVECAPTION
    } else {
        0
    };
    let cx_borders = client.left.wrapping_sub(window.left) as u32;
    let cy_borders = window.bottom.wrapping_sub(client.bottom) as u32;
    let atom = super::GetClassLongA(ctx, hwnd, GCW_ATOM) as u16;
    let mut tail = Vec::with_capacity(24);
    for v in [style, ex_style, status, cx_borders, cy_borders] {
        tail.extend_from_slice(&v.to_le_bytes());
    }
    tail.extend_from_slice(&atom.to_le_bytes());
    tail.extend_from_slice(&0x0400u16.to_le_bytes());
    // (cbSize is left as the caller set it: Wine's get_window_info doesn't write it.)
    crate::guest::write_user(&mut ctx.memory, pwi.wrapping_add(36), &tail)
}

fn read_i32(ctx: &Context, at: u32) -> Option<i32> {
    crate::guest::user_bytes(&ctx.memory, at, 4)
        .and_then(|b| b.first_chunk::<4>())
        .map(|b| i32::from_le_bytes(*b))
}

// provenance: wine-informed dlls/win32u/window.c NtUserSetWindowPlacement, set_window_placement (LGPL-2.1-or-later)
/// SetWindowPlacement: NULL is FALSE; a length other than 44 is FALSE with
/// ERROR_INVALID_PARAMETER; an invalid window FALSE. Then a minimized window moves to
/// ptMinPosition (with WPF_SETMINPOSITION), a maximized one to ptMaxPosition, any other one to
/// rcNormalPosition (SetWindowPos, no z-order change, no activation), and ShowWindow(showCmd)
/// follows; a minimized or maximized window it restores moves to rcNormalPosition. The positions
/// aren't remembered for a later restore or GetWindowPlacement (faked).
// Wine: dlls/win32u/window.c NtUserSetWindowPlacement -> set_window_placement
#[win32_derive::dllexport(nolock)]
pub fn SetWindowPlacement(ctx: &mut Context, hWnd: HWND, lpwndpl: u32) -> bool {
    if lpwndpl == 0 {
        return false;
    }
    let field = |ctx: &Context, i: u32| read_i32(ctx, lpwndpl.wrapping_add(i.wrapping_mul(4)));
    let Some(length) = field(ctx, 0) else {
        crate::guest::bad_pointer("SetWindowPlacement", lpwndpl);
        return false;
    };
    if length as u32 != WINDOWPLACEMENT_SIZE {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let mut w = [0i32; 11];
    for (i, slot) in (0u32..).zip(w.iter_mut()) {
        let Some(v) = field(ctx, i) else {
            crate::guest::bad_pointer("SetWindowPlacement", lpwndpl);
            return false;
        };
        *slot = v;
    }
    let [
        _,
        flags,
        show_cmd,
        min_x,
        min_y,
        max_x,
        max_y,
        left,
        top,
        right,
        bottom,
    ] = w;
    let (flags, show_cmd) = (flags as u32, show_cmd as u32);
    if hWnd.to_raw() == super::DESKTOP_HWND || !super::IsWindow(ctx, hWnd) {
        return false;
    }
    crate::faked::faked!(
        "user32",
        "SetWindowPlacement: the max position isn't kept (the min position and normal rect only for a window that is or gets minimized), and no rect is moved onto a monitor (make_rect_onscreen) or from work-area coordinates"
    );
    let style = super::GetWindowLongA(ctx, hWnd, GWL_STYLE);
    let normal = RECT {
        left,
        top,
        right,
        bottom,
    };
    let keep = SWP_NOZORDER | SWP_NOACTIVATE;
    let min_pos = (flags & WPF_SETMINPOSITION != 0).then_some((min_x, min_y));
    let child = style & 0x4000_0000 != 0;
    if style & WS_MINIMIZE != 0 {
        super::iconic::set_placement(hWnd.to_raw(), normal, min_pos);
        // Only a child's minimized place can be chosen; SWP_STATECHANGED moves it there.
        if child && min_pos.is_some() {
            super::SetWindowPos(ctx, hWnd, 0, min_x, min_y, 0, 0, SWP_NOSIZE | keep | 0x8000);
        }
    } else if style & WS_MAXIMIZE != 0 {
        super::SetWindowPos(ctx, hWnd, 0, max_x, max_y, 0, 0, SWP_NOSIZE | keep);
    } else {
        super::SetWindowPos(
            ctx,
            hWnd,
            0,
            left,
            top,
            right.wrapping_sub(left),
            bottom.wrapping_sub(top),
            keep,
        );
    }
    if child && min_pos.is_some() && style & WS_MINIMIZE == 0 {
        super::iconic::set_placement(hWnd.to_raw(), normal, min_pos);
    }
    super::ShowWindow(ctx, hWnd, show_cmd);
    // Wine stores rcNormalPosition as the normal rect before show_window (window.c 3295), so a
    // minimized or maximized window that showCmd restores goes to it (window_min_maximize,
    // "Restore to normal position"). ShowWindow here keeps the rect on a restore, so move it.
    if style & (WS_MINIMIZE | WS_MAXIMIZE) != 0
        && super::GetWindowLongA(ctx, hWnd, GWL_STYLE) & (WS_MINIMIZE | WS_MAXIMIZE) == 0
        && super::wnd::get_rect(hWnd) != Some(normal)
    {
        super::SetWindowPos(
            ctx,
            hWnd,
            0,
            normal.left,
            normal.top,
            normal.right.wrapping_sub(normal.left),
            normal.bottom.wrapping_sub(normal.top),
            keep,
        );
    }
    if flags & WPF_RESTORETOMAXIMIZED != 0
        && super::GetWindowLongA(ctx, hWnd, GWL_STYLE) & WS_MINIMIZE != 0
    {
        crate::faked::faked!(
            "user32",
            "SetWindowPlacement: WPF_RESTORETOMAXIMIZED isn't kept: a minimized window restores to normal"
        );
    }
    true
}
