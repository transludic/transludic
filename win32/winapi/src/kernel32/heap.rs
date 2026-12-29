// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use runtime::Context;

use crate::{
    Ptr,
    dllexport::win32flags,
    heap::{Core, Heap},
    kernel32::{self, HANDLE},
};

win32flags! {
    pub struct HEAP_FLAGS {
        const NO_SERIALIZE        = 0x01;
        const GENERATE_EXCEPTIONS = 0x04;
        const ZERO_MEMORY         = 0x08;
        const REALLOC_IN_PLACE_ONLY = 0x10;
        const ADD_USER_INFO       = 0x100;
        const USER_FLAG1          = 0x200;
        const USER_FLAG2          = 0x400;
        const USER_FLAG3          = 0x800;
    }
}

/// Active HeapLock holders: heap handle -> (owner thread id, recursion count).
static HEAP_LOCKS: std::sync::Mutex<std::collections::BTreeMap<u32, (u32, u32)>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());
/// Number of currently locked heaps (fast-path check for HeapAlloc/HeapFree/HeapReAlloc).
static LOCKED_HEAPS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Per-block user flags for blocks allocated with HEAP_ADD_USER_INFO (0x200|0x400|0x800).
/// The user value itself lives in guest memory at `block + size + 4` (inside `alloc_padded`'s
/// 8-byte padding) so direct guest inspection matches Wine/Windows (heap.c 3167-3176).
static USER_FLAGS: std::sync::Mutex<std::collections::BTreeMap<(u32, u32), u32>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

fn finish_in_place_user_info(
    heap: &Core,
    mem: &mut runtime::Memory,
    addr: u32,
    new_size: u32,
    flags: HEAP_FLAGS,
    user_val: Option<[u8; 4]>,
) {
    let Some(val) = user_val else {
        return;
    };
    let val_addr = addr.wrapping_add(new_size).wrapping_add(4);
    let _ = crate::guest::write_bytes(mem, val_addr, &val);
    let new_uflags = flags.bits() & HEAP_USER_FLAGS_MASK;
    if new_uflags != 0 {
        USER_FLAGS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert((heap.addr, addr), new_uflags);
    }
}

const HEAP_USER_FLAGS_MASK: u32 = 0x0e00;

#[cold]
#[inline(never)]
fn clear_user_flags(heap_addr: u32, block_addr: u32) {
    USER_FLAGS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&(heap_addr, block_addr));
}

/// Acquire `hHeap`'s per-heap guard and ensure no other thread currently holds `HeapLock(hHeap)`
/// (H143). Checking `LOCKED_HEAPS` AFTER taking the per-heap guard closes the TOCTOU window
/// between `HeapLock` and `HeapAlloc`/`HeapFree`/`HeapReAlloc` while keeping a single load on the
/// unlocked fast path.
#[inline(always)]
fn lock_for_op(tid: u32, hHeap: HANDLE, no_serialize: bool) -> Option<crate::heap::Guard> {
    let heap = locked(hHeap)?;
    if no_serialize || LOCKED_HEAPS.load(std::sync::atomic::Ordering::Acquire) == 0 {
        return Some(heap);
    }
    lock_for_op_slow(tid, hHeap, heap)
}

#[cold]
#[inline(never)]
fn lock_for_op_slow(
    tid: u32,
    hHeap: HANDLE,
    mut heap: crate::heap::Guard,
) -> Option<crate::heap::Guard> {
    loop {
        // (A heap a panic damaged refuses the call: nothing to wait for, and the thread that
        // panicked may be its HeapLock's owner.)
        if heap.no_serialize() || heap.is_refused() {
            return Some(heap);
        }
        let ready = {
            let locks = HEAP_LOCKS.lock().unwrap_or_else(|e| e.into_inner());
            locks.get(&hHeap).is_none_or(|&(owner, _)| owner == tid)
        };
        if ready {
            return Some(heap);
        }
        // Drop the per-heap guard before blocking so the `HeapLock` owner can operate on the heap
        // and call `HeapUnlock`.
        drop(heap);
        let _ = crate::gil::wait_until(
            None,
            || {
                let locks = HEAP_LOCKS.lock().unwrap_or_else(|e| e.into_inner());
                locks
                    .get(&hHeap)
                    .is_none_or(|&(owner, _)| owner == tid)
                    .then_some(())
            },
            || None,
        );
        heap = locked(hHeap)?;
    }
}

// Wine: dlls/kernelbase/memory.c HeapLock -> ntdll RtlLockHeap
#[win32_derive::dllexport(nolock)]
pub fn HeapLock(ctx: &mut Context, hHeap: HANDLE) -> bool {
    let tid = ctx.thread_id;
    let try_acquire = || -> Option<bool> {
        // Acquire the per-heap guard FIRST so any in-flight HeapAlloc/HeapFree/HeapReAlloc
        // finishes before HeapLock returns, and `LOCKED_HEAPS`/`HEAP_LOCKS` are published before
        // releasing the per-heap guard (H143).
        let heap = usable(hHeap)?;
        if heap.no_serialize() {
            return Some(true);
        }
        let mut locks = HEAP_LOCKS.lock().unwrap_or_else(|e| e.into_inner());
        let acquired = match locks.get_mut(&hHeap) {
            Some(&mut (owner, ref mut count)) if owner == tid => {
                *count = count.saturating_add(1);
                true
            }
            Some(_) => false,
            None => {
                locks.insert(hHeap, (tid, 1));
                LOCKED_HEAPS.fetch_add(1, std::sync::atomic::Ordering::Release);
                true
            }
        };
        drop(locks);
        drop(heap);
        Some(acquired)
    };
    loop {
        match try_acquire() {
            None => {
                kernel32::set_last_error(ERROR_INVALID_HANDLE);
                return false;
            }
            Some(true) => return true,
            Some(false) => {
                let _ = crate::gil::wait_until(
                    None,
                    || {
                        let locks = HEAP_LOCKS.lock().unwrap_or_else(|e| e.into_inner());
                        locks
                            .get(&hHeap)
                            .is_none_or(|&(owner, _)| owner == tid)
                            .then_some(())
                    },
                    || None,
                );
            }
        }
    }
}

// Wine: dlls/kernelbase/memory.c HeapUnlock -> ntdll RtlUnlockHeap
#[win32_derive::dllexport(nolock)]
pub fn HeapUnlock(ctx: &mut Context, hHeap: HANDLE) -> bool {
    let tid = ctx.thread_id;
    let refused;
    let woke = {
        let Some(heap) = locked(hHeap) else {
            kernel32::set_last_error(ERROR_INVALID_HANDLE);
            return false;
        };
        if heap.no_serialize() {
            return true;
        }
        refused = heap.is_refused();
        let mut locks = HEAP_LOCKS.lock().unwrap_or_else(|e| e.into_inner());
        match locks.get_mut(&hHeap) {
            Some(&mut (owner, ref mut count)) if owner == tid => {
                if *count <= 1 {
                    locks.remove(&hHeap);
                    LOCKED_HEAPS.fetch_sub(1, std::sync::atomic::Ordering::Release);
                    true
                } else {
                    *count = count.saturating_sub(1);
                    false
                }
            }
            _ => false,
        }
    };
    if woke {
        crate::gil::signal();
    }
    // A damaged heap's lock is let go like any other (threads may wait for it), but the call
    // fails as every call on that heap does.
    if refused {
        kernel32::set_last_error(ERROR_INVALID_HANDLE);
    }
    !refused
}

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const ERROR_INVALID_PARAMETER: u32 = 87;

/// An allocation from `heap` failed (it is full and the guest memory has no room for another
/// segment): HeapAlloc/HeapReAlloc return NULL, as on Windows, and the program may cope. Before
/// they did, the heap panicked, which the tours count as a failure; so that a NULL doesn't hide
/// one, each is logged and the first is reported as a failure of kind "oom" (THESEUS_FAIL, see
/// crash.rs). HEAP_GENERATE_EXCEPTIONS would raise STATUS_NO_MEMORY instead, but raising from
/// here isn't supported (kernel32::seh raises only from raw builtins), so it returns NULL too.
/// A heap a panic damaged comes here as well, and was logged when it was damaged.
// Microsoft's HeapAlloc and HeapReAlloc: NULL, or with HEAP_GENERATE_EXCEPTIONS STATUS_NO_MEMORY
// "because of a lack of available memory or heap corruption".
fn alloc_failed(api: &str, heap: &Core, flags: HEAP_FLAGS, bytes: u32) {
    static REPORTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    // HEAP_GENERATE_EXCEPTIONS on the call or given to HeapCreate (Wine: RtlAllocateHeap's
    // heap_set_status raises STATUS_NO_MEMORY for either).
    let exceptions =
        flags.contains(HEAP_FLAGS::GENERATE_EXCEPTIONS) || generates_exceptions(heap.addr);
    if exceptions {
        crate::faked::faked!(
            "kernel32",
            "HEAP_GENERATE_EXCEPTIONS: a failed HeapAlloc/HeapReAlloc returns NULL instead of raising STATUS_NO_MEMORY (not a raw builtin)"
        );
    }
    if heap.is_refused() {
        kernel32::set_last_error(ERROR_NOT_ENOUGH_MEMORY);
        return;
    }
    // A full fixed-size heap (HeapCreate with a maximum) fails as on NT; a program written for
    // Windows 9x, whose fixed heaps grow, may not expect it: counted for triage.
    if !heap.growable() {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "HeapAlloc/HeapReAlloc: a full fixed-size heap returns NULL (NT; Windows 9x grows it)"
        );
    }
    let msg = format!(
        "{api}({bytes:#x}): heap {:#x} ({}) out of memory, returning NULL{}",
        heap.addr,
        heap.desc(),
        if exceptions {
            " (HEAP_GENERATE_EXCEPTIONS: no exception raised)"
        } else {
            ""
        }
    );
    log::error!("{msg}");
    // A request larger than the whole address space can't be met anywhere (Wine's tests ask for
    // ~4 GB to see NULL), and a heap made with a maximum size that is full is as Windows has it
    // (heap.c 453, 477, 488): neither is an out-of-memory condition worth reporting as a failure.
    if bytes < 0x8000_0000
        && heap.growable()
        && !REPORTED.swap(true, std::sync::atomic::Ordering::Relaxed)
    {
        crate::crash::report_failure(
            "oom",
            &format!(",\"msg\":{}", crate::crash::json_str(&msg, 300)),
        );
    }
    kernel32::set_last_error(ERROR_NOT_ENOUGH_MEMORY);
}

/// The heaps HeapCreate made with HEAP_GENERATE_EXCEPTIONS (by handle).
static GENERATE_EXCEPTIONS: std::sync::Mutex<std::collections::BTreeSet<u32>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

fn generates_exceptions(heap: u32) -> bool {
    GENERATE_EXCEPTIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(&heap)
}

/// sizeof(struct heap) on 32-bit Windows/Wine: a HeapCreate heap's first block's data starts
/// this far into it (its 4-byte header just before).
// Wine: dlls/ntdll/heap.c struct heap (0x48 bytes of the Windows 10 layout, then the list heads,
// sizes, critical section, FREE_LIST_COUNT 0x3d free list entries of 16 bytes, bins and the
// SUBHEAP whose block header is the first block's): 0x488, the first block header at 0x480.
const HEAP_STRUCT_SIZE: u32 = 0x488;

/// Whether a request of `bytes` is a large block (its own region) by Wine's rule: the block
/// with its 8-byte header, 8-aligned, of at least HEAP_MIN_LARGE_BLOCK_SIZE (0xffff * 8 -
/// 0x1000). A heap that can't grow can't allocate one (allocate_region refuses a new region of
/// a heap that isn't HEAP_GROWABLE).
// Wine: dlls/ntdll/heap.c heap_get_block_size, HEAP_MIN_LARGE_BLOCK_SIZE, RtlAllocateHeap,
// allocate_region
fn is_large_block(bytes: u32) -> bool {
    const HEAP_MIN_LARGE_BLOCK_SIZE: u64 = 0xffff * 8 - 0x1000;
    u64::from(bytes.max(8)).saturating_add(8 + 7) & !7 >= HEAP_MIN_LARGE_BLOCK_SIZE
}

/// HeapAlloc on `heap`, which is locked for the call: the block, or 0 (NULL) when the heap is
/// full.
pub(super) fn heap_alloc(
    heap: &Heap,
    mem: &mut runtime::Memory,
    flags: HEAP_FLAGS,
    bytes: u32,
) -> u32 {
    core_alloc(&heap.lock(), mem, flags, bytes)
}

/// HeapAlloc on a locked heap: the block, or 0 (NULL) when the heap is full.
fn core_alloc(heap: &Core, mem: &mut runtime::Memory, flags: HEAP_FLAGS, bytes: u32) -> u32 {
    if !heap.growable() && is_large_block(bytes) {
        alloc_failed("HeapAlloc", heap, flags, bytes);
        return 0;
    }
    // Wine: kernel32 tests heap.c 3113-3129: HEAP_ADD_USER_INFO pads the block (heap::PADDING).
    let block = if flags.contains(HEAP_FLAGS::ADD_USER_INFO) {
        heap.alloc_padded(mem, bytes)
    } else {
        heap.try_alloc(mem, bytes)
    };
    let Some(addr) = block else {
        alloc_failed("HeapAlloc", heap, flags, bytes);
        return 0;
    };
    if flags.contains(HEAP_FLAGS::ADD_USER_INFO) {
        USER_FLAGS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert((heap.addr, addr), flags.bits() & HEAP_USER_FLAGS_MASK);
    }
    // (The heap's block is guest memory: a range outside it is a heap bug, failed as a full heap.)
    if flags.contains(HEAP_FLAGS::ZERO_MEMORY)
        && !crate::heap::comes_zeroed(bytes)
        && !crate::guest::fill(mem, addr, zeroed_size(bytes) as usize, 0)
    {
        log::error!("HeapAlloc: block {addr:#x}+{bytes:#x} isn't guest memory");
        heap.free(mem, addr);
        alloc_failed("HeapAlloc", heap, flags, bytes);
        return 0;
    }
    addr
}

/// The bytes HEAP_ZERO_MEMORY clears in a block of `bytes`: up to the next multiple of
/// sizeof(void *), the block's tail slack included, so no stale data shows past the size
/// (kernel32 tests heap.c 3478-3494, issue 2258). Every block has room for it: the data of a
/// block ends a multiple of 4 past its start (crate::heap).
// Wine: dlls/ntdll/heap.c initialize_block (zeroes the block's whole rounded user size)
fn zeroed_size(bytes: u32) -> u32 {
    bytes.checked_add(3).map_or(bytes, |n| n & !3)
}

/// HeapValidate (issue 2261): a handle that is no heap is FALSE; a pointer is TRUE exactly when
/// it is a busy block of that heap (not freed, not inside a block: kernel32 tests heap.c
/// 278-301, 1390-1434), looked up without walking the heap (Heap::is_busy_block); NULL asks for
/// the whole heap, TRUE without checking its structures (faked!: Wine walks every block's
/// header). The last error is never set.
// Wine: dlls/ntdll/heap.c RtlValidateHeap (unsafe_heap_from_handle: NULL for no heap,
// heap_validate_ptr, heap_validate); dlls/kernelbase/memory.c HeapValidate
#[win32_derive::dllexport(nolock)]
pub fn HeapValidate(ctx: &mut Context, hHeap: HANDLE, dwFlags: u32, lpMem: u32) -> bool {
    let _ = dwFlags; // HEAP_NO_SERIALIZE only: the heap's own lock is taken either way.
    let Some(heap) = locked(hHeap) else {
        return false;
    };
    if lpMem == 0 {
        // Microsoft's HeapValidate: zero for an invalid heap, the last error not set.
        if heap.is_refused() {
            return false;
        }
        // (Program-observable: _heapchk and _CrtCheckMemory report what it says.)
        crate::faked::faked!(
            "kernel32",
            "HeapValidate(heap, NULL): TRUE without checking the heap's block headers"
        );
        return true;
    }
    heap.is_busy_block(&ctx.memory, lpMem)
}

// Wine: dlls/ntdll/heap.c RtlAllocateHeap. A handle that isn't a heap: NULL with
// ERROR_INVALID_HANDLE (Windows and Wine read through it and crash).
#[win32_derive::dllexport(nolock)]
#[inline(always)]
pub fn HeapAlloc(
    ctx: &mut Context,
    hHeap: HANDLE,
    dwFlags: HEAP_FLAGS,
    #[size_t] dwBytes: u32,
) -> u32 {
    let Some(heap) = lock_for_op(
        ctx.thread_id,
        hHeap,
        dwFlags.contains(HEAP_FLAGS::NO_SERIALIZE),
    ) else {
        kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    };
    core_alloc(&heap, &mut ctx.memory, dwFlags, dwBytes)
}

#[win32_derive::dllexport(nolock)]
pub fn HeapCreate(
    ctx: &mut Context,
    flOptions: u32, /* HEAP_FLAGS */
    #[size_t] mut dwInitialSize: u32,
    #[size_t] mut dwMaximumSize: u32,
) -> HANDLE {
    // A 64-bit program's sizes past 4 GB (u32::MAX here) give a normal heap: 64-bit Wine
    // reserves less than asked and succeeds (testdata/huge_sizes.w64.wine.txt "HeapCreate
    // initial huge: not 0", "HeapCreate maximum max: not 0").
    if ctx.cpu.long_mode() && (dwInitialSize == u32::MAX || dwMaximumSize == u32::MAX) {
        for size in [&mut dwInitialSize, &mut dwMaximumSize] {
            if *size == u32::MAX {
                *size = 0;
            }
        }
        crate::faked::hit_dyn(
            "differs",
            "kernel32",
            "HeapCreate: a size of 4 GB or more gives a normal heap's reservation",
        );
    }
    // Of the flags only HEAP_CREATE_ENABLE_EXECUTE changes anything (the protection VirtualQuery
    // reports); HEAP_NO_SERIALIZE and HEAP_GENERATE_EXCEPTIONS don't.
    // The heap grows as needed (heap.rs), so its first segment needn't be large.
    // Wine: dlls/ntdll/heap.c RtlCreateHeap reserves the heap's first subheap with
    // NtAllocateVirtualMemory, so a heap (its handle) starts on a 64 KiB boundary (kernel32
    // tests heap.c 211-216: "wrong heap alignment"); kernelbase HeapCreate: a failure is NULL
    // with ERROR_NOT_ENOUGH_MEMORY (reserve_aligned's).
    let Some(size) = heap_reservation(dwInitialSize, dwMaximumSize) else {
        kernel32::set_last_error(8); // ERROR_NOT_ENOUGH_MEMORY
        return 0;
    };
    let addr = super::misc::reserve_aligned(
        &mut ctx.memory,
        &mut kernel32::mappings(),
        size,
        "HeapCreate",
    );
    if addr == 0 {
        return 0;
    }
    // VirtualQuery reports the reservation as one private read/write allocation from the heap's
    // handle (Wine's get_valloc_info walk in kernel32 tests heap.c test_heap_size). It is all
    // committed here: the heap carves blocks anywhere in it, and Wine's own committed size
    // differs from Windows' (a todo_wine there, heap.c 3738-3740). Segments the heap grows
    // later stay untracked.
    crate::faked::faked!(
        "kernel32",
        "HeapCreate: VirtualQuery reports the whole reservation committed (Windows commits the initial size and grows the commit)"
    );
    // A maximum size makes the heap fixed (not HEAP_GROWABLE), unless HEAP_SHARED, or on
    // Windows 9x, whose fixed heaps still grow. Wine: dlls/ntdll/heap.c RtlCreateHeap
    // (!total_size || HEAP_SHARED -> HEAP_GROWABLE), allocate_region (OSPlatformId check).
    const HEAP_SHARED: u32 = 0x0400_0000;
    const VER_PLATFORM_WIN32_WINDOWS: u32 = 1;
    let growable = dwMaximumSize == 0
        || flOptions & HEAP_SHARED != 0
        || super::osversion::rtl_version().platform == VER_PLATFORM_WIN32_WINDOWS;
    // Wine: RtlCreateHeap get_protection_type: HEAP_CREATE_ENABLE_EXECUTE (0x40000) is
    // PAGE_EXECUTE_READWRITE, else PAGE_READWRITE.
    let prot = if flOptions & 0x0004_0000 != 0 {
        0x40
    } else {
        0x04
    };
    super::vprot::reserved_heap(addr, size, prot);
    let heap = Heap::created(
        "HeapCreate",
        addr,
        size,
        HEAP_STRUCT_SIZE - 4,
        growable,
        prot,
    )
    .with_create_flags(flOptions & 0x1 != 0) // HEAP_NO_SERIALIZE
    .for_program(ctx.cpu.long_mode());
    kernel32::lock().heaps.insert(heap);
    let mut gen_exc = GENERATE_EXCEPTIONS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if flOptions & 0x4 != 0 {
        // HEAP_GENERATE_EXCEPTIONS
        gen_exc.insert(addr);
    } else {
        gen_exc.remove(&addr);
    }
    addr
}

/// The bytes HeapCreate reserves for a heap's first segment (None past 32 bits): with no
/// maximum, ROUND(commit + 1, 64K) where commit is the initial size page-rounded (the + 1 is
/// Wine's, intentional); with one, the larger of the maximum and the commit (64K when the
/// initial size is 0), page-rounded.
// Wine: dlls/ntdll/heap.c RtlCreateHeap (total_size, commit_size; INITIAL_COMMIT_ALIGN 0x1000
// and REGION_ALIGN 0x10000 on 32-bit), allocate_region (whole pages); kernelbase HeapCreate
// passes (max_size, init_size)
pub(crate) fn heap_reservation(initial: u32, maximum: u32) -> Option<u32> {
    let round = |n: u64, align: u64| n.div_ceil(align).saturating_mul(align);
    let commit = round(u64::from(initial), 0x1000);
    let total = if maximum == 0 {
        round(commit.saturating_add(1), 0x10000)
    } else {
        let commit = if commit == 0 { 0x10000 } else { commit };
        round(u64::from(maximum).max(commit).min(0xffff_0000), 0x1000)
    };
    u32::try_from(total).ok()
}

/// GetProcessHeaps: the number of heaps (the process heap, then HeapCreate's, oldest first; here
/// by address, which grows with creation), stored when that many fit in `NumberOfHeaps`.
// provenance: wine-informed dlls/ntdll/heap.c RtlGetProcessHeaps
// Wine: dlls/kernelbase/memory.c GetProcessHeaps (RtlGetProcessHeaps)
#[win32_derive::dllexport(nolock)]
pub fn GetProcessHeaps(ctx: &mut Context, NumberOfHeaps: u32, ProcessHeaps: u32) -> u32 {
    let list: Vec<u32> = {
        let state = kernel32::lock();
        let mut others: Vec<u32> = state.heaps.values().map(|h| h.addr).collect();
        others.sort_unstable();
        std::iter::once(state.process_heap.addr)
            .chain(others)
            .collect()
    };
    let total = list.len() as u32;
    if total <= NumberOfHeaps {
        let size = crate::guest::ptr_size(ctx); // sizeof(HANDLE)
        for (i, h) in list.iter().enumerate() {
            let at = ProcessHeaps.wrapping_add(size.wrapping_mul(i as u32));
            if !crate::guest::write_handle(ctx, at, *h) {
                crate::guest::bad_pointer("GetProcessHeaps", at);
                kernel32::set_last_error(998); // ERROR_NOACCESS
                return 0;
            }
        }
    }
    total
}

/// The heap's handle stops working; its memory isn't given back (a mapping stays reserved).
// Wine: dlls/kernelbase/memory.c HeapDestroy, dlls/ntdll/heap.c RtlDestroyHeap: the process
// heap can't be destroyed, nor a handle that isn't a heap (FALSE, ERROR_INVALID_HANDLE).
#[win32_derive::dllexport(nolock)]
pub fn HeapDestroy(_ctx: &mut Context, hHeap: HANDLE) -> bool {
    let mut state = kernel32::lock();
    if let Some(heap) = state.heaps.remove(hHeap) {
        // Dropped under kernel32's lock: from here on no thread finds the heap, by its handle
        // or through its owner (one that has it locked now is waited for). Its segments are
        // the ones it had when it was emptied.
        let segments = heap.destroy();
        drop(state);
        USER_FLAGS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|&(h, _), _| h != hHeap);
        let removed_lock = HEAP_LOCKS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&hHeap)
            .is_some();
        if removed_lock {
            LOCKED_HEAPS.fetch_sub(1, std::sync::atomic::Ordering::Release);
            crate::gil::signal();
        }
        // VirtualQuery no longer reports HeapCreate's reservation, nor the segments it grew.
        super::vprot::released(hHeap);
        for (segment, _) in segments {
            super::vprot::released(segment.start);
        }
        crate::faked::faked!(
            "kernel32",
            "HeapDestroy: the heap's memory stays reserved (not unmapped)"
        );
        return true;
    }
    kernel32::set_last_error(ERROR_INVALID_HANDLE);
    false
}

#[win32_derive::dllexport(nolock)]
pub fn HeapSize(
    ctx: &mut Context,
    hHeap: HANDLE,
    dwFlags: u32, /* HEAP_FLAGS */
    lpMem: Ptr<()>,
) -> u32 {
    if dwFlags != 0 {
        log::warn!("HeapSize flags {dwFlags:x}");
    }
    // Wine: dlls/ntdll/heap.c RtlSizeHeap (not a heap: ~0, ERROR_INVALID_PARAMETER)
    let Some(heap) = locked(hHeap) else {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return u32::MAX;
    };
    // A pointer that isn't a block of the heap, or a freed block (unsafe_block_from_ptr; issue
    // 1813): the same (its header isn't read).
    if !heap.is_live(&ctx.memory, lpMem.addr) {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return u32::MAX;
    }
    heap.size(&mut ctx.memory, lpMem.addr)
}

#[win32_derive::dllexport(nolock)]
#[inline(always)]
pub fn HeapFree(
    ctx: &mut Context,
    hHeap: HANDLE,
    dwFlags: u32, /* HEAP_FLAGS */
    lpMem: Ptr<()>,
) -> bool {
    if dwFlags != 0 {
        log::warn!("HeapFree flags {dwFlags:x}");
    }
    // Wine: dlls/ntdll/heap.c RtlFreeHeap: NULL is freed (TRUE) whatever the handle; a
    // handle that isn't a heap is FALSE, ERROR_INVALID_PARAMETER.
    if lpMem.addr == 0 {
        return true;
    }
    let Some(heap) = lock_for_op(ctx.thread_id, hHeap, dwFlags & 0x01 != 0) else {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    // Read `has_padded` BEFORE `free_live`, which clears it when freeing the last padded block
    // (H142). Unpadded heaps skip the process-global `USER_FLAGS` mutex completely.
    let had_padded = heap.has_padded();
    // RtlFreeHeap -> unsafe_block_from_ptr: a pointer that isn't a live block of the heap (a
    // stray one, or one freed already: freeing it again would put it in its bin twice and hand
    // it out twice, issue 1813) is FALSE, ERROR_INVALID_PARAMETER, and nothing is freed.
    if !heap.free_live(&mut ctx.memory, lpMem.addr) {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if had_padded {
        clear_user_flags(heap.addr, lpMem.addr);
    }
    true
}

/// HeapReAlloc on `heap`, which is locked for the call: the (maybe moved) block, or 0 (NULL)
/// with the block left as it was.
pub(super) fn heap_realloc(
    heap: &Heap,
    mem: &mut runtime::Memory,
    flags: HEAP_FLAGS,
    addr: u32,
    bytes: u32,
) -> u32 {
    core_realloc(&heap.lock(), mem, flags, addr, bytes)
}

/// HeapReAlloc on a locked heap: the (maybe moved) block, or 0 (NULL) with the block left as
/// it was.
fn core_realloc(
    heap: &Core,
    mem: &mut runtime::Memory,
    flags: HEAP_FLAGS,
    addr: u32,
    bytes: u32,
) -> u32 {
    // Wine: dlls/ntdll/heap.c RtlReAllocateHeap -> unsafe_block_from_ptr: a pointer that isn't
    // a block of the heap is NULL with ERROR_INVALID_PARAMETER (issue 1074; its header was read
    // and its bytes copied, past guest memory for a stray pointer), and so is a freed block's
    // (heap.c 1394, a BLOCK_TYPE_FREE block: an in-place growth of one cleared BINNED, leaving it
    // in its bin to be handed out twice).
    if !heap.is_live(mem, addr) {
        if heap.is_refused() {
            alloc_failed("HeapReAlloc", heap, flags, bytes);
        } else {
            kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        }
        return 0;
    }
    let (old_size, padded) = heap.size_and_padded(mem, addr);
    let saved_user_val = if padded {
        let val_addr = addr.wrapping_add(old_size).wrapping_add(4);
        crate::guest::bytes(mem, val_addr, 4).and_then(|b| b.try_into().ok())
    } else {
        None
    };
    if flags.contains(HEAP_FLAGS::REALLOC_IN_PLACE_ONLY) {
        // The block must not move (msvcrt's _expand): a shrink keeps it where it is, with its
        // new size (HeapSize, _msize).
        if bytes > old_size {
            // provenance: wine-informed dlls/ntdll/heap.c RtlReAllocateHeap, heap_resize_block
            // A growth takes the free space right after the block (Heap::grow_in_place), the
            // new bytes zeroed with HEAP_ZERO_MEMORY (Wine initialize_block); without room,
            // NULL with ERROR_NOT_ENOUGH_MEMORY and the block as it was (dlls/kernel32/tests/
            // heap.c 398-402, 418-426).
            // A small block doesn't grow in place into a large one (Wine's block size of at
            // least HEAP_MIN_LARGE_BLOCK_SIZE), on any heap: NULL, ERROR_NOT_ENOUGH_MEMORY.
            // Wine: dlls/ntdll/heap.c heap_resize_block ("growing small block to large block")
            if (is_large_block(bytes) && !heap.is_large(addr))
                || !heap.grow_in_place(mem, addr, bytes)
            {
                kernel32::set_last_error(ERROR_NOT_ENOUGH_MEMORY);
                return 0;
            }
            if flags.contains(HEAP_FLAGS::ZERO_MEMORY) {
                // (The grown block is guest memory: Heap::grow_in_place took it from the heap.)
                if !crate::guest::fill(
                    mem,
                    addr.wrapping_add(old_size),
                    zeroed_size(bytes).saturating_sub(old_size) as usize,
                    0,
                ) {
                    log::error!("HeapReAlloc: block {addr:#x}+{bytes:#x} isn't guest memory");
                }
            }
            finish_in_place_user_info(heap, mem, addr, bytes, flags, saved_user_val);
            return addr;
        }
        heap.shrink(mem, addr, bytes);
        finish_in_place_user_info(heap, mem, addr, bytes, flags, saved_user_val);
        return addr;
    }
    // Wine: dlls/ntdll/heap.c RtlReAllocateHeap -> heap_resize_block: a shrink stays in place
    // whatever the flags (kernel32 tests heap.c 307-314 free the old pointer after a realloc to
    // 0 bytes).
    if bytes <= old_size {
        heap.shrink(mem, addr, bytes);
        finish_in_place_user_info(heap, mem, addr, bytes, flags, saved_user_val);
        return addr;
    }
    // Wine: dlls/ntdll/heap.c RtlReAllocateHeap: heap_resize_block first (a growth into the
    // free block right after this one), and only on STATUS_NO_MEMORY a new block and a copy. A
    // moveable LocalReAlloc of a fixed block with room after it keeps its address
    // (dlls/kernel32/tests/heap.c 2483-2491, nolfh_size + 512 with LMEM_MOVEABLE). A block of
    // up to BIN_SIZE_MAX (0x8000) can be an LFH one, which heap_resize_block_lfh never grows
    // (heap.c 2438-2443 expect a small fixed block to move): those keep moving, as before, as
    // if their bin's LFH were on (Windows' default process heap). A small block doesn't grow
    // into a large one in place (heap_resize_in_place: "growing small block to large block");
    // it moves, as below.
    const BIN_SIZE_MAX: u32 = 0x8000;
    if old_size > BIN_SIZE_MAX
        && !(is_large_block(bytes) && !heap.is_large(addr))
        && heap.grow_in_place(mem, addr, bytes)
    {
        if flags.contains(HEAP_FLAGS::ZERO_MEMORY)
            && !crate::guest::fill(
                mem,
                addr.wrapping_add(old_size),
                zeroed_size(bytes).saturating_sub(old_size) as usize,
                0,
            )
        {
            log::error!("HeapReAlloc: block {addr:#x}+{bytes:#x} isn't guest memory");
        }
        finish_in_place_user_info(heap, mem, addr, bytes, flags, saved_user_val);
        return addr;
    }
    // A moving growth allocates anew, so a large block on a fixed heap is refused as HeapAlloc's
    // (Wine: RtlReAllocateHeap falls back to heap_allocate_large, whose allocate_region refuses a
    // heap that isn't growable; ntdll/heap.c 2206, 2251).
    if !heap.growable() && is_large_block(bytes) {
        alloc_failed("HeapReAlloc", heap, flags, bytes);
        return 0;
    }
    let new_block = if padded {
        heap.alloc_padded(mem, bytes)
    } else {
        heap.try_alloc(mem, bytes)
    };
    let Some(new_addr) = new_block else {
        alloc_failed("HeapReAlloc", heap, flags, bytes);
        return 0;
    };
    let n = old_size.min(bytes) as usize;
    if !crate::guest::copy(mem, new_addr, addr, n) {
        // (A header claiming more than guest memory holds: a corrupt block, failed, the new
        // block freed and the old one left as it was.)
        log::error!("HeapReAlloc: block {addr:#x}+{n:#x} isn't guest memory");
        heap.free(mem, new_addr);
        kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    if flags.contains(HEAP_FLAGS::ZERO_MEMORY)
        && bytes > old_size
        && !crate::heap::comes_zeroed(bytes)
        && !crate::guest::fill(
            mem,
            new_addr.wrapping_add(old_size),
            zeroed_size(bytes).saturating_sub(old_size) as usize,
            0,
        )
    {
        // (The new block is guest memory: a range outside it is a heap bug, failed as a full
        // heap, the old block left as it was.)
        log::error!("HeapReAlloc: block {new_addr:#x}+{bytes:#x} isn't guest memory");
        heap.free(mem, new_addr);
        alloc_failed("HeapReAlloc", heap, flags, bytes);
        return 0;
    }
    if padded {
        let old_val_addr = addr.wrapping_add(old_size).wrapping_add(4);
        let new_val_addr = new_addr.wrapping_add(bytes).wrapping_add(4);
        let _ = crate::guest::copy(mem, new_val_addr, old_val_addr, 4);
        let mut map = USER_FLAGS.lock().unwrap_or_else(|e| e.into_inner());
        let saved = map.remove(&(heap.addr, addr)).unwrap_or(0);
        let updated = if flags.bits() & HEAP_USER_FLAGS_MASK != 0 {
            flags.bits() & HEAP_USER_FLAGS_MASK
        } else {
            saved
        };
        map.insert((heap.addr, new_addr), updated);
    }
    heap.free(mem, addr);
    new_addr
}

#[win32_derive::dllexport(nolock)]
pub fn HeapReAlloc(
    ctx: &mut Context,
    hHeap: HANDLE,
    dwFlags: HEAP_FLAGS,
    lpMem: Ptr<()>,
    #[size_t] dwBytes: u32,
) -> u32 {
    // Wine: dlls/ntdll/heap.c RtlReAllocateHeap / kernel32 tests heap.c 260: NULL on a valid
    // heap returns NULL with NO_ERROR (0); an invalid heap handle sets ERROR_INVALID_HANDLE.
    if lpMem.addr == 0 {
        let valid = kernel32::lock().heap(hHeap).is_some();
        kernel32::set_last_error(if valid { 0 } else { ERROR_INVALID_HANDLE });
        return 0;
    }
    let Some(heap) = lock_for_op(
        ctx.thread_id,
        hHeap,
        dwFlags.contains(HEAP_FLAGS::NO_SERIALIZE),
    ) else {
        kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    };
    core_realloc(&heap, &mut ctx.memory, dwFlags, lpMem.addr, dwBytes)
}

/// The heap behind a heap handle (one from HeapCreate, or the process heap), locked for this
/// call; None for a handle that is neither. kernel32's lock is taken only when the heap's
/// table doesn't have the handle: the first time it is asked for, and again after another
/// heap in the same 64 KiB took its entry (heap/owner.rs).
#[inline(always)]
fn locked(hHeap: HANDLE) -> Option<crate::heap::Guard> {
    // Each heap has its own Shell lock (rank 50) and kernel32::STATE has rank 40.
    crate::heap::by_handle(hHeap).or_else(|| locked_by_owner(hHeap))
}

#[cold]
#[inline(never)]
fn locked_by_owner(hHeap: HANDLE) -> Option<crate::heap::Guard> {
    let state = kernel32::lock();
    Some(state.heap(hHeap)?.registered())
}

/// `locked`, for the functions that treat a heap a panic damaged (heap/owner.rs) as a handle
/// that is no heap. HeapAlloc, HeapReAlloc, HeapFree and HeapSize need no such test: that heap
/// gives no block and has none, so their own failures are the answer.
fn usable(hHeap: HANDLE) -> Option<crate::heap::Guard> {
    locked(hHeap).filter(|heap| !heap.is_refused())
}

impl kernel32::State {
    /// The heap behind a heap handle: one from HeapCreate, or the process heap.
    /// None for a handle that is neither.
    pub fn heap(&self, hHeap: HANDLE) -> Option<&Heap> {
        if hHeap == self.process_heap.addr {
            return Some(&self.process_heap);
        }
        self.heaps.get(hHeap)
    }
}

win32flags! {
    pub struct GMEM {
        const MOVEABLE    = 0x0002;
        // const NOCOMPACT   = 0x0010;
        // const NODISCARD   = 0x0020;
        const ZEROINIT    = 0x0040;
        const MODIFY      = 0x0080;
        const DISCARDABLE = 0x0100;
        // const NOT_BANKED  = 0x1000;
        // const SHARE       = 0x2000;
        // const DDESHARE    = 0x2000;
        // const NOTIFY      = 0x4000;
        // Lots of obsolete flags, ignore them
        const _ = !0;
    }
}

// GlobalAlloc's fixed blocks are process heap blocks (handle = pointer); moveable ones are
// handles into a table (hlocal.rs), as on Windows.

// Wine: dlls/kernelbase/memory.c GlobalAlloc -> LocalAlloc: a fixed block is HeapAlloc on the
// process heap (GMEM_ZEROINIT: HEAP_ZERO_MEMORY), a fixed 0-byte GlobalAlloc 1 byte; a moveable
// one a handle (a 0-byte one discarded). A size the heap can't give: NULL with
// ERROR_NOT_ENOUGH_MEMORY (kernel32/tests/heap.c).
#[win32_derive::dllexport(nolock)]
pub fn GlobalAlloc(ctx: &mut Context, uFlags: GMEM, #[size_t] dwBytes: u32) -> u32 {
    super::hlocal::global_alloc(ctx, uFlags.bits(), dwBytes)
}

/// `p` is a live moveable handle (GlobalFree forgets it): how ole32's HGLOBAL streams see a
/// handle the caller freed under them (Windows: GlobalLock of it is NULL).
pub(crate) fn is_moveable(p: u32) -> bool {
    super::hlocal::is_moveable(p)
}

// Wine: dlls/kernelbase/memory.c GlobalFree (LocalFree): NULL, or the handle with
// ERROR_INVALID_HANDLE when it is no block
#[win32_derive::dllexport(nolock)]
pub fn GlobalFree(ctx: &mut Context, hMem: Ptr<()>) -> u32 {
    super::hlocal::local_free(ctx, hMem.addr)
}

/// GlobalReAlloc, as Wine's: GMEM_MODIFY changes a moveable block's flags (GMEM_DISCARDABLE)
/// and keeps the handle, and with GMEM_MOVEABLE makes a fixed block moveable (a new handle
/// whose block is a copy of it, as Windows: Wine keeps the old block);
/// GMEM_DISCARDABLE without it is ERROR_INVALID_PARAMETER; a null handle ERROR_INVALID_HANDLE.
/// A fixed block, or a locked moveable one, is reallocated in place unless GMEM_MOVEABLE is
/// given (NULL with ERROR_NOT_ENOUGH_MEMORY when it can't be); a moveable block's memory may
/// move, its handle stays. Size 0 discards an unlocked moveable block.
// Wine: dlls/kernel32/heap.c GlobalReAlloc -> dlls/kernelbase/memory.c LocalReAlloc
#[win32_derive::dllexport(nolock)]
pub fn GlobalReAlloc(ctx: &mut Context, hMem: u32, #[size_t] dwBytes: u32, uFlags: GMEM) -> u32 {
    super::hlocal::global_realloc(ctx, hMem, dwBytes, uFlags.bits())
}

// Wine: dlls/kernel32/heap.c GlobalLock (LocalLock: a moveable block's lock count)
#[win32_derive::dllexport(nolock)]
pub fn GlobalLock(ctx: &mut Context, hMem: u32) -> u32 {
    super::hlocal::local_lock(ctx, hMem)
}

// Wine: dlls/kernel32/heap.c GlobalUnlock (a fixed block: TRUE; a moveable handle: LocalUnlock,
// whether it is still locked, NO_ERROR once the count reaches 0, ERROR_NOT_LOCKED when it
// wasn't; anything else TRUE with ERROR_INVALID_HANDLE, as Windows: Wine's is FALSE)
#[win32_derive::dllexport(nolock)]
pub fn GlobalUnlock(ctx: &mut Context, hMem: u32) -> bool {
    super::hlocal::global_unlock(ctx, hMem)
}

// Wine: dlls/kernel32/heap.c GlobalHandle -> LocalHandle
#[win32_derive::dllexport(nolock)]
pub fn GlobalHandle(ctx: &mut Context, pMem: u32) -> u32 {
    super::hlocal::local_handle(ctx, pMem)
}

#[cfg(test)]
#[path = "heap_realloc_tests.rs"]
mod heap_realloc_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn memory() -> runtime::Memory<'static> {
        let mut m = runtime::Memory::leak_new(0x2000);
        m.null_page = false;
        m
    }

    // provenance: wine-data dlls/kernel32/tests/heap.c
    /// GlobalAlloc as Wine's kernelbase/memory.c: HeapAlloc on the process heap, so a size it
    /// can't give is NULL with ERROR_NOT_ENOUGH_MEMORY (kernel32/tests/heap.c checks that error
    /// for HeapAlloc's and GlobalAlloc's failures; it panicked); a fixed 0-byte block is 1
    /// byte; GMEM_ZEROINIT zeroes the block. (A growing heap's big blocks near 4 GB: heap.rs
    /// grows_by_segments.)
    #[test]
    fn global_alloc_full_heap_is_null() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::global_alloc_full_heap_is_null"),
            || {
                let mut ctx = crate::test_util::context();
                kernel32::init_state(0, 0..0);
                kernel32::lock().process_heap = Heap::new(0x9000, 0x2000);
                for size in [0x4000, 0xffff_f000, u32::MAX] {
                    kernel32::set_last_error(0);
                    assert_eq!(GlobalAlloc(&mut ctx, GMEM::ZEROINIT, size), 0, "{size:#x}");
                    assert_eq!(kernel32::last_error(), 8, "{size:#x}");
                }
                let z = GlobalAlloc(&mut ctx, GMEM::empty(), 0);
                assert_ne!(z, 0);
                assert_eq!(kernel32::lock().process_heap.size(&mut ctx.memory, z), 1);
                let a = GlobalAlloc(&mut ctx, GMEM::empty(), 0x40);
                assert!(crate::guest::fill(&mut ctx.memory, a, 0x40, 0x5a));
                GlobalFree(&mut ctx, crate::Ptr::new(a));
                let b = GlobalAlloc(&mut ctx, GMEM::ZEROINIT, 0x40);
                assert!(
                    crate::guest::bytes(&ctx.memory, b, 0x40)
                        .is_some_and(|x| x.iter().all(|&v| v == 0))
                );
            },
        );
    }

    /// GlobalReAlloc, Wine's kernel32/tests/heap.c test_GlobalAlloc 1727-1757 for a fixed
    /// block: GMEM_MODIFY returns the same handle (1735); GMEM_MODIFY | GMEM_MOVEABLE leaves
    /// the size as it was (1754), as a new moveable handle whose block is a copy (1741-1743);
    /// GMEM_MOVEABLE | GMEM_DISCARDABLE fails (1736); GMEM_MOVEABLE resizes (1753). A null
    /// handle is ERROR_INVALID_HANDLE (LocalReAlloc's last branch) instead of reading the block
    /// header at address -4.
    #[test]
    fn global_realloc_modify_and_null() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::global_realloc_modify_and_null"),
            || {
                let mut ctx = crate::test_util::context();
                kernel32::init_state(0, 0..0);
                kernel32::lock().process_heap = Heap::new(0x9000, 0x2000);
                let a = GlobalAlloc(&mut ctx, GMEM::empty(), 0x20);
                assert_ne!(a, 0);
                ctx.memory[a..][..0x20].fill(0x5a);
                assert_eq!(GlobalReAlloc(&mut ctx, a, 0x400, GMEM::MODIFY), a);
                let modify = GMEM::MODIFY | GMEM::MOVEABLE;
                let h = GlobalReAlloc(&mut ctx, a, 0x400, modify);
                assert_ne!(h, 0);
                // Windows copies the block into a new one (heap.c 1743, todo_wine on Wine,
                // whose entry keeps `a`): same size and bytes.
                let q = GlobalLock(&mut ctx, h);
                assert_ne!(q, 0);
                assert_ne!(q, a);
                assert_eq!(kernel32::lock().process_heap.size(&mut ctx.memory, q), 0x20);
                assert!(ctx.memory[q..][..0x20].iter().all(|&b| b == 0x5a));
                assert!(!GlobalUnlock(&mut ctx, h));
                assert_eq!(GlobalFree(&mut ctx, crate::Ptr::new(h)), 0);
                let a = GlobalAlloc(&mut ctx, GMEM::empty(), 0x20);
                assert_ne!(a, 0);
                ctx.memory[a..][..0x20].fill(0x5a);

                kernel32::set_last_error(0);
                assert_eq!(GlobalReAlloc(&mut ctx, 0, 0x40, GMEM::MOVEABLE), 0);
                assert_eq!(kernel32::last_error(), 6);
                let md = GMEM::MOVEABLE | GMEM::DISCARDABLE;
                assert_eq!(GlobalReAlloc(&mut ctx, a, 0x40, md), 0);
                assert_eq!(kernel32::last_error(), 87);

                let b = GlobalReAlloc(&mut ctx, a, 0x40, GMEM::MOVEABLE);
                assert_ne!(b, 0);
                assert!(ctx.memory[b..][..0x20].iter().all(|&x| x == 0x5a));

                // provenance: clean (Wine 12.0-rc1 run, deusex-web tools/wine_oracle/kernel32_oracle.c)
                // GMEM_ZEROINIT: the grown part is zero, the old bytes kept (Wine 12.0-rc1:
                // 16 -> 64 bytes kept the 0x5a bytes and zeroed the other 48; deusex-web
                // tools/wine_oracle/kernel32_oracle.c). Found by: mutation.
                ctx.memory[b..][..0x40].fill(0x5a);
                // Freed memory holding 0x77 for the grown block to land on.
                let d = GlobalAlloc(&mut ctx, GMEM::empty(), 0x100);
                ctx.memory[d..][..0x100].fill(0x77);
                assert_eq!(GlobalFree(&mut ctx, crate::Ptr::new(d)), 0);
                let c = GlobalReAlloc(&mut ctx, b, 0x80, GMEM::MOVEABLE | GMEM::ZEROINIT);
                assert_ne!(c, 0);
                assert!(ctx.memory[c..][..0x40].iter().all(|&x| x == 0x5a));
                assert!(ctx.memory[c + 0x40..][..0x40].iter().all(|&x| x == 0));
            },
        );
    }

    /// A full heap (one that can't grow) makes HeapAlloc and HeapReAlloc return NULL with
    /// ERROR_NOT_ENOUGH_MEMORY instead of panicking; HeapReAlloc leaves the block as it was.
    #[test]
    fn full_heap_returns_null() {
        let mut mem = memory();
        let heap = Heap::new(0x1000, 0x100);
        let flags = HEAP_FLAGS::empty();
        let a = heap_alloc(&heap, &mut mem, flags, 0x40);
        assert_ne!(a, 0);
        mem[a..][..0x40].fill(0x5a);
        kernel32::set_last_error(0);
        assert_eq!(heap_alloc(&heap, &mut mem, flags, 0x200), 0);
        assert_eq!(kernel32::last_error(), ERROR_NOT_ENOUGH_MEMORY);
        kernel32::set_last_error(0);
        assert_eq!(heap_realloc(&heap, &mut mem, flags, a, 0x200), 0);
        assert_eq!(kernel32::last_error(), ERROR_NOT_ENOUGH_MEMORY);
        assert_eq!(heap.size(&mut mem, a), 0x40);
        assert!(mem[a..][..0x40].iter().all(|&b| b == 0x5a));
    }

    /// HEAP_REALLOC_IN_PLACE_ONLY (_expand): the same size or a shrink keeps the block and
    /// HeapSize reports the new size, whether it stays within the block's 8-byte units or frees
    /// some of them; a growth within the block's 8-byte units keeps it too (Wine
    /// heap_resize_block). The freed tail is usable again.
    #[test]
    fn realloc_in_place_shrink_updates_size() {
        let mut mem = memory();
        let heap = Heap::new(0x1000, 0x400);
        let flags = HEAP_FLAGS::REALLOC_IN_PLACE_ONLY;
        let a = heap_alloc(&heap, &mut mem, HEAP_FLAGS::empty(), 100);
        let fence = heap_alloc(&heap, &mut mem, HEAP_FLAGS::empty(), 8);
        mem[a..][..100].fill(0x11);

        // provenance: clean (Wine 12.0-rc1 run, deusex-web tools/wine_oracle/kernel32_oracle.c)
        // A plain shrink, with and without HEAP_ZERO_MEMORY, keeps the first bytes and the new
        // size (Wine 12.0-rc1: deusex-web tools/wine_oracle/kernel32_oracle.c).
        for zero in [HEAP_FLAGS::empty(), HEAP_FLAGS::ZERO_MEMORY] {
            let p = heap_alloc(&heap, &mut mem, HEAP_FLAGS::empty(), 64);
            mem[p..][..64].fill(0x33);
            let q = heap_realloc(&heap, &mut mem, zero, p, 16);
            assert_ne!(q, 0);
            assert!(mem[q..][..16].iter().all(|&b| b == 0x33));
            assert_eq!(heap.size(&mut mem, q), 16);
            heap.free(&mut mem, q);
        }
        // The same size keeps the block (Wine 12.0-rc1: deusex-web
        // tools/wine_oracle/kernel32_oracle.c; found by mutation: > -> >= survived).
        assert_eq!(heap_realloc(&heap, &mut mem, flags, a, 100), a);
        assert_eq!(heap.size(&mut mem, a), 100);
        assert_eq!(heap_realloc(&heap, &mut mem, flags, a, 98), a);
        assert_eq!(heap.size(&mut mem, a), 98);
        assert_eq!(heap_realloc(&heap, &mut mem, flags, a, 10), a);
        assert_eq!(heap.size(&mut mem, a), 10);
        assert!(mem[a..][..10].iter().all(|&b| b == 0x11));
        // provenance: wine-informed dlls/ntdll/heap.c heap_resize_block
        // (A growth within the block's units: Wine's heap_resize_block keeps the block.)
        assert_eq!(heap_realloc(&heap, &mut mem, flags, a, 11), a);
        assert_eq!(heap.size(&mut mem, a), 11);

        // The 104 - 16 = 88 bytes freed between `a` and `fence` hold an 84-byte block.
        let b = heap_alloc(&heap, &mut mem, HEAP_FLAGS::empty(), 84);
        assert_eq!(b, a + 16);
        assert!(b + 84 <= fence);
        assert_eq!(heap.size(&mut mem, fence), 8);
        heap.free(&mut mem, a);
        heap.free(&mut mem, b);
        heap.free(&mut mem, fence);
    }

    /// H142: `HeapFree` must skip the process-global `USER_FLAGS` mutex when the heap has no
    /// padded (`HEAP_ADD_USER_INFO`) blocks, and must still clear `USER_FLAGS` when freeing the
    /// last padded block (`has_padded` read before `free_live`).
    #[test]
    fn h142_heap_free_skips_user_flags_when_unpadded_and_clears_when_padded() {
        crate::test_util::in_own_process_with_env(
            concat!(
                module_path!(),
                "::h142_heap_free_skips_user_flags_when_unpadded_and_clears_when_padded"
            ),
            &[
                ("THESEUS_THREADS", "parallel"),
                ("THESEUS_STRICT_LOCKS", "1"),
            ],
            || {
                use std::sync::{Arc, mpsc};
                use std::time::Duration;

                let mut ctx = crate::test_util::context_with(0x10_0000);
                kernel32::init_state(0, 0..0);
                kernel32::lock().process_heap = Heap::new(0x1_0000, 0x8_0000);
                let h = kernel32::lock().process_heap.addr;

                // 1. Unpadded block: HeapFree must NOT touch `USER_FLAGS` even while another
                // thread holds `USER_FLAGS` locked.
                let p = HeapAlloc(&mut ctx, h, HEAP_FLAGS::empty(), 64);
                assert_ne!(p, 0);

                let (held_tx, held_rx) = mpsc::channel();
                let (rel_tx, rel_rx) = mpsc::channel();
                let holder = std::thread::spawn(move || {
                    let _g = USER_FLAGS.lock().unwrap_or_else(|e| e.into_inner());
                    held_tx.send(()).unwrap();
                    let _ = rel_rx.recv_timeout(Duration::from_secs(15));
                });
                held_rx.recv().unwrap();

                let (done_tx, done_rx) = mpsc::channel();
                let freed = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let f2 = freed.clone();
                let wmem = ctx.memory.unsafe_clone();
                // Run HeapFree on a helper thread so we can detect blocking on USER_FLAGS
                // cleanly without hanging the test (H163: long 10s watchdog so a busy host
                // never flakes, while a blocked HeapFree still fails reliably).
                let worker = std::thread::spawn(move || {
                    let mut c = crate::test_util::context();
                    c.memory = wmem;
                    let ok = HeapFree(&mut c, h, 0, Ptr::new(p));
                    f2.store(ok, std::sync::atomic::Ordering::Release);
                    let _ = done_tx.send(());
                });
                let completed = done_rx.recv_timeout(Duration::from_secs(10)).is_ok();
                let _ = rel_tx.send(());
                holder.join().unwrap();
                worker.join().unwrap();
                assert!(
                    completed,
                    "H142: HeapFree on unpadded heap blocked on global USER_FLAGS mutex"
                );
                assert!(freed.load(std::sync::atomic::Ordering::Acquire));

                // 2. Padded block (only padded block in the heap): HeapFree must read `has_padded`
                // BEFORE `free_live` clears it and remove `(h, q)` from `USER_FLAGS`.
                let q = HeapAlloc(
                    &mut ctx,
                    h,
                    HEAP_FLAGS::ADD_USER_INFO | HEAP_FLAGS::USER_FLAG1,
                    64,
                );
                assert_ne!(q, 0);
                assert_eq!(
                    USER_FLAGS
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(&(h, q))
                        .copied(),
                    Some(HEAP_FLAGS::USER_FLAG1.bits())
                );
                assert!(HeapFree(&mut ctx, h, 0, Ptr::new(q)));
                assert!(
                    !USER_FLAGS
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .contains_key(&(h, q)),
                    "H142: HeapFree failed to remove freed padded block from USER_FLAGS"
                );
            },
        );
    }

    /// H143: `HeapLock` must mutually exclude concurrent `HeapAlloc` / `HeapFree` from other
    /// threads with no TOCTOU window between `LOCKED_HEAPS` and the per-heap guard.
    #[test]
    fn h143_heap_lock_excludes_concurrent_alloc_and_free() {
        crate::test_util::in_own_process_with_env(
            concat!(
                module_path!(),
                "::h143_heap_lock_excludes_concurrent_alloc_and_free"
            ),
            &[
                ("THESEUS_THREADS", "parallel"),
                ("THESEUS_STRICT_LOCKS", "1"),
            ],
            || {
                use std::sync::{
                    Arc, Barrier,
                    atomic::{AtomicBool, AtomicU32, Ordering},
                };
                use std::time::{Duration, Instant};

                let mut ctx = crate::test_util::context_with(0x20_0000);
                kernel32::init_state(0, 0..0);
                kernel32::lock().process_heap = Heap::new(0x2_0000, 0x18_0000);
                let h = kernel32::lock().process_heap.addr;

                // Share the guest memory buffer across threads.
                let stop = Arc::new(AtomicBool::new(false));
                let done = Arc::new(AtomicBool::new(false));
                const WORKERS: usize = 4;
                let barrier = Arc::new(Barrier::new(WORKERS + 1));

                // The watchdog looks for a round that never comes, not at how long the rounds
                // take together: the lock lets waiters pass each other, as Windows' critical
                // section does, so on a loaded host 2000 rounds take many seconds (3582).
                let rounds = Arc::new(AtomicU32::new(0));
                let ops = Arc::new(AtomicU32::new(0));
                let (wd_done, wd_rounds, wd_ops) = (done.clone(), rounds.clone(), ops.clone());
                std::thread::spawn(move || {
                    let mut seen = (0, wd_ops.load(Ordering::Relaxed), Instant::now());
                    while !wd_done.load(Ordering::Acquire) {
                        let round = wd_rounds.load(Ordering::Relaxed);
                        if round != seen.0 {
                            seen = (round, wd_ops.load(Ordering::Relaxed), Instant::now());
                        } else if seen.2.elapsed() > Duration::from_secs(60) {
                            eprintln!(
                                "H143: no HeapLock round after round {round} for 60 s, in which the workers did {} rounds",
                                wd_ops.load(Ordering::Relaxed).wrapping_sub(seen.1)
                            );
                            std::process::abort();
                        }
                        std::thread::sleep(Duration::from_millis(20));
                    }
                });

                let mut workers = Vec::with_capacity(WORKERS);
                for w in 0..WORKERS {
                    let wmem = ctx.memory.unsafe_clone();
                    let s2 = stop.clone();
                    let b2 = barrier.clone();
                    let ops = ops.clone();
                    workers.push(std::thread::spawn(move || {
                        let mut c2 = crate::test_util::context();
                        c2.memory = wmem;
                        c2.thread_id = (w + 2) as u32;
                        b2.wait();
                        while !s2.load(Ordering::Relaxed) {
                            let p = HeapAlloc(&mut c2, h, HEAP_FLAGS::empty(), 256);
                            assert_ne!(p, 0);
                            assert!(HeapFree(&mut c2, h, 0, Ptr::new(p)));
                            ops.fetch_add(1, Ordering::Relaxed);
                        }
                    }));
                }

                ctx.thread_id = 1;
                barrier.wait();
                for iter in 0..2000u32 {
                    assert!(HeapLock(&mut ctx, h));
                    let (alloc0, _) = locked(h).unwrap().summary(&mut ctx.memory);
                    std::thread::yield_now();
                    let (alloc1, _) = locked(h).unwrap().summary(&mut ctx.memory);
                    assert!(HeapUnlock(&mut ctx, h));
                    assert_eq!(
                        alloc0, alloc1,
                        "H143 mutual exclusion violated on iter {iter}: allocated bytes changed from {alloc0} to {alloc1} while HeapLock was held"
                    );
                    rounds.store(iter + 1, Ordering::Relaxed);
                }

                stop.store(true, Ordering::Relaxed);
                for w in workers {
                    w.join().unwrap();
                }
                done.store(true, Ordering::Release);
            },
        );
    }
}

#[cfg(test)]
mod invalid_handle_tests {
    use super::*;
    use crate::{kernel32, test_util::context};

    /// Wine's heap.c border cases: NULL frees under any handle, NULL reallocs to NULL, and a
    /// handle that isn't a heap fails (it panicked).
    #[test]
    fn heap_functions_refuse_unknown_handles() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::heap_functions_refuse_unknown_handles"),
            body,
        );
    }

    fn body() {
        let mut ctx = context();
        kernel32::init_state(0, 0..0);
        kernel32::lock().process_heap = Heap::new(0x9000, 0x2000);
        let bad: HANDLE = 0x7ff0_0000;
        assert!(HeapFree(&mut ctx, 0, 0, Ptr::new(0)));
        assert_eq!(
            HeapReAlloc(&mut ctx, bad, HEAP_FLAGS::empty(), Ptr::new(0), 1),
            0
        );
        assert!(!HeapFree(&mut ctx, bad, 0, Ptr::new(0x1000)));
        assert_eq!(kernel32::last_error(), ERROR_INVALID_PARAMETER);
        assert_eq!(HeapAlloc(&mut ctx, bad, HEAP_FLAGS::empty(), 16), 0);
        assert_eq!(kernel32::last_error(), ERROR_INVALID_HANDLE);
        assert_eq!(
            HeapReAlloc(&mut ctx, bad, HEAP_FLAGS::empty(), Ptr::new(0x1000), 1),
            0
        );
        assert_eq!(HeapSize(&mut ctx, bad, 0, Ptr::new(0x1000)), u32::MAX);
        assert!(!HeapDestroy(&mut ctx, bad));
        assert_eq!(kernel32::last_error(), ERROR_INVALID_HANDLE);
    }
}

/// HeapSummary: the bytes allocated (the live blocks' sizes, as HeapSize reports them) and the
/// heap's memory into the caller's HEAP_SUMMARY, whose cb must be its exact size (20 bytes on
/// 32-bit: else FALSE, ERROR_INVALID_PARAMETER). The whole of the heap's memory counts as
/// committed and reserved here (cbCommitted = cbReserved = cbMaxReserve; Windows commits as
/// the heap fills). A handle that isn't a heap: FALSE, ERROR_INVALID_HANDLE (Wine's HeapLock
/// fails it).
// provenance: wine-informed dlls/kernelbase/memory.c HeapSummary
// Wine: dlls/kernelbase/memory.c HeapSummary (cb checked first; HeapWalk sums cbData of the busy
// entries and the regions' committed/uncommitted sizes; cbMaxReserve = cbReserved)
#[win32_derive::dllexport(nolock)]
pub fn HeapSummary(ctx: &mut Context, hHeap: HANDLE, dwFlags: u32, lpSummary: u32) -> bool {
    const HEAP_SUMMARY_SIZE: u32 = 20;
    let _ = dwFlags;
    let Some(cb) = crate::guest::bytes(&ctx.memory, lpSummary, 4)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
    else {
        crate::guest::bad_pointer("HeapSummary", lpSummary);
        return false;
    };
    if cb != HEAP_SUMMARY_SIZE {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(heap) = usable(hHeap) else {
        kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    let (allocated, total) = heap.summary(&mut ctx.memory);
    drop(heap);
    crate::faked::faked!(
        "kernel32",
        "HeapSummary: the heap's whole memory is reported committed (cbCommitted = cbReserved)"
    );
    let clamp = |n: u64| u32::try_from(n).unwrap_or(u32::MAX);
    let mut out = Vec::with_capacity(16);
    for v in [clamp(allocated), clamp(total), clamp(total), clamp(total)] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    if !crate::guest::write_bytes(&mut ctx.memory, lpSummary.wrapping_add(4), &out) {
        crate::guest::bad_pointer("HeapSummary", lpSummary);
        return false;
    }
    true
}

/// HeapWalk: the heap's next entry after the PROCESS_HEAP_ENTRY at `lpEntry` (lpData NULL: the
/// first), written back over it (heap::walk has the order); FALSE with ERROR_NO_MORE_ITEMS
/// past the last. A NULL entry: ERROR_INVALID_PARAMETER; a handle that isn't a heap:
/// ERROR_INVALID_HANDLE. Region (the entry's union) is written for a region and otherwise
/// passed through, as Wine's kernelbase copies it both ways.
// provenance: wine-informed dlls/kernelbase/memory.c HeapWalk
// Wine: dlls/kernelbase/memory.c HeapWalk (PROCESS_HEAP_* <-> RTL_HEAP_ENTRY_* flags),
// dlls/ntdll/heap.c RtlWalkHeap (STATUS_INVALID_HANDLE, STATUS_NO_MORE_ENTRIES)
#[win32_derive::dllexport(nolock)]
pub fn HeapWalk(ctx: &mut Context, hHeap: HANDLE, lpEntry: u32) -> bool {
    if lpEntry == 0 {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    // PROCESS_HEAP_ENTRY (mingw's minwinbase.h declaration): lpData, cbData, cbOverhead,
    // iRegionIndex, wFlags, then the union; 28 bytes. A 64-bit program's is 40: lpData is 8
    // bytes (wFlags at 14, the union at 16), and so are Region's two block pointers.
    let long = ctx.cpu.long_mode();
    let head_len = if long { 16 } else { 12 };
    let Some(head) = crate::guest::bytes(&ctx.memory, lpEntry, head_len).map(|b| b.to_vec()) else {
        crate::guest::bad_pointer("HeapWalk", lpEntry);
        return false;
    };
    let word = |i: usize| {
        head.get(i..i.saturating_add(4))
            .and_then(|b| b.try_into().ok())
            .map_or(0, u32::from_le_bytes)
    };
    let data = word(0);
    let flags = (word(head_len.saturating_sub(4)) >> 16) as u16;
    let Some(heap) = usable(hHeap) else {
        // (Not ERROR_NO_MORE_ITEMS for a damaged heap: that is a walk that reached the end.)
        kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    let next = heap.walk(&ctx.memory, data, flags);
    drop(heap);
    let e = match next {
        Ok(e) => e,
        Err(error) => {
            kernel32::set_last_error(error);
            return false;
        }
    };
    let mut out = Vec::with_capacity(40);
    out.extend_from_slice(&e.data.to_le_bytes());
    if long {
        out.extend_from_slice(&[0u8; 4]); // lpData's upper half
    }
    out.extend_from_slice(&e.size.to_le_bytes());
    out.push(e.overhead);
    out.push(e.region_index);
    out.extend_from_slice(&e.flags.to_le_bytes());
    if let Some([committed, uncommitted, first, last]) = e.region {
        out.extend_from_slice(&committed.to_le_bytes());
        out.extend_from_slice(&uncommitted.to_le_bytes());
        for block in [first, last] {
            out.extend_from_slice(&block.to_le_bytes());
            if long {
                out.extend_from_slice(&[0u8; 4]);
            }
        }
    }
    if !crate::guest::write_bytes(&mut ctx.memory, lpEntry, &out) {
        crate::guest::bad_pointer("HeapWalk", lpEntry);
        return false;
    }
    true
}

/// RtlWalkHeap helper for ntdll: walks `hHeap` using the undocumented 28-byte `rtl_heap_entry`
/// layout and RTL_HEAP_ENTRY_* flags.
// Wine: dlls/ntdll/heap.c RtlWalkHeap, dlls/kernelbase/memory.c HeapWalk
pub(crate) fn rtl_walk_heap(ctx: &mut Context, hHeap: HANDLE, entry_ptr: u32) -> u32 {
    const STATUS_SUCCESS: u32 = 0;
    const STATUS_INVALID_HANDLE: u32 = 0xc000_0008;
    const STATUS_INVALID_PARAMETER: u32 = 0xc000_000d;
    const STATUS_NO_MORE_ENTRIES: u32 = 0x8000_001a;
    const RTL_BUSY: u16 = 0x0001;
    const RTL_REGION: u16 = 0x0002;
    const RTL_BLOCK: u16 = 0x0010;
    const RTL_UNCOMMITTED: u16 = 0x1000;
    const RTL_COMMITTED: u16 = 0x4000;

    if entry_ptr == 0 {
        return STATUS_INVALID_PARAMETER;
    }
    // rtl_heap_entry: lpData, cbData (a SIZE_T), cbOverhead, iRegionIndex, wFlags, then the
    // union; a 64-bit caller's lpData and cbData are 8 bytes each and the union is at 24
    // (testdata/heap_info64.w64.wine.txt, "RtlWalkHeap ... after the address").
    let long = ctx.cpu.long_mode();
    let (head_len, flags_at) = if long { (20, 18_usize) } else { (12, 10) };
    let Some(head) = crate::guest::bytes(&ctx.memory, entry_ptr, head_len).map(|b| b.to_vec())
    else {
        return STATUS_INVALID_PARAMETER;
    };
    let word = |i: usize| {
        head.get(i..i.saturating_add(4))
            .and_then(|b| b.try_into().ok())
            .map_or(0, u32::from_le_bytes)
    };
    let data = word(0);
    let rtl_in = (word(flags_at.saturating_sub(2)) >> 16) as u16;
    let mut proc_flags = 0u16;
    if rtl_in & RTL_BUSY != 0 {
        proc_flags |= 0x0004; // PROCESS_HEAP_ENTRY_BUSY
    }
    if rtl_in & RTL_REGION != 0 {
        proc_flags |= 0x0001; // PROCESS_HEAP_REGION
    }
    if rtl_in & RTL_UNCOMMITTED != 0 {
        proc_flags |= 0x0002; // PROCESS_HEAP_UNCOMMITTED_RANGE
    }
    let Some(heap) = usable(hHeap) else {
        return STATUS_INVALID_HANDLE;
    };
    let next = heap.walk(&ctx.memory, data, proc_flags);
    drop(heap);
    let e = match next {
        Ok(e) => e,
        Err(259) => return STATUS_NO_MORE_ENTRIES,
        Err(_) => return STATUS_INVALID_PARAMETER,
    };
    let rtl_flags = if e.flags & 0x0004 != 0 {
        RTL_COMMITTED | RTL_BLOCK | RTL_BUSY
    } else if e.flags & 0x0001 != 0 {
        RTL_REGION
    } else if e.flags & 0x0002 != 0 {
        RTL_UNCOMMITTED
    } else {
        0
    };
    let mut out = Vec::with_capacity(48);
    // lpData and cbData, with their upper halves for a 64-bit caller.
    for v in [e.data, e.size] {
        out.extend_from_slice(&v.to_le_bytes());
        if long {
            out.extend_from_slice(&[0u8; 4]);
        }
    }
    out.push(e.overhead);
    out.push(e.region_index);
    out.extend_from_slice(&rtl_flags.to_le_bytes());
    if let Some([committed, uncommitted, first, last]) = e.region {
        if long {
            out.extend_from_slice(&[0u8; 4]); // up to the union's alignment
        }
        out.extend_from_slice(&committed.to_le_bytes());
        out.extend_from_slice(&uncommitted.to_le_bytes());
        for block in [first, last] {
            out.extend_from_slice(&block.to_le_bytes());
            if long {
                out.extend_from_slice(&[0u8; 4]);
            }
        }
    }
    if !crate::guest::write_bytes(&mut ctx.memory, entry_ptr, &out) {
        return STATUS_INVALID_PARAMETER;
    }
    STATUS_SUCCESS
}

/// RtlGetUserInfoHeap helper for ntdll.
// Wine: dlls/ntdll/heap.c RtlGetUserInfoHeap
pub(crate) fn rtl_get_user_info_heap(
    ctx: &mut Context,
    handle: HANDLE,
    _flags: u32,
    ptr: u32,
    user_value_ptr: u32,
    user_flags_ptr: u32,
) -> bool {
    if user_flags_ptr != 0 {
        let _ = crate::guest::write_bytes(&mut ctx.memory, user_flags_ptr, &0u32.to_le_bytes());
    }
    let Some(heap) = locked(handle) else {
        return true;
    };
    if !heap.is_live(&ctx.memory, ptr) {
        drop(heap);
        if user_value_ptr != 0 {
            let _ = crate::guest::write_bytes(&mut ctx.memory, user_value_ptr, &0u32.to_le_bytes());
        }
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let padded = heap.is_padded(ptr);
    let size = if padded {
        heap.size(&mut ctx.memory, ptr)
    } else {
        0
    };
    let heap_addr = heap.addr;
    drop(heap);
    if !padded {
        return true;
    }
    let uflags = USER_FLAGS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&(heap_addr, ptr))
        .copied()
        .unwrap_or(0);
    if user_flags_ptr != 0 {
        let _ = crate::guest::write_bytes(
            &mut ctx.memory,
            user_flags_ptr,
            &(uflags & HEAP_USER_FLAGS_MASK).to_le_bytes(),
        );
    }
    if user_value_ptr != 0 {
        let val_addr = ptr.wrapping_add(size).wrapping_add(4);
        let val = crate::guest::bytes(&ctx.memory, val_addr, 4)
            .and_then(|b| b.try_into().ok())
            .map_or(0, u32::from_le_bytes);
        let _ = crate::guest::write_bytes(&mut ctx.memory, user_value_ptr, &val.to_le_bytes());
    }
    true
}

/// RtlSetUserValueHeap helper for ntdll.
// Wine: dlls/ntdll/heap.c RtlSetUserValueHeap
pub(crate) fn rtl_set_user_value_heap(
    ctx: &mut Context,
    handle: HANDLE,
    _flags: u32,
    ptr: u32,
    user_value: u32,
) -> bool {
    let Some(heap) = locked(handle) else {
        return true;
    };
    if !heap.is_live(&ctx.memory, ptr) || !heap.is_padded(ptr) {
        return false;
    }
    let size = heap.size(&mut ctx.memory, ptr);
    drop(heap);
    let val_addr = ptr.wrapping_add(size).wrapping_add(4);
    crate::guest::write_bytes(&mut ctx.memory, val_addr, &user_value.to_le_bytes())
}

/// RtlSetUserFlagsHeap helper for ntdll.
// Wine: dlls/ntdll/heap.c RtlSetUserFlagsHeap
pub(crate) fn rtl_set_user_flags_heap(
    ctx: &mut Context,
    handle: HANDLE,
    _flags: u32,
    ptr: u32,
    clear: u32,
    set: u32,
) -> bool {
    if (clear | set) & !HEAP_USER_FLAGS_MASK != 0 {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(heap) = locked(handle) else {
        return true;
    };
    if !heap.is_live(&ctx.memory, ptr) || !heap.is_padded(ptr) {
        return false;
    }
    let heap_addr = heap.addr;
    drop(heap);
    let mut map = USER_FLAGS.lock().unwrap_or_else(|e| e.into_inner());
    let entry = map.entry((heap_addr, ptr)).or_insert(0);
    *entry = (*entry & !clear) | set;
    true
}

/// HEAP_INFORMATION_CLASS HeapCompatibilityInformation.
const HEAP_COMPATIBILITY_INFORMATION: u32 = 0;

/// HeapQueryInformation(HeapCompatibilityInformation): the heap's 0, or 2 once its LFH is on
/// (Heap::compat_info), with the size 4 at `ReturnLength` when given; a buffer under 4 bytes is
/// ERROR_INSUFFICIENT_BUFFER, a handle that isn't a heap ERROR_NOACCESS (Wine's
/// STATUS_ACCESS_VIOLATION), another class ERROR_INVALID_PARAMETER (STATUS_INVALID_INFO_CLASS:
/// Wine implements no other).
// provenance: wine-informed dlls/ntdll/heap.c RtlQueryHeapInformation
// Wine: dlls/kernelbase/memory.c HeapQueryInformation, dlls/ntdll/heap.c RtlQueryHeapInformation
#[win32_derive::dllexport(nolock)]
pub fn HeapQueryInformation(
    ctx: &mut Context,
    HeapHandle: HANDLE,
    HeapInformationClass: u32,
    HeapInformation: u32,
    HeapInformationLength: crate::Uptr,
    ReturnLength: u32,
) -> bool {
    if heap_information_absent("HeapQueryInformation") {
        return false;
    }
    if HeapInformationClass != HEAP_COMPATIBILITY_INFORMATION {
        log::warn!("HeapQueryInformation: class {HeapInformationClass} not implemented (Wine's)");
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(info) = usable(HeapHandle).map(|heap| heap.compat_info()) else {
        kernel32::set_last_error(998); // ERROR_NOACCESS
        return false;
    };
    // ReturnLength is a PSIZE_T.
    if ReturnLength != 0 && !crate::guest::write_ptr(ctx, ReturnLength, 4) {
        crate::guest::bad_pointer("HeapQueryInformation", ReturnLength);
        return false;
    }
    if HeapInformationLength.0 < 4 {
        kernel32::set_last_error(122); // ERROR_INSUFFICIENT_BUFFER
        return false;
    }
    if !crate::guest::write_bytes(&mut ctx.memory, HeapInformation, &info.to_le_bytes()) {
        crate::guest::bad_pointer("HeapQueryInformation", HeapInformation);
        return false;
    }
    true
}

/// Windows 9x has neither HeapQueryInformation nor HeapSetInformation (MS docs: minimum client
/// Windows XP): a program calling one there wouldn't load (or GetProcAddress gives NULL). The
/// exports don't depend on the reported version here, so they fail with
/// ERROR_CALL_NOT_IMPLEMENTED, as 9x kernel32's NT-only stubs do.
fn heap_information_absent(name: &str) -> bool {
    const VER_PLATFORM_WIN32_NT: u32 = 2;
    if super::osversion::rtl_version().platform == VER_PLATFORM_WIN32_NT {
        return false;
    }
    crate::faked::hit_dyn(
        "differs",
        "kernel32",
        &format!(
            "{name} on Windows 9x: fails ERROR_CALL_NOT_IMPLEMENTED (the export didn't exist there)"
        ),
    );
    kernel32::set_last_error(120); // ERROR_CALL_NOT_IMPLEMENTED
    true
}

/// HeapSetInformation: HeapCompatibilityInformation as Heap::set_compat_info (a buffer under 4
/// bytes ERROR_INSUFFICIENT_BUFFER, a handle that isn't a heap ERROR_INVALID_HANDLE); any other
/// class (HeapEnableTerminationOnCorruption, which CRTs set on the NULL heap) succeeds doing
/// nothing, as Wine's.
// provenance: wine-informed dlls/ntdll/heap.c RtlSetHeapInformation
// Wine: dlls/kernelbase/memory.c HeapSetInformation, dlls/ntdll/heap.c RtlSetHeapInformation
// (FIXME "HEAP_INFORMATION_CLASS %u not implemented!" -> STATUS_SUCCESS)
#[win32_derive::dllexport(nolock)]
pub fn HeapSetInformation(
    ctx: &mut Context,
    HeapHandle: HANDLE,
    HeapInformationClass: u32,
    HeapInformation: u32,
    #[size_t] HeapInformationLength: u32,
) -> bool {
    if heap_information_absent("HeapSetInformation") {
        return false;
    }
    if HeapInformationClass != HEAP_COMPATIBILITY_INFORMATION {
        crate::faked::faked!(
            "kernel32",
            "HeapSetInformation: classes other than HeapCompatibilityInformation (HeapEnableTerminationOnCorruption...) succeed doing nothing (Wine's)"
        );
        return true;
    }
    if HeapInformationLength < 4 {
        kernel32::set_last_error(122); // ERROR_INSUFFICIENT_BUFFER
        return false;
    }
    let Some(value) = crate::guest::bytes(&ctx.memory, HeapInformation, 4)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
    else {
        crate::guest::bad_pointer("HeapSetInformation", HeapInformation);
        return false;
    };
    let Some(heap) = usable(HeapHandle) else {
        kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    match heap.set_compat_info(value) {
        Ok(()) => true,
        Err(error) => {
            kernel32::set_last_error(error);
            false
        }
    }
}
