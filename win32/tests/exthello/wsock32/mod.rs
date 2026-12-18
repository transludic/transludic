//! An extern module standing in for one of winapi's DLLs (doc/extern-builtins.md, "Overriding a
//! winapi DLL"), the fixture of win32/tests/exthello: its WSAStartup succeeds without starting
//! winapi's null network (winapi's fails with WSASYSNOTREADY under THESEUS_NET=off). wsock32's other functions (WSAGetLastError...) stay winapi's.

use runtime::Context;

pub const EXPORTS: &[&str] = &["WSAStartup"];

#[win32_derive::dllexport]
pub fn WSAStartup(_ctx: &mut Context, _wVersionRequested: u32, _lpWSAData: u32) -> u32 {
    0
}
