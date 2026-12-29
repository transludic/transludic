//! winapi's small leaf DLLs (deusex-web traces/crate-split-map.md step X1: the `misc` group),
//! a crate of their own so that an edit to one rebuilds this crate and not the winapi core. As
//! win32/winapi_d3dx9: its crate name is the core's, `winapi`, so module_path!() is unchanged, and
//! win32/winapi_facade re-exports its modules as `winapi::<dll>`. No other winapi crate uses them.
#![allow(non_snake_case)]
#![allow(non_camel_case_types)]
#![allow(non_upper_case_globals)]

// The core, whole: the modules' `crate::kernel32`, `crate::guest`... resolve as when they were
// the core's modules.
#[allow(unused_imports)]
use ::winapi::*;

/// The implicit-panic gate's probe (audit-implicit-panics.py, issue 2340): this crate has no
/// finding of its own, so this one is what shows clippy ran the audited lints here. With them
/// off (a crate-level allow, a [lints] table, RUSTFLAGS) it is missing and the audit exits 2
/// instead of passing a crate it never checked. Accepted in implicit-panics.accepted; clippy
/// builds only.
#[cfg(clippy)]
#[allow(dead_code)]
fn implicit_panic_probe(v: &[u8], i: usize) -> u8 {
    v[i]
}

pub mod avifil32;
pub mod avrt;
pub mod bcrypt;
pub mod clientsdk;
pub mod comctl32;
pub mod comdlg32;
pub mod crtdll;
pub mod crypt32;
pub mod dbghelp;
pub mod faultrep;
pub mod gdiplus;
pub mod imagehlp;
pub mod iphlpapi;
pub mod mapi32;
pub mod mpr;
pub mod msacm32;
pub mod msacm32_adpcm_wine;
pub mod mscoree;
pub mod msvfw32;
pub mod netapi32;
pub mod oleacc;
pub mod oleaut32;
pub mod pdh;
pub mod powrprof;
pub mod rpcrt4;
pub mod setupapi;
pub mod shcore;
pub mod shfolder;
pub mod shlwapi;
pub mod shlwapi_stream;
pub mod tapi32;
#[cfg(test)]
#[path = "setupapi/tests_w64_leaf.rs"]
mod tests_w64_leaf;
pub mod urlmon;
pub mod uxtheme;
pub mod version;
pub mod winhttp;
pub mod wininet;
pub mod winspool;
pub mod wintrust;
pub mod wmvcore;
pub mod wnaspi32;
pub mod wtsapi32;
pub mod x3daudio1_1;
pub mod xinput1_3;
pub mod xinput1_4;
