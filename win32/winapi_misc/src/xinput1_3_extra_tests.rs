// SPDX-License-Identifier: Apache-2.0
//! Unit tests for XInput 1.3 extended exports/ordinals and SetupAPI empty device enumeration.

use super::*;
use crate::setupapi;

#[test]
fn xinput_extra_exports_and_ordinals() {
    let mut ctx = crate::test_util::context();
    let buf = 0x2000;
    let buf2 = 0x2100;

    // XInputEnable / ordinal5: no-op with no controllers connected.
    XInputEnable(&mut ctx, 0);
    XInputEnable(&mut ctx, 1);
    ordinal5(&mut ctx, 0);
    ordinal5(&mut ctx, 1);

    // XInputGetDSoundAudioDeviceGuids / ordinal6:
    for pad in 0..XUSER_MAX_COUNT {
        assert_eq!(
            XInputGetDSoundAudioDeviceGuids(&mut ctx, pad, buf, buf2),
            ERROR_DEVICE_NOT_CONNECTED
        );
        assert_eq!(
            ordinal6(&mut ctx, pad, buf, buf2),
            ERROR_DEVICE_NOT_CONNECTED
        );
    }
    assert_eq!(
        XInputGetDSoundAudioDeviceGuids(&mut ctx, 0, 0, buf2),
        ERROR_BAD_ARGUMENTS
    );
    assert_eq!(
        XInputGetDSoundAudioDeviceGuids(&mut ctx, 0, buf, 0),
        ERROR_BAD_ARGUMENTS
    );
    assert_eq!(
        XInputGetDSoundAudioDeviceGuids(&mut ctx, XUSER_MAX_COUNT, buf, buf2),
        ERROR_BAD_ARGUMENTS
    );

    // XInputGetBatteryInformation / ordinal7:
    crate::guest::write_bytes(&mut ctx.memory, buf, &[0u8; 4]);
    for pad in 0..XUSER_MAX_COUNT {
        assert_eq!(
            XInputGetBatteryInformation(&mut ctx, pad, 0, buf),
            ERROR_DEVICE_NOT_CONNECTED
        );
        assert_eq!(ordinal7(&mut ctx, pad, 0, buf), ERROR_DEVICE_NOT_CONNECTED);
    }
    assert_eq!(
        XInputGetBatteryInformation(&mut ctx, XUSER_MAX_COUNT, 0, buf),
        ERROR_BAD_ARGUMENTS
    );

    // XInputGetKeystroke / ordinal8:
    for pad in 0..XUSER_MAX_COUNT {
        assert_eq!(
            XInputGetKeystroke(&mut ctx, pad, 1, buf),
            ERROR_DEVICE_NOT_CONNECTED
        );
        assert_eq!(ordinal8(&mut ctx, pad, 1, buf), ERROR_DEVICE_NOT_CONNECTED);
    }
    assert_eq!(
        XInputGetKeystroke(&mut ctx, XUSER_INDEX_ANY, 1, buf),
        ERROR_EMPTY
    );
    assert_eq!(
        XInputGetKeystroke(&mut ctx, XUSER_MAX_COUNT, 1, buf),
        ERROR_BAD_ARGUMENTS
    );

    // XInputGetStateEx / ordinal100:
    for pad in 0..XUSER_MAX_COUNT {
        assert_eq!(
            XInputGetStateEx(&mut ctx, pad, buf),
            ERROR_DEVICE_NOT_CONNECTED
        );
        assert_eq!(ordinal100(&mut ctx, pad, buf), ERROR_DEVICE_NOT_CONNECTED);
    }
    assert_eq!(XInputGetStateEx(&mut ctx, 0, 0), ERROR_BAD_ARGUMENTS);
    assert_eq!(
        XInputGetStateEx(&mut ctx, XUSER_MAX_COUNT, buf),
        ERROR_BAD_ARGUMENTS
    );
    assert_eq!(
        ordinal100(&mut ctx, XUSER_MAX_COUNT + 1, buf),
        ERROR_BAD_ARGUMENTS
    );
}

#[test]
fn setupapi_empty_device_enumeration() {
    let mut ctx = crate::test_util::context();
    let guid_addr = 0x2000;
    let iface_addr = 0x2100;

    let set = setupapi::SetupDiGetClassDevsW(&mut ctx, guid_addr, 0, 0, 0x10);
    assert_ne!(set, 0xffff_ffff);
    assert_ne!(set, 0);

    // Invalid cbSize -> ERROR_INVALID_PARAMETER (87).
    ctx.memory.write::<u32>(iface_addr, 12);
    assert_eq!(
        setupapi::SetupDiEnumDeviceInterfaces(&mut ctx, set, 0, guid_addr, 0, iface_addr),
        0
    );
    assert_eq!(crate::kernel32::last_error(), 87);

    // Valid cbSize (28) -> clears struct, preserves cbSize, returns FALSE + ERROR_NO_MORE_ITEMS (259).
    crate::guest::write_bytes(&mut ctx.memory, iface_addr, &[0x55u8; 28]);
    ctx.memory.write::<u32>(iface_addr, 28);
    assert_eq!(
        setupapi::SetupDiEnumDeviceInterfaces(&mut ctx, set, 0, guid_addr, 0, iface_addr),
        0
    );
    assert_eq!(crate::kernel32::last_error(), 259);
    assert_eq!(ctx.memory.read::<u32>(iface_addr), 28);
    assert_eq!(ctx.memory.read::<u32>(iface_addr + 4), 0);

    // Invalid handle on destroy -> FALSE + ERROR_INVALID_HANDLE (6).
    assert_eq!(
        setupapi::SetupDiDestroyDeviceInfoList(&mut ctx, 0xffff_ffff),
        0
    );
    assert_eq!(crate::kernel32::last_error(), 6);

    // Valid handle on destroy -> TRUE + ERROR_SUCCESS (0).
    assert_eq!(setupapi::SetupDiDestroyDeviceInfoList(&mut ctx, set), 1);
    assert_eq!(crate::kernel32::last_error(), 0);
}
