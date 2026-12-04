//! Imports of variables, not functions (msvcrt's `_acmdln`, `_fmode`, `__initenv`, ...): the
//! importer's IAT slot must hold the variable's address. tc leaves those slots alone and has
//! the module's init code register them (runtime::register_data_import); before the entry
//! point runs, `bind` points each at the variable's storage, which the DLL's builtins
//! allocate in guest memory and initialize. Every module importing a variable gets the same
//! storage.

#[cfg(feature = "x64")]
use runtime::Context;

/// The variables winapi's DLLs export, by DLL (tc tells data imports from functions by this).
pub const DATA_EXPORTS: &[(&str, &[&str])] = &[("msvcrt", crate::msvcrt::DATA_EXPORTS)];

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
            "msvcrt" => crate::msvcrt::data_export(ctx, name),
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
