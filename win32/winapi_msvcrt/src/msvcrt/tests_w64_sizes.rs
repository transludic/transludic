//! A 64-bit program's size_t arguments are whole (ticket 3594): malloc, calloc and realloc
//! refuse what no heap holds, and string and file functions don't work with a low half. The
//! allocators' checks name their rows of kernel32/testdata/huge_sizes.w64.wine.txt ("huge" is
//! 0x7fffffffffff0000 there, "max" all ones). Upper halves a 32-bit value leaves undefined are
//! poisoned.

use super::*;
use crate::test_util::{call_win64, context_with, in_own_process};
use runtime::{Cont, Context};

const P: u64 = 0x7777_7777_0000_0000;
const HUGE: u64 = 0x7fff_ffff_ffff_0000;
const MAX: u64 = u64::MAX;
const CUT: u64 = 0x1_0000_0010;
const SIZES: [u64; 4] = [HUGE, MAX, CUT, 0x1_0000_0000];
const UNTOUCHED: u32 = 0xdead_beef;
const A: u32 = 0x4000;
const B: u32 = 0x4100;

fn process() -> Context {
    let mut ctx = context_with(0x10_0000);
    crate::kernel32::init_state(0x40_0000, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x2_0000, 0x4_0000);
    ctx.cpu.long_mode = true;
    ctx
}

/// The call's result, the last error it leaves over UNTOUCHED and errno over 0.
fn call(ctx: &mut Context, f: fn(&mut Context) -> Cont, args: &[u64]) -> (u64, u32, u32) {
    crate::kernel32::set_last_error(UNTOUCHED);
    let errno = _errno(ctx);
    ctx.memory.write::<u32>(errno, 0);
    let result = call_win64(ctx, f, args);
    let errno = ctx.memory.read::<u32>(errno);
    (result, crate::last_error::last_error(), errno)
}

/// Rows "malloc huge: 0, last error 8, errno 12", "calloc 1 huge: 0, last error 8, errno 0",
/// "realloc huge: 0, last error 8, errno 0", the "max" ones, and "calloc whose product wraps
/// (to 0): 0, last error 3735928559, errno 12".
#[test]
fn allocators() {
    in_own_process(concat!(module_path!(), "::allocators"), || {
        let mut ctx = process();
        let ctx = &mut ctx;
        let (block, ..) = call(ctx, malloc_win64, &[16]);
        assert_ne!(block, 0);
        ctx.memory.write::<u64>(block as u32, 0x1122_3344_5566_7788);
        for size in SIZES {
            assert_eq!(call(ctx, malloc_win64, &[size]), (0, 8, 12), "{size:#x}");
            assert_eq!(call(ctx, calloc_win64, &[1, size]), (0, 8, 0), "{size:#x}");
            assert_eq!(call(ctx, calloc_win64, &[size, 1]), (0, 8, 0), "{size:#x}");
            let r = call(ctx, realloc_win64, &[block, size]);
            assert_eq!(r, (0, 8, 0), "realloc {size:#x}");
            assert_eq!(call(ctx, _msize_win64, &[block]).0, 16);
            assert_eq!(ctx.memory.read::<u64>(block as u32), 0x1122_3344_5566_7788);
        }
        for args in [[MAX / 2, 4], [1 << 32, 1 << 32]] {
            let r = call(ctx, calloc_win64, &args);
            assert_eq!(r, (0, UNTOUCHED, 12), "{args:x?}");
        }
    });
}

/// A length whose low half is 2 reads past 2 (no row: size_t's width).
#[test]
fn bounded_string_functions() {
    in_own_process(
        concat!(module_path!(), "::bounded_string_functions"),
        || {
            let mut ctx = process();
            let ctx = &mut ctx;
            assert!(crate::guest::write_bytes(&mut ctx.memory, A, b"abcdef\0"));
            assert!(crate::guest::write_bytes(&mut ctx.memory, B, b"abcxyz\0"));
            let long = 0x1_0000_0002;
            let (a, b) = (u64::from(A), u64::from(B));
            assert_eq!(call(ctx, strnlen_win64, &[a, long]).0, 6);
            assert_ne!(call(ctx, strncmp_win64, &[a, b, long]).0 as u32, 0);
            assert_ne!(call(ctx, memcmp_win64, &[a, b, long]).0 as u32, 0);
            let found = call(ctx, memchr_win64, &[a, P | u64::from(b'e'), long]).0;
            assert_eq!(found, a + 4);
        },
    );
}

/// A copy or a fill of 4 GB or more can't be done (Windows faults): nothing is written, not the
/// low half's worth.
#[test]
fn huge_copies_do_nothing() {
    in_own_process(concat!(module_path!(), "::huge_copies_do_nothing"), || {
        let mut ctx = process();
        let ctx = &mut ctx;
        assert!(crate::guest::write_bytes(&mut ctx.memory, A, b"abcdef\0"));
        let (a, b) = (u64::from(A), u64::from(B));
        for size in SIZES {
            for copy in [memcpy_win64 as fn(&mut Context) -> Cont, memmove_win64] {
                assert_eq!(call(ctx, copy, &[b, a, size]).0, b);
            }
            assert_eq!(call(ctx, strncpy_win64, &[b, a, size]).0, b);
            assert_eq!(call(ctx, memset_win64, &[b, P | 0x5a, size]).0, b);
            assert_eq!(ctx.memory.read::<u64>(B), 0, "{size:#x}");
        }
    });
}
