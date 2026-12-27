//! Review of 919905734 (deusex-web issue 3502): where a large block still holds old bytes, and a request for
//! which the segment made for it is too small.

use super::*;
use crate::test_util::in_own_process;

const LIMIT: usize = 0x100_0000;

fn guest() -> Memory<'static> {
    let mut mem = Memory::leak_new(LIMIT);
    mem.null_page = false;
    let mut m = runtime::Mappings::default();
    m.set_limit(LIMIT);
    *crate::kernel32::mappings() = m;
    crate::kernel32::mappings().alloc("low".into(), 0x1000);
    mem
}

/// The first segment of `Core::create` (DirectSound's buffers: 4 MB, winmm's mmio heap: 1 MB) lies where the
/// program released memory it had used: a large block from it is zero, as one from a later segment is.
#[test]
fn a_large_block_is_zero_in_the_first_segment() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_large_block_is_zero_in_the_first_segment"
        ),
        || {
            let mut mem = guest();
            let old = crate::kernel32::mappings().alloc("old".into(), 0x80_0000);
            mem[old..][..0x80_0000].fill(0xaa);
            assert!(crate::kernel32::mappings().remove(old, "old"));
            let heap = Core::create("test", 4 << 20, 4 << 20);
            let at = heap.alloc(&mut mem, 0x8_0000);
            assert!((old..old + 0x40_0000).contains(&at), "{at:#x}");
            let left = mem[at..][..0x8_0000].iter().filter(|&&b| b != 0).count();
            assert_eq!(left, 0, "bytes left");
        },
    );
}

/// A large block that needs a segment of its own size gets one it fits in, whatever its size is mod 4096: there
/// is room for it in the guest memory.
#[test]
fn a_segment_made_for_a_large_block_holds_it() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_segment_made_for_a_large_block_holds_it"
        ),
        || {
            let mut failed = Vec::new();
            for under in (0..=64u32).step_by(4) {
                let mut mem = guest();
                let heap = Core::create("test", 0x1000, 0x1000);
                let bytes = 0x20_0000 - under;
                if heap.try_alloc(&mut mem, bytes).is_none() {
                    failed.push(format!("{bytes:#x}"));
                }
            }
            assert!(failed.is_empty(), "no block for {failed:?}");
        },
    );
}
