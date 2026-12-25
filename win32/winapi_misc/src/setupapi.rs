//! SetupAPI (SDL's and XInput's HID enumeration): empty device information sets.
// provenance-default: wine-informed

#![allow(non_snake_case)]

use runtime::Context;

const INVALID_HANDLE_VALUE: u32 = 0xffff_ffff;
const DUMMY_DEVINFO_SET: u32 = 1;
const SP_DEVICE_INTERFACE_DATA_SIZE: u32 = 28;
const SP_DEVINFO_DATA_SIZE: u32 = 28;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_NO_MORE_ITEMS: u32 = 259;
const ERROR_INVALID_USER_BUFFER: u32 = 1784;

/// SetupDiGetClassDevsA: returns a valid empty HDEVINFO handle matching SetupDiGetClassDevsW.
// Wine: dlls/setupapi/devinst.c SetupDiGetClassDevsA -> SetupDiGetClassDevsExA ->
// SetupDiGetClassDevsExW (allocates a DeviceInfoSet handle even when no devices match).
#[win32_derive::dllexport]
pub fn SetupDiGetClassDevsA(
    _ctx: &mut Context,
    class_guid: u32,
    enumerator: u32,
    hwnd_parent: u32,
    flags: u32,
) -> u32 {
    let _ = (class_guid, enumerator, hwnd_parent, flags);
    crate::faked::faked!(
        "setupapi",
        "SetupDiGetClassDevsA returns an empty device info set (no PnP/HID devices enumerated)"
    );
    crate::kernel32::set_last_error(0);
    DUMMY_DEVINFO_SET
}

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

/// SetupDiEnumDeviceInfo: validates devinfo handle and SP_DEVINFO_DATA, then reports
/// ERROR_NO_MORE_ITEMS for the empty device set.
// Wine: dlls/setupapi/devinst.c SetupDiEnumDeviceInfo (invalid devinfo -> ERROR_INVALID_HANDLE;
// !device_data -> ERROR_INVALID_PARAMETER; cbSize != sizeof(SP_DEVINFO_DATA) ->
// ERROR_INVALID_USER_BUFFER; empty set -> ERROR_NO_MORE_ITEMS, returns FALSE).
#[win32_derive::dllexport]
pub fn SetupDiEnumDeviceInfo(
    ctx: &mut Context,
    devinfo: u32,
    member_index: u32,
    device_data: u32,
) -> u32 {
    let _ = member_index;
    if devinfo == 0 || devinfo == INVALID_HANDLE_VALUE {
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    }
    if device_data == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let Some(cb_bytes) = crate::guest::user_bytes(&ctx.memory, device_data, 4) else {
        crate::guest::bad_pointer("SetupDiEnumDeviceInfo", device_data);
        crate::kernel32::set_last_error(ERROR_INVALID_USER_BUFFER);
        return 0;
    };
    let cb_size = <[u8; 4]>::try_from(cb_bytes).map_or(0, u32::from_le_bytes);
    if cb_size != SP_DEVINFO_DATA_SIZE {
        crate::kernel32::set_last_error(ERROR_INVALID_USER_BUFFER);
        return 0;
    }
    crate::kernel32::set_last_error(ERROR_NO_MORE_ITEMS);
    0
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
    if iface_data == 0 {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let Some(cb_bytes) = crate::guest::user_bytes(&ctx.memory, iface_data, 4) else {
        crate::guest::bad_pointer("SetupDiEnumDeviceInterfaces", iface_data);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    };
    let cb_size = <[u8; 4]>::try_from(cb_bytes).map_or(0, u32::from_le_bytes);
    if cb_size != SP_DEVICE_INTERFACE_DATA_SIZE {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let mut cleared = [0u8; 28];
    if let Some(dst) = cleared.get_mut(0..4) {
        for (d, b) in dst
            .iter_mut()
            .zip(SP_DEVICE_INTERFACE_DATA_SIZE.to_le_bytes())
        {
            *d = b;
        }
    }
    if !crate::guest::write_user(&mut ctx.memory, iface_data, &cleared) {
        crate::guest::bad_pointer("SetupDiEnumDeviceInterfaces", iface_data);
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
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

// Wine: dlls/setupapi/devinst.c CM_Get_Device_IDA
#[win32_derive::dllexport]
pub fn CM_Get_Device_IDA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("setupapi!CM_Get_Device_IDA", 0x0u32, a0, a1, a2, a3)
}

// Wine: dlls/setupapi/devinst.c CM_Get_Parent
#[win32_derive::dllexport]
pub fn CM_Get_Parent(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("setupapi!CM_Get_Parent", 0x0u32, a0, a1, a2)
}

// Wine: dlls/setupapi/devinst.c CM_Locate_DevNodeA
#[win32_derive::dllexport]
pub fn CM_Locate_DevNodeA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("setupapi!CM_Locate_DevNodeA", 0x0u32, a0, a1, a2)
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

#[cfg(test)]
#[path = "setupapi_tests.rs"]
mod tests;
