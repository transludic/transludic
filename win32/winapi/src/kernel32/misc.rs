// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use runtime::Context;

use crate::{Ptr, kernel32};

/// The thread's last error is its TEB's LastErrorValue, as on Windows: code may read and write
/// it there directly (Wine's own headers inline GetLastError/SetLastError that way). Builtins
/// set it through set_last_error (no Context at hand), which keeps it here; the dllexport
/// wrapper's end (ucsnap) copies it to the TEB (flush_last_error).
// Wine: dlls/ntdll/error.c RtlGetLastWin32Error / RtlSetLastWin32Error (NtCurrentTeb()->LastErrorValue)
// Lock-free in parallel mode (nolock, issue 2011): this thread's TEB and thread-locals.
#[win32_derive::dllexport(nolock)]
pub fn GetLastError(ctx: &mut Context) -> u32 {
    crate::last_error::read_last_error(ctx)
}

// The slot itself is in the core (last_error.rs), below every DLL that sets it; these are its
// old paths.
pub(crate) use crate::last_error::restore_last_error;
pub use crate::last_error::{flush_last_error, last_error, set_last_error};

/// The Windows error code for a host I/O error.
pub fn io_error_code(err: &std::io::Error) -> u32 {
    use std::io::ErrorKind::*;
    if let Some(refused) = err
        .get_ref()
        .and_then(|e| e.downcast_ref::<super::share::Refused>())
    {
        return refused.0;
    }
    match err.kind() {
        NotFound => 2,            // ERROR_FILE_NOT_FOUND
        PermissionDenied => 5,    // ERROR_ACCESS_DENIED
        AlreadyExists => 183,     // ERROR_ALREADY_EXISTS
        DirectoryNotEmpty => 145, // ERROR_DIR_NOT_EMPTY
        _ => 31,                  // ERROR_GEN_FAILURE
    }
}

// Wine: dlls/ntdll/error.c RtlSetLastWin32Error
// Lock-free in parallel mode (nolock, issue 2011): this thread's TEB and thread-locals.
#[win32_derive::dllexport(nolock)]
pub fn SetLastError(ctx: &mut Context, dwErrCode: u32) {
    set_last_error(dwErrCode);
    flush_last_error(ctx);
}

// Wine: dlls/kernel32/computername.c GetComputerNameA: a buffer smaller than the name and its
// NUL fails with ERROR_BUFFER_OVERFLOW and *nSize = the size needed (with the NUL), as Microsoft
// documents; an unreadable nSize faults, which Wine turns into ERROR_INVALID_PARAMETER.
#[win32_derive::dllexport]
pub fn GetComputerNameA(ctx: &mut Context, lpBuffer: Ptr<u8>, nSize: Ptr<u32>) -> bool {
    const ERROR_INVALID_PARAMETER: u32 = 87;
    const ERROR_BUFFER_OVERFLOW: u32 = 111;
    let name = super::COMPUTER_NAME.as_bytes();
    // The size the name needs with its NUL (a constant: no arithmetic on guest values).
    let needed = b"THESEUS\0".len() as u32;
    let Some(size) = nSize.read(&ctx.memory) else {
        set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    if size < needed {
        nSize.write(&mut ctx.memory, needed);
        set_last_error(ERROR_BUFFER_OVERFLOW);
        return false;
    }
    // Wine: dlls/kernel32/computername.c GetComputerNameA stores the string (a bad pointer faults: guest::bad_pointer).
    if !crate::guest::write_cstr(&mut ctx.memory, lpBuffer.addr, name) {
        crate::guest::bad_pointer("GetComputerNameA", lpBuffer.addr);
        return false;
    }
    nSize.write(&mut ctx.memory, name.len() as u32);
    true
}

// Wine: dlls/kernelbase/process.c SetEnvironmentVariableA (the name and value converted from
// the ANSI code page)
#[win32_derive::dllexport]
pub fn SetEnvironmentVariableA(ctx: &mut Context, lpName: Ptr<u8>, lpValue: Ptr<u8>) -> bool {
    if lpName.addr == 0 {
        // As SetEnvironmentVariableW's (environ.c 313-316); waits for probe null_strings.c.
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    let name = ctx.memory.read_str(lpName.addr).to_string();
    // ANSI bytes decoded as the code page (issue 1129; GetEnvironmentVariableA encodes back).
    let value =
        (lpValue.addr != 0).then(|| super::env::from_ansi(ctx.memory.read_cstr(lpValue.addr)));
    super::env_set(&name, value);
    true
}

/// TerminateThread: the calling thread exits here. Another one ends at once as the others see it
/// (signalled with the code, its mutexes abandoned) and stops for good where it next resumes
/// (thread.rs terminate_other). An ended thread: TRUE, and the code replaced, as Wine's server
/// does. Halo stops its helper threads this way on the way out.
// provenance: wine-informed server/thread.c DECL_HANDLER(terminate_thread)
#[win32_derive::dllexport]
pub fn TerminateThread(ctx: &mut Context, hThread: crate::HANDLE, dwExitCode: u32) -> bool {
    let hThread = super::thread::real_thread_handle(ctx, hThread);
    if hThread.to_raw() == ctx.thread_handle {
        crate::kernel32::exit_thread(ctx, dwExitCode);
    }
    let mut k = crate::kernel32::lock();
    let key = super::thread::thread_key(&k, ctx, hThread);
    let (tid, ended) = match k.objects.object_mut(key) {
        Some(crate::kernel32::Object::Thread(t)) => {
            let ended = t.exit_code.is_some();
            if ended {
                t.exit_code = Some(dwExitCode);
            }
            (t.id, ended)
        }
        _ => {
            crate::kernel32::set_last_error(6); // ERROR_INVALID_HANDLE
            return false;
        }
    };
    drop(k);
    if ended {
        return true;
    }
    if tid == ctx.thread_id {
        // Its own thread through another handle (DuplicateHandle).
        crate::kernel32::exit_thread(ctx, dwExitCode);
    }
    if tid == 1 {
        // The first thread's end is the process's here (exit_thread).
        log::warn!(
            "TerminateThread(first thread, {dwExitCode}) from thread {}",
            ctx.thread_id
        );
        crate::faked::faked!(
            "kernel32",
            "TerminateThread of the first thread from another: TRUE, but it keeps running (its end would end the process here)"
        );
        return true;
    }
    super::thread::terminate_other(key, tid, dwExitCode);
    true
}

#[win32_derive::dllexport]
pub fn ExitThread(ctx: &mut Context, dwExitCode: u32) {
    crate::kernel32::exit_thread(ctx, dwExitCode);
}

#[repr(C)]
#[derive(Debug, Default, zerocopy::IntoBytes, zerocopy::Immutable)]
pub struct STARTUPINFOA {
    cb: u32,
    lpReserved: u32,
    lpDesktop: u32,
    lpTitle: u32,
    dwX: u32,
    dwY: u32,
    dwXSize: u32,
    dwYSize: u32,
    dwXCountChars: u32,
    dwYCountChars: u32,
    dwFillAttribute: u32,
    dwFlags: u32,
    wShowWindow: u16,
    cbReserved2: u16,
    lpReserved2: u32,
    hStdInput: u32,
    hStdOutput: u32,
    hStdError: u32,
}

#[win32_derive::dllexport]
pub fn GetStartupInfoA(ctx: &mut Context, lpStartupInfo: Ptr<STARTUPINFOA>) {
    // The caller's cb is an output here, not a size to check: MSVC 7.1's CRT passes its
    // STARTUPINFOA with cb uninitialized, and Windows fills the whole structure regardless.
    // The fields are the parent's CreateProcess STARTUPINFO's (startinfo.rs).
    // Wine: dlls/kernel32/kernel_main.c copy_startup_info, stored as dlls/kernelbase/process.c
    // GetStartupInfoW stores *info (a bad pointer faults: guest::bad_pointer; the function
    // returns nothing).
    if !super::startinfo::store_startup_info(ctx, lpStartupInfo.addr, false) {
        crate::guest::bad_pointer("GetStartupInfoA", lpStartupInfo.addr);
    }
}

#[win32_derive::dllexport]
pub fn GetVersion(ctx: &mut Context) -> u32 {
    // Wine: dlls/kernelbase/version.c GetVersion: built from GetVersionExW's answer, so the
    // two agree (osversion.rs; issue 0441: this answered Win95 while GetVersionEx said NT 6.0).
    let pe = super::osversion::pe_os_version(ctx);
    super::osversion::get_version_number(&super::osversion::reported(pe))
}

#[repr(C)]
#[derive(Debug, Default, zerocopy::IntoBytes, zerocopy::Immutable)]
pub struct OSVERSIONINFO {
    dwOSVersionInfoSize: u32,
    dwMajorVersion: u32,
    dwMinorVersion: u32,
    dwBuildNumber: u32,
    dwPlatformId: u32,
    //szCSDVersion: [u8; 128],
}

#[win32_derive::dllexport]
pub fn GetVersionExA(ctx: &mut Context, lpVersionInformation: Ptr<OSVERSIONINFO>) -> bool {
    // Wine: dlls/kernelbase/version.c GetVersionExA reads dwOSVersionInfoSize and stores the
    // structure (a bad pointer faults: guest::bad_pointer).
    let Some(size) = Ptr::<u32>::new(lpVersionInformation.addr).read(&ctx.memory) else {
        crate::guest::bad_pointer("GetVersionExA", lpVersionInformation.addr);
        return false;
    };
    // Wine: sizeof(OSVERSIONINFOA) (148) or sizeof(OSVERSIONINFOEXA) (156) only, else
    // ERROR_INSUFFICIENT_BUFFER.
    if size != 148 && size != 156 {
        super::set_last_error(122); // ERROR_INSUFFICIENT_BUFFER
        return false;
    }

    // Wine stores the fields after dwOSVersionInfoSize (it is left as the program set it):
    // GetVersionExW's (osversion.rs), szCSDVersion converted to the ANSI code page.
    let pe = super::osversion::pe_os_version(ctx);
    let out = super::osversion::info_bytes(&super::osversion::reported(pe), false, size == 156);
    let at = lpVersionInformation.addr.wrapping_add(4);
    if !crate::guest::write_bytes(&mut ctx.memory, at, &out) {
        crate::guest::bad_pointer("GetVersionExA", lpVersionInformation.addr);
        return false;
    }
    true
}

/// The top-level exception filter SetUnhandledExceptionFilter installed (0: none).
pub static TOP_FILTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// UnhandledExceptionFilter. Wine: dlls/kernelbase/debug.c UnhandledExceptionFilter, for a
/// process without a debugger (no debug port, never BeingDebugged here): CONTROL_C_EXIT ends
/// the process; otherwise the top-level filter runs unless the record has
/// EXCEPTION_NESTED_CALL, and its answer stands unless it is EXCEPTION_CONTINUE_SEARCH. Then,
/// with SEM_NOGPFAULTERRORBOX set (as winetest sets it), the answer is
/// EXCEPTION_EXECUTE_HANDLER (EXCEPTION_CONTINUE_SEARCH for a nested call). Without it Wine
/// starts the AeDebug debugger (winedbg in a default prefix), which reports the crash. There is
/// no debugger here: the answer is EXCEPTION_CONTINUE_SEARCH, so the exception reaches seh.rs's
/// unhandled-exception report instead of a CRT filter's silent _exit (a "differs" fake).
/// (Wine's first step, making a write-faulted resource page writable (check_resource_write),
/// has no counterpart: guest memory has no page protection.)
#[win32_derive::dllexport]
pub fn UnhandledExceptionFilter(ctx: &mut Context, ExceptionInfo: Ptr<()>) -> i32 {
    const EXCEPTION_CONTINUE_SEARCH: i32 = 0;
    const EXCEPTION_EXECUTE_HANDLER: i32 = 1;
    const EXCEPTION_NESTED_CALL: u32 = 0x10;
    const CONTROL_C_EXIT: u32 = 0xc000_013a;
    let rec = Ptr::<u32>::new(ExceptionInfo.addr).read(&ctx.memory);
    let code = rec.and_then(|r| Ptr::<u32>::new(r).read(&ctx.memory));
    let flags = rec.and_then(|r| Ptr::<u32>::new(r.wrapping_add(4)).read(&ctx.memory));
    let (Some(code), Some(flags)) = (code, flags) else {
        crate::guest::bad_pointer("UnhandledExceptionFilter", ExceptionInfo.addr);
        return EXCEPTION_CONTINUE_SEARCH;
    };
    if code == CONTROL_C_EXIT {
        let me = super::GetCurrentProcess(ctx);
        super::TerminateProcess(ctx, me, 1);
    }
    let nested = flags & EXCEPTION_NESTED_CALL != 0;
    let filter = TOP_FILTER.load(std::sync::atomic::Ordering::Acquire);
    if filter != 0 && !nested {
        let f = ctx.indirect32(filter);
        let ret = ctx.call_guest(f, &[ExceptionInfo.addr]) as i32;
        if ret != EXCEPTION_CONTINUE_SEARCH {
            return ret;
        }
    }
    const SEM_NOGPFAULTERRORBOX: u32 = 0x2;
    let mode = super::ERROR_MODE.load(std::sync::atomic::Ordering::Relaxed);
    if mode & SEM_NOGPFAULTERRORBOX == 0 {
        log::warn!("UnhandledExceptionFilter: code {code:#x}: no debugger; continuing the search");
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "UnhandledExceptionFilter: no AeDebug debugger: EXCEPTION_CONTINUE_SEARCH (the crash is reported)"
        );
        return EXCEPTION_CONTINUE_SEARCH;
    }
    if nested {
        EXCEPTION_CONTINUE_SEARCH
    } else {
        EXCEPTION_EXECUTE_HANDLER
    }
}

/// Windows' allocation granularity: VirtualAlloc hands out whole 64 KiB units. Allocators rely
/// on it: Unreal's FMallocWindows finds a block's pool from its address >> 16, so two
/// allocations sharing a 64 KiB unit corrupt each other.
const GRANULARITY: u32 = 0x1_0000;

/// A free, GRANULARITY-aligned range of `size` bytes (rounded up to whole units), from 64 KiB
/// up as on Windows.
/// The lowest GRANULARITY-aligned address with `size` free bytes after it, if there is one
/// below 4 GB (computed in 64 bits: a mapping ending at the top doesn't wrap, issue 1128).
fn find_aligned(mappings: &runtime::Mappings, size: u64) -> Option<u32> {
    let g = u64::from(GRANULARITY);
    let up = |a: u64| a.div_ceil(g).saturating_mul(g);
    let mut start = g;
    for m in mappings.vec() {
        let addr = u64::from(m.addr);
        if addr >= start && addr.saturating_sub(start) >= size {
            break;
        }
        start = start.max(up(addr.saturating_add(u64::from(m.size))));
    }
    u32::try_from(start)
        .ok()
        .filter(|&s| u64::from(s).saturating_add(size) <= 1 << 32)
}

// Wine: dlls/kernelbase/memory.c VirtualAlloc (NtAllocateVirtualMemory: a reservation at an
// address starts at the 64 KiB boundary below it)
#[win32_derive::dllexport(nolock)]
pub fn VirtualAlloc(
    ctx: &mut Context,
    lpAddress: Ptr<()>,
    #[size_t] dwSize: u32,
    _flAllocationType: u32, /* VIRTUAL_ALLOCATION_TYPE */
    flProtect: u32,         /* PAGE_PROTECTION_FLAGS */
) -> u32 {
    // A 64-bit program's size past 4 GB (testdata/huge_sizes.w64.wine.txt "VirtualAlloc
    // reserve huge: 0, last error 87", "commit", "max").
    let size = crate::whole_size(ctx, 1, dwSize);
    if ctx.cpu.long_mode() && dwSize == u32::MAX {
        let error = refused_alloc_error(lpAddress.addr, _flAllocationType, flProtect, size);
        kernel32::set_last_error(error);
        return 0;
    }
    virtual_alloc_ex(ctx, lpAddress, dwSize, _flAllocationType, flProtect, false)
}

/// A protection VirtualAlloc refuses at `addr`: one base protection, no write-copy
/// (virtual.c test_VirtualAlloc_protection, 3773-3774); a commit inside a mapped view (not
/// VirtualAlloc's memory) may ask for write-copy (virtual.c 4371-4378).
// Wine: dlls/ntdll/unix/virtual.c allocate_virtual_memory (a new reservation refuses
// VPROT_WRITECOPY) and set_protection (a commit refuses it only in a valloc view).
fn alloc_protection(addr: u32, ty: u32, prot: u32) -> (bool, bool) {
    let commit_in_view = addr != 0
        && ty & super::vprot::MEM_RESERVE == 0
        && super::vprot::query(addr).is_none()
        && kernel32::mappings().find(addr).is_some();
    let valid = if commit_in_view {
        super::vprot::valid_mapped_protection(prot)
    } else {
        super::vprot::valid_protection(prot)
    };
    (valid, commit_in_view)
}

/// The error of an allocation of 4 GB or more: a bad protection and a type that neither reserves
/// nor commits are ERROR_INVALID_PARAMETER (testdata/sizes_order.w64.wine.txt "VirtualAlloc big,
/// protection 0: 0, last error 87"; sizes_last.w64.wine.txt "VirtualAlloc of 0x100000010, type
/// 0x0: 0, last error 57"), and so is a range past the user address space, before a taken address
/// ("0x7ffffffe0000, commit in a reservation: 0, last error 57", "0x100000010": 1e7); else the
/// size answers.
pub(super) fn refused_alloc_error(addr: u32, ty: u32, prot: u32, size: u64) -> u32 {
    /// MEM_COMMIT, MEM_RESERVE, MEM_RESET, MEM_RESET_UNDO.
    const TYPES: u32 = 0x1000 | 0x2000 | 0x8_0000 | 0x100_0000;
    /// The end of a 64-bit program's addresses (GetSystemInfo's last one is 0x7ffffffeffff).
    const USER_END: u64 = 0x7fff_ffff_0000;
    if !alloc_protection(addr, ty, prot).0 || ty & TYPES == 0 {
        return 87; // ERROR_INVALID_PARAMETER
    }
    if addr != 0 && u64::from(addr).saturating_add(size) > USER_END {
        return 87;
    }
    let taken = addr != 0 && kernel32::mappings().find(addr).is_some();
    if taken {
        return 487; // ERROR_INVALID_ADDRESS
    }
    super::system::refused_size_error(size)
}

/// VirtualAlloc; with `new_only`, an address inside a mapping is ERROR_INVALID_ADDRESS instead
/// of a commit there, decided under the same lock as the reservation (ntdll's
/// NtAllocateVirtualMemory with MEM_RESERVE at an address, STATUS_CONFLICTING_ADDRESSES:
/// xproc.rs, whose requests from a parent run on a host thread beside the guest's).
// Wine: dlls/ntdll/unix/virtual.c allocate_virtual_memory (map_view at a taken address)
pub(crate) fn virtual_alloc_ex(
    ctx: &mut Context,
    lpAddress: Ptr<()>,
    dwSize: u32,
    _flAllocationType: u32,
    flProtect: u32,
    new_only: bool,
) -> u32 {
    // trace, not debug: allocators call this per allocation (StarCraft's Storm), and a debug line
    // is a console call on the web (a third of the demo's busy main thread in a mission).
    log::trace!(
        "VirtualAlloc({:#x}, {dwSize:#x}, type {_flAllocationType:#x}, protect {flProtect:#x})",
        lpAddress.addr
    );
    // A new allocation of 0 bytes: NULL with ERROR_INVALID_PARAMETER (kernel32 tests
    // virtual.c 369-373). (At an address, a 0-byte commit of what is there keeps succeeding.)
    if lpAddress.addr == 0 && dwSize == 0 {
        kernel32::set_last_error(87);
        return 0;
    }
    let (valid, commit_in_view) = alloc_protection(lpAddress.addr, _flAllocationType, flProtect);
    if !valid {
        kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    // A commit inside a view of a file: its pages are the file's, already committed
    // (STATUS_ALREADY_COMMITTED), ERROR_ACCESS_DENIED whatever the protection (kernel32 tests
    // virtual.c 3879-3881, 4402-4404). Wine: dlls/ntdll/unix/virtual.c allocate_virtual_memory
    // (a SEC_FILE view).
    if commit_in_view
        && _flAllocationType & super::vprot::MEM_COMMIT != 0
        && super::vista::file_view(lpAddress.addr)
    {
        kernel32::set_last_error(5); // ERROR_ACCESS_DENIED
        return 0;
    }
    // A commit inside an anonymous (paging-file) mapped view must use a protection compatible
    // with the view's mapped protection and updates the committed pages' protection.
    if commit_in_view
        && _flAllocationType & super::vprot::MEM_COMMIT != 0
        && super::vista::view_of(lpAddress.addr).is_some()
        && let Err(e) =
            super::system::commit_shared_view(&ctx.memory, lpAddress.addr, dwSize, flProtect)
    {
        kernel32::set_last_error(e);
        return 0;
    }
    let addr = if lpAddress.addr != 0 {
        // One lock from the check to the reservation: another thread's allocation can't land
        // between them.
        let mut k = kernel32::mappings();
        let inside = k.find(lpAddress.addr).is_some();
        if inside && new_only {
            drop(k);
            kernel32::set_last_error(487); // ERROR_INVALID_ADDRESS
            return 0;
        }
        // A commit inside a reservation must stay inside it (vprot::commit), checked before
        // anything is allocated.
        if inside && _flAllocationType & super::vprot::MEM_COMMIT != 0 {
            if let Err(e) = super::vprot::commit(lpAddress.addr, dwSize, flProtect) {
                drop(k);
                kernel32::set_last_error(e);
                return 0;
            }
        }
        let addr = virtual_alloc_at(&mut ctx.memory, &mut k, lpAddress.addr, dwSize);
        if !inside && addr != 0 {
            // A new reservation from the 64 KiB boundary through the last page asked for.
            let end = u64::from(lpAddress.addr)
                .saturating_add(u64::from(dwSize.max(1)))
                .saturating_add(0xfff)
                & !0xfff;
            let size = u32::try_from(end.saturating_sub(u64::from(addr))).unwrap_or(u32::MAX);
            super::vprot::reserved(addr, size, _flAllocationType, flProtect);
        }
        drop(k);
        addr
    } else {
        let mut k = kernel32::mappings();
        let addr = virtual_alloc(&mut ctx.memory, &mut k, dwSize);
        if addr != 0 {
            // The allocation is its pages; the rest of the 64 KiB unit isn't part of it.
            super::vprot::reserved(addr, dwSize, _flAllocationType, flProtect);
        }
        drop(k);
        addr
    };
    // Executable memory: code made at run time, which the interpreter may run.
    let (at, len) = protected_range(lpAddress.addr, dwSize, addr);
    crate::interp::note_protection(at, len, flProtect);
    addr
}

/// The range VirtualAlloc's protection covers: from the address returned (`got`) to the end of
/// what was asked for (`requested`, `size`). A new reservation at an unaligned address starts at
/// the 64 KiB boundary below it, so it is longer than `size`: registering only `size` bytes
/// from there left the tail (the code at the address asked for) unregistered for the
/// interpreter. (0, 0) if it failed.
fn protected_range(requested: u32, size: u32, got: u32) -> (u32, u32) {
    if got == 0 {
        return (0, 0);
    }
    let from = if requested != 0 && requested >= got {
        requested
    } else {
        got
    };
    // At most to 4 GB; got <= from, so the length never underflows.
    let end = u64::from(from).saturating_add(u64::from(size)).min(1 << 32);
    let len = end.saturating_sub(u64::from(got));
    (got, u32::try_from(len).unwrap_or(u32::MAX))
}

/// VirtualAlloc at `addr`: inside an earlier reservation, committing (or re-protecting) part of
/// it, which always succeeds (all our memory is committed); elsewhere a new reservation exactly
/// there (Halo reserves its game state at 0x4BAD0000), or NULL (ERROR_INVALID_ADDRESS) if that
/// range is taken or outside the guest memory. Before, any address was accepted without being
/// reserved, so nothing kept a later allocation out of it (and on wasm an address past the
/// guest memory would have reached the host's own memory).
fn virtual_alloc_at(
    mem: &mut runtime::Memory,
    k: &mut runtime::Mappings,
    addr: u32,
    dwSize: u32,
) -> u32 {
    if k.find(addr).is_some() {
        return addr;
    }
    // A reservation starts at a GRANULARITY boundary and covers whole pages.
    let base = addr & !(GRANULARITY - 1);
    let end = (addr as u64 + dwSize.max(1) as u64 + 0xfff) & !0xfff;
    let size = (end - base as u64).min(u32::MAX as u64) as u32;
    let clean_from = k.never_mapped_from();
    if !k.reserve_at("VirtualAlloc".into(), base, size) {
        log::warn!(
            "VirtualAlloc({addr:#x}, {dwSize:#x}): that range isn't free in the guest memory"
        );
        kernel32::set_last_error(487); // ERROR_INVALID_ADDRESS
        return 0;
    }
    // Zeros, as virtual_alloc: only the part that was mapped before needs clearing.
    let folded = runtime::fold(base);
    if folded < clean_from {
        let n = (clean_from - folded).min(size) as usize;
        mem[base..][..n].fill(0);
    }
    base
}

/// VirtualAlloc of a new range of `size` bytes: its address, or 0 when the guest memory is full.
/// The range reads as zeros, as on Windows. Only the part that was mapped before (a range
/// released and handed out again) is cleared: the rest has never been touched, and clearing
/// it would make every page of a large reservation resident (Hitman: Blood Money reserves
/// 256 MB and commits a few MB of it; the clear made the whole 256 MB resident, on wasm for
/// good).
fn virtual_alloc(mem: &mut runtime::Memory, k: &mut runtime::Mappings, dwSize: u32) -> u32 {
    reserve_aligned(mem, k, dwSize, "VirtualAlloc")
}

/// A new GRANULARITY-aligned reservation of `dwSize` bytes mapped as `desc`, reading as zeros
/// (VirtualAlloc's; also HeapCreate's, whose heaps start on 64 KiB boundaries as Windows'
/// do), or 0 with ERROR_NOT_ENOUGH_MEMORY when the guest memory is full.
pub(crate) fn reserve_aligned(
    mem: &mut runtime::Memory,
    k: &mut runtime::Mappings,
    dwSize: u32,
    desc: &str,
) -> u32 {
    // In 64 bits: a size near 4 GB rounds past 32 bits, which wrapped to a 0-byte reservation
    // that "succeeded" (issue 1128). Wine: NtAllocateVirtualMemory's STATUS_NO_MEMORY,
    // ERROR_NOT_ENOUGH_MEMORY.
    let g = u64::from(GRANULARITY);
    let size = u64::from(dwSize.max(1)).div_ceil(g).saturating_mul(g);
    let fail = || {
        log::warn!("{desc}({dwSize:#x}): out of guest memory");
        kernel32::set_last_error(8); // ERROR_NOT_ENOUGH_MEMORY
        0
    };
    let Some(addr) = find_aligned(k, size) else {
        return fail();
    };
    let end = u64::from(addr).saturating_add(u64::from(dwSize));
    let (Ok(size32), Ok(end)) = (u32::try_from(size), usize::try_from(end)) else {
        return fail();
    };
    if end > mem.bytes.len() {
        return fail();
    }
    let clean_from = k.never_mapped_from() as usize;
    k.reserve(runtime::Mapping {
        desc: desc.into(),
        addr,
        size: size32,
        section: false,
    });
    let used_end = end.min(clean_from);
    if let Some(bytes) = mem.bytes.get_mut(addr as usize..used_end) {
        bytes.fill(0);
    }
    addr
}

// Wine: dlls/kernelbase/memory.c VirtualFree (NtFreeVirtualMemory: MEM_DECOMMIT keeps the
// pages reserved, MEM_RELEASE frees the whole region, any other type is
// STATUS_INVALID_PARAMETER: ERROR_INVALID_PARAMETER with nothing freed).
#[win32_derive::dllexport(nolock)]
pub fn VirtualFree(
    ctx: &mut Context,
    lpAddress: Ptr<()>,
    #[size_t] _dwSize: u32,
    dwFreeType: u32, /* VIRTUAL_FREE_TYPE */
) -> bool {
    let size = crate::whole_size(ctx, 1, _dwSize);
    virtual_free(lpAddress.addr, size, dwFreeType)
}

/// VirtualFree's work on values, `size` whole. A decommit past the end of its allocation, or a
/// release with a size, is ERROR_INVALID_PARAMETER; a decommit of free memory
/// ERROR_INVALID_ADDRESS (testdata/sizes_more.w64.wine.txt "VirtualFree release low 16: 0,
/// last error 87", "decommit of free memory low 16: 0, last error 487"; sizes_plain.wine.txt
/// "VirtualFree release of 0x3000: 0, last error 87").
pub(crate) fn virtual_free(addr: u32, size: u64, ty: u32) -> bool {
    const MEM_DECOMMIT: u32 = 0x4000;
    const MEM_RELEASE: u32 = 0x8000;
    if ty == MEM_DECOMMIT {
        // A size whose range wraps the address space decommits as 0 does (testdata/
        // huge_sizes.w64.wine.txt "VirtualFree decommit max: not 0").
        let size = super::system::free_size(addr, size, ty);
        let error = if super::vprot::query(addr).is_some() {
            super::vprot::decommit(addr, size).err()
        } else if kernel32::mappings().find(addr).is_none() {
            Some(487) // ERROR_INVALID_ADDRESS
        } else {
            (size == u32::MAX).then_some(87)
        };
        // The memory stays usable here; VirtualQuery reports the pages reserved.
        if let Some(e) = error {
            kernel32::set_last_error(e);
            return false;
        }
        return true;
    }
    if ty != MEM_RELEASE || size != 0 {
        kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    // MEM_RELEASE frees a whole allocation, given its base address.
    let mut k = kernel32::mappings();
    let released = k.remove(addr, "VirtualAlloc");
    if released {
        super::vprot::released(addr);
    }
    released
}

#[cfg(test)]
mod tests {

    /// A new reservation at an unaligned address (it starts at the 64 KiB boundary below)
    /// registers its protection up to the end of what was asked for, not `size` bytes from the
    /// boundary; an allocation anywhere else covers its own size.
    #[test]
    fn protected_range_covers_request() {
        use super::protected_range;
        assert_eq!(
            protected_range(0x1_2345, 0x100, 0x1_0000),
            (0x1_0000, 0x2445)
        );
        assert_eq!(protected_range(0, 0x100, 0x5_0000), (0x5_0000, 0x100));
        assert_eq!(
            protected_range(0x5_0000, 0x100, 0x5_0000),
            (0x5_0000, 0x100)
        );
        assert_eq!(protected_range(0x1_2345, 0x100, 0), (0, 0));
        assert_eq!(
            protected_range(0xffff_f000, 0x2000, 0xffff_0000),
            (0xffff_0000, 0x1_0000)
        );
    }

    /// VirtualAlloc at an address reserves exactly there (rounded to 64 KiB), commits inside a
    /// reservation succeed, and an overlapping or out-of-guest request fails.
    #[test]
    fn virtual_alloc_at_reserves() {
        let mut mem = runtime::Memory::leak_new(64 << 20);
        mem.null_page = false;
        let mut k = runtime::Mappings::new();
        k.set_limit(64 << 20);
        assert_eq!(
            super::virtual_alloc_at(&mut mem, &mut k, 0x200_0000, 0x30000),
            0x200_0000
        );
        // A commit inside it: the address itself.
        assert_eq!(
            super::virtual_alloc_at(&mut mem, &mut k, 0x201_0000, 0x1000),
            0x201_0000
        );
        // Overlapping a reservation from below: refused.
        assert_eq!(
            super::virtual_alloc_at(&mut mem, &mut k, 0x1ff_0000, 0x20000),
            0
        );
        // Past the guest: refused (unless it folds, with guest-fold).
        if runtime::FOLD_MASK == u32::MAX {
            assert_eq!(
                super::virtual_alloc_at(&mut mem, &mut k, 0x4bad_0000, 0x1000),
                0
            );
        }
        // An automatic allocation never lands on it.
        let a = super::virtual_alloc(&mut mem, &mut k, 0x40000);
        assert!(a + 0x40000 <= 0x200_0000 || a >= 0x203_0000);
    }

    /// A released range handed out again reads as zeros; a fresh one needs no clearing (and
    /// gets none: the guest memory starts zeroed).
    #[test]
    fn virtual_alloc_reuse_is_zeroed() {
        let mut mem = runtime::Memory::leak_new(64 << 20);
        mem.null_page = false;
        let mut k = runtime::Mappings::new();
        let a = super::virtual_alloc(&mut mem, &mut k, 0x30000);
        assert_ne!(a, 0);
        mem[a..][..0x30000].fill(0xab);
        assert!(k.remove(a, "VirtualAlloc"));
        let b = super::virtual_alloc(&mut mem, &mut k, 0x20000);
        assert_eq!(b, a);
        assert!(mem[b..][..0x20000].iter().all(|&x| x == 0));
        // Partly over the old range (cleared there), partly never mapped (zero already).
        let c = super::virtual_alloc(&mut mem, &mut k, 0x40000);
        assert_eq!(c, a + 0x20000);
        assert!(mem[c..][..0x40000].iter().all(|&x| x == 0));
        assert_eq!(k.never_mapped_from(), c + 0x40000);
    }
}

#[win32_derive::dllexport]
pub fn OutputDebugStringA(ctx: &mut Context, lpOutputString: Ptr<u8>) {
    // Wine: dlls/kernelbase/debug.c OutputDebugStringA: NULL is an empty string; the last
    // error is left alone (debugger.c:2428-2436). No debugger listens: it is logged.
    if lpOutputString.addr == 0 {
        return;
    }
    log::debug!(
        "OutputDebugString: {}",
        ctx.memory.read_str(lpOutputString.addr).trim_end()
    );
}

#[win32_derive::dllexport]
pub fn OutputDebugStringW(ctx: &mut Context, lpOutputString: Ptr<u16>) {
    // Wine: dlls/kernelbase/debug.c OutputDebugStringW: NULL is accepted (debugger.c:2438-2440).
    if lpOutputString.addr == 0 {
        return;
    }
    let text = ctx.memory.read_wstr(lpOutputString.addr).to_string_lossy();
    log::debug!("OutputDebugString: {}", text.trim_end());
}

#[win32_derive::dllexport]
pub fn lstrcpyW(ctx: &mut Context, lpString1: Ptr<u16>, lpString2: Ptr<u16>) -> u32 /* WSTR */ {
    // Wine: dlls/kernel32/virtual.c lstrcpyW: wcscpy under __TRY; a fault (a string without a
    // terminator in memory, a destination outside it, NULL) is NULL with
    // ERROR_INVALID_PARAMETER.
    let fail = || {
        kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        0
    };
    if lpString1.addr == 0 || lpString2.addr == 0 {
        return fail();
    }
    let mem = &ctx.memory.bytes;
    let Some(units) = mem.get(runtime::fold(lpString2.addr) as usize..) else {
        return fail();
    };
    let Some(len) = units.chunks_exact(2).position(|c| c == [0, 0]) else {
        return fail();
    };
    let Some(src) = units
        .get(..len.saturating_mul(2).saturating_add(2))
        .map(|s| s.to_vec())
    else {
        return fail();
    };
    if !crate::guest::write_bytes(&mut ctx.memory, lpString1.addr, &src) {
        return fail();
    }
    lpString1.addr
}

/// lstrcatW: the source appended to the destination's string; the destination. Wine:
/// dlls/kernel32/virtual.c lstrcatW: wcscat under __TRY; a fault (NULL, a string without a
/// terminator in memory) is NULL with ERROR_INVALID_PARAMETER.
#[win32_derive::dllexport]
pub fn lstrcatW(ctx: &mut Context, lpString1: Ptr<u16>, lpString2: Ptr<u16>) -> u32 /* WSTR */ {
    let wlen = |ctx: &Context, addr: u32| -> Option<u32> {
        if addr == 0 {
            return None;
        }
        let units = ctx.memory.bytes.get(runtime::fold(addr) as usize..)?;
        units
            .chunks_exact(2)
            .position(|c| c == [0, 0])
            .map(|n| n as u32)
    };
    let Some(dst_len) = wlen(ctx, lpString1.addr) else {
        kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    };
    let Some(end) = dst_len
        .checked_mul(2)
        .and_then(|n| lpString1.addr.checked_add(n))
    else {
        kernel32::set_last_error(87);
        return 0;
    };
    if lstrcpyW(ctx, Ptr::new(end), lpString2) == 0 {
        return 0; // (lstrcpyW set ERROR_INVALID_PARAMETER)
    }
    lpString1.addr
}

#[win32_derive::dllexport]
pub fn lstrlenW(ctx: &mut Context, lpString: Ptr<u16>) -> i32 {
    // Wine: dlls/kernelbase/string.c KERNELBASE_lstrlenW: 0 with ERROR_INVALID_PARAMETER for a
    // string that faults.
    let (p, mem) = (runtime::fold(lpString.addr) as usize, &ctx.memory.bytes);
    let len = (p != 0)
        .then(|| mem.get(p..))
        .flatten()
        .and_then(|b| b.chunks_exact(2).position(|c| c == [0, 0]));
    match len {
        Some(n) => n as i32,
        None => {
            crate::kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
            0
        }
    }
}
