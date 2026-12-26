//! psapi.dll: no process enumeration.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

#![allow(non_snake_case, unused_variables)]

use runtime::Context;

/// EnumProcesses: the process ids that fit in `cb` bytes and *lpcbNeeded their bytes, TRUE. The
/// only process is this one (Wine lists every process of the system: registered as faked).
/// Issue 1126: it returned FALSE without a last error.
// provenance: wine-informed dlls/kernelbase/debug.c EnumProcesses
// Wine: dlls/kernelbase/debug.c EnumProcesses (K32EnumProcesses; psapi forwards it)
#[win32_derive::dllexport]
pub fn EnumProcesses(ctx: &mut Context, lpidProcess: u32, cb: u32, lpcbNeeded: u32) -> bool {
    crate::faked::faked!(
        "psapi",
        "EnumProcesses: only the program's own process is listed"
    );
    // Wine's order: *lpcbNeeded = 0, then each id and its bytes. A pointer Wine would fault on
    // is FALSE with ERROR_NOACCESS here.
    let fail = |at: u32| {
        crate::guest::bad_pointer("EnumProcesses", at);
        crate::kernel32::set_last_error(998); // ERROR_NOACCESS
        false
    };
    if !crate::guest::write_user(&mut ctx.memory, lpcbNeeded, &0u32.to_le_bytes()) {
        return fail(lpcbNeeded);
    }
    if cb >= 4 {
        let pid = crate::kernel32::GetCurrentProcessId(ctx);
        if !crate::guest::write_user(&mut ctx.memory, lpidProcess, &pid.to_le_bytes()) {
            return fail(lpidProcess);
        }
        if !crate::guest::write_user(&mut ctx.memory, lpcbNeeded, &4u32.to_le_bytes()) {
            return fail(lpcbNeeded);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wine's loop: ids while cb holds a DWORD, *used their bytes, TRUE (cb 0: none, used 0).
    #[test]
    fn enum_processes_lists_this_process() {
        let mut ctx = crate::test_util::context();
        let (ids, used) = (0x2000, 0x2100);
        ctx.memory.write::<u32>(used, 0xdead_beef);
        assert!(EnumProcesses(&mut ctx, ids, 64, used));
        assert_eq!(ctx.memory.read::<u32>(used), 4);
        assert_eq!(
            ctx.memory.read::<u32>(ids),
            crate::kernel32::GetCurrentProcessId(&mut ctx)
        );
        assert!(EnumProcesses(&mut ctx, ids, 3, used));
        assert_eq!(ctx.memory.read::<u32>(used), 0);
        // Wine zeroes *used before the ids; an ids pointer it would fault on is FALSE,
        // ERROR_NOACCESS here, *used still 0.
        ctx.memory.write::<u32>(used, 0xdead_beef);
        crate::kernel32::set_last_error(0);
        assert!(!EnumProcesses(&mut ctx, 0x10, 64, used));
        assert_eq!(crate::kernel32::GetLastError(&mut ctx), 998);
        assert_eq!(ctx.memory.read::<u32>(used), 0);
    }
}

/// GetModuleInformation: kernel32's K32GetModuleInformation (Wine: psapi.spec forwards it).
#[win32_derive::dllexport]
pub fn GetModuleInformation(
    ctx: &mut Context,
    hProcess: u32,
    hModule: u32,
    lpmodinfo: u32,
    cb: u32,
) -> bool {
    crate::kernel32::K32GetModuleInformation(ctx, hProcess, hModule, lpmodinfo, cb)
}

/// GetProcessMemoryInfo: kernel32's K32GetProcessMemoryInfo (Wine: psapi.spec forwards it;
/// dlls/kernelbase/debug.c K32GetProcessMemoryInfo).
#[win32_derive::dllexport]
pub fn GetProcessMemoryInfo(ctx: &mut Context, Process: u32, ppsmemCounters: u32, cb: u32) -> bool {
    crate::kernel32::K32GetProcessMemoryInfo(ctx, Process, ppsmemCounters, cb)
}

/// EnumProcessModules: kernel32's K32EnumProcessModules.
// Wine: dlls/psapi/psapi.spec EnumProcessModules -> dlls/kernelbase/debug.c K32EnumProcessModules
#[win32_derive::dllexport]
pub fn EnumProcessModules(
    ctx: &mut Context,
    hProcess: u32,
    lphModule: u32,
    cb: u32,
    lpcbNeeded: u32,
) -> bool {
    crate::kernel32::K32EnumProcessModules(ctx, hProcess, lphModule, cb, lpcbNeeded)
}

/// EmptyWorkingSet: kernel32's K32EmptyWorkingSet.
// Wine: dlls/psapi/psapi.spec EmptyWorkingSet -> dlls/kernelbase/debug.c K32EmptyWorkingSet
#[win32_derive::dllexport]
pub fn EmptyWorkingSet(ctx: &mut Context, hProcess: u32) -> bool {
    crate::kernel32::K32EmptyWorkingSet(ctx, hProcess)
}

/// GetMappedFileNameA: kernel32's K32GetMappedFileNameA.
// Wine: dlls/psapi/psapi.spec GetMappedFileNameA -> dlls/kernelbase/debug.c K32GetMappedFileNameA
#[win32_derive::dllexport]
pub fn GetMappedFileNameA(
    ctx: &mut Context,
    hProcess: u32,
    lpv: u32,
    lpFilename: u32,
    nSize: u32,
) -> u32 {
    crate::kernel32::K32GetMappedFileNameA(ctx, hProcess, lpv, lpFilename, nSize)
}

/// GetMappedFileNameW: kernel32's K32GetMappedFileNameW.
// Wine: dlls/psapi/psapi.spec GetMappedFileNameW -> dlls/kernelbase/debug.c K32GetMappedFileNameW
#[win32_derive::dllexport]
pub fn GetMappedFileNameW(
    ctx: &mut Context,
    hProcess: u32,
    lpv: u32,
    lpFilename: u32,
    nSize: u32,
) -> u32 {
    crate::kernel32::K32GetMappedFileNameW(ctx, hProcess, lpv, lpFilename, nSize)
}

/// GetModuleFileNameExA: kernel32's K32GetModuleFileNameExA.
// Wine: dlls/psapi/psapi.spec GetModuleFileNameExA -> dlls/kernelbase/debug.c K32GetModuleFileNameExA
#[win32_derive::dllexport]
pub fn GetModuleFileNameExA(
    ctx: &mut Context,
    hProcess: u32,
    hModule: u32,
    lpFilename: u32,
    nSize: u32,
) -> u32 {
    crate::kernel32::K32GetModuleFileNameExA(ctx, hProcess, hModule, lpFilename, nSize)
}

/// GetModuleFileNameExW: kernel32's K32GetModuleFileNameExW.
// Wine: dlls/psapi/psapi.spec GetModuleFileNameExW -> dlls/kernelbase/debug.c K32GetModuleFileNameExW
#[win32_derive::dllexport]
pub fn GetModuleFileNameExW(
    ctx: &mut Context,
    hProcess: u32,
    hModule: u32,
    lpFilename: u32,
    nSize: u32,
) -> u32 {
    crate::kernel32::K32GetModuleFileNameExW(ctx, hProcess, hModule, lpFilename, nSize)
}

/// QueryWorkingSet: kernel32's K32QueryWorkingSet.
// Wine: dlls/psapi/psapi.spec QueryWorkingSet -> dlls/kernelbase/debug.c K32QueryWorkingSet
#[win32_derive::dllexport]
pub fn QueryWorkingSet(ctx: &mut Context, hProcess: u32, pv: u32, cb: u32) -> bool {
    crate::kernel32::K32QueryWorkingSet(ctx, hProcess, pv, cb)
}
