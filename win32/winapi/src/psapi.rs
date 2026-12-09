//! psapi.dll: no process enumeration.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

#![allow(non_snake_case, unused_variables)]

use runtime::Context;

#[win32_derive::dllexport]
pub fn EnumProcesses(_ctx: &mut Context, lpidProcess: u32, cb: u32, lpcbNeeded: u32) -> bool {
    false
}

/// GetModuleInformation: kernel32's K32GetModuleInformation (Wine: psapi.spec forwards it).
#[win32_derive::dllexport]
pub fn GetModuleInformation(
    ctx: &mut Context,
    hProcess: u32,
    hModule: u32,
    lpmodinfo: u32,
    cb: u32,
) -> bool {
    crate::kernel32::K32GetModuleInformation(ctx, hProcess, hModule, lpmodinfo, cb)
}
