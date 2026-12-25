//! SetupAPI (SDL's and XInput's HID enumeration): empty device information sets.
// provenance-default: wine-informed

#![allow(non_snake_case)]

use runtime::Context;

const INVALID_HANDLE_VALUE: u32 = 0xffff_ffff;
const DUMMY_DEVINFO_SET: u32 = 1;
const SP_DEVICE_INTERFACE_DATA_SIZE: u32 = 28;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_NO_MORE_ITEMS: u32 = 259;

/// SetupDiGetClassDevsW: returns a valid empty HDEVINFO handle (no HID/PnP devices present).
// Wine: dlls/setupapi/devinst.c SetupDiGetClassDevsW -> SetupDiGetClassDevsExW (allocates a
// DeviceInfoSet handle, returns non-INVALID_HANDLE_VALUE even when no devices match).
#[win32_derive::dllexport]
pub fn SetupDiGetClassDevsW(
    _ctx: &mut Context,
    class_guid: u32,
    enumerator: u32,
    hwnd_parent: u32,
    flags: u32,
) -> u32 {
    let _ = (class_guid, enumerator, hwnd_parent, flags);
    crate::faked::faked!(
        "setupapi",
        "SetupDiGetClassDevsW returns an empty device info set (no PnP/HID devices enumerated)"
    );
    crate::kernel32::set_last_error(0);
    DUMMY_DEVINFO_SET
}

/// SetupDiEnumDeviceInterfaces: validates SP_DEVICE_INTERFACE_DATA and handle, then reports
/// ERROR_NO_MORE_ITEMS for the empty device set.
// Wine: dlls/setupapi/devinst.c SetupDiEnumDeviceInterfaces (!iface_data || cbSize != sizeof ->
// ERROR_INVALID_PARAMETER; clears iface_data preserving cbSize; invalid devinfo ->
// ERROR_INVALID_HANDLE; empty set -> ERROR_NO_MORE_ITEMS, returns FALSE).
#[win32_derive::dllexport]
pub fn SetupDiEnumDeviceInterfaces(
    ctx: &mut Context,
    devinfo: u32,
    devinfo_data: u32,
    iface_class_guid: u32,
    member_index: u32,
    iface_data: u32,
) -> u32 {
    let _ = (devinfo_data, iface_class_guid, member_index);
    if iface_data == 0 || ctx.memory.read::<u32>(iface_data) != SP_DEVICE_INTERFACE_DATA_SIZE {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    crate::guest::write_bytes(&mut ctx.memory, iface_data, &[0u8; 28]);
    ctx.memory
        .write::<u32>(iface_data, SP_DEVICE_INTERFACE_DATA_SIZE);
    if devinfo == 0 || devinfo == INVALID_HANDLE_VALUE {
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    }
    crate::kernel32::set_last_error(ERROR_NO_MORE_ITEMS);
    0
}

/// SetupDiDestroyDeviceInfoList: frees a device info set handle.
// Wine: dlls/setupapi/devinst.c SetupDiDestroyDeviceInfoList (invalid handle -> FALSE +
// ERROR_INVALID_HANDLE; valid handle -> SetLastError(0), returns TRUE).
#[win32_derive::dllexport]
pub fn SetupDiDestroyDeviceInfoList(_ctx: &mut Context, devinfo: u32) -> u32 {
    if devinfo == 0 || devinfo == INVALID_HANDLE_VALUE {
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    }
    crate::kernel32::set_last_error(0);
    1
}

// provenance-begin: wine-data/fact dlls/setupapi/setupapi.spec (export names, argument counts)
// --- unimplemented (generated: Warcraft II Remastered's imports) ---
// Each reports the call and returns its failure value, or succeeds silently where doing
// nothing is right.

#[win32_derive::dllexport]
pub fn CM_Get_Device_IDA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("setupapi!CM_Get_Device_IDA", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn CM_Get_Parent(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("setupapi!CM_Get_Parent", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn CM_Locate_DevNodeA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("setupapi!CM_Locate_DevNodeA", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn SetupDiEnumDeviceInfo(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("setupapi!SetupDiEnumDeviceInfo", 0x0u32, a0, a1, a2)
}

// Wine: dlls/setupapi/devinst.c SetupDiGetClassDevsA
#[win32_derive::dllexport]
pub fn SetupDiGetClassDevsA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!(
        "setupapi!SetupDiGetClassDevsA",
        0xffffffffu32,
        a0,
        a1,
        a2,
        a3
    )
}

#[win32_derive::dllexport]
pub fn SetupDiGetDeviceInterfaceDetailA(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
) -> u32 {
    crate::unimplemented_call!(
        "setupapi!SetupDiGetDeviceInterfaceDetailA",
        0x0u32,
        a0,
        a1,
        a2,
        a3,
        a4,
        a5
    )
}

#[win32_derive::dllexport]
pub fn SetupDiGetDeviceRegistryPropertyA(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
    a6: u32,
) -> u32 {
    crate::unimplemented_call!(
        "setupapi!SetupDiGetDeviceRegistryPropertyA",
        0x0u32,
        a0,
        a1,
        a2,
        a3,
        a4,
        a5,
        a6
    )
}
// provenance-end
