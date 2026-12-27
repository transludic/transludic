// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// InvalidateRgn, ValidateRgn follow Wine's dlls/win32u/dce.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/win32u/dce.c:
//   Copyright 1993, 1994, 1995, 2001, 2004, 2005, 2008 Alexandre Julliard
//   Copyright 1996, 1997, 1999 Alex Korobka
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! Per-window regions and region-based invalidation: SetWindowRgn, GetWindowRgn,
//! InvalidateRgn, ValidateRgn.
// provenance-default: wine-informed

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use runtime::Context;

use super::HWND;
use crate::gdi32::{self, HGDIOBJ, Object};
use crate::region::Region;

const ERROR: i32 = 0;
const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;

static WINDOW_RGNS: Mutex<BTreeMap<u32, Region>> = Mutex::new(BTreeMap::new());
static HELP_CONTEXTS: Mutex<BTreeMap<u32, u32>> = Mutex::new(BTreeMap::new());

fn regions() -> std::sync::MutexGuard<'static, BTreeMap<u32, Region>> {
    WINDOW_RGNS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn help_contexts() -> std::sync::MutexGuard<'static, BTreeMap<u32, u32>> {
    HELP_CONTEXTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Remove any stored window region and help context id when a window is destroyed.
pub(crate) fn forget(hwnd: u32) {
    regions().remove(&hwnd);
    help_contexts().remove(&hwnd);
}

/// Wine: dlls/win32u/window.c NtUserSetWindowContextHelpId.
#[win32_derive::dllexport(nolock)]
pub fn SetWindowContextHelpId(_ctx: &mut Context, hWnd: HWND, dwContextHelpId: u32) -> bool {
    let hwnd = hWnd.to_raw();
    if hwnd == super::DESKTOP_HWND || !super::wnd::is_window(hwnd) {
        return false;
    }
    help_contexts().insert(hwnd, dwContextHelpId);
    true
}

/// Wine: dlls/win32u/window.c NtUserGetWindowContextHelpId.
#[win32_derive::dllexport(nolock)]
pub fn GetWindowContextHelpId(_ctx: &mut Context, hWnd: HWND) -> u32 {
    let hwnd = hWnd.to_raw();
    if hwnd == super::DESKTOP_HWND || !super::wnd::is_window(hwnd) {
        return 0;
    }
    help_contexts().get(&hwnd).copied().unwrap_or(0)
}

/// Wine: dlls/win32u/window.c NtUserGetWindowRgnEx: copies the window's region into `hRgn`
/// and returns its region complexity (`NULLREGION`/`SIMPLEREGION`/`COMPLEXREGION`). A window
/// without a region returns ERROR (0) leaving `hRgn` and last error untouched; an invalid
/// window returns ERROR with ERROR_INVALID_WINDOW_HANDLE.
#[win32_derive::dllexport(nolock)]
pub fn GetWindowRgn(_ctx: &mut Context, hWnd: HWND, hRgn: u32) -> i32 {
    if !super::wnd::is_window(hWnd.to_raw()) && hWnd.to_raw() != super::DESKTOP_HWND {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return ERROR;
    }
    let Some(win_rgn) = regions().get(&hWnd.to_raw()).cloned() else {
        return ERROR;
    };
    let mut gdi = gdi32::lock();
    let Some(Object::Region(dst)) = gdi.objects.get_mut(HGDIOBJ::from_raw(hRgn)) else {
        return ERROR;
    };
    *dst = win_rgn;
    gdi32::region_type(dst)
}

/// Wine: dlls/win32u/window.c NtUserSetWindowRgn: sets or clears a window's region. When
/// `hRgn` is non-NULL, the system takes ownership of `hRgn` (deleting the GDI handle on
/// success) and stores a copy of its rectangles. Returns non-zero on success, 0 on failure.
#[win32_derive::dllexport(nolock)]
pub fn SetWindowRgn(ctx: &mut Context, hWnd: HWND, hRgn: u32, bRedraw: bool) -> i32 {
    let hwnd = hWnd.to_raw();
    if !super::wnd::is_window(hwnd) {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return 0;
    }
    if hRgn != 0 {
        let rgn = match gdi32::lock().objects.get(HGDIOBJ::from_raw(hRgn)) {
            Some(Object::Region(r)) => r.clone(),
            _ => return 0,
        };
        regions().insert(hwnd, rgn);
        gdi32::DeleteObject(ctx, HGDIOBJ::from_raw(hRgn));
        crate::faked::faked!(
            "user32",
            "SetWindowRgn: region stored and redrawn, but window painting and hit-testing are not clipped to it"
        );
    } else {
        regions().remove(&hwnd);
    }
    if bRedraw {
        super::paint::redraw(
            ctx,
            hwnd,
            None,
            0,
            super::paint::RDW_INVALIDATE
                | super::paint::RDW_ERASE
                | super::paint::RDW_FRAME
                | super::paint::RDW_ALLCHILDREN,
        );
    }
    1
}

/// Wine: dlls/win32u/dce.c NtUserInvalidateRgn: adds `hRgn` (or the entire client area when
/// NULL) to the window's update region. Fails with ERROR_INVALID_WINDOW_HANDLE when `hWnd` is
/// NULL or invalid.
// provenance: wine-port dlls/win32u/dce.c NtUserInvalidateRgn (LGPL-2.1-or-later)
#[win32_derive::dllexport(nolock)]
pub fn InvalidateRgn(ctx: &mut Context, hWnd: HWND, hRgn: u32, bErase: bool) -> bool {
    if hWnd.is_null() {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return false;
    }
    let flags = super::paint::RDW_INVALIDATE | if bErase { super::paint::RDW_ERASE } else { 0 };
    super::paint::redraw(ctx, hWnd.to_raw(), None, hRgn, flags)
}

/// Wine: dlls/win32u/dce.c NtUserValidateRgn: removes `hRgn` (or the entire client area when
/// NULL) from the window's update region. Fails with ERROR_INVALID_WINDOW_HANDLE when `hWnd`
/// is NULL or invalid.
// provenance: wine-port dlls/win32u/dce.c NtUserValidateRgn (LGPL-2.1-or-later)
#[win32_derive::dllexport(nolock)]
pub fn ValidateRgn(ctx: &mut Context, hWnd: HWND, hRgn: u32) -> bool {
    if hWnd.is_null() {
        crate::kernel32::set_last_error(ERROR_INVALID_WINDOW_HANDLE);
        return false;
    }
    super::paint::redraw(ctx, hWnd.to_raw(), None, hRgn, super::paint::RDW_VALIDATE)
}
