// SPDX-License-Identifier: Apache-2.0
//! Unit tests for SetupDiGetClassDevsA/W, SetupDiEnumDeviceInfo, SetupDiEnumDeviceInterfaces,
//! and SetupDiDestroyDeviceInfoList (Wine: dlls/setupapi/devinst.c).

use super::*;

#[test]
fn setupdi_empty_set_enumeration() {
    let mut ctx = crate::test_util::context();
    // W5: Wine dlls/setupapi/tests/devinst.c:4516-4518 — NULL class without DIGCF_ALLCLASSES
    // returns INVALID_HANDLE_VALUE with ERROR_INVALID_PARAMETER.
    assert_eq!(
        SetupDiGetClassDevsA(&mut ctx, 0, 0, 0, 0),
        INVALID_HANDLE_VALUE
    );
    assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_PARAMETER);
    assert_eq!(
        SetupDiGetClassDevsW(&mut ctx, 0, 0, 0, 0),
        INVALID_HANDLE_VALUE
    );
    assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_PARAMETER);

    // Valid calls: DIGCF_ALLCLASSES (0x4) or a valid 16-byte class GUID.
    let guid = 0x2100u32;
    crate::guest::write_bytes(&mut ctx.memory, guid, &[1u8; 16]);
    let devinfo_a = SetupDiGetClassDevsA(&mut ctx, 0, 0, 0, DIGCF_ALLCLASSES);
    assert_ne!(devinfo_a, INVALID_HANDLE_VALUE);
    assert_eq!(crate::kernel32::last_error(), 0);

    let devinfo_w = SetupDiGetClassDevsW(&mut ctx, guid, 0, 0, 0);
    assert_ne!(devinfo_w, INVALID_HANDLE_VALUE);
    assert_eq!(crate::kernel32::last_error(), 0);

    // SetupDiEnumDeviceInfo validation and ERROR_NO_MORE_ITEMS for empty set (L17).
    let data = 0x2000u32;
    assert_eq!(SetupDiEnumDeviceInfo(&mut ctx, 0, 0, data), 0);
    assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_HANDLE);
    assert_eq!(
        SetupDiEnumDeviceInfo(&mut ctx, INVALID_HANDLE_VALUE, 0, data),
        0
    );
    assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_HANDLE);

    assert_eq!(SetupDiEnumDeviceInfo(&mut ctx, devinfo_a, 0, 0), 0);
    assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_PARAMETER);

    ctx.memory.write::<u32>(data, 12); // wrong cbSize
    assert_eq!(SetupDiEnumDeviceInfo(&mut ctx, devinfo_a, 0, data), 0);
    assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_USER_BUFFER);

    // Bad guest pointers (out-of-range and null-page < 0x1000) fail cleanly (L27).
    for bad in [0x100u32, 0xffff_fff0] {
        assert_eq!(SetupDiEnumDeviceInfo(&mut ctx, devinfo_a, 0, bad), 0);
        assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_USER_BUFFER);
    }

    ctx.memory.write::<u32>(data, SP_DEVINFO_DATA_SIZE);
    assert_eq!(SetupDiEnumDeviceInfo(&mut ctx, devinfo_a, 0, data), 0);
    assert_eq!(crate::kernel32::last_error(), ERROR_NO_MORE_ITEMS);

    // SetupDiEnumDeviceInterfaces checked pointer read/write (L27).
    for bad in [0x100u32, 0xffff_fff0] {
        assert_eq!(
            SetupDiEnumDeviceInterfaces(&mut ctx, devinfo_w, 0, 0, 0, bad),
            0
        );
        assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_PARAMETER);
    }

    // W5: non-NULL SP_DEVINFO_DATA that does not belong to this (empty) set fails with
    // ERROR_INVALID_PARAMETER (Wine dlls/setupapi/devinst.c get_device).
    let devdata = 0x2200u32;
    crate::guest::write_bytes(&mut ctx.memory, devdata, &[0u8; 28]);
    ctx.memory.write::<u32>(devdata, SP_DEVINFO_DATA_SIZE);
    ctx.memory.write::<u32>(data, SP_DEVICE_INTERFACE_DATA_SIZE);
    assert_eq!(
        SetupDiEnumDeviceInterfaces(&mut ctx, devinfo_w, devdata, 0, 0, data),
        0
    );
    assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_PARAMETER);

    crate::guest::write_bytes(&mut ctx.memory, data, &[0xaa; 28]);
    ctx.memory.write::<u32>(data, SP_DEVICE_INTERFACE_DATA_SIZE);
    assert_eq!(
        SetupDiEnumDeviceInterfaces(&mut ctx, devinfo_w, 0, 0, 0, data),
        0
    );
    assert_eq!(crate::kernel32::last_error(), ERROR_NO_MORE_ITEMS);
    assert_eq!(ctx.memory.read::<u32>(data), SP_DEVICE_INTERFACE_DATA_SIZE);
    assert_eq!(ctx.memory.read::<u32>(data + 4), 0);

    assert_eq!(SetupDiDestroyDeviceInfoList(&mut ctx, devinfo_a), 1);
    assert_eq!(SetupDiDestroyDeviceInfoList(&mut ctx, 0), 0);
    assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_HANDLE);
}
