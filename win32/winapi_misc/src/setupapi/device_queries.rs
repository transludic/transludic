// provenance: clean (the recorded rows of ticket 3625, probes doom30.c and more.c)
//! SetupDiGetDeviceInstanceIdW and SetupDiGetDeviceInterfaceDetailW. Our device information
//! sets are always empty (SetupDiGetClassDevs, setupapi.rs), so there is no device or interface
//! to tell about: every structure a program passes is one we never filled in.

#![allow(non_snake_case)]

use runtime::Context;

use crate::guest::{ptr_size, user_bytes};

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INVALID_USER_BUFFER: u32 = 1784;

fn fail(error: u32) -> u32 {
    crate::kernel32::set_last_error(error);
    0
}

fn dword(ctx: &Context, at: u32) -> Option<u32> {
    let bytes = user_bytes(&ctx.memory, at, 4)?;
    <[u8; 4]>::try_from(bytes).ok().map(u32::from_le_bytes)
}

/// An SP_DEVINFO_DATA or SP_DEVICE_INTERFACE_DATA with its cbSize: two DWORDs, a GUID and a
/// pointer-sized member.
fn has_data_size(ctx: &Context, at: u32) -> bool {
    at != 0 && dword(ctx, at) == Some(if ptr_size(ctx) == 8 { 32 } else { 28 })
}

/// A device's instance id. There is no device in any set of ours.
///
/// Wine: the recorded rows "SetupDiGetDeviceInstanceIdW ..." for a bad set and bad device data;
/// the rows with a device can't happen here.
#[win32_derive::dllexport]
pub fn SetupDiGetDeviceInstanceIdW(
    ctx: &mut Context,
    DeviceInfoSet: u32,
    DeviceInfoData: u32,
    DeviceInstanceId: u32,
    DeviceInstanceIdSize: u32,
    RequiredSize: u32,
) -> u32 {
    let _ = (DeviceInstanceId, DeviceInstanceIdSize, RequiredSize);
    if DeviceInfoSet != super::DUMMY_DEVINFO_SET {
        return fail(ERROR_INVALID_HANDLE);
    }
    if !has_data_size(ctx, DeviceInfoData) {
        return fail(ERROR_INVALID_PARAMETER);
    }
    crate::faked::faked!(
        kind: "differs",
        "setupapi",
        "SetupDiGetDeviceInstanceIdW: there are no devices, Windows has"
    );
    fail(ERROR_INVALID_PARAMETER)
}

/// A device interface's path. No interface is ever enumerated here, so a well-formed
/// SP_DEVICE_INTERFACE_DATA is one that names none (ERROR_INVALID_PARAMETER); the detail
/// buffer is checked first: its cbSize is 6 for a 32-bit and 8 for a 64-bit caller, and a NULL
/// buffer has size 0.
///
/// Wine: the recorded rows "detail, ..." of more.c. The order of the buffer's check and the
/// interface's isn't recorded.
#[win32_derive::dllexport]
pub fn SetupDiGetDeviceInterfaceDetailW(
    ctx: &mut Context,
    DeviceInfoSet: u32,
    DeviceInterfaceData: u32,
    DeviceInterfaceDetailData: u32,
    DeviceInterfaceDetailDataSize: u32,
    RequiredSize: u32,
    DeviceInfoData: u32,
) -> u32 {
    let _ = (RequiredSize, DeviceInfoData);
    if DeviceInfoSet != super::DUMMY_DEVINFO_SET {
        return fail(ERROR_INVALID_HANDLE);
    }
    if !has_data_size(ctx, DeviceInterfaceData) {
        return fail(ERROR_INVALID_PARAMETER);
    }
    let buffer_fits = if DeviceInterfaceDetailData == 0 {
        DeviceInterfaceDetailDataSize == 0
    } else {
        let size = if ptr_size(ctx) == 8 { 8 } else { 6 };
        dword(ctx, DeviceInterfaceDetailData) == Some(size)
    };
    if !buffer_fits {
        return fail(ERROR_INVALID_USER_BUFFER);
    }
    crate::faked::faked!(
        kind: "differs",
        "setupapi",
        "SetupDiGetDeviceInterfaceDetailW: there are no device interfaces, Windows has"
    );
    fail(ERROR_INVALID_PARAMETER)
}
