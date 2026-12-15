//! Functions winapi doesn't implement (generated from Wine's .spec argument lists for
//! Warcraft II Remastered's imports): each reports the call and returns its failure
//! value, or succeeds silently where doing nothing is right.
// provenance-file: wine-data/fact wine-12.0-rc1 dlls/user32/user32.spec (export names and argument counts)

#![allow(non_snake_case)]

use runtime::Context;

#[win32_derive::dllexport]
pub fn AttachThreadInput(_ctx: &mut Context, _a0: u32, _a1: u32, _a2: u32) -> u32 {
    0x1
}

#[win32_derive::dllexport]
pub fn CopyImage(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("user32!CopyImage", 0x0u32, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport]
pub fn CreateIconFromResource(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("user32!CreateIconFromResource", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn CreateIconIndirect(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("user32!CreateIconIndirect", 0x0u32, a0)
}

#[win32_derive::dllexport]
pub fn DestroyAcceleratorTable(_ctx: &mut Context, _a0: u32) -> u32 {
    0x1
}

#[win32_derive::dllexport]
pub fn DestroyCursor(_ctx: &mut Context, _a0: u32) -> u32 {
    0x1
}

#[win32_derive::dllexport]
pub fn DestroyIcon(_ctx: &mut Context, _a0: u32) -> u32 {
    0x1
}

#[win32_derive::dllexport]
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

#[win32_derive::dllexport]
pub fn EnumThreadWindows(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("user32!EnumThreadWindows", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn FlashWindowEx(_ctx: &mut Context, _a0: u32) -> u32 {
    0x0
}

#[win32_derive::dllexport]
pub fn GetClipboardSequenceNumber(_ctx: &mut Context) -> u32 {
    0x0
}

#[win32_derive::dllexport]
pub fn GetDoubleClickTime(_ctx: &mut Context) -> u32 {
    0x1f4
}

#[win32_derive::dllexport]
pub fn GetKeyboardLayout(_ctx: &mut Context, _a0: u32) -> u32 {
    0x4090409
}

/// LoadKeyboardLayoutEx (undocumented; Windows exports it, and Wine's input tests call it through
/// GetProcAddress without a NULL check): no layout to replace gives NULL; otherwise the layout
/// named isn't loaded and the one (US) layout there is (GetKeyboardLayout's) comes back, as Wine's
/// semi-stub LoadKeyboardLayoutW returns its locale's default layout.
// Wine: dlls/user32/input.c LoadKeyboardLayoutEx (`if (!layout) return NULL;`, then
// LoadKeyboardLayoutW's "returning default layout"); tests/input.c test_LoadKeyboardLayoutEx.
#[win32_derive::dllexport]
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

#[win32_derive::dllexport]
pub fn GetMessageExtraInfo(_ctx: &mut Context) -> u32 {
    0x0
}

#[win32_derive::dllexport]
pub fn GetRawInputData(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("user32!GetRawInputData", 0xffffffffu32, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport]
pub fn GetRawInputDeviceInfoA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("user32!GetRawInputDeviceInfoA", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn GetRawInputDeviceList(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("user32!GetRawInputDeviceList", 0xffffffffu32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn RegisterDeviceNotificationW(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("user32!RegisterDeviceNotificationW", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn RegisterRawInputDevices(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("user32!RegisterRawInputDevices", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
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

#[win32_derive::dllexport]
pub fn SetWindowRgn(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("user32!SetWindowRgn", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn ToUnicode(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32, a5: u32) -> u32 {
    crate::unimplemented_call!("user32!ToUnicode", 0x0u32, a0, a1, a2, a3, a4, a5)
}

#[win32_derive::dllexport]
pub fn TrackMouseEvent(_ctx: &mut Context, _a0: u32) -> u32 {
    // (Issue 1031: unlogged.)
    crate::faked::faked!(
        "user32",
        "TrackMouseEvent: no WM_MOUSELEAVE or WM_MOUSEHOVER is sent (TRUE)"
    );
    0x1
}

#[win32_derive::dllexport]
pub fn UnregisterDeviceNotification(_ctx: &mut Context, _a0: u32) -> u32 {
    0x1
}
