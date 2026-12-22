// provenance-file: wine-informed dlls/kernelbase/process.c; dlls/kernel32/process.c
//! Terminal Services session ids: the PEB's SessionId (PEB+0x1d4 in a 32-bit PEB), the session
//! a process runs in. Every process here is in session 1, the interactive session (Wine's
//! server: server/process.h default_session_id = 1; Windows from Vista on, whose services run
//! alone in session 0). init_process writes it into the PEB (seed_peb); WTSGetActiveConsoleSessionId
//! and ProcessIdToSessionId read it there, as Wine's do.

use runtime::Context;

/// The session every process here runs in. Wine: server/process.h default_session_id.
pub const SESSION_ID: u32 = 1;

/// PEB->SessionId in a 32-bit PEB. Wine: include/winternl.h PEB32 (SessionId /* 01d4 */).
pub(super) const PEB_SESSION_ID: u32 = 0x1d4;

/// The PEB fields a process starts with besides its image's (32-bit PEB offset, value), shared by
/// this process's PEB (init_process, `seed_peb`) and a suspended child's (child_image.rs), so
/// the two agree (kernel32 tests process.c 4109-4123 compare a child's to the parent's own):
/// the session id, and the critical section timeout and heap sizes Wine reads from the
/// registry's Session Manager key, at their defaults (no such values are faked into it).
// Wine: dlls/ntdll/unix/env.c init_peb (CriticalSectionTimeout: 30 days in 100 ns units,
// negative = relative; HeapSegmentReserve 0x100000, HeapSegmentCommit 0x10000,
// HeapDeCommitTotalFreeThreshold 0x10000, HeapDeCommitFreeBlockThreshold 0x1000);
// offsets: include/winternl.h PEB32
pub(super) fn peb_seed() -> [(u32, Vec<u8>); 6] {
    let timeout = (30i64 * 24 * 60 * 60) * -10_000_000;
    [
        (PEB_SESSION_ID, SESSION_ID.to_le_bytes().to_vec()),
        (0x70, timeout.to_le_bytes().to_vec()), // CriticalSectionTimeout
        (0x78, 0x10_0000u32.to_le_bytes().to_vec()), // HeapSegmentReserve
        (0x7c, 0x1_0000u32.to_le_bytes().to_vec()), // HeapSegmentCommit
        (0x80, 0x1_0000u32.to_le_bytes().to_vec()), // HeapDeCommitTotalFreeThreshold
        (0x84, 0x1000u32.to_le_bytes().to_vec()), // HeapDeCommitFreeBlockThreshold
    ]
}

/// Write `peb_seed` into the PEB at `peb` (init_process; the PEB is mapped PEB_SIZE long).
pub(super) fn seed_peb(mem: &mut runtime::Memory, peb: u32) {
    for (off, bytes) in peb_seed() {
        let at = peb.checked_add(off);
        if !at.is_some_and(|at| crate::guest::write_bytes(mem, at, &bytes)) {
            log::error!("init_process: PEB {peb:#x} has no field at +{off:#x}");
        }
    }
}

/// NtCurrentTeb()->Peb->SessionId: the 32-bit TEB's PEB (TEB+0x30) when this thread has one,
/// else SESSION_ID (a 64-bit thread's PEB here doesn't reach the x64 field at +0x2c0; the value
/// is the same).
pub(crate) fn current_session_id(ctx: &Context) -> u32 {
    let fs = ctx.cpu.regs.fs_base;
    if fs == 0 || ctx.cpu.long_mode() {
        return SESSION_ID;
    }
    let peb = ctx.memory.read::<u32>(fs.wrapping_add(0x30));
    match peb.checked_add(PEB_SESSION_ID) {
        Some(at) if peb != 0 => match crate::guest::bytes(&ctx.memory, at, 4) {
            Some(b) => b
                .get(..4)
                .and_then(|b| <[u8; 4]>::try_from(b).ok())
                .map_or(SESSION_ID, u32::from_le_bytes),
            None => SESSION_ID,
        },
        _ => SESSION_ID,
    }
}

// provenance: wine-informed dlls/kernel32/process.c WTSGetActiveConsoleSessionId
/// WTSGetActiveConsoleSessionId: the session attached to the console, here the process's own
/// (Wine's: "Return current session id", Peb->SessionId).
// Wine: dlls/kernel32/process.c WTSGetActiveConsoleSessionId
#[win32_derive::dllexport]
pub fn WTSGetActiveConsoleSessionId(ctx: &mut Context) -> u32 {
    current_session_id(ctx)
}

// provenance: wine-informed dlls/kernelbase/process.c ProcessIdToSessionId
/// ProcessIdToSessionId: the current process's id is answered from its PEB; another id is
/// opened (OpenProcess PROCESS_QUERY_LIMITED_INFORMATION) and asked for its
/// ProcessSessionInformation, so a process that can't be opened fails with OpenProcess's error.
// Wine: dlls/kernelbase/process.c ProcessIdToSessionId
#[win32_derive::dllexport]
pub fn ProcessIdToSessionId(ctx: &mut Context, dwProcessId: u32, pSessionId: u32) -> bool {
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const PROCESS_SESSION_INFORMATION: u32 = 24;
    if dwProcessId == super::GetCurrentProcessId(ctx) {
        let id = current_session_id(ctx);
        // (Windows faults on a bad pointer: logged, FALSE.)
        if !crate::guest::write_user(&mut ctx.memory, pSessionId, &id.to_le_bytes()) {
            crate::guest::bad_pointer("ProcessIdToSessionId", pSessionId);
            return false;
        }
        return true;
    }
    let process = super::OpenProcess(ctx, PROCESS_QUERY_LIMITED_INFORMATION, false, dwProcessId);
    if process == 0 {
        if super::child::is_child_process_id(dwProcessId) {
            crate::faked::faked!(
                "kernel32",
                "ProcessIdToSessionId of a child process: OpenProcess can't open it (ERROR_INVALID_PARAMETER; Windows: the child's session)"
            );
        }
        return false;
    }
    let status = crate::ntdll::NtQueryInformationProcess(
        ctx,
        crate::HANDLE::from_raw(process),
        PROCESS_SESSION_INFORMATION,
        pSessionId,
        4,
        0,
    );
    super::CloseHandle(ctx, crate::HANDLE::from_raw(process));
    // set_ntstatus: Wine's dlls/ntdll/error.h table for the statuses query_session returns.
    // Unreachable today: OpenProcess opens only the current process, which returned above. The
    // arms map the statuses another process would give, as Wine's do.
    match status {
        0 => true,
        0xc000_0004 => {
            super::set_last_error(24); // STATUS_INFO_LENGTH_MISMATCH: ERROR_BAD_LENGTH
            false
        }
        0xc000_0005 => {
            super::set_last_error(998); // STATUS_ACCESS_VIOLATION: ERROR_NOACCESS
            false
        }
        _ => {
            super::set_last_error(87); // STATUS_INVALID_INFO_CLASS: ERROR_INVALID_PARAMETER
            false
        }
    }
}

/// NtQueryInformationProcess(ProcessSessionInformation): the session of the process `handle`
/// names, a DWORD; another size is STATUS_INFO_LENGTH_MISMATCH. Only the current process is
/// answered (None otherwise: the caller's unknown-class answer).
// Wine: dlls/ntdll/unix/process.c NtQueryInformationProcess (ProcessSessionInformation)
pub(crate) fn query_session(
    ctx: &mut Context,
    handle: u32,
    info: u32,
    size: u32,
) -> Option<(u32, u32)> {
    const STATUS_SUCCESS: u32 = 0;
    const STATUS_ACCESS_VIOLATION: u32 = 0xc000_0005;
    const STATUS_INFO_LENGTH_MISMATCH: u32 = 0xc000_0004;
    if handle != super::CURRENT_PROCESS_HANDLE {
        return None;
    }
    if size != 4 {
        return Some((STATUS_INFO_LENGTH_MISMATCH, 4));
    }
    let id = current_session_id(ctx);
    if !crate::guest::write_user(&mut ctx.memory, info, &id.to_le_bytes()) {
        return Some((STATUS_ACCESS_VIOLATION, 0));
    }
    Some((STATUS_SUCCESS, 4))
}
