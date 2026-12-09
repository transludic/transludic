// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
//! HeapReAlloc and HEAP_ZERO_MEMORY growth, from Wine's kernel32 heap checks (found by mutation:
//! no test called HeapReAlloc itself, and the ZERO_MEMORY growth tests ran on memory that was
//! already zero, so skipping the fill went unnoticed).

use super::*;

/// HeapReAlloc(NULL) is NULL; a block it moves keeps its bytes.
// provenance: wine-data dlls/kernel32/tests/heap.c test_HeapCreate (HeapReAlloc NULL, 0-size checks)
// Wine: dlls/kernel32/tests/heap.c 258-259 (`HeapReAlloc( heap, 0, NULL, 1 )` fails) and
// 309-310 (a live block reallocates). The NULL case's last error is a todo_wine there, so not checked.
#[test]
fn heap_realloc_null_and_live_block() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::heap_realloc_null_and_live_block"),
        || {
            let mut ctx = crate::test_util::context();
            kernel32::init_state(0, 0..0);
            kernel32::lock().process_heap = Heap::new(0x9000, 0x2000);
            let heap = kernel32::GetProcessHeap(&mut ctx);
            let flags = HEAP_FLAGS::empty();
            assert_eq!(HeapReAlloc(&mut ctx, heap, flags, Ptr::new(0), 1), 0);

            let a = HeapAlloc(&mut ctx, heap, flags, 0x10);
            assert_ne!(a, 0);
            ctx.memory[a..][..0x10].fill(0x5a);
            let b = HeapReAlloc(&mut ctx, heap, flags, Ptr::new(a), 0x100);
            assert_ne!(b, 0);
            assert!(ctx.memory[b..][..0x10].iter().all(|&x| x == 0x5a));
            let c = HeapReAlloc(&mut ctx, heap, flags, Ptr::new(b), 0);
            assert_ne!(c, 0);
        },
    );
}

/// HEAP_ZERO_MEMORY growth zeroes the new part even where the heap's memory held other bytes.
// provenance: clean (Wine 12.0-rc1 run, deusex-web tools/wine_oracle/kernel32_oracle.c)
// Wine 12.0-rc1: 16 -> 64 bytes kept the 0x5a bytes and zeroed the other 48 (deusex-web
// tools/wine_oracle/kernel32_oracle.c); dlls/kernel32/tests/heap.c 391-396 checks the zeroing too.
#[test]
fn zero_memory_growth_over_dirty_memory() {
    let mut mem = runtime::Memory::leak_new(0x2000);
    mem.null_page = false;
    mem[0x1000..][..0x400].fill(0x77);
    let heap = Heap::new(0x1000, 0x400);
    let a = heap_alloc(&heap, &mut mem, HEAP_FLAGS::empty(), 16);
    assert_ne!(a, 0);
    mem[a..][..16].fill(0x5a);
    let b = heap_realloc(&heap, &mut mem, HEAP_FLAGS::ZERO_MEMORY, a, 64);
    assert_ne!(b, 0);
    assert!(mem[b..][..16].iter().all(|&x| x == 0x5a));
    assert!(mem[b + 16..][..48].iter().all(|&x| x == 0));
}
