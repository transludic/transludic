//! Functions winapi doesn't implement (generated from Wine's .spec argument lists for
//! Warcraft II Remastered's imports): each reports the call and returns its failure
//! value, or succeeds silently where doing nothing is right.

#![allow(non_snake_case)]

use runtime::Context;

#[win32_derive::dllexport]
pub fn ActivateActCtx(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("kernel32!ActivateActCtx", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn CancelIo(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("kernel32!CancelIo", 0x0u32, a0)
}

#[win32_derive::dllexport]
pub fn CreateActCtxW(_ctx: &mut Context, a0: u32) -> u32 {
    crate::unimplemented_call!("kernel32!CreateActCtxW", 0xffffffffu32, a0)
}

#[win32_derive::dllexport]
pub fn CreateToolhelp32Snapshot(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("kernel32!CreateToolhelp32Snapshot", 0xffffffffu32, a0, a1)
}

#[win32_derive::dllexport]
pub fn DeactivateActCtx(_ctx: &mut Context, _a0: u32, _a1: u32) -> u32 {
    0x1
}

#[win32_derive::dllexport]
pub fn DeviceIoControl(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
    a6: u32,
    a7: u32,
) -> u32 {
    crate::unimplemented_call!(
        "kernel32!DeviceIoControl",
        0x0u32,
        a0,
        a1,
        a2,
        a3,
        a4,
        a5,
        a6,
        a7
    )
}

#[win32_derive::dllexport]
pub fn GetCommState(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("kernel32!GetCommState", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn GetDateFormatA(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
) -> u32 {
    crate::unimplemented_call!("kernel32!GetDateFormatA", 0x0u32, a0, a1, a2, a3, a4, a5)
}

#[win32_derive::dllexport]
pub fn GetOverlappedResult(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("kernel32!GetOverlappedResult", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn GetThreadContext(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("kernel32!GetThreadContext", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn GetTimeFormatA(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
    a5: u32,
) -> u32 {
    crate::unimplemented_call!("kernel32!GetTimeFormatA", 0x0u32, a0, a1, a2, a3, a4, a5)
}

#[win32_derive::dllexport]
pub fn K32GetModuleBaseNameA(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("kernel32!K32GetModuleBaseNameA", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn K32GetModuleInformation(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32) -> u32 {
    crate::unimplemented_call!("kernel32!K32GetModuleInformation", 0x0u32, a0, a1, a2, a3)
}

#[win32_derive::dllexport]
pub fn K32GetProcessMemoryInfo(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("kernel32!K32GetProcessMemoryInfo", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn Module32FirstW(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("kernel32!Module32FirstW", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn Module32NextW(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("kernel32!Module32NextW", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn OpenProcess(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("kernel32!OpenProcess", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn OpenThread(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("kernel32!OpenThread", 0x0u32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn Process32First(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("kernel32!Process32First", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn Process32Next(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("kernel32!Process32Next", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn ReadConsoleW(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("kernel32!ReadConsoleW", 0x0u32, a0, a1, a2, a3, a4)
}

#[win32_derive::dllexport]
pub fn SetCommState(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("kernel32!SetCommState", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn SetCommTimeouts(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("kernel32!SetCommTimeouts", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn Thread32First(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("kernel32!Thread32First", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn Thread32Next(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("kernel32!Thread32Next", 0x0u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn VerifyVersionInfoW(_ctx: &mut Context, _a0: u32, _a1: u32, _a2_lo: u32, _a2_hi: u32) -> u32 {
    0x1
}

#[win32_derive::dllexport]
pub fn WriteConsoleW(_ctx: &mut Context, a0: u32, a1: u32, a2: u32, a3: u32, a4: u32) -> u32 {
    crate::unimplemented_call!("kernel32!WriteConsoleW", 0x0u32, a0, a1, a2, a3, a4)
}
