//! C runtime leaf crate (`msvcrt`), split out of `win32/winapi` so edits to `msvcrt`
//! rebuild this crate instead of the core (deusex-web traces/crate-split-map.md, step X5).
//! Users depend on `win32/winapi_facade`, which re-exports `msvcrt` as `winapi::msvcrt` and
//! calls `register_hooks` at startup.
#![allow(non_snake_case)]
#![allow(non_camel_case_types)]
#![allow(non_upper_case_globals)]

// Core items at `crate::*` so moved `msvcrt` modules keep their `crate::...` imports unchanged.
#[allow(unused_imports)]
use ::winapi::*;

pub mod msvcrt;

fn format_va_hook(
    ctx: &mut runtime::Context,
    fmt: &[u16],
    va_addr: u32,
    wide_api: bool,
) -> Result<Vec<u16>, ()> {
    let mut pa = msvcrt::printf::Args::va_list(ctx, va_addr);
    msvcrt::printf::format(ctx, fmt, &mut pa, wide_api).map_err(|_| ())
}

/// Register `msvcrt` data-export, printf-formatting, and C++ EH/RTTI reserved-block hooks with
/// `winapi` core. Idempotent; called at startup by `winapi_facade::install_leaf_hooks` and on
/// first `msvcrt` state/EH/RTTI/data-export access.
pub fn register_hooks() {
    ::winapi::hooks::install_msvcrt(
        msvcrt::data_export,
        format_va_hook,
        msvcrt::cxx_after_catch,
        msvcrt::cxx_catch_nested_handler,
        msvcrt::type_info_vector_dtor,
    );
}

#[cfg(test)]
mod kernel32_msvcrt_tests;
#[cfg(test)]
mod refused_call_tests;
#[cfg(test)]
mod tests_format_eaten;
#[cfg(all(test, feature = "x64"))]
mod tests_msvcrt_byval_x64;
#[cfg(test)]
mod tests_msvcrt_format_wide;
