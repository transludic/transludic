//! Batch 8: the locale follow-ups of issue 0579: localeconv returns the locale's own lconv and
//! __lconv_init makes its chars UCHAR_MAX; _get_current_locale/_free_locale take and drop the
//! categories' references; which runtimes export the locale functions. Expected values are the
//! lines deusex-web's tools/wineprobe/msvcrt_batch8.c printed under Wine 12
//! (probes/msvcrt_batch8.wine.txt).

use runtime::Context;

use super::tests::{ctx, wine_in};
use super::*;
use crate::test_util::in_own_process;

const BATCH8: &str = include_str!("probes/msvcrt_batch8.wine.txt");

#[track_caller]
fn wine(line: &str) {
    wine_in(BATCH8, line)
}

fn u32_at(ctx: &Context, a: u32) -> u32 {
    ctx.memory.read::<u32>(a)
}

/// threadlocinfo: lconv at 188, lc_category[6] of { locale, wlocale, refcount, wrefcount } at 72.
const LCONV: u32 = 188;
const CATEGORY: u32 = 72;

fn category_refcounts(ctx: &Context, li: u32) -> Vec<i32> {
    (1..6u32)
        .map(|i| {
            let p = u32_at(ctx, li + CATEGORY + 16 * i + 8);
            if p == 0 {
                -1
            } else {
                ctx.memory.read::<i32>(p)
            }
        })
        .collect()
}

fn lconv_chars(ctx: &Context, lc: u32) -> String {
    (40..48u32)
        .map(|i| ctx.memory.read::<u8>(lc + i).to_string())
        .collect::<Vec<_>>()
        .join(" ")
}

#[test]
fn localeconv_and_category_refcounts() {
    in_own_process(
        concat!(module_path!(), "::localeconv_and_category_refcounts"),
        || {
            let mut ctx = ctx();
            let l = _get_current_locale(&mut ctx);
            let li = u32_at(&ctx, l);
            let lc = localeconv(&mut ctx);
            wine(&format!(
                "localeconv==locinfo->lconv {}",
                (lc == u32_at(&ctx, li + LCONV)) as i32
            ));
            // The chars are signed in the probe (char): CHAR_MAX is 127 either way.
            let dp = String::from_utf8_lossy(ctx.memory.read_cstr(u32_at(&ctx, lc))).into_owned();
            wine(&format!(
                "lconv decimal_point={dp} chars {}",
                lconv_chars(&ctx, lc)
            ));
            let before = category_refcounts(&ctx, li);
            // As the probe: a second locale is taken (and kept), the first freed.
            let _kept = _get_current_locale(&mut ctx);
            _free_locale(&mut ctx, l);
            let l = _get_current_locale(&mut ctx);
            let after = category_refcounts(&ctx, li);
            _free_locale(&mut ctx, l);
            let freed = category_refcounts(&ctx, li);
            for i in 0..5usize {
                let w = u32_at(&ctx, li + CATEGORY + 16 * (i as u32 + 1) + 12);
                wine(&format!(
                    "category {} refcount+1 {} back {} wrefcount {}",
                    i + 1,
                    (after[i] == before[i] + 1) as i32,
                    (freed[i] == before[i]) as i32,
                    (w != 0) as i32
                ));
            }
            let r = __lconv_init(&mut ctx);
            wine(&format!("__lconv_init={r} chars {}", lconv_chars(&ctx, lc)));
        },
    );
}

#[test]
fn locale_exports_by_version() {
    let names = [
        "_get_current_locale",
        "_free_locale",
        "__get_current_locale",
        "__free_locale",
        "___lc_handle_func",
        "__lconv_init",
        "localeconv",
    ];
    for dll in [
        "msvcrt", "msvcr70", "msvcr71", "msvcr80", "msvcr90", "msvcr100", "msvcr110",
    ] {
        let ver = version::msvcr_ver_of(dll);
        let mut line = format!("{dll}.dll loaded 1:");
        for n in names {
            // Every name is a builtin; exported_in says which runtimes list it.
            assert!(crate::export_kind(&format!("msvcrt::{n}")).is_some(), "{n}");
            line.push_str(&format!(" {n}={}", exported_in(n, ver) as i32));
        }
        wine(&line);
    }
}

/// setlocale refuses a name no carried locale matches ("Klingon": NULL in Wine too), and says so
/// in the faked registry (Wine may match a locale kernel32 doesn't carry); "C" is C, with no mark.
/// (Named locales: locale_named_tests.)
#[test]
fn setlocale_refusal_is_recorded() {
    in_own_process(
        concat!(module_path!(), "::setlocale_refusal_is_recorded"),
        || {
            let mut ctx = ctx();
            let name = super::tests::put(&mut ctx, super::tests::A, b"Klingon");
            assert_eq!(setlocale(&mut ctx, 0, name), 0);
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|&(kind, area, what, n)| {
                        kind == "refuses"
                            && area == "msvcrt"
                            && what.starts_with("setlocale:")
                            && n >= 1
                    })
            );
            let c = super::tests::put(&mut ctx, super::tests::A, b"C");
            let r = setlocale(&mut ctx, 0, c);
            assert_eq!(ctx.memory.read_cstr(r), b"C");
        },
    );
}

/// setlocale: a category outside LC_ALL..LC_TIME is NULL; "" is the user's named default locale.
#[test]
fn setlocale_categories_and_default() {
    in_own_process(
        concat!(module_path!(), "::setlocale_categories_and_default"),
        || {
            let mut ctx = ctx();
            let c = super::tests::put(&mut ctx, super::tests::A, b"C");
            let name = |r: u32| if r == 0 { "NULL" } else { "non-NULL" };
            let r6 = setlocale(&mut ctx, 6, c);
            let rm1 = setlocale(&mut ctx, -1, c);
            let cur = setlocale(&mut ctx, 0, 0);
            let cur = String::from_utf8_lossy(ctx.memory.read_cstr(cur)).into_owned();
            wine(&format!(
                "setlocale(6)={} setlocale(-1)={} setlocale(LC_ALL, NULL)={cur}",
                name(r6),
                name(rm1)
            ));
            // "" is the user's default locale, a named one (en-US here, as in the probe's prefix).
            let empty = super::tests::put(&mut ctx, super::tests::A, b"");
            let r = setlocale(&mut ctx, 0, empty);
            assert_ne!(r, 0);
            let is_c = (ctx.memory.read_cstr(r) == b"C") as i32;
            wine(&format!("setlocale(LC_ALL, \"\") is C {is_c}"));
            let c = super::tests::put(&mut ctx, super::tests::A, b"C");
            setlocale(&mut ctx, 0, c);
        },
    );
}
