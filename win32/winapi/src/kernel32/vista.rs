// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// temp_file_name is a port of Wine's GetTempFileNameW; the rest is this project's. See NOTICE and
// doc/LICENSING.md.
// Wine 12.0-rc1 dlls/kernelbase/file.c:
//   Copyright 1993 John Burton
//   Copyright 1996, 2004 Alexandre Julliard
//   Copyright 2008 Jeff Zaroyko
// Wine 12.0-rc1 dlls/kernelbase/string.c:
//   Copyright 2019 Nikolay Sivov for CodeWeavers
// Wine 12.0-rc1 dlls/ntdll/unix/virtual.c:
//   Copyright 1997, 2002, 2020 Alexandre Julliard
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

//! kernel32 functions of the newer (Vista/7-era) CRT and SDL2, and file mappings: what Warcraft
//! II Remastered's statically linked MSVC 14.38 CRT, SDL 2.30.1 and Storm call.

#![allow(non_snake_case, unused_variables)]

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex};

use runtime::Context;

use super::wide::{file_attributes, find_data_w, put_wstr, wstr};
use crate::{
    HANDLE, Ptr, Uptr,
    guest::{read_ptr, write_ptr},
    kernel32::{self, Object, find_entries, lock, set_last_error},
};

const ERROR_INVALID_HANDLE: u32 = 6;

// --- pointers, lists, CPU -------------------------------------------------------------------

/// No pointer obfuscation: Encode/DecodePointer are the identity (they only have to round-trip).
// Wine: dlls/ntdll/rtl.c RtlEncodePointer
#[win32_derive::dllexport]
pub fn EncodePointer(_ctx: &mut Context, Ptr: Uptr) -> Uptr {
    pointer_identity(Ptr)
}
// Wine: dlls/ntdll/rtl.c RtlDecodePointer
#[win32_derive::dllexport]
pub fn DecodePointer(_ctx: &mut Context, Ptr: Uptr) -> Uptr {
    pointer_identity(Ptr)
}

/// Encode/DecodePointer's shared identity, logged once for both.
fn pointer_identity(ptr: Uptr) -> Uptr {
    // Wine: dlls/ntdll/rtl.c RtlEncodePointer/RtlDecodePointer rotate the pointer XORed with
    // the process cookie; only the round trip is observable to a well-behaved program.
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "EncodePointer/DecodePointer: the identity, not Windows' process-cookie encoding"
    );
    ptr
}

/// SLIST_HEADER (8 bytes: Next, Depth (u16), Sequence (u16)), all zero. A 64-bit program's is
/// 16 bytes: it is zeroed whole, and the list is kept in its first 8 the same way (a program
/// sees the header only through these functions).
/// Wine: dlls/ntdll/sync.c RtlInitializeSListHead
#[win32_derive::dllexport]
pub fn InitializeSListHead(ctx: &mut Context, ListHead: u32) {
    ctx.memory.write::<u64>(ListHead, 0);
    if ctx.cpu.long_mode() {
        ctx.memory.write::<u64>(ListHead.wrapping_add(8), 0);
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "InitializeSListHead: a 64-bit SLIST_HEADER holds the list in its first 8 bytes, 32-bit fashion, not in Windows' 16-byte format of depth, sequence and pointer"
        );
    }
}

/// SLIST_ENTRY.Next, a pointer: 8 bytes in a 64-bit program, whose program walks the flushed
/// entries through them.
fn set_next(ctx: &mut Context, entry: u32, next: u32) {
    if ctx.cpu.long_mode() {
        ctx.memory.write::<u64>(entry, u64::from(next));
    } else {
        ctx.memory.write::<u32>(entry, next);
    }
}

// provenance: wine-informed dlls/ntdll/sync.c RtlInterlockedPushEntrySList (lines 1076-1102, 32-bit branch) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Pushes `ListEntry` and returns the previous first entry. A 64-bit compare-and-swap of the
/// whole header, as Windows does it, so it stays atomic against guest code doing its own
/// cmpxchg8b on the header and against threads running in parallel; the depth and the sequence
/// count up. Wine: dlls/ntdll/sync.c RtlInterlockedPushEntrySList (32-bit header).
// Lock-free in parallel mode (nolock, issue 2011): 64-bit atomic CAS on guest memory.
#[win32_derive::dllexport(nolock)]
pub fn InterlockedPushEntrySList(ctx: &mut Context, ListHead: u32, ListEntry: u32) -> u32 {
    let mut old = ctx.memory.atomic_load::<u64>(ListHead);
    loop {
        let (first, depth, sequence) = (old as u32, (old >> 32) as u16, (old >> 48) as u16);
        set_next(ctx, ListEntry, first);
        let new = ListEntry as u64
            | (depth.wrapping_add(1) as u64) << 32
            | (sequence.wrapping_add(1) as u64) << 48;
        match ctx.memory.atomic_cas::<u64>(ListHead, old, new) {
            Ok(_) => return first,
            Err(now) => old = now,
        }
    }
}

/// Pops the front entry from `ListHead` and returns it (0 if empty).
// Wine: dlls/ntdll/sync.c RtlInterlockedPopEntrySList (32-bit header)
#[win32_derive::dllexport]
pub fn InterlockedPopEntrySList(ctx: &mut Context, ListHead: u32) -> u32 {
    let mut old = ctx.memory.atomic_load::<u64>(ListHead);
    loop {
        let first = old as u32;
        if first == 0 {
            return 0;
        }
        let Some(next) = Ptr::<u32>::new(first).read(&ctx.memory) else {
            return 0;
        };
        let depth = (old >> 32) as u16;
        let sequence = (old >> 48) as u16;
        let new = u64::from(next)
            | u64::from(depth.wrapping_sub(1)) << 32
            | u64::from(sequence.wrapping_add(1)) << 48;
        match ctx.memory.atomic_cas::<u64>(ListHead, old, new) {
            Ok(_) => return first,
            Err(now) => old = now,
        }
    }
}

/// Flushes `ListHead` and returns the previous first entry (0 if already empty, leaving Depth
/// unchanged as Windows/Wine do).
// Wine: dlls/ntdll/sync.c RtlInterlockedFlushSList (32-bit header)
#[win32_derive::dllexport]
pub fn InterlockedFlushSList(ctx: &mut Context, ListHead: u32) -> u32 {
    let mut old = ctx.memory.atomic_load::<u64>(ListHead);
    loop {
        let first = old as u32;
        if first == 0 {
            return 0;
        }
        let sequence = (old >> 48) as u16;
        let new = u64::from(sequence.wrapping_add(1)) << 48;
        match ctx.memory.atomic_cas::<u64>(ListHead, old, new) {
            Ok(_) => return first,
            Err(now) => old = now,
        }
    }
}

/// Returns the current 16-bit depth of `ListHead`.
// Wine: dlls/ntdll/sync.c RtlQueryDepthSList (32-bit header)
#[win32_derive::dllexport]
pub fn QueryDepthSList(ctx: &mut Context, ListHead: u32) -> u16 {
    (ctx.memory.atomic_load::<u64>(ListHead) >> 32) as u16
}

/// Pushes a singly-linked list `[first..=last]` of `count` entries onto `list_head` atomically
/// and returns the previous first entry.
// Wine: dlls/ntdll/sync.c RtlInterlockedPushListSListEx (32-bit header)
pub(crate) fn slist_push_list(
    ctx: &mut Context,
    list_head: u32,
    first: u32,
    last: u32,
    count: u32,
) -> u32 {
    let mut old = ctx.memory.atomic_load::<u64>(list_head);
    loop {
        let old_first = old as u32;
        let depth = (old >> 32) as u16;
        let sequence = (old >> 48) as u16;
        set_next(ctx, last, old_first);
        let new = u64::from(first)
            | u64::from(depth.wrapping_add(count as u16)) << 32
            | u64::from(sequence.wrapping_add(1)) << 48;
        match ctx.memory.atomic_cas::<u64>(list_head, old, new) {
            Ok(_) => return old_first,
            Err(now) => old = now,
        }
    }
}

/// InterlockedPushListSListEx (stdcall).
// Wine: dlls/ntdll/sync.c RtlInterlockedPushListSListEx
#[win32_derive::dllexport]
pub fn InterlockedPushListSListEx(
    ctx: &mut Context,
    ListHead: u32,
    List: u32,
    ListEnd: u32,
    Count: u32,
) -> u32 {
    slist_push_list(ctx, ListHead, List, ListEnd, Count)
}

/// (Rtl)InterlockedPushListSList(ListHead, List, ListEnd, Count), given its two declared
/// parameters. x86 is fastcall: ecx=ListHead, edx=List, and those two are ListEnd and Count. x64
/// has one calling convention: they are ListHead and List, and ListEnd and Count are in r8 and
/// r9.
pub(crate) fn slist_push_list_fastcall(ctx: &mut Context, a: u32, b: u32) -> u32 {
    #[cfg(feature = "x64")]
    if ctx.cpu.long_mode() {
        let (last, count) = (ctx.cpu64.regs.r8 as u32, ctx.cpu64.regs.r9 as u32);
        return slist_push_list(ctx, a, b, last, count);
    }
    let (list_head, list) = (ctx.cpu.regs.ecx, ctx.cpu.regs.edx);
    slist_push_list(ctx, list_head, list, a, b)
}

/// InterlockedPushListSList (x86 fastcall: ecx=ListHead, edx=List, [esp+4]=ListEnd, [esp+8]=Count).
// Wine: dlls/ntdll/sync.c RtlInterlockedPushListSList
#[win32_derive::dllexport]
pub fn InterlockedPushListSList(ctx: &mut Context, ListEnd: u32, Count: u32) -> u32 {
    slist_push_list_fastcall(ctx, ListEnd, Count)
}

// --- one-time initialization (InitOnce / RtlRunOnce) ----------------------------------------

const RTL_RUN_ONCE_CHECK_ONLY: u32 = 1;
const RTL_RUN_ONCE_ASYNC: u32 = 2;
const RTL_RUN_ONCE_INIT_FAILED: u32 = 4;

const STATUS_SUCCESS: u32 = 0;
const STATUS_PENDING: u32 = 0x0000_0103;
const STATUS_UNSUCCESSFUL: u32 = 0xc000_0001;
const STATUS_INVALID_PARAMETER: u32 = 0xc000_000d;

fn run_once_status_to_error(status: u32) -> u32 {
    match status {
        STATUS_INVALID_PARAMETER => 87, // ERROR_INVALID_PARAMETER
        STATUS_UNSUCCESSFUL => 31,      // ERROR_GEN_FAILURE
        _ => 31,
    }
}

/// The INIT_ONCE word (winnt.h RTL_RUN_ONCE: one PVOID, so 8 bytes in a 64-bit program): the
/// context with the state in its low two bits.
fn once_load(ctx: &Context, once: u32) -> u64 {
    if ctx.cpu.long_mode() {
        ctx.memory.atomic_load::<u64>(once)
    } else {
        u64::from(ctx.memory.atomic_load::<u32>(once))
    }
}

/// Compare-and-swap of the INIT_ONCE word; whether it was `old`.
fn once_cas(ctx: &Context, once: u32, old: u64, new: u64) -> bool {
    if ctx.cpu.long_mode() {
        ctx.memory.atomic_cas::<u64>(once, old, new).is_ok()
    } else {
        ctx.memory
            .atomic_cas::<u32>(once, old as u32, new as u32)
            .is_ok()
    }
}

/// RtlRunOnceBeginInitialize core state machine.
// Wine: dlls/ntdll/sync.c RtlRunOnceBeginInitialize
pub(crate) fn rtl_run_once_begin(
    ctx: &mut Context,
    once: u32,
    flags: u32,
    context_ptr: u32,
) -> u32 {
    if flags & RTL_RUN_ONCE_CHECK_ONLY != 0 {
        if flags & RTL_RUN_ONCE_ASYNC != 0 {
            return STATUS_INVALID_PARAMETER;
        }
        let val = once_load(ctx, once);
        if val & 3 != 2 {
            return STATUS_UNSUCCESSFUL;
        }
        if context_ptr != 0 {
            write_ptr(ctx, context_ptr, val & !3);
        }
        return STATUS_SUCCESS;
    }

    loop {
        let val = once_load(ctx, once);
        match val & 3 {
            0 => {
                let target = if flags & RTL_RUN_ONCE_ASYNC != 0 {
                    3
                } else {
                    1
                };
                // The word can be neither 0 nor a state (never initialised: 0x1000, say). Wine
                // doesn't return from this call then (kernel32/testdata/once_and_fds, rows
                // "begin, flags 0/2, word 0x1000: no return within 3 s") and Microsoft only asks
                // for an initialised structure: here the initialisation begins as for 0.
                if once_cas(ctx, once, val, target) {
                    if val != 0 {
                        crate::faked::hit_dyn(
                            "differs",
                            "ntdll",
                            &format!(
                                "RtlRunOnceBeginInitialize: uninitialised word {val:#x} taken \
                                 as 0 (Wine doesn't return)"
                            ),
                        );
                    }
                    return STATUS_PENDING;
                }
            }
            1 => {
                if flags & RTL_RUN_ONCE_ASYNC != 0 {
                    return STATUS_INVALID_PARAMETER;
                }
                if !crate::gil::threaded() {
                    return STATUS_UNSUCCESSFUL;
                }
                let _ = crate::gil::wait_until(
                    None,
                    || (once_load(ctx, once) & 3 != 1).then_some(()),
                    || None,
                );
            }
            2 => {
                if context_ptr != 0 {
                    write_ptr(ctx, context_ptr, val & !3);
                }
                return STATUS_SUCCESS;
            }
            _ => {
                // state 3: async initialization in progress
                if flags & RTL_RUN_ONCE_ASYNC == 0 {
                    return STATUS_INVALID_PARAMETER;
                }
                return STATUS_PENDING;
            }
        }
    }
}

/// RtlRunOnceComplete core state machine.
// Wine: dlls/ntdll/sync.c RtlRunOnceComplete
pub(crate) fn rtl_run_once_complete(ctx: &mut Context, once: u32, flags: u32, context: u64) -> u32 {
    if context & 3 != 0 {
        return STATUS_INVALID_PARAMETER;
    }
    let new_val = if flags & RTL_RUN_ONCE_INIT_FAILED != 0 {
        if context != 0 || flags & RTL_RUN_ONCE_ASYNC != 0 {
            return STATUS_INVALID_PARAMETER;
        }
        0
    } else {
        context | 2
    };

    loop {
        let val = once_load(ctx, once);
        match val & 3 {
            1 => {
                if once_cas(ctx, once, val, new_val) {
                    crate::gil::signal();
                    return STATUS_SUCCESS;
                }
            }
            3 => {
                if flags & RTL_RUN_ONCE_ASYNC == 0 {
                    return STATUS_INVALID_PARAMETER;
                }
                if once_cas(ctx, once, val, new_val) {
                    crate::gil::signal();
                    return STATUS_SUCCESS;
                }
            }
            _ => return STATUS_UNSUCCESSFUL,
        }
    }
}

/// RtlRunOnceExecuteOnce core helper.
// Wine: dlls/ntdll/sync.c RtlRunOnceExecuteOnce
pub(crate) fn rtl_run_once_execute(
    ctx: &mut Context,
    once: u32,
    func: u32,
    param: u64,
    context_ptr: u32,
) -> u32 {
    let ret = rtl_run_once_begin(ctx, once, 0, context_ptr);
    if ret != STATUS_PENDING {
        return ret;
    }
    let f = ctx.indirect32(func);
    let ok = super::thread::call_with_values(ctx, f, &[once.into(), param, context_ptr.into()]);
    if ok == 0 {
        rtl_run_once_complete(ctx, once, RTL_RUN_ONCE_INIT_FAILED, 0);
        return STATUS_UNSUCCESSFUL;
    }
    let c = if context_ptr != 0 {
        read_ptr(ctx, context_ptr).unwrap_or(0)
    } else {
        0
    };
    rtl_run_once_complete(ctx, once, 0, c)
}

// Wine: dlls/ntdll/sync.c RtlRunOnceInitialize
#[win32_derive::dllexport]
pub fn InitOnceInitialize(ctx: &mut Context, InitOnce: u32) {
    write_ptr(ctx, InitOnce, 0);
}

// Wine: dlls/kernelbase/sync.c InitOnceBeginInitialize
#[win32_derive::dllexport]
pub fn InitOnceBeginInitialize(
    ctx: &mut Context,
    lpInitOnce: u32,
    dwFlags: u32,
    fPending: u32,
    lpContext: u32,
) -> bool {
    let status = rtl_run_once_begin(ctx, lpInitOnce, dwFlags, lpContext);
    if (status as i32) >= 0 {
        if fPending != 0 {
            ctx.memory
                .write::<u32>(fPending, u32::from(status == STATUS_PENDING));
        }
        true
    } else {
        set_last_error(run_once_status_to_error(status));
        false
    }
}

// Wine: dlls/kernelbase/sync.c InitOnceComplete
#[win32_derive::dllexport]
pub fn InitOnceComplete(ctx: &mut Context, lpInitOnce: u32, dwFlags: u32, lpContext: Uptr) -> bool {
    let status = rtl_run_once_complete(ctx, lpInitOnce, dwFlags, lpContext.0);
    if status == STATUS_SUCCESS {
        true
    } else {
        set_last_error(run_once_status_to_error(status));
        false
    }
}

// Wine: dlls/kernelbase/sync.c InitOnceExecuteOnce
#[win32_derive::dllexport]
pub fn InitOnceExecuteOnce(
    ctx: &mut Context,
    InitOnce: u32,
    InitFn: u32,
    Parameter: Uptr,
    Context: u32,
) -> bool {
    rtl_run_once_execute(ctx, InitOnce, InitFn, Parameter.0, Context) == STATUS_SUCCESS
}

// provenance: wine-data dlls/ntdll/unix/system.c init_shared_data_cpuinfo (lines 549-571) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// IsProcessorFeaturePresent: what the program's own `cpuid` says, as Wine derives the
/// features from CPUID: the runtime's cpuid (a Pentium II: FPU, TSC, MMX), or with the x64
/// feature, which programs translated with tc --sse are built with, cpuid_sse2 (adds CX8, CMOV,
/// FXSR, SSE, SSE2), as the interpreter's cpuid does. Two divergences from Wine, which reports
/// both on every x86: PF_COMPARE_EXCHANGE_DOUBLE only when cpuid has CX8 (tc translates
/// cmpxchg8b only with --sse), and no PF_FASTFAIL_AVAILABLE (int 29h isn't handled).
// Wine: dlls/kernelbase/process.c IsProcessorFeaturePresent, dlls/ntdll/unix/system.c
// get_cpuinfo (the features from CPUID leaf 1)
#[win32_derive::dllexport]
pub fn IsProcessorFeaturePresent(ctx: &mut Context, ProcessorFeature: u32) -> bool {
    let (ecx, edx) = cpuid_leaf1(ctx);
    feature_from_cpuid(ecx, edx, ProcessorFeature)
}

/// A PF_* feature from CPUID leaf 1's ecx and edx, by Wine's mapping.
// provenance: wine-informed dlls/ntdll/unix/system.c get_cpuinfo
fn feature_from_cpuid(ecx: u32, edx: u32, ProcessorFeature: u32) -> bool {
    let bit = |r: u32, n: u32| r & (1 << n) != 0;
    match ProcessorFeature {
        0 => false,                        // PF_FLOATING_POINT_PRECISION_ERRATA
        1 => !bit(edx, 0),                 // PF_FLOATING_POINT_EMULATED
        2 => bit(edx, 8),                  // PF_COMPARE_EXCHANGE_DOUBLE
        3 => bit(edx, 23),                 // PF_MMX_INSTRUCTIONS_AVAILABLE
        6 => bit(edx, 24) && bit(edx, 25), // PF_XMMI_INSTRUCTIONS_AVAILABLE (FXSR and SSE)
        8 => bit(edx, 4),                  // PF_RDTSC_INSTRUCTION_AVAILABLE
        9 => bit(edx, 6),                  // PF_PAE_ENABLED
        10 => bit(edx, 26),                // PF_XMMI64_INSTRUCTIONS_AVAILABLE
        13 => bit(ecx, 0),                 // PF_SSE3_INSTRUCTIONS_AVAILABLE
        14 => bit(ecx, 13),                // PF_COMPARE_EXCHANGE128
        17 => bit(ecx, 27),                // PF_XSAVE_ENABLED
        36 => bit(ecx, 9),                 // PF_SSSE3_INSTRUCTIONS_AVAILABLE
        37 => bit(ecx, 19),                // PF_SSE4_1_INSTRUCTIONS_AVAILABLE
        38 => bit(ecx, 20),                // PF_SSE4_2_INSTRUCTIONS_AVAILABLE
        39 => bit(ecx, 28),                // PF_AVX_INSTRUCTIONS_AVAILABLE
        _ => false,
    }
}

/// CPUID leaf 1's ecx and edx, from the cpuid the program executes (runtime ops/misc.rs).
fn cpuid_leaf1(ctx: &mut Context) -> (u32, u32) {
    let saved = (
        ctx.cpu.regs.eax,
        ctx.cpu.regs.ebx,
        ctx.cpu.regs.ecx,
        ctx.cpu.regs.edx,
    );
    ctx.cpu.regs.eax = 1;
    #[cfg(feature = "x64")]
    ctx.cpuid_sse2();
    #[cfg(not(feature = "x64"))]
    ctx.cpuid();
    let r = (ctx.cpu.regs.ecx, ctx.cpu.regs.edx);
    (
        ctx.cpu.regs.eax,
        ctx.cpu.regs.ebx,
        ctx.cpu.regs.ecx,
        ctx.cpu.regs.edx,
    ) = saved;
    r
}

#[win32_derive::dllexport]
pub fn IsDebuggerPresent(_ctx: &mut Context) -> bool {
    false
}

// Lock-free in parallel mode (nolock, issue 2011): host monotonic clock read.
// Wine: dlls/kernelbase/sync.c GetTickCount64
#[win32_derive::dllexport(nolock)]
pub fn GetTickCount64(_ctx: &mut Context) -> u64 {
    host::host().time() as u64
}

/// The time since the start in 100 ns units, from GetTickCount64's clock (Microsoft's
/// "QueryUnbiasedInterruptTime function (realtimeapiset.h)": FALSE for a NULL pointer; the
/// error is probe/k32ex.c's). No sleep or hibernation is counted apart here.
// Wine: dlls/kernel32/tests/time.c test_QueryUnbiasedInterruptTime
#[win32_derive::dllexport]
pub fn QueryUnbiasedInterruptTime(ctx: &mut Context, UnbiasedTime: u32) -> bool {
    if UnbiasedTime == 0 {
        set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    let time = GetTickCount64(ctx).wrapping_mul(10_000);
    let stored = crate::guest::write_bytes(&mut ctx.memory, UnbiasedTime, &time.to_le_bytes());
    if !stored {
        crate::guest::bad_pointer("QueryUnbiasedInterruptTime", UnbiasedTime);
    }
    stored
}

/// STARTUPINFOW has the layout of STARTUPINFOA (68 bytes, 104 in a 64-bit program; pointers
/// for strings): the parent's
/// CreateProcess STARTUPINFO's fields (startinfo.rs); the handles only with STARTF_USESTDHANDLES.
#[win32_derive::dllexport]
pub fn GetStartupInfoW(ctx: &mut Context, lpStartupInfo: u32) {
    // Wine: dlls/kernelbase/process.c GetStartupInfoW stores the structure (a bad pointer
    // faults: guest::bad_pointer) (issue 1086: the store sliced guest memory raw).
    if !super::startinfo::store_startup_info(ctx, lpStartupInfo, true) {
        crate::guest::bad_pointer("GetStartupInfoW", lpStartupInfo);
    }
}

// GetConsoleOutputCP: console_cp.rs.

#[win32_derive::dllexport]
pub fn AreFileApisANSI(_ctx: &mut Context) -> bool {
    true
}

/// SetThreadExecutionState. Wine: dlls/kernel32/powermgnt.c SetThreadExecutionState and
/// dlls/ntdll/unix/system.c NtSetThreadExecutionState: one process-wide state, at first
/// ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED | ES_USER_PRESENT (7); the call returns the previous
/// state and replaces it unless the current one is ES_CONTINUOUS and the new one isn't. Nothing
/// sleeps here either way (Wine's is a stub too).
#[win32_derive::dllexport]
pub fn SetThreadExecutionState(_ctx: &mut Context, esFlags: u32) -> u32 {
    const ES_CONTINUOUS: u32 = 0x8000_0000;
    let mut cur = EXECUTION_STATE.lock().unwrap_or_else(|e| e.into_inner());
    let old = *cur;
    if old & ES_CONTINUOUS == 0 || esFlags & ES_CONTINUOUS != 0 {
        *cur = esFlags;
    }
    old
}

static EXECUTION_STATE: std::sync::Mutex<u32> = std::sync::Mutex::new(7);

#[win32_derive::dllexport]
pub fn GetProcessTimes(
    ctx: &mut Context,
    hProcess: u32,
    lpCreationTime: u32,
    lpExitTime: u32,
    lpKernelTime: u32,
    lpUserTime: u32,
) -> bool {
    let now = host::host().time() as u64 * 10_000;
    for (p, v) in [
        (lpCreationTime, 0),
        (lpExitTime, 0),
        (lpKernelTime, 0),
        (lpUserTime, now),
    ] {
        if p != 0 {
            ctx.memory.write::<u64>(p, v);
        }
    }
    true
}

/// Each thread's guaranteed stack bytes (Windows' TEB GuaranteedStackBytes, 0xf78 on x86), by
/// thread id. Kept here rather than only in the TEB: the TEB model (thread.rs) is 0x218 bytes
/// and a new thread's TEB page is zeroed only that far, so 0xf78 may hold an ended thread's
/// bytes. Thread ids are never reused, so an ended thread's entry is never read again.
static STACK_GUARANTEE: Mutex<Option<HashMap<u32, u32>>> = Mutex::new(None);

/// The TEB's GuaranteedStackBytes (winternl.h: its offset in the 32-bit and the 64-bit TEB),
/// written on every SetThreadStackGuarantee so the guest reads there what the call keeps.
const TEB_GUARANTEED_STACK_BYTES: u32 = 0xf78;
const TEB64_GUARANTEED_STACK_BYTES: u32 = 0x1748;

/// A 64-bit program's smallest guarantee other than none: two pages (Wine's kernel32 tests
/// thread.c 1196-1199: 200 bytes are 4096 * sizeof(void *) / 4).
const MIN_GUARANTEE_64: u32 = 0x2000;

/// The address of the running thread's GuaranteedStackBytes, None without a TEB.
fn guaranteed_stack_bytes_at(ctx: &Context) -> Option<u32> {
    #[cfg(feature = "x64")]
    if ctx.cpu.long_mode() {
        let gs = ctx.cpu64.regs.gs_base as u32;
        return (gs != 0).then(|| gs.wrapping_add(TEB64_GUARANTEED_STACK_BYTES));
    }
    let fs = ctx.cpu.regs.fs_base;
    (fs != 0).then(|| fs.wrapping_add(TEB_GUARANTEED_STACK_BYTES))
}

/// SetThreadStackGuarantee (Vista and later): the stack the running thread keeps for its
/// stack-overflow handler. The request is rounded up to 4 KB; *StackSizeInBytes gets the
/// previous guarantee (also on failure); a size that isn't below the thread's stack
/// reservation fails with ERROR_INVALID_PARAMETER; the guarantee only ever grows. msvcr80's
/// _resetstkoflw and MSVC 2005+ CRT startup call it.
// Wine: dlls/kernelbase/thread.c SetThreadStackGuarantee. Wine compares with StackBase -
// DeallocationStack (the whole reservation); here a thread's stack is all committed, so the
// TEB's StackLimit is the reservation's bottom. A 64-bit program's guarantee is at least two
// pages (MIN_GUARANTEE_64). The behaviour (rounding, the previous value written back even on failure, a
// guarantee that never shrinks) is what Wine's kernel32/tests/thread.c test_SetThreadStackGuarantee
// checks on Windows; the structure (a per-thread map mirrored into the TEB) is ours.
// provenance: wine-informed dlls/kernelbase/thread.c SetThreadStackGuarantee
#[win32_derive::dllexport]
pub fn SetThreadStackGuarantee(ctx: &mut Context, StackSizeInBytes: u32) -> bool {
    let requested = ctx.memory.read::<u32>(StackSizeInBytes);
    let mut new_size = requested.wrapping_add(4095) & !4095;
    if ctx.cpu.long_mode() && new_size != 0 {
        new_size = new_size.max(MIN_GUARANTEE_64);
    }
    let mut map = STACK_GUARANTEE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let guarantee = map
        .get_or_insert_with(HashMap::new)
        .entry(ctx.thread_id)
        .or_insert(0);
    let prev = *guarantee;
    ctx.memory.write::<u32>(StackSizeInBytes, prev);
    let fs = ctx.cpu.regs.fs_base;
    let reservation = if fs == 0 {
        0
    } else {
        let base = ctx.memory.read::<u32>(fs.wrapping_add(4));
        let limit = ctx.memory.read::<u32>(fs.wrapping_add(8));
        base.wrapping_sub(limit)
    };
    let ok = new_size < reservation;
    if ok && new_size > prev {
        *guarantee = new_size;
    }
    if let Some(at) = guaranteed_stack_bytes_at(ctx) {
        ctx.memory.write::<u32>(at, *guarantee);
    }
    if !ok {
        set_last_error(87); // ERROR_INVALID_PARAMETER
    }
    ok
}

/// GetProcessId: the program's own id (GetCurrentProcessId) for its process handle; another
/// handle isn't a process (ERROR_INVALID_HANDLE, 0). Wine: GetProcessId(GetCurrentProcess())
/// is GetCurrentProcessId() (it was 1 here, another id than GetCurrentProcessId's).
// provenance: wine-informed dlls/kernelbase/process.c GetProcessId
#[win32_derive::dllexport]
pub fn GetProcessId(ctx: &mut Context, Process: u32) -> u32 {
    if super::selfproc::is_current(Process) {
        return super::GetCurrentProcessId(ctx);
    }
    // A child process (child.rs): the id CreateProcess reported.
    match super::child::child_of(Process, false) {
        Some(state) => state.lock().unwrap_or_else(|e| e.into_inner()).pid,
        None => {
            super::set_last_error(6); // ERROR_INVALID_HANDLE
            0
        }
    }
}

/// GetThreadTimes: as GetProcessTimes, for a thread handle (a bad one is ERROR_INVALID_HANDLE).
/// Per-thread CPU times aren't measured: kernel time 0, user time the time since start
/// (counted as faked).
// provenance: wine-informed dlls/kernelbase/thread.c GetThreadTimes
#[win32_derive::dllexport]
pub fn GetThreadTimes(
    ctx: &mut Context,
    hThread: u32,
    lpCreationTime: u32,
    lpExitTime: u32,
    lpKernelTime: u32,
    lpUserTime: u32,
) -> bool {
    let is_thread = hThread == ctx.thread_handle
        || hThread == 0xffff_fffe
        || matches!(
            super::lock().objects.get(crate::HANDLE::from_raw(hThread)),
            Some(super::Object::Thread(_))
        );
    if !is_thread {
        super::set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    }
    crate::faked::faked!(
        "kernel32",
        "GetThreadTimes: no per-thread CPU times (the process's)"
    );
    GetProcessTimes(
        ctx,
        super::process::CURRENT_PROCESS_HANDLE,
        lpCreationTime,
        lpExitTime,
        lpKernelTime,
        lpUserTime,
    )
}

/// The memory figures GlobalMemoryStatusEx reports: (dwMemoryLoad, TotalPhys, AvailPhys,
/// TotalPageFile, AvailPageFile, TotalVirtual, AvailVirtual). Wine: dlls/kernelbase/memory.c
/// GlobalMemoryStatusEx computes them from the system's page counts; here "physical memory"
/// is twice the guest memory with half of it free and the page file four times it with three
/// quarters free (made-up sizes, counted as faked, as main's GlobalMemoryStatusEx reported
/// them), the virtual range GetSystemInfo's (0x10000..=0x7ffeffff) and the load Wine's
/// formula. GlobalMemoryStatus derives its DWORDs from these as Wine's does, with Wine's
/// wrapping 2 GB cut (extra.rs; issue 457: a u64 sum cut the free page file to 0).
pub(crate) fn memory_status() -> (u32, [u64; 6]) {
    crate::faked::faked!(
        "kernel32",
        "GlobalMemoryStatus(Ex): physical and page-file sizes are made up from the guest memory size"
    );
    let total = runtime::guest_size() as u64; // (at most 4 GB: no overflow below)
    let (total_phys, avail_phys) = (total.wrapping_mul(2), total);
    let total_virtual = 0x7ffe_0000u64; // HighestUserAddress - LowestUserAddress + 1
    let load = total_phys
        .wrapping_sub(avail_phys)
        .checked_div(total_phys.checked_div(100).unwrap_or(0))
        .unwrap_or(0) as u32;
    (
        load,
        [
            total_phys,
            avail_phys,
            total.wrapping_mul(4),
            total.wrapping_mul(3),
            total_virtual,
            0x6000_0000,
        ],
    )
}

/// memory_status for a 64-bit program: the virtual sizes agree with GetSystemInfo's address range.
pub(crate) fn memory_status64() -> (u32, [u64; 6]) {
    let (load, mut vals) = memory_status();
    let total = super::extra::address_space64();
    vals[4] = total;
    vals[5] = vals[5].min(total);
    (load, vals)
}

/// GlobalMemoryStatusEx. Wine: dlls/kernelbase/memory.c GlobalMemoryStatusEx: a dwLength
/// other than sizeof(MEMORYSTATUSEX) (64) is ERROR_INVALID_PARAMETER.
#[win32_derive::dllexport]
pub fn GlobalMemoryStatusEx(ctx: &mut Context, lpBuffer: u32) -> bool {
    let Some(len) = Ptr::<u32>::new(lpBuffer).read(&ctx.memory) else {
        crate::guest::bad_pointer("GlobalMemoryStatusEx", lpBuffer);
        return false;
    };
    if len != 64 {
        set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    let (load, vals) = if ctx.cpu.long_mode() {
        memory_status64()
    } else {
        memory_status()
    };
    let mut out = Vec::with_capacity(64);
    out.extend(64u32.to_le_bytes());
    out.extend(load.to_le_bytes());
    for v in vals.iter().chain(&[0u64]) {
        out.extend(v.to_le_bytes()); // ..., ullAvailExtendedVirtual 0
    }
    if !crate::guest::write_bytes(&mut ctx.memory, lpBuffer, &out) {
        crate::guest::bad_pointer("GlobalMemoryStatusEx", lpBuffer);
        return false;
    }
    true
}

/// GetPhysicallyInstalledSystemMemory: reports TotalPhys in KiB.
// Wine: dlls/kernelbase/memory.c GetPhysicallyInstalledSystemMemory
#[win32_derive::dllexport(nolock)]
pub fn GetPhysicallyInstalledSystemMemory(ctx: &mut Context, TotalMemoryInKilobytes: u32) -> bool {
    if TotalMemoryInKilobytes == 0 {
        set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    let (_, vals) = memory_status();
    let kb = vals[0] >> 10;
    if !crate::guest::write_bytes(&mut ctx.memory, TotalMemoryInKilobytes, &kb.to_le_bytes()) {
        crate::guest::bad_pointer("GetPhysicallyInstalledSystemMemory", TotalMemoryInKilobytes);
        return false;
    }
    true
}

// Wine: dlls/kernelbase/memory.c VirtualLock
#[win32_derive::dllexport(nolock)]
pub fn VirtualLock(ctx: &mut Context, lpAddress: u32, #[size_t] dwSize: u32) -> bool {
    let size = crate::whole_size(ctx, 1, dwSize);
    if lock_range_refused(ctx, lpAddress, dwSize, size) {
        return false;
    }
    crate::faked::faked!("kernel32", "VirtualLock succeeds without locking anything");
    true
}

/// A 64-bit program's size past 4 GB: ERROR_ACCESS_DENIED, unless the range wraps the address
/// space, which 64-bit Wine accepts (testdata/huge_sizes.w64.wine.txt "VirtualLock huge: 0,
/// last error 5", "VirtualLock max: not 0"; sizes_more.w64.wine.txt "VirtualUnlock huge/max").
fn lock_range_refused(ctx: &Context, lpAddress: u32, dwSize: u32, size: u64) -> bool {
    let refused =
        ctx.cpu.long_mode() && dwSize == u32::MAX && !super::system::wraps(lpAddress, size);
    if refused {
        set_last_error(5); // ERROR_ACCESS_DENIED
    }
    refused
}

// Wine: dlls/kernelbase/memory.c VirtualUnlock
#[win32_derive::dllexport(nolock)]
pub fn VirtualUnlock(ctx: &mut Context, lpAddress: u32, #[size_t] dwSize: u32) -> bool {
    let size = crate::whole_size(ctx, 1, dwSize);
    !lock_range_refused(ctx, lpAddress, dwSize, size)
}

// --- memory and strings ---------------------------------------------------------------------

/// LocalAlloc: a fixed block's pointer (a 0-byte one allowed) or a moveable block's handle
/// (hlocal.rs); NULL with ERROR_NOT_ENOUGH_MEMORY when the heap can't give it (issue 1086).
// Wine: dlls/kernelbase/memory.c LocalAlloc
#[win32_derive::dllexport(nolock)]
pub fn LocalAlloc(ctx: &mut Context, uFlags: u32, #[size_t] uBytes: u32) -> u32 {
    super::hlocal::local_alloc(ctx, uFlags, uBytes)
}

#[win32_derive::dllexport]
pub fn lstrcpynA(ctx: &mut Context, lpString1: u32, lpString2: u32, iMaxLength: i32) -> u32 {
    if iMaxLength <= 0 {
        return lpString1;
    }
    let max = iMaxLength as u32 - 1;
    let mut i = 0;
    while i < max {
        let c = ctx.memory.read::<u8>(lpString2 + i);
        if c == 0 {
            break;
        }
        ctx.memory.write::<u8>(lpString1 + i, c);
        i += 1;
    }
    ctx.memory.write::<u8>(lpString1 + i, 0);
    lpString1
}

/// lstrcpynW: copies up to `iMaxLength - 1` UTF-16 code units from `lpString2` to `lpString1`
/// and always writes a NUL terminator when `iMaxLength != 0`.
// Wine: dlls/kernelbase/string.c KERNELBASE_lstrcpynW
// provenance: wine-port dlls/kernelbase/string.c KERNELBASE_lstrcpynW (LGPL-2.1-or-later)
#[win32_derive::dllexport(nolock)]
pub fn lstrcpynW(ctx: &mut Context, lpString1: u32, lpString2: u32, iMaxLength: i32) -> u32 {
    let mut count = iMaxLength as u32;
    if count == 0 {
        return lpString1;
    }
    if lpString1 == 0 || (count > 1 && lpString2 == 0) {
        set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let mut i: u32 = 0;
    while count > 1 {
        let Some(src_off) = lpString2.checked_add(i.saturating_mul(2)) else {
            set_last_error(ERROR_INVALID_PARAMETER);
            return 0;
        };
        let Some(src_bytes) = crate::guest::user_bytes(&ctx.memory, src_off, 2) else {
            set_last_error(ERROR_INVALID_PARAMETER);
            return 0;
        };
        let Ok(pair) = <[u8; 2]>::try_from(src_bytes) else {
            set_last_error(ERROR_INVALID_PARAMETER);
            return 0;
        };
        let unit = u16::from_le_bytes(pair);
        if unit == 0 {
            break;
        }
        let Some(dst_off) = lpString1.checked_add(i.saturating_mul(2)) else {
            set_last_error(ERROR_INVALID_PARAMETER);
            return 0;
        };
        if !crate::guest::write_user(&mut ctx.memory, dst_off, &unit.to_le_bytes()) {
            set_last_error(ERROR_INVALID_PARAMETER);
            return 0;
        }
        i = i.saturating_add(1);
        count = count.saturating_sub(1);
    }
    let Some(nul_off) = lpString1.checked_add(i.saturating_mul(2)) else {
        set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    };
    if !crate::guest::write_user(&mut ctx.memory, nul_off, &0u16.to_le_bytes()) {
        set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    lpString1
}

// --- locales (by name) ----------------------------------------------------------------------

#[win32_derive::dllexport]
pub fn LCMapStringEx(
    ctx: &mut Context,
    lpLocaleName: u32,
    dwMapFlags: u32,
    lpSrcStr: Ptr<u16>,
    cchSrc: i32,
    lpDestStr: Ptr<u16>,
    cchDest: i32,
    lpVersionInformation: u32,
    lpReserved: u32,
    sortHandle: u32,
) -> i32 {
    kernel32::LCMapStringW(ctx, 0x400, dwMapFlags, lpSrcStr, cchSrc, lpDestStr, cchDest)
}

// GetLocaleInfoEx and EnumSystemLocalesW: locale.rs.

// --- modules ---------------------------------------------------------------------------------

/// LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_DATAFILE_EXCLUSIVE | LOAD_LIBRARY_AS_IMAGE_RESOURCE.
const LOAD_LIBRARY_AS_DATAFILE_ANY: u32 = 0x2 | 0x40 | 0x20;
/// LoadLibraryEx's DONT_RESOLVE_DLL_REFERENCES.
const DONT_RESOLVE_DLL_REFERENCES: u32 = 0x1;

/// LoadLibraryW; a data-file load of a path that doesn't exist fails (image_file::
/// datafile_missing); otherwise the flags (LOAD_LIBRARY_AS_DATAFILE, the search-path ones) aren't honoured.
// Wine: dlls/kernelbase/loader.c LoadLibraryExW
#[win32_derive::dllexport]
pub fn LoadLibraryExW(
    ctx: &mut Context,
    lpLibFileName: Ptr<u16>,
    hFile: u32,
    dwFlags: u32,
) -> kernel32::HMODULE {
    if hFile != 0 {
        kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER (Wine: module.c 390, 397, 447)
        return 0;
    }
    if dwFlags & LOAD_LIBRARY_AS_DATAFILE_ANY != 0 && lpLibFileName.addr != 0 {
        let name = ctx.memory.read_wstr(lpLibFileName.addr).to_string_lossy();
        if let Some(err) = kernel32::image_file::datafile_error(&name) {
            kernel32::set_last_error(err);
            return 0;
        }
    }
    // Wine: kernel32 tests loader.c 2437-2456: DONT_RESOLVE_DLL_REFERENCES maps the DLL
    // without resolving its imports or running its code; LoadLibrary of it later finds it as is.
    if dwFlags & DONT_RESOLVE_DLL_REFERENCES != 0
        && dwFlags & LOAD_LIBRARY_AS_DATAFILE_ANY == 0
        && lpLibFileName.addr != 0
    {
        if dwFlags & !DONT_RESOLVE_DLL_REFERENCES != 0 {
            crate::faked::faked!(
                "kernel32",
                "LoadLibraryEx flags (as data file, search paths): loaded as LoadLibrary"
            );
        }
        let name = ctx.memory.read_wstr(lpLibFileName.addr).to_string_lossy();
        return super::dll::load_library_ex(ctx, super::dll::trim_trailing_spaces(&name), true);
    }
    if dwFlags != 0 {
        crate::faked::faked!(
            "kernel32",
            "LoadLibraryEx flags (as data file, search paths): loaded as LoadLibrary"
        );
    }
    kernel32::LoadLibraryW(ctx, lpLibFileName)
}

/// LoadLibraryA; the flags aren't honoured, as LoadLibraryExW.
// Wine: dlls/kernelbase/loader.c LoadLibraryExA
#[win32_derive::dllexport]
pub fn LoadLibraryExA(
    ctx: &mut Context,
    lpLibFileName: Ptr<u8>,
    hFile: u32,
    dwFlags: u32,
) -> kernel32::HMODULE {
    if hFile != 0 {
        kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER (Wine: module.c 390, 397, 447)
        return 0;
    }
    if dwFlags & LOAD_LIBRARY_AS_DATAFILE_ANY != 0 && lpLibFileName.addr != 0 {
        let name = ctx.memory.read_str(lpLibFileName.addr);
        if let Some(err) = kernel32::image_file::datafile_error(&name) {
            kernel32::set_last_error(err);
            return 0;
        }
    }
    if dwFlags & DONT_RESOLVE_DLL_REFERENCES != 0
        && dwFlags & LOAD_LIBRARY_AS_DATAFILE_ANY == 0
        && lpLibFileName.addr != 0
    {
        if dwFlags & !DONT_RESOLVE_DLL_REFERENCES != 0 {
            crate::faked::faked!(
                "kernel32",
                "LoadLibraryEx flags (as data file, search paths): loaded as LoadLibrary"
            );
        }
        let name = ctx.memory.read_str(lpLibFileName.addr);
        return super::dll::load_library_ex(ctx, super::dll::trim_trailing_spaces(&name), true);
    }
    if dwFlags != 0 {
        crate::faked::faked!(
            "kernel32",
            "LoadLibraryEx flags (as data file, search paths): loaded as LoadLibrary"
        );
    }
    kernel32::LoadLibraryA(ctx, lpLibFileName)
}

/// The module whose image holds `addr`: a translated module's (the exe or a DLL), or, for a
/// program translated as a single exe, the exe's image (its SizeOfImage from the PE header).
pub(super) fn module_holding(mem: &runtime::Memory, addr: u32) -> Option<u32> {
    if let Some(m) = crate::program::module_of(addr) {
        return Some(m.base);
    }
    // A builtin DLL's function (its export's address): that DLL's handle.
    if let Some(h) = lock().dlls.module_of_address(addr) {
        return Some(h);
    }
    let base = lock().image_base;
    let e_lfanew = crate::guest::bytes(mem, base.wrapping_add(0x3c), 4)?;
    let nt = base.wrapping_add(u32::from_le_bytes(e_lfanew.try_into().ok()?));
    // SizeOfImage: the optional header's field at 0x38 (the NT header's 0x50).
    let size = crate::guest::bytes(mem, nt.wrapping_add(0x50), 4)?;
    let size = u32::from_le_bytes(size.try_into().ok()?);
    (addr.wrapping_sub(base) < size).then_some(base)
}

/// GetModuleHandleExW and A. GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS (4) names a module by an
/// address in it; an address in no module is ERROR_MOD_NOT_FOUND with *phModule NULL; a NULL
/// phModule is ERROR_INVALID_PARAMETER (issue 1087; kernel32 tests module.c 1210-1265). Unless
/// GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT is given the module gets a reference
/// (FreeLibrary's to undo), and GET_MODULE_HANDLE_EX_FLAG_PIN keeps it loaded for good; unknown
/// flags, or PIN with UNCHANGED_REFCOUNT, are ERROR_INVALID_PARAMETER with *phModule NULL.
/// `name` is the name or (FROM_ADDRESS) the address as passed; `by_name` looks the name up.
// Wine: dlls/kernelbase/loader.c GetModuleHandleExW (392-433)
fn module_handle_ex(
    ctx: &mut Context,
    what: &str,
    dwFlags: u32,
    name: u32,
    phModule: u32,
    by_name: impl FnOnce(&mut Context) -> u32,
) -> bool {
    const PIN: u32 = 1; // GET_MODULE_HANDLE_EX_FLAG_PIN
    const UNCHANGED_REFCOUNT: u32 = 2; // GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT
    const FROM_ADDRESS: u32 = 4; // GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS
    if phModule == 0 {
        set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    // Unknown flags, or PIN with UNCHANGED_REFCOUNT: *phModule NULL, ERROR_INVALID_PARAMETER.
    if dwFlags & !(PIN | UNCHANGED_REFCOUNT | FROM_ADDRESS) != 0
        || dwFlags & (PIN | UNCHANGED_REFCOUNT) == PIN | UNCHANGED_REFCOUNT
    {
        store_module(ctx, what, phModule, 0);
        set_last_error(87);
        return false;
    }
    let h = if dwFlags & FROM_ADDRESS != 0 && name == 0 {
        // A NULL address names the program (probe/k32_review.c).
        kernel32::GetModuleHandleA(ctx, Ptr::new(0))
    } else if dwFlags & FROM_ADDRESS != 0 {
        let found = module_holding(&ctx.memory, name);
        if found.is_none() {
            // A builtin DLL has no image here: only its exports' addresses name it.
            crate::faked::faked!(
                kind: "differs",
                "kernel32",
                "GetModuleHandleEx(FROM_ADDRESS): an address in no translated module that isn't a builtin DLL's export (a builtin's own code or data) is ERROR_MOD_NOT_FOUND"
            );
        }
        found.unwrap_or(0)
    } else {
        by_name(ctx)
    };
    if !store_module(ctx, what, phModule, h) {
        return false;
    }
    if h == 0 {
        set_last_error(126); // ERROR_MOD_NOT_FOUND
    } else if dwFlags & UNCHANGED_REFCOUNT == 0 {
        // A reference the caller frees with FreeLibrary (LdrGetDllHandleEx / LdrAddRefDll).
        kernel32::dll::add_module_ref(h, dwFlags & PIN != 0);
    }
    h != 0
}

/// *phModule: an HMODULE is 8 bytes to a 64-bit caller.
fn store_module(ctx: &mut Context, what: &str, at: u32, h: u32) -> bool {
    let wide = u64::from(h).to_le_bytes();
    let len = if ctx.cpu.long_mode() { 8 } else { 4 };
    let stored = crate::guest::write_bytes(&mut ctx.memory, at, wide.get(..len).unwrap_or(&wide));
    if !stored {
        crate::guest::bad_pointer(what, at);
    }
    stored
}

// Wine: dlls/kernel32/tests/module.c testGetModuleHandleEx
#[win32_derive::dllexport]
pub fn GetModuleHandleExW(
    ctx: &mut Context,
    dwFlags: u32,
    lpModuleName: Ptr<u16>,
    phModule: u32,
) -> bool {
    let what = "GetModuleHandleExW";
    module_handle_ex(ctx, what, dwFlags, lpModuleName.addr, phModule, |ctx| {
        kernel32::GetModuleHandleW(ctx, lpModuleName)
    })
}

// Wine: dlls/kernel32/tests/module.c testGetModuleHandleEx
#[win32_derive::dllexport]
pub fn GetModuleHandleExA(
    ctx: &mut Context,
    dwFlags: u32,
    lpModuleName: Ptr<u8>,
    phModule: u32,
) -> bool {
    let what = "GetModuleHandleExA";
    module_handle_ex(ctx, what, dwFlags, lpModuleName.addr, phModule, |ctx| {
        kernel32::GetModuleHandleA(ctx, lpModuleName)
    })
}

// --- resources ------------------------------------------------------------------------------

/// Sizes of the resources found (HRSRC is the data's address).
static RESOURCE_SIZES: Mutex<Option<HashMap<u32, u32>>> = Mutex::new(None);

pub fn find_resource_addr(
    ctx: &Context,
    hmodule: u32,
    name: exe::ResourceName,
    typ: exe::ResourceName,
) -> u32 {
    // The lookup's error, as Windows sets it: ERROR_RESOURCE_DATA_NOT_FOUND (1812) without a
    // resource directory, ERROR_RESOURCE_TYPE_NOT_FOUND (1813) without the type,
    // ERROR_RESOURCE_NAME_NOT_FOUND (1814) without the name, ERROR_RESOURCE_LANG_NOT_FOUND
    // (1815) without a language (issue 1558).
    // Wine: dlls/kernelbase/loader.c FindResourceExW (LdrFindResource_U's status);
    // dlls/kernel32/tests/resource.c test_find_resource.
    fn copy<'a>(n: &exe::ResourceName<'a>) -> exe::ResourceName<'a> {
        match *n {
            exe::ResourceName::Id(id) => exe::ResourceName::Id(id),
            exe::ResourceName::Name(s) => exe::ResourceName::Name(s),
        }
    }
    let (typ2, name2) = (copy(&typ), copy(&name));
    let k = kernel32::lock();
    let Some(buf) = k.find_resource_in(ctx, hmodule, typ, name) else {
        let err = k
            .resource_languages_in(ctx, hmodule, Ok(typ2), Ok(name2))
            .err()
            .unwrap_or(1815); // the name without a language: ERROR_RESOURCE_LANG_NOT_FOUND
        drop(k);
        set_last_error(err);
        return 0;
    };
    drop(k);
    let addr = unsafe { buf.as_ptr().byte_offset_from(ctx.memory.as_ptr()) as u32 };
    RESOURCE_SIZES
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(addr, buf.len() as u32);
    addr
}

/// FindResourceExA: FindResourceA's lookup (the language isn't matched: the first one found).
#[win32_derive::dllexport]
pub fn FindResourceExA(
    ctx: &mut Context,
    hModule: u32,
    lpType: u32,
    lpName: u32,
    _wLanguage: u16,
) -> u32 {
    FindResourceA(ctx, hModule, lpName, lpType)
}

#[win32_derive::dllexport]
pub fn FindResourceA(ctx: &mut Context, hModule: u32, lpName: u32, lpType: u32) -> u32 {
    let name_s;
    let name = if lpName >> 16 == 0 {
        exe::ResourceName::Id(lpName)
    } else {
        name_s = ctx
            .memory
            .read_str(lpName)
            .encode_utf16()
            .collect::<Vec<u16>>();
        exe::ResourceName::Name(memory_wstr(&name_s))
    };
    let typ_s;
    let typ = if lpType >> 16 == 0 {
        exe::ResourceName::Id(lpType)
    } else {
        typ_s = ctx
            .memory
            .read_str(lpType)
            .encode_utf16()
            .collect::<Vec<u16>>();
        exe::ResourceName::Name(memory_wstr(&typ_s))
    };
    find_resource_addr(ctx, hModule, name, typ)
}

pub(crate) fn memory_wstr(units: &[u16]) -> &widestring::U16Str {
    widestring::U16Str::from_slice(units)
}

#[win32_derive::dllexport]
pub fn SizeofResource(_ctx: &mut Context, hModule: u32, hResInfo: u32) -> u32 {
    RESOURCE_SIZES
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|m| m.get(&hResInfo).copied())
        .unwrap_or(0)
}

// Wine: dlls/kernelbase/loader.c FreeResource (FALSE: nothing to free)
// provenance: wine-informed dlls/kernelbase/loader.c FreeResource
#[win32_derive::dllexport]
pub fn FreeResource(_ctx: &mut Context, hResData: u32) -> bool {
    crate::wine_noop!("dlls/kernelbase/loader.c FreeResource");
    false // "the function succeeded" (obsolete)
}

// --- files ----------------------------------------------------------------------------------

// Wine: dlls/kernelbase/file.c GetFileSizeEx
#[win32_derive::dllexport(nolock)]
pub fn GetFileSizeEx(ctx: &mut Context, hFile: HANDLE, lpFileSize: u32) -> bool {
    let k = super::lock_io(hFile.to_raw());
    if matches!(k.objects.get(hFile), Some(Object::Nul(_))) {
        drop(k);
        ctx.memory.write::<u64>(lpFileSize, 0);
        return true;
    }
    let Some(Object::File(file)) = k.objects.get(hFile) else {
        drop(k);
        set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    let file = file.clone();
    let waiting = super::file::start_io_wait(hFile.to_raw());
    drop(k);
    let len = super::file::host_io(|| file.size());
    drop(waiting);
    super::file::finish_nolock_io();
    ctx.memory.write::<u64>(lpFileSize, len);
    true
}

/// liDistanceToMove is a LARGE_INTEGER passed by value: two stack slots.
// Wine: dlls/kernelbase/file.c SetFilePointerEx (NtSetInformationFile FilePositionInformation;
// I/O on a synchronous handle is serialized: lock_io)
#[win32_derive::dllexport(nolock)]
pub fn SetFilePointerEx(
    ctx: &mut Context,
    hFile: HANDLE,
    liDistanceLow: u32,
    liDistanceHigh: u32,
    lpNewFilePointer: u32,
    dwMoveMethod: u32,
) -> bool {
    let distance = ((liDistanceHigh as u64) << 32 | liDistanceLow as u64) as i64;
    let from = match dwMoveMethod {
        0 => SeekFrom::Start(distance as u64),
        1 => SeekFrom::Current(distance),
        2 => SeekFrom::End(distance),
        _ => {
            set_last_error(87);
            return false;
        }
    };
    let k = super::file::lock_io(hFile.to_raw());
    if matches!(k.objects.get(hFile), Some(Object::Nul(_))) {
        drop(k);
        if lpNewFilePointer != 0 {
            ctx.memory.write::<u64>(lpNewFilePointer, 0);
        }
        return true;
    }
    let Some(Object::File(file)) = k.objects.get(hFile) else {
        drop(k);
        set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    let file = file.clone();
    let waiting = super::file::start_io_wait(hFile.to_raw());
    drop(k);
    let r = super::file::host_io(|| file.get().seek(from));
    drop(waiting);
    super::file::finish_nolock_io();
    match r {
        Ok(pos) => {
            if lpNewFilePointer != 0 {
                ctx.memory.write::<u64>(lpNewFilePointer, pos);
            }
            true
        }
        Err(err) => {
            log::warn!("SetFilePointerEx({hFile:?}): {err}");
            set_last_error(131); // ERROR_NEGATIVE_SEEK
            false
        }
    }
}

/// WIN32_FILE_ATTRIBUTE_DATA is the first 36 bytes of WIN32_FIND_DATAW.
// Wine: dlls/kernelbase/file.c GetFileAttributesExW
#[win32_derive::dllexport]
pub fn GetFileAttributesExW(
    ctx: &mut Context,
    lpFileName: Ptr<u16>,
    fInfoLevelId: u32,
    lpFileInformation: u32,
) -> bool {
    if super::wide::null_path(lpFileName.addr) {
        return false;
    }
    let name = wstr(ctx, lpFileName);
    if file_attributes(&name) == 0xffff_ffff {
        return false;
    }
    let entries = find_entries(&name);
    let Some(e) = entries.first() else {
        // A directory or root that a find doesn't list: attributes only.
        let mut info = [0u8; 36];
        info[..4].copy_from_slice(&file_attributes(&name).to_le_bytes());
        return store_attribute_data(ctx, lpFileInformation, &info);
    };
    let data = find_data_w(e);
    let bytes = zerocopy::IntoBytes::as_bytes(&data);
    store_attribute_data(ctx, lpFileInformation, bytes.get(..36).unwrap_or(&[]))
}

/// GetFileAttributesExW's WIN32_FILE_ATTRIBUTE_DATA (36 bytes) at `at`. Wine: dlls/kernelbase/
/// file.c GetFileAttributesExW stores it (a bad pointer faults: guest::bad_pointer, FALSE).
fn store_attribute_data(ctx: &mut Context, at: u32, info: &[u8]) -> bool {
    if !crate::guest::write_bytes(&mut ctx.memory, at, info) {
        crate::guest::bad_pointer("GetFileAttributesExW", at);
        return false;
    }
    true
}

#[win32_derive::dllexport]
pub fn FindFirstFileExW(
    ctx: &mut Context,
    lpFileName: Ptr<u16>,
    fInfoLevelId: u32,
    lpFindFileData: u32,
    fSearchOp: u32,
    lpSearchFilter: u32,
    dwAdditionalFlags: u32,
) -> HANDLE {
    if !check_find_ex(fInfoLevelId, fSearchOp, dwAdditionalFlags) {
        return crate::HANDLE::invalid();
    }
    let _ = lpSearchFilter; // ignored: see check_find_ex
    // Wine: dlls/kernelbase/file.c FindFirstFileExW, FindNextFileW: FindExInfoBasic (1) leaves
    // cAlternateFileName empty.
    super::wide::find_first_w(ctx, lpFileName, Ptr::new(lpFindFileData), fInfoLevelId == 1)
}

// Wine: dlls/kernel32/tests/file.c test_FindFirstFileExA
#[win32_derive::dllexport]
pub fn FindFirstFileExA(
    ctx: &mut Context,
    lpFileName: Ptr<u8>,
    fInfoLevelId: u32,
    lpFindFileData: u32,
    fSearchOp: u32,
    lpSearchFilter: u32,
    dwAdditionalFlags: u32,
) -> HANDLE {
    if !check_find_ex(fInfoLevelId, fSearchOp, dwAdditionalFlags) {
        return crate::HANDLE::invalid();
    }
    let _ = lpSearchFilter; // ignored: see check_find_ex
    let data = Ptr::new(lpFindFileData);
    super::file::find_first_a(ctx, lpFileName, data, fInfoLevelId == 1)
}

/// FindFirstFileEx's arguments past the name (Microsoft's "FindFirstFileExA function
/// (fileapi.h)" and its FINDEX_INFO_LEVELS and FINDEX_SEARCH_OPS pages): false with
/// ERROR_INVALID_PARAMETER for an information level or search operation there is none of, or
/// FindExSearchLimitToDevices ("not available"). A filter and unknown flags are ignored, as the
/// recorded run does (probe/k32ex.c). FindExSearchLimitToDirectories is advisory: files are
/// listed too.
fn check_find_ex(level: u32, search_op: u32, flags: u32) -> bool {
    const MAX_INFO_LEVEL: u32 = 2; // FindExInfoMaxInfoLevel
    const LIMIT_TO_DEVICES: u32 = 2; // FindExSearchLimitToDevices
    const CASE_SENSITIVE: u32 = 1; // FIND_FIRST_EX_CASE_SENSITIVE
    if level >= MAX_INFO_LEVEL || search_op >= LIMIT_TO_DEVICES {
        set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    if flags & CASE_SENSITIVE != 0 {
        // (Wine's kernel32 tests file.c: most Windows systems seem to ignore it too.)
        crate::faked::faked!(
            kind: "flag",
            "kernel32",
            "FindFirstFileEx(FIND_FIRST_EX_CASE_SENSITIVE): the search ignores case"
        );
    }
    true
}

/// GetFileInformationByHandleEx: byhandle_info.rs (issue 2464).
// Wine: dlls/kernelbase/file.c GetFileInformationByHandleEx
#[win32_derive::dllexport]
pub fn GetFileInformationByHandleEx(
    ctx: &mut Context,
    hFile: u32,
    FileInformationClass: u32,
    lpFileInformation: u32,
    dwBufferSize: u32,
) -> bool {
    super::byhandle_info::query(
        ctx,
        hFile,
        FileInformationClass,
        lpFileInformation,
        dwBufferSize,
    )
}

const TEMP_DIR: &str = "C:\\TEMP\\";

/// The temporary directory, created if it is missing: on Windows the directory GetTempPath
/// names exists (Wine: dlls/kernelbase/file.c GetTempPathW takes TMP/TEMP/USERPROFILE, which
/// the prefix has), and programs create files in it without checking (Wine's imagehlp tests
/// write C:\TEMP\testdll.dll). Ours is C:\TEMP under the guest drive.
/// GetTempPath's directory ("C:\\TEMP\\"), made if missing: what Windows' TMP and TEMP name.
pub(crate) fn temp_dir() -> &'static str {
    ensure_temp_dir();
    TEMP_DIR
}

fn ensure_temp_dir() {
    let path = super::resolve_path(TEMP_DIR.trim_end_matches('\\'));
    if !host::fs::is_dir(&path) {
        // A fallback, reported: the setup tree (ingest, setup_tree.sh) should provide C:\TEMP
        // as a Wine prefix does; making it writes a directory into the game's C: drive.
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "GetTempPath created a missing C:\\TEMP in the game's C: drive (Windows and a Wine prefix have it)"
        );
        if let Err(e) = host::fs::create_dir(&path) {
            log::warn!("GetTempPath: creating {TEMP_DIR}: {e}");
        }
    }
}

/// The temporary directory GetTempPath names, with a trailing '\': TMP, else TEMP, made
/// absolute as GetFullPathName does; ERROR_FILENAME_EXCED_RANGE when it is longer than MAX_PATH.
/// With neither set, C:\TEMP\ (created if missing): Wine goes on to USERPROFILE and then the
/// Windows directory, but a Wine prefix sets TMP and TEMP, and so does Windows, so a program never
/// sees those; C:\TEMP stands for the prefix's directory.
// provenance: wine-informed dlls/kernelbase/file.c GetTempPathW
fn temp_path() -> Result<String, u32> {
    const MAX_PATH: usize = 260;
    const ERROR_FILENAME_EXCED_RANGE: u32 = 206;
    let var = ["TMP", "TEMP"]
        .iter()
        .find_map(|v| super::env::env_get(v).filter(|s| !s.is_empty()));
    let Some(var) = var else {
        ensure_temp_dir();
        return Ok(TEMP_DIR.to_string());
    };
    if var.encode_utf16().count() >= MAX_PATH {
        return Err(ERROR_FILENAME_EXCED_RANGE);
    }
    let mut path = super::extra::full_path(&var);
    if path.encode_utf16().count() > MAX_PATH - 2 {
        return Err(ERROR_FILENAME_EXCED_RANGE);
    }
    if !path.ends_with('\\') {
        path.push('\\');
    }
    Ok(path)
}

// Wine: dlls/kernelbase/file.c GetTempPathA (GetTempPathW, then converted): the length without
// the terminator, or the size needed with it when the buffer is too small (the buffer untouched).
#[win32_derive::dllexport]
pub fn GetTempPathA(ctx: &mut Context, nBufferLength: u32, lpBuffer: u32) -> u32 {
    let path = match temp_path() {
        Ok(p) => p,
        Err(e) => {
            set_last_error(e);
            return 0;
        }
    };
    let s = path.as_bytes();
    if (nBufferLength as usize) < s.len() + 1 {
        return s.len() as u32 + 1;
    }
    // Wine: dlls/kernelbase/file.c copy_filename_WtoA stores the string only into a non-NULL
    // buffer (NULL gets the size needed); the store isn't under __TRY, so a bad buffer faults
    // there: guest::bad_pointer (ERROR_NOACCESS), 0.
    if lpBuffer == 0 {
        return (s.len() as u32).saturating_add(1);
    }
    if !crate::guest::write_cstr(&mut ctx.memory, lpBuffer, s) {
        crate::guest::bad_pointer("GetTempPathA", lpBuffer);
        return 0;
    }
    s.len() as u32
}

/// GetTempPathW. Wine: dlls/kernelbase/file.c GetTempPathW: when the path fits, it is stored and
/// the rest of the buffer zeroed (up to 32767 characters), the length without the terminator
/// returned; when it doesn't, the whole buffer is zeroed and the size needed (with the
/// terminator) returned.
// provenance: wine-informed dlls/kernelbase/file.c GetTempPathW
#[win32_derive::dllexport]
pub fn GetTempPathW(ctx: &mut Context, nBufferLength: u32, lpBuffer: Ptr<u16>) -> u32 {
    let path = match temp_path() {
        Ok(p) => p,
        Err(e) => {
            set_last_error(e);
            return 0;
        }
    };
    let units: Vec<u16> = path.encode_utf16().collect();
    let len = units.len() as u32;
    let need = len.saturating_add(1);
    let (bytes, ret): (Vec<u8>, u32) = if nBufferLength >= need {
        let total = nBufferLength.min(32767).max(need) as usize;
        let mut b: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
        b.resize(total.saturating_mul(2), 0);
        (b, len)
    } else {
        (vec![0; (nBufferLength as usize).saturating_mul(2)], need)
    };
    if !bytes.is_empty() && !crate::guest::write_bytes(&mut ctx.memory, lpBuffer.addr, &bytes) {
        crate::guest::bad_pointer("GetTempPathW", lpBuffer.addr);
        return 0;
    }
    ret
}

const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_DIRECTORY: u32 = 267;
const ERROR_BUFFER_OVERFLOW: u32 = 111;
const ERROR_FILE_EXISTS: u32 = 80;
const ERROR_SHARING_VIOLATION: u32 = 32;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;

// provenance-begin: wine-port dlls/kernelbase/file.c GetTempFileNameW (lines 2466-2520) (LGPL-2.1-or-later)
/// The last number a name was made from (Wine's `static UINT last`).
static LAST_TEMP: Mutex<u32> = Mutex::new(0);

/// GetTempFileName's name and number, or 0 with the last error set.
// Wine: dlls/kernelbase/file.c GetTempFileNameW: the directory must exist (else
// ERROR_DIRECTORY); a '\' is added if missing; at most 3 prefix characters; a nonzero unique
// (low 16 bits) only names the file ("%X.tmp"); with 0, numbers from the tick count are tried
// (not within 10 of the last one used) until CreateFile(CREATE_NEW) makes a new file, stopping
// on an error other than ERROR_FILE_EXISTS/ERROR_SHARING_VIOLATION.
// Where this differs from Wine, Microsoft's documentation wins: a directory longer than
// MAX_PATH - 14 fails (ERROR_BUFFER_OVERFLOW; Wine copies it into a MAX_PATH buffer unchecked),
// and when no file could be made (another error, or every number taken: ERROR_FILE_EXISTS) the
// call fails with 0, where Wine returns the number of a name it didn't create.
pub(crate) fn temp_file_name(dir: &str, prefix: &str, unique: u32) -> (String, u32) {
    if dir.len() > 260 - 14 {
        set_last_error(ERROR_BUFFER_OVERFLOW);
        return (String::new(), 0);
    }
    let attr = file_attributes(dir);
    if attr == u32::MAX || attr & FILE_ATTRIBUTE_DIRECTORY == 0 {
        set_last_error(ERROR_DIRECTORY);
        return (String::new(), 0);
    }
    let mut base = dir.to_string();
    if !base.ends_with('\\') {
        base.push('\\');
    }
    base.extend(prefix.chars().take(3));
    let unique = unique & 0xffff;
    if unique != 0 {
        return (format!("{base}{unique:X}.tmp"), unique);
    }
    // Release LAST_TEMP before calling create_file so blocking host opens never hold a
    // mutex across create_file / gil::blocking (par4-astra 4076f765b).
    let num = {
        let last = *LAST_TEMP.lock().unwrap_or_else(|e| e.into_inner());
        let mut num = (crate::idle::clock_ns().checked_div(1_000_000).unwrap_or(0) as u32) & 0xffff;
        if last.wrapping_sub(num) < 10 {
            num = last.wrapping_add(1);
        }
        if num == 0 {
            num = 1;
        }
        num
    };
    let mut unique = num;
    loop {
        let name = format!("{base}{unique:X}.tmp");
        let h = super::create_file(
            &name,
            0x4000_0000, /* GENERIC_WRITE */
            super::CreationDisposition::CREATE_NEW,
            0x80, // FILE_ATTRIBUTE_NORMAL
            None,
        );
        if !h.is_invalid() {
            super::event::close(h);
            *LAST_TEMP.lock().unwrap_or_else(|e| e.into_inner()) = unique;
            return (name, unique);
        }
        let err = kernel32::last_error();
        if err != ERROR_FILE_EXISTS && err != ERROR_SHARING_VIOLATION {
            return (String::new(), 0);
        }
        unique = unique.wrapping_add(1);
        if unique & 0xffff == 0 {
            unique = 1;
        }
        if unique == num {
            set_last_error(ERROR_FILE_EXISTS);
            return (String::new(), 0);
        }
    }
}
// provenance-end

// Wine: dlls/kernelbase/file.c GetTempFileNameA (GetTempFileNameW on the converted strings;
// a NULL path or buffer is ERROR_INVALID_PARAMETER, a NULL prefix is none).
#[win32_derive::dllexport]
pub fn GetTempFileNameA(
    ctx: &mut Context,
    lpPathName: u32,
    lpPrefixString: u32,
    uUnique: u32,
    lpTempFileName: u32,
) -> u32 {
    if lpPathName == 0 || lpTempFileName == 0 {
        set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let dir = ctx.memory.read_str(lpPathName).to_string();
    let prefix = if lpPrefixString == 0 {
        String::new()
    } else {
        ctx.memory.read_str(lpPrefixString).to_string()
    };
    let (name, n) = temp_file_name(&dir, &prefix, uUnique);
    if n != 0 {
        let mut z = name.into_bytes();
        z.push(0);
        crate::guest::write_bytes(&mut ctx.memory, lpTempFileName, &z);
    }
    super::dirchanges::deliver(ctx);
    n
}

// Wine: dlls/kernelbase/file.c GetTempFileNameW
#[win32_derive::dllexport]
pub fn GetTempFileNameW(
    ctx: &mut Context,
    lpPathName: Ptr<u16>,
    lpPrefixString: Ptr<u16>,
    uUnique: u32,
    lpTempFileName: Ptr<u16>,
) -> u32 {
    if lpPathName.addr == 0 || lpTempFileName.addr == 0 {
        set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let dir = wstr(ctx, lpPathName);
    let prefix = if lpPrefixString.addr == 0 {
        String::new()
    } else {
        wstr(ctx, lpPrefixString)
    };
    let (name, n) = temp_file_name(&dir, &prefix, uUnique);
    if n != 0 {
        // MAX_PATH units, as Wine's swprintf bound.
        put_wstr(ctx, lpTempFileName, 260, &name);
    }
    super::dirchanges::deliver(ctx);
    n
}

// --- file mappings --------------------------------------------------------------------------

/// A file mapping: views are copies of the file, read when mapped (FlushViewOfFile writes a
/// writable view's changes back, and the file's other writable views are given what it and
/// WriteFile write: `show_in_views`). A mapping backed by the paging file (CreateFileMapping of
/// INVALID_HANDLE_VALUE: shared memory) is guest memory allocated once, `memory`, which every
/// view shows: there is one process, so all its views are the same bytes.
pub struct FileMapping {
    file: HANDLE,
    size: u64,
    memory: Option<u32>,
    /// Base page protection passed to CreateFileMapping (PAGE_READONLY, PAGE_READWRITE, ...).
    protect: u32,
    /// SEC_IMAGE: its views' pages are copy-on-write (issue 1515).
    image: bool,
    /// Parsed PE header metadata cached at SEC_IMAGE creation time so NtQuerySection and
    /// NtMapViewOfSection remain accurate even after hFile is closed or mutated.
    pe_info: Option<PeSectionInfo>,
    /// Open handles to it (a named one is shared: CreateFileMapping of its name again).
    pub(super) refs: u32,
}

/// File objects kept alive for a mapping after the program closed their handle (see
/// `keep_mapped_file`): their handles, which the program never saw.
static KEPT_FILES: std::sync::Mutex<Vec<HANDLE>> = std::sync::Mutex::new(Vec::new());

/// CloseHandle of a file (`file`, its object just removed from `objects` under `h`) that a
/// mapping was made of: the section keeps the file referenced (Wine: the server's mapping holds
/// the file; Windows likewise), so its object goes back under a new handle the program never
/// saw, and the mappings follow it. Gives the object back if no mapping refers to `h`.
pub(super) fn keep_mapped_file(
    objects: &mut crate::handle::Handles<Object>,
    h: HANDLE,
    file: Object,
) -> Option<Object> {
    let mapped = objects
        .iter()
        .any(|(_, o)| matches!(o, Object::FileMapping(m) if m.file == h));
    if !mapped {
        return Some(file);
    }
    let kept = objects.add(file);
    for (_, o) in objects.iter_mut() {
        if let Object::FileMapping(m) = o
            && m.file == h
        {
            m.file = kept;
        }
    }
    KEPT_FILES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(kept);
    super::file::defer_close_for_mapping(h.to_raw(), kept.to_raw());
    None
}

/// A mapping (made of the file `file`) was closed: a file kept only for mappings goes when the
/// last of them does, returning the released internal handle and object so the caller can drop
/// the file and finish close cleanup outside kernel32's lock.
pub(super) fn release_mapped_file(
    objects: &mut crate::handle::Handles<Object>,
    file: HANDLE,
) -> Option<(HANDLE, Object)> {
    let mut kept = KEPT_FILES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !kept.contains(&file)
        || objects
            .iter()
            .any(|(_, o)| matches!(o, Object::FileMapping(m) if m.file == file))
    {
        return None;
    }
    kept.retain(|&k| k != file);
    objects.remove(file).map(|obj| (file, obj))
}

impl FileMapping {
    /// The file it maps (NULL for shared memory).
    pub(super) fn file(&self) -> HANDLE {
        self.file
    }

    /// Its shared memory (paging-file backed), if any: CloseHandle's last handle lets go of it.
    pub(super) fn shared_memory(&self) -> Option<u32> {
        self.memory
    }
}

/// The file views mapped: (address, length, mapping name for Mappings::remove, protection).
static VIEWS: Mutex<Vec<(u32, u32, String, u32, bool)>> = Mutex::new(Vec::new());

/// The views of shared memory handed out: (view address, the shared memory's base). Each
/// holds the memory until UnmapViewOfFile lets go of it (issue 492: an unmap of an address
/// that is no view must not drop a hold that another view or the mapping handle owns), and
/// the view's protection.
static SHARED_VIEWS: Mutex<Vec<(u32, u32, u32)>> = Mutex::new(Vec::new());

/// Access rights granted by a section protection (without SECTION_QUERY, which MapViewOfFile
/// does not require from a duplicated handle).
// Wine: dlls/ntdll/unix/virtual.c virtual_map_section, dlls/kernel32/tests/virtual.c map_prot_to_access
fn map_prot_to_access(prot: u32) -> u32 {
    const SECTION_MAP_WRITE: u32 = 2;
    const SECTION_MAP_READ: u32 = 4;
    const SECTION_MAP_EXECUTE: u32 = 8;
    match prot & 0xff {
        0x04 => SECTION_MAP_READ | SECTION_MAP_WRITE,
        0x40 => SECTION_MAP_READ | SECTION_MAP_WRITE | SECTION_MAP_EXECUTE,
        0x02 | 0x08 => SECTION_MAP_READ,
        0x10 | 0x20 | 0x80 => SECTION_MAP_READ | SECTION_MAP_EXECUTE,
        _ => 0,
    }
}

/// Access rights required on the section handle for a view protection.
// Wine: dlls/ntdll/unix/virtual.c virtual_map_section
fn view_prot_to_access(prot: u32) -> u32 {
    const SECTION_MAP_WRITE: u32 = 2;
    const SECTION_MAP_READ: u32 = 4;
    const SECTION_MAP_EXECUTE: u32 = 8;
    match prot & 0xff {
        0x01 | 0x02 | 0x08 => SECTION_MAP_READ,
        0x04 => SECTION_MAP_WRITE,
        0x10 | 0x20 | 0x80 => SECTION_MAP_READ | SECTION_MAP_EXECUTE,
        0x40 => SECTION_MAP_WRITE | SECTION_MAP_EXECUTE,
        _ => SECTION_MAP_READ,
    }
}

/// Whether a section created with `map_prot` (and optional duplicated-handle `handle_access`)
/// allows `MapViewOfFile` with `desired_access`.
// Wine: dlls/ntdll/unix/virtual.c virtual_map_section
fn section_allows_view(map_prot: u32, handle_access: Option<u32>, desired_access: u32) -> bool {
    let mut sec_access = map_prot_to_access(map_prot);
    if let Some(alias) = handle_access {
        sec_access &= alias;
    }
    let view_access = view_prot_to_access(view_protection(desired_access));
    (view_access & sec_access) == view_access
}

/// The protection a view is mapped with, from MapViewOfFile's access (issue 1515).
// provenance: wine-port dlls/kernelbase/memory.c MapViewOfFileEx (LGPL-2.1-or-later)
fn view_protection(access: u32) -> u32 {
    const FILE_MAP_COPY: u32 = 1;
    const FILE_MAP_WRITE: u32 = 2;
    const FILE_MAP_READ: u32 = 4;
    const FILE_MAP_EXECUTE: u32 = 0x20;
    let exec = access & FILE_MAP_EXECUTE != 0;
    let access = access & !FILE_MAP_EXECUTE;
    let (plain, with_exec) = if access == FILE_MAP_COPY {
        (0x08, 0x80) // PAGE_WRITECOPY, PAGE_EXECUTE_WRITECOPY
    } else if access & FILE_MAP_WRITE != 0 {
        (0x04, 0x40) // PAGE_READWRITE, PAGE_EXECUTE_READWRITE
    } else if access & FILE_MAP_READ != 0 {
        (0x02, 0x20) // PAGE_READONLY, PAGE_EXECUTE_READ
    } else {
        (0x01, 0x01) // PAGE_NOACCESS
    };
    if exec { with_exec } else { plain }
}

/// The view holding `addr`: (view address, length, protection it was mapped with). A view of
/// shared memory runs to the end of the memory.
pub(super) fn view_of(addr: u32) -> Option<(u32, u32, u32)> {
    let views = VIEWS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(&(v, len, _, prot, _)) = views
        .iter()
        .find(|&&(v, len, _, _, _)| addr >= v && addr.wrapping_sub(v) < len)
    {
        return Some((v, len, prot));
    }
    drop(views);
    let shared_views = SHARED_VIEWS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let size_of = |base: u32| shared().iter().find(|e| e.0 == base).map_or(0, |e| e.1);
    shared_views
        .iter()
        .filter(|&&(v, base, _)| {
            v <= addr && addr >= base && addr.wrapping_sub(base) < size_of(base)
        })
        .max_by_key(|&&(v, _, _)| v)
        .map(|&(v, base, prot)| (v, base.wrapping_add(size_of(base)).wrapping_sub(v), prot))
}

/// File paths of live file-backed mapped views: `(view_addr, len, path)`.
static VIEW_PATHS: Mutex<Vec<(u32, u32, String)>> = Mutex::new(Vec::new());

/// Where a live file-backed view's bytes came from, for FlushViewOfFile to write them back.
#[derive(Clone)]
struct ViewBacking {
    view_addr: u32,
    /// The bytes of the view read from the file (from `view_addr`).
    file_len: u32,
    /// The mapping's file handle, written through while it is still that file.
    file_handle: HANDLE,
    file_offset: u64,
    /// Mapped PAGE_READWRITE or PAGE_EXECUTE_READWRITE (not write-copy, not an image).
    writable: bool,
    /// The file's host path, reopened once the handle is closed.
    host_path: Option<std::path::PathBuf>,
    /// A writable view's `file_len` bytes as they were read from the file or last written to it:
    /// what differs from them in the view is what the program changed. Empty for other views.
    /// The kernel32 state is locked, and an operation on the handle waited for, before it, never
    /// while it is held. The file is locked while it is held (flush_file_view_range); who has the
    /// file first takes only a new view's, which no other thread knows yet (map_view_internal).
    clean: Arc<Mutex<Vec<u8>>>,
}

static VIEW_BACKINGS: Mutex<Vec<ViewBacking>> = Mutex::new(Vec::new());

/// Run once, just after a new view's bytes were read from its file.
#[cfg(test)]
pub(super) static TEST_VIEW_READ: Mutex<Option<Box<dyn FnOnce() + Send>>> = Mutex::new(None);

/// Run once, when a view is about to show the bytes that a WriteFile, or another view's flush, wrote.
#[cfg(test)]
pub(super) static TEST_SHOW_IN_VIEW: Mutex<Option<Box<dyn FnOnce() + Send>>> = Mutex::new(None);

/// The host/Windows file path backing a file-mapped view covering `addr`, if any.
pub(super) fn mapped_view_path(addr: u32) -> Option<String> {
    VIEW_PATHS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|&&(v, len, _)| addr >= v && addr.wrapping_sub(v) < len)
        .map(|(_, _, p)| p.clone())
}

/// Whether `addr` lies in a paging-file-backed shared memory view.
pub(super) fn is_shared_view(addr: u32) -> bool {
    let shared_views = SHARED_VIEWS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let size_of = |base: u32| shared().iter().find(|e| e.0 == base).map_or(0, |e| e.1);
    shared_views
        .iter()
        .any(|&(v, base, _)| v <= addr && addr >= base && addr.wrapping_sub(base) < size_of(base))
}

/// Whether `addr` is in a view of a file's mapping (an image's too), not the paging file's.
pub(super) fn file_view(addr: u32) -> bool {
    VIEWS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .any(|&(v, len, _, _, _)| addr >= v && addr.wrapping_sub(v) < len)
}

/// Whether `addr` is in a view of a SEC_IMAGE mapping (issue 1515).
pub(super) fn image_view(addr: u32) -> bool {
    VIEWS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .any(|&(v, len, _, _, image)| image && addr >= v && addr.wrapping_sub(v) < len)
}

/// Paging-file backed mappings' memory: (address, size, holds). A mapping object holds its
/// memory until its last handle is closed, and each view of it until unmapped; the memory is
/// unmapped when nothing holds it (closing the handle right after MapViewOfFile is the usual
/// way to use one).
static SHARED: Mutex<Vec<(u32, u32, u32)>> = Mutex::new(Vec::new());

const SHARED_DESC: &str = "shared memory";

fn shared() -> std::sync::MutexGuard<'static, Vec<(u32, u32, u32)>> {
    SHARED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether shared memory `e` (address, size, holds) holds `addr`.
fn holds(e: &(u32, u32, u32), addr: u32) -> bool {
    addr >= e.0 && addr.wrapping_sub(e.0) < e.1
}

/// Take a hold on the shared memory holding `addr`.
fn shared_hold(addr: u32) {
    if let Some(e) = shared().iter_mut().find(|e| holds(e, addr)) {
        e.2 = e.2.saturating_add(1);
    }
}

/// Let go of a hold on the shared memory holding `addr` (its object's last handle, or a view);
/// false if no shared memory holds it.
pub(super) fn shared_release(addr: u32) -> bool {
    let freed = {
        let mut shared = shared();
        let Some(i) = shared.iter().position(|e| holds(e, addr)) else {
            return false;
        };
        let left = shared.get_mut(i).map_or(0, |e| {
            e.2 = e.2.saturating_sub(1);
            e.2
        });
        if left != 0 {
            None
        } else {
            let base = shared.get(i).map(|e| e.0);
            shared.retain(|e| !holds(e, addr));
            base
        }
    };
    if let Some(base) = freed {
        super::state::mappings().remove(base, SHARED_DESC);
    }
    true
}

/// Room for a mapping of `size` bytes in guest memory (Mappings::alloc panics without it).
fn room_for(size: u64) -> bool {
    size <= 0xffff_f000 && super::state::mappings().has_room(runtime::round_to_page(size as u32))
}

const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const ERROR_ALREADY_EXISTS: u32 = 183;

// Wine: dlls/kernel32/sync.c CreateFileMappingA (kernelbase CreateFileMappingW: a name that
// exists is the same section, ERROR_ALREADY_EXISTS; a paging-file mapping of size 0 is
// ERROR_INVALID_PARAMETER)
#[win32_derive::dllexport]
pub fn CreateFileMappingA(
    ctx: &mut Context,
    hFile: HANDLE,
    lpFileMappingAttributes: u32,
    flProtect: u32,
    dwMaximumSizeHigh: u32,
    dwMaximumSizeLow: u32,
    lpName: u32,
) -> HANDLE {
    let name = (lpName != 0).then(|| ctx.memory.read_str(lpName).to_string());
    create_file_mapping(
        ctx,
        hFile,
        flProtect,
        dwMaximumSizeHigh,
        dwMaximumSizeLow,
        name,
    )
}

// Wine: dlls/kernelbase/sync.c CreateFileMappingW (CreateFileMappingA's, with a UTF-16 name).
#[win32_derive::dllexport]
pub fn CreateFileMappingW(
    ctx: &mut Context,
    hFile: HANDLE,
    lpFileMappingAttributes: u32,
    flProtect: u32,
    dwMaximumSizeHigh: u32,
    dwMaximumSizeLow: u32,
    lpName: u32,
) -> HANDLE {
    let name = (lpName != 0).then(|| ctx.memory.read_wstr(lpName).to_string_lossy());
    create_file_mapping(
        ctx,
        hFile,
        flProtect,
        dwMaximumSizeHigh,
        dwMaximumSizeLow,
        name,
    )
}

/// A name already in use: another handle to that mapping with ERROR_ALREADY_EXISTS, or, for
/// an object of another kind (event, mutex...), NULL with ERROR_INVALID_HANDLE. Wine:
/// NtCreateSection fails with STATUS_OBJECT_TYPE_MISMATCH (ERROR_INVALID_HANDLE) on a name
/// of another object type, as the event/mutex/semaphore constructors do (event.rs named()).
/// `None`: the name is free (or there is none).
fn existing_mapping(name: &Option<String>) -> Option<HANDLE> {
    let name = name.as_ref()?;
    let mut k = lock();
    let h = *k.names.get(name)?;
    match k.objects.object_mut(h) {
        Some(Object::FileMapping(m)) => {
            m.refs = m.refs.saturating_add(1);
            let opened = k.objects.open(h, crate::handle::FULL_ACCESS).unwrap_or(h);
            drop(k);
            set_last_error(ERROR_ALREADY_EXISTS);
            Some(opened)
        }
        Some(_) => {
            drop(k);
            set_last_error(ERROR_INVALID_HANDLE);
            Some(HANDLE::null())
        }
        None => None,
    }
}

/// Whether CreateFileMapping takes this protection: with the SEC_* flags taken off, read-only,
/// write-copy, read-write or their execute forms; anything else (PAGE_NOACCESS, PAGE_EXECUTE,
/// combinations) is ERROR_INVALID_PARAMETER. 0 is read-only on a Windows 9x version.
// Wine: dlls/kernelbase/sync.c CreateFileMappingW (sec_flags; "Win9x compatibility"; the protect
// switch); kernel32 tests virtual.c 4216-4220 (PAGE_EXECUTE must fail, ERROR_INVALID_PARAMETER).
// provenance: wine-port dlls/kernelbase/sync.c CreateFileMappingW (protection check) (LGPL-2.1-or-later)
fn mapping_protect_valid(flProtect: u32) -> bool {
    const SEC_FLAGS: u32 = 0x0080_0000 // SEC_FILE
        | 0x0100_0000 // SEC_IMAGE
        | 0x0400_0000 // SEC_RESERVE
        | 0x0800_0000 // SEC_COMMIT
        | 0x1000_0000 // SEC_NOCACHE
        | 0x4000_0000 // SEC_WRITECOMBINE
        | 0x8000_0000; // SEC_LARGE_PAGES
    const VER_PLATFORM_WIN32_WINDOWS: u32 = 1;
    let protect = flProtect & !SEC_FLAGS;
    if protect == 0 {
        return super::osversion::rtl_version().platform == VER_PLATFORM_WIN32_WINDOWS;
    }
    // PAGE_READONLY, PAGE_WRITECOPY, PAGE_READWRITE, PAGE_EXECUTE_READ, PAGE_EXECUTE_WRITECOPY,
    // PAGE_EXECUTE_READWRITE
    matches!(protect, 0x02 | 0x08 | 0x04 | 0x20 | 0x80 | 0x40)
}

fn create_file_mapping(
    ctx: &mut Context,
    hFile: HANDLE,
    flProtect: u32,
    dwMaximumSizeHigh: u32,
    dwMaximumSizeLow: u32,
    name: Option<String>,
) -> HANDLE {
    if !mapping_protect_valid(flProtect) {
        set_last_error(87); // ERROR_INVALID_PARAMETER
        return HANDLE::null();
    }
    const SEC_IMAGE_FLAG: u32 = 0x0100_0000;
    let base_protect = match flProtect & 0xff {
        0 => 0x02, // PAGE_READONLY (Win9x compatibility)
        p => p,
    };
    // Wine: server/mapping.c / kernel32 tests virtual.c 4231: SEC_IMAGE rejects write protections.
    if flProtect & SEC_IMAGE_FLAG != 0 && matches!(base_protect, 0x04 | 0x40) {
        set_last_error(87); // ERROR_INVALID_PARAMETER
        return HANDLE::null();
    }
    if hFile.to_raw() == u32::MAX {
        // Backed by the paging file: zeroed memory of the maximum size.
        let size = dwMaximumSizeLow;
        if dwMaximumSizeHigh != 0 || size == 0 {
            set_last_error(87); // ERROR_INVALID_PARAMETER
            return HANDLE::null();
        }
        // A name made before (by this process: there is no other) is the same mapping, another
        // handle to it, with ERROR_ALREADY_EXISTS (its size stays).
        if let Some(h) = existing_mapping(&name) {
            return h;
        }
        if !room_for(size as u64) {
            log::warn!("CreateFileMappingA: no room for {size:#x} bytes of shared memory");
            set_last_error(ERROR_NOT_ENOUGH_MEMORY);
            return HANDLE::null();
        }
        let addr = super::state::mappings().alloc(SHARED_DESC.into(), size);
        if let Some(bytes) = crate::guest::bytes_mut(&mut ctx.memory, addr, size as usize) {
            bytes.fill(0);
        }
        shared().push((addr, runtime::round_to_page(size), 1));
        log::debug!("CreateFileMappingA: shared memory {name:?} ({size:#x} bytes) at {addr:#x}");
        let mut k = lock();
        let h = k.objects.add(Object::FileMapping(FileMapping {
            file: HANDLE::null(),
            size: size as u64,
            memory: Some(addr),
            protect: base_protect,
            image: false,
            pe_info: None,
            refs: 1,
        }));
        if let Some(name) = name {
            k.names.insert(name, h);
        }
        drop(k);
        set_last_error(0);
        return h;
    }
    if dwMaximumSizeHigh == 0 && dwMaximumSizeLow == 0 {
        // The size query below uses the file position. Wait before looking up the name, which
        // another thread could claim while we wait (par4-astra 5e62ebab2).
        drop(super::lock_io(hFile.to_raw()));
    }
    if let Some(h) = existing_mapping(&name) {
        return h;
    }
    let mut k = super::lock_io(hFile.to_raw());
    let Some(Object::File(file)) = k.objects.get_mut(hFile) else {
        log::warn!("CreateFileMappingA({hFile:?}): only file-backed mappings are supported");
        drop(k);
        set_last_error(ERROR_INVALID_HANDLE);
        return HANDLE::null();
    };
    // Wine: server/mapping.c create_mapping checks file handle access before size/grow.
    if !super::file::file_access_allows_mapping(hFile.to_raw(), flProtect) {
        drop(k);
        set_last_error(5); // ERROR_ACCESS_DENIED
        return HANDLE::null();
    }
    let max = (dwMaximumSizeHigh as u64) << 32 | dwMaximumSizeLow as u64;
    let mut f = file.get();
    let pos = f.stream_position().unwrap_or(0);
    let len = f.seek(SeekFrom::End(0)).unwrap_or(0);
    let _ = f.seek(SeekFrom::Start(pos));
    // Wine: server/mapping.c create_mapping: the size of an empty file is no size
    // (STATUS_MAPPED_FILE_SIZE_ZERO: ERROR_FILE_INVALID); past the file's end, a mapping that
    // can't write the file (dlls/ntdll/unix/sync.c NtCreateSection: only PAGE_READWRITE and
    // PAGE_EXECUTE_READWRITE without SEC_IMAGE ask for FILE_WRITE_DATA) or beyond NTFS's limit
    // (2^54 bytes) is STATUS_SECTION_TOO_BIG (ERROR_NOT_ENOUGH_MEMORY), and any other grows the
    // file to the mapping's size (grow_file; Microsoft's CreateFileMapping docs say the same)
    // (kernel32 tests file.c test_MapFile 3252-3276).
    if max == 0 && len == 0 {
        drop(f);
        drop(k);
        set_last_error(1006); // ERROR_FILE_INVALID
        return HANDLE::null();
    }
    if max > len {
        let writes = matches!(flProtect & 0xff, 0x04 | 0x40) && flProtect & 0x0100_0000 == 0;
        if !writes || max >> 54 != 0 || f.set_len(max).is_err() {
            drop(f);
            drop(k);
            set_last_error(ERROR_NOT_ENOUGH_MEMORY);
            return HANDLE::null();
        }
    }
    let size = if max != 0 { max } else { len };
    const SEC_IMAGE: u32 = 0x0100_0000;
    let image = flProtect & SEC_IMAGE != 0;
    let pe_info = if image {
        let cur = f.stream_position().unwrap_or(0);
        let _ = f.seek(SeekFrom::Start(0));
        let mut data = Vec::new();
        let _ = f.read_to_end(&mut data);
        let _ = f.seek(SeekFrom::Start(cur));
        let parsed = parse_pe_section_info(&data);
        if parsed.is_some() {
            crate::faked::faked!(
                kind: "differs",
                "kernel32",
                "CreateFileMapping SEC_IMAGE: sections are laid out by RVA, but per-section page protections and base relocations aren't applied"
            );
        } else {
            crate::faked::faked!(
                kind: "differs",
                "kernel32",
                "CreateFileMapping SEC_IMAGE: non-PE file mapped as raw bytes"
            );
        }
        parsed
    } else {
        None
    };
    drop(f);
    let file = k.objects.resolve(hFile);
    let h = k.objects.add(Object::FileMapping(FileMapping {
        file,
        size,
        memory: None,
        protect: base_protect,
        image,
        pe_info,
        refs: 1,
    }));
    if let Some(name) = name {
        k.names.insert(name, h);
    }
    // Register the holder before releasing kernel32's lock so no concurrent SetEndOfFile/CloseHandle
    // sees the mapping without its holder (same lock order as event.rs CloseHandle / file.rs SetEndOfFile).
    super::k32file3::mapping_made(h.to_raw(), hFile.to_raw());
    super::k32file3::mapping_protects(h.to_raw(), image, base_protect);
    drop(k);
    h
}

fn read_file_at(file: &mut host::fs::File, offset: u64, dst: &mut [u8]) {
    if file.seek(SeekFrom::Start(offset)).is_err() {
        return;
    }
    let mut total = 0usize;
    while total < dst.len() {
        let Some(rest) = dst.get_mut(total..) else {
            break;
        };
        match file.read(rest) {
            Ok(0) | Err(_) => break,
            Ok(n) => total = total.saturating_add(n),
        }
    }
}

/// Core view mapping shared by MapViewOfFile and NtMapViewOfSection; returns `(addr, view_size)`
/// where `view_size` is the actual mapped length rounded up to the guest page size (0 on failure).
// Wine: dlls/ntdll/unix/virtual.c virtual_map_section, map_image_into_view
// provenance: wine-port dlls/ntdll/unix/virtual.c map_image_into_view (LGPL-2.1-or-later)
fn map_view_internal(
    ctx: &mut Context,
    hFileMappingObject: HANDLE,
    dwDesiredAccess: u32,
    offset: u64,
    dwNumberOfBytesToMap: u32,
    req_base: Option<u32>,
) -> (u32, u32) {
    let mut k = super::file::lock_io_for(|k| match k.objects.get(hFileMappingObject) {
        Some(Object::FileMapping(m)) if m.memory.is_none() => Some(m.file.to_raw()),
        _ => None,
    });
    let alias_access = k.objects.alias_access(hFileMappingObject);
    let Some(Object::FileMapping(m)) = k.objects.get(hFileMappingObject) else {
        log::warn!("MapViewOfFile({hFileMappingObject:?}): not a file mapping");
        drop(k);
        set_last_error(ERROR_INVALID_HANDLE);
        return (0, 0);
    };
    if !section_allows_view(m.protect, alias_access, dwDesiredAccess) {
        drop(k);
        set_last_error(5); // ERROR_ACCESS_DENIED
        return (0, 0);
    }
    if let Some(addr) = m.memory {
        // Shared memory: the view is the mapping's own memory.
        if offset >= m.size {
            drop(k);
            set_last_error(5); // ERROR_ACCESS_DENIED
            return (0, 0);
        }
        let max_len = m.size.saturating_sub(offset).min(0xffff_f000) as u32;
        let view_len = if dwNumberOfBytesToMap != 0 {
            dwNumberOfBytesToMap.min(max_len)
        } else {
            max_len
        };
        let view = addr.wrapping_add(offset as u32);
        if let Some(req) = req_base
            && req != view
        {
            drop(k);
            crate::faked::faked!(
                kind: "differs",
                "ntdll",
                "NtMapViewOfSection: non-NULL BaseAddress for paging-file section cannot be relocated: STATUS_CONFLICTING_ADDRESSES"
            );
            set_last_error(487); // ERROR_INVALID_ADDRESS
            return (0, 0);
        }
        // Take the shared-memory hold while `kernel32::STATE` is still locked so a concurrent
        // `CloseHandle` on the last mapping handle cannot release `addr` before the view pins it
        // (H146). `SHARED` is a leaf mutex and never acquires `kernel32::STATE`.
        shared_hold(addr);
        drop(k);
        SHARED_VIEWS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((view, addr, view_protection(dwDesiredAccess)));
        // FILE_MAP_EXECUTE: the program may run what is in the view (the other views' below).
        crate::interp::note_protection(view, view_len, view_protection(dwDesiredAccess));
        return (view, runtime::round_to_page(view_len.max(1)));
    }
    let (file_h, size, image, pe_info) = (m.file, m.size, m.image, m.pe_info.clone());
    let layout_image = image
        && offset == 0
        && pe_info
            .as_ref()
            .is_some_and(|pe| pe.size_of_image > 0 && pe.size_of_image <= 0xffff_f000);
    if image && offset != 0 && pe_info.is_some() {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "MapViewOfFile SEC_IMAGE with non-zero file offset: mapped as raw file bytes rather than RVA slice"
        );
    }
    let len = if layout_image {
        let img = runtime::round_to_page(pe_info.as_ref().map_or(0, |pe| pe.size_of_image));
        if dwNumberOfBytesToMap != 0 {
            (dwNumberOfBytesToMap as u64).min(img as u64)
        } else {
            img as u64
        }
    } else if dwNumberOfBytesToMap != 0 {
        dwNumberOfBytesToMap as u64
    } else {
        size.saturating_sub(offset)
    };
    if len > 0xffff_f000 || (req_base.is_none() && !room_for(len)) {
        drop(k);
        log::warn!("MapViewOfFile({hFileMappingObject:?}): no room for {len:#x} bytes");
        set_last_error(ERROR_NOT_ENOUGH_MEMORY);
        return (0, 0);
    }
    let len = len as u32;
    let desc = format!("view {hFileMappingObject:?}+{offset:#x}");
    let Some(Object::File(file)) = k.objects.object_mut(file_h) else {
        drop(k);
        set_last_error(ERROR_INVALID_HANDLE);
        return (0, 0);
    };
    // (The address range is taken only once the view is certain: no early return after it.)
    let alloc_len = len.max(1);
    let addr = if let Some(req) = req_base {
        if !super::state::mappings().reserve_at(desc.clone(), req, alloc_len) {
            drop(k);
            set_last_error(487); // ERROR_INVALID_ADDRESS
            return (0, 0);
        }
        req
    } else {
        super::state::mappings().alloc(desc.clone(), alloc_len)
    };
    let view_prot = view_protection(dwDesiredAccess);
    let writable = !image && matches!(view_prot, 0x04 | 0x40);
    let host_path = super::file::handle_path(file_h.to_raw());
    let mut file = file.get();
    let pos = file.stream_position().unwrap_or(0);
    // (The mapping allocator handed out [addr, addr+alloc_len): guest memory, so the slice is
    // there; taken checked all the same, issue 1086.)
    let Some(buf) = crate::guest::bytes_mut(&mut ctx.memory, addr, len as usize) else {
        drop(file);
        drop(k);
        super::state::mappings().remove(addr, &desc);
        set_last_error(ERROR_NOT_ENOUGH_MEMORY);
        return (0, 0);
    };
    buf.fill(0);
    // The view is known, with `clean` locked, before the file is read: what a WriteFile through
    // another handle writes meanwhile is either read here or shown in the view afterwards.
    let clean = Arc::<Mutex<Vec<u8>>>::default();
    let mut read = clean
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    VIEW_BACKINGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(ViewBacking {
            view_addr: addr,
            file_len: len,
            file_handle: file_h,
            file_offset: offset,
            writable,
            host_path: host_path.clone(),
            clean: clean.clone(),
        });
    if layout_image && let Some(ref pe) = pe_info {
        // Lay out PE headers at offset 0 and each section at its VirtualAddress.
        // Wine: dlls/ntdll/unix/virtual.c map_image_into_view (2964-3022): skip sections
        // without raw data (e.g. .bss with PointerToRawData == 0), round file offsets down
        // to 512-byte sector boundaries, and clamp copy length to the section's mapped size.
        let hdr_len = if pe.size_of_headers != 0 {
            pe.size_of_headers as usize
        } else {
            pe.sections
                .iter()
                .map(|s| s.0 as usize)
                .min()
                .unwrap_or(size.min(usize::MAX as u64) as usize)
        }
        .min(buf.len());
        if let Some(hdr) = buf.get_mut(..hdr_len) {
            read_file_at(&mut file, 0, hdr);
        }
        let section_align =
            if pe.section_alignment.is_power_of_two() && pe.section_alignment >= 0x1000 {
                pe.section_alignment
            } else {
                0x1000
            };
        let align_mask = section_align.saturating_sub(1) as usize;
        const SECTOR_MASK: usize = 0x1ff;
        let round_up = |val: usize, mask: usize| val.saturating_add(mask) & !mask;
        for &(vaddr, vsize, raw_off, raw_size) in &pe.sections {
            if raw_off == 0 || raw_size == 0 {
                continue;
            }
            let map_size = if vsize == 0 {
                round_up(raw_size as usize, align_mask)
            } else {
                round_up(vsize as usize, align_mask)
            };
            let file_start = (raw_off as usize) & !SECTOR_MASK;
            let file_size = round_up(
                (raw_off as usize)
                    .saturating_sub(file_start)
                    .saturating_add(raw_size as usize),
                SECTOR_MASK,
            )
            .min(map_size);
            let dst_start = vaddr as usize;
            let avail = buf.len().saturating_sub(dst_start);
            let copy_len = file_size.min(avail);
            if copy_len > 0
                && let Some(dst) = buf.get_mut(dst_start..dst_start.saturating_add(copy_len))
            {
                read_file_at(&mut file, file_start as u64, dst);
            }
        }
    } else {
        read_file_at(&mut file, offset, buf);
    }
    let _ = file.seek(SeekFrom::Start(pos));
    drop(file);
    #[cfg(test)]
    if let Some(f) = TEST_VIEW_READ
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
    {
        f();
    }
    if writable {
        let Some(copy) = copy_of(buf) else {
            drop(read);
            VIEW_BACKINGS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .retain(|b| !Arc::ptr_eq(&b.clean, &clean));
            drop(k);
            super::state::mappings().remove(addr, &desc);
            set_last_error(ERROR_NOT_ENOUGH_MEMORY);
            return (0, 0);
        };
        *read = copy;
    }
    drop(read);
    let view_path = host_path.as_ref().map(|p| p.to_string_lossy().into_owned());
    // (The holders go by the mapping's own number, not by a duplicate's or an opened handle.)
    let mapping = k.objects.resolve(hFileMappingObject).to_raw();
    super::k32file3::view_mapped(mapping, addr);
    drop(k);
    let mapped_len = runtime::round_to_page(alloc_len);
    let view_len = if layout_image { mapped_len } else { alloc_len };
    if let Some(path) = view_path {
        VIEW_PATHS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((addr, view_len, path));
    }
    VIEWS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push((addr, view_len, desc, view_prot, image));
    // FILE_MAP_EXECUTE.
    crate::interp::note_protection(addr, view_len, view_prot);
    (addr, mapped_len)
}

/// A copy of `bytes`, None when the host has no memory for it.
fn copy_of(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut copy = Vec::new();
    copy.try_reserve_exact(bytes.len()).ok()?;
    copy.extend_from_slice(bytes);
    Some(copy)
}

/// A view (its address and length, 0 if it can't be made). The error is ERROR_NOT_ENOUGH_MEMORY
/// also when the host has no memory for the bytes that a writable view of a file keeps to find its
/// changes by (Microsoft, MapViewOfFile: NULL, and GetLastError has the reason).
fn map_view(
    ctx: &mut Context,
    mapping: HANDLE,
    access: u32,
    offset: u64,
    size: u32,
    base: Option<u32>,
) -> (u32, u32) {
    let made = map_view_internal(ctx, mapping, access, offset, size, base);
    let writable = VIEW_BACKINGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .any(|b| made.0 != 0 && b.view_addr == made.0 && b.writable);
    if writable {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "MapViewOfFile: a writable view of a file is a copy, and only FlushViewOfFile writes its changes to the file (not UnmapViewOfFile, nor the program's end)"
        );
    }
    made
}

/// The bytes a view of the mapping `section` may ask for: the mapping's size, or any number for
/// an image, whose view is the whole image however many are asked for
/// (testdata/sizes_order.wine.txt "image view of SizeOfImage + 0x1000: not 0"). None if the
/// handle isn't a mapping.
fn section_length(section: HANDLE) -> Option<u64> {
    match lock().objects.get(section) {
        Some(Object::FileMapping(m)) => Some(if m.image { u64::MAX } else { m.size }),
        _ => None,
    }
}

/// A view of `size` bytes (0: to the end) at `offset` passes the pages of a section `length`
/// bytes long.
fn view_too_long(length: u64, offset: u64, size: u32) -> bool {
    let pages = length.saturating_add(0xfff) & !0xfff;
    size != 0 && offset.saturating_add(u64::from(size)) > pages
}

/// Why MapViewOfFile and MapViewOfFileEx refuse a view: the offset's alignment before the
/// handle, the handle before the length (testdata/sizes_order.wine.txt "a bad handle, offset
/// 0x100, 0x1000 bytes: 0, last error 1132"; sizes_more.w64.wine.txt "MapViewOfFile of a bad
/// handle huge: 0, last error 6"; sizes_plain.wine.txt "MapViewOfFile of 0x10000: 0, last
/// error 5"; huge_sizes.w64.wine.txt "MapViewOfFile huge: 0, last error 5").
fn view_refused(section: HANDLE, offset: u64, size: u32) -> bool {
    let error = match section_length(section) {
        _ if offset & 0xffff != 0 => 1132, // ERROR_MAPPED_ALIGNMENT
        None => 6,                         // ERROR_INVALID_HANDLE
        Some(length) if view_too_long(length, offset, size) => 5, // ERROR_ACCESS_DENIED
        Some(_) => return false,
    };
    set_last_error(error);
    true
}

// Wine: dlls/kernelbase/memory.c MapViewOfFile (MapViewOfFileEx, NtMapViewOfSection)
#[win32_derive::dllexport(nolock)]
pub fn MapViewOfFile(
    ctx: &mut Context,
    hFileMappingObject: HANDLE,
    dwDesiredAccess: u32,
    dwFileOffsetHigh: u32,
    dwFileOffsetLow: u32,
    #[size_t] dwNumberOfBytesToMap: u32,
) -> u32 {
    let offset = (dwFileOffsetHigh as u64) << 32 | dwFileOffsetLow as u64;
    if view_refused(hFileMappingObject, offset, dwNumberOfBytesToMap) {
        return 0;
    }
    map_view(
        ctx,
        hFileMappingObject,
        dwDesiredAccess,
        offset,
        dwNumberOfBytesToMap,
        None,
    )
    .0
}

// Wine: dlls/kernelbase/memory.c MapViewOfFileEx
#[win32_derive::dllexport(nolock)]
pub fn MapViewOfFileEx(
    ctx: &mut Context,
    hFileMappingObject: HANDLE,
    dwDesiredAccess: u32,
    dwFileOffsetHigh: u32,
    dwFileOffsetLow: u32,
    #[size_t] dwNumberOfBytesToMap: u32,
    lpBaseAddress: u32,
) -> u32 {
    if lpBaseAddress != 0 && lpBaseAddress & 0xffff != 0 {
        set_last_error(1132); // ERROR_MAPPED_ALIGNMENT
        return 0;
    }
    let offset = (dwFileOffsetHigh as u64) << 32 | dwFileOffsetLow as u64;
    if view_refused(hFileMappingObject, offset, dwNumberOfBytesToMap) {
        return 0;
    }
    map_view(
        ctx,
        hFileMappingObject,
        dwDesiredAccess,
        offset,
        dwNumberOfBytesToMap,
        (lpBaseAddress != 0).then_some(lpBaseAddress),
    )
    .0
}

/// UnmapViewOfFile. Wine: dlls/kernelbase/memory.c UnmapViewOfFile -> NtUnmapViewOfSection:
/// an address in a view unmaps that view (dlls/ntdll/unix/virtual.c find_view); any other is
/// STATUS_NOT_MAPPED_VIEW, ERROR_INVALID_ADDRESS (kernel32/tests/virtual.c 1150-1162: memory
/// from VirtualAlloc, an address inside it, 0xdeadbeef). A view of shared memory lets go of
/// its hold on the memory; its last holder unmaps it.
#[win32_derive::dllexport]
pub fn UnmapViewOfFile(ctx: &mut Context, lpBaseAddress: u32) -> bool {
    const ERROR_INVALID_ADDRESS: u32 = 487;
    let a = lpBaseAddress;
    let mut views = VIEWS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(i) = views
        .iter()
        .position(|&(v, len, _, _, _)| a >= v && a.wrapping_sub(v) < len)
    {
        let (addr, len, desc, _, _) = views.remove(i);
        drop(views);
        VIEW_PATHS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|&(v, _, _)| v != addr);
        let gone: Vec<ViewBacking> = {
            let mut backings = VIEW_BACKINGS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let (gone, kept) = std::mem::take(&mut *backings)
                .into_iter()
                .partition(|b| b.view_addr == addr);
            *backings = kept;
            gone
        };
        // Microsoft, UnmapViewOfFile: modified pages are written "lazily" after the unmapping.
        let changed = gone
            .iter()
            .filter(|b| b.writable && forget_clean(&ctx.memory, b))
            .count();
        if changed != 0 {
            crate::faked::faked!(
                kind: "differs",
                "kernel32",
                "UnmapViewOfFile: changes to a file view that FlushViewOfFile didn't write are dropped"
            );
        }
        super::k32file3::view_unmapped(addr);
        // A view's VirtualProtect ends with it (issue 1515).
        super::system::forget_protections(addr, len);
        super::state::mappings().remove(addr, &desc);
        return true;
    }
    drop(views);
    let mut shared_views = SHARED_VIEWS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // The view at this address, else the nearest one below it in the same shared memory.
    let size_of = |base: u32| shared().iter().find(|e| e.0 == base).map_or(0, |e| e.1);
    let found = shared_views
        .iter()
        .enumerate()
        .filter(|&(_, &(v, base, _))| v <= a && a >= base && a.wrapping_sub(base) < size_of(base))
        .max_by_key(|&(_, &(v, _, _))| v)
        .map(|(i, _)| i);
    let Some(i) = found else {
        drop(shared_views);
        set_last_error(ERROR_INVALID_ADDRESS);
        return false;
    };
    let (view, base, _) = shared_views.remove(i);
    drop(shared_views);
    let len = base.wrapping_add(size_of(base)).wrapping_sub(view);
    super::system::forget_protections(view, len);
    shared_release(base)
}

/// Drops the `clean` bytes of a view that is being unmapped, so that nothing is written to its
/// memory any more (`show_in_views`). Whether it has changes that were never written to its file.
fn forget_clean(mem: &runtime::Memory, backing: &ViewBacking) -> bool {
    let mut clean = backing
        .clean
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let clean = std::mem::take(&mut *clean);
    crate::guest::bytes(mem, backing.view_addr, clean.len()).is_some_and(|now| now != &clean[..])
}

/// Whether a file has a writable view: whether `show_in_views` has anything to do.
pub(super) fn has_writable_views() -> bool {
    VIEW_BACKINGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .any(|b| b.writable)
}

/// The writable views of the file `path`.
fn writable_views(path: &std::path::Path) -> Vec<ViewBacking> {
    VIEW_BACKINGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .filter(|b| b.writable && b.host_path.as_deref() == Some(path))
        .cloned()
        .collect()
}

/// WriteFile just wrote the `len` bytes at guest address `from` to the file `path` at `offset`:
/// its writable views show them, whatever the program had there (Wine run flushview.c: "view shows
/// WriteFile's data"). Not to be called with the kernel32 state locked.
pub(super) fn show_in_views(
    mem: &mut runtime::Memory,
    path: &std::path::Path,
    offset: u64,
    (from, len): (u32, u32),
) {
    for view in writable_views(path) {
        show_in_view(mem, &view, offset, (from, len), true);
    }
}

/// Makes a view of a file show the `len` bytes at guest address `from`, just written to that file
/// at `offset`. What the program changed in the view and hasn't flushed is replaced as well if
/// `newest`, and else kept, to be written by the view's flush.
fn show_in_view(
    mem: &mut runtime::Memory,
    view: &ViewBacking,
    offset: u64,
    (from, len): (u32, u32),
    newest: bool,
) {
    // The part of the write that is in the view, as positions in the file.
    let first = offset.max(view.file_offset);
    let last = offset
        .saturating_add(u64::from(len))
        .min(view.file_offset.saturating_add(u64::from(view.file_len)));
    let count = last.saturating_sub(first) as usize;
    if count == 0 {
        return;
    }
    let source = from.wrapping_add(first.saturating_sub(offset) as u32);
    let at = first.saturating_sub(view.file_offset) as u32;
    let Some(new) = crate::guest::bytes(mem, source, count).and_then(copy_of) else {
        log::warn!("a view of a file misses {count} bytes just written: no memory to copy them");
        return;
    };
    #[cfg(test)]
    {
        let hook = TEST_SHOW_IN_VIEW
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(f) = hook {
            f();
        }
    }
    let mut clean = view
        .clean
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let clean = clean.get_mut(at as usize..(at as usize).saturating_add(count));
    let shown = crate::guest::bytes_mut(mem, view.view_addr.wrapping_add(at), count);
    // (No clean bytes: the view was unmapped in the meantime.)
    if let (Some(clean), Some(shown)) = (clean, shown) {
        for ((new, clean), shown) in new.iter().zip(clean).zip(shown) {
            if newest || *shown == *clean {
                *shown = *new;
            }
            *clean = *new;
        }
    }
}

/// The runs of bytes in which `now` differs from `then`, as `(start, end)` indexes.
fn changed_runs(now: &[u8], then: &[u8]) -> Vec<(usize, usize)> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for (i, _) in now
        .iter()
        .zip(then)
        .enumerate()
        .filter(|(_, (n, t))| n != t)
    {
        match runs.last_mut() {
            Some((_, end)) if *end == i => *end = i.saturating_add(1),
            _ => runs.push((i, i.saturating_add(1))),
        }
    }
    runs
}

/// Write what the program changed in guest bytes `[start, end)` of a writable file view to the
/// file: the bytes that differ from what was read or last written, as far as the file reaches (a
/// view never extends its file). The view's handle is written through while it names the file the
/// view was mapped from (its file position is kept); if that handle is closed, or can't write
/// (the program opened the file again), the file is reopened by its host path. The bytes written,
/// as `(start, end)` counted from `start`, and what keeps another operation on the handle waiting
/// (in parallel mode) until the caller has shown them in the file's other views.
fn flush_file_view_range(
    mem: &runtime::Memory,
    backing: &ViewBacking,
    start: u32,
    end: u32,
) -> std::io::Result<(Option<super::file::IoWaiting>, Vec<(usize, usize)>)> {
    let invalid = || std::io::Error::new(std::io::ErrorKind::InvalidInput, "view out of range");
    let first = start.checked_sub(backing.view_addr).ok_or_else(invalid)?;
    let len = end.checked_sub(start).ok_or_else(invalid)? as usize;
    let file_pos = backing
        .file_offset
        .checked_add(u64::from(first))
        .ok_or_else(invalid)?;
    let first = first as usize;
    // Before `clean`: this waits for an operation on the handle to end, and in its thread a
    // WriteFile shows its bytes in the views (show_in_view), for which it needs `clean`.
    let waiting; // (Declared first, so that an error drops it last, without the kernel32 lock.)
    let k = super::lock_io(backing.file_handle.to_raw());
    waiting = super::file::start_io_wait(backing.file_handle.to_raw());
    let mut clean = backing
        .clean
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let clean = first
        .checked_add(len)
        .and_then(|last| clean.get_mut(first..last))
        .ok_or_else(invalid)?;
    let now = crate::guest::bytes(mem, start, len).ok_or_else(invalid)?;
    let now = copy_of(now).ok_or(std::io::ErrorKind::OutOfMemory)?;
    let runs = changed_runs(&now, clean);
    if runs.is_empty() {
        return Ok((waiting, runs));
    }
    let mut write_to = |file: &mut host::fs::File| -> std::io::Result<Vec<(usize, usize)>> {
        let in_file = file.seek(SeekFrom::End(0))?.saturating_sub(file_pos);
        let in_file = usize::try_from(in_file).unwrap_or(usize::MAX);
        let mut written = Vec::new();
        for &(from, to) in &runs {
            let to = to.min(in_file);
            let (Some(new), Some(old)) = (now.get(from..to), clean.get_mut(from..to)) else {
                break; // Past the file's end, as are the runs after it.
            };
            file.seek(SeekFrom::Start(file_pos.saturating_add(from as u64)))?;
            file.write_all(new)?;
            for (old, &new) in old.iter_mut().zip(new) {
                *old = new;
            }
            written.push((from, to));
        }
        file.flush()?;
        Ok(written)
    };
    let same_file = super::file::handle_path(backing.file_handle.to_raw())
        .is_some_and(|p| backing.host_path.as_ref() == Some(&p));
    if same_file && let Some(Object::File(file)) = k.objects.object(backing.file_handle) {
        let mut file = file.get();
        let saved = file.stream_position();
        let written = write_to(&mut file);
        if let Ok(pos) = saved {
            let _ = file.seek(SeekFrom::Start(pos));
        }
        if let Ok(written) = written {
            return Ok((waiting, written));
        }
    }
    drop(k);
    let path = backing.host_path.as_ref().ok_or_else(invalid)?;
    let written = write_to(&mut host::fs::OpenOptions::new().write(true).open(path)?)?;
    Ok((waiting, written))
}

/// Shows the bytes that a flush of `backing` wrote (`written`, counted from guest address `start`)
/// in the file's other writable views.
fn show_in_other_views(
    mem: &mut runtime::Memory,
    backing: &ViewBacking,
    start: u32,
    written: &[(usize, usize)],
) {
    let Some(path) = backing.host_path.as_deref() else {
        return;
    };
    let mut others = writable_views(path);
    others.retain(|view| view.view_addr != backing.view_addr);
    for view in &others {
        for &(from, to) in written {
            // (Offsets in a view, which is in guest memory: they fit.)
            let (from, len) = (from as u32, to.saturating_sub(from) as u32);
            let at = start.wrapping_add(from);
            let offset = backing
                .file_offset
                .saturating_add(u64::from(at.wrapping_sub(backing.view_addr)));
            show_in_view(mem, view, offset, (at, len), false);
        }
    }
}

/// FlushViewOfFile. Wine: NtFlushVirtualMemory rounds the address down to a page and needs
/// `[address, address + size)` inside one view (else STATUS_INVALID_PARAMETER,
/// ERROR_INVALID_PARAMETER); size 0 is the rest of the view. Any view or VirtualAlloc
/// reservation flushes (kernelbase turns msync's STATUS_NOT_MAPPED_DATA into success). Pages are
/// the guest's 4 KiB pages, whatever the host's page size.
///
/// Views here are copies of the file (map_view_internal), so what the program changed in the
/// range is written to the file, and nothing else: Microsoft, FlushViewOfFile ("Dirty pages are
/// those whose contents have changed since the file view was mapped"); tests_flush_view.rs. The
/// file's other writable views get it, too (Wine run kernel32_view_set_back.c,
/// testdata/view_set_back.wine.txt).
// provenance: wine-informed dlls/kernelbase/memory.c FlushViewOfFile
// Wine: dlls/kernelbase/memory.c FlushViewOfFile; dlls/ntdll/unix/virtual.c NtFlushVirtualMemory
#[win32_derive::dllexport(nolock)]
pub fn FlushViewOfFile(
    ctx: &mut Context,
    lpBaseAddress: u32,
    #[size_t] dwNumberOfBytesToFlush: u32,
) -> bool {
    const ERROR_WRITE_FAULT: u32 = 29;
    const ERROR_INVALID_PARAMETER: u32 = 87;
    const GUEST_PAGE: u64 = 0x1000;
    let addr = lpBaseAddress & 0xffff_f000;
    // u64: a range past 4 GiB is no view's.
    let req_end = u64::from(addr).saturating_add(u64::from(dwNumberOfBytesToFlush));
    let view = view_of(addr)
        .map(|(v, len, _)| {
            (
                v,
                u64::from(v).saturating_add(u64::from(runtime::round_to_page(len.max(1)))),
            )
        })
        .or_else(|| {
            super::vprot::reservation(addr)
                .map(|(base, len)| (base, u64::from(base).saturating_add(len)))
        });
    let Some((view_addr, view_end)) = view else {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if req_end > view_end {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let backing = VIEW_BACKINGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .find(|b| b.view_addr == view_addr)
        .cloned();
    let Some(b) = backing.filter(|b| b.writable) else {
        return true;
    };
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "FlushViewOfFile: file views are copies, so ReadFile and other views don't see a view's changes before its flush, and a read-only view shows nothing written after it was mapped; only the bytes changed in the view are written"
    );
    let flush_end = if dwNumberOfBytesToFlush == 0 {
        view_end
    } else {
        req_end.saturating_add(GUEST_PAGE - 1) & !(GUEST_PAGE - 1)
    };
    let file_end = u64::from(b.view_addr).saturating_add(u64::from(b.file_len));
    let start = addr.max(b.view_addr);
    let end = u32::try_from(flush_end.min(file_end)).unwrap_or(u32::MAX);
    if end <= start {
        return true;
    }
    let flushed = flush_file_view_range(&ctx.memory, &b, start, end).map(|(waiting, written)| {
        show_in_other_views(&mut ctx.memory, &b, start, &written);
        drop(waiting);
    });
    super::file::finish_nolock_io();
    if flushed.is_err() {
        set_last_error(ERROR_WRITE_FAULT);
        return false;
    }
    true
}

fn read_u16_le(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        d.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn read_u32_le(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        d.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

#[derive(Clone)]
struct PeSectionInfo {
    entry_rva: u32,
    image_base: u32,
    section_alignment: u32,
    size_of_image: u32,
    size_of_headers: u32,
    /// `(virtual_address, virtual_size, pointer_to_raw_data, size_of_raw_data)` per PE section.
    sections: Vec<(u32, u32, u32, u32)>,
    file_size: u32,
    stack_reserve: u32,
    stack_commit: u32,
    subsystem: u32,
    minor_subsys: u16,
    major_subsys: u16,
    major_os: u16,
    minor_os: u16,
    characteristics: u16,
    dll_characteristics: u16,
    machine: u16,
    contains_code: u8,
    image_flags: u8,
    loader_flags: u32,
    checksum: u32,
}

fn parse_pe_section_info(data: &[u8]) -> Option<PeSectionInfo> {
    if data.get(..2)? != b"MZ" {
        return None;
    }
    let nt = read_u32_le(data, 0x3c)? as usize;
    if data.get(nt..nt.checked_add(4)?)? != b"PE\0\0" {
        return None;
    }
    let fh = nt.checked_add(4)?;
    let machine = read_u16_le(data, fh)?;
    let nsec = read_u16_le(data, fh.checked_add(2)?)? as usize;
    let opt_size = read_u16_le(data, fh.checked_add(16)?)? as usize;
    let characteristics = read_u16_le(data, fh.checked_add(18)?)?;
    let oh = fh.checked_add(20)?;
    let magic = read_u16_le(data, oh)?;
    let is_pe64 = match magic {
        0x10b => false,
        0x20b => true,
        _ => return None,
    };
    let size_of_code = read_u32_le(data, oh.checked_add(4)?)?;
    let entry_rva = read_u32_le(data, oh.checked_add(16)?)?;
    let image_base = if is_pe64 {
        read_u32_le(data, oh.checked_add(24)?)?
    } else {
        read_u32_le(data, oh.checked_add(28)?)?
    };
    let raw_section_alignment = read_u32_le(data, oh.checked_add(32)?)?;
    let section_alignment =
        if raw_section_alignment.is_power_of_two() && raw_section_alignment >= 0x1000 {
            raw_section_alignment
        } else {
            0x1000
        };
    let major_os = read_u16_le(data, oh.checked_add(40)?)?;
    let minor_os = read_u16_le(data, oh.checked_add(42)?)?;
    let major_subsys = read_u16_le(data, oh.checked_add(48)?)?;
    let minor_subsys = read_u16_le(data, oh.checked_add(50)?)?;
    let size_of_image = read_u32_le(data, oh.checked_add(56)?)?;
    let size_of_headers = read_u32_le(data, oh.checked_add(60)?)?;
    let checksum = read_u32_le(data, oh.checked_add(64)?)?;
    let subsystem = u32::from(read_u16_le(data, oh.checked_add(68)?)?);
    let dll_characteristics = read_u16_le(data, oh.checked_add(70)?)?;
    let (stack_reserve, stack_commit, dir_count_rel, dir_table_rel) = if is_pe64 {
        (0x10_0000, 0x1_0000, 108usize, 112usize)
    } else {
        (
            read_u32_le(data, oh.checked_add(72)?)?,
            read_u32_le(data, oh.checked_add(76)?)?,
            92usize,
            96usize,
        )
    };
    // Wine: server/mapping.c: LoaderFlags is non-zero iff the PE has a non-empty CLR
    // (IMAGE_DIRECTORY_ENTRY_COM_DESCRIPTOR = 14) data directory.
    let clr_rel = dir_table_rel.saturating_add(14usize.saturating_mul(8));
    let clr_present = opt_size >= clr_rel.saturating_add(8)
        && read_u32_le(data, oh.checked_add(dir_count_rel)?).unwrap_or(0) > 14
        && read_u32_le(data, oh.checked_add(clr_rel)?).unwrap_or(0) != 0
        && read_u32_le(data, oh.checked_add(clr_rel.saturating_add(4))?).unwrap_or(0) != 0;
    let loader_flags = u32::from(clr_present);
    let mut has_code = size_of_code != 0;
    let sec_start = oh.checked_add(opt_size)?;
    let mut sections = Vec::new();
    for i in 0..nsec {
        let Some(sh) = sec_start.checked_add(i.checked_mul(40)?) else {
            break;
        };
        if let Some(sc) = read_u32_le(data, sh.checked_add(36)?)
            && sc & 0x20 != 0
        {
            has_code = true;
        }
        if let (Some(vsize), Some(vaddr), Some(raw_size), Some(raw_off)) = (
            read_u32_le(data, sh.checked_add(8)?),
            read_u32_le(data, sh.checked_add(12)?),
            read_u32_le(data, sh.checked_add(16)?),
            read_u32_le(data, sh.checked_add(20)?),
        ) {
            sections.push((vaddr, vsize, raw_off, raw_size));
        }
    }
    // ImageDynamicallyRelocated (bit 2 = 0x04) when IMAGE_DLLCHARACTERISTICS_DYNAMIC_BASE (0x40).
    let image_flags = if dll_characteristics & 0x40 != 0 {
        0x04
    } else {
        0
    };
    Some(PeSectionInfo {
        entry_rva,
        image_base,
        section_alignment,
        size_of_image,
        size_of_headers,
        sections,
        file_size: data.len().min(u32::MAX as usize) as u32,
        stack_reserve,
        stack_commit,
        subsystem,
        minor_subsys,
        major_subsys,
        major_os,
        minor_os,
        characteristics,
        dll_characteristics,
        machine,
        contains_code: u8::from(has_code),
        image_flags,
        loader_flags,
        checksum,
    })
}

/// NtQuerySection helper backed by kernel32's FileMapping objects.
// Wine: dlls/ntdll/unix/virtual.c NtQuerySection, virtual_fill_image_information
pub(crate) fn nt_query_section(
    ctx: &mut Context,
    handle: HANDLE,
    info_class: u32,
    ptr: u32,
    len: u32,
    ret_len: u32,
) -> u32 {
    const STATUS_SUCCESS: u32 = 0;
    const STATUS_INVALID_INFO_CLASS: u32 = 0xc000_0003;
    const STATUS_INFO_LENGTH_MISMATCH: u32 = 0xc000_0004;
    const STATUS_ACCESS_VIOLATION: u32 = 0xc000_0005;
    const STATUS_INVALID_HANDLE: u32 = 0xc000_0008;
    const STATUS_SECTION_NOT_IMAGE: u32 = 0xc000_0049;

    match info_class {
        0 => {
            // SectionBasicInformation (16 bytes on 32-bit)
            if len < 16 {
                return STATUS_INFO_LENGTH_MISMATCH;
            }
            if ptr == 0 {
                return STATUS_ACCESS_VIOLATION;
            }
            let (attrs, size): (u32, u64) = {
                let k = lock();
                let Some(Object::FileMapping(m)) = k.objects.get(handle) else {
                    return STATUS_INVALID_HANDLE;
                };
                let attrs = if m.image {
                    0x0100_0000 // SEC_IMAGE
                } else if m.memory.is_some() {
                    0x0800_0000 // SEC_COMMIT
                } else {
                    0x0080_0000 // SEC_FILE
                };
                (attrs, m.size)
            };
            let mut buf = Vec::with_capacity(16);
            buf.extend_from_slice(&0u32.to_le_bytes());
            buf.extend_from_slice(&attrs.to_le_bytes());
            buf.extend_from_slice(&size.to_le_bytes());
            if !crate::guest::write_bytes(&mut ctx.memory, ptr, &buf) {
                return STATUS_ACCESS_VIOLATION;
            }
            write_return_length(ctx, ret_len, 16);
            STATUS_SUCCESS
        }
        1 => {
            // SectionImageInformation (48 bytes on 32-bit)
            if len < 48 {
                return STATUS_INFO_LENGTH_MISMATCH;
            }
            if ptr == 0 {
                return STATUS_ACCESS_VIOLATION;
            }
            let (image, pe_info) = {
                let k = lock();
                let Some(Object::FileMapping(m)) = k.objects.get(handle) else {
                    return STATUS_INVALID_HANDLE;
                };
                (m.image, m.pe_info.clone())
            };
            if !image {
                return STATUS_SECTION_NOT_IMAGE;
            }
            let Some(pe) = pe_info else {
                return STATUS_SECTION_NOT_IMAGE;
            };
            let transfer = pe.image_base.wrapping_add(pe.entry_rva);
            let mut buf = Vec::with_capacity(48);
            buf.extend_from_slice(&transfer.to_le_bytes());
            buf.extend_from_slice(&0u32.to_le_bytes()); // ZeroBits
            buf.extend_from_slice(&pe.stack_reserve.to_le_bytes());
            buf.extend_from_slice(&pe.stack_commit.to_le_bytes());
            buf.extend_from_slice(&pe.subsystem.to_le_bytes());
            buf.extend_from_slice(&pe.minor_subsys.to_le_bytes());
            buf.extend_from_slice(&pe.major_subsys.to_le_bytes());
            buf.extend_from_slice(&pe.major_os.to_le_bytes());
            buf.extend_from_slice(&pe.minor_os.to_le_bytes());
            buf.extend_from_slice(&pe.characteristics.to_le_bytes());
            buf.extend_from_slice(&pe.dll_characteristics.to_le_bytes());
            buf.extend_from_slice(&pe.machine.to_le_bytes());
            buf.push(pe.contains_code);
            buf.push(pe.image_flags);
            buf.extend_from_slice(&pe.loader_flags.to_le_bytes());
            buf.extend_from_slice(&pe.file_size.to_le_bytes());
            buf.extend_from_slice(&pe.checksum.to_le_bytes());
            if !crate::guest::write_bytes(&mut ctx.memory, ptr, &buf) {
                return STATUS_ACCESS_VIOLATION;
            }
            write_return_length(ctx, ret_len, 48);
            STATUS_SUCCESS
        }
        _ => STATUS_INVALID_INFO_CLASS,
    }
}

/// NtQuerySection's PSIZE_T: 8 bytes in a 64-bit program.
fn write_return_length(ctx: &mut Context, ret_len: u32, value: u64) {
    if ret_len == 0 {
        return;
    }
    let width = crate::guest::ptr_size(ctx) as usize;
    if let Some(bytes) = value.to_le_bytes().get(..width) {
        let _ = crate::guest::write_bytes(&mut ctx.memory, ret_len, bytes);
    }
}

/// NtMapViewOfSection helper backed by kernel32's FileMapping objects.
// Wine: dlls/ntdll/unix/virtual.c NtMapViewOfSection
#[allow(clippy::too_many_arguments)]
pub(crate) fn nt_map_view_of_section(
    ctx: &mut Context,
    section: HANDLE,
    process: HANDLE,
    base_addr_ptr: u32,
    zero_bits: u32,
    _commit_size: u32,
    offset_ptr: u32,
    view_size_ptr: u32,
    _inherit: u32,
    alloc_type: u32,
    protect: u32,
) -> u32 {
    const STATUS_SUCCESS: u32 = 0;
    const STATUS_IMAGE_NOT_AT_BASE: u32 = 0x4000_0003;
    const STATUS_ACCESS_VIOLATION: u32 = 0xc000_0005;
    const STATUS_INVALID_HANDLE: u32 = 0xc000_0008;
    const STATUS_NO_MEMORY: u32 = 0xc000_0017;
    const STATUS_CONFLICTING_ADDRESSES: u32 = 0xc000_0018;
    const STATUS_INVALID_PAGE_PROTECTION: u32 = 0xc000_0045;
    // testdata/sizes_order.wine.txt "NtMapViewOfSection at 0x1231000: 0xc0000220".
    const STATUS_MAPPED_ALIGNMENT: u32 = 0xc000_0220;
    const STATUS_INVALID_PARAMETER_4: u32 = 0xc000_00f2;
    const AT_ROUND_TO_PAGE: u32 = 0x4000_0000;
    const MEM_REPLACE_PLACEHOLDER: u32 = 0x4000;

    let proc_raw = process.to_raw();
    if proc_raw != 0xffff_ffff && proc_raw != 0x7fff_ffff && !super::selfproc::is_open(proc_raw) {
        return STATUS_INVALID_HANDLE;
    }
    if base_addr_ptr == 0 || view_size_ptr == 0 {
        return STATUS_ACCESS_VIOLATION;
    }
    if zero_bits > 21 {
        return STATUS_INVALID_PARAMETER_4;
    }
    // PVOID* and PSIZE_T: 8 bytes each in a 64-bit program.
    let width = crate::guest::ptr_size(ctx) as usize;
    let read = |at: u32| -> Option<u64> {
        let mut value = [0u8; 8];
        let bytes = crate::guest::bytes(&ctx.memory, at, width)?;
        for (d, b) in value.get_mut(..width)?.iter_mut().zip(bytes) {
            *d = *b;
        }
        Some(u64::from_le_bytes(value))
    };
    let (Some(base), Some(size)) = (read(base_addr_ptr), read(view_size_ptr)) else {
        return STATUS_ACCESS_VIOLATION;
    };
    // Nothing is mapped above 4 GB.
    let Ok(mut req_base) = u32::try_from(base) else {
        return STATUS_CONFLICTING_ADDRESSES;
    };
    // A view of 4 GB or more is longer than any mapping.
    let req_size = u32::try_from(size).unwrap_or(u32::MAX);
    if zero_bits != 0 && req_base != 0 && (req_base >> (32u32.saturating_sub(zero_bits))) != 0 {
        return STATUS_INVALID_PARAMETER_4;
    }
    let align_mask = if alloc_type & AT_ROUND_TO_PAGE != 0 {
        req_base &= !0xfff;
        0xfff
    } else if alloc_type & MEM_REPLACE_PLACEHOLDER != 0 {
        0xfff
    } else {
        0xffff
    };
    if req_base != 0 && (req_base & align_mask) != 0 {
        return STATUS_MAPPED_ALIGNMENT;
    }
    let offset = if offset_ptr != 0 {
        let Some(off_bytes) = crate::guest::bytes(&ctx.memory, offset_ptr, 8) else {
            return STATUS_ACCESS_VIOLATION;
        };
        u64::from_le_bytes(off_bytes.try_into().unwrap_or([0; 8]))
    } else {
        0
    };
    // Before the protection (testdata/sizes_last.wine.txt "NtMapViewOfSection at offset 0x100,
    // protection 0x77: c0000220").
    if offset & u64::from(align_mask) != 0 {
        return STATUS_MAPPED_ALIGNMENT;
    }
    let desired_access = match protect & 0xff {
        0x01 => 0,    // PAGE_NOACCESS
        0x02 => 0x04, // PAGE_READONLY -> FILE_MAP_READ
        0x04 => 0x02, // PAGE_READWRITE -> FILE_MAP_WRITE
        0x08 => 0x01, // PAGE_WRITECOPY -> FILE_MAP_COPY
        0x10 => 0x20, // PAGE_EXECUTE -> FILE_MAP_EXECUTE
        0x20 => 0x24, // PAGE_EXECUTE_READ
        0x40 => 0x22, // PAGE_EXECUTE_READWRITE
        0x80 => 0x21, // PAGE_EXECUTE_WRITECOPY
        _ => return STATUS_INVALID_PAGE_PROTECTION,
    };

    // testdata/sizes_plain.wine.txt "NtMapViewOfSection of 0x10000: 0xc000001f".
    if section_length(section).is_some_and(|length| view_too_long(length, offset, req_size)) {
        return 0xc000_001f; // STATUS_INVALID_VIEW_SIZE
    }

    let pe_info = {
        let k = lock();
        let Some(Object::FileMapping(m)) = k.objects.get(section) else {
            return STATUS_INVALID_HANDLE;
        };
        m.pe_info.clone()
    };

    let prev_err = crate::last_error::read_last_error(ctx);
    let (addr, mapped_len) = map_view(
        ctx,
        section,
        desired_access,
        offset,
        req_size,
        (req_base != 0).then_some(req_base),
    );
    let err = super::last_error();
    set_last_error(prev_err);
    if addr == 0 {
        return match err {
            6 => STATUS_INVALID_HANDLE,
            5 => 0xc000_0022, // STATUS_ACCESS_DENIED
            487 => STATUS_CONFLICTING_ADDRESSES,
            _ => STATUS_NO_MEMORY,
        };
    }

    let mut write = |at: u32, value: u32| {
        u64::from(value)
            .to_le_bytes()
            .get(..width)
            .is_some_and(|b| crate::guest::write_bytes(&mut ctx.memory, at, b))
    };
    if !write(base_addr_ptr, addr) || !write(view_size_ptr, mapped_len) {
        UnmapViewOfFile(ctx, addr);
        return STATUS_ACCESS_VIOLATION;
    }
    if let Some(pe) = pe_info
        && pe.dll_characteristics & 0x40 == 0
        && addr != pe.image_base
    {
        return STATUS_IMAGE_NOT_AT_BASE;
    }
    STATUS_SUCCESS
}

/// The CRT's _endthreadex in a DLL-loaded thread: the library isn't unloaded.
#[win32_derive::dllexport]
pub fn FreeLibraryAndExitThread(ctx: &mut Context, hLibModule: u32, dwExitCode: u32) {
    kernel32::exit_thread(ctx, dwExitCode)
}

#[cfg(test)]
mod tests {
    /// InterlockedPushEntrySList links the entry in front and counts depth and sequence up, as
    /// Wine's RtlInterlockedPushEntrySList (kernel32 tests/sync.c test_slist pushes then reads
    /// the depth).
    #[test]
    fn slist_push() {
        crate::test_util::in_own_process(concat!(module_path!(), "::slist_push"), || {
            let mut ctx = crate::test_util::context();
            let (head, a, b) = (0x2000, 0x2010, 0x2020);
            super::InitializeSListHead(&mut ctx, head);
            assert_eq!(super::InterlockedPushEntrySList(&mut ctx, head, a), 0);
            assert_eq!(super::InterlockedPushEntrySList(&mut ctx, head, b), a);
            assert_eq!(ctx.memory.read::<u32>(head), b);
            assert_eq!(ctx.memory.read::<u32>(b), a);
            assert_eq!(ctx.memory.read::<u32>(a), 0);
            assert_eq!(ctx.memory.read::<u16>(head + 4), 2, "depth");
            assert_eq!(ctx.memory.read::<u16>(head + 6), 2, "sequence");
        });
    }

    use super::*;
    use crate::test_util::{context, in_own_process};

    /// CreateFileMapping of the paging file: a name made again is the same memory (another
    /// handle, ERROR_ALREADY_EXISTS); the memory stays while a handle or a view holds it and is
    /// unmapped after the last; a size that doesn't fit in guest memory fails with
    /// ERROR_NOT_ENOUGH_MEMORY instead of panicking.
    #[test]
    fn shared_memory_named_and_freed() {
        in_own_process(
            concat!(module_path!(), "::shared_memory_named_and_freed"),
            || {
                let mut ctx = context();
                // Room above the first 64 KB, where mappings go (runtime LOWEST_AUTO).
                ctx.memory = runtime::Memory::leak_new(0x4_0000);
                ctx.memory.null_page = false;
                crate::kernel32::init_state(0, 0..0);
                {
                    let mut m = super::super::state::mappings();
                    m.set_limit(ctx.memory.bytes.len());
                    m.alloc("null page, test data".into(), 0x4000); // (a mapping isn't at 0)
                }
                let paging = HANDLE::from_raw(u32::MAX);
                let name = 0x2000;
                ctx.memory[name..][..4].copy_from_slice(b"map\0");
                let create = |ctx: &mut Context, size: u32| {
                    CreateFileMappingA(ctx, paging, 0, 4, 0, size, name)
                };

                let h1 = create(&mut ctx, 0x1000);
                assert!(!h1.is_null());
                assert_eq!(crate::kernel32::last_error(), 0);
                let h2 = create(&mut ctx, 0x1000);
                assert!(!h2.is_null());
                assert_ne!(h2, h1, "a handle of its own (issue 3590)");
                assert_eq!(crate::kernel32::last_error(), ERROR_ALREADY_EXISTS);

                let view = MapViewOfFile(&mut ctx, h1, 6, 0, 0, 0);
                assert_ne!(view, 0);
                ctx.memory.write::<u8>(view, 0x77);
                let view2 = MapViewOfFile(&mut ctx, h2, 6, 0, 0, 0);
                assert_eq!(ctx.memory.read::<u8>(view2), 0x77);
                assert!(UnmapViewOfFile(&mut ctx, view2));

                assert!(crate::kernel32::CloseHandle(&mut ctx, h1));
                assert!(crate::kernel32::CloseHandle(&mut ctx, h2));
                let mapped = |addr| super::super::state::mappings().find(addr).is_some();
                assert!(mapped(view), "a view still holds the memory");
                assert!(UnmapViewOfFile(&mut ctx, view));
                assert!(!mapped(view), "nothing holds the memory");

                // Issue 492: unmapping it again, or an address that is no view, fails
                // with ERROR_INVALID_ADDRESS (kernel32/tests/virtual.c 1150-1162) and leaves
                // other holds alone.
                let h4 = create(&mut ctx, 0x1000);
                let v4 = MapViewOfFile(&mut ctx, h4, 6, 0, 0, 0);
                assert!(UnmapViewOfFile(&mut ctx, v4));
                crate::kernel32::set_last_error(0xdeadbeef);
                assert!(!UnmapViewOfFile(&mut ctx, v4));
                assert_eq!(crate::kernel32::last_error(), 487);
                assert!(!UnmapViewOfFile(&mut ctx, 0xdeadbeef));
                assert_eq!(crate::kernel32::last_error(), 487);
                assert!(mapped(v4), "the handle still holds the memory");
                assert!(crate::kernel32::CloseHandle(&mut ctx, h4));
                assert!(!mapped(v4));

                // A name that belongs to an event: ERROR_INVALID_HANDLE, and the event keeps
                // its name.
                ctx.memory[name..][..4].copy_from_slice(b"evt\0");
                let ev = crate::kernel32::CreateEventA(
                    &mut ctx,
                    Ptr::new(0),
                    true,
                    false,
                    Ptr::new(name),
                );
                assert!(!ev.is_null());
                assert!(create(&mut ctx, 0x1000).is_null());
                assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_HANDLE);
                assert!(crate::kernel32::CloseHandle(&mut ctx, ev));
                ctx.memory[name..][..4].copy_from_slice(b"map\0");

                // The name went with the mapping: a new one.
                let h3 = create(&mut ctx, 0x1000);
                assert!(!h3.is_null());
                assert_eq!(crate::kernel32::last_error(), 0);
                assert!(crate::kernel32::CloseHandle(&mut ctx, h3));

                ctx.memory[name..][..4].copy_from_slice(b"big\0");
                assert!(create(&mut ctx, 0x7fff_0000).is_null());
                assert_eq!(crate::kernel32::last_error(), ERROR_NOT_ENOUGH_MEMORY);
            },
        );
    }
}

#[cfg(test)]
mod feature_tests {
    use super::*;

    /// The features follow the program's cpuid (Wine derives them from CPUID too):
    /// MMX and RDTSC always, SSE and SSE2 exactly when cpuid reports them, nothing past SSE2.
    /// Each feature follows its CPUID bit as Wine's get_cpuinfo maps them (dlls/ntdll/unix/
    /// system.c: edx 4 RDTSC, 6 PAE, 23 MMX, 24+25 FXSR+SSE, 26 SSE2; ecx 0 SSE3, 9 SSSE3, 13
    /// CMPXCHG16B, 19 SSE4.1, 20 SSE4.2, 27 XSAVE, 28 AVX); here also edx 8 for
    /// PF_COMPARE_EXCHANGE_DOUBLE (Wine: always TRUE, a documented divergence above). Each bit
    /// alone sets its feature and no other; no bits set none. Found by: mutation (the program's
    /// own cpuid has most bits clear, so a wrong arm went unnoticed).
    // provenance: wine-data dlls/ntdll/unix/system.c get_cpuinfo (LGPL-2.1-or-later)
    #[test]
    fn features_follow_their_cpuid_bits() {
        // (feature, ecx, edx)
        let cases: [(u32, u32, u32); 13] = [
            (2, 0, 1 << 8),
            (3, 0, 1 << 23),
            (6, 0, (1 << 24) | (1 << 25)),
            (8, 0, 1 << 4),
            (9, 0, 1 << 6),
            (10, 0, 1 << 26),
            (13, 1 << 0, 0),
            (14, 1 << 13, 0),
            (17, 1 << 27, 0),
            (36, 1 << 9, 0),
            (37, 1 << 19, 0),
            (38, 1 << 20, 0),
            (39, 1 << 28, 0),
        ];
        let fpu = 1; // edx bit 0: an FPU, so PF_FLOATING_POINT_EMULATED is FALSE
        for (feature, ecx, edx) in cases {
            for (other, _, _) in cases {
                assert_eq!(
                    feature_from_cpuid(ecx, edx | fpu, other),
                    other == feature,
                    "bits for {feature}, asked {other}"
                );
            }
            assert!(
                !feature_from_cpuid(0, fpu, feature),
                "{feature} with no bits"
            );
        }
        // SSE needs FXSR and SSE both.
        assert!(!feature_from_cpuid(0, fpu | (1 << 25), 6));
        assert!(!feature_from_cpuid(0, fpu | (1 << 24), 6));
        // No FPU bit: emulated; never the precision errata.
        assert!(feature_from_cpuid(0, 0, 1));
        assert!(!feature_from_cpuid(0, fpu, 1));
        assert!(!feature_from_cpuid(u32::MAX, u32::MAX, 0));
    }

    #[test]
    fn processor_features_match_cpuid() {
        let mut ctx = crate::test_util::context();
        ctx.cpu.regs.eax = 0x1234;
        let (_, edx) = cpuid_leaf1(&mut ctx);
        assert_eq!(ctx.cpu.regs.eax, 0x1234, "registers restored");
        assert!(IsProcessorFeaturePresent(&mut ctx, 3)); // MMX
        assert!(IsProcessorFeaturePresent(&mut ctx, 8)); // RDTSC
        assert!(!IsProcessorFeaturePresent(&mut ctx, 1)); // an FPU
        let sse = edx & (1 << 25) != 0;
        assert_eq!(IsProcessorFeaturePresent(&mut ctx, 6), sse);
        assert_eq!(
            IsProcessorFeaturePresent(&mut ctx, 10),
            edx & (1 << 26) != 0
        );
        assert_eq!(sse, cfg!(feature = "x64"));
        assert!(!IsProcessorFeaturePresent(&mut ctx, 13)); // SSE3
        assert!(!IsProcessorFeaturePresent(&mut ctx, 23)); // PF_FASTFAIL_AVAILABLE
    }
}

#[cfg(test)]
mod temp_tests {
    use super::*;
    use crate::test_util::in_own_process;

    fn put_a(ctx: &mut Context, at: u32, s: &str) -> u32 {
        let mut z = s.as_bytes().to_vec();
        z.push(0);
        assert!(crate::guest::write_bytes(&mut ctx.memory, at, &z));
        at
    }

    fn put_w(ctx: &mut Context, at: u32, s: &str) -> Ptr<u16> {
        let z: Vec<u8> = s
            .encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(u16::to_le_bytes)
            .collect();
        assert!(crate::guest::write_bytes(&mut ctx.memory, at, &z));
        Ptr::new(at)
    }

    // provenance: wine-data dlls/kernel32/tests/path.c test_GetTempFileNameA section (lines 355-386) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
    /// Wine's GetTempFileName contract (dlls/kernelbase/file.c; checks from Wine's
    /// dlls/kernel32/tests/path.c test_GetTempFileNameA and test_GetTempPathW): GetTempPath's
    /// directory exists; a nonzero unique only names "<dir>\<3 prefix chars><HEX>.tmp" and
    /// creates nothing; 0 creates a new file and returns its number; a missing directory is
    /// ERROR_DIRECTORY; a NULL path or buffer is ERROR_INVALID_PARAMETER.
    #[test]
    fn temp_file_names() {
        in_own_process(concat!(module_path!(), "::temp_file_names"), || {
            let root = std::env::temp_dir().join(format!("winapi-temp-{}", std::process::id()));
            std::fs::create_dir_all(&root).unwrap();
            std::env::set_current_dir(&root).unwrap();
            let mut ctx = crate::test_util::context();
            kernel32::init_state(0, 0..0);
            assert_eq!(GetTempPathA(&mut ctx, 260, 0x1000), 8);
            assert_eq!(ctx.memory.read_str(0x1000), "C:\\TEMP\\");
            assert!(root.join("TEMP").is_dir(), "GetTempPath's directory exists");

            let dir = put_a(&mut ctx, 0x2000, "C:\\TEMP");
            let pre = put_a(&mut ctx, 0x2100, "wineprefix");
            assert_eq!(
                GetTempFileNameA(&mut ctx, dir, pre, 0x1_abcd, 0x3000),
                0xabcd
            );
            assert_eq!(ctx.memory.read_str(0x3000), "C:\\TEMP\\winABCD.tmp");
            assert!(
                !root.join("TEMP").join("winABCD.tmp").exists(),
                "only named"
            );
            // ... so deleting it fails with ERROR_FILE_NOT_FOUND (path.c checks this).
            set_last_error(0xdead_beef);
            assert!(!kernel32::DeleteFileA(&mut ctx, Ptr::new(0x3000)));
            assert_eq!(kernel32::last_error(), 2);

            let n = GetTempFileNameA(&mut ctx, dir, 0, 0, 0x3000);
            assert!(n != 0 && n <= 0xffff);
            let name = ctx.memory.read_str(0x3000).to_string();
            assert_eq!(name, format!("C:\\TEMP\\{n:X}.tmp"));
            assert!(
                root.join("TEMP").join(format!("{n:X}.tmp")).is_file(),
                "created"
            );
            let m = GetTempFileNameA(&mut ctx, dir, 0, 0, 0x3000);
            assert!(m != 0 && m != n, "a second call makes another file");

            let wdir = put_w(&mut ctx, 0x4000, "C:\\TEMP\\");
            let wpre = put_w(&mut ctx, 0x4100, "ab");
            let k = GetTempFileNameW(
                &mut ctx,
                Ptr::new(wdir.addr),
                Ptr::new(wpre.addr),
                0,
                Ptr::new(0x5000),
            );
            assert!(k != 0);
            let wname = ctx.memory.read_wstr(0x5000).to_string_lossy();
            assert_eq!(wname, format!("C:\\TEMP\\ab{k:X}.tmp"));
            assert!(root.join("TEMP").join(format!("ab{k:X}.tmp")).is_file());

            let missing = put_a(&mut ctx, 0x2200, "C:\\no-such-dir");
            set_last_error(0xdead_beef);
            assert_eq!(GetTempFileNameA(&mut ctx, missing, pre, 0, 0x3000), 0);
            assert_eq!(kernel32::last_error(), ERROR_DIRECTORY);
            set_last_error(0xdead_beef);
            assert_eq!(GetTempFileNameA(&mut ctx, 0, pre, 0, 0x3000), 0);
            assert_eq!(kernel32::last_error(), ERROR_INVALID_PARAMETER);
            assert_eq!(GetTempFileNameW(&mut ctx, wdir, wpre, 0, Ptr::new(0)), 0);
            assert_eq!(kernel32::last_error(), ERROR_INVALID_PARAMETER);
            let _ = std::fs::remove_dir_all(&root);
        });
    }

    /// H146: `MapViewOfFile` on a paging-file shared mapping must call `shared_hold` before
    /// dropping `kernel32::STATE` so a concurrent `CloseHandle` cannot drop the shared mapping's
    /// last hold between lookup and pinning.
    #[test]
    fn h146_map_view_shared_hold_survives_concurrent_close() {
        crate::test_util::in_own_process_with_env(
            concat!(
                module_path!(),
                "::h146_map_view_shared_hold_survives_concurrent_close"
            ),
            &[
                ("THESEUS_THREADS", "parallel"),
                ("THESEUS_STRICT_LOCKS", "1"),
            ],
            || {
                use std::sync::{Arc, Barrier};

                let mut ctx = crate::test_util::context_with(0x40_0000);
                kernel32::init_state(0, 0..0);
                {
                    let mut m = kernel32::mappings();
                    m.set_limit(0x40_0000);
                    m.reserve(runtime::Mapping {
                        desc: "test low".into(),
                        addr: 0,
                        size: 0x10_0000,
                        section: false,
                    });
                }

                // H188: one deterministic round where MapViewOfFile maps before the closing
                // thread starts CloseHandle, guaranteeing the SHARED hold survives close even if
                // the closer wins every concurrent race below.
                let mut mapped = 0u32;
                {
                    let h = CreateFileMappingA(
                        &mut ctx,
                        crate::HANDLE::from_raw(u32::MAX), // INVALID_HANDLE_VALUE
                        0,
                        0x04, // PAGE_READWRITE
                        0,
                        0x1000,
                        0,
                    );
                    assert!(!h.is_null());
                    let view = MapViewOfFile(&mut ctx, h, 0x04 | 0x02, 0, 0, 0);
                    assert_ne!(view, 0, "H188: deterministic MapViewOfFile must succeed");
                    let closer = std::thread::spawn(move || {
                        let mut c2 = crate::test_util::context_with(0x1000);
                        assert!(kernel32::CloseHandle(&mut c2, h));
                    });
                    closer.join().unwrap();
                    let held = shared().iter().any(|e| holds(e, view) && e.2 >= 1);
                    assert!(
                        held,
                        "H146: mapped shared view {view:#x} lost its SHARED hold after CloseHandle"
                    );
                    assert!(UnmapViewOfFile(&mut ctx, view));
                    mapped += 1;
                }

                for _ in 0..200 {
                    let h = CreateFileMappingA(
                        &mut ctx,
                        crate::HANDLE::from_raw(u32::MAX), // INVALID_HANDLE_VALUE
                        0,
                        0x04, // PAGE_READWRITE
                        0,
                        0x1000,
                        0,
                    );
                    assert!(!h.is_null());

                    let barrier = Arc::new(Barrier::new(2));
                    let b2 = barrier.clone();
                    let closer = std::thread::spawn(move || {
                        let mut c2 = crate::test_util::context_with(0x1000);
                        b2.wait();
                        assert!(kernel32::CloseHandle(&mut c2, h));
                    });

                    barrier.wait();
                    let view = MapViewOfFile(&mut ctx, h, 0x04 | 0x02, 0, 0, 0);
                    closer.join().unwrap();

                    if view != 0 {
                        mapped += 1;
                        let held = shared().iter().any(|e| holds(e, view) && e.2 >= 1);
                        assert!(
                            held,
                            "H146: mapped shared view {view:#x} lost its SHARED hold during concurrent CloseHandle"
                        );
                        assert!(UnmapViewOfFile(&mut ctx, view));
                    }
                }
                assert!(
                    mapped > 0,
                    "H164: expected at least one MapViewOfFile to succeed across 200 concurrent CloseHandle iterations"
                );
            },
        );
    }
}
