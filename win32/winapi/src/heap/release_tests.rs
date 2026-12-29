//! A HeapCreate heap that grew by a segment and gave it back places its blocks where one that
//! never grew does; a segment whose free range the list can't find is not given back.

use super::{Core, FreeNode, LARGE_BLOCK};
use crate::test_util::in_own_process;
use runtime::Memory;

const BASE: u32 = 0x1_0000;

/// (In a process of its own: the guest memory's mappings and the pool of segments are global.)
#[test]
fn a_released_segment_leaves_no_trace() {
    in_own_process(
        concat!(module_path!(), "::a_released_segment_leaves_no_trace"),
        || {
            let mut m = runtime::Mappings::default();
            m.set_limit(0x40_0000);
            *crate::kernel32::mappings() = m;
            // The first segment and some room after it: the next one isn't adjacent.
            crate::kernel32::mappings().alloc("first segment".into(), 0x12_0000);
            let run = |grow: bool| {
                let mut mem = Memory::leak_new(0x40_0000);
                mem.null_page = false;
                let h = Core::created("test", BASE, 0x10_0000, 0x484, true, 4);
                let a = h.alloc(&mut mem, 0x40);
                let b = h.alloc(&mut mem, LARGE_BLOCK);
                let c = h.alloc(&mut mem, 0x9000);
                if grow {
                    // Neither fits in what is left of the first segment.
                    let blocks = [(); 2].map(|()| h.alloc(&mut mem, LARGE_BLOCK));
                    assert_eq!(h.segments.borrow().len(), 2);
                    for p in blocks {
                        assert!(h.free_live(&mut mem, p));
                    }
                    assert_eq!(h.segments.borrow().len(), 1, "given back");
                }
                let mut at = vec![a, b, c];
                for p in [b, a] {
                    assert!(h.free_live(&mut mem, p));
                }
                at.extend([0x40, LARGE_BLOCK, 0x200, 0x9000].map(|n| h.alloc(&mut mem, n)));
                assert_eq!(h.segments.borrow().len(), 1, "all fit in the first segment");
                at
            };
            assert_eq!(run(true), run(false));
        },
    );
}

/// The free list can go out of order when a program frees a pointer into the middle of a live
/// block, and a search by address can then miss a range that is in it. An empty segment whose
/// range the search misses stays: given back, its range would still be handed out.
#[test]
fn a_segment_whose_range_is_hidden_stays() {
    in_own_process(
        concat!(module_path!(), "::a_segment_whose_range_is_hidden_stays"),
        || {
            let mut m = runtime::Mappings::default();
            m.set_limit(0x40_0000);
            *crate::kernel32::mappings() = m;
            crate::kernel32::mappings().alloc("first segment".into(), 0x12_0000);
            let mut mem = Memory::leak_new(0x40_0000);
            mem.null_page = false;
            let h = Core::created("test", BASE, 0x10_0000, 0x484, true, 4);
            // Blocks too large for the bins, until one lands in a second segment.
            let mut blocks = Vec::new();
            while h.segments.borrow().len() < 2 {
                blocks.push(h.alloc(&mut mem, 0x9000));
                assert!(blocks.len() < 64, "the heap grew");
            }
            let Some(last) = blocks.pop() else {
                panic!("a block at least");
            };
            // The second segment's only block is freed: the segment is empty and kept (the only
            // empty one).
            assert!(h.free_live(&mut mem, last));
            assert_eq!(h.segments.borrow().len(), 2);
            let Some(all) = h.segments.borrow().get(1).map(|r| h.segment_blocks(r)) else {
                panic!("the second segment");
            };
            {
                // A range inside it, listed before it (what the stray free and an allocation
                // from the block leave): the search by address stops there.
                let mut f = h.freelist.borrow_mut();
                let Some((pos, node)) = f.nodes.starting_at(all.addr) else {
                    panic!("the empty segment's range");
                };
                assert_eq!(node, all);
                let inside = FreeNode {
                    addr: all.addr.wrapping_add(0x1000),
                    size: 0x2000,
                };
                f.nodes.insert(pos, inside);
                assert!(f.nodes.starting_at(all.addr).is_none(), "hidden");
            }
            h.release_empty_segment(1, all, true);
            assert_eq!(h.segments.borrow().len(), 2, "kept");
            let segments = h.segments.borrow();
            for node in h.freelist.borrow().nodes.iter() {
                assert!(
                    segments.iter().any(|r| r.contains(&node.addr)),
                    "the free range at {:#x} is in a segment",
                    node.addr
                );
            }
        },
    );
}
