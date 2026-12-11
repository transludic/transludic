//! GlobalSize of a freed block (issue 1409).
use super::*;
use crate::test_util::{context, in_own_process};

// Ported from Wine's dlls/kernel32/tests/heap.c test_GlobalAlloc 1379-1386 (GlobalSize of a
// moveable block after GlobalFree is 0), with the error from dlls/kernel32/heap.c LocalSize (a
// handle that is no block: ERROR_INVALID_HANDLE).
/// GlobalSize of a freed block, moveable or fixed, small (binned) or large (back in the free
/// list), is 0 with ERROR_INVALID_HANDLE; a live block keeps its size.
#[test]
fn global_size_of_a_freed_block() {
    in_own_process(
        concat!(module_path!(), "::global_size_of_a_freed_block"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            for (flags, bytes) in [
                (GMEM::MOVEABLE, 20),
                (GMEM::empty(), 20),
                (GMEM::MOVEABLE, 0x1800),
                (GMEM::empty(), 0x1800),
            ] {
                let keep = GlobalAlloc(&mut ctx, GMEM::empty(), 8);
                let h = GlobalAlloc(&mut ctx, flags, bytes);
                assert_ne!(h, 0);
                assert_eq!(GlobalSize(&mut ctx, h), bytes);
                assert_eq!(GlobalFree(&mut ctx, crate::Ptr::new(h)), 0);
                set_last_error(0xdeadbeef);
                assert_eq!(GlobalSize(&mut ctx, h), 0, "{flags:?} {bytes:#x}");
                assert_eq!(last_error(), 6);
                assert_eq!(GlobalSize(&mut ctx, keep), 8);
            }
        },
    );
}
