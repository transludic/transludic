// SPDX-License-Identifier: Apache-2.0
//! HeapReAlloc and HEAP_ZERO_MEMORY growth, from Wine's kernel32 heap checks (found by mutation:
//! no test called HeapReAlloc itself, and the ZERO_MEMORY growth tests ran on memory that was
//! already zero, so skipping the fill went unnoticed).

use super::*;

/// HeapReAlloc(NULL) is NULL; a block it moves keeps its bytes; one reallocated to 0 bytes is a
/// live 0-byte block.
// provenance: wine-data dlls/kernel32/tests/heap.c test_HeapCreate (HeapReAlloc NULL, 0-size checks)
// Wine: dlls/kernel32/tests/heap.c 258-259 and 309-310 make the same calls. The expected values
// are a Wine 12.0-rc1 run of these exact calls (deusex-web tools/wine_oracle/kernel32_oracle.c,
// kernel32_oracle.wine.txt): `HeapReAlloc(0, NULL, 1) ok=0`, `HeapReAlloc(0, 0x10->0x100) ok=1
// kept=16 of 16 size=256`, `HeapReAlloc(0, 0x100->0) ok=1 size=0`. (heap.c's last error for the
// NULL case is a todo_wine, so not checked.)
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
            assert_eq!(
                kernel32::lock().process_heap.size(&mut ctx.memory, b),
                0x100
            );
            let c = HeapReAlloc(&mut ctx, heap, flags, Ptr::new(b), 0);
            assert_ne!(c, 0);
            assert_eq!(kernel32::lock().process_heap.size(&mut ctx.memory, c), 0);
        },
    );
}

/// HEAP_ZERO_MEMORY growth zeroes the new part even where the heap's memory held other bytes.
// provenance: clean (Wine 12.0-rc1 run, deusex-web tools/wine_oracle/kernel32_oracle.c)
// Wine 12.0-rc1, this exact call (deusex-web tools/wine_oracle/kernel32_oracle.c,
// kernel32_oracle.wine.txt): `HeapReAlloc(ZERO_MEMORY, 16->64) ok=1 kept=16 of 16 zero_bytes=48 of 48
// size=64`.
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
    assert_eq!(heap.size(&mut mem, b), 64);
}

/// Issue 1600: a flags argument with bits winapi doesn't name (HeapAlloc's dwFlags 0xd08 below)
/// is the guest's to pass: from_abi keeps the bits it knows and ignores the rest (logged as a
/// "flag" fake) instead of panicking, so HeapAlloc still allocates, and zeroes as asked.
// provenance: clean
// Wine: dlls/kernel32/tests/heap.c 3113 calls HeapAlloc(heap, 0xc00|HEAP_ADD_USER_INFO, size);
// Wine's RtlAllocateHeap masks them to the bits it handles (dlls/ntdll/heap.c heap_get_flags,
// line 581) and allocates.
#[test]
fn unknown_flag_bits_are_ignored() {
    use crate::FromABIParam;
    let flags = HEAP_FLAGS::from_abi(0x4000_0000 | 0xc00 | 0x100 | 0x08);
    assert_eq!(
        flags,
        HEAP_FLAGS::ZERO_MEMORY
            | HEAP_FLAGS::ADD_USER_INFO
            | HEAP_FLAGS::USER_FLAG2
            | HEAP_FLAGS::USER_FLAG3
    );
    // GMEM declares every bit (`const _ = !0`: obsolete flags), so its unknown bits are kept.
    assert!(GMEM::from_abi(0x1000 | 0x40).contains(GMEM::ZEROINIT));

    let mut mem = runtime::Memory::leak_new(0x2000);
    mem.null_page = false;
    mem[0x1000..][..0x400].fill(0x77);
    let heap = Heap::new(0x1000, 0x400);
    let a = heap_alloc(&heap, &mut mem, flags, 32);
    assert_ne!(a, 0);
    assert!(mem[a..][..32].iter().all(|&x| x == 0));
}

/// HEAP_ADD_USER_INFO (0x100) pads a block with 2 * sizeof(void *) zero bytes past its size, where
/// Windows keeps the block's user info: a program writing them stays inside its own block (before
/// the padding, kernel32 tests heap.c's write at ptr0 + 0x1000 clobbered the next block's header
/// and its HeapFree failed, error 87).
// provenance: wine-data dlls/kernel32/tests/heap.c test_block_layout (HEAP_ADD_USER_INFO)
// Wine: dlls/kernel32/tests/heap.c 3113-3129 and 3178-3182: three 0x1000-byte blocks allocated
// with HEAP_ADD_USER_INFO (and user flags 0xc00, 0x200) are ALIGN_BLOCK_SIZE(0x1000 + 8 + 2 * 4)
// = 0x1010 bytes apart, the 8 bytes past each block's size are zero (padd_buf; no tail without
// HEAP_TAIL_CHECKING_ENABLED), and after the test writes 0xdeadbeef, 0xdeadbee0 there all three
// HeapFree.
#[test]
fn add_user_info_pads_the_block() {
    use crate::FromABIParam;
    let mut mem = runtime::Memory::leak_new(0x8000);
    mem.null_page = false;
    mem[0x1000..][..0x4000].fill(0x77);
    let heap = Heap::new(0x1000, 0x4000);
    let ptrs = [0xc00 | 0x100, 0x200 | 0x100, 0x100]
        .map(|f| heap_alloc(&heap, &mut mem, HEAP_FLAGS::from_abi(f), 0x1000));
    assert!(ptrs.iter().all(|&p| p != 0));
    let diff = (ptrs[2].abs_diff(ptrs[1])).min(ptrs[1].abs_diff(ptrs[0]));
    assert_eq!(diff, 0x1010);
    for &p in &ptrs {
        assert_eq!(mem.read::<u32>(p + 0x1000), 0, "padding");
        assert_eq!(mem.read::<u32>(p + 0x1004), 0, "padding");
    }
    mem.write::<u32>(ptrs[0] + 0x1000, 0xdeadbeef);
    mem.write::<u32>(ptrs[0] + 0x1004, 0xdeadbee0);
    for &p in ptrs.iter().rev() {
        assert!(heap.is_live(&mem, p), "block {p:#x} is live");
        assert_eq!(heap.size(&mut mem, p), 0x1000);
        heap.free(&mut mem, p);
    }
}
