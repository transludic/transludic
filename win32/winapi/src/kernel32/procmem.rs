//! K32GetProcessMemoryInfo (psapi's GetProcessMemoryInfo): the process's memory counters.
// provenance: wine-informed dlls/kernelbase/debug.c K32GetProcessMemoryInfo; expected values
// dlls/psapi/tests/psapi_main.c test_GetProcessMemoryInfo

#![allow(non_snake_case)]

use runtime::Context;

/// sizeof(PROCESS_MEMORY_COUNTERS) for a 32-bit program: cb, PageFaultCount, then eight SIZE_Ts.
pub const PROCESS_MEMORY_COUNTERS_SIZE: u32 = 40;
/// The same for a 64-bit program: the SIZE_Ts are 8 bytes, from offset 8 (mingw's psapi.h
/// declaration).
pub const PROCESS_MEMORY_COUNTERS_SIZE64: u32 = 72;

/// K32GetProcessMemoryInfo. Wine: dlls/kernelbase/debug.c K32GetProcessMemoryInfo: a `cb`
/// under sizeof(PROCESS_MEMORY_COUNTERS) is ERROR_INSUFFICIENT_BUFFER before the handle is
/// looked at; then NtQueryInformationProcess(ProcessVmCounters), where a handle that isn't a
/// process (NULL included) is ERROR_INVALID_HANDLE (psapi_main.c 726-743). The counters are
/// the guest memory's size, as GlobalMemoryStatus's "used" memory (vista.rs memory_status):
/// counted as faked.
#[win32_derive::dllexport]
pub fn K32GetProcessMemoryInfo(
    ctx: &mut Context,
    Process: u32,
    ppsmemCounters: u32,
    cb: u32,
) -> bool {
    let long = ctx.cpu.long_mode();
    let counters = if long {
        PROCESS_MEMORY_COUNTERS_SIZE64
    } else {
        PROCESS_MEMORY_COUNTERS_SIZE
    };
    if cb < counters {
        super::set_last_error(122); // ERROR_INSUFFICIENT_BUFFER
        return false;
    }
    if !super::selfproc::is_current(Process) {
        if super::child::child_of(Process, false).is_some() {
            crate::faked::faked!(
                "kernel32",
                "GetProcessMemoryInfo of a child process: ERROR_ACCESS_DENIED (its counters aren't kept)"
            );
            super::set_last_error(5); // ERROR_ACCESS_DENIED
        } else {
            super::set_last_error(6); // ERROR_INVALID_HANDLE
        }
        return false;
    }
    crate::faked::faked!(
        "kernel32",
        "GetProcessMemoryInfo: working set and page-file usage are the guest memory's size; no page faults or pool usage"
    );
    let size = runtime::guest_size() as u32;
    // cb, PageFaultCount, PeakWorkingSetSize, WorkingSetSize, QuotaPeakPagedPoolUsage,
    // QuotaPagedPoolUsage, QuotaPeakNonPagedPoolUsage, QuotaNonPagedPoolUsage, PagefileUsage,
    // PeakPagefileUsage.
    let vals = [size, size, 0, 0, 0, 0, size, size];
    let mut out: Vec<u8> = [counters, 0].iter().flat_map(|v| v.to_le_bytes()).collect();
    for v in vals {
        out.extend_from_slice(&v.to_le_bytes());
        if long {
            out.extend_from_slice(&[0u8; 4]); // a SIZE_T's upper half
        }
    }
    match crate::guest::user_bytes_mut(&mut ctx.memory, ppsmemCounters, out.len()) {
        Some(buf) => buf.iter_mut().zip(out).for_each(|(d, s)| *d = s),
        None => {
            // Wine: the copy into the caller's structure faults (STATUS_ACCESS_VIOLATION).
            crate::guest::bad_pointer("GetProcessMemoryInfo", ppsmemCounters);
            return false;
        }
    }
    true
}

/// Validate a process handle for PSAPI queries: must refer to the current process with all
/// required `access` bits. Sets the Win32 last error and returns false on failure.
fn check_process_access(hProcess: u32, req_access: u32, op: &'static str) -> bool {
    const ERROR_ACCESS_DENIED: u32 = 5;
    const ERROR_INVALID_HANDLE: u32 = 6;
    if !super::selfproc::is_current(hProcess) {
        if super::child::child_of(hProcess, false).is_some() {
            crate::faked::faked!(
                "kernel32",
                "PSAPI query on a child process: ERROR_ACCESS_DENIED"
            );
            let _ = op;
            super::set_last_error(ERROR_ACCESS_DENIED);
        } else {
            super::set_last_error(ERROR_INVALID_HANDLE);
        }
        return false;
    }
    if req_access != 0
        && let Some(granted) = super::selfproc::granted(hProcess)
        && (granted & req_access) != req_access
    {
        super::set_last_error(ERROR_ACCESS_DENIED);
        return false;
    }
    true
}

/// Convert a Windows or host file path into an NT device path (matching `dosdev.rs`'s
/// `\Device\HarddiskVolume1` / `\Device\CdRom0` mapping).
fn to_nt_device_path(path: &str) -> String {
    if path.starts_with("\\Device\\") {
        return path.to_string();
    }
    let normalized = path.replace('/', "\\");
    let bytes = normalized.as_bytes();
    if let Some(&first) = bytes.first()
        && first.is_ascii_alphabetic()
        && bytes.get(1) == Some(&b':')
    {
        let drive = first.to_ascii_uppercase();
        let dev = if super::file::cdrom().is_some_and(|cd| cd.letter == drive && drive != b'C') {
            "\\Device\\CdRom0"
        } else {
            "\\Device\\HarddiskVolume1"
        };
        let rest = normalized.get(2..).unwrap_or("");
        if rest.starts_with('\\') {
            format!("{dev}{rest}")
        } else {
            format!("{dev}\\{rest}")
        }
    } else if normalized.starts_with('\\') {
        format!("\\Device\\HarddiskVolume1{normalized}")
    } else {
        format!("\\Device\\HarddiskVolume1\\{normalized}")
    }
}

/// K32EnumProcessModules (psapi's EnumProcessModules): lists the HMODULE bases of every loaded
/// module in the current process.
// provenance: wine-informed dlls/kernelbase/debug.c EnumProcessModules EnumProcessModulesEx
// Wine: dlls/kernelbase/debug.c EnumProcessModules, EnumProcessModulesEx
#[win32_derive::dllexport]
pub fn K32EnumProcessModules(
    ctx: &mut Context,
    hProcess: u32,
    lphModule: u32,
    cb: u32,
    lpcbNeeded: u32,
) -> bool {
    const ERROR_NOACCESS: u32 = 998;
    let req = super::selfproc::PROCESS_QUERY_INFORMATION | super::selfproc::PROCESS_VM_READ;
    if !check_process_access(hProcess, req, "EnumProcessModules") {
        return false;
    }
    if cb != 0 && lphModule == 0 {
        super::set_last_error(ERROR_NOACCESS);
        return false;
    }
    let modules = super::dll::module_list(ctx);
    let size = crate::guest::ptr_size(ctx); // sizeof(HMODULE)
    let total_bytes = (modules.len() as u32).saturating_mul(size);
    let cap = cb.checked_div(size).unwrap_or(0) as usize;
    let count = modules.len().min(cap);
    for (i, &(base, _, _)) in modules.iter().take(count).enumerate() {
        let dst = lphModule.wrapping_add((i as u32).wrapping_mul(size));
        if !crate::guest::write_ptr(ctx, dst, u64::from(base)) {
            crate::guest::bad_pointer("EnumProcessModules", dst);
            super::set_last_error(ERROR_NOACCESS);
            return false;
        }
    }
    if lpcbNeeded == 0
        || !crate::guest::write_user(&mut ctx.memory, lpcbNeeded, &total_bytes.to_le_bytes())
    {
        if lpcbNeeded != 0 {
            crate::guest::bad_pointer("EnumProcessModules", lpcbNeeded);
        }
        super::set_last_error(ERROR_NOACCESS);
        return false;
    }
    true
}

/// K32EmptyWorkingSet (psapi's EmptyWorkingSet): forwards to SetProcessWorkingSetSize(-1, -1)
/// after validating the process handle and PROCESS_SET_QUOTA access.
// provenance: wine-informed dlls/kernelbase/debug.c EmptyWorkingSet
// Wine: dlls/kernelbase/debug.c EmptyWorkingSet (SetProcessWorkingSetSizeEx(-1, -1, 0))
#[win32_derive::dllexport]
pub fn K32EmptyWorkingSet(ctx: &mut Context, hProcess: u32) -> bool {
    let req = super::selfproc::PROCESS_QUERY_INFORMATION | super::selfproc::PROCESS_SET_QUOTA;
    if !check_process_access(hProcess, req, "EmptyWorkingSet") {
        return false;
    }
    super::legacy::SetProcessWorkingSetSize(ctx, hProcess, u32::MAX, u32::MAX)
}

/// K32GetModuleFileNameExA (psapi's GetModuleFileNameExA).
// provenance: wine-informed dlls/kernelbase/debug.c GetModuleFileNameExA
// Wine: dlls/kernelbase/debug.c GetModuleFileNameExA
#[win32_derive::dllexport]
pub fn K32GetModuleFileNameExA(
    ctx: &mut Context,
    hProcess: u32,
    hModule: u32,
    lpFilename: u32,
    nSize: u32,
) -> u32 {
    const ERROR_INVALID_PARAMETER: u32 = 87;
    if lpFilename == 0 || nSize == 0 {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    if hProcess == super::selfproc::PSEUDO {
        return super::dll::GetModuleFileNameA(ctx, hModule, crate::Ptr::new(lpFilename), nSize);
    }
    let req = super::selfproc::PROCESS_QUERY_INFORMATION | super::selfproc::PROCESS_VM_READ;
    if !check_process_access(hProcess, req, "GetModuleFileNameExA") {
        return 0;
    }
    let Some(path) = super::dll::module_path(hModule) else {
        super::set_last_error(6); // ERROR_INVALID_HANDLE
        return 0;
    };
    let bytes = path.as_bytes();
    let max_copy = (nSize as usize).saturating_sub(1);
    let n = bytes.len().min(max_copy);
    let mut out = Vec::with_capacity(n.saturating_add(1));
    if let Some(slice) = bytes.get(..n) {
        out.extend_from_slice(slice);
    }
    out.push(0);
    if !crate::guest::write_user(&mut ctx.memory, lpFilename, &out) {
        crate::guest::bad_pointer("GetModuleFileNameExA", lpFilename);
        super::set_last_error(998); // ERROR_NOACCESS
        return 0;
    }
    if bytes.len() >= nSize as usize {
        nSize
    } else {
        n as u32
    }
}

/// K32GetModuleFileNameExW (psapi's GetModuleFileNameExW).
// provenance: wine-informed dlls/kernelbase/debug.c GetModuleFileNameExW
// Wine: dlls/kernelbase/debug.c GetModuleFileNameExW
#[win32_derive::dllexport]
pub fn K32GetModuleFileNameExW(
    ctx: &mut Context,
    hProcess: u32,
    hModule: u32,
    lpFilename: u32,
    nSize: u32,
) -> u32 {
    const ERROR_INVALID_PARAMETER: u32 = 87;
    if nSize == 0 {
        return 0;
    }
    if lpFilename == 0 {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let req = super::selfproc::PROCESS_QUERY_INFORMATION | super::selfproc::PROCESS_VM_READ;
    if !check_process_access(hProcess, req, "GetModuleFileNameExW") {
        return 0;
    }
    let Some(path) = super::dll::module_path(hModule) else {
        super::set_last_error(6); // ERROR_INVALID_HANDLE
        return 0;
    };
    let units: Vec<u16> = path.encode_utf16().collect();
    let max_copy = (nSize as usize).saturating_sub(1);
    let n = units.len().min(max_copy);
    let mut out = Vec::with_capacity(n.saturating_add(1).saturating_mul(2));
    if let Some(slice) = units.get(..n) {
        for &u in slice {
            out.extend_from_slice(&u.to_le_bytes());
        }
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    if !crate::guest::write_user(&mut ctx.memory, lpFilename, &out) {
        crate::guest::bad_pointer("GetModuleFileNameExW", lpFilename);
        super::set_last_error(998); // ERROR_NOACCESS
        return 0;
    }
    if units.len() >= nSize as usize {
        nSize
    } else {
        n as u32
    }
}

/// Resolve an address in the current process to the NT device path of its mapped file or module
/// image, returning an error code (ERROR_FILE_INVALID for paging-file mappings, ERROR_UNEXP_NET_ERR
/// for unmapped/non-file addresses) if none applies.
fn resolve_mapped_file_nt_path(ctx: &Context, lpv: u32) -> Result<String, u32> {
    const ERROR_UNEXP_NET_ERR: u32 = 59;
    const ERROR_FILE_INVALID: u32 = 1006;
    if let Some(path) = super::vista::mapped_view_path(lpv) {
        return Ok(to_nt_device_path(&path));
    }
    if super::vista::is_shared_view(lpv) {
        return Err(ERROR_FILE_INVALID);
    }
    for (base, size, path) in super::dll::module_list(ctx) {
        let span = size.max(1);
        if lpv >= base && lpv.wrapping_sub(base) < span {
            return Ok(to_nt_device_path(&path));
        }
    }
    Err(ERROR_UNEXP_NET_ERR)
}

/// K32GetMappedFileNameA (psapi's GetMappedFileNameA).
// provenance: wine-informed dlls/kernelbase/debug.c GetMappedFileNameA
// Wine: dlls/kernelbase/debug.c GetMappedFileNameA
#[win32_derive::dllexport]
pub fn K32GetMappedFileNameA(
    ctx: &mut Context,
    hProcess: u32,
    lpv: u32,
    lpFilename: u32,
    nSize: u32,
) -> u32 {
    const ERROR_INVALID_PARAMETER: u32 = 87;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    if nSize != 0 && lpFilename == 0 {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    if !check_process_access(
        hProcess,
        super::selfproc::PROCESS_QUERY_INFORMATION,
        "GetMappedFileNameA",
    ) {
        return 0;
    }
    let path = match resolve_mapped_file_nt_path(ctx, lpv) {
        Ok(p) => p,
        Err(err) => {
            super::set_last_error(err);
            return 0;
        }
    };
    if nSize == 0 {
        super::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return 0;
    }
    let bytes = path.as_bytes();
    let max_copy = (nSize as usize).saturating_sub(1);
    let n = bytes.len().min(max_copy);
    let mut out = Vec::with_capacity(n.saturating_add(1));
    if let Some(slice) = bytes.get(..n) {
        out.extend_from_slice(slice);
    }
    out.push(0);
    if !crate::guest::write_user(&mut ctx.memory, lpFilename, &out) {
        crate::guest::bad_pointer("GetMappedFileNameA", lpFilename);
        super::set_last_error(998); // ERROR_NOACCESS
        return 0;
    }
    if bytes.len() >= nSize as usize {
        super::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        nSize
    } else {
        n as u32
    }
}

/// K32GetMappedFileNameW (psapi's GetMappedFileNameW).
// provenance: wine-informed dlls/kernelbase/debug.c GetMappedFileNameW
// Wine: dlls/kernelbase/debug.c GetMappedFileNameW
#[win32_derive::dllexport]
pub fn K32GetMappedFileNameW(
    ctx: &mut Context,
    hProcess: u32,
    lpv: u32,
    lpFilename: u32,
    nSize: u32,
) -> u32 {
    const ERROR_INVALID_PARAMETER: u32 = 87;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    if nSize != 0 && lpFilename == 0 {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    if !check_process_access(
        hProcess,
        super::selfproc::PROCESS_QUERY_INFORMATION,
        "GetMappedFileNameW",
    ) {
        return 0;
    }
    let path = match resolve_mapped_file_nt_path(ctx, lpv) {
        Ok(p) => p,
        Err(err) => {
            super::set_last_error(err);
            return 0;
        }
    };
    if nSize == 0 {
        super::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return 0;
    }
    let units: Vec<u16> = path.encode_utf16().collect();
    let max_copy = (nSize as usize).saturating_sub(1);
    let n = units.len().min(max_copy);
    let mut out = Vec::with_capacity(n.saturating_add(1).saturating_mul(2));
    if let Some(slice) = units.get(..n) {
        for &u in slice {
            out.extend_from_slice(&u.to_le_bytes());
        }
    }
    out.extend_from_slice(&0u16.to_le_bytes());
    if !crate::guest::write_user(&mut ctx.memory, lpFilename, &out) {
        crate::guest::bad_pointer("GetMappedFileNameW", lpFilename);
        super::set_last_error(998); // ERROR_NOACCESS
        return 0;
    }
    if units.len() >= nSize as usize {
        super::set_last_error(ERROR_INSUFFICIENT_BUFFER);
    }
    units.len() as u32
}

/// K32QueryWorkingSet (psapi's QueryWorkingSet): writes a PSAPI_WORKING_SET_INFORMATION header
/// with 0 entries after validating the process handle and buffer size.
// provenance: wine-informed dlls/kernelbase/debug.c QueryWorkingSet
// Wine: dlls/kernelbase/debug.c QueryWorkingSet (NtQueryVirtualMemory MemoryWorkingSetInformation)
#[win32_derive::dllexport]
pub fn K32QueryWorkingSet(ctx: &mut Context, hProcess: u32, pv: u32, cb: u32) -> bool {
    const ERROR_BAD_LENGTH: u32 = 24;
    const ERROR_NOACCESS: u32 = 998;
    if !check_process_access(
        hProcess,
        super::selfproc::PROCESS_QUERY_INFORMATION,
        "QueryWorkingSet",
    ) {
        return false;
    }
    if cb < 4 {
        super::set_last_error(ERROR_BAD_LENGTH);
        return false;
    }
    crate::faked::faked!(
        "kernel32",
        "QueryWorkingSet: working set page entries are not tracked (reports 0 entries)"
    );
    if !crate::guest::write_user(&mut ctx.memory, pv, &0u32.to_le_bytes()) {
        crate::guest::bad_pointer("QueryWorkingSet", pv);
        super::set_last_error(ERROR_NOACCESS);
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{context, in_own_process};

    // Ported from Wine's dlls/psapi/tests/psapi_main.c test_GetProcessMemoryInfo (726-743).
    #[test]
    fn get_process_memory_info_follows_wine() {
        in_own_process(
            concat!(module_path!(), "::get_process_memory_info_follows_wine"),
            || {
                let mut ctx = context();
                super::super::init_state(0x40_0000, 0..0);
                let me = super::super::process::CURRENT_PROCESS_HANDLE;
                super::super::set_last_error(0xdead_beef);
                assert!(!K32GetProcessMemoryInfo(&mut ctx, 0, 0x9000, 40));
                assert_eq!(super::super::GetLastError(&mut ctx), 6);
                super::super::set_last_error(0xdead_beef);
                assert!(!K32GetProcessMemoryInfo(&mut ctx, me, 0x9000, 39));
                assert_eq!(super::super::GetLastError(&mut ctx), 122);
                assert!(crate::psapi::GetProcessMemoryInfo(&mut ctx, me, 0x9000, 40));
                assert_eq!(ctx.memory.read::<u32>(0x9000), 40); // cb
                // WorkingSetSize is at most PeakWorkingSetSize, and nonzero.
                let peak = ctx.memory.read::<u32>(0x9008);
                let ws = ctx.memory.read::<u32>(0x900c);
                assert!(ws != 0 && ws <= peak);
            },
        );
    }

    #[test]
    fn enum_process_modules_and_module_file_name_ex() {
        in_own_process(
            concat!(
                module_path!(),
                "::enum_process_modules_and_module_file_name_ex"
            ),
            || {
                let mut ctx = context();
                super::super::init_state(0x40_0000, 0..0);
                super::super::lock().dlls.register_module("kernel32");
                let me = super::super::process::CURRENT_PROCESS_HANDLE;
                let k32_name = 0x3000;
                crate::guest::write_bytes(&mut ctx.memory, k32_name, b"kernel32.dll\0");
                let h_k32 = super::super::GetModuleHandleA(&mut ctx, crate::Ptr::new(k32_name));
                assert_ne!(h_k32, 0);

                // Invalid handle fails with ERROR_INVALID_HANDLE.
                super::super::set_last_error(0);
                assert!(!crate::psapi::EnumProcessModules(
                    &mut ctx, 0, 0x4000, 64, 0x4100
                ));
                assert_eq!(super::super::GetLastError(&mut ctx), 6);

                // NULL lphModule with nonzero cb -> ERROR_NOACCESS.
                assert!(!crate::psapi::EnumProcessModules(
                    &mut ctx, me, 0, 4, 0x4100
                ));
                assert_eq!(super::super::GetLastError(&mut ctx), 998);

                // NULL lphModule with cb=0 succeeds and reports needed bytes.
                assert!(crate::psapi::EnumProcessModules(&mut ctx, me, 0, 0, 0x4100));
                let needed = ctx.memory.read::<u32>(0x4100);
                assert!(needed >= 4 && needed % 4 == 0);

                // Enumerate into buffer and find h_k32.
                assert!(crate::psapi::EnumProcessModules(
                    &mut ctx, me, 0x4200, 64, 0x4100
                ));
                let count = (needed / 4).min(16);
                let mods: Vec<u32> = (0..count)
                    .map(|i| ctx.memory.read::<u32>(0x4200 + i * 4))
                    .collect();
                assert!(mods.contains(&h_k32), "mods={mods:#x?} missing {h_k32:#x}");

                // GetModuleFileNameExA / W for h_k32.
                let n_a = crate::psapi::GetModuleFileNameExA(&mut ctx, me, h_k32, 0x5000, 260);
                assert!(n_a > 0);
                let s_a = ctx.memory.read_str(0x5000);
                assert!(
                    s_a.to_ascii_lowercase().ends_with("kernel32.dll"),
                    "got {s_a}"
                );

                let n_w = crate::psapi::GetModuleFileNameExW(&mut ctx, me, h_k32, 0x5400, 260);
                assert_eq!(n_w, n_a);
                let mut w_chars = Vec::new();
                for i in 0..n_w {
                    w_chars.push(ctx.memory.read::<u16>(0x5400 + i * 2));
                }
                assert_eq!(String::from_utf16_lossy(&w_chars), s_a);
                assert_eq!(ctx.memory.read::<u16>(0x5400 + n_w * 2), 0);

                // Truncation returns buffer size and NUL-terminates.
                let trunc_w = crate::psapi::GetModuleFileNameExW(&mut ctx, me, h_k32, 0x5800, 4);
                assert_eq!(trunc_w, 4);
                assert_eq!(ctx.memory.read::<u16>(0x5800 + 6), 0);

                // Bad process handle fails with ERROR_INVALID_HANDLE.
                super::super::set_last_error(0);
                assert_eq!(
                    crate::psapi::GetModuleFileNameExW(&mut ctx, 0xdead, h_k32, 0x5400, 260),
                    0
                );
                assert_eq!(super::super::GetLastError(&mut ctx), 6);
            },
        );
    }

    #[test]
    fn empty_and_query_working_set_and_mapped_file_name() {
        in_own_process(
            concat!(
                module_path!(),
                "::empty_and_query_working_set_and_mapped_file_name"
            ),
            || {
                let mut ctx = crate::test_util::context_with(0x40_0000);
                super::super::init_state(0x40_0000, 0..0);
                {
                    let mut m = super::super::mappings();
                    m.set_limit(0x40_0000);
                    assert!(m.reserve_at("null".into(), 0, 0x10000));
                }
                let me = super::super::process::CURRENT_PROCESS_HANDLE;

                // EmptyWorkingSet: invalid handle fails, current process succeeds.
                assert!(!crate::psapi::EmptyWorkingSet(&mut ctx, 0));
                assert_eq!(super::super::GetLastError(&mut ctx), 6);
                assert!(crate::psapi::EmptyWorkingSet(&mut ctx, me));

                // QueryWorkingSet: cb < 4 -> ERROR_BAD_LENGTH (24), cb >= 4 -> 0 entries.
                assert!(!crate::psapi::QueryWorkingSet(&mut ctx, 0, 0x9000, 16));
                assert_eq!(super::super::GetLastError(&mut ctx), 6);
                assert!(!crate::psapi::QueryWorkingSet(&mut ctx, me, 0x9000, 3));
                assert_eq!(super::super::GetLastError(&mut ctx), 24);
                ctx.memory.write::<u32>(0x9000, 0xdead_beef);
                assert!(crate::psapi::QueryWorkingSet(&mut ctx, me, 0x9000, 16));
                assert_eq!(ctx.memory.read::<u32>(0x9000), 0);

                // Paging-file mapping -> GetMappedFileName fails with ERROR_FILE_INVALID (1006).
                let h_shm = super::super::CreateFileMappingA(
                    &mut ctx,
                    crate::HANDLE::from_raw(0xffff_ffff),
                    0,
                    0x04, // PAGE_READWRITE
                    0,
                    0x1000,
                    0,
                );
                assert_ne!(h_shm.to_raw(), 0);
                let shm_view = super::super::MapViewOfFile(&mut ctx, h_shm, 0x04, 0, 0, 0);
                assert_ne!(shm_view, 0);
                assert_eq!(
                    crate::psapi::GetMappedFileNameA(&mut ctx, me, shm_view, 0x9100, 260),
                    0
                );
                assert_eq!(super::super::GetLastError(&mut ctx), 1006);
                assert!(super::super::UnmapViewOfFile(&mut ctx, shm_view));
                super::super::CloseHandle(&mut ctx, h_shm);

                // File-backed mapping -> returns \Device\HarddiskVolume1\... path.
                let dir = super::super::test_tmpdir::fresh_dir("psapi_map");
                let file_path = dir.join("mapped_test.bin");
                std::fs::write(&file_path, [0x42u8; 4096]).unwrap();
                crate::guest::write_bytes(&mut ctx.memory, 0x9200, b"mapped_test.bin\0");
                let h_file = super::super::CreateFileA(
                    &mut ctx,
                    crate::Ptr::new(0x9200),
                    0x8000_0000, // GENERIC_READ
                    1,
                    crate::Ptr::new(0),
                    crate::FromABIParam::from_abi(3), // OPEN_EXISTING
                    0,
                    0,
                );
                assert_ne!(h_file.to_raw(), 0xffff_ffff);
                let h_map = super::super::CreateFileMappingA(&mut ctx, h_file, 0, 0x02, 0, 0, 0);
                assert_ne!(h_map.to_raw(), 0);
                let view = super::super::MapViewOfFile(&mut ctx, h_map, 0x04, 0, 0, 0);
                assert_ne!(view, 0);

                // Null buffer with nonzero size -> ERROR_INVALID_PARAMETER (87).
                assert_eq!(
                    crate::psapi::GetMappedFileNameA(&mut ctx, me, view, 0, 260),
                    0
                );
                assert_eq!(super::super::GetLastError(&mut ctx), 87);

                // Valid query inside mapped view.
                let len_a =
                    crate::psapi::GetMappedFileNameA(&mut ctx, me, view + 0x100, 0x9400, 260);
                assert!(len_a > 0);
                let got_a = ctx.memory.read_str(0x9400);
                assert!(
                    got_a.starts_with("\\Device\\HarddiskVolume1\\")
                        && got_a.ends_with("mapped_test.bin"),
                    "got {got_a}"
                );

                let len_w =
                    crate::psapi::GetMappedFileNameW(&mut ctx, me, view + 0x100, 0x9600, 260);
                assert_eq!(len_w, len_a);
                let w_got: String = String::from_utf16_lossy(
                    &(0..len_w)
                        .map(|i| ctx.memory.read::<u16>(0x9600 + i * 2))
                        .collect::<Vec<_>>(),
                );
                assert_eq!(w_got, got_a);

                // Unmapped address -> ERROR_UNEXP_NET_ERR (59).
                assert_eq!(
                    crate::psapi::GetMappedFileNameA(&mut ctx, me, 0x1234, 0x9400, 260),
                    0
                );
                assert_eq!(super::super::GetLastError(&mut ctx), 59);

                assert!(super::super::UnmapViewOfFile(&mut ctx, view));
                super::super::CloseHandle(&mut ctx, h_map);
                super::super::CloseHandle(&mut ctx, h_file);
            },
        );
    }
}
