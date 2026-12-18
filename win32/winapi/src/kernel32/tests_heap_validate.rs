//! Heap review fixes of 2026-12-18 (traces/review-kernel32-2026-12-18.md): HeapValidate's
//! handle and pointer checks (issue 2261) and HEAP_ZERO_MEMORY's tail slack (2258).
// Expected values: Wine's dlls/kernel32/tests/heap.c (Windows' results): test_HeapCreate
// 278-301 and test_GlobalAlloc 1390-1434 (HeapValidate), test_heap_checks 3478-3494 (the slack).
use super::*;
use crate::heap::Heap;
use crate::test_util::{context_with, in_own_process};

const HEAP_ZERO_MEMORY: HEAP_FLAGS = HEAP_FLAGS::ZERO_MEMORY;

/// An address space with page 0 reserved (HeapCreate maps its heaps above it) and the process
/// heap in a region of its own, as tests_k32con's.
fn setup() -> runtime::Context {
    let ctx = context_with(0x800_0000);
    init_state(0x40_0000, 0..0);
    {
        let mut m = mappings();
        m.set_limit(0x800_0000);
        assert!(m.reserve_at("null".into(), 0, 0x10000));
        assert!(m.reserve_at("heap".into(), 0x20_0000, 0x4_0000));
    }
    lock().process_heap = Heap::new(0x20_0000, 0x4_0000);
    ctx
}

/// heap.c 278-301: NULL validates the heap (TRUE, last error kept); an address inside a block
/// is FALSE; a 0-byte block is TRUE until freed, then FALSE; the last error is never set.
/// heap.c 1394-1434: a moveable GlobalAlloc handle's entry isn't a block of the process heap,
/// its data pointer is. A handle that is no heap is FALSE.
#[test]
fn heap_validate_checks_handle_and_pointer() {
    in_own_process(
        concat!(module_path!(), "::heap_validate_checks_handle_and_pointer"),
        || {
            let mut ctx = setup();
            let heap = HeapCreate(&mut ctx, 0, 0x1_0000, 0);
            assert_ne!(heap, 0);
            set_last_error(0xdead_beef);
            assert!(HeapValidate(&mut ctx, heap, 0, 0)); // 279-281
            assert_eq!(last_error(), 0xdead_beef);
            let buffer = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0x100);
            assert_ne!(buffer, 0);
            assert!(HeapValidate(&mut ctx, heap, 0, buffer));
            assert!(!HeapValidate(&mut ctx, heap, 0, buffer + 0x40)); // 283-285
            assert_eq!(last_error(), 0xdead_beef);

            let ptr = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), 0); // 287
            assert_ne!(ptr, 0);
            assert!(HeapValidate(&mut ctx, heap, 0, ptr)); // 295-296
            assert!(HeapFree(&mut ctx, heap, 0, crate::Ptr::new(ptr)));
            assert!(!HeapValidate(&mut ctx, heap, 0, ptr)); // 299-301
            assert_eq!(last_error(), 0xdead_beef);
            // Another heap's block.
            let process = GetProcessHeap(&mut ctx);
            assert!(!HeapValidate(&mut ctx, process, 0, buffer));
            // A handle that is no heap.
            assert!(!HeapValidate(&mut ctx, 0x1234_5678, 0, buffer));

            let mem = GlobalAlloc(&mut ctx, GMEM::MOVEABLE, 0x10);
            assert_ne!(mem, 0);
            let data = GlobalLock(&mut ctx, mem);
            assert_ne!(data, 0);
            assert!(!HeapValidate(&mut ctx, process, 0, mem)); // 1430-1431 (the entry)
            assert!(HeapValidate(&mut ctx, process, 0, data)); // 1432-1433
        },
    );
}

/// heap.c 3478-3494: a HEAP_ZERO_MEMORY block of `size` bytes is zero up to the next multiple of
/// sizeof(void *), even where the same memory held 0xcc before.
#[test]
fn zero_memory_clears_the_tail_slack() {
    in_own_process(
        concat!(module_path!(), "::zero_memory_clears_the_tail_slack"),
        || {
            let mut ctx = setup();
            let heap = HeapCreate(&mut ctx, 0, 0x1_0000, 0);
            for size in [1u32, 2, 3, 5, 6, 7, 13] {
                let aligned = (size + 3) & !3;
                let p1 = HeapAlloc(&mut ctx, heap, HEAP_FLAGS::empty(), size);
                assert!(crate::guest::fill(
                    &mut ctx.memory,
                    p1,
                    aligned as usize,
                    0xcc
                ));
                assert!(HeapFree(&mut ctx, heap, 0, crate::Ptr::new(p1)));
                let p2 = HeapAlloc(&mut ctx, heap, HEAP_ZERO_MEMORY, size);
                assert_eq!(p2, p1, "size {size}: the freed block is reused");
                let tail = crate::guest::bytes(&ctx.memory, p2, aligned as usize).unwrap();
                assert!(tail.iter().all(|&b| b == 0), "size {size}: {tail:x?}");
                assert!(HeapFree(&mut ctx, heap, 0, crate::Ptr::new(p2)));
            }
        },
    );
}
