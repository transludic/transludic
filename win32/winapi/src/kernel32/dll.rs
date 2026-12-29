// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// loader_errors_as_wine, trim_tests restate Wine's test data (found by the provenance review,
// issue 628 follow-up); the rest is this project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/kernel32/tests/module.c:
//   Copyright (c) 2004 Eric Pouech
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use runtime::Context;

use super::export_table::ModuleExports;
use crate::{Ptr, kernel32::lock};

pub type HMODULE = u32;

/// DLLs provides LoadLibrary and GetProcAddress implementations.
/// It's a trait so it can be hooked by unpackers that want to implement custom logic.
pub trait DLLs: Send {
    /// The builtin DLLs a translated program has loaded and what they export (tc wrote the
    /// tables; the generated `register` calls it once).
    fn add_exports(&mut self, tables: &'static [ModuleExports]);

    /// Register a function as available through GetProcAddress, while the program runs.
    fn register_export(&mut self, dll: &str, func: &str, addr: u32);

    /// Count a DLL as loaded (GetModuleHandle and LoadLibrary find it) without registering
    /// any of its functions: a system DLL the program imports only unimplemented functions of.
    /// Nothing by default: an implementation that hooks loading (the unpackers) decides itself.
    fn register_module(&mut self, _dll: &str) {}

    fn load_library(&mut self, filename: &str) -> HMODULE;
    fn module_handle(&self, dll: &str) -> Option<HMODULE>;
    /// The DLL a handle from `load_library` stands for (for the lookup log), if known.
    fn module_name(&self, _hmodule: HMODULE) -> Option<String> {
        None
    }
    fn get_proc_address(&mut self, hmodule: HMODULE, proc_name: &str) -> u32;
    /// The module whose export is at `addr` (GetModuleHandleEx(FROM_ADDRESS) of a builtin
    /// function's address), if known.
    fn module_of_address(&self, _addr: u32) -> Option<HMODULE> {
        None
    }
}

/// Default implementation of DLLs.
/// Functions the translated program can look up by name at runtime.
///
/// A statically linked import is dispatched by the translator, but a program
/// that goes through LoadLibrary/GetProcAddress needs an actual address to
/// call. The translator picks one per function (the same synthetic addresses it
/// uses for imports, so they resolve through the block table) and writes the
/// tables this points at (export_table.rs).
#[derive(Default)]
pub struct Exports {
    /// The builtin DLLs; a module handle is an index here.
    modules: Vec<Module>,
}

struct Module {
    /// Lowercase and without ".dll".
    name: std::borrow::Cow<'static, str>,
    table: Option<ModuleExports>,
    /// What register_export added.
    added: Vec<(String, u32)>,
}

impl Module {
    fn find(&self, func: &str) -> Option<u32> {
        let added = || Some(self.added.iter().find(|(name, _)| name == func)?.1);
        self.table.and_then(|t| t.find(func)).or_else(added)
    }

    fn has_address(&self, addr: u32) -> bool {
        self.table.is_some_and(|t| t.has_address(addr)) || self.added.iter().any(|e| e.1 == addr)
    }
}

/// Module handles are synthetic; the value only has to be non-null and
/// distinguishable.
const MODULE_HANDLE_BASE: HMODULE = 0xd11_0000;

/// A builtin DLL's synthetic module handle (Exports::module_handle): these sit one apart, in one
/// 64 KB, unlike real modules' image bases.
pub fn is_builtin_module_handle(h: HMODULE) -> bool {
    h.wrapping_sub(MODULE_HANDLE_BASE) < 0x1_0000
}

fn normalize_module_name(name: &str) -> String {
    let name = name.rsplit(['\\', '/']).next().unwrap();
    // Lowercase first: stripping ".dll" before folding case misses "Foo.Dll".
    let name = name.to_ascii_lowercase();
    name.strip_suffix(".dll").unwrap_or(&name).to_string()
}

impl Exports {
    /// Change the module of that name (lowercase, without ".dll"), added if there is none.
    fn with_module(
        &mut self,
        name: std::borrow::Cow<'static, str>,
        change: impl FnOnce(&mut Module),
    ) {
        if let Some(module) = self.modules.iter_mut().find(|m| m.name == name) {
            return change(module);
        }
        let mut module = Module {
            name,
            table: None,
            added: Vec::new(),
        };
        change(&mut module);
        self.modules.push(module);
    }

    /// The handle of the module at `index`.
    fn handle_of(index: usize) -> Option<HMODULE> {
        MODULE_HANDLE_BASE.checked_add(u32::try_from(index).ok()?)
    }

    fn by_handle(&self, hmodule: HMODULE) -> Option<&Module> {
        let index = hmodule.checked_sub(MODULE_HANDLE_BASE)?;
        self.modules.get(usize::try_from(index).ok()?)
    }
}

impl DLLs for Exports {
    fn add_exports(&mut self, tables: &'static [ModuleExports]) {
        for t in tables {
            self.with_module(t.dll.into(), |m| m.table = Some(*t));
        }
    }

    fn register_export(&mut self, dll: &str, func: &str, addr: u32) {
        self.with_module(normalize_module_name(dll).into(), |m| {
            m.added.push((func.to_string(), addr))
        });
    }

    fn register_module(&mut self, dll: &str) {
        self.with_module(normalize_module_name(dll).into(), |_| {});
    }

    fn load_library(&mut self, filename: &str) -> HMODULE {
        let Some(hmodule) = self.module_handle(filename) else {
            return 0;
        };
        hmodule
    }

    fn module_handle(&self, name: &str) -> Option<HMODULE> {
        let name = normalize_module_name(name);
        let index = self.modules.iter().position(|module| module.name == name)?;
        Self::handle_of(index)
    }

    fn module_name(&self, hmodule: HMODULE) -> Option<String> {
        Some(self.by_handle(hmodule)?.name.to_string())
    }

    fn module_of_address(&self, addr: u32) -> Option<HMODULE> {
        let index = self.modules.iter().position(|m| m.has_address(addr))?;
        Self::handle_of(index)
    }

    fn get_proc_address(&mut self, hmodule: HMODULE, proc_name: &str) -> u32 {
        self.by_handle(hmodule)
            .and_then(|m| m.find(proc_name))
            .unwrap_or(0)
    }
}

/// The program's builtin DLLs and their exports; the entry point the generated `register`
/// calls.
pub fn add_exports(tables: &'static [ModuleExports]) {
    lock().dlls.add_exports(tables);
}

/// Register a function as available through GetProcAddress, while the program runs.
pub fn register_export(dll: &str, func: &str, addr: u32) {
    lock().dlls.register_export(dll, func, addr);
}

/// Count a DLL as loaded without exporting anything from it.
pub fn register_module(dll: &str) {
    lock().dlls.register_module(dll);
}

/// The address of a builtin DLL's function, if the program has one.
pub fn lookup_export(dll: &str, func: &str) -> Option<u32> {
    let mut state = lock();
    let hmodule = state.dlls.module_handle(dll)?;
    Some(state.dlls.get_proc_address(hmodule, func)).filter(|&addr| addr != 0)
}

/// A translated module's Windows path (null = the exe); for a builtin DLL's handle (LoadLibrary of a winapi
/// DLL), its file in the system directory, where Windows keeps its own DLLs.
// Wine: dlls/kernelbase/loader.c GetModuleFileNameW (the loader's path of the module; builtins
// are in system32)
pub(super) fn module_path(hModule: HMODULE) -> Option<std::borrow::Cow<'static, str>> {
    let base = if hModule == 0 {
        lock().image_base
    } else {
        hModule
    };
    if let Some(m) = crate::program::find_by_base(base) {
        return Some(m.path.into());
    }
    if let Some(path) = super::image_file::path_of(base) {
        return Some(path.into());
    }
    let name = lock().dlls.module_name(base)?;
    Some(format!("{}\\{name}.dll", super::wide::SYSTEM_DIR).into())
}

/// The process's modules as (base, size, path), for toolhelp's module list: the program, its
/// loaded translated DLLs, the DLLs loaded from files, then the builtin DLLs, each once. A
/// builtin has no image in guest memory: its base is its handle, its size 0 (faked, as
/// K32GetModuleInformation's).
pub(super) fn module_list(ctx: &Context) -> Vec<(u32, u32, String)> {
    let image_base = lock().image_base;
    let mut bases = vec![image_base];
    bases.extend(
        crate::program::bases()
            .into_iter()
            .filter(|&b| crate::program::find_by_base(b).is_some_and(crate::program::is_loaded)),
    );
    bases.extend(super::image_file::bases());
    let builtins: Vec<u32> = {
        let k = lock();
        (0..0x1_0000u32)
            .map(|i| MODULE_HANDLE_BASE.wrapping_add(i))
            .take_while(|&h| k.dlls.module_name(h).is_some())
            .collect()
    };
    if !builtins.is_empty() {
        crate::faked::faked!(
            "kernel32",
            "toolhelp module list: a builtin DLL's base is its handle and its size 0 (no image)"
        );
    }
    bases.extend(builtins);
    let mut out: Vec<(u32, u32, String)> = Vec::new();
    for base in bases {
        if base == 0 || out.iter().any(|(b, _, _)| *b == base) {
            continue;
        }
        let Some(path) = module_path(base) else {
            continue;
        };
        let size = crate::program::find_by_base(base)
            .map(|d| d.size)
            .or_else(|| image_info(ctx, base).map(|(size, _)| size))
            .unwrap_or(0);
        out.push((base, size, path.into_owned()));
    }
    out
}

/// Whether `hModule` (not NULL) is a loaded module: the program, one of its DLLs or a builtin.
pub(crate) fn module_known(hModule: HMODULE) -> bool {
    hModule != 0 && module_path(hModule).is_some()
}

/// Copy `units` (without terminator) into a buffer of `size` units, as GetModuleFileName does:
/// truncated output still gets a terminator and returns `size`.
fn copy_module_path<T: Copy + Default>(units: &[T], size: u32) -> (Vec<T>, u32) {
    if size == 0 {
        return (Vec::new(), 0);
    }
    let n = units.len().min(size as usize - 1);
    let mut out = units[..n].to_vec();
    out.push(T::default());
    let ret = if units.len() >= size as usize {
        size
    } else {
        n as u32
    };
    (out, ret)
}

/// GetModuleFileName's last error once the path is copied: 0 when it fit with its terminator,
/// ERROR_INSUFFICIENT_BUFFER (122) when it was truncated (a 0-size buffer included).
// Wine: dlls/kernelbase/loader.c GetModuleFileNameW (SetLastError(RtlNtStatusToDosError(status))
// after LdrGetDllFullName: STATUS_BUFFER_TOO_SMALL when truncated), GetModuleFileNameA
// (ERROR_INSUFFICIENT_BUFFER when len >= size)
fn set_copy_error(len: usize, size: u32) {
    let fits = len < size as usize;
    crate::kernel32::set_last_error(if fits { 0 } else { 122 });
}

/// A module's path (`module_path`); 0 with ERROR_MOD_NOT_FOUND for an unknown handle.
// Wine: dlls/kernelbase/loader.c GetModuleFileNameA
#[win32_derive::dllexport]
pub fn GetModuleFileNameA(
    ctx: &mut Context,
    hModule: HMODULE,
    lpFilename: Ptr<u8>,
    nSize: u32,
) -> u32 {
    let Some(path) = module_path(hModule) else {
        crate::kernel32::set_last_error(ERROR_MOD_NOT_FOUND);
        return 0;
    };
    let (out, ret) = copy_module_path(path.as_bytes(), nSize);
    for (i, b) in out.iter().enumerate() {
        ctx.memory.write::<u8>(lpFilename.addr + i as u32, *b);
    }
    set_copy_error(path.len(), nSize);
    ret
}

/// A module's path (`module_path`); 0 with ERROR_MOD_NOT_FOUND for an unknown handle.
// Wine: dlls/kernelbase/loader.c GetModuleFileNameW
#[win32_derive::dllexport]
pub fn GetModuleFileNameW(
    ctx: &mut Context,
    hModule: HMODULE,
    lpFilename: Ptr<u16>,
    nSize: u32,
) -> u32 {
    let Some(path) = module_path(hModule) else {
        crate::kernel32::set_last_error(ERROR_MOD_NOT_FOUND);
        return 0;
    };
    let units: Vec<u16> = path.encode_utf16().collect();
    let (out, ret) = copy_module_path(&units, nSize);
    for (i, u) in out.iter().enumerate() {
        ctx.memory.write::<u16>(lpFilename.addr + 2 * i as u32, *u);
    }
    set_copy_error(units.len(), nSize);
    ret
}

fn module_handle(name: Option<String>) -> HMODULE {
    // A DLL file loaded from disk (issue 1570).
    if let Some(h) = name.as_deref().and_then(super::image_file::module_handle) {
        return h;
    }
    let kernel32 = lock();
    let Some(name) = name else {
        // A null name asks for the running executable itself.
        return kernel32.image_base;
    };
    if let Some(data) = crate::program::find_by_name(&name) {
        // (GetModuleHandleA/W asked program::loaded_handle first, waiting on the loader lock.)
        return if crate::program::is_loaded(data) {
            data.base
        } else {
            0
        };
    }
    match kernel32.dlls.module_handle(&name) {
        Some(handle) => builtin_if_loaded(handle, &normalize_module_name(&name)),
        None => {
            warn_once(format!("GetModuleHandle({name}): not loaded"));
            0
        }
    }
}

// Wine: dlls/kernelbase/loader.c GetModuleHandleW (GetModuleHandleExW: LdrGetDllHandle, which waits on
// the loader lock: program::loaded_handle).
// provenance: wine-informed dlls/kernelbase/loader.c GetModuleHandleW
#[win32_derive::dllexport]
pub fn GetModuleHandleW(ctx: &mut Context, lpModuleName: Ptr<u16>) -> HMODULE {
    let name =
        (lpModuleName.addr != 0).then(|| ctx.memory.read_wstr(lpModuleName.addr).to_string_lossy());
    if let Some(data) = name.as_deref().and_then(crate::program::find_by_name) {
        return crate::program::loaded_handle(ctx, data).unwrap_or(0);
    }
    module_handle(name)
}

// Wine: dlls/kernelbase/loader.c GetModuleHandleA (GetModuleHandleExW: LdrGetDllHandle, which waits on
// the loader lock: program::loaded_handle).
// provenance: wine-informed dlls/kernelbase/loader.c GetModuleHandleA
#[win32_derive::dllexport]
pub fn GetModuleHandleA(ctx: &mut Context, lpModuleName: Ptr<u8>) -> HMODULE {
    if lpModuleName.addr != 0 {
        let name = ctx.memory.read_str(lpModuleName.addr);
        if let Some(data) = crate::program::find_by_name(&name) {
            return crate::program::loaded_handle(ctx, data).unwrap_or(0);
        }
        // A DLL file loaded from disk (issue 1570).
        if let Some(h) = super::image_file::module_handle(&name) {
            return h;
        }
    }
    let kernel32 = lock();
    let Some(name) = (lpModuleName.addr != 0).then(|| ctx.memory.read_str(lpModuleName.addr))
    else {
        // A null name asks for the running executable itself.
        return kernel32.image_base;
    };
    match kernel32.dlls.module_handle(&name) {
        Some(handle) => builtin_if_loaded(handle, &normalize_module_name(&name)),
        None => {
            warn_once(format!("GetModuleHandleA({name}): not loaded"));
            0
        }
    }
}

/// Log a warning once per message: some programs retry a missing DLL every frame (WC2R: a
/// LoadLibraryW each frame, whose warning, a console call on the web, was 8% of its main thread).
fn warn_once(msg: String) {
    static SEEN: std::sync::Mutex<Option<std::collections::HashSet<String>>> =
        std::sync::Mutex::new(None);
    if SEEN
        .lock()
        .unwrap()
        .get_or_insert_default()
        .insert(msg.clone())
    {
        log::warn!("{msg}");
    }
}

/// Programs may ask for the same name every frame: each distinct lookup line is logged once, and
/// at most this many in all.
const LOOKUPS_MAX: usize = 4096;

/// Whether `line` is a lookup not logged before (and the log isn't full).
fn first_lookup(seen: &mut std::collections::HashSet<String>, line: &str) -> bool {
    seen.len() < LOOKUPS_MAX && seen.insert(line.to_string())
}

/// A lookup's log line: `lookup: LoadLibrary(<name>) = <handle>` or `lookup:
/// GetProcAddress(<handle> <dll>, <name>) = <address>` (0 when refused). deusex-web
/// tools/catalog/ingest.py --probe reads these from a pe-interp run to work out a layout's
/// `dynamic` lines and which DLLs the program loads by name.
fn lookup_line(op: &str, module: Option<(HMODULE, &str)>, name: &str, result: u32) -> String {
    match module {
        Some((h, dll)) => format!("lookup: {op}({h:#x} {dll}, {name}) = {result:#x}"),
        None => format!("lookup: {op}({name}) = {result:#x}"),
    }
}

/// Log a LoadLibrary or GetProcAddress answer, successful or not, once per distinct line: at
/// info level with THESEUS_LOOKUPS=1, else at debug level (RUST_LOG=winapi::kernel32=debug).
/// (Failures also keep their own warning, warn_once.)
fn log_lookup(line: String) {
    static SEEN: std::sync::Mutex<Option<std::collections::HashSet<String>>> =
        std::sync::Mutex::new(None);
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let on = *ON.get_or_init(|| host::env_var("THESEUS_LOOKUPS").is_some_and(|v| v != "0"));
    let level = if on {
        log::Level::Info
    } else {
        log::Level::Debug
    };
    if !log::log_enabled!(level) {
        return;
    }
    if first_lookup(
        SEEN.lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert_default(),
        &line,
    ) {
        log::log!(level, "{line}");
    }
}

fn load_library(ctx: &mut Context, filename: &str) -> HMODULE {
    load_library_ex(ctx, filename, false)
}

/// LoadLibrary, or with `dont_resolve` LoadLibraryEx(DONT_RESOLVE_DLL_REFERENCES): a DLL file
/// on disk is mapped although it has code, and none of it runs (image_file::load).
pub(crate) fn load_library_ex(ctx: &mut Context, filename: &str, dont_resolve: bool) -> HMODULE {
    // A translated module of the program: run its DllMain (with no lock held).
    match crate::program::load(ctx, filename) {
        Some(Ok(base)) => {
            if dont_resolve {
                // A translated DLL's imports are bound when it's translated, and it's set up
                // whole: Windows would run none of it (DONT_RESOLVE_DLL_REFERENCES).
                crate::faked::faked!(
                    kind: "differs",
                    "kernel32",
                    "LoadLibraryEx DONT_RESOLVE_DLL_REFERENCES of a translated DLL: its DllMain runs and its imports are bound (loaded as LoadLibrary)"
                );
            }
            log_lookup(lookup_line("LoadLibrary", None, filename, base));
            return base;
        }
        // Wine: dlls/kernelbase/loader.c load_library: the loader's status as the last error.
        // provenance: wine-informed dlls/kernelbase/loader.c load_library
        Some(Err(e)) => {
            log_lookup(lookup_line("LoadLibrary", None, filename, 0));
            super::set_last_error(e.win32_error());
            return 0;
        }
        None => {}
    }
    let addr = lock().dlls.load_library(filename);
    count_builtin_load(addr);
    if addr == 0
        && let Some(h) = super::image_file::load(ctx, filename, dont_resolve)
    {
        // A data-only DLL file on disk (issue 1570); 0 has its own last error.
        log_lookup(lookup_line("LoadLibrary", None, filename, h));
        return h;
    }
    log_lookup(lookup_line("LoadLibrary", None, filename, addr));
    if addr == 0 {
        super::set_last_error(ERROR_MOD_NOT_FOUND);
        warn_once(format!(
            "LoadLibrary({filename}): not supported, returning null"
        ));
    }
    addr
}

#[win32_derive::dllexport]
pub fn LoadLibraryW(ctx: &mut Context, lpLibFileName: Ptr<u16>) -> HMODULE {
    // Wine: dlls/kernelbase/loader.c LoadLibraryW (LoadLibraryExW: no name is
    // ERROR_INVALID_PARAMETER, a DLL not found ERROR_MOD_NOT_FOUND)
    if lpLibFileName.addr == 0 {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let filename = ctx.memory.read_wstr(lpLibFileName.addr).to_string_lossy();
    load_library(ctx, trim_trailing_spaces(&filename))
}

// provenance: wine-informed dlls/kernelbase/loader.c LoadLibraryExW (lines 573-583) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// A library name without its trailing spaces (all but the first character's).
// Wine: dlls/kernelbase/loader.c LoadLibraryExW ("library name has trailing spaces")
pub(crate) fn trim_trailing_spaces(name: &str) -> &str {
    let t = name.trim_end_matches(' ');
    if t.is_empty() {
        name.get(..1).unwrap_or(name)
    } else {
        t
    }
}

// Wine: dlls/kernelbase/loader.c LoadLibraryA (LoadLibraryExW: no name is
// ERROR_INVALID_PARAMETER, a DLL not found ERROR_MOD_NOT_FOUND)
#[win32_derive::dllexport]
pub fn LoadLibraryA(ctx: &mut Context, lpLibFileName: Ptr<u8>) -> HMODULE {
    if lpLibFileName.addr == 0 {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let filename = ctx.memory.read_str(lpLibFileName.addr);
    let filename = trim_trailing_spaces(&filename).to_string();
    if crate::program::find_by_name(&filename).is_some() {
        return load_library(ctx, &filename);
    }
    let addr = lock().dlls.load_library(&filename);
    count_builtin_load(addr);
    if addr == 0
        && let Some(h) = super::image_file::load(ctx, &filename, false)
    {
        // A data-only DLL file on disk (issue 1570); 0 has its own last error.
        log_lookup(lookup_line("LoadLibrary", None, &filename, h));
        return h;
    }
    log_lookup(lookup_line("LoadLibrary", None, &filename, addr));
    if addr == 0 {
        super::set_last_error(ERROR_MOD_NOT_FOUND);
        warn_once(format!(
            "LoadLibrary({filename}): not supported, returning null"
        ));
    }
    addr
}

#[win32_derive::dllexport]
pub fn FreeLibrary(ctx: &mut Context, hLibModule: HMODULE) -> bool {
    // Wine: dlls/kernelbase/loader.c FreeLibrary (NULL -> ERROR_INVALID_HANDLE; invalid offset
    // in module range / datafile bit -> ERROR_BAD_EXE_FORMAT; unloaded/unknown -> ERROR_MOD_NOT_FOUND).
    if hLibModule == 0 {
        super::set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    }
    // A DLL file loaded from disk counts its references and is unmapped at the last one
    // (issue 1570; Wine: dlls/ntdll/loader.c LdrUnloadDll). Our other modules are always resident;
    // a builtin LoadLibrary counted is unloaded as far as GetModuleHandle sees (builtin_refs).
    if let Some(ok) = super::image_file::free(&mut ctx.memory, hLibModule) {
        return ok;
    }
    if is_builtin_module_handle(hLibModule) {
        let (name, base) = {
            let k = lock();
            (k.dlls.module_name(hLibModule), k.image_base)
        };
        let Some(name) = name else {
            super::set_last_error(193); // ERROR_BAD_EXE_FORMAT
            return false;
        };
        if super::builtin_refs::is_unloaded(&name) {
            super::set_last_error(ERROR_MOD_NOT_FOUND);
            return false;
        }
        super::builtin_refs::freed(&name, || {
            super::builtin_refs::program_imports(&ctx.memory, base, &name)
        });
        return true;
    }
    if crate::program::find_by_base(hLibModule).is_some() || hLibModule == lock().image_base {
        return true;
    }
    super::set_last_error(if hLibModule & 3 != 0 {
        193 // ERROR_BAD_EXE_FORMAT
    } else {
        ERROR_MOD_NOT_FOUND
    });
    false
}

/// GetModuleHandleEx's reference on module `h` (LdrAddRefDll): a builtin's or a file image's
/// load count goes up, or with `pin` it stays loaded for good. The program's translated modules
/// are never unloaded: nothing to count.
// Wine: dlls/ntdll/loader.c LdrAddRefDll (LDR_ADDREF_DLL_PIN)
pub(super) fn add_module_ref(h: HMODULE, pin: bool) {
    if super::image_file::add_ref(h, pin) || !is_builtin_module_handle(h) {
        return;
    }
    if let Some(name) = lock().dlls.module_name(h) {
        if pin {
            super::builtin_refs::pin(&name);
        } else {
            super::builtin_refs::add_ref(&name);
        }
    }
}

/// LoadLibrary found builtin `addr` (0: none): count the reference (builtin_refs).
fn count_builtin_load(addr: HMODULE) {
    if addr == 0 || !is_builtin_module_handle(addr) {
        return;
    }
    if let Some(name) = lock().dlls.module_name(addr) {
        super::builtin_refs::loaded(&name);
    }
}

/// GetModuleHandle's answer for builtin `handle` named `name` (normalized): NULL with
/// ERROR_MOD_NOT_FOUND once FreeLibrary has unloaded it (builtin_refs).
fn builtin_if_loaded(handle: HMODULE, name: &str) -> HMODULE {
    if super::builtin_refs::is_unloaded(name) {
        super::set_last_error(ERROR_MOD_NOT_FOUND);
        return 0;
    }
    handle
}

// Wine: dlls/kernelbase/loader.c GetProcAddress (a name pointer below 0x10000 is an ordinal,
// IS_INTRESOURCE; LdrGetProcedureAddress: an export not there is ERROR_PROC_NOT_FOUND, a module
// not loaded ERROR_MOD_NOT_FOUND, and NULL is the exe)
#[win32_derive::dllexport]
pub fn GetProcAddress(ctx: &mut Context, hModule: HMODULE, lpProcName: Ptr<u8>) -> u32 {
    let name = if lpProcName.addr < 0x10000 {
        format!("ordinal{}", lpProcName.addr)
    } else {
        ctx.memory.read_str(lpProcName.addr)
    };
    proc_address(ctx, hModule, name)
}

/// GetProcAddress of `name` ("ordinal<n>" for an ordinal), already read: the image loader
/// binds imports with names read from the image itself.
pub(super) fn proc_address(ctx: &mut Context, hModule: HMODULE, name: String) -> u32 {
    if let Some(m) = crate::program::find_by_base(hModule) {
        let addr = crate::program::get_proc_address(hModule, &name).unwrap_or(0);
        log_lookup(lookup_line(
            "GetProcAddress",
            Some((hModule, m.path)),
            &name,
            addr,
        ));
        if addr == 0 {
            super::set_last_error(ERROR_PROC_NOT_FOUND);
            crate::crash::note_null_proc(ctx, m.path, &name);
            warn_once(format!(
                "GetProcAddress({hModule:#x}, {name}): no such export"
            ));
        }
        return addr;
    }
    let (mut addr, dll, crt_malloc) = {
        let mut k = lock();
        let addr = k.dlls.get_proc_address(hModule, &name);
        let crt_malloc = k.dlls.get_proc_address(hModule, "malloc");
        (addr, k.dlls.module_name(hModule), crt_malloc)
    };
    // A variable msvcrt exports (_iob, the classes' vtables...): its storage. The C runtime is
    // msvcrt or a DLL aliased to it, whose malloc is msvcrt's.
    // provenance: wine-informed dlls/kernelbase/loader.c GetProcAddress (LGPL-2.1-or-later)
    // Wine: dlls/kernelbase/loader.c GetProcAddress (data exports resolve like functions).
    if addr == 0
        && crt_malloc != 0
        && lookup_export("msvcrt", "malloc") == Some(crt_malloc)
        && crate::is_data_export("msvcrt", &name)
    {
        addr = crate::hooks::msvcrt_data_export(ctx, &name).unwrap_or(0);
    }
    log_lookup(lookup_line(
        "GetProcAddress",
        Some((hModule, dll.as_deref().unwrap_or("?"))),
        &name,
        addr,
    ));
    if addr == 0 {
        // The exe (NULL) or a module we know without that export: the name is missing; any
        // other handle isn't a module.
        let image = super::image_file::path_of(hModule).is_some();
        if image {
            // A data-only image file LoadLibrary mapped (image_file.rs): its export table isn't
            // read, so every name is missing.
            crate::faked::faked!(
                kind: "differs",
                "kernel32",
                "GetProcAddress on a data-only DLL file LoadLibrary mapped: its exports aren't resolved (ERROR_PROC_NOT_FOUND)"
            );
        }
        crate::crash::note_null_proc(ctx, dll.as_deref().unwrap_or("?"), &name);
        let known = hModule == 0 || dll.is_some() || image;
        super::set_last_error(if known {
            ERROR_PROC_NOT_FOUND
        } else {
            ERROR_MOD_NOT_FOUND
        });
        match dll.as_deref() {
            // A builtin module without the export: a soft faked site ("missing-export": never
            // a strict-mode failure, as the CRT's FlsAlloc probe and GL loaders' probes expect
            // NULL and go on), made once per name per process, so a name probed every frame
            // makes one site and one telemetry report.
            // A REFUSED_PROCS name in its own module has its own static site instead.
            Some(module) => {
                if !note_refused(module, &name) && first_miss(module, &name) {
                    crate::faked::hit_dyn(
                        "missing-export",
                        "kernel32",
                        &format!("GetProcAddress({module}, {name}): no such builtin export, NULL"),
                    );
                }
            }
            None => warn_once(format!(
                "GetProcAddress({hModule:#x}, {name}): not a module, returning null"
            )),
        }
    }
    addr
}

/// GetProcAddress names refused on purpose where a layout has no dynamic exports for their DLL:
/// the DirectDraw and DirectInput factories that Deus Ex's WinDrv and Hitman's binkw32 look up
/// and do without when the answer is NULL (their layouts give those games ddraw and dinput only
/// as imports, which a dynamic export would change). The answer is NULL with
/// ERROR_PROC_NOT_FOUND, logged as faked. tools/import_gate.py reads this list: a name here
/// that a #[test] names is a tested refusal, not a missing function.
pub const REFUSED_PROCS: &[&str] = &[
    "DirectDrawCreate",
    "DirectDrawEnumerateA",
    "DirectInputCreateA",
    // CrySystem's probes for Direct3D 10 (Vista's d3d10.dll, dxgi.dll): on Windows XP neither DLL
    // exists, LoadLibrary fails with ERROR_MOD_NOT_FOUND and the game stays on Direct3D 9.
    "D3D10CreateDevice",
    "CreateDXGIFactory",
    // Crysis's probes of DLLs that aren't on the modelled system (Windows without the optional
    // runtimes and vendor tools). Each game looks the DLL up with LoadLibrary first, which fails
    // (ERROR_MOD_NOT_FOUND), and does without; a layout that registers the module still gets NULL
    // here. CryRenderD3D9: CompressATI2.dll (ATI's texture compressor) and nvapi.dll (NVIDIA's
    // SLI query). CrySystem: VTuneApi.dll (-VTUNE), CryPhysicsGPU.dll (not in the demo).
    // ATIMGPUD.DLL (ATI's multi-GPU count) is different: the game ships it in Bin32, so on
    // Windows LoadLibrary finds it and AtiQueryMgpuCount runs. This refusal models the layout,
    // which leaves it out (crysis.layout: an ATI driver query, with no ATI driver on the modelled
    // system to answer it), so the renderer takes its path for a missing DLL, not Windows'.
    "CompressTextureATI",
    "DeCompressTextureATI",
    "DeleteDataATI",
    "nvapi_QueryInterface",
    "AtiQueryMgpuCount",
    "VTPause",
    "VTResume",
    "CreateGPUPhysics",
    // CrySystem's memory statistics ask every loaded module for Crytek's own exports; system
    // modules have neither (NULL on Windows too).
    "GetDLLHeap",
    "CryModuleGetAllocatedMemory",
    // fmodex's OpenAL output (openal32.dll, an optional runtime Windows doesn't ship; Wine dropped
    // its openal32 thunk): the 67 names it looks up after a successful LoadLibrary.
    "alBufferData",
    "alDeleteBuffers",
    "alDeleteSources",
    "alDisable",
    "alDistanceModel",
    "alDopplerFactor",
    "alDopplerVelocity",
    "alEnable",
    "alGenBuffers",
    "alGenSources",
    "alGetBoolean",
    "alGetBooleanv",
    "alGetBufferf",
    "alGetBufferi",
    "alGetDouble",
    "alGetDoublev",
    "alGetEnumValue",
    "alGetError",
    "alGetFloat",
    "alGetFloatv",
    "alGetInteger",
    "alGetIntegerv",
    "alGetListener3f",
    "alGetListenerf",
    "alGetListenerfv",
    "alGetListeneri",
    "alGetProcAddress",
    "alGetSourcef",
    "alGetSourcefv",
    "alGetSourcei",
    "alGetString",
    "alIsBuffer",
    "alIsEnabled",
    "alIsExtensionPresent",
    "alIsSource",
    "alListener3f",
    "alListenerf",
    "alListenerfv",
    "alListeneri",
    "alSource3f",
    "alSourcePause",
    "alSourcePausev",
    "alSourcePlay",
    "alSourcePlayv",
    "alSourceQueueBuffers",
    "alSourceStop",
    "alSourceStopv",
    "alSourceUnqueueBuffers",
    "alSourcef",
    "alSourcefv",
    "alSourcei",
    "alSpeedOfSound",
    "alcCloseDevice",
    "alcCreateContext",
    "alcDestroyContext",
    "alcGetContextsDevice",
    "alcGetCurrentContext",
    "alcGetEnumValue",
    "alcGetError",
    "alcGetIntegerv",
    "alcGetProcAddress",
    "alcGetString",
    "alcIsExtensionPresent",
    "alcMakeContextCurrent",
    "alcOpenDevice",
    "alcProcessContext",
    "alcSuspendContext",
];

/// The REFUSED_PROCS names refused only in their own module (the first five): another module
/// asking for them isn't the refusal. The others are refused in any builtin module.
const REFUSED_IN_OWN_MODULE: &[&str] = &[
    "DirectDrawCreate",
    "DirectDrawEnumerateA",
    "DirectInputCreateA",
    "D3D10CreateDevice",
    "CreateDXGIFactory",
];

/// Log a builtin-module lookup of a REFUSED_PROCS name that found nothing: one soft site per
/// name ("missing-export": the program checks for NULL and goes on, so strict mode doesn't fail
/// it), every lookup counted on that site and the first one logged. The REFUSED_IN_OWN_MODULE
/// names are refusals only in their own module (ddraw's DirectDraw factories, dinput's
/// DirectInputCreateA, d3d10's and dxgi's factories); another module asking for them is the
/// generic miss. The other names are refused in any builtin module. Returns whether the lookup
/// was such a refusal (GetProcAddress's generic missing-export site is skipped then). A guest PE
/// module or a handle that isn't a module never gets here.
pub fn note_refused(module: &str, name: &str) -> bool {
    if !REFUSED_PROCS.contains(&name) {
        return false;
    }
    let module = module.to_ascii_lowercase();
    let module = module.strip_suffix(".dll").unwrap_or(&module);
    match (module, name) {
        ("ddraw", "DirectDrawCreate") => crate::faked::faked!(
            kind: "missing-export",
            "kernel32",
            "GetProcAddress(ddraw, DirectDrawCreate) where the layout has no dynamic ddraw exports: NULL (the program does without it)"
        ),
        ("ddraw", "DirectDrawEnumerateA") => crate::faked::faked!(
            kind: "missing-export",
            "kernel32",
            "GetProcAddress(ddraw, DirectDrawEnumerateA) where the layout has no dynamic ddraw exports: NULL (the program does without it)"
        ),
        ("dinput", "DirectInputCreateA") => crate::faked::faked!(
            kind: "missing-export",
            "kernel32",
            "GetProcAddress(dinput, DirectInputCreateA) where the layout has no dynamic dinput exports: NULL (the program does without it)"
        ),
        // Wine has d3d10.dll and dxgi.dll; Crysis's XP-era path (no Direct3D 10) is the one
        // modelled: these factories are refused, so the game keeps to Direct3D 9.
        ("d3d10", "D3D10CreateDevice") => crate::faked::faked!(
            kind: "missing-export",
            "kernel32",
            "GetProcAddress(d3d10, D3D10CreateDevice) where the layout has no dynamic d3d10 exports: NULL (no Direct3D 10, as on Windows XP)"
        ),
        ("dxgi", "CreateDXGIFactory") => crate::faked::faked!(
            kind: "missing-export",
            "kernel32",
            "GetProcAddress(dxgi, CreateDXGIFactory) where the layout has no dynamic dxgi exports: NULL (no DXGI, as on Windows XP)"
        ),
        // The absent DLLs' functions (Crysis's vendor, profiler and OpenAL probes), wherever a
        // layout made their module a builtin, and Crytek's own module exports asked of a system
        // module: a static site per REFUSED_PROCS name, so a lookup made every frame (CrySystem's
        // memory statistics) costs an atomic add, not a format! and a map lookup.
        _ if !REFUSED_IN_OWN_MODULE.contains(&name) => {
            static SITES: crate::faked::Sites<{ REFUSED_PROCS.len() }> = crate::faked::Sites::new();
            let i = REFUSED_PROCS
                .iter()
                .position(|&n| n == name)
                .unwrap_or(usize::MAX);
            SITES.hit(i, "missing-export", "kernel32", || {
                format!(
                    "GetProcAddress({module}, {name}): a function of a DLL the modelled system doesn't have: NULL (the program does without it)"
                )
            });
        }
        _ => return false,
    }
    true
}

const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_MOD_NOT_FOUND: u32 = 126;
const ERROR_PROC_NOT_FOUND: u32 = 127;

#[cfg(test)]
mod lookup_tests {
    use super::*;

    // provenance: wine-data dlls/kernel32/tests/module.c testGetProcAddress_Wrong (lines 343-356), testLoadLibraryA (LGPL-2.1-or-later)
    /// Wine's dlls/kernel32/tests/module.c testLoadLibraryA and testGetProcAddress_Wrong: a
    /// loaded DLL and its export leave the last error alone; GetProcAddress(NULL, missing) is
    /// ERROR_PROC_NOT_FOUND, of a handle that isn't a module ERROR_MOD_NOT_FOUND; a DLL that
    /// isn't there is ERROR_MOD_NOT_FOUND, no name ERROR_INVALID_PARAMETER. And an ordinal is
    /// any name pointer below 0x10000 (IS_INTRESOURCE), not read as a string.
    #[test]
    fn loader_errors_as_wine() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::loader_errors_as_wine"),
            || {
                let mut ctx = crate::test_util::context();
                // Names above the first 64 KB, where a program's strings are (runtime LOWEST_AUTO).
                ctx.memory = runtime::Memory::leak_new(0x3_0000);
                ctx.memory.null_page = false;
                crate::kernel32::init_state(0x40_0000, 0..0);
                {
                    let mut k = lock();
                    k.dlls
                        .register_export("kernel32.dll", "CreateFileA", 0x0100_0010);
                    k.dlls
                        .register_export("kernel32.dll", "ordinal4660", 0x0100_0020);
                }
                let put = |ctx: &mut Context, at: u32, s: &str| {
                    let mut to = at;
                    for b in s.bytes().chain([0]) {
                        ctx.memory.write::<u8>(to, b);
                        to = to.wrapping_add(1);
                    }
                    at
                };
                let (kernel32, create, missing, nodll) = (
                    put(&mut ctx, 0x2_0000, "kernel32.dll"),
                    put(&mut ctx, 0x2_0100, "CreateFileA"),
                    put(&mut ctx, 0x2_0200, "non_ex_call"),
                    put(&mut ctx, 0x2_0300, "nonexistent.dll"),
                );

                super::super::set_last_error(0xdead_beef);
                let h = LoadLibraryA(&mut ctx, Ptr::new(kernel32));
                assert_ne!(h, 0);
                assert_eq!(GetProcAddress(&mut ctx, h, Ptr::new(create)), 0x0100_0010);
                assert_eq!(super::super::last_error(), 0xdead_beef);
                // 0x1234 is an ordinal (it was read as a string below 0x1000's cutoff).
                assert_eq!(GetProcAddress(&mut ctx, h, Ptr::new(0x1234)), 0x0100_0020);

                assert_eq!(GetProcAddress(&mut ctx, 0, Ptr::new(missing)), 0);
                assert_eq!(super::super::last_error(), ERROR_PROC_NOT_FOUND);
                assert_eq!(GetProcAddress(&mut ctx, h, Ptr::new(missing)), 0);
                assert_eq!(super::super::last_error(), ERROR_PROC_NOT_FOUND);
                assert_eq!(GetProcAddress(&mut ctx, 0xdead_beef, Ptr::new(missing)), 0);
                assert_eq!(super::super::last_error(), ERROR_MOD_NOT_FOUND);

                assert_eq!(LoadLibraryA(&mut ctx, Ptr::new(nodll)), 0);
                assert_eq!(super::super::last_error(), ERROR_MOD_NOT_FOUND);
                assert_eq!(LoadLibraryA(&mut ctx, Ptr::new(0)), 0);
                assert_eq!(super::super::last_error(), ERROR_INVALID_PARAMETER);
            },
        );
    }

    /// The REFUSED_PROCS refusals: GetProcAddress of DirectDrawCreate and DirectDrawEnumerateA
    /// in the builtin ddraw module, and DirectInputCreateA in dinput, with no dynamic exports
    /// there, is NULL with ERROR_PROC_NOT_FOUND (Wine's testGetProcAddress_Wrong for a missing
    /// name). Each name is its own soft site ("missing-export": strict mode doesn't fail it),
    /// logged once however often it is looked up; the same names asked of the exe, of another
    /// module or of a handle that isn't a module are no such refusal.
    #[test]
    fn refused_procs_are_null_and_logged() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::refused_procs_are_null_and_logged"),
            || {
                let mut ctx = crate::test_util::context();
                ctx.memory = runtime::Memory::leak_new(0x3_0000);
                ctx.memory.null_page = false;
                crate::kernel32::init_state(0x40_0000, 0..0);
                let (ddraw, dinput, dsound) = {
                    let mut k = lock();
                    k.dlls.register_module("ddraw");
                    k.dlls.register_module("dinput");
                    k.dlls.register_module("dsound");
                    (
                        k.dlls.load_library("ddraw.dll"),
                        k.dlls.load_library("dinput.dll"),
                        k.dlls.load_library("dsound.dll"),
                    )
                };
                assert!(ddraw != 0 && dinput != 0 && dsound != 0);
                let site = |name: &str| {
                    crate::faked::snapshot()
                        .into_iter()
                        .find(|(_, area, what, _)| {
                            // The refusal's own site, not the generic missing-export one main logs
                            // for any builtin module's miss (dsound's here).
                            *area == "kernel32"
                                && what.starts_with("GetProcAddress(")
                                && what.contains(&format!(", {name}) where the layout"))
                        })
                };
                let cases = [
                    (ddraw, "DirectDrawCreate"),
                    (ddraw, "DirectDrawEnumerateA"),
                    (dinput, "DirectInputCreateA"),
                ];
                for (i, (module, name)) in cases.into_iter().enumerate() {
                    assert!(REFUSED_PROCS.contains(&name));
                    let at = 0x2_0000 + 0x100 * i as u32;
                    for (j, b) in name.bytes().chain([0]).enumerate() {
                        ctx.memory.write::<u8>(at + j as u32, b);
                    }
                    // Not a refusal: the exe, another builtin module, a handle that isn't one.
                    for other in [0, dsound, 0x7777_0000] {
                        assert_eq!(GetProcAddress(&mut ctx, other, Ptr::new(at)), 0, "{name}");
                    }
                    assert!(site(name).is_none(), "{name} logged for another module");
                    for _ in 0..3 {
                        super::super::set_last_error(0);
                        assert_eq!(GetProcAddress(&mut ctx, module, Ptr::new(at)), 0, "{name}");
                        assert_eq!(super::super::last_error(), ERROR_PROC_NOT_FOUND);
                    }
                    let (kind, _, _, n) = site(name).unwrap_or_else(|| panic!("{name} not logged"));
                    assert_eq!(kind, "missing-export", "{name}: a soft kind");
                    assert_eq!(n, 3, "{name}: its own site, every lookup counted");
                }
            },
        );
    }

    #[test]
    fn lookup_lines() {
        assert_eq!(
            lookup_line("LoadLibrary", None, "d3d9.dll", 0xd11_0002),
            "lookup: LoadLibrary(d3d9.dll) = 0xd110002"
        );
        assert_eq!(
            lookup_line(
                "GetProcAddress",
                Some((0xd11_0002, "d3d9")),
                "Direct3DCreate9",
                0
            ),
            "lookup: GetProcAddress(0xd110002 d3d9, Direct3DCreate9) = 0x0"
        );
    }

    #[test]
    fn each_lookup_once_and_bounded() {
        let mut seen = std::collections::HashSet::new();
        assert!(first_lookup(&mut seen, "a"));
        assert!(!first_lookup(&mut seen, "a"));
        for i in 0..LOOKUPS_MAX {
            first_lookup(&mut seen, &i.to_string());
        }
        assert_eq!(seen.len(), LOOKUPS_MAX);
        assert!(!first_lookup(&mut seen, "new"));
    }

    #[test]
    fn module_names_by_handle() {
        let mut e = Exports::default();
        e.register_export("D3D9.DLL", "Direct3DCreate9", 0x1234);
        e.register_module("dsound");
        let h = e.load_library("dsound.dll");
        assert_eq!(e.module_name(h).as_deref(), Some("dsound"));
        let h = e.load_library("d3d9");
        assert_eq!(e.module_name(h).as_deref(), Some("d3d9"));
        assert_eq!(e.module_name(0), None);
        assert_eq!(e.module_name(MODULE_HANDLE_BASE + 99), None);
    }
}

#[cfg(test)]
mod module_file_name_tests {
    use super::*;
    use crate::test_util::{context, in_own_process};

    /// A builtin DLL's handle (LoadLibrary("d3d9.dll")) names its file in the system
    /// directory, as Windows' own DLLs are; an unknown handle is 0 with ERROR_MOD_NOT_FOUND.
    #[test]
    fn builtin_module_path() {
        in_own_process(concat!(module_path!(), "::builtin_module_path"), || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            register_export("D3D9.DLL", "Direct3DCreate9", 0x100);
            let h = lock().dlls.module_handle("d3d9").unwrap_or(0);
            assert_ne!(h, 0);
            let buf = 0x2000;
            let want = "C:\\WINDOWS\\SYSTEM\\d3d9.dll";
            let n = GetModuleFileNameA(&mut ctx, h, Ptr::new(buf), 260);
            assert_eq!(n as usize, want.len());
            let got: Vec<u8> = (0..n).map(|i| ctx.memory.read::<u8>(buf + i)).collect();
            assert_eq!(got, want.as_bytes());
            let n = GetModuleFileNameW(&mut ctx, h, Ptr::new(buf), 260);
            assert_eq!(n as usize, want.len());
            assert_eq!(
                GetModuleFileNameA(&mut ctx, h + 0x100, Ptr::new(buf), 260),
                0
            );
            assert_eq!(crate::kernel32::last_error(), 126);
        });
    }
}

/// A loaded image's (SizeOfImage, AddressOfEntryPoint as an address) from its PE header in guest
/// memory, if one is there.
fn image_info(ctx: &Context, base: u32) -> Option<(u32, u32)> {
    let header = |off: u32| -> Option<u32> {
        let b = crate::guest::bytes(&ctx.memory, base.checked_add(off)?, 4)?;
        Some(u32::from_le_bytes(b.try_into().ok()?))
    };
    let nt = base.checked_add(header(0x3c)?)?;
    let field = |off: u32| -> Option<u32> {
        let b = crate::guest::bytes(&ctx.memory, nt.checked_add(off)?, 4)?;
        Some(u32::from_le_bytes(b.try_into().ok()?))
    };
    if field(0)? != 0x4550 {
        return None; // "PE\0\0"
    }
    let size = field(0x50)?;
    let entry = field(0x28)?;
    Some((
        size,
        if entry == 0 {
            0
        } else {
            base.wrapping_add(entry)
        },
    ))
}

/// GetModuleInformation: a module's MODULEINFO {lpBaseOfDll, SizeOfImage, EntryPoint}
/// (psapi.h: two pointers around a DWORD, so 12 bytes, or 24 in a 64-bit program).
// Wine: dlls/kernelbase/debug.c GetModuleInformation (K32GetModuleInformation): a count under
// sizeof(MODULEINFO) is ERROR_INSUFFICIENT_BUFFER; a NULL module is the process image; a handle
// that is no loaded module's ERROR_INVALID_HANDLE. Here there is one process, whatever handle
// names it. A winapi builtin DLL has no image in guest memory: its base is its handle, with
// size and entry point 0 (faked: Wine reports the builtin's PE image).
#[win32_derive::dllexport]
pub fn K32GetModuleInformation(
    ctx: &mut Context,
    _hProcess: u32,
    hModule: HMODULE,
    lpmodinfo: u32,
    cb: u32,
) -> bool {
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    const ERROR_INVALID_HANDLE: u32 = 6;
    let long_mode = ctx.cpu.long_mode();
    if cb < if long_mode { 24 } else { 12 } {
        super::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return false;
    }
    let image_base = lock().image_base;
    let module = if hModule == 0 { image_base } else { hModule };
    let info = if let Some(data) = crate::program::find_by_base(module) {
        Some((module, data.size, data.entry))
    } else if module == image_base {
        image_info(ctx, module).map(|(size, entry)| (module, size, entry))
    } else if lock().dlls.module_name(module).is_some() {
        crate::faked::faked!(
            "kernel32",
            "GetModuleInformation of a builtin DLL: no image (size and entry point 0)"
        );
        Some((module, 0, 0))
    } else {
        None
    };
    let Some((base, size, entry)) = info else {
        super::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    // Each member fills a pointer's width: the DWORD's 4 bytes of padding are written as zero.
    let step = crate::guest::ptr_size(ctx) as usize;
    let mut out = Vec::with_capacity(24);
    for v in [base, size, entry] {
        out.extend(u64::from(v).to_le_bytes().iter().take(step));
    }
    crate::guest::write_bytes(&mut ctx.memory, lpmodinfo, &out)
}

// provenance: wine-data dlls/kernel32/tests/module.c (line 270) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
#[cfg(test)]
mod trim_tests {
    /// Wine's module.c: LoadLibraryA("kernel32   ") loads kernel32.
    #[test]
    fn library_names_lose_trailing_spaces() {
        assert_eq!(super::trim_trailing_spaces("kernel32   "), "kernel32");
        assert_eq!(super::trim_trailing_spaces("a b.dll"), "a b.dll");
        assert_eq!(super::trim_trailing_spaces("   "), " ");
        assert_eq!(super::trim_trailing_spaces(""), "");
    }
}

/// The most module/name misses reported (an ordinal scan probes tens of thousands of names:
/// each would leak a site and a telemetry report).
const MISS_SITES: usize = 512;

/// True the first time `name` misses in builtin `module` (GetProcAddress), false after, and
/// false once MISS_SITES pairs were reported (that cap itself logged once).
fn first_miss(module: &str, name: &str) -> bool {
    static SEEN: std::sync::Mutex<Option<std::collections::HashSet<(String, String)>>> =
        std::sync::Mutex::new(None);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let seen = seen.get_or_insert_with(Default::default);
    if seen.iter().any(|(m, n)| m == module && n == name) {
        return false;
    }
    if seen.len() >= MISS_SITES {
        warn_once(format!(
            "GetProcAddress: more than {MISS_SITES} builtin exports missing; no more sites"
        ));
        return false;
    }
    seen.insert((module.to_string(), name.to_string()))
}
