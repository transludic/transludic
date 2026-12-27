//! xinput1_3.dll: XInput controllers. None is connected: winapi doesn't route the browser's
//! Gamepad API to XInput, so every pad index answers as Wine's does with no controller plugged
//! in. Programs import XInputGetState, XInputSetState and XInputGetCapabilities by ordinal (2, 3
//! and 4, xinput1_3.spec).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

const XUSER_MAX_COUNT: u32 = 4;
const XUSER_INDEX_ANY: u32 = 0x0000_00ff;
const ERROR_BAD_ARGUMENTS: u32 = 160;
const ERROR_DEVICE_NOT_CONNECTED: u32 = 1167;
const ERROR_EMPTY: u32 = 4306;

fn no_controller() {
    crate::faked::faked!(
        "xinput1_3",
        "no XInput controller connected (the browser's gamepads aren't routed to XInput): Wine's ERROR_DEVICE_NOT_CONNECTED"
    );
}

// The answers, which xinput1_4 gives too: `report` records one as given by the DLL asked.

/// XInputGetState's: ERROR_BAD_ARGUMENTS for no state or a pad past 3, else no device.
pub(crate) fn state_answer(report: fn(), user: u32, state: u32) -> u32 {
    if state == 0 {
        return ERROR_BAD_ARGUMENTS;
    }
    pad_answer(report, user)
}

/// The answer of a call for one pad: ERROR_BAD_ARGUMENTS past pad 3, else no device.
pub(crate) fn pad_answer(report: fn(), user: u32) -> u32 {
    if user >= XUSER_MAX_COUNT {
        return ERROR_BAD_ARGUMENTS;
    }
    report();
    ERROR_DEVICE_NOT_CONNECTED
}

/// XInputGetKeystroke's: as pad_answer, but XUSER_INDEX_ANY is ERROR_EMPTY.
pub(crate) fn keystroke_answer(report: fn(), user: u32) -> u32 {
    if user == XUSER_INDEX_ANY {
        report();
        return ERROR_EMPTY;
    }
    pad_answer(report, user)
}

/// XInputGetState: ERROR_DEVICE_NOT_CONNECTED for pads 0-3, ERROR_BAD_ARGUMENTS for no state
/// or another index.
// Wine: dlls/xinput1_3/main.c XInputGetState -> xinput_get_state (!state or index >=
// XUSER_MAX_COUNT: ERROR_BAD_ARGUMENTS; no device after update_controller_list:
// ERROR_DEVICE_NOT_CONNECTED; *state untouched)
#[win32_derive::dllexport]
pub fn XInputGetState(_ctx: &mut Context, dwUserIndex: u32, pState: u32) -> u32 {
    state_answer(no_controller, dwUserIndex, pState)
}

/// XInputSetState: ERROR_DEVICE_NOT_CONNECTED for pads 0-3, ERROR_BAD_ARGUMENTS otherwise.
// Wine: dlls/xinput1_3/main.c XInputSetState (index >= XUSER_MAX_COUNT: ERROR_BAD_ARGUMENTS; no
// device: ERROR_DEVICE_NOT_CONNECTED; the vibration unread)
#[win32_derive::dllexport]
pub fn XInputSetState(_ctx: &mut Context, dwUserIndex: u32, pVibration: u32) -> u32 {
    let _ = pVibration;
    pad_answer(no_controller, dwUserIndex)
}

/// Ordinal 2 (xinput1_3.spec): XInputGetState.
// Wine: dlls/xinput1_3/xinput1_3.spec "2 stdcall XInputGetState(long ptr)" -> main.c
// XInputGetState (imported by ordinal: the same function).
#[win32_derive::dllexport]
pub fn ordinal2(ctx: &mut Context, dwUserIndex: u32, pState: u32) -> u32 {
    XInputGetState(ctx, dwUserIndex, pState)
}

/// Ordinal 3 (xinput1_3.spec): XInputSetState.
// Wine: dlls/xinput1_3/xinput1_3.spec "3 stdcall XInputSetState(long ptr)" -> main.c
// XInputSetState (imported by ordinal: the same function).
#[win32_derive::dllexport]
pub fn ordinal3(ctx: &mut Context, dwUserIndex: u32, pVibration: u32) -> u32 {
    XInputSetState(ctx, dwUserIndex, pVibration)
}

/// XInputGetCapabilities: ERROR_DEVICE_NOT_CONNECTED for pads 0-3 (no controller here; the
/// structure untouched), ERROR_BAD_ARGUMENTS past pad 3.
// Wine: dlls/xinput1_3/main.c XInputGetCapabilities -> XInputGetCapabilitiesEx (index >=
// XUSER_MAX_COUNT: ERROR_BAD_ARGUMENTS; no device: ERROR_DEVICE_NOT_CONNECTED; *capabilities
// written only on success)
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

/// Ordinal 4 (xinput1_3.spec): XInputGetCapabilities. Crysis's CryInput.dll imports it so and
/// polls it every frame (issue 2120).
// Wine: dlls/xinput1_3/xinput1_3.spec "4 stdcall XInputGetCapabilities(long long ptr)" -> main.c
// XInputGetCapabilities (imported by ordinal: the same function).
#[win32_derive::dllexport]
pub fn ordinal4(ctx: &mut Context, dwUserIndex: u32, dwFlags: u32, pCapabilities: u32) -> u32 {
    XInputGetCapabilities(ctx, dwUserIndex, dwFlags, pCapabilities)
}

/// XInputEnable: enables or disables XInput reporting; no-op with no controllers connected.
// Wine: dlls/xinput1_3/main.c XInputEnable (loops over controllers 0..XUSER_MAX_COUNT, skips
// disconnected slots).
#[win32_derive::dllexport]
pub fn XInputEnable(_ctx: &mut Context, enable: u32) {
    let _ = enable;
    no_controller();
}

/// Ordinal 5 (xinput1_3.spec): XInputEnable.
// Wine: dlls/xinput1_3/xinput1_3.spec "5 stdcall XInputEnable(long)" -> main.c XInputEnable.
#[win32_derive::dllexport]
pub fn ordinal5(ctx: &mut Context, enable: u32) {
    XInputEnable(ctx, enable);
}

/// XInputGetDSoundAudioDeviceGuids: ERROR_BAD_ARGUMENTS for invalid index or NULL GUID pointers,
/// ERROR_DEVICE_NOT_CONNECTED for pads 0-3 with no controller connected.
// Wine: dlls/xinput1_3/main.c XInputGetDSoundAudioDeviceGuids (index >= XUSER_MAX_COUNT ||
// !render_guid || !capture_guid -> ERROR_BAD_ARGUMENTS; no device -> ERROR_DEVICE_NOT_CONNECTED).
#[win32_derive::dllexport]
pub fn XInputGetDSoundAudioDeviceGuids(
    _ctx: &mut Context,
    dwUserIndex: u32,
    pDSoundRenderGuid: u32,
    pDSoundCaptureGuid: u32,
) -> u32 {
    if dwUserIndex >= XUSER_MAX_COUNT || pDSoundRenderGuid == 0 || pDSoundCaptureGuid == 0 {
        return ERROR_BAD_ARGUMENTS;
    }
    no_controller();
    ERROR_DEVICE_NOT_CONNECTED
}

/// Ordinal 6 (xinput1_3.spec): XInputGetDSoundAudioDeviceGuids.
// Wine: dlls/xinput1_3/xinput1_3.spec "6 stdcall XInputGetDSoundAudioDeviceGuids(long ptr ptr)"
// -> main.c XInputGetDSoundAudioDeviceGuids.
#[win32_derive::dllexport]
pub fn ordinal6(
    ctx: &mut Context,
    dwUserIndex: u32,
    pDSoundRenderGuid: u32,
    pDSoundCaptureGuid: u32,
) -> u32 {
    XInputGetDSoundAudioDeviceGuids(ctx, dwUserIndex, pDSoundRenderGuid, pDSoundCaptureGuid)
}

/// XInputGetBatteryInformation: ERROR_BAD_ARGUMENTS past pad 3, ERROR_DEVICE_NOT_CONNECTED for
/// pads 0-3 (leaving *pBatteryInformation untouched).
// Wine: dlls/xinput1_3/main.c XInputGetBatteryInformation (index >= XUSER_MAX_COUNT ->
// ERROR_BAD_ARGUMENTS; no device -> ERROR_DEVICE_NOT_CONNECTED).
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

/// Ordinal 7 (xinput1_3.spec): XInputGetBatteryInformation.
// Wine: dlls/xinput1_3/xinput1_3.spec "7 stdcall XInputGetBatteryInformation(long long ptr)"
// -> main.c XInputGetBatteryInformation.
#[win32_derive::dllexport]
pub fn ordinal7(
    ctx: &mut Context,
    dwUserIndex: u32,
    devType: u32,
    pBatteryInformation: u32,
) -> u32 {
    XInputGetBatteryInformation(ctx, dwUserIndex, devType, pBatteryInformation)
}

/// XInputGetKeystroke: ERROR_BAD_ARGUMENTS for invalid index, ERROR_EMPTY for XUSER_INDEX_ANY
/// when no pad has events, ERROR_DEVICE_NOT_CONNECTED for pads 0-3 with no controller connected.
// Wine: dlls/xinput1_3/main.c XInputGetKeystroke (index >= XUSER_MAX_COUNT && index !=
// XUSER_INDEX_ANY -> ERROR_BAD_ARGUMENTS; XUSER_INDEX_ANY loops 0..4 and returns ERROR_EMPTY;
// pad 0..4 delegates to check_for_keystroke -> xinput_get_state -> ERROR_DEVICE_NOT_CONNECTED).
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

/// Ordinal 8 (xinput1_3.spec): XInputGetKeystroke.
// Wine: dlls/xinput1_3/xinput1_3.spec "8 stdcall XInputGetKeystroke(long long ptr)" -> main.c
// XInputGetKeystroke.
#[win32_derive::dllexport]
pub fn ordinal8(ctx: &mut Context, dwUserIndex: u32, dwReserved: u32, pKeystroke: u32) -> u32 {
    XInputGetKeystroke(ctx, dwUserIndex, dwReserved, pKeystroke)
}

/// XInputGetStateEx: identical to XInputGetState with no controller connected (returns
/// ERROR_BAD_ARGUMENTS for NULL state or index >= XUSER_MAX_COUNT, ERROR_DEVICE_NOT_CONNECTED
/// for pads 0-3).
// Wine: dlls/xinput1_3/main.c XInputGetStateEx -> xinput_get_state.
#[win32_derive::dllexport]
pub fn XInputGetStateEx(ctx: &mut Context, dwUserIndex: u32, pState: u32) -> u32 {
    XInputGetState(ctx, dwUserIndex, pState)
}

/// Ordinal 100 (xinput1_3.spec): XInputGetStateEx.
// Wine: dlls/xinput1_3/xinput1_3.spec "100 stdcall XInputGetStateEx(long ptr)" -> main.c
// XInputGetStateEx.
#[win32_derive::dllexport]
pub fn ordinal100(ctx: &mut Context, dwUserIndex: u32, pState: u32) -> u32 {
    XInputGetStateEx(ctx, dwUserIndex, pState)
}

#[cfg(test)]
#[path = "xinput1_3_extra_tests.rs"]
mod xinput1_3_extra_tests;
#[cfg(test)]
#[path = "xinput1_3_tests.rs"]
mod xinput1_3_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// Wine's tests/xinput.c test_get_state/test_set_state on a machine with no controller:
    /// ERROR_DEVICE_NOT_CONNECTED for 0-3 (state untouched), ERROR_BAD_ARGUMENTS for
    /// XUSER_MAX_COUNT+ and a NULL state; through the ordinals too.
    /// Wine: dlls/xinput1_3/main.c XInputGetCapabilitiesEx with no controller (the capabilities
    /// untouched).
    #[test]
    fn no_controller_capabilities() {
        let mut ctx = crate::test_util::context();
        crate::guest::write_bytes(&mut ctx.memory, 0x2000, &[0xaa; 20]);
        for i in 0..XUSER_MAX_COUNT {
            assert_eq!(
                XInputGetCapabilities(&mut ctx, i, 1, 0x2000),
                ERROR_DEVICE_NOT_CONNECTED
            );
        }
        assert_eq!(
            XInputGetCapabilities(&mut ctx, XUSER_MAX_COUNT, 0, 0x2000),
            ERROR_BAD_ARGUMENTS
        );
        assert_eq!(ctx.memory.read::<[u8; 20]>(0x2000), [0xaa; 20]);
    }

    #[test]
    fn no_controller_answers() {
        let mut ctx = crate::test_util::context();
        crate::guest::write_bytes(&mut ctx.memory, 0x2000, &[0xaa; 16]);
        for i in 0..XUSER_MAX_COUNT {
            assert_eq!(
                XInputGetState(&mut ctx, i, 0x2000),
                ERROR_DEVICE_NOT_CONNECTED
            );
            assert_eq!(ordinal2(&mut ctx, i, 0x2000), ERROR_DEVICE_NOT_CONNECTED);
            assert_eq!(
                XInputSetState(&mut ctx, i, 0x3000),
                ERROR_DEVICE_NOT_CONNECTED
            );
            assert_eq!(ordinal3(&mut ctx, i, 0x3000), ERROR_DEVICE_NOT_CONNECTED);
        }
        assert_eq!(ctx.memory.read::<[u8; 16]>(0x2000), [0xaa; 16]);
        assert_eq!(
            XInputGetState(&mut ctx, XUSER_MAX_COUNT, 0x2000),
            ERROR_BAD_ARGUMENTS
        );
        assert_eq!(XInputGetState(&mut ctx, 0, 0), ERROR_BAD_ARGUMENTS);
        assert_eq!(
            XInputSetState(&mut ctx, XUSER_MAX_COUNT, 0x3000),
            ERROR_BAD_ARGUMENTS
        );
    }
}
