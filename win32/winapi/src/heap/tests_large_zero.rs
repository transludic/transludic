//! Large blocks come zeroed wherever their memory was before (deusex-web issue 3502): in a mapping the
//! program released, and where a freed block lay.

use super::*;
use crate::test_util::in_own_process;

const LIMIT: usize = 0x100_0000;

#[test]
fn a_large_block_is_zero_in_reused_mappings() {
    in_own_process(
        concat!(module_path!(), "::a_large_block_is_zero_in_reused_mappings"),
        body,
    );
}

fn body() {
    let mut mem = Memory::leak_new(LIMIT);
    mem.null_page = false;
    let mut m = runtime::Mappings::default();
    m.set_limit(LIMIT);
    *crate::kernel32::mappings() = m;
    crate::kernel32::mappings().alloc("low".into(), 0x1000);
    // What the program mapped, used and released: the heap's segments go there.
    let old = crate::kernel32::mappings().alloc("old".into(), 0x80_0000);
    mem[old..][..0x80_0000].fill(0xaa);
    assert!(crate::kernel32::mappings().remove(old, "old"));

    let heap = Core::create("test", 0x1000, 0x1000);
    heap.alloc(&mut mem, 0xf00);
    heap.alloc(&mut mem, 0x800); // the second segment, which stays in use
    let mut wrong = Vec::new();
    for bytes in [0x8_0000u32, 0x10_0000, 0x18_0000, 0x10_0000, 0x20_0000] {
        let at = heap.alloc(&mut mem, bytes);
        assert_eq!(heap.size(&mut mem, at), bytes);
        assert!((old..old + 0x80_0000).contains(&at), "{at:#x}");
        let block = &mut mem[at..][..bytes as usize];
        let left = block.iter().filter(|&&b| b != 0).count();
        if left != 0 {
            wrong.push(format!("{bytes:#x} at {at:#x}: {left:#x} bytes left"));
        }
        block.fill(0xbb);
        heap.free(&mut mem, at);
    }
    assert!(wrong.is_empty(), "blocks with old data: {wrong:?}");
}

/// Growing the heap for a small block clears nothing, wherever the segment lies: only a large block
/// has to be zero, and it is, from the same segment.
#[test]
fn a_segment_for_small_blocks_is_cleared_only_where_a_large_one_goes() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_segment_for_small_blocks_is_cleared_only_where_a_large_one_goes"
        ),
        || {
            let mut mem = Memory::leak_new(LIMIT);
            mem.null_page = false;
            let mut m = runtime::Mappings::default();
            m.set_limit(LIMIT);
            *crate::kernel32::mappings() = m;
            crate::kernel32::mappings().alloc("low".into(), 0x1000);
            let old = crate::kernel32::mappings().alloc("old".into(), 0x80_0000);
            mem[old..][..0x80_0000].fill(0xaa);
            assert!(crate::kernel32::mappings().remove(old, "old"));

            let heap = Core::create("test", 0x1000, 0x40_0000);
            heap.alloc(&mut mem, 0xf00);
            let small = heap.alloc(&mut mem, 0x800);
            let rest = small + 0x1000..old + 0x40_0000;
            assert!(mem[rest.start..rest.end].iter().all(|&b| b == 0xaa));
            let large = heap.alloc(&mut mem, 0x8_0000);
            assert!(rest.contains(&large) && rest.contains(&(large + 0x8_0000)));
            assert!(mem[large..][..0x8_0000].iter().all(|&b| b == 0));
            let after = large + 0x8_0000 + 0x10..rest.end;
            assert!(mem[after.start..after.end].iter().all(|&b| b == 0xaa));
        },
    );
}
