//! A large HeapAlloc block holds zeros, whatever a freed block left in the heap before it (deusex-web issue 3502).
//! HeapCreate's documentation: a growable heap takes a block above the limit of a fixed-size one ("slightly less than
//! 512 KB for a 32-bit process and slightly less than 1,024 KB for a 64-bit process") from VirtualAlloc, whose memory
//! "is automatically initialized to zero". Recorded: deusex-web tools/wineprobe/kernel32_heap_large_zero.c.

use super::*;
use crate::test_util::{context_of, in_own_process};
use crate::{Ptr, kernel32};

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
