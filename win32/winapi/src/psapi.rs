//! psapi.dll: no process enumeration.

#![allow(non_snake_case, unused_variables)]

use runtime::Context;

#[win32_derive::dllexport]
pub fn EnumProcesses(_ctx: &mut Context, lpidProcess: u32, cb: u32, lpcbNeeded: u32) -> bool {
    false
}
