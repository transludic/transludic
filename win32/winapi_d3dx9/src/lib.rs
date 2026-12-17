//! winapi's d3dx9 (`d3dx9_27`), a crate of its own so that an edit to it doesn't rebuild the
//! winapi core (deusex-web traces/winsplit/DESIGN.md). Its crate name is the core's, `winapi`, so
//! module_path!() is unchanged; win32/winapi_facade re-exports the module as `winapi::d3dx9_27`.
#![allow(non_snake_case)]
#![allow(non_camel_case_types)]
#![allow(non_upper_case_globals)]

// The core, whole: the module's `crate::kernel32`, `crate::guest`... resolve as when it was one of
// the core's modules.
#[allow(unused_imports)]
use ::winapi::*;

pub mod d3dx9_27;

// The d3d9 tests that run d3dx9_27's effects, under their old names (the core's `d3d9` re-exported
// with them added).
#[cfg(test)]
#[path = "d3d9_effect_tests.rs"]
mod d3d9;
