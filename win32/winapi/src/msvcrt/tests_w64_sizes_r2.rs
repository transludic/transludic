//! The C runtime's rows of kernel32/testdata/huge_sizes.wine.txt, for 32-bit callers ("huge" is
//! 0x7fff0000 there, "max" all ones). Where ours is known to differ, both answers are listed.

use super::*;
use crate::test_util::{context_with, in_own_process};

const UNTOUCHED: u32 = 0xdead_beef;

/// (the result, the last error over UNTOUCHED, errno over 0)
type Answer = (u32, u32, u32);

/// Rows "malloc ...: 0, last error 8, errno 12", "calloc 1 ...: 0, last error 8, errno 0",
/// "realloc ...: 0, last error 8, errno 0", "calloc whose product wraps (to 0): 0, last error
/// 3735928559, errno 12". Ours leaves the last error alone for a 32-bit program and sets errno
/// ENOMEM for calloc and realloc too.
#[test]
fn allocators() {
    in_own_process(concat!(module_path!(), "::allocators"), || {
        let mut ctx = context_with(0x10_0000);
        let ctx = &mut ctx;
        crate::kernel32::init_state(0x40_0000, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x2_0000, 0x4_0000);
        let block = malloc(ctx, 16);
        assert_ne!(block, 0);
        let answer =
            |ctx: &mut runtime::Context, call: &dyn Fn(&mut runtime::Context) -> u32| -> Answer {
                crate::kernel32::set_last_error(UNTOUCHED);
                let errno = _errno(ctx);
                ctx.memory.write::<u32>(errno, 0);
                let result = call(ctx);
                let errno = ctx.memory.read::<u32>(errno);
                (result, crate::last_error::last_error(), errno)
            };
        let ours: Answer = (0, UNTOUCHED, 12);
        for size in [0x7fff_0000, u32::MAX] {
            // Recorded (0, 8, 12), (0, 8, 0) and (0, 8, 0).
            let got = answer(ctx, &|c| malloc(c, size));
            assert_eq!(got, ours, "malloc {size:#x}");
            let got = answer(ctx, &|c| calloc(c, 1, size));
            assert_eq!(got, ours, "calloc 1 {size:#x}");
            let got = answer(ctx, &|c| realloc(c, block, size));
            assert_eq!(got, ours, "realloc {size:#x}");
            assert_eq!(_msize(ctx, block), 16);
        }
        // As recorded.
        for (count, size) in [(u32::MAX / 2, 4), (0x1_0000, 0x1_0000)] {
            let got = answer(ctx, &|c| calloc(c, count, size));
            assert_eq!(got, ours, "calloc {count:#x} * {size:#x}");
        }
    });
}
