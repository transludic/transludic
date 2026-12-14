//! HeapReAlloc(HEAP_REALLOC_IN_PLACE_ONLY) growth: into the free space right after the block, or
//! NULL with ERROR_NOT_ENOUGH_MEMORY. Expected values: Wine's dlls/kernel32/tests/heap.c 398-402
//! and 418-426 (todo_wine there is Windows' answer), and deusex-web
//! tools/wine_oracle/heap_inplace_oracle.c, recorded under Wine 12.0-rc1 in
//! heap_inplace_oracle.wine.txt. A topic module of its own, so new tests don't append to the
//! shared test files.

use super::*;
use crate::test_util::{context_of, in_own_process};
use crate::{Ptr, kernel32};

const IN_PLACE: HEAP_FLAGS = HEAP_FLAGS::REALLOC_IN_PLACE_ONLY;
const HEAP: u32 = 0x10000;

fn realloc(ctx: &mut crate::Context, flags: HEAP_FLAGS, p: u32, bytes: u32) -> u32 {
    kernel32::set_last_error(0xdead_beef);
    HeapReAlloc(ctx, HEAP, flags, Ptr::new(p), bytes)
}

fn size(ctx: &mut crate::Context, p: u32) -> u32 {
    HeapSize(ctx, HEAP, 0, Ptr::new(p))
}

fn alloc(ctx: &mut crate::Context, bytes: u32) -> u32 {
    let p = HeapAlloc(ctx, HEAP, HEAP_FLAGS::empty(), bytes);
    assert_ne!(p, 0);
    p
}

/// heap.c 398-402 (scaled): a block shrunk in place grows back in place; with
/// HEAP_ZERO_MEMORY the grown part is zero and the kept part kept (oracle: "shrink
/// 0x6000->0x3000 same=1", "grow 0x3000->0x4000 ZERO same=1 ... grown_zero=4096 kept55=12288").
/// Then growth past a block in use fails (oracle: "grow 100->400 next in use: null=1 err=8
/// size=100"); into a freed neighbour succeeds and no further (oracle: "grow 100->180 next
/// freed: same=1", "grow 180->400 past the freed one: null=1 err=8 size=180"); a small block
/// never grows in place into a large one (oracle: "grow 0x1000->0x80000 (large): null=1 err=8").
#[test]
fn in_place_growth_takes_the_free_space_after_the_block() {
    in_own_process(
        concat!(
            module_path!(),
            "::in_place_growth_takes_the_free_space_after_the_block"
        ),
        body,
    );
}

fn body() {
    let mut ctx = context_of(0x40000);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(HEAP, 0x20000);
    let ctx = &mut ctx;

    let p = alloc(ctx, 0x6000);
    ctx.memory[p..][..0x6000].fill(0x55);
    assert_eq!(realloc(ctx, IN_PLACE, p, 0x3000), p);
    assert_eq!(size(ctx, p), 0x3000);
    assert_eq!(
        realloc(ctx, IN_PLACE | HEAP_FLAGS::ZERO_MEMORY, p, 0x4000),
        p
    );
    assert_eq!(size(ctx, p), 0x4000);
    assert!(ctx.memory[p..][..0x3000].iter().all(|&b| b == 0x55));
    assert!(ctx.memory[p + 0x3000..][..0x1000].iter().all(|&b| b == 0));
    assert!(HeapFree(ctx, HEAP, 0, Ptr::new(p)));

    // The next block in use.
    let p = alloc(ctx, 100);
    let f = alloc(ctx, 100);
    assert!(f > p && f - p < 200);
    assert_eq!(realloc(ctx, IN_PLACE, p, 400), 0);
    assert_eq!(kernel32::last_error(), 8);
    assert_eq!(size(ctx, p), 100);
    assert!(HeapFree(ctx, HEAP, 0, Ptr::new(f)));
    assert!(HeapFree(ctx, HEAP, 0, Ptr::new(p)));

    // A freed (binned) neighbour, then a block in use.
    let p = alloc(ctx, 100);
    let n = alloc(ctx, 100);
    let f = alloc(ctx, 100);
    assert!(HeapFree(ctx, HEAP, 0, Ptr::new(n)));
    assert_eq!(realloc(ctx, IN_PLACE, p, 180), p);
    assert_eq!(size(ctx, p), 180);
    assert_eq!(realloc(ctx, IN_PLACE, p, 400), 0);
    assert_eq!(kernel32::last_error(), 8);
    assert_eq!(size(ctx, p), 180);
    // The block's tail past 180 bytes is still free: a 20-byte block fits before `f`.
    let t = alloc(ctx, 20);
    assert!(t > p && t < f, "{t:#x} not between {p:#x} and {f:#x}");
    assert!(HeapFree(ctx, HEAP, 0, Ptr::new(t)));
    assert!(HeapFree(ctx, HEAP, 0, Ptr::new(f)));
    assert!(HeapFree(ctx, HEAP, 0, Ptr::new(p)));
}

/// On a heap with room for it: a small block never grows in place into a large one (oracle:
/// "grow 0x1000->0x80000 (large): null=1 err=8 size=0x1000"; the room was there, a 0x80000
/// block allocates), and heap.c 418-426 (alloc_size 0x20000 on 32-bit; todo_wine: Windows'
/// answer): a 1 MB (large) block shrunk in place to 0x30000 doesn't grow back in place to
/// 0x40000, NULL with ERROR_NOT_ENOUGH_MEMORY, though its freed tail is right after it.
#[test]
fn in_place_growth_never_makes_or_regrows_a_large_block() {
    in_own_process(
        concat!(
            module_path!(),
            "::in_place_growth_never_makes_or_regrows_a_large_block"
        ),
        large_body,
    );
}

fn large_body() {
    let mut ctx = context_of(0x230000);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(HEAP, 0x200000);
    let ctx = &mut ctx;

    // Small to large.
    let p = alloc(ctx, 0x1000);
    assert_eq!(realloc(ctx, IN_PLACE, p, 0x80000), 0);
    assert_eq!(kernel32::last_error(), 8);
    assert_eq!(size(ctx, p), 0x1000);
    let big = alloc(ctx, 0x80000);
    assert!(HeapFree(ctx, HEAP, 0, Ptr::new(big)));
    assert!(HeapFree(ctx, HEAP, 0, Ptr::new(p)));

    // A shrunk large block.
    let p = alloc(ctx, 1 << 20);
    assert_eq!(realloc(ctx, IN_PLACE, p, 0x30000), p);
    assert_eq!(size(ctx, p), 0x30000);
    assert_eq!(realloc(ctx, IN_PLACE, p, 0x40000), 0);
    assert_eq!(kernel32::last_error(), 8);
    assert_eq!(size(ctx, p), 0x30000);
    assert!(HeapFree(ctx, HEAP, 0, Ptr::new(p)));
}

/// Wine: dlls/ntdll/heap.c RtlReAllocateHeap -> unsafe_block_from_ptr (1394: a free block isn't
/// valid; 2262: STATUS_INVALID_PARAMETER): HeapReAlloc of a freed pointer, moving or in place,
/// growing or shrinking, is NULL with ERROR_INVALID_PARAMETER, for a block waiting in a bin
/// (100 bytes) and one back in the free list (0x800). The freed block is handed out once.
#[test]
fn realloc_of_a_freed_block_is_refused() {
    in_own_process(
        concat!(module_path!(), "::realloc_of_a_freed_block_is_refused"),
        freed_body,
    );
}

fn freed_body() {
    let mut ctx = context_of(0x40000);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(HEAP, 0x20000);
    let ctx = &mut ctx;

    for bytes in [100, 0x800] {
        let p = alloc(ctx, bytes);
        let q = alloc(ctx, 16);
        assert!(HeapFree(ctx, HEAP, 0, Ptr::new(p)));
        for flags in [HEAP_FLAGS::empty(), IN_PLACE] {
            for new in [bytes / 2, bytes + 8, bytes * 2] {
                assert_eq!(realloc(ctx, flags, p, new), 0, "{bytes:#x}->{new:#x}");
                assert_eq!(kernel32::last_error(), 87);
            }
        }
        let a = alloc(ctx, bytes);
        let b = alloc(ctx, bytes);
        assert_ne!(a, b);
        for x in [a, b, q] {
            assert!(HeapFree(ctx, HEAP, 0, Ptr::new(x)));
        }
    }
}

/// Issue 1813 item 4. Wine: dlls/ntdll/heap.c RtlSizeHeap and RtlFreeHeap -> unsafe_block_from_ptr
/// (a free block isn't valid): HeapSize of a freed pointer is ~0 and HeapFree of one is FALSE,
/// both with ERROR_INVALID_PARAMETER, for a block waiting in a bin (100 bytes) and one back in
/// the free list (0x800). The double free leaves the block in its bin once: two allocations
/// after it are distinct.
#[test]
fn size_and_free_of_a_freed_block_are_refused() {
    in_own_process(
        concat!(
            module_path!(),
            "::size_and_free_of_a_freed_block_are_refused"
        ),
        freed_size_free_body,
    );
}

fn freed_size_free_body() {
    let mut ctx = context_of(0x40000);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(HEAP, 0x20000);
    let ctx = &mut ctx;

    for bytes in [100, 0x800] {
        let p = alloc(ctx, bytes);
        let q = alloc(ctx, 16);
        assert!(HeapFree(ctx, HEAP, 0, Ptr::new(p)));
        kernel32::set_last_error(0xdead_beef);
        assert_eq!(size(ctx, p), u32::MAX, "HeapSize {bytes:#x}");
        assert_eq!(kernel32::last_error(), 87);
        kernel32::set_last_error(0xdead_beef);
        assert!(!HeapFree(ctx, HEAP, 0, Ptr::new(p)), "HeapFree {bytes:#x}");
        assert_eq!(kernel32::last_error(), 87);
        let a = alloc(ctx, bytes);
        let b = alloc(ctx, bytes);
        assert_ne!(a, b);
        for x in [a, b, q] {
            assert!(HeapFree(ctx, HEAP, 0, Ptr::new(x)));
        }
    }
}

/// Wine's dlls/kernel32/tests/heap.c 307-314: HeapReAlloc(ptr, 0) of a 1-byte block (no flags)
/// gives a block of size 0, and HeapFree of the original pointer then succeeds: a shrink stays in
/// place (Wine heap.c RtlReAllocateHeap -> heap_resize_block). Also a 0x800 block shrunk to 0x10.
#[test]
fn shrink_without_flags_stays_in_place() {
    in_own_process(
        concat!(module_path!(), "::shrink_without_flags_stays_in_place"),
        shrink_body,
    );
}

fn shrink_body() {
    let mut ctx = context_of(0x40000);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(HEAP, 0x20000);
    let ctx = &mut ctx;

    for (from, to) in [(1, 0), (0x800, 0x10)] {
        let p = alloc(ctx, from);
        let q = realloc(ctx, HEAP_FLAGS::empty(), p, to);
        assert_eq!(q, p, "{from:#x}->{to:#x}");
        assert_eq!(size(ctx, q), to);
        kernel32::set_last_error(0xdead_beef);
        assert!(
            HeapFree(ctx, HEAP, 0, Ptr::new(p)),
            "HeapFree after {from:#x}->{to:#x}"
        );
    }
}
