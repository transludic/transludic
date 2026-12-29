// SPDX-License-Identifier: Apache-2.0
//! HEAP_REALLOC_IN_PLACE_ONLY and fixed-size heaps in both widths (issue 3710): Wine's test_heap
//! sizes are multiples of the pointer size (alloc_size = 0x8000 pointers), so a 64-bit program's
//! 1.5 and 2 times alloc_size are below its large blocks, which start at twice a 32-bit one's.
// provenance: wine-data dlls/kernel32/tests/heap.c 183, 341-515 (test expectations)

use super::*;
use crate::Ptr;
use crate::test_util::{context_with, in_own_process};
use runtime::Context;

const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;

fn program(long_mode: bool) -> Context {
    #[cfg_attr(not(feature = "x64"), allow(unused_mut))]
    let mut ctx = context_with(0x800_0000);
    init_state(0x40_0000, 0..0);
    {
        let mut m = mappings();
        m.set_limit(0x800_0000);
        assert!(m.reserve_at("null".into(), 0, 0x10000));
    }
    #[cfg(feature = "x64")]
    {
        ctx.cpu.long_mode = long_mode;
    }
    #[cfg(not(feature = "x64"))]
    let _ = long_mode;
    ctx
}

fn realloc(ctx: &mut Context, heap: u32, flags: HEAP_FLAGS, p: u32, size: u32) -> u32 {
    set_last_error(0xdead_beef);
    HeapReAlloc(ctx, heap, flags, Ptr::new(p), size)
}

fn zeroed(ctx: &Context, p: u32, size: u32) -> bool {
    ctx.memory[p..][..size as usize].iter().all(|&b| b == 0)
}

/// heap.c 383-429: the growable heap.
fn growable_heap(ctx: &mut Context, pointer: u32) {
    let alloc_size = 0x8000 * pointer;
    let (zero, in_place) = (HEAP_FLAGS::ZERO_MEMORY, HEAP_FLAGS::REALLOC_IN_PLACE_ONLY);
    let heap = HeapCreate(ctx, 0, 0, 0);
    assert_ne!(heap, 0);
    let p = HeapAlloc(ctx, heap, zero, alloc_size);
    assert_ne!(p, 0);
    let p = realloc(ctx, heap, zero, p, 3 * alloc_size);
    assert_ne!(p, 0);
    assert!(zeroed(ctx, p, 3 * alloc_size));
    let size = alloc_size * 3 / 2;
    assert_eq!(realloc(ctx, heap, in_place, p, size), p, "heap.c 400");
    let size = 2 * alloc_size;
    assert_eq!(realloc(ctx, heap, in_place, p, size), p, "heap.c 402");
    assert_eq!(HeapSize(ctx, heap, 0, Ptr::new(p)), size);
    let p = realloc(ctx, heap, zero, p, 1);
    assert_ne!(p, 0);
    let p = realloc(ctx, heap, zero, p, 1 << 20);
    assert_ne!(p, 0);
    let size = alloc_size * 3 / 2;
    assert_eq!(realloc(ctx, heap, in_place, p, size), p, "heap.c 420");
    // A large block doesn't grow back (heap.c 423-426: Windows' result, todo_wine).
    assert_eq!(realloc(ctx, heap, in_place, p, 2 * alloc_size), 0);
    assert_eq!(last_error(), ERROR_NOT_ENOUGH_MEMORY, "heap.c 426");
    assert!(HeapDestroy(ctx, heap));
}

/// heap.c 434-459: what a heap of alloc_size bytes gives in one block.
fn small_fixed_heap(ctx: &mut Context, pointer: u32) {
    let alloc_size = 0x8000 * pointer;
    let heap = HeapCreate(ctx, 0, alloc_size, alloc_size);
    assert!(heap != 0 && heap & 0xffff == 0);
    let fits = alloc_size - (0x400 + 0x100 * pointer);
    let p = HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), fits);
    assert_ne!(p, 0, "heap.c 443");
    assert_eq!(HeapSize(ctx, heap, 0, Ptr::new(p)), fits);
    assert!(HeapFree(ctx, heap, 0, Ptr::new(p)));
    set_last_error(0xdead_beef);
    let too_big = alloc_size - (0x200 + 0x80 * pointer);
    let refused = HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), too_big);
    assert_eq!(refused, 0, "heap.c 453");
    assert_eq!(last_error(), ERROR_NOT_ENOUGH_MEMORY, "heap.c 454");
    assert!(HeapDestroy(ctx, heap));
}

/// heap_3710.c, recorded in both widths: where a fixed heap's first block is, and the largest one
/// it gives: 0xf_b78 of 0x1_0000 bytes in a 32-bit program, 0xf_708 in a 64-bit one. Ours differs by
/// 4 bytes: less in 32 bits, where a block ends 4 before a multiple of 8, and up to 4 more in 64
/// bits, whose header is 4 bytes here and not 8.
fn first_and_largest_block(ctx: &mut Context, first: u32, overhead: u32) {
    for size in [0x1_0000, 0x4_0000] {
        let heap = HeapCreate(ctx, 0, size, size);
        let p = HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), 1);
        assert_eq!(p - heap, first, "heap of {size:#x}");
        assert!(HeapFree(ctx, heap, 0, Ptr::new(p)));
        let largest = size - overhead;
        let ours = if first == overhead {
            largest - 4
        } else {
            largest
        };
        let p = HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), ours);
        assert_ne!(p, 0, "heap of {size:#x}");
        assert!(HeapFree(ctx, heap, 0, Ptr::new(p)));
        assert_eq!(HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), largest + 5), 0);
        assert!(HeapDestroy(ctx, heap));
    }
}

/// heap.c 462-515: a heap of 8 times alloc_size.
fn big_fixed_heap(ctx: &mut Context, pointer: u32) {
    let alloc_size = 0x8000 * pointer;
    let (none, zero) = (HEAP_FLAGS::empty(), HEAP_FLAGS::ZERO_MEMORY);
    let in_place = HEAP_FLAGS::REALLOC_IN_PLACE_ONLY;
    let heap = HeapCreate(ctx, 0, 8 * alloc_size, 8 * alloc_size);
    assert!(heap != 0 && heap & 0xffff == 0);
    let p = HeapAlloc(ctx, heap, none, alloc_size);
    assert_ne!(p, 0);
    set_last_error(0xdead_beef);
    assert_eq!(HeapAlloc(ctx, heap, none, 4 * alloc_size), 0, "heap.c 487");
    assert_eq!(last_error(), ERROR_NOT_ENOUGH_MEMORY, "heap.c 488");
    assert!(HeapFree(ctx, heap, 0, Ptr::new(p)));
    let p = HeapAlloc(ctx, heap, zero, alloc_size);
    assert_ne!(p, 0);
    let p = realloc(ctx, heap, zero, p, 2 * alloc_size);
    assert_ne!(p, 0);
    assert!(zeroed(ctx, p, 2 * alloc_size));
    let size = alloc_size * 3 / 2;
    assert_eq!(realloc(ctx, heap, in_place, p, size), p, "heap.c 503");
    let size = 2 * alloc_size;
    assert_eq!(realloc(ctx, heap, in_place, p, size), p, "heap.c 505");
    assert!(HeapFree(ctx, heap, 0, Ptr::new(p)));
    assert!(HeapDestroy(ctx, heap));
}

/// The largest block of a fixed heap is Wine's: 0x7efe8 in a 32-bit program, 0xfefd8 in a 64-bit
/// one (deusex-web tools/wineprobe/kernel32_heap_large_zero.c). One byte more is refused by
/// HeapAlloc and HeapReAlloc, and a growable heap's block doesn't grow to it in place.
/// (The growable rows: tools/wineprobe heap_3710.c, both widths.)
fn largest_block(ctx: &mut Context, largest: u32) {
    let (none, in_place) = (HEAP_FLAGS::empty(), HEAP_FLAGS::REALLOC_IN_PLACE_ONLY);
    let fixed = HeapCreate(ctx, 0, 0x30_0000, 0x30_0000);
    let p = HeapAlloc(ctx, fixed, none, largest);
    assert_ne!(p, 0);
    assert!(HeapFree(ctx, fixed, 0, Ptr::new(p)));
    set_last_error(0xdead_beef);
    assert_eq!(HeapAlloc(ctx, fixed, none, largest + 1), 0);
    assert_eq!(last_error(), ERROR_NOT_ENOUGH_MEMORY);
    let p = HeapAlloc(ctx, fixed, none, 0x1000);
    assert_eq!(realloc(ctx, fixed, in_place, p, largest + 1), 0);
    assert_eq!(realloc(ctx, fixed, none, p, largest + 1), 0);
    assert_eq!(realloc(ctx, fixed, in_place, p, largest), p);
    assert!(HeapDestroy(ctx, fixed));

    let growable = HeapCreate(ctx, 0, 0x30_0000, 0);
    let p = HeapAlloc(ctx, growable, none, 0x1000);
    assert_eq!(realloc(ctx, growable, in_place, p, largest + 1), 0);
    assert_eq!(last_error(), ERROR_NOT_ENOUGH_MEMORY);
    assert_eq!(realloc(ctx, growable, in_place, p, largest), p);
    assert!(HeapDestroy(ctx, growable));
}

fn every_row(long_mode: bool) {
    let mut ctx = program(long_mode);
    let ctx = &mut ctx;
    let (pointer, largest, first, overhead) = if long_mode {
        (8, 0xf_efd8, 0x8f0, 0x8f8)
    } else {
        (4, 0x7_efe8, 0x488, 0x488)
    };
    first_and_largest_block(ctx, first, overhead);
    growable_heap(ctx, pointer);
    small_fixed_heap(ctx, pointer);
    big_fixed_heap(ctx, pointer);
    largest_block(ctx, largest);
}

#[test]
fn a_32_bit_program() {
    in_own_process(concat!(module_path!(), "::a_32_bit_program"), || {
        every_row(false);
    });
}

#[cfg(feature = "x64")]
#[test]
fn a_64_bit_program() {
    in_own_process(concat!(module_path!(), "::a_64_bit_program"), || {
        every_row(true);
    });
}
