//! SetupAPI (SDL's HID enumeration): no devices.

#![allow(non_snake_case)]

use runtime::Context;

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
pub fn SetupDiDestroyDeviceInfoList(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("setupapi!SetupDiDestroyDeviceInfoList", 0x0u32, a0)
}

#[win32_derive::dllexport]
pub fn SetupDiEnumDeviceInfo(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("setupapi!SetupDiEnumDeviceInfo", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn SetupDiEnumDeviceInterfaces(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
) -> u32 {
    crate::unimplemented_call!(
        "setupapi!SetupDiEnumDeviceInterfaces",
        0x0u32,
        a0,
        a1,
        a2,
        a3,
        a4
    )
}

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
