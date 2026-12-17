//! A moveable reallocation grows a block in place when the space after it is free, as Wine's
//! RtlReAllocateHeap tries heap_resize_block before moving (dlls/ntdll/heap.c), and only a
//! block too big for an LFH bin (over 0x8000) does: dlls/kernel32/tests/heap.c 2438-2443 (a
//! small LMEM_FIXED block relocates with LMEM_MOVEABLE) and 2480-2491 (nolfh_size 0x20000 +
//! 512 with LMEM_MOVEABLE keeps its address and size, then LocalFree frees it). Ported from
//! those checks. A topic module of its own.
// provenance: wine-data dlls/kernel32/tests/heap.c (test expectations)

use super::*;
use crate::kernel32;
use crate::test_util::{context_of, in_own_process};

const LMEM_FIXED: u32 = 0;
const LMEM_MOVEABLE: u32 = 2;
const HEAP: u32 = 0x10000;

fn body() {
    let mut ctx = context_of(0x100000);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(HEAP, 0x80000);
    let ctx = &mut ctx;

    // 2438-2443: a small fixed block relocates.
    let mem = LocalAlloc(ctx, LMEM_FIXED, 12);
    assert_ne!(mem, 0);
    let moved = LocalReAlloc(ctx, mem, 13, LMEM_MOVEABLE);
    assert_ne!(moved, 0);
    assert_ne!(moved, mem, "LocalReAlloc didn't relocate memory");
    assert_eq!(LocalFree(ctx, moved), 0);

    // 2480-2491: a non-LFH block grows where it is.
    let nolfh_size = 0x20000;
    let mem = LocalAlloc(ctx, LMEM_FIXED, nolfh_size);
    assert_ne!(mem, 0);
    let tmp = LocalReAlloc(ctx, mem, nolfh_size + 512, LMEM_MOVEABLE);
    assert_eq!(tmp, mem, "LocalReAlloc returned {tmp:#x}");
    assert_eq!(LocalSize(ctx, mem), nolfh_size + 512);
    kernel32::set_last_error(0xdead_beef);
    assert_eq!(LocalFree(ctx, mem), 0, "error {}", kernel32::last_error());
}

#[test]
fn moveable_realloc_grows_a_big_block_in_place() {
    in_own_process(
        concat!(
            module_path!(),
            "::moveable_realloc_grows_a_big_block_in_place"
        ),
        body,
    );
}
