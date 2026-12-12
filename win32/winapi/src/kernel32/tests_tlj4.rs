//! tlj-first worklist (k32tlj4): heap and block alignment as Wine's kernel32 heap tests check
//! it (Wine's dlls/kernel32/tests/heap.c test_HeapCreate, 207-236 and 331-361). A topic module
//! of its own, so new tests don't append to the shared test files.
// provenance: wine-data dlls/kernel32/tests/heap.c test_HeapCreate (test expectations)

use super::*;
use crate::Ptr;
use crate::test_util::in_own_process;

/// A context whose guest memory has room for HeapCreate's heaps, with the low 64 KB mapped (as
/// in a program) and then a page-sized mapping, so the next free address isn't 64 KB aligned:
/// a heap must still start on a 64 KB boundary.
fn heap_context() -> runtime::Context {
    let ctx = crate::test_util::context_with(0x800_0000);
    init_state(0x40_0000, 0..0);
    let mut m = super::mappings();
    m.set_limit(0x800_0000);
    assert!(m.reserve_at("null".into(), 0, 0x10000));
    assert!(m.reserve_at("page".into(), 0x10000, 0x1000));
    ctx
}

/// heap.c 209-216: HeapCreate's heaps start on 64 KB boundaries ("wrong heap alignment").
#[test]
fn heap_create_is_64k_aligned() {
    in_own_process(
        concat!(module_path!(), "::heap_create_is_64k_aligned"),
        || {
            let mut ctx = heap_context();
            let heap = HeapCreate(&mut ctx, 0, 0, 0);
            assert_ne!(heap, 0);
            assert_eq!(heap & 0xffff, 0, "wrong heap alignment: {heap:#x}");
            let heap1 = HeapCreate(&mut ctx, 0, 0, 0);
            assert_ne!(heap1, 0);
            assert_ne!(heap1, heap);
            assert_eq!(heap1 & 0xffff, 0, "wrong heap alignment: {heap1:#x}");
            // Its blocks work, and the heap goes away whole.
            let p = HeapAlloc(&mut ctx, heap1, HEAP_FLAGS::empty(), 100);
            assert_ne!(p, 0);
            assert_eq!(HeapSize(&mut ctx, heap1, 0, Ptr::new(p)), 100);
            assert!(HeapFree(&mut ctx, heap1, 0, Ptr::new(p)));
            assert!(HeapDestroy(&mut ctx, heap1));
            assert!(HeapDestroy(&mut ctx, heap));
        },
    );
}

/// heap.c 331-361: blocks are aligned to 2 pointers (8 bytes, and not always 16: some address
/// has bit 3 set); a large block (from 0x7f000 bytes on, HEAP_MIN_LARGE_BLOCK_SIZE on 32-bit)
/// to 8 pointers (32 bytes, and some address has bit 5 set). HeapSize stays exact.
#[test]
fn heap_block_alignment_as_wine() {
    in_own_process(
        concat!(module_path!(), "::heap_block_alignment_as_wine"),
        || {
            let mut ctx = heap_context();
            let heap = HeapCreate(&mut ctx, 0, 0, 0);
            let alloc_size = 0x8000 * 4u32;
            let mut ptrs = [0u32; 8];
            for (size, low, bit) in [(alloc_size, 7, 8), (4 * alloc_size, 31, 32)] {
                let mut align = 0;
                for p in ptrs.iter_mut() {
                    *p = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), size);
                    assert_ne!(*p, 0);
                    assert_eq!(HeapSize(&mut ctx, heap, 0, Ptr::new(*p)), size);
                    align |= *p;
                }
                assert_eq!(align & low, 0, "got wrong alignment ({size:#x})");
                assert_ne!(align & bit, 0, "got wrong alignment ({size:#x})");
                for p in ptrs {
                    assert!(HeapFree(&mut ctx, heap, 0, Ptr::new(p)));
                }
            }
            // A block big enough to get a range of its own (heap.rs BIG) is a large block too.
            let p = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 32 << 20);
            assert_ne!(p, 0);
            assert_eq!(p & 63, 32, "{p:#x}");
            assert_eq!(HeapSize(&mut ctx, heap, 0, Ptr::new(p)), 32 << 20);
            assert!(HeapFree(&mut ctx, heap, 0, Ptr::new(p)));
            assert!(HeapDestroy(&mut ctx, heap));
        },
    );
}
