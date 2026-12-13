//! ntdll.dll: the native API functions programs (and Wine's tests) look up by name.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

use crate::HANDLE;

const STATUS_SUCCESS: u32 = 0;
const STATUS_NOT_IMPLEMENTED: u32 = 0xc000_0002;
const STATUS_INVALID_HANDLE: u32 = 0xc000_0008;
const STATUS_INVALID_BUFFER_SIZE: u32 = 0xc000_0206;
const STATUS_INVALID_INFO_CLASS: u32 = 0xc000_0003;

/// NtQueueApcThread: `func(arg1, arg2, arg3)` queued to the thread, run in its next alertable
/// wait as QueueUserAPC's (whose single argument is the one-argument case of this).
// Wine: dlls/ntdll/unix/thread.c NtQueueApcThread (NtQueueApcThreadEx2)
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
    crate::kernel32::queue(tid, func, vec![arg1, arg2, arg3]);
    STATUS_SUCCESS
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
            let valid = handle.to_raw() == ctx.thread_handle
                || crate::kernel32::lock().objects.get(handle).is_some();
            if !valid {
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

/// NtQuerySystemInformation.
// Wine: dlls/ntdll/unix/system.c NtQuerySystemInformation
#[win32_derive::dllexport]
pub fn NtQuerySystemInformation(
    ctx: &mut Context,
    class: u32,
    info: u32,
    size: u32,
    ret_len: u32,
) -> u32 {
    let _ = (class, info, size);
    if ret_len != 0 {
        ctx.memory.write::<u32>(ret_len, 0);
    }
    STATUS_INVALID_INFO_CLASS
}

/// NtQueryInformationProcess.
// Wine: dlls/ntdll/unix/process.c NtQueryInformationProcess
#[win32_derive::dllexport]
pub fn NtQueryInformationProcess(
    ctx: &mut Context,
    handle: HANDLE,
    class: u32,
    info: u32,
    size: u32,
    ret_len: u32,
) -> u32 {
    let _ = (handle, class, info, size);
    if ret_len != 0 {
        ctx.memory.write::<u32>(ret_len, 0);
    }
    STATUS_INVALID_INFO_CLASS
}
