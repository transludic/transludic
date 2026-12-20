//! ntdll.dll: the native API functions programs (and Wine's tests) look up by name.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

use crate::HANDLE;

const STATUS_SUCCESS: u32 = 0;
const STATUS_UNSUCCESSFUL: u32 = 0xc000_0001;
const STATUS_NOT_IMPLEMENTED: u32 = 0xc000_0002;
const STATUS_INVALID_HANDLE: u32 = 0xc000_0008;
const STATUS_INVALID_BUFFER_SIZE: u32 = 0xc000_0206;
const STATUS_INVALID_INFO_CLASS: u32 = 0xc000_0003;

/// NtQueueApcThread: `func(arg1, arg2, arg3)` queued to the thread, run in its next alertable
/// wait as QueueUserAPC's (whose single argument is the one-argument case of this). A handle
/// that is no thread is STATUS_INVALID_HANDLE, a thread that has ended STATUS_UNSUCCESSFUL (with
/// a NULL `func` too), and a NULL `func` queues nothing: success, and no alertable wait ends for
/// it (sync.c test_QueueUserAPC; queued, the wait jumped to 0).
// Wine: dlls/ntdll/unix/thread.c NtQueueApcThreadEx2 (a NULL func sends no call: APC_NONE);
// server/thread.c queue_apc (TERMINATED: 0 -> STATUS_UNSUCCESSFUL; get_apc_queue(APC_NONE) is
// NULL: success, nothing queued)
#[win32_derive::dllexport]
pub fn NtQueueApcThread(
    ctx: &mut Context,
    handle: HANDLE,
    func: u32,
    arg1: u32,
    arg2: u32,
    arg3: u32,
) -> u32 {
    let Some(tid) = crate::kernel32::thread_of(ctx, handle) else {
        return STATUS_INVALID_HANDLE;
    };
    if crate::kernel32::thread_has_ended(ctx, handle) {
        return STATUS_UNSUCCESSFUL;
    }
    if func == 0 {
        return STATUS_SUCCESS;
    }
    crate::kernel32::queue(tid, func, vec![arg1, arg2, arg3]);
    STATUS_SUCCESS
}

/// Whether `handle` names an open object for NtQueryObject's handle classes (and kernel32's
/// GetHandleInformation, built on it as Wine's): the calling thread's own handle, one in the
/// handle table, or one that is open without an object: the magic pseudo-handles (the current
/// process -1 and 0x7fffffff, thread -2, process token -4, impersonation token -6; not -3, nor
/// -5, the thread token, which exists only while impersonating), the standard handles and the
/// process token (kernel32::std_or_token). (CloseHandle accepts all of -1 to -6: NtClose's rule.)
// Wine: server/handle.c 431-445 get_magic_handle, 537-541 (set_handle_flags: magic handles report
// flags 0), dlls/kernelbase/console.c (std handles)
pub(crate) fn handle_is_open(ctx: &Context, handle: HANDLE) -> bool {
    let raw = handle.to_raw();
    if matches!(
        raw,
        0xffff_ffff | 0xffff_fffe | 0xffff_fffc | 0xffff_fffa | 0x7fff_ffff
    ) || crate::kernel32::std_or_token(raw)
    {
        log::info!("handle {raw:#x}: a pseudo, standard or token handle, open without an object");
        return true;
    }
    raw == ctx.thread_handle || crate::kernel32::lock().objects.get(handle).is_some()
}

/// NtQueryObject. ObjectHandleFlagInformation (4) as Wine's: handles here are never inheritable
/// or protected from closing (SetHandleInformation keeps no flags), so both are FALSE. The
/// classes that need the object's granted access, name or type (Basic 0, Name 1, Type 2,
/// Types 3) aren't tracked by this handle table: STATUS_NOT_IMPLEMENTED, as Wine's answer for
/// a class it lacks, and logged.
// Wine: dlls/ntdll/unix/file.c NtQueryObject
#[win32_derive::dllexport]
pub fn NtQueryObject(
    ctx: &mut Context,
    handle: HANDLE,
    info_class: u32,
    ptr: u32,
    len: u32,
    used_len: u32,
) -> u32 {
    if used_len != 0 {
        ctx.memory.write::<u32>(used_len, 0);
    }
    match info_class {
        4 => {
            if len < 2 {
                return STATUS_INVALID_BUFFER_SIZE;
            }
            if !handle_is_open(ctx, handle) {
                return STATUS_INVALID_HANDLE;
            }
            ctx.memory.write::<[u8; 2]>(ptr, [0, 0]); // Inherit, ProtectFromClose
            if used_len != 0 {
                ctx.memory.write::<u32>(used_len, 2);
            }
            STATUS_SUCCESS
        }
        _ => {
            crate::faked::faked!(
                "ntdll",
                "NtQueryObject: basic/name/type information not tracked: STATUS_NOT_IMPLEMENTED"
            );
            STATUS_NOT_IMPLEMENTED
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{context, in_own_process};

    /// NtQueueApcThread refuses a handle that is no thread (Wine's NtQueueApcThreadEx2:
    /// STATUS_INVALID_HANDLE) and queues for the calling thread; NtQueryObject's handle flags
    /// are FALSE, its size and handle checks as Wine's, and the untracked classes are
    /// STATUS_NOT_IMPLEMENTED with *used_len 0.
    #[test]
    fn queue_apc_and_query_object() {
        in_own_process(
            concat!(module_path!(), "::queue_apc_and_query_object"),
            body,
        );
    }

    fn body() {
        let mut ctx = context();
        crate::kernel32::init_state(0, 0..0);
        let me = HANDLE::from_raw(ctx.thread_handle);
        assert_eq!(
            NtQueueApcThread(&mut ctx, HANDLE::from_raw(0x7777), 0x1000, 1, 2, 3),
            STATUS_INVALID_HANDLE
        );
        assert_eq!(
            NtQueueApcThread(&mut ctx, me, 0x1000, 1, 2, 3),
            STATUS_SUCCESS
        );
        assert!(crate::kernel32::apc_pending(ctx.thread_id));
        let (out, used) = (0x2000, 0x2010);
        ctx.memory.write::<[u8; 2]>(out, [1, 1]);
        assert_eq!(NtQueryObject(&mut ctx, me, 4, out, 2, used), STATUS_SUCCESS);
        assert_eq!(ctx.memory.read::<[u8; 2]>(out), [0, 0]);
        assert_eq!(ctx.memory.read::<u32>(used), 2);
        assert_eq!(
            NtQueryObject(&mut ctx, me, 4, out, 1, used),
            STATUS_INVALID_BUFFER_SIZE
        );
        assert_eq!(
            NtQueryObject(&mut ctx, HANDLE::from_raw(0x7777), 4, out, 2, 0),
            STATUS_INVALID_HANDLE
        );
        assert_eq!(
            NtQueryObject(&mut ctx, me, 0, out, 56, used),
            STATUS_NOT_IMPLEMENTED
        );
        assert_eq!(ctx.memory.read::<u32>(used), 0);
    }
}

/// RtlInitUnicodeString: UNICODE_STRING { Length u16, MaximumLength u16, Buffer u32 } over a
/// NUL-terminated string (NULL: all zero), its length in bytes capped at 0xfffc.
// provenance: wine-informed dlls/ntdll/rtlstr.c RtlInitUnicodeString
// Wine: dlls/ntdll/rtlstr.c RtlInitUnicodeString
#[win32_derive::dllexport]
pub fn RtlInitUnicodeString(ctx: &mut Context, target: u32, source: u32) {
    let (len, max) = if source != 0 {
        let mut n = 0u32;
        while ctx
            .memory
            .read::<u16>(source.wrapping_add(n.wrapping_mul(2)))
            != 0
            && n < 0x7ffe
        {
            n = n.wrapping_add(1);
        }
        let len = n.wrapping_mul(2).min(0xfffc);
        (len, len.wrapping_add(2))
    } else {
        (0, 0)
    };
    ctx.memory.write::<u16>(target, len as u16);
    ctx.memory.write::<u16>(target.wrapping_add(2), max as u16);
    ctx.memory.write::<u32>(target.wrapping_add(4), source);
}

/// RtlInitAnsiString: ANSI_STRING over a NUL-terminated string, its length capped at 0xfffe.
// provenance: wine-informed dlls/ntdll/rtlstr.c RtlInitAnsiString
// Wine: dlls/ntdll/rtlstr.c RtlInitAnsiString
#[win32_derive::dllexport]
pub fn RtlInitAnsiString(ctx: &mut Context, target: u32, source: u32) {
    let (len, max) = if source != 0 {
        let mut n = 0u32;
        while ctx.memory.read::<u8>(source.wrapping_add(n)) != 0 && n < 0xfffe {
            n = n.wrapping_add(1);
        }
        (n, n.wrapping_add(1))
    } else {
        (0, 0)
    };
    ctx.memory.write::<u16>(target, len as u16);
    ctx.memory.write::<u16>(target.wrapping_add(2), max as u16);
    ctx.memory.write::<u32>(target.wrapping_add(4), source);
}

/// NtAllocateVirtualMemory: VirtualAlloc's allocation with NT's in/out base and size, in this
/// process (NtCurrentProcess) or in a child process (the request runs there: kernel32/xproc.rs).
// provenance: wine-informed dlls/ntdll/unix/virtual.c NtAllocateVirtualMemory
// Wine: dlls/ntdll/unix/virtual.c NtAllocateVirtualMemory
#[win32_derive::dllexport]
pub fn NtAllocateVirtualMemory(
    ctx: &mut Context,
    process: HANDLE,
    base: u32,
    zero_bits: u32,
    size: u32,
    alloc_type: u32,
    protect: u32,
) -> u32 {
    crate::kernel32::xproc::nt_allocate(
        ctx,
        process.to_raw(),
        base,
        zero_bits,
        size,
        alloc_type,
        protect,
    )
}

/// NtFreeVirtualMemory: VirtualFree with NT's in/out base and size, in this process or a child's.
// provenance: wine-informed dlls/ntdll/unix/virtual.c NtFreeVirtualMemory
// Wine: dlls/ntdll/unix/virtual.c NtFreeVirtualMemory
#[win32_derive::dllexport]
pub fn NtFreeVirtualMemory(
    ctx: &mut Context,
    process: HANDLE,
    base: u32,
    size: u32,
    free_type: u32,
) -> u32 {
    crate::kernel32::xproc::nt_free(ctx, process.to_raw(), base, size, free_type)
}

/// NtQuerySystemTime: the time as a FILETIME (GetSystemTimeAsFileTime's).
// provenance: wine-informed dlls/ntdll/unix/sync.c NtQuerySystemTime
// Wine: dlls/ntdll/unix/sync.c NtQuerySystemTime
#[win32_derive::dllexport]
pub fn NtQuerySystemTime(ctx: &mut Context, time: u32) -> u32 {
    crate::kernel32::GetSystemTimeAsFileTime(ctx, time);
    STATUS_SUCCESS
}

#[cfg(test)]
#[path = "ntdll_sysinfo_tests.rs"]
mod sysinfo_tests;

/// The system memory figures as page counts, for NtQuerySystemInformation and
/// NtQueryInformationProcess: kernel32's memory_status (GlobalMemoryStatusEx's made-up sizes,
/// faked there) in 4 KB pages, so GlobalMemoryStatusEx is these in bytes as Wine's
/// (dlls/kernelbase/memory.c GlobalMemoryStatusEx). Returns (physical pages, available
/// pages, commit limit, committed pages, working set bytes).
fn memory_pages() -> (u32, u32, u32, u32, u32) {
    let (
        _,
        [
            total_phys,
            avail_phys,
            total_pf,
            avail_pf,
            total_virtual,
            avail_virtual,
        ],
    ) = crate::kernel32::memory_status();
    // (PAGE_SIZE is 0x1000: a shift by 12.)
    let pages = |b: u64| u32::try_from(b >> 12).unwrap_or(u32::MAX);
    (
        pages(total_phys),
        pages(avail_phys),
        pages(total_pf),
        pages(total_pf.saturating_sub(avail_pf)),
        u32::try_from(total_virtual.saturating_sub(avail_virtual)).unwrap_or(u32::MAX),
    )
}

const PAGE_SIZE: u32 = 0x1000;
const STATUS_ACCESS_VIOLATION: u32 = 0xc000_0005;
const STATUS_INFO_LENGTH_MISMATCH: u32 = 0xc000_0004;

/// NtQuerySystemInformation. SystemBasicInformation (0): exactly sizeof(SYSTEM_BASIC_
/// INFORMATION) (44), else STATUS_INFO_LENGTH_MISMATCH; 4 KB pages, physical pages 1..=highest
/// (MmNumberOfPhysicalPages = highest - lowest, as Wine's virtual_get_system_info), 64 KB
/// granularity, user addresses 0x10000..=0x7ffeffff (GetSystemInfo's), one processor.
/// SystemPerformanceInformation (2): at least sizeof (312); zero but AvailablePages,
/// TotalCommittedPages and TotalCommitLimit (Wine's get_performance_info fills only those and
/// IdleTime). SystemProcessInformation (5): kernel32 toolhelp.rs system_process_info.
/// Other classes: STATUS_INVALID_INFO_CLASS, Wine's default. *ret_len is the
/// class's size (0 for an unknown class), whatever the result.
// Wine: dlls/ntdll/unix/system.c NtQuerySystemInformation, get_performance_info;
// dlls/ntdll/unix/virtual.c virtual_get_system_info
#[win32_derive::dllexport]
pub fn NtQuerySystemInformation(
    ctx: &mut Context,
    class: u32,
    info: u32,
    size: u32,
    ret_len: u32,
) -> u32 {
    let (phys, avail, limit, committed, _) = memory_pages();
    let (status, len) = match class {
        0 => {
            let len = 44u32;
            let status = if size != len {
                STATUS_INFO_LENGTH_MISMATCH
            } else {
                let vals: [u32; 11] = [
                    0,                      // unknown
                    0,                      // KeMaximumIncrement (Wine: 0, FIXME)
                    PAGE_SIZE,              // PageSize
                    phys,                   // MmNumberOfPhysicalPages
                    1,                      // MmLowestPhysicalPage
                    phys.saturating_add(1), // MmHighestPhysicalPage
                    0x1_0000,               // AllocationGranularity
                    0x1_0000,               // LowestUserAddress
                    0x7ffe_ffff,            // HighestUserAddress
                    1,                      // ActiveProcessorsAffinityMask
                    1,                      // NumberOfProcessors (BYTE, padded)
                ];
                write_u32s(ctx, info, vals)
            };
            (status, len)
        }
        2 => {
            let len = 312u32;
            let status = if size < len {
                STATUS_INFO_LENGTH_MISMATCH
            } else {
                // IdleTime and the transfer counts (8 u32s), then the operation counts, then
                // AvailablePages (offset 0x2c), TotalCommittedPages, TotalCommitLimit.
                let vals = std::iter::repeat_n(0, 11)
                    .chain([avail, committed, limit])
                    .chain(std::iter::repeat_n(0, 64));
                write_u32s(ctx, info, vals)
            };
            (status, len)
        }
        5 => crate::kernel32::system_process_info(ctx, info, size), // SystemProcessInformation
        _ => {
            crate::faked::faked!(
                "ntdll",
                "NtQuerySystemInformation: only the basic, performance and process classes: STATUS_INVALID_INFO_CLASS"
            );
            (STATUS_INVALID_INFO_CLASS, 0)
        }
    };
    if ret_len != 0 {
        ctx.memory.write::<u32>(ret_len, len);
    }
    status
}

/// `vals` written at `ptr`, or STATUS_ACCESS_VIOLATION for a pointer outside guest memory
/// (Wine: a NULL buffer).
fn write_u32s(ctx: &mut Context, ptr: u32, vals: impl IntoIterator<Item = u32>) -> u32 {
    let bytes: Vec<u8> = vals.into_iter().flat_map(u32::to_le_bytes).collect();
    if ptr == 0 || !crate::guest::write_bytes(&mut ctx.memory, ptr, &bytes) {
        return STATUS_ACCESS_VIOLATION;
    }
    STATUS_SUCCESS
}

/// NtUnmapViewOfSection: a view of this process is UnmapViewOfFile's (the last error kept); a
/// CREATE_SUSPENDED child's image (kernel32 child_image.rs) is unmapped from it; another
/// address: STATUS_NOT_MAPPED_VIEW. A running child's views aren't known here:
/// STATUS_NOT_MAPPED_VIEW (faked); a handle that isn't a process: STATUS_INVALID_HANDLE.
// Wine: dlls/ntdll/unix/virtual.c NtUnmapViewOfSection, unmap_view_of_section (find_view: any
// address inside the view)
#[win32_derive::dllexport]
pub fn NtUnmapViewOfSection(ctx: &mut Context, process: HANDLE, addr: u32) -> u32 {
    const STATUS_NOT_MAPPED_VIEW: u32 = 0xc000_0019;
    let h = process.to_raw();
    if h == crate::kernel32::CURRENT_PROCESS_HANDLE {
        let err = crate::kernel32::last_error();
        let ok = crate::kernel32::UnmapViewOfFile(ctx, addr);
        crate::kernel32::set_last_error(err);
        return if ok {
            STATUS_SUCCESS
        } else {
            STATUS_NOT_MAPPED_VIEW
        };
    }
    match crate::kernel32::suspended_child(h, |image, _| image.unmap(addr)) {
        Ok(true) => STATUS_SUCCESS,
        Ok(false) => STATUS_NOT_MAPPED_VIEW,
        Err(crate::kernel32::ChildTarget::Started) => {
            crate::faked::faked!(
                kind: "differs",
                "ntdll",
                "NtUnmapViewOfSection in a running child process: its views are another host process's (STATUS_NOT_MAPPED_VIEW)"
            );
            STATUS_NOT_MAPPED_VIEW
        }
        Err(crate::kernel32::ChildTarget::Own) => STATUS_INVALID_HANDLE,
    }
}

/// ProcessBasicInformation (0) or ProcessImageInformation (37) of a CREATE_SUSPENDED child that
/// hasn't run (kernel32 child_image.rs): (status, length), or None when `h` isn't one. The basic
/// information: ExitStatus STATUS_PENDING, its PEB, affinity 1, base priority 8 (normal), its
/// id and this process's; the image information is its exe's. Sizes as Wine's: basic
/// information at least 24 bytes (more is filled, then STATUS_INFO_LENGTH_MISMATCH), image
/// information exactly 48; a NULL or unmapped buffer STATUS_ACCESS_VIOLATION.
// Wine: dlls/ntdll/unix/process.c NtQueryInformationProcess (ProcessBasicInformation,
// ProcessImageInformation: the length must match exactly)
fn suspended_child_information(
    ctx: &mut Context,
    h: u32,
    class: u32,
    info: u32,
    size: u32,
) -> Option<(u32, u32)> {
    const STATUS_PENDING: u32 = 0x103;
    let bytes: Vec<u8> = crate::kernel32::suspended_child(h, |image, pid| {
        if class == 0 {
            let peb = crate::kernel32::CHILD_PEB;
            let parent = crate::kernel32::current_process_id();
            [STATUS_PENDING, peb, 1, 8, pid, parent]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect()
        } else {
            image.image_information().to_vec()
        }
    })
    .ok()?;
    let len = bytes.len() as u32;
    // ProcessBasicInformation: a larger buffer is filled too, then STATUS_INFO_LENGTH_MISMATCH;
    // ProcessImageInformation: the exact size only.
    if size < len || (class != 0 && size != len) {
        return Some((STATUS_INFO_LENGTH_MISMATCH, len));
    }
    // A NULL buffer is STATUS_ACCESS_VIOLATION (Wine: `if (!info)`); an unmapped one, or one
    // in page 0, faults on Windows (the kernel's probe: STATUS_ACCESS_VIOLATION) where Wine's
    // memcpy would raise: refused the same way, nothing written.
    let written = crate::kernel32::guest_range_mapped(info, len)
        && crate::guest::write_bytes(&mut ctx.memory, info, &bytes);
    // A larger basic information buffer ends STATUS_INFO_LENGTH_MISMATCH even after a fault
    // (Wine sets it last).
    let status = if size > len {
        STATUS_INFO_LENGTH_MISMATCH
    } else if written {
        STATUS_SUCCESS
    } else {
        STATUS_ACCESS_VIOLATION
    };
    Some((status, if written { len } else { 0 }))
}

/// NtQueryInformationProcess. ProcessVmCounters (3) of this process: VM_COUNTERS (44 bytes)
/// or VM_COUNTERS_EX (48, PrivateUsage = PagefileUsage); another size is
/// STATUS_INFO_LENGTH_MISMATCH (a larger one is still filled, as Wine's). The working set is
/// what GlobalMemoryStatusEx takes off the virtual range (its AvailVirtual, Wine's
/// "approximate" formula); virtual size and page-file use are that too (faked: no measured
/// counters). Another process, or another class: STATUS_INVALID_INFO_CLASS (logged).
// Wine: dlls/ntdll/unix/process.c NtQueryInformationProcess (ProcessVmCounters)
#[win32_derive::dllexport]
pub fn NtQueryInformationProcess(
    ctx: &mut Context,
    handle: HANDLE,
    class: u32,
    info: u32,
    size: u32,
    ret_len: u32,
) -> u32 {
    let current = handle.to_raw() == crate::kernel32::CURRENT_PROCESS_HANDLE;
    let (status, len) = if class == 3 && current {
        if size < 44 {
            (STATUS_INFO_LENGTH_MISMATCH, 48)
        } else {
            crate::faked::faked!(
                "ntdll",
                "NtQueryInformationProcess(ProcessVmCounters): sizes derived from GlobalMemoryStatusEx's made-up figures"
            );
            let (_, _, _, committed, working_set) = memory_pages();
            let pagefile = committed.saturating_mul(PAGE_SIZE);
            let vals: [u32; 12] = [
                working_set, // PeakVirtualSize
                working_set, // VirtualSize
                0,           // PageFaultCount
                working_set, // PeakWorkingSetSize
                working_set, // WorkingSetSize
                0,
                0,
                0,
                0,        // pool usage
                pagefile, // PagefileUsage
                pagefile, // PeakPagefileUsage
                pagefile, // PrivateUsage
            ];
            let mut vals = vals;
            if size < 48 {
                vals[11] = 0; // older Windows versions have no PrivateUsage
            }
            // Wine: memcpy(info, &pvmi, min(size, sizeof(pvmi))) (process.c:1220): never more
            // than the caller's buffer.
            let bytes: Vec<u8> = vals.into_iter().flat_map(u32::to_le_bytes).collect();
            let n = (size as usize).min(bytes.len());
            let mut status = match bytes.get(..n) {
                Some(b) if info != 0 && crate::guest::write_bytes(&mut ctx.memory, info, b) => {
                    STATUS_SUCCESS
                }
                _ => STATUS_ACCESS_VIOLATION,
            };
            if status == STATUS_SUCCESS && size != 44 && size != 48 {
                status = STATUS_INFO_LENGTH_MISMATCH;
            }
            (status, if size == 44 { 44 } else { 48 })
        }
    } else if let Some(r) = (!ctx.cpu.long_mode() && (class == 0 || class == 37))
        .then(|| suspended_child_information(ctx, handle.to_raw(), class, info, size))
        .flatten()
    {
        r
    } else {
        crate::faked::faked!(
            "ntdll",
            "NtQueryInformationProcess: only ProcessVmCounters of the current process, and ProcessBasicInformation / ProcessImageInformation of a suspended child: STATUS_INVALID_INFO_CLASS"
        );
        (STATUS_INVALID_INFO_CLASS, 0)
    };
    if ret_len != 0 {
        ctx.memory.write::<u32>(ret_len, len);
    }
    status
}
