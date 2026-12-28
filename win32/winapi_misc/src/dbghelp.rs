// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// default_search_path follows Wine's dlls/dbghelp/dbghelp.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/dbghelp/dbghelp.c:
//   Copyright (C) 2004, Eric Pouech
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! dbghelp.dll: the symbol handler as Windows runs it for a process whose modules have no
//! symbols loaded. Crysis's CrySystem imports it for its crash and call stack reports (Crysis
//! doesn't ship dbghelp.dll; Windows' own answers). SymInitialize and SymCleanup keep the list
//! of initialized processes and SymSetOptions the options, as Wine's do; no module is ever
//! loaded into the handler, so every address lookup finds no module (ERROR_MOD_NOT_FOUND), the
//! answer Wine gives for an address outside its module list. Walking the stack, searching a
//! directory tree for a symbol file and writing a minidump are refused (faked).

#![allow(non_snake_case)]

mod undecorate;
pub use undecorate::*;

use runtime::Context;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_MOD_NOT_FOUND: u32 = 126;
const ERROR_BAD_EXE_FORMAT: u32 = 193;
/// HRESULT_FROM_WIN32(ERROR_NOT_SUPPORTED): MiniDumpWriteDump's last error is an HRESULT.
const HRESULT_NOT_SUPPORTED: u32 = 0x8007_0032;

struct ProcessEntry {
    handle: u32,
    search_path: String,
}

/// Process handles SymInitialize/SymInitializeW was called for (and SymCleanup not yet).
static PROCESSES: Mutex<Vec<ProcessEntry>> = Mutex::new(Vec::new());
/// SymSetOptions' options; SYMOPT_UNDNAME before any SymSetOptions.
// Wine: dlls/dbghelp/dbghelp.c dbghelp_options = SYMOPT_UNDNAME
static OPTIONS: AtomicU32 = AtomicU32::new(2);

fn processes() -> std::sync::MutexGuard<'static, Vec<ProcessEntry>> {
    PROCESSES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Wine's process_find_by_handle: an uninitialized process is ERROR_INVALID_HANDLE.
fn initialized(hProcess: u32) -> bool {
    let found = processes().iter().any(|p| p.handle == hProcess);
    if !found {
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
    }
    found
}

/// Build the default symbol search path: `.[;%_NT_SYMBOL_PATH%][;%_NT_ALT_SYMBOL_PATH%]`.
// Wine: dlls/dbghelp/dbghelp.c make_default_search_path
// provenance: wine-port dlls/dbghelp/dbghelp.c make_default_search_path (LGPL-2.1-or-later)
fn default_search_path() -> String {
    let mut path = String::from(".");
    if let Some(sym) = crate::kernel32::env_get("_NT_SYMBOL_PATH")
        && !sym.is_empty()
    {
        path.push(';');
        path.push_str(&sym);
    }
    if let Some(alt) = crate::kernel32::env_get("_NT_ALT_SYMBOL_PATH")
        && !alt.is_empty()
    {
        path.push(';');
        path.push_str(&alt);
    }
    path
}

fn read_guest_wstr(mem: &runtime::Memory, addr: u32) -> Option<String> {
    if addr == 0 {
        return None;
    }
    let mut units = Vec::new();
    let mut cur = addr;
    loop {
        let bytes = crate::guest::user_bytes(mem, cur, 2)?;
        let b0 = *bytes.first()?;
        let b1 = *bytes.get(1)?;
        let unit = u16::from_le_bytes([b0, b1]);
        if unit == 0 {
            break;
        }
        units.push(unit);
        cur = cur.checked_add(2)?;
    }
    Some(String::from_utf16_lossy(&units))
}

fn read_guest_ansi(mem: &runtime::Memory, addr: u32) -> Option<String> {
    if addr < crate::guest::NULL_PAGE_END {
        return None;
    }
    let bytes = crate::guest::cstr(mem, addr)?;
    let units: Vec<u16> = bytes
        .iter()
        .map(|&b| crate::kernel32::cp1252_to_unicode(b))
        .collect();
    Some(String::from_utf16_lossy(&units))
}

fn sym_initialize_inner(
    hProcess: u32,
    user_search_path: Option<String>,
    fInvadeProcess: bool,
) -> bool {
    let mut p = processes();
    if p.iter().any(|entry| entry.handle == hProcess) {
        return true;
    }
    if fInvadeProcess {
        crate::faked::faked!(
            "dbghelp",
            "SymInitialize(fInvadeProcess): loads no modules, so no symbols (Wine loads the process's modules)"
        );
    }
    let search_path = user_search_path.unwrap_or_else(default_search_path);
    p.push(ProcessEntry {
        handle: hProcess,
        search_path,
    });
    true
}

fn sym_set_search_path_inner(hProcess: u32, search_path: Option<String>) -> bool {
    let mut p = processes();
    let Some(entry) = p.iter_mut().find(|entry| entry.handle == hProcess) else {
        drop(p);
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    entry.search_path = search_path.unwrap_or_else(default_search_path);
    true
}

fn sym_get_search_path_string(hProcess: u32) -> Option<String> {
    let p = processes();
    let found = p
        .iter()
        .find(|entry| entry.handle == hProcess)
        .map(|entry| entry.search_path.clone());
    drop(p);
    if found.is_none() {
        crate::kernel32::set_last_error(ERROR_INVALID_HANDLE);
    }
    found
}

/// A lookup in an initialized process: no module holds the address.
fn no_module() {
    crate::kernel32::set_last_error(ERROR_MOD_NOT_FOUND);
}

/// SymInitializeW: TRUE; a process already initialized stays so (TRUE, as native does). No module
/// is loaded, even with fInvadeProcess (faked: Wine loads the process's modules then).
// provenance: wine-informed dlls/dbghelp/dbghelp.c SymInitializeW
// Wine: dlls/dbghelp/dbghelp.c SymInitializeW (already initialized: TRUE); dlls/dbghelp/tests/dbghelp.c
#[win32_derive::dllexport]
pub fn SymInitializeW(
    ctx: &mut Context,
    hProcess: u32,
    UserSearchPath: u32,
    fInvadeProcess: bool,
) -> bool {
    let path = if UserSearchPath != 0 {
        let Some(s) = read_guest_wstr(&ctx.memory, UserSearchPath) else {
            crate::guest::bad_pointer("SymInitializeW", UserSearchPath);
            return false;
        };
        Some(s)
    } else {
        None
    };
    sym_initialize_inner(hProcess, path, fInvadeProcess)
}

/// SymInitialize: TRUE; a process already initialized stays so (TRUE, as native does). No module
/// is loaded, even with fInvadeProcess (faked: Wine loads the process's modules then).
// provenance: wine-informed dlls/dbghelp/dbghelp.c SymInitialize
// Wine: dlls/dbghelp/dbghelp.c SymInitialize, SymInitializeW; dlls/dbghelp/tests/dbghelp.c
#[win32_derive::dllexport]
pub fn SymInitialize(
    ctx: &mut Context,
    hProcess: u32,
    UserSearchPath: u32,
    fInvadeProcess: bool,
) -> bool {
    let path = if UserSearchPath != 0 {
        let Some(s) = read_guest_ansi(&ctx.memory, UserSearchPath) else {
            crate::guest::bad_pointer("SymInitialize", UserSearchPath);
            return false;
        };
        Some(s)
    } else {
        None
    };
    sym_initialize_inner(hProcess, path, fInvadeProcess)
}

/// SymSetSearchPathW: sets the process's symbol search path, or resets it to the default when
/// `SearchPath` is NULL.
// provenance: wine-informed dlls/dbghelp/dbghelp.c SymSetSearchPathW
// Wine: dlls/dbghelp/dbghelp.c SymSetSearchPathW (NULL -> make_default_search_path)
#[win32_derive::dllexport]
pub fn SymSetSearchPathW(ctx: &mut Context, hProcess: u32, SearchPath: u32) -> bool {
    let path = if SearchPath != 0 {
        let Some(s) = read_guest_wstr(&ctx.memory, SearchPath) else {
            crate::guest::bad_pointer("SymSetSearchPathW", SearchPath);
            return false;
        };
        Some(s)
    } else {
        None
    };
    sym_set_search_path_inner(hProcess, path)
}

/// SymSetSearchPath: ANSI version of `SymSetSearchPathW`.
// provenance: wine-informed dlls/dbghelp/dbghelp.c SymSetSearchPath
// Wine: dlls/dbghelp/dbghelp.c SymSetSearchPath
#[win32_derive::dllexport]
pub fn SymSetSearchPath(ctx: &mut Context, hProcess: u32, SearchPath: u32) -> bool {
    let path = if SearchPath != 0 {
        let Some(s) = read_guest_ansi(&ctx.memory, SearchPath) else {
            crate::guest::bad_pointer("SymSetSearchPath", SearchPath);
            return false;
        };
        Some(s)
    } else {
        None
    };
    sym_set_search_path_inner(hProcess, path)
}

/// SymGetSearchPathW: copies the process's symbol search path (UTF-16, NUL-terminated,
/// truncated to `SearchPathLength` WCHARs) into `SearchPath`.
// provenance: wine-informed dlls/dbghelp/dbghelp.c SymGetSearchPathW
// Wine: dlls/dbghelp/dbghelp.c SymGetSearchPathW (lstrcpynW)
#[win32_derive::dllexport]
pub fn SymGetSearchPathW(
    ctx: &mut Context,
    hProcess: u32,
    SearchPath: u32,
    SearchPathLength: u32,
) -> bool {
    let Some(path) = sym_get_search_path_string(hProcess) else {
        return false;
    };
    if SearchPathLength == 0 {
        return true;
    }
    let max_units = SearchPathLength.saturating_sub(1) as usize;
    let out: Vec<u8> = path
        .encode_utf16()
        .take(max_units)
        .chain(std::iter::once(0u16))
        .flat_map(u16::to_le_bytes)
        .collect();
    if !crate::guest::write_user(&mut ctx.memory, SearchPath, &out) {
        crate::guest::bad_pointer("SymGetSearchPathW", SearchPath);
        return false;
    }
    true
}

/// SymGetSearchPath: copies the process's symbol search path (ANSI, NUL-terminated, truncated
/// to `SearchPathLength` bytes) into `SearchPath`.
// provenance: wine-informed dlls/dbghelp/dbghelp.c SymGetSearchPath
// Wine: dlls/dbghelp/dbghelp.c SymGetSearchPath
#[win32_derive::dllexport]
pub fn SymGetSearchPath(
    ctx: &mut Context,
    hProcess: u32,
    SearchPath: u32,
    SearchPathLength: u32,
) -> bool {
    let Some(path) = sym_get_search_path_string(hProcess) else {
        return false;
    };
    if SearchPathLength == 0 {
        return true;
    }
    let max_bytes = SearchPathLength.saturating_sub(1) as usize;
    let mut out: Vec<u8> = path
        .encode_utf16()
        .map(|u| crate::kernel32::unicode_to_cp1252(u).unwrap_or(b'?'))
        .take(max_bytes)
        .collect();
    out.push(0);
    if !crate::guest::write_user(&mut ctx.memory, SearchPath, &out) {
        crate::guest::bad_pointer("SymGetSearchPath", SearchPath);
        return false;
    }
    true
}

/// SymCleanup: TRUE for an initialized process, which no longer is; FALSE otherwise (Wine sets
/// no last error).
// provenance: wine-informed dlls/dbghelp/dbghelp.c SymCleanup
// Wine: dlls/dbghelp/dbghelp.c SymCleanup
#[win32_derive::dllexport]
pub fn SymCleanup(_ctx: &mut Context, hProcess: u32) -> bool {
    let mut p = processes();
    match p.iter().position(|entry| entry.handle == hProcess) {
        Some(i) => {
            p.remove(i);
            true
        }
        None => false,
    }
}

/// SymSetOptions: the options become `SymOptions`, which it returns.
// provenance: wine-informed dlls/dbghelp/dbghelp.c SymSetOptions
// Wine: dlls/dbghelp/dbghelp.c SymSetOptions (return dbghelp_options = opts)
#[win32_derive::dllexport]
pub fn SymSetOptions(_ctx: &mut Context, SymOptions: u32) -> u32 {
    OPTIONS.store(SymOptions, Ordering::Relaxed);
    SymOptions
}

/// SymGetOptions: the options SymSetOptions set.
// provenance: wine-informed dlls/dbghelp/dbghelp.c SymGetOptions
// Wine: dlls/dbghelp/dbghelp.c SymGetOptions
#[win32_derive::dllexport]
pub fn SymGetOptions(_ctx: &mut Context) -> u32 {
    OPTIONS.load(Ordering::Relaxed)
}

/// SymEnumerateModules64: TRUE having called back for no module (none is loaded).
// provenance: wine-informed dlls/dbghelp/module.c SymEnumerateModulesW64
// Wine: dlls/dbghelp/module.c SymEnumerateModules64, SymEnumerateModulesW64
#[win32_derive::dllexport]
pub fn SymEnumerateModules64(
    _ctx: &mut Context,
    hProcess: u32,
    EnumModulesCallback: u32,
    UserContext: u32,
) -> bool {
    let _ = (EnumModulesCallback, UserContext);
    initialized(hProcess)
}

/// SymGetModuleBase64: 0, no module holds the address.
// provenance: wine-informed dlls/dbghelp/module.c SymGetModuleBase64
// Wine: dlls/dbghelp/module.c SymGetModuleBase64 (module_find_by_addr: ERROR_MOD_NOT_FOUND)
#[win32_derive::dllexport]
pub fn SymGetModuleBase64(_ctx: &mut Context, hProcess: u32, qwAddr: u64) -> u64 {
    let _ = qwAddr;
    if initialized(hProcess) {
        no_module();
    }
    0
}

/// SymGetModuleInfo64: FALSE. A SizeOfStruct larger than IMAGEHLP_MODULE64 (1680 bytes on x86)
/// is ERROR_MOD_NOT_FOUND before the process is looked up ("native returns this error", Wine);
/// otherwise no module holds the address.
// provenance: wine-informed dlls/dbghelp/module.c SymGetModuleInfoW64
// Wine: dlls/dbghelp/module.c SymGetModuleInfo64 (sizeof(mi64) < SizeOfStruct), SymGetModuleInfoW64 (module_find_by_addr: ERROR_MOD_NOT_FOUND); include/dbghelp.h IMAGEHLP_MODULE64
#[win32_derive::dllexport]
pub fn SymGetModuleInfo64(ctx: &mut Context, hProcess: u32, qwAddr: u64, ModuleInfo: u32) -> bool {
    const IMAGEHLP_MODULE64_SIZE: u32 = 1680;
    let _ = qwAddr;
    match crate::guest::user_bytes(&ctx.memory, ModuleInfo, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes)
    {
        Some(size) if size > IMAGEHLP_MODULE64_SIZE => {
            crate::kernel32::set_last_error(ERROR_MOD_NOT_FOUND);
            return false;
        }
        Some(_) => {}
        None => crate::guest::bad_pointer("SymGetModuleInfo64", ModuleInfo),
    }
    if initialized(hProcess) {
        no_module();
    }
    false
}

/// SymFromAddr: FALSE, no module (so no symbol) holds the address.
// provenance: wine-informed dlls/dbghelp/symbol.c SymFromAddr
// Wine: dlls/dbghelp/symbol.c SymFromAddr (module_init_pair fails: ERROR_MOD_NOT_FOUND)
#[win32_derive::dllexport]
pub fn SymFromAddr(
    _ctx: &mut Context,
    hProcess: u32,
    Address: u64,
    Displacement: u32,
    Symbol: u32,
) -> bool {
    let _ = (Address, Displacement, Symbol);
    if initialized(hProcess) {
        no_module();
    }
    false
}

/// SymGetLineFromAddr64: FALSE. An IMAGEHLP_LINE64 smaller than its 32-bit size (24) is FALSE
/// before anything else (no last error), as in Wine; otherwise no module holds the address.
// provenance: wine-informed dlls/dbghelp/symbol.c SymGetLineFromAddr64
// Wine: dlls/dbghelp/symbol.c SymGetLineFromAddr64 (SizeOfStruct check; get_line_from_addr: module_init_pair)
#[win32_derive::dllexport]
pub fn SymGetLineFromAddr64(
    ctx: &mut Context,
    hProcess: u32,
    qwAddr: u64,
    pdwDisplacement: u32,
    Line64: u32,
) -> bool {
    let _ = (qwAddr, pdwDisplacement);
    let size = crate::guest::user_bytes(&ctx.memory, Line64, 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map_or(0, u32::from_le_bytes);
    if size < 24 {
        return false;
    }
    if initialized(hProcess) {
        no_module();
    }
    false
}

/// SymFunctionTableAccess64: NULL (x86 has no function tables, and no module is loaded).
// provenance: wine-informed dlls/dbghelp/module.c SymFunctionTableAccess64
// Wine: dlls/dbghelp/module.c SymFunctionTableAccess64 (no module or no find_runtime_function: NULL)
#[win32_derive::dllexport]
pub fn SymFunctionTableAccess64(_ctx: &mut Context, hProcess: u32, AddrBase: u64) -> u32 {
    let _ = AddrBase;
    if initialized(hProcess) {
        no_module();
    }
    0
}

/// StackWalk64: a machine dbghelp has no CPU for is FALSE with ERROR_INVALID_PARAMETER, as in
/// Wine. Otherwise FALSE, no frame. Microsoft documents that it generally doesn't set the last
/// error, and a FALSE first call is how a caller sees an empty stack (faked: Wine walks the
/// frames through the caller's callbacks).
// provenance: wine-informed dlls/dbghelp/stack.c StackWalk64
// Wine: dlls/dbghelp/stack.c StackWalk64 (cpu_find fails: SetLastError(ERROR_INVALID_PARAMETER)); dlls/dbghelp/dbghelp.c dbghelp_cpus
#[win32_derive::dllexport]
pub fn StackWalk64(
    _ctx: &mut Context,
    MachineType: u32,
    hProcess: u32,
    hThread: u32,
    StackFrame: u32,
    ContextRecord: u32,
    ReadMemoryRoutine: u32,
    FunctionTableAccessRoutine: u32,
    GetModuleBaseRoutine: u32,
    TranslateAddress: u32,
) -> bool {
    let _ = (hProcess, hThread, StackFrame, ContextRecord);
    let _ = (
        ReadMemoryRoutine,
        FunctionTableAccessRoutine,
        GetModuleBaseRoutine,
    );
    let _ = TranslateAddress;
    // Wine's dbghelp_cpus: IMAGE_FILE_MACHINE_I386, AMD64, ARMNT, ARM64 (include/winnt.h).
    if !matches!(MachineType, 0x14c | 0x8664 | 0x1c4 | 0xaa64) {
        crate::kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    crate::faked::faked!(
        "dbghelp",
        "StackWalk64: FALSE, no frames walked (Wine walks the stack through the callbacks)"
    );
    false
}

/// SearchTreeForFile: FALSE, the file isn't found (faked: Wine searches the directory tree).
// provenance: wine-informed dlls/dbghelp/path.c SearchTreeForFile
// Wine: dlls/dbghelp/path.c SearchTreeForFile, SearchTreeForFileW (not found: FALSE)
#[win32_derive::dllexport]
pub fn SearchTreeForFile(
    _ctx: &mut Context,
    RootPath: u32,
    InputPathName: u32,
    OutputPathBuffer: u32,
) -> bool {
    let _ = (RootPath, InputPathName, OutputPathBuffer);
    crate::faked::faked!(
        "dbghelp",
        "SearchTreeForFile: FALSE without searching (Wine searches the directory tree)"
    );
    false
}

/// MiniDumpWriteDump: FALSE, last error HRESULT_FROM_WIN32(ERROR_NOT_SUPPORTED) (Microsoft
/// documents the last error as an HRESULT). Faked: Wine writes the dump.
// provenance: wine-informed dlls/dbghelp/minidump.c MiniDumpWriteDump
// Wine: dlls/dbghelp/minidump.c MiniDumpWriteDump
#[win32_derive::dllexport]
pub fn MiniDumpWriteDump(
    _ctx: &mut Context,
    hProcess: u32,
    ProcessId: u32,
    hFile: u32,
    DumpType: u32,
    ExceptionParam: u32,
    UserStreamParam: u32,
    CallbackParam: u32,
) -> bool {
    let _ = (hProcess, ProcessId, hFile, DumpType);
    let _ = (ExceptionParam, UserStreamParam, CallbackParam);
    crate::faked::faked!(
        "dbghelp",
        "MiniDumpWriteDump: FALSE, HRESULT_FROM_WIN32(ERROR_NOT_SUPPORTED), no dump written (Wine writes one)"
    );
    crate::kernel32::set_last_error(HRESULT_NOT_SUPPORTED);
    false
}

/// ImageNtHeader: validates the DOS ("MZ") and NT ("PE\0\0") headers at `Base` in guest memory
/// and returns the guest address of `IMAGE_NT_HEADERS`, or NULL with `ERROR_BAD_EXE_FORMAT`.
// provenance: wine-informed dlls/ntdll/loader.c RtlImageNtHeader
// Wine: dlls/dbghelp/dbghelp.spec ImageNtHeader -> ntdll.RtlImageNtHeader
#[win32_derive::dllexport]
pub fn ImageNtHeader(ctx: &mut Context, Base: u32) -> u32 {
    let valid_nt = (|| -> Option<u32> {
        let dos = crate::guest::user_bytes(&ctx.memory, Base, 0x40)?;
        if dos.get(..2) != Some(b"MZ".as_slice()) {
            return None;
        }
        let lfanew = dos
            .get(0x3c..0x40)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map(u32::from_le_bytes)?;
        let nt = Base.checked_add(lfanew)?;
        let sig = crate::guest::user_bytes(&ctx.memory, nt, 4)?;
        (sig == b"PE\0\0").then_some(nt)
    })();
    match valid_nt {
        Some(nt) => nt,
        None => {
            crate::kernel32::set_last_error(ERROR_BAD_EXE_FORMAT);
            0
        }
    }
}

#[cfg(test)]
#[path = "dbghelp_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "dbghelp_image_nt_header_tests.rs"]
mod nt_header_tests;

#[cfg(test)]
#[path = "dbghelp_stackwalk_tests.rs"]
mod stackwalk_tests;

#[cfg(test)]
#[path = "dbghelp_search_path_tests.rs"]
mod search_path_tests;
#[cfg(test)]
#[path = "dbghelp/tests_undecorate.rs"]
mod tests_undecorate;
