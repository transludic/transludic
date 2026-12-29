//! ntdll.dll: the native API functions programs (and Wine's tests) look up by name.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

use crate::HANDLE;

mod pc_to_file;
pub use pc_to_file::*;

const STATUS_SUCCESS: u32 = 0;
const STATUS_UNSUCCESSFUL: u32 = 0xc000_0001;
const STATUS_NOT_IMPLEMENTED: u32 = 0xc000_0002;
const STATUS_INVALID_HANDLE: u32 = 0xc000_0008;
const STATUS_INVALID_PARAMETER: u32 = 0xc000_000d;
const STATUS_INVALID_PARAMETER_1: u32 = 0xc000_00ef;
const STATUS_INVALID_IMAGE_FORMAT: u32 = 0xc000_007b;
const STATUS_DLL_NOT_FOUND: u32 = 0xc000_0135;
const STATUS_ENTRYPOINT_NOT_FOUND: u32 = 0xc000_0139;
const STATUS_INVALID_BUFFER_SIZE: u32 = 0xc000_0206;
const STATUS_INVALID_INFO_CLASS: u32 = 0xc000_0003;

/// LdrLoadDll: loads the DLL named by UNICODE_STRING `module_filename` and writes its handle to
/// `*module_handle`. Delegates to kernel32::dll::load_library_ex.
// Wine: dlls/ntdll/loader.c LdrLoadDll
#[win32_derive::dllexport]
pub fn LdrLoadDll(
    ctx: &mut Context,
    _path: u32,
    flags: u32,
    module_filename: u32,
    module_handle: u32,
) -> u32 {
    if module_filename == 0 || module_handle == 0 {
        return STATUS_INVALID_PARAMETER;
    }
    let Some(hdr) = crate::guest::bytes(&ctx.memory, module_filename, 8) else {
        return STATUS_INVALID_PARAMETER;
    };
    let byte_len = hdr
        .get(0..2)
        .and_then(|b| b.try_into().ok())
        .map(u16::from_le_bytes)
        .unwrap_or(0) as usize;
    let buf = hdr
        .get(4..8)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
        .unwrap_or(0);
    if buf == 0 {
        return STATUS_INVALID_PARAMETER;
    }
    let Some(raw) = crate::guest::bytes(&ctx.memory, buf, byte_len) else {
        return STATUS_INVALID_PARAMETER;
    };
    let units: Vec<u16> = raw
        .chunks_exact(2)
        .filter_map(|c| c.try_into().ok().map(u16::from_le_bytes))
        .collect();
    let name = String::from_utf16_lossy(&units);
    let load_flags = if flags != 0 {
        crate::guest::bytes(&ctx.memory, flags, 4)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
            .unwrap_or(0)
    } else {
        0
    };
    let dont_resolve = load_flags & 1 != 0;
    let prev_err = crate::last_error::read_last_error(ctx);
    let h = crate::kernel32::load_library_ex(
        ctx,
        crate::kernel32::trim_trailing_spaces(&name),
        dont_resolve,
    );
    if h != 0 {
        crate::kernel32::set_last_error(prev_err);
        if !crate::guest::write_bytes(&mut ctx.memory, module_handle, &h.to_le_bytes()) {
            return STATUS_INVALID_PARAMETER;
        }
        return STATUS_SUCCESS;
    }
    let err = crate::kernel32::last_error();
    crate::kernel32::set_last_error(prev_err);
    match err {
        2 | 3 | 126 => STATUS_DLL_NOT_FOUND,
        127 => STATUS_ENTRYPOINT_NOT_FOUND,
        193 => STATUS_INVALID_IMAGE_FORMAT,
        87 => STATUS_INVALID_PARAMETER,
        _ => STATUS_UNSUCCESSFUL,
    }
}

/// NtQuerySection: queries SectionBasicInformation (0) or SectionImageInformation (1) on a
/// file-mapping section handle.
// Wine: dlls/ntdll/unix/virtual.c NtQuerySection
#[win32_derive::dllexport]
pub fn NtQuerySection(
    ctx: &mut Context,
    handle: HANDLE,
    info_class: u32,
    info: u32,
    #[size_t] len: u32,
    ret_len: u32,
) -> u32 {
    crate::kernel32::nt_query_section(ctx, handle, info_class, info, len, ret_len)
}

/// NtMapViewOfSection: maps a view of a section into the current process.
// Wine: dlls/ntdll/unix/virtual.c NtMapViewOfSection
#[allow(clippy::too_many_arguments)]
#[win32_derive::dllexport]
pub fn NtMapViewOfSection(
    ctx: &mut Context,
    section: HANDLE,
    process: HANDLE,
    base_addr: u32,
    zero_bits: u32,
    commit_size: u32,
    offset: u32,
    view_size: u32,
    inherit: u32,
    alloc_type: u32,
    protect: u32,
) -> u32 {
    crate::kernel32::nt_map_view_of_section(
        ctx,
        section,
        process,
        base_addr,
        zero_bits,
        commit_size,
        offset,
        view_size,
        inherit,
        alloc_type,
        protect,
    )
}

// --- SList & RtlRunOnce ---------------------------------------------------------------------

// Wine: dlls/ntdll/sync.c RtlInitializeSListHead
#[win32_derive::dllexport]
pub fn RtlInitializeSListHead(ctx: &mut Context, list_head: u32) {
    crate::kernel32::InitializeSListHead(ctx, list_head);
}

// Wine: dlls/ntdll/sync.c RtlInterlockedPushEntrySList
#[win32_derive::dllexport]
pub fn RtlInterlockedPushEntrySList(ctx: &mut Context, list_head: u32, list_entry: u32) -> u32 {
    crate::kernel32::InterlockedPushEntrySList(ctx, list_head, list_entry)
}

// Wine: dlls/ntdll/sync.c RtlInterlockedPopEntrySList
#[win32_derive::dllexport]
pub fn RtlInterlockedPopEntrySList(ctx: &mut Context, list_head: u32) -> u32 {
    crate::kernel32::InterlockedPopEntrySList(ctx, list_head)
}

// Wine: dlls/ntdll/sync.c RtlInterlockedFlushSList
#[win32_derive::dllexport]
pub fn RtlInterlockedFlushSList(ctx: &mut Context, list_head: u32) -> u32 {
    crate::kernel32::InterlockedFlushSList(ctx, list_head)
}

// Wine: dlls/ntdll/sync.c RtlQueryDepthSList
#[win32_derive::dllexport]
pub fn RtlQueryDepthSList(ctx: &mut Context, list_head: u32) -> u16 {
    crate::kernel32::QueryDepthSList(ctx, list_head)
}

// Wine: dlls/ntdll/sync.c RtlFirstEntrySList
#[win32_derive::dllexport]
pub fn RtlFirstEntrySList(ctx: &mut Context, list_head: u32) -> u32 {
    ctx.memory.atomic_load::<u64>(list_head) as u32
}

// Wine: dlls/ntdll/sync.c RtlInterlockedPushListSListEx
#[win32_derive::dllexport]
pub fn RtlInterlockedPushListSListEx(
    ctx: &mut Context,
    list_head: u32,
    first: u32,
    last: u32,
    count: u32,
) -> u32 {
    crate::kernel32::slist_push_list(ctx, list_head, first, last, count)
}

/// RtlInterlockedPushListSList (x86 fastcall: ecx=ListHead, edx=List, [esp+4]=ListEnd, [esp+8]=Count).
// Wine: dlls/ntdll/sync.c RtlInterlockedPushListSList
#[win32_derive::dllexport]
pub fn RtlInterlockedPushListSList(ctx: &mut Context, last: u32, count: u32) -> u32 {
    crate::kernel32::slist_push_list_fastcall(ctx, last, count)
}

// Wine: dlls/ntdll/sync.c RtlRunOnceInitialize
#[win32_derive::dllexport]
pub fn RtlRunOnceInitialize(ctx: &mut Context, once: u32) {
    crate::guest::write_ptr(ctx, once, 0);
}

// Wine: dlls/ntdll/sync.c RtlRunOnceBeginInitialize
#[win32_derive::dllexport]
pub fn RtlRunOnceBeginInitialize(
    ctx: &mut Context,
    once: u32,
    flags: u32,
    context_ptr: u32,
) -> u32 {
    crate::kernel32::rtl_run_once_begin(ctx, once, flags, context_ptr)
}

// Wine: dlls/ntdll/sync.c RtlRunOnceComplete
#[win32_derive::dllexport]
pub fn RtlRunOnceComplete(ctx: &mut Context, once: u32, flags: u32, context: crate::Uptr) -> u32 {
    crate::kernel32::rtl_run_once_complete(ctx, once, flags, context.0)
}

// Wine: dlls/ntdll/sync.c RtlRunOnceExecuteOnce
#[win32_derive::dllexport]
pub fn RtlRunOnceExecuteOnce(
    ctx: &mut Context,
    once: u32,
    func: u32,
    param: crate::Uptr,
    context_ptr: u32,
) -> u32 {
    crate::kernel32::rtl_run_once_execute(ctx, once, func, param.0, context_ptr)
}

// --- heap helpers ---------------------------------------------------------------------------

// Wine: dlls/ntdll/rtl.c RtlGetNtGlobalFlags
#[win32_derive::dllexport]
pub fn RtlGetNtGlobalFlags(_ctx: &mut Context) -> u32 {
    0
}

// Wine: dlls/ntdll/heap.c RtlLockHeap
#[win32_derive::dllexport]
pub fn RtlLockHeap(ctx: &mut Context, handle: u32) -> bool {
    crate::kernel32::HeapLock(ctx, handle)
}

// Wine: dlls/ntdll/heap.c RtlUnlockHeap
#[win32_derive::dllexport]
pub fn RtlUnlockHeap(ctx: &mut Context, handle: u32) -> bool {
    crate::kernel32::HeapUnlock(ctx, handle)
}

// Wine: dlls/ntdll/heap.c RtlWalkHeap
#[win32_derive::dllexport]
pub fn RtlWalkHeap(ctx: &mut Context, handle: u32, entry: u32) -> u32 {
    crate::kernel32::rtl_walk_heap(ctx, handle, entry)
}

// Wine: dlls/ntdll/heap.c RtlGetUserInfoHeap
#[win32_derive::dllexport]
pub fn RtlGetUserInfoHeap(
    ctx: &mut Context,
    handle: u32,
    flags: u32,
    ptr: u32,
    user_value: u32,
    user_flags: u32,
) -> bool {
    crate::kernel32::rtl_get_user_info_heap(ctx, handle, flags, ptr, user_value, user_flags)
}

// Wine: dlls/ntdll/heap.c RtlSetUserValueHeap
#[win32_derive::dllexport]
pub fn RtlSetUserValueHeap(
    ctx: &mut Context,
    handle: u32,
    flags: u32,
    ptr: u32,
    user_value: u32,
) -> bool {
    crate::kernel32::rtl_set_user_value_heap(ctx, handle, flags, ptr, user_value)
}

// Wine: dlls/ntdll/heap.c RtlSetUserFlagsHeap
#[win32_derive::dllexport]
pub fn RtlSetUserFlagsHeap(
    ctx: &mut Context,
    handle: u32,
    flags: u32,
    ptr: u32,
    clear: u32,
    set: u32,
) -> bool {
    crate::kernel32::rtl_set_user_flags_heap(ctx, handle, flags, ptr, clear, set)
}

// --- thread info & VEH ----------------------------------------------------------------------

/// NtQueryInformationThread: supports ThreadBasicInformation (0, 28 bytes).
// Wine: dlls/ntdll/unix/thread.c NtQueryInformationThread
#[win32_derive::dllexport]
pub fn NtQueryInformationThread(
    ctx: &mut Context,
    handle: HANDLE,
    info_class: u32,
    info: u32,
    len: u32,
    ret_len: u32,
) -> u32 {
    if ret_len != 0 {
        let _ = crate::guest::write_bytes(&mut ctx.memory, ret_len, &0u32.to_le_bytes());
    }
    match info_class {
        0 => {
            // ThreadBasicInformation: 28 bytes on 32-bit
            if len != 28 {
                return STATUS_INFO_LENGTH_MISMATCH;
            }
            let Some((exit_status, teb_addr, tid, priority, base_priority)) =
                crate::kernel32::thread_basic_info(ctx, handle)
            else {
                return STATUS_INVALID_HANDLE;
            };
            let pid = crate::kernel32::GetCurrentProcessId(ctx);
            let mut out = Vec::with_capacity(28);
            for w in [
                exit_status,
                teb_addr,
                pid,
                tid,
                1u32, // AffinityMask
                priority as u32,
                base_priority as u32,
            ] {
                out.extend_from_slice(&w.to_le_bytes());
            }
            if !crate::guest::write_bytes(&mut ctx.memory, info, &out) {
                return 0xc000_0005; // STATUS_ACCESS_VIOLATION
            }
            if ret_len != 0 {
                let _ = crate::guest::write_bytes(&mut ctx.memory, ret_len, &28u32.to_le_bytes());
            }
            STATUS_SUCCESS
        }
        _ => {
            crate::faked::faked!(
                "ntdll",
                "NtQueryInformationThread: info class not implemented: STATUS_NOT_IMPLEMENTED"
            );
            STATUS_NOT_IMPLEMENTED
        }
    }
}

/// NtSetInformationThread: supports ThreadAffinityMask (4), ThreadIdealProcessor (13),
/// ThreadHideFromDebugger (17), ThreadPriority (2), ThreadBasePriority (3).
// Wine: dlls/ntdll/unix/thread.c NtSetInformationThread
#[win32_derive::dllexport]
pub fn NtSetInformationThread(
    ctx: &mut Context,
    handle: HANDLE,
    info_class: u32,
    info: u32,
    len: u32,
) -> u32 {
    const STATUS_ACCESS_VIOLATION: u32 = 0xc000_0005;
    if crate::kernel32::thread_basic_info(ctx, handle).is_none() {
        return STATUS_INVALID_HANDLE;
    }
    match info_class {
        2 => {
            // ThreadPriority
            if len != 4 {
                return STATUS_INVALID_PARAMETER;
            }
            if info == 0 {
                return STATUS_ACCESS_VIOLATION;
            }
            let Some(prio) = crate::guest::bytes(&ctx.memory, info, 4)
                .and_then(|b| b.try_into().ok())
                .map(i32::from_le_bytes)
            else {
                return STATUS_ACCESS_VIOLATION;
            };
            let status = crate::kernel32::set_thread_priority_nt(ctx, handle, prio);
            if status != STATUS_SUCCESS {
                return status;
            }
            crate::faked::faked!(
                kind: "differs",
                "ntdll",
                "NtSetInformationThread(ThreadPriority): priority is stored for NtQueryInformationThread; host thread scheduling is unchanged"
            );
            STATUS_SUCCESS
        }
        3 => {
            // ThreadBasePriority
            if len != 4 {
                return STATUS_INVALID_PARAMETER;
            }
            if info == 0 || crate::guest::bytes(&ctx.memory, info, 4).is_none() {
                return STATUS_ACCESS_VIOLATION;
            }
            crate::faked::faked!(
                "ntdll",
                "NtSetInformationThread(ThreadBasePriority): accepted without changing host thread priority"
            );
            STATUS_SUCCESS
        }
        4 => {
            // ThreadAffinityMask
            if len != 4 {
                return STATUS_INVALID_PARAMETER;
            }
            if info == 0 {
                return STATUS_ACCESS_VIOLATION;
            }
            let Some(mask) = crate::guest::bytes(&ctx.memory, info, 4)
                .and_then(|b| b.try_into().ok())
                .map(u32::from_le_bytes)
            else {
                return STATUS_ACCESS_VIOLATION;
            };
            if mask == 0 {
                return STATUS_INVALID_PARAMETER;
            }
            crate::faked::faked!(
                "ntdll",
                "NtSetInformationThread(ThreadAffinityMask): accepted without changing host thread affinity"
            );
            STATUS_SUCCESS
        }
        13 => {
            // ThreadIdealProcessor
            if len != 4 {
                return STATUS_INFO_LENGTH_MISMATCH;
            }
            if info == 0 {
                return STATUS_ACCESS_VIOLATION;
            }
            let Some(cpu) = crate::guest::bytes(&ctx.memory, info, 4)
                .and_then(|b| b.try_into().ok())
                .map(u32::from_le_bytes)
            else {
                return STATUS_ACCESS_VIOLATION;
            };
            if cpu > 32 {
                return STATUS_INVALID_PARAMETER;
            }
            crate::faked::faked!(
                "ntdll",
                "NtSetInformationThread(ThreadIdealProcessor): accepted without pinning to a host CPU"
            );
            STATUS_SUCCESS
        }
        17 => {
            // ThreadHideFromDebugger
            if len != 0 {
                return STATUS_INFO_LENGTH_MISMATCH;
            }
            crate::faked::faked!(
                "ntdll",
                "NtSetInformationThread(ThreadHideFromDebugger): no debugger attached; accepted as no-op"
            );
            STATUS_SUCCESS
        }
        _ => {
            crate::faked::faked!(
                "ntdll",
                "NtSetInformationThread: info class not implemented: STATUS_NOT_IMPLEMENTED"
            );
            STATUS_NOT_IMPLEMENTED
        }
    }
}

// Wine: dlls/ntdll/exception.c RtlAddVectoredExceptionHandler
#[win32_derive::dllexport]
pub fn RtlAddVectoredExceptionHandler(ctx: &mut Context, first: u32, handler: u32) -> u32 {
    crate::kernel32::AddVectoredExceptionHandler(ctx, first, handler)
}

// Wine: dlls/ntdll/exception.c RtlRemoveVectoredExceptionHandler
#[win32_derive::dllexport]
pub fn RtlRemoveVectoredExceptionHandler(ctx: &mut Context, handle: u32) -> u32 {
    crate::kernel32::RemoveVectoredExceptionHandler(ctx, handle)
}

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
    arg1: crate::Uptr,
    arg2: crate::Uptr,
    arg3: crate::Uptr,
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
    crate::kernel32::queue(tid, func, vec![arg1.0, arg2.0, arg3.0]);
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
    raw == ctx.thread_handle
        || (raw != 0 && raw == crate::kernel32::cwd_handle())
        || crate::kernel32::lock().objects.get(handle).is_some()
        || crate::kernel32::selfproc::is_open(raw)
}

/// Map generic file rights to specific rights for ObjectBasicInformation::GrantedAccess.
fn map_granted_access(access: u32) -> u32 {
    let mut a = access;
    if a & 0x8000_0000 != 0 {
        a |= 0x0012_0089; // FILE_GENERIC_READ
    }
    if a & 0x4000_0000 != 0 {
        a |= 0x0012_0116; // FILE_GENERIC_WRITE
    }
    if a & 0x2000_0000 != 0 {
        a |= 0x0012_00a0; // FILE_GENERIC_EXECUTE
    }
    if a & 0x1000_0000 != 0 {
        a |= 0x001f_01ff; // FILE_ALL_ACCESS
    }
    a & 0x01ff_ffff
}

/// NtQueryObject. Supports ObjectBasicInformation (0) and ObjectHandleFlagInformation (4).
/// Name (1), Type (2), and Types (3) remain STATUS_NOT_IMPLEMENTED.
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
        0 => {
            // ObjectBasicInformation (56 bytes: Attributes, GrantedAccess, HandleCount, PointerCount, ...)
            if len < 56 {
                return STATUS_INFO_LENGTH_MISMATCH;
            }
            let raw = handle.to_raw();
            if !handle_is_open(ctx, handle) {
                return STATUS_INVALID_HANDLE;
            }
            let granted = if raw != 0 && raw == crate::kernel32::cwd_handle() {
                0x0010_0020 // FILE_TRAVERSE | SYNCHRONIZE
            } else if let Some(acc) = crate::kernel32::file_handle_access(raw) {
                map_granted_access(acc)
            } else {
                0x001f_01ff
            };
            let mut buf = Vec::with_capacity(56);
            for w in [0u32, granted, 1u32, 1u32] {
                buf.extend_from_slice(&w.to_le_bytes());
            }
            buf.resize(56, 0);
            if !crate::guest::write_bytes(&mut ctx.memory, ptr, &buf) {
                return 0xc000_0005; // STATUS_ACCESS_VIOLATION
            }
            if used_len != 0 {
                ctx.memory.write::<u32>(used_len, 56);
            }
            STATUS_SUCCESS
        }
        4 => {
            if len < 2 {
                return STATUS_INVALID_BUFFER_SIZE;
            }
            if !handle_is_open(ctx, handle) {
                return STATUS_INVALID_HANDLE;
            }
            let flags = crate::kernel32::get_flags(handle.to_raw());
            ctx.memory
                .write::<[u8; 2]>(ptr, [u8::from(flags & 1 != 0), u8::from(flags & 2 != 0)]);
            if used_len != 0 {
                ctx.memory.write::<u32>(used_len, 2);
            }
            STATUS_SUCCESS
        }
        _ => {
            crate::faked::faked!(
                "ntdll",
                "NtQueryObject: name/type information not tracked: STATUS_NOT_IMPLEMENTED"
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
            NtQueueApcThread(
                &mut ctx,
                HANDLE::from_raw(0x7777),
                0x1000,
                crate::Uptr(1),
                crate::Uptr(2),
                crate::Uptr(3)
            ),
            STATUS_INVALID_HANDLE
        );
        assert_eq!(
            NtQueueApcThread(
                &mut ctx,
                me,
                0x1000,
                crate::Uptr(1),
                crate::Uptr(2),
                crate::Uptr(3)
            ),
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
            STATUS_SUCCESS
        );
        assert_eq!(ctx.memory.read::<u32>(used), 56);
        assert_eq!(
            NtQueryObject(&mut ctx, me, 1, out, 56, used),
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

const STATUS_NO_MEMORY: u32 = 0xc000_0017;
const STATUS_INVALID_PARAMETER_2: u32 = 0xc000_00f0;
const STATUS_BUFFER_OVERFLOW: u32 = 0x8000_0005;
const STATUS_OBJECT_NAME_INVALID: u32 = 0xc000_0033;

/// A block of `size` bytes from the process heap (RtlAllocateHeap(GetProcessHeap(), 0, size)):
/// the heap RtlFreeUnicodeString gives Rtl*String buffers back to. 0 when it is full.
fn process_heap_alloc(ctx: &mut Context, size: u32) -> u32 {
    let heap = crate::kernel32::GetProcessHeap(ctx);
    crate::kernel32::HeapAlloc(ctx, heap, crate::kernel32::HEAP_FLAGS::empty(), size)
}

/// The UTF-16 units of the NUL-terminated string at `addr`.
fn read_wide(ctx: &Context, addr: u32) -> Vec<u16> {
    let mut out = Vec::new();
    loop {
        let c = ctx
            .memory
            .read::<u16>(addr.wrapping_add((out.len() as u32).wrapping_mul(2)));
        if c == 0 || out.len() >= 0x7fff {
            return out;
        }
        out.push(c);
    }
}

/// UNICODE_STRING at `target` over a new process-heap buffer holding `units` and a NUL.
/// STATUS_OBJECT_NAME_INVALID past a 16-bit size, STATUS_NO_MEMORY on a full heap.
fn alloc_unicode_string(ctx: &mut Context, target: u32, units: &[u16]) -> u32 {
    let Some(max) = u16::try_from(units.len().saturating_add(1).saturating_mul(2)).ok() else {
        return STATUS_OBJECT_NAME_INVALID;
    };
    let buf = process_heap_alloc(ctx, max.into());
    if buf == 0 {
        return STATUS_NO_MEMORY;
    }
    for (i, &u) in units.iter().chain(&[0]).enumerate() {
        ctx.memory
            .write::<u16>(buf.wrapping_add((i as u32).wrapping_mul(2)), u);
    }
    ctx.memory.write::<u16>(target, max.wrapping_sub(2));
    ctx.memory.write::<u16>(target.wrapping_add(2), max);
    ctx.memory.write::<u32>(target.wrapping_add(4), buf);
    STATUS_SUCCESS
}

/// RtlAnsiStringToUnicodeString: the ANSI_STRING's bytes in the ANSI code page as UTF-16,
/// NUL-terminated, in a new process-heap buffer (`alloc`) or the UNICODE_STRING's own one.
/// The needed size (with the NUL) past 0xffff is STATUS_INVALID_PARAMETER_2; past the own
/// buffer's MaximumLength STATUS_BUFFER_OVERFLOW (Length is set first either way). With
/// `doalloc`, MaximumLength and Buffer are stored before the allocation is checked: a failed one
/// leaves Buffer NULL (STATUS_NO_MEMORY), so RtlFreeUnicodeString frees nothing. `doalloc` is a
/// BOOLEAN, one byte: only the low byte of its stack slot counts.
// provenance: wine-informed dlls/ntdll/rtlstr.c RtlAnsiStringToUnicodeString
// Wine: dlls/ntdll/rtlstr.c RtlAnsiStringToUnicodeString (572-575), RtlAnsiStringToUnicodeSize
#[win32_derive::dllexport]
pub fn RtlAnsiStringToUnicodeString(ctx: &mut Context, uni: u32, ansi: u32, doalloc: u32) -> u32 {
    let alloc = doalloc & 0xff != 0;
    let len = ctx.memory.read::<u16>(ansi);
    let src = ctx.memory.read::<u32>(ansi.wrapping_add(4));
    let bytes: Vec<u8> = (0..u32::from(len))
        .map(|i| ctx.memory.read::<u8>(src.wrapping_add(i)))
        .collect();
    let cp = crate::kernel32::thread_code_page(ctx, 0); // CP_ACP
    let wide = crate::kernel32::mb_to_unicode(cp, 0, &bytes);
    let total = wide.len().saturating_add(1).saturating_mul(2);
    let Ok(total) = u16::try_from(total) else {
        return STATUS_INVALID_PARAMETER_2;
    };
    ctx.memory.write::<u16>(uni, total.wrapping_sub(2));
    let buf = if alloc {
        ctx.memory.write::<u16>(uni.wrapping_add(2), total);
        let buf = process_heap_alloc(ctx, total.into());
        ctx.memory.write::<u32>(uni.wrapping_add(4), buf);
        if buf == 0 {
            return STATUS_NO_MEMORY;
        }
        buf
    } else {
        if total > ctx.memory.read::<u16>(uni.wrapping_add(2)) {
            return STATUS_BUFFER_OVERFLOW;
        }
        ctx.memory.read::<u32>(uni.wrapping_add(4))
    };
    for (i, &u) in wide.iter().chain(&[0]).enumerate() {
        ctx.memory
            .write::<u16>(buf.wrapping_add((i as u32).wrapping_mul(2)), u);
    }
    STATUS_SUCCESS
}

/// RtlFreeUnicodeString: the buffer back to the process heap and the UNICODE_STRING zeroed;
/// nothing for a NULL buffer.
// provenance: wine-informed dlls/ntdll/rtlstr.c RtlFreeUnicodeString
// Wine: dlls/ntdll/rtlstr.c RtlFreeUnicodeString
#[win32_derive::dllexport]
pub fn RtlFreeUnicodeString(ctx: &mut Context, string: u32) {
    let buf = ctx.memory.read::<u32>(string.wrapping_add(4));
    if buf == 0 {
        return;
    }
    let heap = crate::kernel32::GetProcessHeap(ctx);
    crate::kernel32::HeapFree(ctx, heap, 0, crate::Ptr::new(buf));
    ctx.memory.write::<u32>(string, 0);
    ctx.memory.write::<u32>(string.wrapping_add(4), 0);
}

/// RtlDosPathNameToNtPathName_U: the NT name of a DOS path, "\??\" before its full path
/// (GetFullPathName's: kernel32::full_path), in a new process-heap UNICODE_STRING:
/// - "\\?\x" and "\??\x" are taken as they are, "\\?\" turned into "\??\";
/// - a UNC path "\\server\share" becomes "\??\UNC\server\share", a "\\.\x" device "\??\x";
/// - `file_part` (if asked) points at the last component in that buffer, NULL after a
///   trailing separator; a CURDIR `cd` is zeroed (Wine doesn't fill it either).
///
/// NULL, "" or spaces only is FALSE (STATUS_OBJECT_NAME_INVALID). Not modelled (faked!): DOS
/// device names ("C:\x\nul" -> "\??\nul"; RtlIsDosDeviceName_U) go through as files.
// provenance: wine-informed dlls/ntdll/path.c RtlDosPathNameToNtPathName_U_WithStatus
// Wine: dlls/ntdll/path.c RtlDosPathNameToNtPathName_U, RtlDosPathNameToNtPathName_U_WithStatus
#[win32_derive::dllexport]
pub fn RtlDosPathNameToNtPathName_U(
    ctx: &mut Context,
    dos_path: u32,
    ntpath: u32,
    file_part: u32,
    cd: u32,
) -> bool {
    if cd != 0 {
        // CURDIR: UNICODE_STRING DosPath, HANDLE Handle (12 bytes on 32-bit).
        for i in 0..3u32 {
            ctx.memory
                .write::<u32>(cd.wrapping_add(i.wrapping_mul(4)), 0);
        }
    }
    if dos_path == 0 || ctx.memory.read::<u16>(dos_path) == 0 {
        return false;
    }
    let units = read_wide(ctx, dos_path);
    let text = String::from_utf16_lossy(&units);
    // A name of spaces only has no full path (Wine: ntdll tests path.c error_paths 579-591).
    if text.chars().all(|c| c == ' ') {
        return false;
    }
    let bs = u16::from(b'\\');
    // The file part's length in characters: Wine takes it from the NT name itself for a
    // passthrough (the text after its last '\'), else from the DOS full path, where the last
    // '\' must be at index 2 or later (so "\\foo" has none), then points at that many
    // characters before the NT name's end.
    let (nt, part_len): (Vec<u16>, usize) = if (text.starts_with("\\\\?\\")
        || text.starts_with("\\??\\"))
        && units.len() > 4
        || text.eq_ignore_ascii_case("\\\\.\\CON")
    {
        let nt: Vec<u16> = units
            .iter()
            .enumerate()
            .map(|(i, &c)| if i == 1 || i == 2 { u16::from(b'?') } else { c })
            .collect();
        let len = nt
            .iter()
            .rposition(|&c| c == bs)
            .map_or(0, |i| nt.len().saturating_sub(i).saturating_sub(1));
        (nt, len)
    } else if let Some(dev) = local_device_path(&text) {
        // "\\.\x" and "//./x" (and "\\?" with a '/'): the device path, collapsed.
        let len = if dev.is_empty() || dev.ends_with('\\') {
            0
        } else {
            dev.rsplit('\\')
                .next()
                .map_or(0, |p| p.encode_utf16().count())
        };
        (format!("\\??\\{dev}").encode_utf16().collect(), len)
    } else {
        if is_dos_device_name(&text) {
            crate::faked::faked!(
                "ntdll",
                "RtlDosPathNameToNtPathName_U of a DOS device name (NUL, CON, COM1...): a file path, not \\??\\<device>"
            );
        }
        let full = crate::kernel32::full_path(&text);
        let wide: Vec<u16> = full.encode_utf16().collect();
        let len = match wide.iter().rposition(|&c| c == bs) {
            Some(i) if i >= 2 => wide.len().saturating_sub(i).saturating_sub(1),
            _ => 0,
        };
        let tail = if let Some(dev) = full
            .strip_prefix("\\\\.\\")
            .or_else(|| full.strip_prefix("\\\\?\\"))
        {
            dev.to_string()
        } else if let Some(unc) = full.strip_prefix("\\\\") {
            format!("UNC\\{unc}")
        } else {
            full
        };
        (format!("\\??\\{tail}").encode_utf16().collect(), len)
    };
    if alloc_unicode_string(ctx, ntpath, &nt) != STATUS_SUCCESS {
        return false;
    }
    if file_part != 0 {
        // Wine: path.c RtlGetFullPathName_UEx "find file part" (ptr >= buffer + 2 && *++ptr),
        // RtlDosPathNameToNtPathName_U_WithStatus (the same characters at the NT name's end).
        let buf = ctx.memory.read::<u32>(ntpath.wrapping_add(4));
        let part = if part_len == 0 {
            0
        } else {
            let at = nt.len().saturating_sub(part_len) as u32;
            buf.wrapping_add(at.wrapping_mul(2))
        };
        ctx.memory.write::<u32>(file_part, part);
    }
    true
}

/// A local-device path's device part ("\\\\.\\x", "//./x", "//?/x": two separators, '.' or '?',
/// then the end or a separator), as RtlGetFullPathName_U collapses it: separators to '\\', "."
/// and ".." components taken out, the last one's trailing dots and spaces dropped, a trailing
/// separator kept after a component (ntdll tests path.c 497-534). None for other paths.
// provenance: wine-informed dlls/ntdll/path.c RtlDosPathNameToNtPathName_U_WithStatus (the
// RtlPathTypeLocalDevice case: offset 4), collapse_path
fn local_device_path(text: &str) -> Option<String> {
    let sep = |c: char| c == '\\' || c == '/';
    let mut chars = text.chars();
    let (a, b, c) = (chars.next()?, chars.next()?, chars.next()?);
    let rest = chars.as_str();
    if !sep(a) || !sep(b) || !(c == '.' || c == '?') || !(rest.is_empty() || rest.starts_with(sep))
    {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for p in rest.split(sep) {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    let trailing = rest.ends_with(sep) && rest.split(sep).last() == Some("");
    let last = parts.pop().map(|p| p.trim_end_matches(['.', ' ']));
    let mut out = parts.join("\\");
    if let Some(last) = last {
        if !out.is_empty() {
            out.push('\\');
        }
        out.push_str(last);
        if trailing {
            out.push('\\');
        }
    }
    Some(out)
}

/// Whether the last component of `path` is a DOS device name (CON, PRN, AUX, NUL, COM1-9,
/// LPT1-9; an extension or a trailing ':' allowed, case-insensitive).
// provenance: wine-informed dlls/ntdll/path.c RtlIsDosDeviceName_U (the names)
fn is_dos_device_name(path: &str) -> bool {
    let last = path.rsplit(['\\', '/']).next().unwrap_or(path);
    let last = last
        .get(2..)
        .filter(|_| last.as_bytes().get(1) == Some(&b':'))
        .unwrap_or(last);
    let base = last
        .split(['.', ':'])
        .next()
        .unwrap_or("")
        .trim_end_matches(' ');
    let up = base.to_ascii_uppercase();
    matches!(up.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (up.len() == 4
            && (up.starts_with("COM") || up.starts_with("LPT"))
            && matches!(up.as_bytes().get(3), Some(b'1'..=b'9')))
}

/// NtCreateFile of a file or directory by its NT name: "\??\<DOS path>" (also "\DosDevices\",
/// and "\??\UNC\server\share" for "\\server\share"), opened as CreateFileW opens it
/// (kernel32::nt_create_file has the disposition, option and status rules). `*handle` and the
/// IO_STATUS_BLOCK (Status, Information: FILE_OPENED, FILE_CREATED...) are written on success;
/// the status is written to the block on failure too, except for the first parameter checks
/// (no OBJECT_ATTRIBUTES or name; FILE_SYNCHRONOUS_IO_* without SYNCHRONIZE:
/// STATUS_INVALID_PARAMETER, nothing written). The thread's last error is kept.
///
/// Not modelled (faked!): a RootDirectory-relative name and an extended-attribute buffer
/// (STATUS_NOT_IMPLEMENTED); other object-namespace names such as "\Device\ConDrv\Output"
/// (STATUS_OBJECT_PATH_NOT_FOUND: no device namespace here).
// provenance: wine-informed dlls/ntdll/unix/file.c NtCreateFile
// Wine: dlls/ntdll/unix/file.c NtCreateFile (a name without a leading backslash and no root:
// STATUS_OBJECT_PATH_SYNTAX_BAD, nt_to_unix_file_name); server/fd.c open_fd
#[win32_derive::dllexport]
pub fn NtCreateFile(
    ctx: &mut Context,
    handle: u32,
    access: u32,
    attr: u32,
    io: u32,
    _alloc_size: u32,
    attributes: u32,
    sharing: u32,
    disposition: u32,
    options: u32,
    ea_buffer: u32,
    _ea_length: u32,
) -> u32 {
    const STATUS_OBJECT_PATH_SYNTAX_BAD: u32 = 0xc000_003b;
    const STATUS_OBJECT_PATH_NOT_FOUND: u32 = 0xc000_003a;
    const STATUS_INVALID_PARAMETER: u32 = 0xc000_000d;
    const STATUS_OBJECT_NAME_NOT_FOUND: u32 = 0xc000_0034;
    // *handle is 0 before any check (Wine: unix/file.c NtCreateFile's first statement).
    if handle != 0 {
        ctx.memory.write::<u32>(handle, 0);
    }
    // OBJECT_ATTRIBUTES: Length, RootDirectory, ObjectName, Attributes, ...
    let name_ptr = if attr != 0 {
        ctx.memory.read::<u32>(attr.wrapping_add(8))
    } else {
        0
    };
    // Refused before anything is written (Wine's first checks): no attributes or name, and
    // synchronous I/O without SYNCHRONIZE access.
    if name_ptr == 0 || options & 0x30 != 0 && access & 0x10_0000 == 0 {
        return STATUS_INVALID_PARAMETER;
    }
    let status = 'open: {
        let root = ctx.memory.read::<u32>(attr.wrapping_add(4));
        if root != 0 || ea_buffer != 0 {
            crate::faked::faked!(
                "ntdll",
                "NtCreateFile with a RootDirectory or an EA buffer: STATUS_NOT_IMPLEMENTED"
            );
            break 'open (STATUS_NOT_IMPLEMENTED, 0, 0);
        }
        let len = ctx.memory.read::<u16>(name_ptr) >> 1;
        let buf = ctx.memory.read::<u32>(name_ptr.wrapping_add(4));
        let units: Vec<u16> = (0..u32::from(len))
            .map(|i| ctx.memory.read::<u16>(buf.wrapping_add(i.wrapping_mul(2))))
            .collect();
        let name = String::from_utf16_lossy(&units);
        if !name.starts_with('\\') {
            break 'open (STATUS_OBJECT_PATH_SYNTAX_BAD, 0, 0);
        }
        let dos = name.strip_prefix("\\??\\").or_else(|| {
            name.get(..12)
                .filter(|p| p.eq_ignore_ascii_case("\\DosDevices\\"))
                .and_then(|_| name.get(12..))
        });
        let Some(dos) = dos else {
            crate::faked::faked!(
                "ntdll",
                "NtCreateFile of an object-namespace name other than \\??\\ (\\Device\\...): STATUS_OBJECT_PATH_NOT_FOUND"
            );
            break 'open (STATUS_OBJECT_PATH_NOT_FOUND, 0, 0);
        };
        let dos = match dos.get(..4) {
            Some(p) if p.eq_ignore_ascii_case("UNC\\") => {
                format!("\\\\{}", dos.get(4..).unwrap_or(""))
            }
            _ => dos.to_string(),
        };
        // After "\??\" comes a DOS device: a drive ("C:") or UNC. Another name is looked up as
        // a device in \?? (Wine: unix/file.c nt_to_unix_file_name_no_root -> get_dos_device, then
        // the server's object namespace): no such object, not a file of the current directory.
        let drive = dos.as_bytes().get(1) == Some(&b':')
            && dos.as_bytes().first().is_some_and(u8::is_ascii_alphabetic);
        if !drive && !dos.starts_with("\\\\") {
            crate::faked::faked!(
                "ntdll",
                "NtCreateFile of a \\??\\ device name other than a drive or UNC (CONIN$, NUL, COM1...): not found"
            );
            let status = if dos.contains('\\') {
                STATUS_OBJECT_PATH_NOT_FOUND
            } else {
                STATUS_OBJECT_NAME_NOT_FOUND
            };
            break 'open (status, 0, 0);
        }
        // (It puts the last error back: the one the program may have written to its TEB.)
        crate::last_error::read_last_error(ctx);
        crate::kernel32::nt_create_file(&dos, access, attributes, sharing, disposition, options)
    };
    let (status, h, info) = status;
    if status == STATUS_SUCCESS {
        crate::kernel32::deliver(ctx);
        if handle != 0 {
            ctx.memory.write::<u32>(handle, h);
        }
    }
    // The block's Status either way; its Information only on success (Wine: `done:` stores
    // io->Status alone).
    if io != 0 {
        ctx.memory.write::<u32>(io, status);
        if status == STATUS_SUCCESS {
            ctx.memory.write::<u32>(io.wrapping_add(4), info);
        }
    }
    status
}

/// NtQueryInformationFile: an open file's information class into `buffer`, Status and
/// Information in `io` (kernel32/ntquery_file.rs).
// Wine: dlls/ntdll/unix/file.c NtQueryInformationFile
#[win32_derive::dllexport]
pub fn NtQueryInformationFile(
    ctx: &mut Context,
    handle: u32,
    io: u32,
    buffer: u32,
    length: u32,
    class: u32,
) -> u32 {
    crate::kernel32::nt_query_information_file(ctx, handle, io, buffer, length, class)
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

/// NtWaitForSingleObject: waits for one object; GetCurrentProcess() and GetCurrentThread()'s
/// pseudo-handles are taken, the standard handle constants are no handles (Wine: kernel32 tests
/// sync.c test_WaitForSingleObject).
// provenance: clean (Wine 12 dlls/kernel32/tests/sync.c, ZwWaitForSingleObject page)
#[win32_derive::dllexport]
pub fn NtWaitForSingleObject(
    ctx: &mut Context,
    handle: HANDLE,
    alertable: u32, // BOOLEAN: the low byte
    timeout: u32,
) -> u32 {
    let handles = crate::kernel32::single_wait(&handle);
    crate::kernel32::nt_wait(ctx, handles, false, alertable & 0xff != 0, timeout)
}

/// NtWaitForMultipleObjects: waits for any or all of `count` objects, no pseudo-handle among
/// them (Wine: kernel32 tests sync.c test_WaitForMultipleObjects; include/ntdef.h WAIT_TYPE).
// provenance: clean (Wine 12 dlls/kernel32/tests/sync.c, ZwWaitForSingleObject page)
#[win32_derive::dllexport]
pub fn NtWaitForMultipleObjects(
    ctx: &mut Context,
    count: u32,
    handles: u32,
    wait_type: u32,
    alertable: u32, // BOOLEAN: the low byte
    timeout: u32,
) -> u32 {
    // (The status for the count, and that any type but WaitAll is taken as WaitAny:
    // tools/wineprobe/nt_wait.c.)
    if count == 0 || count > 64 {
        return STATUS_INVALID_PARAMETER_1;
    }
    let all = wait_type == 0; // WaitAll
    let size: usize = if ctx.cpu.long_mode() { 8 } else { 4 };
    if crate::guest::bytes(&ctx.memory, handles, size.saturating_mul(count as usize)).is_none() {
        return STATUS_ACCESS_VIOLATION;
    }
    let handles = crate::kernel32::read_handles(ctx, count, crate::Ptr::new(handles));
    crate::kernel32::nt_wait(ctx, &handles, all, alertable & 0xff != 0, timeout)
}

/// NtQuerySystemTime: the time as a FILETIME (GetSystemTimeAsFileTime's).
// provenance: wine-informed dlls/ntdll/unix/sync.c NtQuerySystemTime
// Wine: dlls/ntdll/unix/sync.c NtQuerySystemTime
#[win32_derive::dllexport]
pub fn NtQuerySystemTime(ctx: &mut Context, time: u32) -> u32 {
    crate::kernel32::GetSystemTimeAsFileTime(ctx, time);
    STATUS_SUCCESS
}

/// RtlGetCurrentPeb: the process's PEB, TEB->Peb of the calling thread (kernel32 tests
/// console.c reads ProcessParameters->ConsoleHandle and ConsoleFlags through it, 4585, 781).
// provenance: wine-informed dlls/ntdll/process.c RtlGetCurrentPeb
// Wine: dlls/ntdll/process.c RtlGetCurrentPeb (NtCurrentTeb()->Peb)
#[win32_derive::dllexport]
pub fn RtlGetCurrentPeb(ctx: &mut Context) -> u32 {
    // TEB->Peb: offset 0x60 of the 64-bit TEB gs points at, 0x30 of the 32-bit one at fs
    // (winternl.h).
    #[cfg(feature = "x64")]
    if ctx.cpu.long_mode() {
        let at = (ctx.cpu64.regs.gs_base as u32).wrapping_add(0x60);
        return crate::guest::bytes(&ctx.memory, at, 8)
            .and_then(|b| b.try_into().ok())
            .map_or(0, |b| u64::from_le_bytes(b) as u32);
    }
    let fs = ctx.cpu.regs.fs_base;
    crate::guest::bytes(&ctx.memory, fs.wrapping_add(0x30), 4)
        .and_then(|b| b.try_into().ok())
        .map_or(0, u32::from_le_bytes)
}

/// RtlImageNtHeader: the NT headers of the image at `hModule` (its DOS header's e_lfanew), or
/// NULL when there is no "MZ" there or no "PE\0\0" at e_lfanew, or the memory isn't readable.
// provenance: wine-informed dlls/ntdll/loader.c RtlImageNtHeader
// Wine: dlls/ntdll/loader.c RtlImageNtHeader (IMAGE_DOS_SIGNATURE, then IMAGE_NT_SIGNATURE at
// e_lfanew; a page fault reading either is NULL)
#[win32_derive::dllexport]
pub fn RtlImageNtHeader(ctx: &mut Context, hModule: u32) -> u32 {
    let read = |at: u32, len: usize| crate::guest::bytes(&ctx.memory, at, len);
    if read(hModule, 2) != Some(b"MZ".as_slice()) {
        return 0;
    }
    let Some(lfanew) = read(hModule.wrapping_add(0x3c), 4)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
    else {
        return 0;
    };
    let nt = hModule.wrapping_add(lfanew);
    if read(nt, 4) != Some(b"PE\0\0".as_slice()) {
        return 0;
    }
    nt
}

#[cfg(test)]
#[path = "ntdll_sysinfo_tests.rs"]
mod sysinfo_tests;

#[cfg(test)]
#[path = "ntdll_file_tests.rs"]
mod file_tests;

#[cfg(test)]
#[path = "ntdll_rtlpeb_tests.rs"]
mod rtlpeb_tests;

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
    if crate::kernel32::selfproc::is_current(h) {
        let err = crate::last_error::read_last_error(ctx);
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
    let current = crate::kernel32::selfproc::is_current(handle.to_raw());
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
    } else if let Some(r) = (class == 24)
        .then(|| crate::kernel32::query_session(ctx, handle.to_raw(), info, size))
        .flatten()
    {
        r // ProcessSessionInformation (kernel32/session.rs)
    } else {
        crate::faked::faked!(
            "ntdll",
            "NtQueryInformationProcess: only ProcessVmCounters and ProcessSessionInformation of the current process, and ProcessBasicInformation / ProcessImageInformation of a suspended child: STATUS_INVALID_INFO_CLASS"
        );
        (STATUS_INVALID_INFO_CLASS, 0)
    };
    if ret_len != 0 {
        ctx.memory.write::<u32>(ret_len, len);
    }
    status
}
