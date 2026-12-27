//! _aligned_malloc, _aligned_free, _aligned_realloc.
// provenance: clean (expected behaviour: ticket 3574's second round, from Microsoft's pages of
// the three functions)

use super::*;
use crate::Uptr;
use crate::test_util::{context_with, in_own_process};
use runtime::Context;

const EINVAL: i32 = 22;
const ENOMEM: i32 = 12;

fn process() -> Context {
    let mut ctx = context_with(0x10_0000);
    crate::kernel32::init_state(0x40_0000, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x2_0000, 0x4_0000);
    ctx
}

#[test]
fn aligned_blocks() {
    in_own_process(concat!(module_path!(), "::aligned_blocks"), || {
        let mut ctx = process();
        let ctx = &mut ctx;
        for alignment in [1, 2, 8, 16, 64, 4096] {
            let p = _aligned_malloc(ctx, Uptr(100), Uptr(alignment));
            assert_ne!(p, 0, "{alignment}");
            assert_eq!(u64::from(p) % alignment, 0, "{alignment}: {p:#x}");
            assert_eq!(_msize(ctx, p), 100);
            _aligned_free(ctx, p);
        }
        for alignment in [0, 3, 48] {
            assert_eq!(_aligned_malloc(ctx, Uptr(100), Uptr(alignment)), 0);
            assert_eq!(errno_value(ctx), EINVAL, "{alignment}");
        }
        for size in [u64::from(u32::MAX), u64::MAX] {
            assert_eq!(_aligned_malloc(ctx, Uptr(size), Uptr(64)), 0);
            assert_eq!(errno_value(ctx), ENOMEM, "{size:#x}");
        }
        _aligned_free(ctx, 0);

        // A freed block is given back: more of them than the heap holds at once.
        for i in 0..64 {
            let p = _aligned_malloc(ctx, Uptr(0x8000), Uptr(64));
            assert_ne!(p, 0, "allocation {i}");
            _aligned_free(ctx, p);
        }

        let p = _aligned_realloc(ctx, 0, Uptr(8), Uptr(64));
        assert!(p != 0 && p % 64 == 0);
        ctx.memory.write::<u64>(p, 0x1122_3344_5566_7788);
        let q = _aligned_realloc(ctx, p, Uptr(200), Uptr(64));
        assert!(q != 0 && q % 64 == 0);
        assert_eq!(ctx.memory.read::<u64>(q), 0x1122_3344_5566_7788);
        let r = _aligned_realloc(ctx, q, Uptr(4), Uptr(64));
        assert_eq!(ctx.memory.read::<u32>(r), 0x5566_7788);
        assert_eq!(_msize(ctx, r), 4);
        // A failure leaves the block.
        assert_eq!(_aligned_realloc(ctx, r, Uptr(8), Uptr(3)), 0);
        assert_eq!(_msize(ctx, r), 4);
        assert_eq!(_aligned_realloc(ctx, r, Uptr(0), Uptr(64)), 0);
    });
}

#[cfg(feature = "x64")]
#[test]
fn aligned_blocks_x64() {
    use crate::test_util::call_win64;
    in_own_process(concat!(module_path!(), "::aligned_blocks_x64"), || {
        let mut ctx = process();
        let p = call_win64(&mut ctx, _aligned_malloc_win64, &[100, 64]);
        assert!(p != 0 && p % 64 == 0);
        // SIZE_Ts: 4 GB and 16 bytes is not 16 bytes.
        let huge = 0x1_0000_0010;
        assert_eq!(call_win64(&mut ctx, _aligned_malloc_win64, &[huge, 64]), 0);
        assert_eq!(
            call_win64(&mut ctx, _aligned_realloc_win64, &[p, huge, 64]),
            0
        );
        let q = call_win64(&mut ctx, _aligned_realloc_win64, &[p, 200, 64]);
        assert!(q != 0 && q % 64 == 0);
        call_win64(&mut ctx, _aligned_free_win64, &[q]);
    });
}
