//! A HeapCreate heap that grew by a segment and gave it back places its blocks where one that
//! never grew does.

use super::{Heap, LARGE_BLOCK};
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
                let h = Heap::created("test", BASE, 0x10_0000, 0x484, true, 4);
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
