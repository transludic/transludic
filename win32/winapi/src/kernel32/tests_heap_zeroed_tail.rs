// SPDX-License-Identifier: Apache-2.0
//! HEAP_ZERO_MEMORY clears a block up to the next multiple of the pointer size: 4 bytes in a
//! 32-bit program, 8 in a 64-bit one. Recorded in both widths under Wine 12
//! (testdata/heap_tail_modules{,.w64}.wine.txt, "HeapCreate heap: 17 bytes, tail to 24: ... tail
//! bytes set 0"); the check is dlls/kernel32/tests/heap.c 3455-3494's.
//! The sizes here leave the tail inside the block's own room in our heap, so writing it touches
//! no other block.
// provenance: wine-data dlls/kernel32/tests/heap.c 3455-3494 (test expectations)

use super::*;
use crate::Ptr;
use crate::test_util::{context_with, in_own_process};
use runtime::Context;

fn program(long_mode: bool) -> Context {
    #[cfg_attr(not(feature = "x64"), allow(unused_mut))]
    let mut ctx = context_with(0x800_0000);
    init_state(0x40_0000, 0..0);
    {
        let mut m = mappings();
        m.set_limit(0x800_0000);
        assert!(m.reserve_at("null".into(), 0, 0x10000));
    }
    let heap = crate::heap::Heap::create("process heap", 0x10000, 0x10000).for_program(long_mode);
    lock().process_heap = heap;
    #[cfg(feature = "x64")]
    {
        ctx.cpu.long_mode = long_mode;
    }
    ctx
}

/// The tail bytes that aren't 0 in a HEAP_ZERO_MEMORY block of `size` bytes, after a block of
/// that size with its tail written was freed.
fn tail_left(ctx: &mut Context, heap: u32, size: u32, pointer: u32) -> u32 {
    let end = size.next_multiple_of(pointer);
    let p = HeapAlloc(ctx, heap, HEAP_FLAGS::empty(), size);
    assert_ne!(p, 0);
    for at in 0..end {
        ctx.memory.write::<u8>(p + at, 0xcc);
    }
    assert!(HeapFree(ctx, heap, 0, Ptr::new(p)));
    let q = HeapAlloc(ctx, heap, HEAP_FLAGS::ZERO_MEMORY, size);
    assert_ne!(q, 0);
    for at in 0..size {
        assert_eq!(ctx.memory.read::<u8>(q + at), 0, "{size} bytes: byte {at}");
    }
    let left = (size..end).filter(|&at| ctx.memory.read::<u8>(q + at) != 0);
    let left = left.count() as u32;
    assert!(HeapFree(ctx, heap, 0, Ptr::new(q)));
    left
}

/// A HEAP_ZERO_MEMORY block changes nothing of the block after it, at sizes whose tail reaches
/// up to where our heap has that block's header.
fn neighbours_are_kept(ctx: &mut Context) {
    for size in [9, 10, 12, 25, 28, 41, 44, 105, 1033, 4108] {
        let heap = HeapCreate(ctx, 0, 0, 0);
        assert_ne!(heap, 0);
        let none = HEAP_FLAGS::empty();
        let p = HeapAlloc(ctx, heap, none, size);
        let next = HeapAlloc(ctx, heap, none, 40);
        assert!(p != 0 && next > p);
        for at in 0..40 {
            ctx.memory.write::<u8>(next + at, 0x5a);
        }
        assert!(HeapFree(ctx, heap, 0, Ptr::new(p)));
        let q = HeapAlloc(ctx, heap, HEAP_FLAGS::ZERO_MEMORY, size);
        assert_eq!(q, p, "{size} bytes: the block before the neighbour again");
        assert_eq!(HeapSize(ctx, heap, 0, Ptr::new(next)), 40, "{size} bytes");
        assert!(HeapValidate(ctx, heap, 0, next), "{size} bytes");
        let kept = (0..40).all(|at| ctx.memory.read::<u8>(next + at) == 0x5a);
        assert!(kept, "{size} bytes: the neighbour changed");
        assert!(HeapFree(ctx, heap, 0, Ptr::new(next)), "{size} bytes");
        assert!(HeapDestroy(ctx, heap));
    }
}

fn every_row(long_mode: bool) {
    let mut ctx = program(long_mode);
    let ctx = &mut ctx;
    let pointer = if long_mode { 8 } else { 4 };
    let mut wrong = Vec::new();
    for own_heap in [true, false] {
        let heap = if own_heap {
            HeapCreate(ctx, 0, 0, 0)
        } else {
            GetProcessHeap(ctx)
        };
        assert_ne!(heap, 0);
        for size in [
            1, 2, 4, 17, 20, 33, 49, 68, 129, 257, 513, 1025, 4097, 16385, 65537,
        ] {
            let left = tail_left(ctx, heap, size, pointer);
            if left != 0 {
                wrong.push((own_heap, size, left));
            }
        }
    }
    assert_eq!(wrong, [], "(heap of its own, size, tail bytes not 0)");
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

#[test]
fn a_32_bit_programs_next_block_is_kept() {
    let name = concat!(module_path!(), "::a_32_bit_programs_next_block_is_kept");
    in_own_process(name, || neighbours_are_kept(&mut program(false)));
}

#[cfg(feature = "x64")]
#[test]
fn a_64_bit_programs_next_block_is_kept() {
    let name = concat!(module_path!(), "::a_64_bit_programs_next_block_is_kept");
    in_own_process(name, || neighbours_are_kept(&mut program(true)));
}
