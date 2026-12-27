//! P39: trimming or draining exact-size bins must release grown segments that become empty.

use super::{Core, pool_stats};
use crate::test_util::in_own_process;
use runtime::Memory;

const BASE: u32 = 0x1_0000;
const MEM_SIZE: usize = 0x100_0000; // 16 MiB

/// Allocating a burst of binned-size blocks across multiple grown segments and freeing them all
/// triggers `trim_bins`; empty grown segments must be released back to POOL.
#[test]
fn trim_bins_releases_empty_grown_segments() {
    in_own_process(
        concat!(module_path!(), "::trim_bins_releases_empty_grown_segments"),
        || {
            let mut m = runtime::Mappings::default();
            m.set_limit(MEM_SIZE);
            *crate::kernel32::mappings() = m;
            crate::kernel32::mappings().alloc("first segment".into(), 0x12_0000);
            let mut mem = Memory::leak_new(MEM_SIZE);
            mem.null_page = false;

            let h = Core::created("test", BASE, 0x10_0000, 0x484, true, 4);

            // Fill segment 0 with 4 KiB blocks, then grow to 4 segments with 8 KiB blocks.
            let mut blocks_4k = Vec::new();
            while h.segments.borrow().len() == 1 {
                blocks_4k.push(h.alloc(&mut mem, 4000));
            }
            // The last 4 KiB block triggered segment 1; keep it in blocks_8k's segment group.
            let mut blocks_8k = vec![blocks_4k.pop().unwrap()];
            while h.segments.borrow().len() < 4 {
                blocks_8k.push(h.alloc(&mut mem, 8000));
            }
            // Allocate a few more in segment 3 so it isn't trivially 1 block.
            for _ in 0..8 {
                blocks_8k.push(h.alloc(&mut mem, 8000));
            }
            let peak_segs = h.segments.borrow().len();
            assert_eq!(peak_segs, 4);

            // Free all 8 KiB blocks (landing in bin 8K, with trims along the way), then free the
            // 4 KiB blocks so trim_bins with keep_bin = 4K drains the entire 8 KiB bin.
            for p in blocks_8k {
                assert!(h.free_live(&mut mem, p));
            }
            for p in blocks_4k {
                assert!(h.free_live(&mut mem, p));
            }

            let after_segs = h.segments.borrow().len();
            assert!(
                after_segs <= 2,
                "expected empty grown segments released after trim_bins (peak {peak_segs}, now {after_segs})"
            );
            assert!(
                pool_stats().0 > 0,
                "expected released segments returned to POOL"
            );
        },
    );
}

/// When `drain_all_bins` empties bins during an allocation miss, any grown segments that become
/// empty must be released back to POOL.
#[test]
fn drain_all_bins_releases_empty_grown_segments() {
    in_own_process(
        concat!(
            module_path!(),
            "::drain_all_bins_releases_empty_grown_segments"
        ),
        || {
            let mut m = runtime::Mappings::default();
            m.set_limit(MEM_SIZE);
            *crate::kernel32::mappings() = m;
            crate::kernel32::mappings().alloc("first segment".into(), 0x12_0000);
            let mut mem = Memory::leak_new(MEM_SIZE);
            mem.null_page = false;

            let h = Core::created("test", BASE, 0x10_0000, 0x484, true, 4);

            // Fill segment 0 so subsequent allocations grow segments 1, 2, 3.
            let _hold0 = h.alloc(&mut mem, 0xf_f000);
            assert_eq!(h.segments.borrow().len(), 1);

            // Each grown segment gets medium non-binned blocks (below LARGE_BLOCK) plus one 8 KiB
            // binned block forced into that segment, then a non-binned filler so < 8 KiB remains.
            let mut non_binned = Vec::new();
            let mut smalls = Vec::new();

            // Segment 1 (1 MiB): 2 x 0x7_c000 = 0xf_8000, leaving ~32 KiB.
            non_binned.push(h.alloc(&mut mem, 0x7_c000));
            assert_eq!(h.segments.borrow().len(), 2);
            non_binned.push(h.alloc(&mut mem, 0x7_c000));
            let s1 = h.alloc(&mut mem, 8000);
            assert!(h.segments.borrow()[1].contains(&s1));
            smalls.push(s1);
            non_binned.push(h.alloc(&mut mem, 0x5800));
            assert_eq!(h.segments.borrow().len(), 2);

            // Segment 2 (2 MiB): 4 x 0x7_e000 = 0x1f_8000, leaving ~32 KiB.
            for _ in 0..4 {
                non_binned.push(h.alloc(&mut mem, 0x7_e000));
            }
            assert_eq!(h.segments.borrow().len(), 3);
            let s2 = h.alloc(&mut mem, 8000);
            assert!(h.segments.borrow()[2].contains(&s2));
            smalls.push(s2);
            non_binned.push(h.alloc(&mut mem, 0x5800));
            assert_eq!(h.segments.borrow().len(), 3);

            // Segment 3 (4 MiB): 8 x 0x7_e000 = 0x3f_0000, leaving ~64 KiB.
            for _ in 0..8 {
                non_binned.push(h.alloc(&mut mem, 0x7_e000));
            }
            assert_eq!(h.segments.borrow().len(), 4);
            let s3 = h.alloc(&mut mem, 8000);
            assert!(h.segments.borrow()[3].contains(&s3));
            smalls.push(s3);

            // Free all non-binned blocks first: each grown segment still holds its live 8 KiB block,
            // so none is empty yet.
            for p in non_binned {
                assert!(h.free_live(&mut mem, p));
            }
            assert_eq!(h.segments.borrow().len(), 4);

            // Free the three 8 KiB blocks: total 24 KiB << bin_budget (1 MiB), so no trim_bins;
            // all three stay in bins and keep segments 1, 2, 3 non-empty.
            for p in smalls {
                assert!(h.free_live(&mut mem, p));
            }
            assert_eq!(h.segments.borrow().len(), 4);

            // Request a block that only fits after drain_all_bins coalesces segment 3.
            let need = h.alloc(&mut mem, 0x3f_8000);
            assert_ne!(need, 0);

            // Segments 1 and 2 became completely empty on drain_all_bins; at least one must be
            // released (keeping at most one empty grown segment).
            let after_segs = h.segments.borrow().len();
            assert!(
                after_segs < 4,
                "expected empty grown segment released after drain_all_bins, still have {after_segs}"
            );
            assert!(
                pool_stats().0 > 0,
                "expected released segment returned to POOL"
            );
        },
    );
}
