//! The locale objects' layout and references: _get_current_locale's _locale_t and threadlocinfo
//! in 64-bit programs (issue 0914), and _free_locale dropping the references of the locale it is
//! given (issue 0915).
//!
//! Expected values are ABI facts and Wine's behaviour:
//! - struct threadlocaleinfostruct (Wine: include/msvcrt/corecrt.h, _MSVCR_VER < 140) on x64:
//!   lc_category at 0x48 (32 bytes each: locale, wlocale, refcount, wrefcount), lc_clike 0x108,
//!   mb_cur_max 0x10c, lconv_intl_refcount 0x110, lconv 0x128, pctype 0x140, lc_time_curr 0x158;
//!   _locale_t is { locinfo, mbcinfo }, 16 bytes.
//! - __lc_time_data (Wine: dlls/msvcrt/msvcrt.h, msvcrt.dll) on x64: str[43] at 0, lcid 0x158,
//!   unk 0x15c, refcount 0x160, wstr[43] at 0x168.
//! - Wine's dlls/msvcrt/locale.c _free_locale: free_locale_noalloc (free_locinfo(locale->locinfo),
//!   free_mbcinfo(locale->mbcinfo)), then free(locale).

use runtime::Context;

use super::*;
use crate::test_util::in_own_process;

/// A context with room for several locales' threadlocinfos on the process heap.
fn big_ctx() -> Context {
    let ctx = crate::test_util::context_with(0x80000);
    crate::kernel32::init_state(0x40_0000, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x70000);
    ctx
}

fn i32_at(ctx: &Context, a: u32) -> i32 {
    ctx.memory.read::<i32>(a)
}

/// Issue 0915: _free_locale drops the references of the locale it is given, not of the
/// current one.
#[test]
fn free_locale_releases_its_own_locale() {
    in_own_process(
        concat!(module_path!(), "::free_locale_releases_its_own_locale"),
        || {
            let mut ctx = big_ctx();
            let c_loc = _get_current_locale(&mut ctx);
            let c_info = ctx.memory.read::<u32>(c_loc);
            let p = super::tests::put(&mut ctx, 0x2000, b"German");
            assert_ne!(setlocale(&mut ctx, 0, p), 0);
            let g_loc = _get_current_locale(&mut ctx);
            let g_info = ctx.memory.read::<u32>(g_loc);
            assert_ne!(g_info, c_info);
            let (c_before, g_before) = (i32_at(&ctx, c_info), i32_at(&ctx, g_info));
            _free_locale(&mut ctx, c_loc);
            assert_eq!(
                i32_at(&ctx, c_info),
                c_before - 1,
                "the C locale's refcount"
            );
            assert_eq!(
                i32_at(&ctx, g_info),
                g_before,
                "the current (German) refcount"
            );
            _free_locale(&mut ctx, g_loc);
            assert_eq!(i32_at(&ctx, g_info), g_before - 1);
        },
    );
}

/// Issue 0914: in a 64-bit program the _locale_t and threadlocinfo have 8-byte pointers.
#[cfg(feature = "x64")]
#[test]
fn locale_layout_x64() {
    in_own_process(concat!(module_path!(), "::locale_layout_x64"), || {
        let mut ctx = big_ctx();
        ctx.cpu.long_mode = true;
        let loc = _get_current_locale(&mut ctx);
        assert_ne!(loc, 0);
        assert!(
            heap::_msize(&mut ctx, loc) >= 16,
            "_locale_t holds two pointers"
        );
        let ptr = |ctx: &Context, a: u32| -> u32 {
            let v = ctx.memory.read::<u64>(a);
            u32::try_from(v).expect("a 32-bit address")
        };
        let l = ptr(&ctx, loc);
        let m = ptr(&ctx, loc + 8);
        assert_ne!(l, 0);
        assert_eq!(ctx.memory.read::<i32>(m + 4), 1252, "mbcinfo's mbcodepage");
        // The C locale's categories: "C" with a refcount (1, and 1 more for loc).
        for cat in 1..6u32 {
            let at = l + 0x48 + 32 * cat;
            assert_eq!(ctx.memory.read_cstr(ptr(&ctx, at)), b"C");
            let r = ptr(&ctx, at + 16);
            assert_eq!(i32_at(&ctx, r), 2, "lc_category[{cat}].refcount");
        }
        assert_eq!(i32_at(&ctx, l + 0x108), 1, "lc_clike");
        assert_eq!(i32_at(&ctx, l + 0x10c), 1, "mb_cur_max");
        assert_eq!(ptr(&ctx, l + 0x128), localeconv(&mut ctx), "lconv");
        assert_eq!(ptr(&ctx, l + 0x140), __pctype_func(&mut ctx), "pctype");
        let lconv = ptr(&ctx, l + 0x128);
        assert_eq!(ctx.memory.read_cstr(ptr(&ctx, lconv)), b".");
        let t = ptr(&ctx, l + 0x158);
        assert_eq!(ctx.memory.read_cstr(ptr(&ctx, t + 8)), b"Mon");
        assert_eq!(i32_at(&ctx, t + 0x158), 0x9, "lcid");
        assert_eq!(i32_at(&ctx, t + 0x15c), 1, "unk");
        assert_eq!(i32_at(&ctx, t + 0x160), 2, "refcount");
        let w = ptr(&ctx, t + 0x168);
        let sun: Vec<u16> = (0..4).map(|i| ctx.memory.read::<u16>(w + 2 * i)).collect();
        assert_eq!(sun, [b'S' as u16, b'u' as u16, b'n' as u16, 0]);
        _free_locale(&mut ctx, loc);
        assert_eq!(i32_at(&ctx, t + 0x160), 1);
    });
}
