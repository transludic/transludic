//! Imports of variables, not functions (msvcrt's `_acmdln`, `_fmode`, `__initenv`, ...): the
//! importer's IAT slot must hold the variable's address. tc leaves those slots alone and has
//! the module's init code register them (runtime::register_data_import); before the entry
//! point runs, `bind` points each at the variable's storage, which the DLL's builtins
//! allocate in guest memory and initialize. Every module importing a variable gets the same
//! storage.

#[cfg(feature = "x64")]
use runtime::Context;

/// msvcrt's variables (data exports): their import slots hold the variable's address.
pub const MSVCRT_DATA_EXPORTS: &[&str] = &[
    // msvcrt's classes' vtables (rtti.rs).
    // provenance-begin: wine-data/fact dlls/msvcrt/msvcrt.spec (export names)
    "??_7exception@@6B@",
    "??_7bad_typeid@@6B@",
    "??_7bad_cast@@6B@",
    "??_7__non_rtti_object@@6B@",
    // provenance-end
    "_acmdln",
    "_wcmdln",
    "__initenv",
    "_environ",
    "__winitenv",
    "_wenviron",
    "_daylight",
    "_timezone",
    "_dstbias",
    "_tzname",
    "__argc",
    "__argv",
    "_fmode",
    "_commode",
    "_sys_nerr",
    "_sys_errlist",
    "_iob",
    "__pioinfo",
    "_adjust_fdiv",
    "__mb_cur_max",
    "_pctype",
    "_mbctype",
    "_osver",
    "_winmajor",
    "_winminor",
    "_winver",
];

/// The variables winapi's DLLs export, by DLL (tc tells data imports from functions by this).
pub const DATA_EXPORTS: &[(&str, &[&str])] = &[("msvcrt", MSVCRT_DATA_EXPORTS)];

pub fn is_data_export(dll: &str, name: &str) -> bool {
    DATA_EXPORTS
        .iter()
        .any(|(d, names)| d.eq_ignore_ascii_case(dll) && names.contains(&name))
}

/// Point the registered slots at their variables (once the process heap exists). Data imports
/// come with the x64 feature (tc enables it for programs that have them).
#[cfg(feature = "x64")]
pub(crate) fn bind(ctx: &mut Context) {
    for (iat, dll, name) in runtime::take_data_imports() {
        let addr = match dll {
            "msvcrt" => crate::hooks::msvcrt_data_export(ctx, name),
            _ => None,
        };
        let Some(addr) = addr else {
            panic!("data import {dll}!{name} is not implemented");
        };
        if ctx.cpu.long_mode() {
            ctx.memory.write::<u64>(iat, addr as u64);
        } else {
            ctx.memory.write::<u32>(iat, addr);
        }
    }
}
