//! xinput1_4.dll: XInput controllers, as Windows 8 and later name it. None is connected, and
//! every call answers as xinput1_3's does (the same code); the exports and ordinals are 1_4's
//! own (dlls/xinput1_4/xinput1_4.spec: no XInputGetDSoundAudioDeviceGuids; XInputGetStateEx,
//! XInputGetCapabilitiesEx and XInputGetAudioDeviceIds).

use runtime::Context;

use super::xinput1_3::{keystroke_answer, pad_answer, state_answer};

fn no_controller() {
    crate::faked::faked!(
        "xinput1_4",
        "no XInput controller connected (the browser's gamepads aren't routed to XInput): ERROR_DEVICE_NOT_CONNECTED"
    );
}

// Microsoft: "XInputGetState function"
// Wine: dlls/xinput1_4/xinput1_4.spec XInputGetState
#[win32_derive::dllexport]
pub fn XInputGetState(_ctx: &mut Context, dwUserIndex: u32, pState: u32) -> u32 {
    state_answer(no_controller, dwUserIndex, pState)
}

/// Ordinal 2 (xinput1_4.spec): XInputGetState.
// Wine: dlls/xinput1_4/xinput1_4.spec ordinal2
#[win32_derive::dllexport]
pub fn ordinal2(ctx: &mut Context, dwUserIndex: u32, pState: u32) -> u32 {
    XInputGetState(ctx, dwUserIndex, pState)
}

// Microsoft: "XInputSetState function"
// Wine: dlls/xinput1_4/xinput1_4.spec XInputSetState
#[win32_derive::dllexport]
pub fn XInputSetState(_ctx: &mut Context, dwUserIndex: u32, pVibration: u32) -> u32 {
    let _ = pVibration;
    pad_answer(no_controller, dwUserIndex)
}

/// Ordinal 3 (xinput1_4.spec): XInputSetState.
// Wine: dlls/xinput1_4/xinput1_4.spec ordinal3
#[win32_derive::dllexport]
pub fn ordinal3(ctx: &mut Context, dwUserIndex: u32, pVibration: u32) -> u32 {
    XInputSetState(ctx, dwUserIndex, pVibration)
}

// Microsoft: "XInputGetCapabilities function"
// Wine: dlls/xinput1_4/xinput1_4.spec XInputGetCapabilities
#[win32_derive::dllexport]
pub fn XInputGetCapabilities(
    _ctx: &mut Context,
    dwUserIndex: u32,
    dwFlags: u32,
    pCapabilities: u32,
) -> u32 {
    let _ = (dwFlags, pCapabilities);
    pad_answer(no_controller, dwUserIndex)
}

/// Ordinal 4 (xinput1_4.spec): XInputGetCapabilities.
// Wine: dlls/xinput1_4/xinput1_4.spec ordinal4
#[win32_derive::dllexport]
pub fn ordinal4(ctx: &mut Context, dwUserIndex: u32, dwFlags: u32, pCapabilities: u32) -> u32 {
    XInputGetCapabilities(ctx, dwUserIndex, dwFlags, pCapabilities)
}

// Microsoft: "XInputEnable function"
// Wine: dlls/xinput1_4/xinput1_4.spec XInputEnable
#[win32_derive::dllexport]
pub fn XInputEnable(_ctx: &mut Context, enable: u32) {
    let _ = enable;
    no_controller();
}

/// Ordinal 5 (xinput1_4.spec): XInputEnable.
// Wine: dlls/xinput1_4/xinput1_4.spec ordinal5
#[win32_derive::dllexport]
pub fn ordinal5(ctx: &mut Context, enable: u32) {
    XInputEnable(ctx, enable);
}

// Microsoft: "XInputGetBatteryInformation function"
// Wine: dlls/xinput1_4/xinput1_4.spec XInputGetBatteryInformation
#[win32_derive::dllexport]
pub fn XInputGetBatteryInformation(
    _ctx: &mut Context,
    dwUserIndex: u32,
    devType: u32,
    pBatteryInformation: u32,
) -> u32 {
    let _ = (devType, pBatteryInformation);
    pad_answer(no_controller, dwUserIndex)
}

/// Ordinal 7 (xinput1_4.spec): XInputGetBatteryInformation.
// Wine: dlls/xinput1_4/xinput1_4.spec ordinal7
#[win32_derive::dllexport]
pub fn ordinal7(
    ctx: &mut Context,
    dwUserIndex: u32,
    devType: u32,
    pBatteryInformation: u32,
) -> u32 {
    XInputGetBatteryInformation(ctx, dwUserIndex, devType, pBatteryInformation)
}

// Microsoft: "XInputGetKeystroke function"
// Wine: dlls/xinput1_4/xinput1_4.spec XInputGetKeystroke
#[win32_derive::dllexport]
pub fn XInputGetKeystroke(
    _ctx: &mut Context,
    dwUserIndex: u32,
    dwReserved: u32,
    pKeystroke: u32,
) -> u32 {
    let _ = (dwReserved, pKeystroke);
    keystroke_answer(no_controller, dwUserIndex)
}

/// Ordinal 8 (xinput1_4.spec): XInputGetKeystroke.
// Wine: dlls/xinput1_4/xinput1_4.spec ordinal8
#[win32_derive::dllexport]
pub fn ordinal8(ctx: &mut Context, dwUserIndex: u32, dwReserved: u32, pKeystroke: u32) -> u32 {
    XInputGetKeystroke(ctx, dwUserIndex, dwReserved, pKeystroke)
}

// Microsoft: "XInputGetAudioDeviceIds function"
// Wine: dlls/xinput1_4/xinput1_4.spec XInputGetAudioDeviceIds
#[win32_derive::dllexport]
pub fn XInputGetAudioDeviceIds(
    _ctx: &mut Context,
    dwUserIndex: u32,
    pRenderDeviceId: u32,
    pRenderCount: u32,
    pCaptureDeviceId: u32,
    pCaptureCount: u32,
) -> u32 {
    let _ = (
        pRenderDeviceId,
        pRenderCount,
        pCaptureDeviceId,
        pCaptureCount,
    );
    pad_answer(no_controller, dwUserIndex)
}

/// Ordinal 10 (xinput1_4.spec): XInputGetAudioDeviceIds.
// Wine: dlls/xinput1_4/xinput1_4.spec ordinal10
#[win32_derive::dllexport]
pub fn ordinal10(
    ctx: &mut Context,
    dwUserIndex: u32,
    pRenderDeviceId: u32,
    pRenderCount: u32,
    pCaptureDeviceId: u32,
    pCaptureCount: u32,
) -> u32 {
    XInputGetAudioDeviceIds(
        ctx,
        dwUserIndex,
        pRenderDeviceId,
        pRenderCount,
        pCaptureDeviceId,
        pCaptureCount,
    )
}

// Microsoft: "XInputGetStateEx function"
// Wine: dlls/xinput1_4/xinput1_4.spec XInputGetStateEx
#[win32_derive::dllexport]
pub fn XInputGetStateEx(_ctx: &mut Context, dwUserIndex: u32, pState: u32) -> u32 {
    state_answer(no_controller, dwUserIndex, pState)
}

/// Ordinal 100 (xinput1_4.spec): XInputGetStateEx.
// Wine: dlls/xinput1_4/xinput1_4.spec ordinal100
#[win32_derive::dllexport]
pub fn ordinal100(ctx: &mut Context, dwUserIndex: u32, pState: u32) -> u32 {
    XInputGetStateEx(ctx, dwUserIndex, pState)
}

// Wine: include/xinput.h XInputGetCapabilitiesEx (undocumented by Microsoft)
#[win32_derive::dllexport]
pub fn XInputGetCapabilitiesEx(
    _ctx: &mut Context,
    dwUnknown: u32,
    dwUserIndex: u32,
    dwFlags: u32,
    pCapabilities: u32,
) -> u32 {
    let _ = (dwUnknown, dwFlags, pCapabilities);
    pad_answer(no_controller, dwUserIndex)
}

/// Ordinal 108 (xinput1_4.spec): XInputGetCapabilitiesEx.
// Wine: dlls/xinput1_4/xinput1_4.spec ordinal108
#[win32_derive::dllexport]
pub fn ordinal108(
    ctx: &mut Context,
    dwUnknown: u32,
    dwUserIndex: u32,
    dwFlags: u32,
    pCapabilities: u32,
) -> u32 {
    XInputGetCapabilitiesEx(ctx, dwUnknown, dwUserIndex, dwFlags, pCapabilities)
}

#[cfg(test)]
#[path = "xinput1_4_tests.rs"]
mod xinput1_4_tests;
