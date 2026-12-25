//! Functions winapi doesn't implement (generated from Wine's .spec argument lists for
//! Warcraft II Remastered's imports): each reports the call and returns its failure
//! value, or succeeds silently where doing nothing is right.
// provenance-file: wine-data/fact wine-12.0-rc1 dlls/user32/user32.spec (export names and argument counts)

#![allow(non_snake_case)]

use runtime::Context;

#[win32_derive::dllexport(nolock)]
pub fn CopyImage(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("user32!CopyImage", 0x0u32, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport(nolock)]
pub fn CreateIconFromResource(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("user32!CreateIconFromResource", 0x0u32, a0, a1, a2, a3)
}

/// Wine: dlls/win32u/menu.c NtUserDestroyAcceleratorTable: FALSE for a handle that isn't a
/// table (NULL included), else the table is freed and TRUE. A table here is its module's
/// RT_ACCELERATOR resource (LoadAcceleratorsA's handle is its address): nothing is freed, and
/// any non-NULL handle is taken as one (faked).
#[win32_derive::dllexport(nolock)]
pub fn DestroyAcceleratorTable(_ctx: &mut Context, hAccel: u32) -> u32 {
    if hAccel == 0 {
        return 0;
    }
    crate::faked::faked!(
        "user32",
        "DestroyAcceleratorTable: nothing is freed (a table is its module's resource), any non-NULL handle TRUE"
    );
    1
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

#[win32_derive::dllexport(nolock)]
pub fn EnumThreadWindows(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("user32!EnumThreadWindows", 0x0u32, a0, a1, a2)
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
    if hwnd == 0 || cb_size != 20 || !super::wnd::is_window(hwnd) {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    crate::faked::faked!(
        "user32",
        "FlashWindowEx: nothing flashes and no WM_NCACTIVATE is sent"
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

/// Wine: dlls/user32/clipboard.c GetClipboardSequenceNumber (the server's clipboard seqno,
/// counted on every change). Changes aren't counted here: 0 (faked; issue 1411).
#[win32_derive::dllexport(nolock)]
pub fn GetClipboardSequenceNumber(_ctx: &mut Context) -> u32 {
    crate::faked::faked!(
        "user32",
        "GetClipboardSequenceNumber: clipboard changes aren't counted (0)"
    );
    0x0
}

/// Wine: dlls/win32u/sysparams.c NtUserGetDoubleClickTime: SPI_GETDOUBLECLICKTIME, whose
/// default (DoubleClickSpeed, no registry value) is 500 ms. Nothing here changes it.
#[win32_derive::dllexport(nolock)]
pub fn GetDoubleClickTime(_ctx: &mut Context) -> u32 {
    0x1f4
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

#[win32_derive::dllexport(nolock)]
pub fn GetRawInputDeviceInfoA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("user32!GetRawInputDeviceInfoA", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport(nolock)]
pub fn GetRawInputDeviceList(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("user32!GetRawInputDeviceList", 0xffffffffu32, a0, a1, a2)
}

#[win32_derive::dllexport(nolock)]
pub fn RegisterDeviceNotificationW(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("user32!RegisterDeviceNotificationW", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport(nolock)]
pub fn SetLayeredWindowAttributes(
    _ctx: &mut Context,
    _a0: u32,
    _a1: u32,
    _a2: u32,
    _a3: u32,
) -> u32 {
    // (Issue 1031: unlogged.)
    crate::faked::faked!(
        "user32",
        "SetLayeredWindowAttributes: no transparency (TRUE)"
    );
    0x1
}

#[win32_derive::dllexport(nolock)]
pub fn SetWindowRgn(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("user32!SetWindowRgn", 0x0u32, a0, a1, a2)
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

/// Wine: dlls/user32/input.c UnregisterDeviceNotification (sechost's
/// I_ScUnregisterDeviceNotification: FALSE for a handle it didn't register). No notification
/// is ever registered here (RegisterDeviceNotificationW fails), so nothing is unregistered:
/// TRUE (faked).
#[win32_derive::dllexport(nolock)]
pub fn UnregisterDeviceNotification(_ctx: &mut Context, _a0: u32) -> u32 {
    crate::faked::faked!(
        "user32",
        "UnregisterDeviceNotification: nothing is registered, so nothing is unregistered (TRUE)"
    );
    0x1
}
