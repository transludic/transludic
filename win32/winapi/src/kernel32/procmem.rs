//! K32GetProcessMemoryInfo (psapi's GetProcessMemoryInfo): the process's memory counters.
// provenance: wine-informed dlls/kernelbase/debug.c K32GetProcessMemoryInfo; expected values
// dlls/psapi/tests/psapi_main.c test_GetProcessMemoryInfo

#![allow(non_snake_case)]

use runtime::Context;

/// sizeof(PROCESS_MEMORY_COUNTERS) for a 32-bit program: cb, PageFaultCount, then eight SIZE_Ts.
pub const PROCESS_MEMORY_COUNTERS_SIZE: u32 = 40;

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
    if cb < PROCESS_MEMORY_COUNTERS_SIZE {
        super::set_last_error(122); // ERROR_INSUFFICIENT_BUFFER
        return false;
    }
    if Process != super::process::CURRENT_PROCESS_HANDLE {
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
    let vals = [
        PROCESS_MEMORY_COUNTERS_SIZE,
        0,
        size,
        size,
        0,
        0,
        0,
        0,
        size,
        size,
    ];
    let out: Vec<u8> = vals.iter().flat_map(|v| v.to_le_bytes()).collect();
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
}
