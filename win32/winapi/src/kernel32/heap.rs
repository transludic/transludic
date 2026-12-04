use runtime::Context;

use crate::{
    Ptr,
    dllexport::win32flags,
    heap::Heap,
    kernel32::{self, HANDLE, lock},
    stub,
};

win32flags! {
    pub struct HEAP_FLAGS {
        const NO_SERIALIZE        = 0x01;
        const GENERATE_EXCEPTIONS = 0x04;
        const ZERO_MEMORY         = 0x08;
        const REALLOC_IN_PLACE_ONLY = 0x10;
    }
}

#[win32_derive::dllexport]
pub fn HeapAlloc(ctx: &mut Context, hHeap: HANDLE, dwFlags: HEAP_FLAGS, dwBytes: u32) -> u32 {
    let state = kernel32::lock();
    let heap = state.heap(hHeap);
    let addr = heap.alloc(&mut ctx.memory, dwBytes);
    drop(state);
    if addr != 0 && dwFlags.contains(HEAP_FLAGS::ZERO_MEMORY) {
        ctx.memory[addr..][..dwBytes as usize].fill(0);
    }
    addr
}

#[win32_derive::dllexport]
pub fn HeapCreate(
    _ctx: &mut Context,
    _flOptions: u32, /* HEAP_FLAGS */
    dwInitialSize: u32,
    _dwMaximumSize: u32,
) -> HANDLE {
    // Currently none of the flags will affect behavior, but we might need to revisit this
    // with exceptions or threads support...
    // The heap grows as needed (heap.rs), so its first segment needn't be large.
    let size = dwInitialSize.max(1 << 20);
    let heap = Heap::create("HeapCreate", size, 4 << 20);
    let addr = heap.addr;
    kernel32::lock().heaps.insert(addr, heap);
    addr
}

#[win32_derive::dllexport]
pub fn HeapDestroy(_ctx: &mut Context, _hHeap: HANDLE) -> bool {
    stub!(true) // success
}

#[win32_derive::dllexport]
pub fn HeapSize(
    ctx: &mut Context,
    hHeap: HANDLE,
    dwFlags: u32, /* HEAP_FLAGS */
    lpMem: Ptr<()>,
) -> u32 {
    if dwFlags != 0 {
        log::warn!("HeapFree flags {dwFlags:x}");
    }
    let state = kernel32::lock();
    let heap = state.heap(hHeap);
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
    let state = kernel32::lock();
    let heap = state.heap(hHeap);
    heap.free(&mut ctx.memory, lpMem.addr);
    true
}

#[win32_derive::dllexport]
pub fn HeapReAlloc(
    ctx: &mut Context,
    hHeap: HANDLE,
    dwFlags: HEAP_FLAGS,
    lpMem: Ptr<()>,
    dwBytes: u32,
) -> u32 {
    let state = kernel32::lock();
    let heap = state.heap(hHeap);
    let old_size = heap.size(&mut ctx.memory, lpMem.addr);
    if dwFlags.contains(HEAP_FLAGS::REALLOC_IN_PLACE_ONLY) {
        // The block must not move (msvcrt's _expand): a shrink keeps it as it is, a growth fails.
        return if dwBytes <= old_size { lpMem.addr } else { 0 };
    }
    let new_addr = heap.alloc(&mut ctx.memory, dwBytes);
    if new_addr == 0 {
        return 0;
    }
    let n = old_size.min(dwBytes) as usize;
    ctx.memory.bytes.copy_within(
        lpMem.addr as usize..lpMem.addr as usize + n,
        new_addr as usize,
    );
    if dwFlags.contains(HEAP_FLAGS::ZERO_MEMORY) && dwBytes > old_size {
        ctx.memory[new_addr + old_size..][..(dwBytes - old_size) as usize].fill(0);
    }
    heap.free(&mut ctx.memory, lpMem.addr);
    new_addr
}

impl kernel32::State {
    /// The heap behind a heap handle: one from HeapCreate, or the process heap.
    pub fn heap(&self, hHeap: HANDLE) -> &Heap {
        if hHeap == self.process_heap.addr {
            return &self.process_heap;
        }
        self.heaps
            .get(&hHeap)
            .unwrap_or_else(|| panic!("unknown heap handle {hHeap:#x}"))
    }
}

win32flags! {
    pub struct GMEM {
        const MOVEABLE    = 0x0002;
        // const NOCOMPACT   = 0x0010;
        // const NODISCARD   = 0x0020;
        const ZEROINIT    = 0x0040;
        // const MODIFY      = 0x0080;
        // const DISCARDABLE = 0x0100;
        // const NOT_BANKED  = 0x1000;
        // const SHARE       = 0x2000;
        // const DDESHARE    = 0x2000;
        // const NOTIFY      = 0x4000;
        // Lots of obsolete flags, ignore them
        const _ = !0;
    }
}

#[win32_derive::dllexport]
pub fn GlobalAlloc(ctx: &mut Context, uFlags: GMEM, dwBytes: u32) -> u32 {
    // Movable memory is fixed here: GlobalLock returns the handle, which is the pointer.
    let ptr = lock().process_heap.alloc(&mut ctx.memory, dwBytes);
    if uFlags.contains(GMEM::ZEROINIT) {
        ctx.memory[ptr..][..dwBytes as usize].fill(0);
    }
    ptr
}

#[win32_derive::dllexport]
pub fn GlobalFree(ctx: &mut Context, hMem: Ptr<()>) -> u32 {
    lock().process_heap.free(&mut ctx.memory, hMem.addr);
    0 // success
}

// GlobalAlloc only hands out fixed (non-moveable) memory, so handles and
// pointers are the same value.

#[win32_derive::dllexport]
pub fn GlobalLock(_ctx: &mut Context, hMem: u32) -> u32 {
    hMem
}

#[win32_derive::dllexport]
pub fn GlobalUnlock(_ctx: &mut Context, _hMem: u32) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn GlobalHandle(_ctx: &mut Context, pMem: u32) -> u32 {
    pMem
}
