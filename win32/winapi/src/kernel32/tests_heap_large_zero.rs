//! A large HeapAlloc block holds zeros, whatever a freed block left in the heap before it (deusex-web issue 3502).
//! HeapCreate's documentation: a growable heap takes a block above the limit of a fixed-size one ("slightly less than
//! 512 KB for a 32-bit process and slightly less than 1,024 KB for a 64-bit process") from VirtualAlloc, whose memory
//! "is automatically initialized to zero". Recorded: deusex-web tools/wineprobe/kernel32_heap_large_zero.c.

use super::*;
use crate::test_util::{context_of, in_own_process};
use crate::{Ptr, kernel32};
use runtime::Context;

const HEAP: u32 = 0x10000;

#[test]
fn a_large_block_is_zero_where_a_freed_one_was() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_large_block_is_zero_where_a_freed_one_was"
        ),
        body,
    );
}

fn body() {
    let mut ctx = context_of(0x1000000);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(HEAP, 0xe00000);
    let ctx = &mut ctx;
    let mut wrong = Vec::new();
    for bytes in [0x80000u32, 0xc0000, 0x100000, 0x400000] {
        let p = HeapAlloc(ctx, HEAP, HEAP_FLAGS::empty(), bytes);
        assert_ne!(p, 0);
        ctx.memory[p..][..bytes as usize].fill(0xaa);
        assert!(HeapFree(ctx, HEAP, 0, Ptr::new(p)));
        let p = HeapAlloc(ctx, HEAP, HEAP_FLAGS::empty(), bytes);
        assert_ne!(p, 0);
        let left = ctx.memory[p..][..bytes as usize]
            .iter()
            .filter(|&&b| b != 0)
            .count();
        if left != 0 {
            wrong.push(format!("{bytes:#x}: {left:#x} bytes left"));
        }
        assert!(HeapFree(ctx, HEAP, 0, Ptr::new(p)));
    }
    assert!(wrong.is_empty(), "blocks with old data: {wrong:?}");
}

/// HEAP_ZERO_MEMORY at the sizes around the limit, from HeapAlloc (with and without room for user
/// info) and from a HeapReAlloc that moves; and a block half over old bytes, half over new memory.
#[test]
fn asked_for_zeros_come_at_every_size() {
    in_own_process(
        concat!(module_path!(), "::asked_for_zeros_come_at_every_size"),
        sizes,
    );
}

fn sizes() {
    let mut ctx = context_of(0x1000000);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(HEAP, 0xe00000);
    let ctx = &mut ctx;
    let zero = HEAP_FLAGS::ZERO_MEMORY;
    let user_info = zero | HEAP_FLAGS::ADD_USER_INFO;
    let mut wrong = Vec::new();
    let dirty = |ctx: &mut Context, bytes: u32| {
        let p = HeapAlloc(ctx, HEAP, HEAP_FLAGS::empty(), bytes);
        assert_ne!(p, 0);
        ctx.memory[p..][..bytes as usize].fill(0xaa);
        assert!(HeapFree(ctx, HEAP, 0, Ptr::new(p)));
    };
    for bytes in [
        0x7efe8u32, 0x7eff0, 0x7eff4, 0x7eff5, 0x7eff8, 0x7effb, 0x7effc, 0x7effd, 0x7f000, 0x80000,
    ] {
        for (how, flags) in [("zero", zero), ("zero, user info", user_info)] {
            dirty(ctx, 0x100000);
            let p = HeapAlloc(ctx, HEAP, flags, bytes);
            assert_ne!(p, 0);
            if ctx.memory[p..][..bytes as usize].iter().any(|&b| b != 0) {
                wrong.push(format!("HeapAlloc {how} {bytes:#x}"));
            }
            assert!(HeapFree(ctx, HEAP, 0, Ptr::new(p)));
        }
        dirty(ctx, 0x100000);
        let p = HeapAlloc(ctx, HEAP, HEAP_FLAGS::empty(), 0x1000);
        ctx.memory[p..][..0x1000].fill(0xbb);
        let p = HeapReAlloc(ctx, HEAP, zero, Ptr::new(p), bytes);
        assert_ne!(p, 0);
        let block = &ctx.memory[p..][..bytes as usize];
        if block[..0x1000].iter().any(|&b| b != 0xbb) || block[0x1000..].iter().any(|&b| b != 0) {
            wrong.push(format!("HeapReAlloc {bytes:#x}"));
        }
        assert!(HeapFree(ctx, HEAP, 0, Ptr::new(p)));
    }
    // Its first 1 MB held a block, the rest never did.
    let p = HeapAlloc(ctx, HEAP, HEAP_FLAGS::empty(), 0x200000);
    if ctx.memory[p..][..0x200000].iter().any(|&b| b != 0) {
        wrong.push("a block over old and new memory".into());
    }
    assert!(wrong.is_empty(), "old bytes: {wrong:?}");
}
