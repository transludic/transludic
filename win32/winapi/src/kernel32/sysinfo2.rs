// provenance-default: wine-informed (each function's Wine source cited beside it; the structures are winnt.h/winbase.h/tlhelp32.h ABI)
//! kernel32 system queries Crysis imports (the Crysis worklist, coverage/api-needed): power
//! status, the logical processor layout, heap information and the Toolhelp32 heap walk,
//! activation-context section lookups and DeviceIoControl. Each answers as Windows (or, where
//! there is no Windows evidence here, Wine) does on a machine with what this one has: one CPU,
//! mains power and no battery, no activation contexts, no devices.

use runtime::Context;

use crate::kernel32::{HANDLE, Object, lock, set_last_error};

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_NO_MORE_FILES: u32 = 18;
const ERROR_NOT_SUPPORTED: u32 = 50;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_NOACCESS: u32 = 998;
const ERROR_SXS_SECTION_NOT_FOUND: u32 = 14000;
const ERROR_SXS_KEY_NOT_FOUND: u32 = 14007;

/// SYSTEM_POWER_STATUS as Wine's GetSystemPowerStatus fills it from NtPowerInformation's
/// SystemBatteryState, which powrprof.rs answers (on mains, no battery): ACLineStatus 1,
/// BatteryFlag BATTERY_FLAG_NO_BATTERY (128), BatteryLifePercent unknown (255),
/// SystemStatusFlag 0, both life times BATTERY_LIFE_UNKNOWN.
// Wine: dlls/kernel32/powermgnt.c GetSystemPowerStatus (no battery present: BatteryFlag
// BATTERY_FLAG_NO_BATTERY, the rest left at their "unknown" values; ACLineStatus = AcOnLine)
#[win32_derive::dllexport]
pub fn GetSystemPowerStatus(ctx: &mut Context, lpSystemPowerStatus: u32) -> bool {
    let mut ps = vec![1u8, 128, 255, 0];
    ps.extend_from_slice(&u32::MAX.to_le_bytes());
    ps.extend_from_slice(&u32::MAX.to_le_bytes());
    if !crate::guest::write_bytes(&mut ctx.memory, lpSystemPowerStatus, &ps) {
        // (Windows faults writing the structure; Wine's test skips GetSystemPowerStatus(NULL).)
        crate::guest::bad_pointer("GetSystemPowerStatus", lpSystemPowerStatus);
        return false;
    }
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "GetSystemPowerStatus: on mains with no battery (a browser doesn't expose one)"
    );
    true
}

/// The SYSTEM_LOGICAL_PROCESSOR_INFORMATION entries for the one CPU GetSystemInfo reports:
/// its core, its package and NUMA node 0, each with processor mask 1 (24 bytes each on i386:
/// ProcessorMask, Relationship, a 16-byte union).
fn processor_entries() -> Vec<u8> {
    // LOGICAL_PROCESSOR_RELATIONSHIP (winnt.h).
    const RELATION_PROCESSOR_CORE: u32 = 0;
    const RELATION_NUMA_NODE: u32 = 1;
    const RELATION_PROCESSOR_PACKAGE: u32 = 3;
    let mut out = Vec::with_capacity(72);
    for rel in [
        RELATION_PROCESSOR_CORE,
        RELATION_PROCESSOR_PACKAGE,
        RELATION_NUMA_NODE,
    ] {
        out.extend_from_slice(&1u32.to_le_bytes()); // ProcessorMask
        out.extend_from_slice(&rel.to_le_bytes());
        out.extend_from_slice(&[0u8; 16]); // Flags 0 / NodeNumber 0
    }
    out
}

/// GetLogicalProcessorInformation: the entries into `Buffer` and their size into `*ReturnLength`;
/// FALSE with ERROR_INSUFFICIENT_BUFFER (and the size needed) when they don't fit, FALSE with
/// ERROR_INVALID_PARAMETER for no ReturnLength.
// Wine: dlls/kernelbase/memory.c GetLogicalProcessorInformation (NtQuerySystemInformation
// SystemLogicalProcessorInformation; STATUS_INFO_LENGTH_MISMATCH becomes STATUS_BUFFER_TOO_SMALL)
// -> dlls/ntdll/unix/system.c (the length needed is stored either way)
#[win32_derive::dllexport]
pub fn GetLogicalProcessorInformation(ctx: &mut Context, Buffer: u32, ReturnLength: u32) -> bool {
    if ReturnLength == 0 {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(have) = crate::guest::bytes(&ctx.memory, ReturnLength, 4)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
    else {
        crate::guest::bad_pointer("GetLogicalProcessorInformation", ReturnLength);
        return false;
    };
    let entries = processor_entries();
    let need = entries.len() as u32;
    crate::guest::write_bytes(&mut ctx.memory, ReturnLength, &need.to_le_bytes());
    if have < need {
        set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return false;
    }
    if !crate::guest::write_bytes(&mut ctx.memory, Buffer, &entries) {
        crate::guest::bad_pointer("GetLogicalProcessorInformation", Buffer);
        set_last_error(ERROR_NOACCESS);
        return false;
    }
    true
}

/// HeapQueryInformation(HeapCompatibilityInformation): the heap's compatibility mode, 0 (the
/// standard heap: there is no HeapSetInformation here to change it). The size needed (4) is
/// stored first; a short buffer is ERROR_INSUFFICIENT_BUFFER, a handle that isn't a heap
/// ERROR_NOACCESS, any other class ERROR_INVALID_PARAMETER.
// Wine: dlls/ntdll/heap.c RtlQueryHeapInformation (STATUS_ACCESS_VIOLATION for no heap,
// *size_out = sizeof(ULONG) before the size check, STATUS_BUFFER_TOO_SMALL,
// STATUS_INVALID_INFO_CLASS otherwise); kernel32/tests/heap.c test_HeapCreate rows
#[win32_derive::dllexport]
pub fn HeapQueryInformation(
    ctx: &mut Context,
    HeapHandle: HANDLE,
    HeapInformationClass: u32,
    HeapInformation: u32,
    HeapInformationLength: u32,
    ReturnLength: u32,
) -> bool {
    const HEAP_COMPATIBILITY_INFORMATION: u32 = 0;
    if HeapInformationClass != HEAP_COMPATIBILITY_INFORMATION {
        crate::faked::faked!(
            "kernel32",
            "HeapQueryInformation: classes other than HeapCompatibilityInformation refused (ERROR_INVALID_PARAMETER, as Wine's STATUS_INVALID_INFO_CLASS)"
        );
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if lock().heap(HeapHandle).is_none() {
        set_last_error(ERROR_NOACCESS);
        return false;
    }
    if ReturnLength != 0
        && !crate::guest::write_bytes(&mut ctx.memory, ReturnLength, &4u32.to_le_bytes())
    {
        crate::guest::bad_pointer("HeapQueryInformation", ReturnLength);
        set_last_error(ERROR_NOACCESS);
        return false;
    }
    if HeapInformationLength < 4 {
        set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return false;
    }
    if !crate::guest::write_bytes(&mut ctx.memory, HeapInformation, &0u32.to_le_bytes()) {
        crate::guest::bad_pointer("HeapQueryInformation", HeapInformation);
        set_last_error(ERROR_NOACCESS);
        return false;
    }
    true
}

/// The Toolhelp32 heap walk: snapshots here record no heap lists (CreateToolhelp32Snapshot's
/// TH32CS_SNAPHEAPLIST adds none), so each call is FALSE with ERROR_NO_MORE_FILES, as Windows
/// documents for a snapshot without heap information. Wine has no implementation (FIXME FALSE).
// Wine: dlls/kernel32/toolhelp.c Heap32ListFirst (FIXME stub, FALSE); kernel32.spec Heap32First,
// Heap32ListNext, Heap32Next (stubs)
fn no_heap_list(what: &'static str) -> bool {
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "Heap32*: snapshots record no heap lists; FALSE, ERROR_NO_MORE_FILES"
    );
    log::debug!("{what}: no heap list in the snapshot");
    set_last_error(ERROR_NO_MORE_FILES);
    false
}

// Wine: dlls/kernel32/toolhelp.c Heap32ListFirst (FIXME stub or kernel32.spec stub: FALSE)
#[win32_derive::dllexport]
pub fn Heap32ListFirst(_ctx: &mut Context, hSnapshot: u32, lphl: u32) -> bool {
    let _ = (hSnapshot, lphl);
    no_heap_list("Heap32ListFirst")
}

// Wine: dlls/kernel32/toolhelp.c Heap32ListNext (FIXME stub or kernel32.spec stub: FALSE)
#[win32_derive::dllexport]
pub fn Heap32ListNext(_ctx: &mut Context, hSnapshot: u32, lphl: u32) -> bool {
    let _ = (hSnapshot, lphl);
    no_heap_list("Heap32ListNext")
}

// Wine: dlls/kernel32/toolhelp.c Heap32First (FIXME stub or kernel32.spec stub: FALSE)
#[win32_derive::dllexport]
pub fn Heap32First(_ctx: &mut Context, lphe: u32, th32ProcessID: u32, th32HeapID: u32) -> bool {
    let _ = (lphe, th32ProcessID, th32HeapID);
    no_heap_list("Heap32First")
}

// Wine: dlls/kernel32/toolhelp.c Heap32Next (FIXME stub or kernel32.spec stub: FALSE)
#[win32_derive::dllexport]
pub fn Heap32Next(_ctx: &mut Context, lphe: u32) -> bool {
    let _ = lphe;
    no_heap_list("Heap32Next")
}

/// FindActCtxSectionStringW: the argument checks of Wine's RtlFindActivationContextSectionString
/// (no ReturnedData, no string, a guid, unknown flags, or a cbSize short of
/// ulAssemblyRosterIndex (36): ERROR_INVALID_PARAMETER), then, with no activation context or
/// manifest here, ERROR_SXS_KEY_NOT_FOUND for the sections Wine searches (DLL and window-class
/// redirection, COM ProgIDs, WinRT classes) and ERROR_SXS_SECTION_NOT_FOUND for any other.
// Wine: dlls/kernelbase/loader.c FindActCtxSectionStringW -> dlls/ntdll/actctx.c
// RtlFindActivationContextSectionString, find_string; kernel32/tests/actctx.c
// test_find_string_fail
#[win32_derive::dllexport]
pub fn FindActCtxSectionStringW(
    ctx: &mut Context,
    dwFlags: u32,
    lpExtensionGuid: u32,
    ulSectionId: u32,
    lpStringToFind: u32,
    ReturnedData: u32,
) -> bool {
    const FIND_ACTCTX_SECTION_KEY_RETURN_HACTCTX: u32 = 1;
    const ROSTER_INDEX_OFFSET: u32 = 36;
    if ReturnedData == 0 {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let cb = crate::guest::bytes(&ctx.memory, ReturnedData, 4)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes);
    let Some(cb) = cb else {
        crate::guest::bad_pointer("FindActCtxSectionStringW", ReturnedData);
        set_last_error(ERROR_NOACCESS);
        return false;
    };
    if lpExtensionGuid != 0
        || dwFlags & !FIND_ACTCTX_SECTION_KEY_RETURN_HACTCTX != 0
        || cb < ROSTER_INDEX_OFFSET
        || lpStringToFind == 0
    {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "FindActCtxSectionStringW: no activation contexts or manifests; nothing is found"
    );
    // ACTIVATION_CONTEXT_SECTION_*: DLL_REDIRECTION 2, WINDOW_CLASS_REDIRECTION 3,
    // COM_PROGID_REDIRECTION 7, WINRT_ACTIVATABLE_CLASSES 12.
    let err = match ulSectionId {
        2 | 3 | 7 | 12 => ERROR_SXS_KEY_NOT_FOUND,
        _ => ERROR_SXS_SECTION_NOT_FOUND,
    };
    set_last_error(err);
    false
}

/// DeviceIoControl: there are no devices or file-system controls here, so a request on an open
/// file, pipe or mailslot is FALSE with ERROR_NOT_SUPPORTED (STATUS_NOT_SUPPORTED, the server's
/// answer to a code no handler takes), and on anything else ERROR_INVALID_HANDLE. An OVERLAPPED
/// gets Internal STATUS_PENDING and InternalHigh 0 first, as Wine sets them; *lpBytesReturned
/// is left alone on failure.
// Wine: dlls/kernelbase/file.c DeviceIoControl (overlapped->Internal = STATUS_PENDING,
// InternalHigh = 0; *returned only when !NT_ERROR(status)) -> dlls/ntdll/unix/file.c
// NtDeviceIoControlFile (server_ioctl_file) -> server/fd.c default_fd_ioctl (STATUS_NOT_SUPPORTED),
// the ioctl of server/file.c, mailslot.c and named_pipe.c's fallback
#[win32_derive::dllexport]
pub fn DeviceIoControl(
    ctx: &mut Context,
    hDevice: u32,
    dwIoControlCode: u32,
    lpInBuffer: u32,
    nInBufferSize: u32,
    lpOutBuffer: u32,
    nOutBufferSize: u32,
    lpBytesReturned: u32,
    lpOverlapped: u32,
) -> bool {
    let _ = (
        lpInBuffer,
        nInBufferSize,
        lpOutBuffer,
        nOutBufferSize,
        lpBytesReturned,
    );
    if lpOverlapped != 0 {
        let mut io = 0x103u32.to_le_bytes().to_vec(); // STATUS_PENDING
        io.extend_from_slice(&0u32.to_le_bytes());
        if !crate::guest::write_bytes(&mut ctx.memory, lpOverlapped, &io) {
            crate::guest::bad_pointer("DeviceIoControl", lpOverlapped);
            set_last_error(ERROR_NOACCESS);
            return false;
        }
    }
    let open = {
        let h = crate::HANDLE::from_raw(hDevice);
        let state = lock();
        matches!(
            state.objects.get(h),
            Some(Object::File(_) | Object::Pipe(_) | Object::Mailslot(_))
        )
    };
    if !open {
        set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "DeviceIoControl: no device or file-system controls; ERROR_NOT_SUPPORTED"
    );
    log::warn!("DeviceIoControl({hDevice:#x}, {dwIoControlCode:#x}): ERROR_NOT_SUPPORTED");
    set_last_error(ERROR_NOT_SUPPORTED);
    false
}
