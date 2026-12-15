// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use runtime::Context;

use crate::{
    Ptr,
    dllexport::win32flags,
    heap::Heap,
    kernel32::{self, HANDLE, lock},
};

win32flags! {
    pub struct HEAP_FLAGS {
        const NO_SERIALIZE        = 0x01;
        const GENERATE_EXCEPTIONS = 0x04;
        const ZERO_MEMORY         = 0x08;
        const REALLOC_IN_PLACE_ONLY = 0x10;
        const ADD_USER_INFO       = 0x100;
    }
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
fn alloc_failed(api: &str, heap: &Heap, flags: HEAP_FLAGS, bytes: u32) {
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

/// HeapAlloc on `heap`: the block, or 0 (NULL) when the heap is full.
fn heap_alloc(heap: &Heap, mem: &mut runtime::Memory, flags: HEAP_FLAGS, bytes: u32) -> u32 {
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
    // (The heap's block is guest memory: a range outside it is a heap bug, failed as a full heap.)
    if flags.contains(HEAP_FLAGS::ZERO_MEMORY) && !crate::guest::fill(mem, addr, bytes as usize, 0)
    {
        log::error!("HeapAlloc: block {addr:#x}+{bytes:#x} isn't guest memory");
        heap.free(mem, addr);
        alloc_failed("HeapAlloc", heap, flags, bytes);
        return 0;
    }
    addr
}

// Wine: dlls/ntdll/heap.c RtlAllocateHeap. A handle that isn't a heap: NULL with
// ERROR_INVALID_HANDLE (Windows and Wine read through it and crash).
#[win32_derive::dllexport]
pub fn HeapAlloc(ctx: &mut Context, hHeap: HANDLE, dwFlags: HEAP_FLAGS, dwBytes: u32) -> u32 {
    let state = kernel32::lock();
    let Some(heap) = state.heap(hHeap) else {
        kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    };
    heap_alloc(heap, &mut ctx.memory, dwFlags, dwBytes)
}

#[win32_derive::dllexport]
pub fn HeapCreate(
    ctx: &mut Context,
    flOptions: u32, /* HEAP_FLAGS */
    dwInitialSize: u32,
    dwMaximumSize: u32,
) -> HANDLE {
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
    .with_create_flags(flOptions & 0x1 != 0); // HEAP_NO_SERIALIZE
    kernel32::lock().heaps.insert(addr, heap);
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
#[win32_derive::dllexport]
pub fn GetProcessHeaps(ctx: &mut Context, NumberOfHeaps: u32, ProcessHeaps: u32) -> u32 {
    let list: Vec<u32> = {
        let state = kernel32::lock();
        let mut others: Vec<u32> = state.heaps.keys().copied().collect();
        others.sort_unstable();
        std::iter::once(state.process_heap.addr)
            .chain(others)
            .collect()
    };
    let total = list.len() as u32;
    if total <= NumberOfHeaps {
        for (i, h) in list.iter().enumerate() {
            ctx.memory
                .write::<u32>(ProcessHeaps.wrapping_add(4u32.wrapping_mul(i as u32)), *h);
        }
    }
    total
}

/// The heap's handle stops working; its memory isn't given back (a mapping stays reserved).
// Wine: dlls/kernelbase/memory.c HeapDestroy, dlls/ntdll/heap.c RtlDestroyHeap: the process
// heap can't be destroyed, nor a handle that isn't a heap (FALSE, ERROR_INVALID_HANDLE).
#[win32_derive::dllexport]
pub fn HeapDestroy(_ctx: &mut Context, hHeap: HANDLE) -> bool {
    let mut state = kernel32::lock();
    if let Some(heap) = state.heaps.remove(&hHeap) {
        drop(state);
        // VirtualQuery no longer reports HeapCreate's reservation, nor the segments it grew.
        super::vprot::released(hHeap);
        for (segment, _) in heap.segments() {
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

#[win32_derive::dllexport]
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
    let state = kernel32::lock();
    let Some(heap) = state.heap(hHeap) else {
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

#[win32_derive::dllexport]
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
    let state = kernel32::lock();
    let Some(heap) = state.heap(hHeap) else {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    };
    // RtlFreeHeap -> unsafe_block_from_ptr: a pointer that isn't a live block of the heap (a
    // stray one, or one freed already: freeing it again would put it in its bin twice and hand
    // it out twice, issue 1813) is FALSE, ERROR_INVALID_PARAMETER, and nothing is freed.
    if !heap.is_live(&ctx.memory, lpMem.addr) {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    heap.free(&mut ctx.memory, lpMem.addr);
    true
}

/// HeapReAlloc on `heap`: the (maybe moved) block, or 0 (NULL) with the block left as it was.
fn heap_realloc(
    heap: &Heap,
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
        kernel32::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    let old_size = heap.size(mem, addr);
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
                    bytes.saturating_sub(old_size) as usize,
                    0,
                ) {
                    log::error!("HeapReAlloc: block {addr:#x}+{bytes:#x} isn't guest memory");
                }
            }
            return addr;
        }
        heap.shrink(mem, addr, bytes);
        return addr;
    }
    // Wine: dlls/ntdll/heap.c RtlReAllocateHeap -> heap_resize_block: a shrink stays in place
    // whatever the flags (kernel32 tests heap.c 307-314 free the old pointer after a realloc to
    // 0 bytes).
    if bytes <= old_size {
        heap.shrink(mem, addr, bytes);
        return addr;
    }
    // A moving growth allocates anew, so a large block on a fixed heap is refused as HeapAlloc's
    // (Wine: RtlReAllocateHeap falls back to heap_allocate_large, whose allocate_region refuses a
    // heap that isn't growable; ntdll/heap.c 2206, 2251).
    if !heap.growable() && is_large_block(bytes) {
        alloc_failed("HeapReAlloc", heap, flags, bytes);
        return 0;
    }
    let Some(new_addr) = heap.try_alloc(mem, bytes) else {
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
        && !crate::guest::fill(
            mem,
            new_addr.wrapping_add(old_size),
            bytes.saturating_sub(old_size) as usize,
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
    heap.free(mem, addr);
    new_addr
}

#[win32_derive::dllexport]
pub fn HeapReAlloc(
    ctx: &mut Context,
    hHeap: HANDLE,
    dwFlags: HEAP_FLAGS,
    lpMem: Ptr<()>,
    dwBytes: u32,
) -> u32 {
    // Wine: dlls/ntdll/heap.c RtlReAllocateHeap: NULL gives NULL; a handle that isn't a heap,
    // NULL with ERROR_INVALID_HANDLE.
    if lpMem.addr == 0 {
        return 0;
    }
    let state = kernel32::lock();
    let Some(heap) = state.heap(hHeap) else {
        kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    };
    heap_realloc(heap, &mut ctx.memory, dwFlags, lpMem.addr, dwBytes)
}

impl kernel32::State {
    /// The heap behind a heap handle: one from HeapCreate, or the process heap.
    /// None for a handle that is neither.
    pub fn heap(&self, hHeap: HANDLE) -> Option<&Heap> {
        if hHeap == self.process_heap.addr {
            return Some(&self.process_heap);
        }
        self.heaps.get(&hHeap)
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

// Wine: dlls/kernelbase/memory.c GlobalAlloc, LocalAlloc: a fixed block is HeapAlloc on the
// process heap (GMEM_ZEROINIT: HEAP_ZERO_MEMORY), and a fixed 0-byte GlobalAlloc is 1 byte. A
// size the heap can't give: NULL with ERROR_NOT_ENOUGH_MEMORY (kernel32/tests/heap.c), as
// heap_alloc fails (it panicked on the full heap, then sliced past the memory).
#[win32_derive::dllexport]
pub fn GlobalAlloc(ctx: &mut Context, uFlags: GMEM, dwBytes: u32) -> u32 {
    // Movable memory is a plain pointer here too (GlobalLock returns the handle, which is the
    // pointer); it is recorded as moveable (see MOVEABLE).
    let flags = if uFlags.contains(GMEM::ZEROINIT) {
        HEAP_FLAGS::ZERO_MEMORY
    } else {
        HEAP_FLAGS::empty()
    };
    let bytes = if !uFlags.contains(GMEM::MOVEABLE) && dwBytes == 0 {
        1
    } else {
        dwBytes
    };
    let state = lock();
    let p = heap_alloc(&state.process_heap, &mut ctx.memory, flags, bytes);
    if p != 0 {
        if uFlags.contains(GMEM::MOVEABLE) {
            moveable_alloc(p);
        } else {
            moveable_free(p); // (an address a freed moveable block had)
        }
    }
    p
}

/// The blocks allocated moveable (GMEM_MOVEABLE, LMEM_MOVEABLE) and their lock counts. Their
/// handles are their pointers here, but Wine reallocates an unlocked moveable block wherever it
/// fits, and only a fixed block or a locked moveable one in place (dlls/kernelbase/memory.c
/// LocalReAlloc 1207-1210 and 1225), so the kind is kept per block.
static MOVEABLE: std::sync::Mutex<std::collections::BTreeMap<u32, u32>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

fn moveable() -> std::sync::MutexGuard<'static, std::collections::BTreeMap<u32, u32>> {
    MOVEABLE.lock().unwrap_or_else(|e| e.into_inner())
}

/// `p` was allocated moveable (unlocked).
pub(crate) fn moveable_alloc(p: u32) {
    moveable().insert(p, 0);
}

/// Forget every moveable block (a new process state: init_state).
pub(crate) fn moveable_reset() {
    moveable().clear();
}

/// `p` is a live moveable block's handle (GlobalFree forgets it): how ole32's HGLOBAL streams
/// see a handle the caller freed under them (Wine: GlobalLock of it is NULL).
pub(crate) fn is_moveable(p: u32) -> bool {
    moveable().contains_key(&p)
}

/// `p` was freed (or reused for a fixed block): no longer a moveable block.
pub(crate) fn moveable_free(p: u32) {
    moveable().remove(&p);
}

// Wine: dlls/kernelbase/memory.c GlobalFree (LocalFree)
#[win32_derive::dllexport]
pub fn GlobalFree(ctx: &mut Context, hMem: Ptr<()>) -> u32 {
    lock().process_heap.free(&mut ctx.memory, hMem.addr);
    moveable_free(hMem.addr);
    0 // success
}

/// GlobalReAlloc, as Wine's LocalReAlloc: GMEM_MODIFY changes only the block's flags (none are
/// kept here) and returns the handle as it is; GMEM_DISCARDABLE without it is
/// ERROR_INVALID_PARAMETER; a null handle is ERROR_INVALID_HANDLE. A fixed block, or a locked
/// moveable one (MOVEABLE), is reallocated in place unless GMEM_MOVEABLE is given (NULL with
/// ERROR_NOT_ENOUGH_MEMORY when it can't be); an unlocked moveable block may move. A moved
/// moveable block's handle is its new pointer (Wine keeps the handle: here handle = pointer).
#[win32_derive::dllexport]
pub fn GlobalReAlloc(ctx: &mut Context, hMem: u32, dwBytes: u32, uFlags: GMEM) -> u32 {
    const ERROR_INVALID_HANDLE: u32 = 6;
    const ERROR_INVALID_PARAMETER: u32 = 87;
    if hMem == 0 {
        kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return 0;
    }
    // Wine: dlls/kernel32/heap.c GlobalReAlloc -> kernelbase/memory.c LocalReAlloc: with
    // GMEM_MODIFY a fixed block's handle comes back as it was.
    if uFlags.contains(GMEM::MODIFY) {
        if uFlags.contains(GMEM::MOVEABLE) {
            // Wine makes the fixed block moveable here: a new handle whose GlobalLock is the
            // block. Every block is fixed here (GlobalAlloc), so the handle stays the pointer.
            crate::faked::faked!(
                "kernel32",
                "GlobalReAlloc(GMEM_MODIFY | GMEM_MOVEABLE): the block stays fixed (Wine: a new moveable handle)"
            );
        }
        return hMem;
    }
    if uFlags.contains(GMEM::DISCARDABLE) {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let mut flags = if uFlags.contains(GMEM::ZEROINIT) {
        HEAP_FLAGS::ZERO_MEMORY
    } else {
        HEAP_FLAGS::empty()
    };
    // Wine: dlls/kernelbase/memory.c LocalReAlloc 1207-1210 and 1225: without LMEM_MOVEABLE a
    // fixed block, or a locked moveable one, is reallocated in place only
    // (HEAP_REALLOC_IN_PLACE_ONLY), NULL with ERROR_NOT_ENOUGH_MEMORY when it can't be
    // (issue 1133); an unlocked moveable block may move.
    let locks = moveable().get(&hMem).copied();
    if !uFlags.contains(GMEM::MOVEABLE) && locks.is_none_or(|n| n > 0) {
        flags |= HEAP_FLAGS::REALLOC_IN_PLACE_ONLY;
    }
    let state = lock();
    // A moveable block keeps its handle on Windows: a shrink (or the same size) stays in
    // place, since it always fits; a growth goes straight to the moving realloc (an in-place try
    // would report a refused growth and leave ERROR_NOT_ENOUGH_MEMORY behind on success).
    let mut p = 0;
    if locks.is_some()
        && !flags.contains(HEAP_FLAGS::REALLOC_IN_PLACE_ONLY)
        && state.process_heap.owns(hMem)
        && dwBytes <= state.process_heap.size(&mut ctx.memory, hMem)
    {
        p = heap_realloc(
            &state.process_heap,
            &mut ctx.memory,
            flags | HEAP_FLAGS::REALLOC_IN_PLACE_ONLY,
            hMem,
            dwBytes,
        );
    }
    if p == 0 {
        p = heap_realloc(&state.process_heap, &mut ctx.memory, flags, hMem, dwBytes);
    }
    drop(state);
    if p != 0
        && p != hMem
        && let Some(n) = locks
    {
        // Windows keeps a moveable block's handle and moves only its memory; here the handle
        // is the pointer, so it changes with it (a caller keeping the old handle is wrong).
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "GlobalReAlloc/LocalReAlloc moved a moveable block: its handle changed (Windows keeps the handle)"
        );
        let mut m = moveable();
        m.remove(&hMem);
        m.insert(p, n);
    }
    p
}

// GlobalAlloc's handles and pointers are the same value (moveable blocks too); a moveable
// block's lock count is kept (MOVEABLE), as GlobalReAlloc's in-place rule needs it.

// Wine: dlls/kernel32/heap.c GlobalLock (LocalLock: a moveable block's lock count)
#[win32_derive::dllexport]
pub fn GlobalLock(_ctx: &mut Context, hMem: u32) -> u32 {
    if let Some(n) = moveable().get_mut(&hMem) {
        *n = n.saturating_add(1);
    }
    hMem
}

#[win32_derive::dllexport]
pub fn GlobalUnlock(_ctx: &mut Context, hMem: u32) -> bool {
    // Wine: dlls/kernelbase/memory.c LocalUnlock: a moveable block's answer is whether it is
    // still locked (`while (GlobalUnlock(h));` ends), NO_ERROR once the count reaches 0, and
    // FALSE with ERROR_NOT_LOCKED when it wasn't locked (kernel32 tests heap.c 1534-1543); a
    // fixed one's stays TRUE here.
    if let Some(n) = moveable().get_mut(&hMem) {
        if *n == 0 {
            kernel32::set_last_error(158); // ERROR_NOT_LOCKED
            return false;
        }
        *n = n.saturating_sub(1);
        if *n == 0 {
            kernel32::set_last_error(0); // NO_ERROR
        }
        return *n > 0;
    }
    true
}

#[win32_derive::dllexport]
pub fn GlobalHandle(_ctx: &mut Context, pMem: u32) -> u32 {
    pMem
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
    /// the size as it was (1754; Wine's new moveable handle, 1741, isn't modelled: faked);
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
                assert_eq!(GlobalLock(&mut ctx, h), a);
                assert_eq!(kernel32::lock().process_heap.size(&mut ctx.memory, a), 0x20);
                assert!(ctx.memory[a..][..0x20].iter().all(|&b| b == 0x5a));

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
#[win32_derive::dllexport]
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
    let state = kernel32::lock();
    let Some(heap) = state.heap(hHeap) else {
        kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    let (allocated, total) = heap.summary(&mut ctx.memory);
    drop(state);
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
#[win32_derive::dllexport]
pub fn HeapWalk(ctx: &mut Context, hHeap: HANDLE, lpEntry: u32) -> bool {
    if lpEntry == 0 {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let Some(head) = crate::guest::bytes(&ctx.memory, lpEntry, 12).map(|b| b.to_vec()) else {
        crate::guest::bad_pointer("HeapWalk", lpEntry);
        return false;
    };
    let word = |i: usize| {
        head.get(i..i.saturating_add(4))
            .and_then(|b| b.try_into().ok())
            .map_or(0, u32::from_le_bytes)
    };
    let data = word(0);
    let flags = (word(8) >> 16) as u16;
    let state = kernel32::lock();
    let Some(heap) = state.heap(hHeap) else {
        kernel32::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    let next = heap.walk(&ctx.memory, data, flags);
    drop(state);
    let e = match next {
        Ok(e) => e,
        Err(error) => {
            kernel32::set_last_error(error);
            return false;
        }
    };
    let mut out = Vec::with_capacity(28);
    out.extend_from_slice(&e.data.to_le_bytes());
    out.extend_from_slice(&e.size.to_le_bytes());
    out.push(e.overhead);
    out.push(e.region_index);
    out.extend_from_slice(&e.flags.to_le_bytes());
    if let Some(region) = e.region {
        for v in region {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    if !crate::guest::write_bytes(&mut ctx.memory, lpEntry, &out) {
        crate::guest::bad_pointer("HeapWalk", lpEntry);
        return false;
    }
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
#[win32_derive::dllexport]
pub fn HeapQueryInformation(
    ctx: &mut Context,
    HeapHandle: HANDLE,
    HeapInformationClass: u32,
    HeapInformation: u32,
    HeapInformationLength: u32,
    ReturnLength: u32,
) -> bool {
    if HeapInformationClass != HEAP_COMPATIBILITY_INFORMATION {
        log::warn!("HeapQueryInformation: class {HeapInformationClass} not implemented (Wine's)");
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let state = kernel32::lock();
    let Some(info) = state.heap(HeapHandle).map(Heap::compat_info) else {
        kernel32::set_last_error(998); // ERROR_NOACCESS
        return false;
    };
    drop(state);
    if ReturnLength != 0
        && !crate::guest::write_bytes(&mut ctx.memory, ReturnLength, &4u32.to_le_bytes())
    {
        crate::guest::bad_pointer("HeapQueryInformation", ReturnLength);
        return false;
    }
    if HeapInformationLength < 4 {
        kernel32::set_last_error(122); // ERROR_INSUFFICIENT_BUFFER
        return false;
    }
    if !crate::guest::write_bytes(&mut ctx.memory, HeapInformation, &info.to_le_bytes()) {
        crate::guest::bad_pointer("HeapQueryInformation", HeapInformation);
        return false;
    }
    true
}

/// HeapSetInformation: HeapCompatibilityInformation as Heap::set_compat_info (a buffer under 4
/// bytes ERROR_INSUFFICIENT_BUFFER, a handle that isn't a heap ERROR_INVALID_HANDLE); any other
/// class (HeapEnableTerminationOnCorruption, which CRTs set on the NULL heap) succeeds doing
/// nothing, as Wine's.
// provenance: wine-informed dlls/ntdll/heap.c RtlSetHeapInformation
// Wine: dlls/kernelbase/memory.c HeapSetInformation, dlls/ntdll/heap.c RtlSetHeapInformation
// (FIXME "HEAP_INFORMATION_CLASS %u not implemented!" -> STATUS_SUCCESS)
#[win32_derive::dllexport]
pub fn HeapSetInformation(
    ctx: &mut Context,
    HeapHandle: HANDLE,
    HeapInformationClass: u32,
    HeapInformation: u32,
    HeapInformationLength: u32,
) -> bool {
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
    let state = kernel32::lock();
    let Some(heap) = state.heap(HeapHandle) else {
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
