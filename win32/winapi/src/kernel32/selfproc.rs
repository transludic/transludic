// provenance-file: wine-informed server/process.c process_map_access
//! Handles to this process from OpenProcess(GetCurrentProcessId()) and their duplicates: each a
//! handle of its own carrying the access it was opened with, as on Windows, where the pseudo
//! handle GetCurrentProcess() gives has all access (kernel32 tests process.c test_OpenProcess
//! 1828-1925: VirtualAllocEx/VirtualFreeEx need PROCESS_VM_OPERATION, VirtualQueryEx
//! PROCESS_QUERY_(LIMITED_)INFORMATION, ReadProcessMemory PROCESS_VM_READ). Everything that
//! takes a process handle and acts on this process treats one like the pseudo handle
//! (`is_current`); the access is checked where Wine's server checks it for the virtual memory
//! calls, ReadProcessMemory and TerminateProcess.

use std::sync::Mutex;

/// The pseudo handle GetCurrentProcess() returns (all access).
pub const PSEUDO: u32 = 0xffff_ffff;

pub const PROCESS_TERMINATE: u32 = 0x1;
pub const PROCESS_VM_OPERATION: u32 = 0x8;
pub const PROCESS_VM_READ: u32 = 0x10;
pub const PROCESS_VM_WRITE: u32 = 0x20;
const PROCESS_DUP_HANDLE: u32 = 0x40;
const PROCESS_CREATE_PROCESS: u32 = 0x80;
const PROCESS_SET_INFORMATION: u32 = 0x200;
pub const PROCESS_SET_QUOTA: u32 = 0x100;
pub const PROCESS_QUERY_INFORMATION: u32 = 0x400;
const PROCESS_SUSPEND_RESUME: u32 = 0x800;
pub const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const PROCESS_SET_LIMITED_INFORMATION: u32 = 0x2000;
const PROCESS_CREATE_THREAD: u32 = 0x2;
const SYNCHRONIZE: u32 = 0x10_0000;
const STANDARD_RIGHTS_REQUIRED: u32 = 0xf_0000;
const STANDARD_RIGHTS_READ: u32 = 0x2_0000; // READ_CONTROL
pub(crate) const PROCESS_ALL_ACCESS: u32 = STANDARD_RIGHTS_REQUIRED | SYNCHRONIZE | 0xffff;
const MAXIMUM_ALLOWED: u32 = 0x0200_0000;
const GENERIC_ALL: u32 = 0x1000_0000;
const GENERIC_EXECUTE: u32 = 0x2000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const GENERIC_READ: u32 = 0x8000_0000;

/// The open handles to this process (not the pseudo handle) and the access each was granted.
static OPEN: Mutex<Vec<(u32, u32)>> = Mutex::new(Vec::new());

fn open_handles() -> std::sync::MutexGuard<'static, Vec<(u32, u32)>> {
    OPEN.lock().unwrap_or_else(|e| e.into_inner())
}

/// The access a process handle opened with `desired` is granted: MAXIMUM_ALLOWED is all of it,
/// the generic rights map to the process rights, QUERY_INFORMATION brings QUERY_LIMITED,
/// SET_INFORMATION SET_LIMITED, and VM_OPERATION with VM_WRITE QUERY_LIMITED.
// Wine: server/handle.c alloc_handle_no_access_check (MAXIMUM_ALLOWED: GENERIC_ALL),
// server/object.h map_access, server/process.c process_type (its generic mapping),
// process_map_access
pub(crate) fn map_access(desired: u32) -> u32 {
    let mut a = if desired & MAXIMUM_ALLOWED != 0 {
        GENERIC_ALL
    } else {
        desired
    };
    if a & GENERIC_READ != 0 {
        a |= STANDARD_RIGHTS_READ | PROCESS_VM_READ | PROCESS_QUERY_INFORMATION;
    }
    if a & GENERIC_WRITE != 0 {
        a |= STANDARD_RIGHTS_READ // STANDARD_RIGHTS_WRITE is READ_CONTROL too
            | PROCESS_SUSPEND_RESUME
            | PROCESS_SET_INFORMATION
            | PROCESS_SET_QUOTA
            | PROCESS_CREATE_PROCESS
            | PROCESS_DUP_HANDLE
            | PROCESS_VM_WRITE
            | PROCESS_VM_OPERATION
            | PROCESS_CREATE_THREAD;
    }
    if a & GENERIC_EXECUTE != 0 {
        a |= STANDARD_RIGHTS_READ
            | SYNCHRONIZE
            | PROCESS_QUERY_LIMITED_INFORMATION
            | PROCESS_TERMINATE;
    }
    if a & GENERIC_ALL != 0 {
        a |= PROCESS_ALL_ACCESS;
    }
    a &= !(GENERIC_READ | GENERIC_WRITE | GENERIC_EXECUTE | GENERIC_ALL | MAXIMUM_ALLOWED);
    if a & PROCESS_QUERY_INFORMATION != 0 {
        a |= PROCESS_QUERY_LIMITED_INFORMATION;
    }
    if a & PROCESS_SET_INFORMATION != 0 {
        a |= PROCESS_SET_LIMITED_INFORMATION;
    }
    if a & (PROCESS_VM_OPERATION | PROCESS_VM_WRITE) == PROCESS_VM_OPERATION | PROCESS_VM_WRITE {
        a |= PROCESS_QUERY_LIMITED_INFORMATION;
    }
    a
}

/// A new handle to this process granted `access` (already mapped, `map_access`).
pub(crate) fn open(access: u32) -> u32 {
    let h = super::lock().objects.reserve().to_raw();
    open_handles().push((h, access));
    h
}

/// Whether `h` names this process: the pseudo handle or an open handle to it.
pub(crate) fn is_current(h: u32) -> bool {
    h == PSEUDO || is_open(h)
}

/// Whether `h` is an open handle to this process (not the pseudo handle).
pub(crate) fn is_open(h: u32) -> bool {
    open_handles().iter().any(|&(o, _)| o == h)
}

/// The access an open handle to this process has; None for the pseudo handle (all access) and
/// for anything else.
pub(crate) fn granted(h: u32) -> Option<u32> {
    open_handles()
        .iter()
        .find(|&&(o, _)| o == h)
        .map(|&(_, a)| a)
}

/// Whether handle `h` may do what needs `need` (any of its bits) to this process: true for any
/// handle that isn't an open handle to this process (the pseudo handle, a child's handle, or
/// one the caller checks otherwise).
pub(crate) fn allows(h: u32, need: u32) -> bool {
    granted(h).is_none_or(|a| a & need != 0)
}

/// CloseHandle of an open handle to this process: true once closed, false if `h` isn't one.
pub(crate) fn close(h: u32) -> bool {
    let mut o = open_handles();
    let before = o.len();
    o.retain(|&(x, _)| x != h);
    o.len() != before
}
