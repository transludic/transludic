// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// FlashWindowEx follows Wine's dlls/win32u/window.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/win32u/window.c:
//   Copyright 1993, 1994 Alexandre Julliard
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! Functions winapi doesn't implement (generated from Wine's .spec argument lists for
//! Warcraft II Remastered's imports): each reports the call and returns its failure
//! value, or succeeds silently where doing nothing is right.
// provenance-file: wine-data/fact wine-12.0-rc1 dlls/user32/user32.spec (export names and argument counts)

#![allow(non_snake_case)]

use runtime::Context;

// Wine: dlls/user32/cursoricon.c CreateIconFromResource
#[win32_derive::dllexport(nolock)]
pub fn CreateIconFromResource(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("user32!CreateIconFromResource", 0x0u32, a0, a1, a2, a3)
}

/// Wine: dlls/win32u/cursoricon.c NtUserDestroyCursor (DestroyCursor and DestroyIcon): FALSE for
/// a handle that isn't a cursor or icon (NULL included), TRUE once freed (or for a shared one,
/// which stays). Cursors and icons here are stable handles with nothing behind them to free, so
/// any non-NULL handle is TRUE (faked).
fn destroy_cursor(handle: u32, what: &str) -> u32 {
    if handle == 0 {
        return 0;
    }
    crate::faked::faked!(
        "user32",
        "DestroyCursor/DestroyIcon: nothing is freed (handles are stable stand-ins), any non-NULL handle TRUE"
    );
    log::debug!("{what}({handle:#x}): nothing to free");
    1
}

/// Wine: dlls/user32/cursoricon.c DestroyCursor (NtUserDestroyCursor); see destroy_cursor.
#[win32_derive::dllexport(nolock)]
pub fn DestroyCursor(ctx: &mut Context, hCursor: u32) -> u32 {
    // CreateIconIndirect's icons are freed (cursoricon.rs).
    if let Some(r) = super::cursoricon::destroy(ctx, hCursor) {
        return r as u32;
    }
    destroy_cursor(hCursor, "DestroyCursor")
}

/// Wine: dlls/user32/cursoricon.c DestroyIcon (NtUserDestroyCursor); see destroy_cursor.
#[win32_derive::dllexport(nolock)]
pub fn DestroyIcon(ctx: &mut Context, hIcon: u32) -> u32 {
    // CreateIconIndirect's icons are freed (cursoricon.rs).
    if let Some(r) = super::cursoricon::destroy(ctx, hIcon) {
        return r as u32;
    }
    destroy_cursor(hIcon, "DestroyIcon")
}

// Wine: dlls/user32/dialog.c DialogBoxIndirectParamW
#[win32_derive::dllexport(nolock)]
pub fn DialogBoxIndirectParamW(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
) -> u32 {
    crate::unimplemented_call!("user32!DialogBoxIndirectParamW", 0x0u32, a0, a1, a2, a3, a4)
}

/// Wine: dlls/win32u/window.c NtUserFlashWindowEx: a NULL FLASHWINFO is FALSE with
/// ERROR_NOACCESS; no window, a cbSize that isn't sizeof(FLASHWINFO) (20) or a handle that
/// isn't a window FALSE with ERROR_INVALID_PARAMETER. Otherwise (a minimized window TRUE) the
/// result is the caption's state before the call: Microsoft's documentation ("nonzero if the
/// window caption was drawn as active before the call") and Windows' result in Wine's win.c
/// test_FlashWindowEx (an inactive window: FALSE, a todo_wine there, where Wine returns
/// !WIN_NCACTIVATED for dwFlags set); dwFlags 0 is Wine's foreground test. Nothing flashes here
/// and no WM_NCACTIVATE is sent (faked); the caption counts as active for the thread's active
/// window (activate.rs caption_active: a never-shown host window isn't).
// provenance: wine-port dlls/win32u/window.c NtUserFlashWindowEx (LGPL-2.1-or-later)
fn flash_window_impl(ctx: &mut Context, hwnd: u32, flags: u32) -> u32 {
    const ERROR_INVALID_PARAMETER: u32 = 87;
    if hwnd == 0 || !super::wnd::is_window(hwnd) {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    crate::faked::faked!(
        "user32",
        "FlashWindow/FlashWindowEx: nothing flashes and no WM_NCACTIVATE is sent"
    );
    if super::IsIconic(ctx, super::HWND::from_raw(hwnd)) {
        return 1;
    }
    let active = if flags != 0 {
        super::activate::caption_active(ctx.thread_id, hwnd)
    } else {
        super::activate::foreground_window() == hwnd
    };
    u32::from(active)
}

// Wine: dlls/win32u/window.c NtUserFlashWindowEx (as flash_window_impl above)
// provenance: wine-port dlls/win32u/window.c NtUserFlashWindowEx (LGPL-2.1-or-later)
#[win32_derive::dllexport(nolock)]
pub fn FlashWindowEx(ctx: &mut Context, pfwi: u32) -> u32 {
    const ERROR_NOACCESS: u32 = 998;
    const ERROR_INVALID_PARAMETER: u32 = 87;
    if pfwi == 0 {
        crate::kernel32::set_last_error(ERROR_NOACCESS);
        return 0;
    }
    // FLASHWINFO: cbSize, hwnd, dwFlags, uCount, dwTimeout.
    let [cb_size, hwnd, flags] = ctx.memory.read::<[u32; 3]>(pfwi);
    if cb_size != 20 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    flash_window_impl(ctx, hwnd, flags)
}

/// Wine: dlls/user32/win.c FlashWindow: forwards to FlashWindowEx with FLASHW_ALL (if bInvert)
/// or FLASHW_STOP (if !bInvert), uCount = 1, dwTimeout = 0.
#[win32_derive::dllexport(nolock)]
pub fn FlashWindow(ctx: &mut Context, hWnd: super::HWND, bInvert: bool) -> u32 {
    const FLASHW_ALL: u32 = 3;
    const FLASHW_STOP: u32 = 0;
    flash_window_impl(
        ctx,
        hWnd.to_raw(),
        if bInvert { FLASHW_ALL } else { FLASHW_STOP },
    )
}

static DOUBLE_CLICK_TIME: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(500);
static MOUSE_BUTTONS_SWAPPED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub(super) fn double_click_time_get() -> u32 {
    DOUBLE_CLICK_TIME.load(std::sync::atomic::Ordering::Relaxed)
}

pub(super) fn double_click_time_set(ms: u32) {
    crate::faked::faked!(
        "user32",
        "SetDoubleClickTime/SPI_SETDOUBLECLICKTIME: stored value is not used to synthesize WM_*BUTTONDBLCLK messages"
    );
    let val = if ms == 0 { 500 } else { ms.min(5000) };
    DOUBLE_CLICK_TIME.store(val, std::sync::atomic::Ordering::Relaxed);
}

pub(super) fn mouse_buttons_swapped_get() -> bool {
    MOUSE_BUTTONS_SWAPPED.load(std::sync::atomic::Ordering::Relaxed)
}

pub(super) fn mouse_buttons_swapped_set(swap: bool) -> bool {
    MOUSE_BUTTONS_SWAPPED.swap(swap, std::sync::atomic::Ordering::Relaxed)
}

/// Wine: dlls/win32u/sysparams.c NtUserGetDoubleClickTime: SPI_GETDOUBLECLICKTIME, whose
/// default (DoubleClickSpeed, no registry value) is 500 ms.
#[win32_derive::dllexport(nolock)]
pub fn GetDoubleClickTime(_ctx: &mut Context) -> u32 {
    double_click_time_get()
}

/// Wine: dlls/win32u/sysparams.c NtUserSetDoubleClickTime: sets the double-click time (0 resets
/// to 500 ms, values above 5000 ms clamp to 5000).
#[win32_derive::dllexport]
pub fn SetDoubleClickTime(_ctx: &mut Context, uInterval: u32) -> bool {
    double_click_time_set(uInterval);
    true
}

/// Wine: dlls/win32u/sysparams.c NtUserSwapMouseButton: swaps or restores left/right mouse
/// buttons and returns the previous state.
#[win32_derive::dllexport]
pub fn SwapMouseButton(_ctx: &mut Context, fSwap: bool) -> bool {
    mouse_buttons_swapped_set(fSwap)
}

/// Wine: dlls/win32u/input.c NtUserGetKeyboardLayout: the thread's layout, US English
/// (0x04090409) here, the one layout there is (LoadKeyboardLayoutEx).
#[win32_derive::dllexport(nolock)]
pub fn GetKeyboardLayout(_ctx: &mut Context, _a0: u32) -> u32 {
    0x4090409
}

/// LoadKeyboardLayoutEx (undocumented; Windows exports it, and Wine's input tests call it through
/// GetProcAddress without a NULL check): no layout to replace gives NULL; otherwise the layout
/// named isn't loaded and the one (US) layout there is (GetKeyboardLayout's) comes back, as Wine's
/// semi-stub LoadKeyboardLayoutW returns its locale's default layout.
// Wine: dlls/user32/input.c LoadKeyboardLayoutEx (`if (!layout) return NULL;`, then
// LoadKeyboardLayoutW's "returning default layout"); tests/input.c test_LoadKeyboardLayoutEx.
#[win32_derive::dllexport(nolock)]
pub fn LoadKeyboardLayoutEx(ctx: &mut Context, layout: u32, _name: u32, _flags: u32) -> u32 {
    if layout == 0 {
        return 0;
    }
    crate::faked::faked!(
        "user32",
        "LoadKeyboardLayoutEx: no layout is loaded or replaced; the US layout is returned"
    );
    GetKeyboardLayout(ctx, 0)
}

/// Wine: dlls/user32/message.c GetMessageExtraInfo: the extra info of the input message the
/// thread last retrieved (SendInput's dwExtraInfo). Input carries none here: 0 (faked).
#[win32_derive::dllexport(nolock)]
pub fn GetMessageExtraInfo(_ctx: &mut Context) -> u32 {
    crate::faked::faked!(
        "user32",
        "GetMessageExtraInfo: input messages carry no extra info (0)"
    );
    0x0
}

// Wine: dlls/user32/input.c GetRawInputDeviceInfoA
#[win32_derive::dllexport(nolock)]
pub fn GetRawInputDeviceInfoA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("user32!GetRawInputDeviceInfoA", 0x0u32, a0, a1, a2, a3)
}

// Wine: dlls/win32u/rawinput.c NtUserGetRawInputDeviceList
#[win32_derive::dllexport(nolock)]
pub fn GetRawInputDeviceList(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("user32!GetRawInputDeviceList", 0xffffffffu32, a0, a1, a2)
}

static DEV_NOTIFY_HANDLES: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
static NEXT_DEV_NOTIFY: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(0x4d00_0001);

fn register_device_notification(ctx: &Context, recipient: u32, filter: u32, flags: u32) -> u32 {
    const DEVICE_NOTIFY_SERVICE_HANDLE: u32 = 0x1;
    const DEVICE_NOTIFY_ALL_INTERFACE_CLASSES: u32 = 0x4;
    const DBT_DEVTYP_DEVICEINTERFACE: u32 = 5;
    const DBT_DEVTYP_HANDLE: u32 = 6;
    const ERROR_INVALID_DATA: u32 = 13;
    const ERROR_INVALID_PARAMETER: u32 = 87;

    if flags & !(DEVICE_NOTIFY_SERVICE_HANDLE | DEVICE_NOTIFY_ALL_INTERFACE_CLASSES) != 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    if flags & DEVICE_NOTIFY_SERVICE_HANDLE == 0 && !super::wnd::is_window(recipient) {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    if filter == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_DATA);
        return 0;
    }
    let Some(hdr) = crate::guest::user_bytes(&ctx.memory, filter, 8) else {
        crate::guest::bad_pointer("RegisterDeviceNotification", filter);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    };
    let (Some(size_b), Some(type_b)) = (hdr.get(0..4), hdr.get(4..8)) else {
        crate::kernel32::set_last_error(ERROR_INVALID_DATA);
        return 0;
    };
    let (Ok(size_arr), Ok(type_arr)) = (<[u8; 4]>::try_from(size_b), <[u8; 4]>::try_from(type_b))
    else {
        crate::kernel32::set_last_error(ERROR_INVALID_DATA);
        return 0;
    };
    let dbch_size = u32::from_le_bytes(size_arr);
    let dbch_devicetype = u32::from_le_bytes(type_arr);
    if dbch_size < 12
        || (dbch_devicetype != DBT_DEVTYP_DEVICEINTERFACE && dbch_devicetype != DBT_DEVTYP_HANDLE)
    {
        crate::kernel32::set_last_error(ERROR_INVALID_DATA);
        return 0;
    }
    let handle = NEXT_DEV_NOTIFY.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    DEV_NOTIFY_HANDLES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(handle);
    crate::faked::faked!(
        "user32",
        "RegisterDeviceNotification: registration handle tracked, WM_DEVICECHANGE broadcasts aren't delivered"
    );
    handle
}

/// Wine: dlls/user32/input.c RegisterDeviceNotificationA (forwards to RegisterDeviceNotificationW).
#[win32_derive::dllexport(nolock)]
pub fn RegisterDeviceNotificationA(
    ctx: &mut Context,
    hRecipient: u32,
    NotificationFilter: u32,
    Flags: u32,
) -> u32 {
    register_device_notification(ctx, hRecipient, NotificationFilter, Flags)
}

/// Wine: dlls/user32/input.c RegisterDeviceNotificationW: validates flags, window recipient,
/// and DEV_BROADCAST_HDR type, returning a tracked HDEVNOTIFY handle.
#[win32_derive::dllexport(nolock)]
pub fn RegisterDeviceNotificationW(
    ctx: &mut Context,
    hRecipient: u32,
    NotificationFilter: u32,
    Flags: u32,
) -> u32 {
    register_device_notification(ctx, hRecipient, NotificationFilter, Flags)
}

#[win32_derive::dllexport(nolock)]
pub fn SetLayeredWindowAttributes(ctx: &mut Context, a0: u32, _a1: u32, _a2: u32, _a3: u32) -> u32 {
    // (Issue 1031: unlogged.)
    crate::faked::faked!(
        "user32",
        "SetLayeredWindowAttributes: no transparency (TRUE)"
    );
    super::layered_update::note_layered_attributes(ctx, crate::HANDLE::from_raw(a0));
    0x1
}

#[win32_derive::dllexport(nolock)]
pub fn TrackMouseEvent(_ctx: &mut Context, _a0: u32) -> u32 {
    // (Issue 1031: unlogged.)
    crate::faked::faked!(
        "user32",
        "TrackMouseEvent: no WM_MOUSELEAVE or WM_MOUSEHOVER is sent (TRUE)"
    );
    0x1
}

/// Wine: dlls/user32/input.c UnregisterDeviceNotification (I_ScUnregisterDeviceNotification:
/// removes a registered HDEVNOTIFY and returns TRUE; FALSE with ERROR_INVALID_HANDLE otherwise).
#[win32_derive::dllexport(nolock)]
pub fn UnregisterDeviceNotification(_ctx: &mut Context, Handle: u32) -> u32 {
    const ERROR_INVALID_HANDLE: u32 = 6;
    let mut handles = DEV_NOTIFY_HANDLES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let before = handles.len();
    handles.retain(|&h| h != Handle);
    if handles.len() != before {
        return 1;
    }
    crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
    0
}
