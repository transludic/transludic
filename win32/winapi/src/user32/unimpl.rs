//! Functions winapi doesn't implement (generated from Wine's .spec argument lists for
//! Warcraft II Remastered's imports): each reports the call and returns its failure
//! value, or succeeds silently where doing nothing is right.

#![allow(non_snake_case)]

use runtime::Context;

#[win32_derive::dllexport]
pub fn AttachThreadInput(_ctx: &mut Context, _a0: u32, _a1: u32, _a2: u32) -> u32 {
    0x1
}

#[win32_derive::dllexport]
pub fn CallNextHookEx(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("user32!CallNextHookEx", 0x0u32, a0, a1, a2, a3)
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
pub fn DefDlgProcA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("user32!DefDlgProcA", 0x0u32, a0, a1, a2, a3)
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
pub fn EnumWindows(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("user32!EnumWindows", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn FlashWindowEx(_ctx: &mut Context, _a0: u32) -> u32 {
    0x0
}

#[win32_derive::dllexport]
pub fn GetClassInfoA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("user32!GetClassInfoA", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn GetClassNameA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("user32!GetClassNameA", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn GetClipCursor(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("user32!GetClipCursor", 0x0u32, a0)
}

#[win32_derive::dllexport]
pub fn GetClipboardSequenceNumber(_ctx: &mut Context) -> u32 {
    0x0
}

#[win32_derive::dllexport]
pub fn GetDlgCtrlID(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("user32!GetDlgCtrlID", 0x0u32, a0)
}

#[win32_derive::dllexport]
pub fn GetDlgItemTextA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("user32!GetDlgItemTextA", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn GetDoubleClickTime(_ctx: &mut Context) -> u32 {
    0x1f4
}

#[win32_derive::dllexport]
pub fn GetKeyboardLayout(_ctx: &mut Context, _a0: u32) -> u32 {
    0x4090409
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
pub fn GetTopWindow(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("user32!GetTopWindow", 0x0u32, a0)
}

#[win32_derive::dllexport]
pub fn GetUpdateRgn(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("user32!GetUpdateRgn", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn GetWindow(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("user32!GetWindow", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn GetWindowTextLengthA(_ctx: &mut Context, _a0: u32) -> u32 {
    0x0
}

#[win32_derive::dllexport]
pub fn GetWindowTextLengthW(_ctx: &mut Context, _a0: u32) -> u32 {
    0x0
}

#[win32_derive::dllexport]
pub fn IsClipboardFormatAvailable(_ctx: &mut Context, _a0: u32) -> u32 {
    0x0
}

#[win32_derive::dllexport]
pub fn IsDialogMessageA(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("user32!IsDialogMessageA", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn LoadAcceleratorsA(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("user32!LoadAcceleratorsA", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn LoadStringA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("user32!LoadStringA", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn MessageBeep(_ctx: &mut Context, _a0: u32) -> u32 {
    0x1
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
pub fn SetDlgItemTextA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("user32!SetDlgItemTextA", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn SetLayeredWindowAttributes(
    _ctx: &mut Context,
    _a0: u32,
    _a1: u32,
    _a2: u32,
    _a3: u32,
) -> u32 {
    0x1
}

#[win32_derive::dllexport]
pub fn SetWindowRgn(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("user32!SetWindowRgn", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn SetWindowTextW(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("user32!SetWindowTextW", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn SetWindowsHookExW(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("user32!SetWindowsHookExW", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn ToUnicode(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32, a5: u32) -> u32 {
    crate::unimplemented_call!("user32!ToUnicode", 0x0u32, a0, a1, a2, a3, a4, a5)
}

#[win32_derive::dllexport]
pub fn TrackMouseEvent(_ctx: &mut Context, _a0: u32) -> u32 {
    0x1
}

#[win32_derive::dllexport]
pub fn UnhookWindowsHookEx(_ctx: &mut Context, _a0: u32) -> u32 {
    0x1
}

#[win32_derive::dllexport]
pub fn UnregisterClassA(_ctx: &mut Context, _a0: u32, _a1: u32) -> u32 {
    0x1
}

#[win32_derive::dllexport]
pub fn UnregisterClassW(_ctx: &mut Context, _a0: u32, _a1: u32) -> u32 {
    0x1
}

#[win32_derive::dllexport]
pub fn UnregisterDeviceNotification(_ctx: &mut Context, _a0: u32) -> u32 {
    0x1
}
