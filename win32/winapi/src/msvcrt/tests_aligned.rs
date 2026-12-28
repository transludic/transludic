//! _aligned_malloc, _aligned_free, _aligned_realloc.
// provenance: clean (expected behaviour: ticket 3574's briefs, from Microsoft's pages of the
// three functions)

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
        for alignment in [3, 48] {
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

/// What Microsoft's msvcr71 7.10.3052.4 did (ticket 3574's probe msvcr71_aligned.c, run under
/// Wine 12). Two lines are Wine's instead: a size near 4 GB, where 7.10's sum wraps around and
/// it hands out a block too small (not copied).
// provenance: clean Microsoft msvcr71.dll 7.10 _aligned_malloc _aligned_realloc _aligned_free (observed)
#[test]
fn msvcr71_lines() {
    in_own_process(concat!(module_path!(), "::msvcr71_lines"), || {
        let mut ctx = process();
        let ctx = &mut ctx;
        let answer = |p: u32| if p == 0 { "NULL" } else { "block" };

        for alignment in [0u32, 1, 2, 3, 4, 8, 16, 32, 64, 127, 128, 4096] {
            set_errno(ctx, 0);
            let p = _aligned_malloc(ctx, Uptr(100), Uptr(alignment.into()));
            let valid = alignment == 0 || alignment.is_power_of_two();
            assert_eq!(
                (p != 0, errno_value(ctx)),
                (valid, if valid { 0 } else { EINVAL }),
                "malloc(100, {alignment})"
            );
            // Alignment 0 gets malloc's 16.
            let to = if alignment == 0 { 16 } else { alignment };
            assert!(p == 0 || p % to == 0, "malloc(100, {alignment}): {p:#x}");
            _aligned_free(ctx, p);
        }
        let cases = [
            (0u32, 16u32, "block", 0),
            (0, 3, "NULL", EINVAL),
            (0xffff_fff0, 64, "NULL", ENOMEM),
            (0x7fff_0000, 64, "NULL", ENOMEM),
        ];
        for (size, alignment, block, errno) in cases {
            set_errno(ctx, 0);
            let p = _aligned_malloc(ctx, Uptr(size.into()), Uptr(alignment.into()));
            assert_eq!(
                (answer(p), errno_value(ctx)),
                (block, errno),
                "malloc({size:#x}, {alignment})"
            );
            _aligned_free(ctx, p);
        }
        set_errno(ctx, 77);
        _aligned_free(ctx, 0);
        assert_eq!(errno_value(ctx), 77, "free(NULL)");

        let realloc = |ctx: &mut Context, p: u32, size: u32, alignment: u32| {
            set_errno(ctx, 0);
            let q = _aligned_realloc(ctx, p, Uptr(size.into()), Uptr(alignment.into()));
            (q, answer(q), errno_value(ctx))
        };
        let (p, block, errno) = realloc(ctx, 0, 50, 32);
        assert_eq!((block, errno), ("block", 0), "realloc(NULL, 50, 32)");
        let (_, block, errno) = realloc(ctx, p, 0, 32);
        assert_eq!((block, errno), ("NULL", 0), "realloc(p, 0, 32)");
        let (_, block, errno) = realloc(ctx, 0, 0, 32);
        assert_eq!((block, errno), ("block", 0), "realloc(NULL, 0, 32)");

        let p = _aligned_malloc(ctx, Uptr(20), Uptr(32));
        let bytes: Vec<u8> = (0..20).collect();
        assert!(crate::guest::write_bytes(&mut ctx.memory, p, &bytes));
        let kept = |ctx: &Context, at: u32| {
            (0..20u8)
                .take_while(|&k| ctx.memory.read::<u8>(at + u32::from(k)) == k)
                .count()
        };
        let (_, block, errno) = realloc(ctx, p, 20, 3);
        assert_eq!((block, errno), ("NULL", EINVAL), "realloc(p, 20, 3)");
        let (_, block, errno) = realloc(ctx, p, 0xffff_fff0, 32);
        assert_eq!(
            (block, errno),
            ("NULL", ENOMEM),
            "realloc(p, 0xfffffff0, 32)"
        );
        assert_eq!(kept(ctx, p), 20, "after both");
        let (q, block, errno) = realloc(ctx, p, 3000, 32);
        assert_eq!((block, kept(ctx, q), errno), ("block", 20, 0));
        let (_, block, errno) = realloc(ctx, q, 3000, 256);
        assert_eq!((block, errno), ("block", 0), "another alignment");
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
