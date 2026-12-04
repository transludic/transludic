use crate::{Cont, Context, FuncFn, Memory, Regs, mapping::Mappings};

pub struct EXEData {
    pub image_base: u32,
    pub resources: std::ops::Range<u32>,
    pub blocks: &'static [(u32, fn(&mut Context) -> Cont)],
    /// Function mode: every translated block address and the function that contains it,
    /// sorted by address. Empty for block-mode output.
    pub funcs: &'static [(u32, FuncFn)],
    pub init: fn(&mut Regs, &mut Memory, &mut Mappings),
    pub entry_point: Cont,
}

/// One translated PE module of a multi-module program (tc --layout): its image, entry point,
/// exports and translated code. A program is an exe plus the DLLs it loads; see
/// winapi::program.
pub struct ModuleData {
    /// File name, e.g. "Core.dll".
    pub name: &'static str,
    /// Its full Windows path, as GetModuleFileName reports it, e.g. "C:\\System\\Core.dll".
    pub path: &'static str,
    /// Where the image lives in guest memory (the layout's base, after rebasing).
    pub base: u32,
    pub size: u32,
    /// Exe entry point or DllMain; 0 if none.
    pub entry: u32,
    pub is_dll: bool,
    /// Exported names and addresses.
    pub exports: &'static [(&'static str, u32)],
    /// Export ordinals and addresses.
    pub ordinals: &'static [(u32, u32)],
    /// Names of the program's modules this one imports from (loaded, and their DllMain run,
    /// before this module's).
    pub imports: &'static [&'static str],
    pub resources: std::ops::Range<u32>,
    /// Builtins (system imports) this module calls, at their program-wide addresses.
    pub blocks: &'static [(u32, fn(&mut Context) -> Cont)],
    pub funcs: &'static [(u32, FuncFn)],
    /// Writes the image into guest memory and reserves its mappings.
    pub init: fn(&mut Regs, &mut Memory, &mut Mappings),
}

/// A module's imports of variables (msvcrt's `_acmdln`, ...): IAT slot, DLL, name. The
/// module's init registers them (generated code; module crates depend only on runtime), and
/// winapi's loader points each slot at the variable once the process exists.
#[cfg(feature = "x64")]
static DATA_IMPORTS: std::sync::Mutex<Vec<(u32, &'static str, &'static str)>> =
    std::sync::Mutex::new(Vec::new());

#[cfg(feature = "x64")]
pub fn register_data_import(iat: u32, dll: &'static str, name: &'static str) {
    DATA_IMPORTS.lock().unwrap().push((iat, dll, name));
}

/// The data imports registered since the last call.
#[cfg(feature = "x64")]
pub fn take_data_imports() -> Vec<(u32, &'static str, &'static str)> {
    std::mem::take(&mut *DATA_IMPORTS.lock().unwrap())
}
