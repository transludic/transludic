//! Unit tests of the C runtime. Expected values come from Wine, never from this code's output:
//! - probes/<name>.wine.txt: what deusex-web's tools/wineprobe/<name>.c printed under Wine
//!   (tools/wine_probe.py: the program built as Wine's tests are, run by wine with Wine 12's
//!   msvcrt.dll). A test here makes the same calls and formats each result as the probe's printf
//!   does; the line must be one Wine printed.
//! - checks ported from Wine's dlls/msvcrt/tests, cited where used.
//!
//! Each test runs in a process of its own (msvcrt's and kernel32's state is per process).

use runtime::Context;

use super::*;
use crate::test_util::{context, in_own_process};

#[track_caller]
fn wine(probe: &str, line: &str) {
    wine_in(probe, line)
}

const BATCH1: &str = include_str!("probes/msvcrt_batch1.wine.txt");

/// Assert that Wine's probe output has `line`; on failure, show Wine's line for the same call.
#[track_caller]
pub(super) fn wine_in(probe: &str, line: &str) {
    if probe.lines().any(|l| l == line) {
        return;
    }
    let key = line.split('=').next().unwrap_or(line);
    let theirs: Vec<&str> = probe.lines().filter(|l| l.starts_with(key)).collect();
    panic!(
        "we print\n  {line}\nWine printed\n  {}",
        theirs.join("\n  ")
    );
}

/// A context with a process heap (malloc) and kernel32's state, in a process of its own.
pub(super) fn ctx() -> Context {
    let ctx = context();
    crate::kernel32::init_state(0x40_0000, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    ctx
}

/// Guest scratch for strings: 0x2000.. (the stack is below 0x8000, the heap at 0x9000).
pub(super) const A: u32 = 0x2000;
pub(super) const B: u32 = 0x2800;
pub(super) const C: u32 = 0x3000;
pub(super) const D: u32 = 0x3800;
pub(super) const E: u32 = 0x4000;

pub(super) fn put(ctx: &mut Context, at: u32, s: &[u8]) -> u32 {
    for (i, &c) in s.iter().chain(std::iter::once(&0)).enumerate() {
        ctx.memory.write::<u8>(at + i as u32, c);
    }
    at
}

pub(super) fn putw(ctx: &mut Context, at: u32, s: &[u16]) -> u32 {
    for (i, &c) in s.iter().chain(std::iter::once(&0)).enumerate() {
        ctx.memory.write::<u16>(at + 2 * i as u32, c);
    }
    at
}

pub(super) fn w(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// The narrow string at `at`, bytes as Latin-1 (the probe's output is decoded so).
pub(super) fn get(ctx: &Context, at: u32) -> String {
    ctx.memory
        .read_cstr(at)
        .iter()
        .map(|&b| b as char)
        .collect()
}

/// The probe's hexw(): each character as %04x followed by '.'.
fn hexw(ctx: &Context, at: u32) -> String {
    ctx.memory
        .read_wstr(at)
        .into_vec()
        .iter()
        .map(|c| format!("{c:04x}."))
        .collect()
}

pub(super) fn errno(ctx: &mut Context) -> i32 {
    let at = _errno(ctx);
    ctx.memory.read::<i32>(at)
}

pub(super) fn set_errno0(ctx: &mut Context) {
    let at = _errno(ctx);
    ctx.memory.write::<i32>(at, 0);
}

fn doserrno(ctx: &mut Context) -> u32 {
    let at = __doserrno(ctx);
    ctx.memory.read::<u32>(at)
}

/// The probe's showd(): a double's bits.
pub(super) fn bits(d: f64) -> String {
    format!("{:016x}", d.to_bits())
}

#[test]
fn itoa_ltoa_ultoa() {
    in_own_process(concat!(module_path!(), "::itoa_ltoa_ultoa"), || {
        let mut ctx = ctx();
        let cases: [(i32, i32); 11] = [
            (0, 10),
            (12345678, 10),
            (-12345678, 10),
            (43690, 2),
            (1092009, 36),
            (5704, 18),
            (-1, 16),
            (-1, 2),
            (i32::MIN, 10),
            (-255, 8),
            (255, 16),
        ];
        for (v, radix) in cases {
            assert_eq!(_itoa(&mut ctx, v, A, radix), A);
            wine(BATCH1, &format!("_itoa({v},{radix})={}", get(&ctx, A)));
            assert_eq!(_ltoa(&mut ctx, v, A, radix), A);
            wine(BATCH1, &format!("_ltoa({v},{radix})={}", get(&ctx, A)));
            assert_eq!(_ultoa(&mut ctx, v as u32, A, radix), A);
            wine(
                BATCH1,
                &format!("_ultoa({},{radix})={}", v as u32, get(&ctx, A)),
            );
        }
    });
}

#[test]
fn strlwr_strupr_strrev_memicmp() {
    in_own_process(
        concat!(module_path!(), "::strlwr_strupr_strrev_memicmp"),
        || {
            let mut ctx = ctx();
            let mixed = b"MiXeD 123 \xc0\xe9 Z@[`az{";
            put(&mut ctx, A, mixed);
            assert_eq!(_strlwr(&mut ctx, A), A);
            wine(BATCH1, &format!("_strlwr={}", get(&ctx, A)));
            put(&mut ctx, A, mixed);
            assert_eq!(_strupr(&mut ctx, A), A);
            wine(BATCH1, &format!("_strupr={}", get(&ctx, A)));
            for s in ["abcde", "abcd", ""] {
                put(&mut ctx, A, s.as_bytes());
                assert_eq!(_strrev(&mut ctx, A), A);
                wine(BATCH1, &format!("_strrev({s})={}", get(&ctx, A)));
            }
            let mi = |ctx: &mut Context, a: &[u8], b: &[u8], n: u32| {
                put(ctx, A, a);
                put(ctx, B, b);
                _memicmp(ctx, A, B, n)
            };
            wine(
                BATCH1,
                &format!("_memicmp(abC,ABd,2)={}", mi(&mut ctx, b"abC", b"ABd", 2)),
            );
            wine(
                BATCH1,
                &format!("_memicmp(abC,ABd,3)={}", mi(&mut ctx, b"abC", b"ABd", 3)),
            );
            wine(
                BATCH1,
                &format!("_memicmp(Z,a,1)={}", mi(&mut ctx, b"Z", b"a", 1)),
            );
            wine(
                BATCH1,
                &format!("_memicmp(80,01,1)={}", mi(&mut ctx, b"\x80", b"\x01", 1)),
            );
            wine(
                BATCH1,
                &format!("_memicmp(e9,c9,1)={}", mi(&mut ctx, b"\xe9", b"\xc9", 1)),
            );
            wine(
                BATCH1,
                &format!("_memicmp(x,x,0)={}", mi(&mut ctx, b"a", b"b", 0)),
            );
            // NULL arguments.
            set_errno0(&mut ctx);
            let r = _strlwr(&mut ctx, 0);
            wine(
                BATCH1,
                &format!("_strlwr(NULL)={r:08x} errno={}", errno(&mut ctx)),
            );
            set_errno0(&mut ctx);
            let r = _strupr(&mut ctx, 0);
            wine(
                BATCH1,
                &format!("_strupr(NULL)={r:08x} errno={}", errno(&mut ctx)),
            );
            set_errno0(&mut ctx);
            let r = _strrev(&mut ctx, 0);
            wine(
                BATCH1,
                &format!("_strrev(NULL)={r:08x} errno={}", errno(&mut ctx)),
            );
            set_errno0(&mut ctx);
            put(&mut ctx, B, b"a");
            let r = _memicmp(&mut ctx, 0, B, 1);
            wine(
                BATCH1,
                &format!("_memicmp(NULL,1)={r:x} errno={}", errno(&mut ctx)),
            );
        },
    );
}

#[test]
fn ctype_and_mbcs() {
    in_own_process(concat!(module_path!(), "::ctype_and_mbcs"), || {
        let mut ctx = ctx();
        let all: String = (-1..256)
            .map(|c| format!(" {:x}", _isctype(&mut ctx, c, 0xffff)))
            .collect();
        wine(BATCH1, &format!("_isctype:{all}"));
        wine(
            BATCH1,
            &format!("_isctype(256,ffff)={}", _isctype(&mut ctx, 256, 0xffff)),
        );
        wine(
            BATCH1,
            &format!("_isctype(-2,ffff)={}", _isctype(&mut ctx, -2, 0xffff)),
        );
        wine(
            BATCH1,
            &format!(
                "isleadbyte(0x81)={} isleadbyte(0xe0)={}",
                isleadbyte(&mut ctx, 0x81),
                isleadbyte(&mut ctx, 0xe0)
            ),
        );
        wine(
            BATCH1,
            &format!(
                "_ismbblead(0x81)={} _ismbblead(0xe0)={}",
                _ismbblead(&mut ctx, 0x81),
                _ismbblead(&mut ctx, 0xe0)
            ),
        );
        // _pctype points at the same table (the data export).
        let t = data_export(&mut ctx, "_pctype").unwrap();
        let table = ctx.memory.read::<u32>(t);
        for c in -1..256i32 {
            let entry = ctx.memory.read::<u16>((table as i32 + 2 * c) as u32);
            assert_eq!(entry as i32, _isctype(&mut ctx, c, 0xffff), "_pctype[{c}]");
        }
        let cmp = |ctx: &mut Context, f: fn(&mut Context, u32, u32) -> i32, a: &[u8], b: &[u8]| {
            put(ctx, A, a);
            put(ctx, B, b);
            f(ctx, A, B)
        };
        for (a, b) in [("abc", "abd"), ("abc", "abc"), ("b", "a"), ("ab", "abc")] {
            let r = cmp(&mut ctx, _mbscmp, a.as_bytes(), b.as_bytes());
            wine(BATCH1, &format!("_mbscmp({a},{b})={r}"));
        }
        for (a, b) in [("ABC", "abd"), ("ABC", "abc"), ("z", "A")] {
            let r = cmp(&mut ctx, _mbsicmp, a.as_bytes(), b.as_bytes());
            wine(BATCH1, &format!("_mbsicmp({a},{b})={r}"));
        }
        set_errno0(&mut ctx);
        let r = _mbscmp(&mut ctx, 0, B);
        wine(
            BATCH1,
            &format!("_mbscmp(NULL)={r:x} errno={}", errno(&mut ctx)),
        );
        set_errno0(&mut ctx);
        let r = _mbsicmp(&mut ctx, 0, B);
        wine(
            BATCH1,
            &format!("_mbsicmp(NULL)={r:x} errno={}", errno(&mut ctx)),
        );
        // mbtowc / wctomb
        let mb = |ctx: &mut Context, s: &[u8], n: u32| {
            ctx.memory.write::<u16>(C, 0x1234);
            put(ctx, A, s);
            let r = mbtowc(ctx, C, A, n);
            (r, ctx.memory.read::<u16>(C))
        };
        let (r, v) = mb(&mut ctx, b"A", 1);
        wine(BATCH1, &format!("mbtowc(A,1)={r} {v:04x}"));
        let (r, v) = mb(&mut ctx, b"\xe9", 1);
        wine(BATCH1, &format!("mbtowc(e9,1)={r} {v:04x}"));
        let (r, v) = mb(&mut ctx, b"", 1);
        wine(BATCH1, &format!("mbtowc(nul,1)={r} {v:04x}"));
        let (r, v) = mb(&mut ctx, b"A", 0);
        wine(BATCH1, &format!("mbtowc(A,0)={r} {v:04x}"));
        wine(
            BATCH1,
            &format!("mbtowc(NULL)={}", mbtowc(&mut ctx, 0, 0, 1)),
        );
        let wc = |ctx: &mut Context, c: u32| {
            for i in 0..8 {
                ctx.memory.write::<u8>(A + i, b'X');
            }
            set_errno0(ctx);
            let r = wctomb(ctx, A, c);
            (r, errno(ctx))
        };
        let (r, e) = wc(&mut ctx, 'a' as u32);
        wine(
            BATCH1,
            &format!("wctomb(a)={r} {:02x} errno={e}", ctx.memory.read::<u8>(A)),
        );
        let (r, e) = wc(&mut ctx, 0xe9);
        wine(
            BATCH1,
            &format!("wctomb(e9)={r} {:02x} errno={e}", ctx.memory.read::<u8>(A)),
        );
        let (r, e) = wc(&mut ctx, 0x100);
        let six: String = (0..6)
            .map(|i| format!("{:02x}", ctx.memory.read::<u8>(A + i)))
            .collect();
        wine(BATCH1, &format!("wctomb(100)={r} {six} errno={e}"));
        set_errno0(&mut ctx);
        let r = wctomb(&mut ctx, 0, 'a' as u32);
        wine(
            BATCH1,
            &format!("wctomb(NULL,a)={r} errno={}", errno(&mut ctx)),
        );
        set_errno0(&mut ctx);
        let r = wctomb(&mut ctx, 0, 0x100);
        wine(
            BATCH1,
            &format!("wctomb(NULL,100)={r} errno={}", errno(&mut ctx)),
        );
    });
}

#[test]
fn wide_strings() {
    in_own_process(concat!(module_path!(), "::wide_strings"), || {
        let mut ctx = ctx();
        let fill = |ctx: &mut Context| {
            for i in 0..20 {
                ctx.memory.write::<u16>(A + 2 * i, 0x7777);
            }
        };
        fill(&mut ctx);
        putw(&mut ctx, B, &w("abc"));
        assert_eq!(wcsncpy(&mut ctx, A, B, 6), A);
        wine(BATCH1, &format!("wcsncpy(abc,6)={}", hexw(&ctx, A)));
        wine(
            BATCH1,
            &format!(
                "wcsncpy(abc,6)[5]={:04x} [6]={:04x}",
                ctx.memory.read::<u16>(A + 10),
                ctx.memory.read::<u16>(A + 12)
            ),
        );
        fill(&mut ctx);
        putw(&mut ctx, B, &w("abcdef"));
        wcsncpy(&mut ctx, A, B, 3);
        let four: Vec<String> = (0..4)
            .map(|i| format!("{:04x}", ctx.memory.read::<u16>(A + 2 * i)))
            .collect();
        wine(BATCH1, &format!("wcsncpy(abcdef,3)={}", four.join(" ")));
        for (a, b, n) in [("ab", "cdef", 2), ("ab", "cd", 9)] {
            putw(&mut ctx, A, &w(a));
            putw(&mut ctx, B, &w(b));
            assert_eq!(wcsncat(&mut ctx, A, B, n), A);
            wine(BATCH1, &format!("wcsncat({a},{b},{n})={}", hexw(&ctx, A)));
        }
        let s = putw(&mut ctx, A, &w("hello world"));
        let idx = |p: u32| if p == 0 { -1 } else { ((p - s) / 2) as i32 };
        for (name, c) in [("o", 'o' as u32), ("0", 0), ("z", 'z' as u32)] {
            let p = wcschr(&mut ctx, s, c);
            wine(BATCH1, &format!("wcschr({name})={}", idx(p)));
            let p = wcsrchr(&mut ctx, s, c);
            wine(BATCH1, &format!("wcsrchr({name})={}", idx(p)));
        }
        for (name, sub) in [("wor", "wor"), ("empty", ""), ("worlds", "worlds")] {
            putw(&mut ctx, B, &w(sub));
            let p = wcsstr(&mut ctx, s, B);
            wine(BATCH1, &format!("wcsstr({name})={}", idx(p)));
        }
        putw(&mut ctx, C, &[]);
        let p = wcsstr(&mut ctx, C, C);
        wine(
            BATCH1,
            &format!("wcsstr(empty,empty)={}", if p != 0 { 0 } else { -1 }),
        );
        let two = |ctx: &mut Context, a: &[u16], b: &[u16]| {
            putw(ctx, A, a);
            putw(ctx, B, b);
        };
        for (a, b, n, name) in [
            ("abc", "abd", 2, "abc,abd,2"),
            ("abc", "abd", 3, "abc,abd,3"),
            ("abd", "abc", 3, "abd,abc,3"),
            ("ab", "abc", 5, "ab,abc,5"),
            ("x", "y", 0, "x,y,0"),
            ("\u{e9}", "A", 1, "e9,41,1"),
        ] {
            two(&mut ctx, &w(a), &w(b));
            wine(
                BATCH1,
                &format!("wcsncmp({name})={}", wcsncmp(&mut ctx, A, B, n)),
            );
        }
        for (a, b, name) in [
            ("ABC", "abd", "ABC,abd"),
            ("ABC", "abc", "ABC,abc"),
            ("\u{c0}", "\u{e0}", "c0,e0"),
            ("[", "a", "[,a"),
            ("ab", "abc", "ab,abc"),
        ] {
            two(&mut ctx, &w(a), &w(b));
            wine(
                BATCH1,
                &format!("_wcsicmp({name})={}", _wcsicmp(&mut ctx, A, B)),
            );
        }
        for (n, name) in [(2, "ABC,abd,2"), (3, "ABC,abd,3")] {
            two(&mut ctx, &w("ABC"), &w("abd"));
            wine(
                BATCH1,
                &format!("_wcsnicmp({name})={}", _wcsnicmp(&mut ctx, A, B, n)),
            );
        }
        two(&mut ctx, &w("x"), &w("y"));
        wine(
            BATCH1,
            &format!("_wcsnicmp(x,y,0)={}", _wcsnicmp(&mut ctx, A, B, 0)),
        );
        for (n, line) in [
            (None, "_wcsicmp(NULL)"),
            (Some(0), "_wcsnicmp(NULL,0)"),
            (Some(1), "_wcsnicmp(NULL,1)"),
        ] {
            set_errno0(&mut ctx);
            let r = match n {
                None => _wcsicmp(&mut ctx, 0, B),
                Some(n) => _wcsnicmp(&mut ctx, 0, B, n),
            };
            wine(BATCH1, &format!("{line}={r:x} errno={}", errno(&mut ctx)));
        }
        let lower: String = [
            0x41u32, 0x5a, 0x61, 0x40, 0x5b, 0xc0, 0xc9, 0x100, 0x391, 0x410, 0xff21, 0xffff,
        ]
        .iter()
        .map(|&c| format!(" {:04x}", towlower(&mut ctx, c)))
        .collect();
        wine(BATCH1, &format!("towlower:{lower}"));
        let upper: String = [
            0x61u32, 0x7a, 0x41, 0x60, 0x7b, 0xe0, 0xe9, 0xff, 0x101, 0x3b1, 0x430, 0xff41,
        ]
        .iter()
        .map(|&c| format!(" {:04x}", towupper(&mut ctx, c)))
        .collect();
        wine(BATCH1, &format!("towupper:{upper}"));
        putw(&mut ctx, A, &w("dup"));
        let d = _wcsdup(&mut ctx, A);
        assert!(d != 0 && d != A);
        wine(BATCH1, &format!("_wcsdup(dup)={}", hexw(&ctx, d)));
        free(&mut ctx, d);
        wine(
            BATCH1,
            &format!("_wcsdup(NULL)={:08x}", _wcsdup(&mut ctx, 0)),
        );
        putw(&mut ctx, A, &w("MiXeD 1\u{c0}\u{e9}Z"));
        assert_eq!(_wcslwr(&mut ctx, A), A);
        wine(BATCH1, &format!("_wcslwr={}", hexw(&ctx, A)));
        putw(&mut ctx, A, &w("MiXeD 1\u{c0}\u{e9}z"));
        assert_eq!(_wcsupr(&mut ctx, A), A);
        wine(BATCH1, &format!("_wcsupr={}", hexw(&ctx, A)));
        set_errno0(&mut ctx);
        let r = _wcslwr(&mut ctx, 0);
        wine(
            BATCH1,
            &format!("_wcslwr(NULL)={r:08x} errno={}", errno(&mut ctx)),
        );
        set_errno0(&mut ctx);
        let r = _wcsupr(&mut ctx, 0);
        wine(
            BATCH1,
            &format!("_wcsupr(NULL)={r:08x} errno={}", errno(&mut ctx)),
        );
    });
}

/// The probe's characters for the class functions.
const WCHARS: [u32; 46] = [
    0, 9, 10, 13, 0x20, 0x21, 0x30, 0x39, 0x41, 0x46, 0x47, 0x61, 0x66, 0x67, 0x7e, 0x7f, 0x80,
    0x85, 0xa0, 0xaa, 0xb2, 0xb5, 0xb9, 0xba, 0xbc, 0xc0, 0xd7, 0xdf, 0xf7, 0xff, 0x100, 0x101,
    0x2000, 0x3000, 0x391, 0x3b1, 0x410, 0x430, 0x660, 0x669, 0x2028, 0x4e00, 0xff10, 0xff21,
    0xfeff, 0xffff,
];

#[test]
fn wide_classes() {
    in_own_process(concat!(module_path!(), "::wide_classes"), || {
        let mut ctx = ctx();
        let listed: String = WCHARS.iter().map(|c| format!(" {c:04x}")).collect();
        wine(BATCH1, &format!("wchars:{listed}"));
        type F = fn(&mut Context, u32) -> i32;
        let fs: [(&str, F); 11] = [
            ("iswalpha", iswalpha),
            ("iswalnum", iswalnum),
            ("iswdigit", iswdigit),
            ("iswupper", iswupper),
            ("iswlower", iswlower),
            ("iswspace", iswspace),
            ("iswpunct", iswpunct),
            ("iswcntrl", iswcntrl),
            ("iswxdigit", iswxdigit),
            ("iswprint", iswprint),
            ("iswgraph", iswgraph),
        ];
        for (name, f) in fs {
            let row: String = WCHARS
                .iter()
                .map(|&c| format!(" {:x}", f(&mut ctx, c)))
                .collect();
            wine(BATCH1, &format!("{name}:{row}"));
        }
        let row: String = WCHARS
            .iter()
            .map(|&c| format!(" {:x}", iswctype(&mut ctx, c, 0xffff)))
            .collect();
        wine(BATCH1, &format!("iswctype(ffff):{row}"));
        let row: String = (0..256u32)
            .map(|c| format!(" {:x}", iswctype(&mut ctx, c, 0xffff)))
            .collect();
        wine(BATCH1, &format!("_pwctype:{row}"));
    });
}

/// The probe's wcstol strings, in order.
const WCSTOL: [&str; 25] = [
    "123",
    "  -42xyz",
    "+7",
    "0x1A",
    "0X1a",
    "0x",
    "0xg",
    "010",
    "",
    "   ",
    "abc",
    "2147483647",
    "2147483648",
    "-2147483648",
    "-2147483649",
    "4294967295",
    "4294967296",
    "-4294967295",
    "-4294967296",
    "99999999999999999999",
    "\u{3000}\u{a0} 5",
    "\u{ff11}\u{ff12}",
    "\u{661}\u{662}",
    "z",
    "Zz",
];

#[test]
fn wcstol_wcstoul_wtoi() {
    in_own_process(concat!(module_path!(), "::wcstol_wcstoul_wtoi"), || {
        let mut ctx = ctx();
        let end_at = C;
        for base in [10, 0, 16, 36, 8] {
            for (i, s) in WCSTOL.iter().enumerate() {
                let s_at = putw(&mut ctx, A, &w(s));
                let end = |ctx: &Context| {
                    let e = ctx.memory.read::<u32>(end_at);
                    if e == 1 { -1 } else { ((e - s_at) / 2) as i32 }
                };
                ctx.memory.write::<u32>(end_at, 1);
                set_errno0(&mut ctx);
                let v = wcstol(&mut ctx, s_at, end_at, base);
                let e = errno(&mut ctx);
                wine(
                    BATCH1,
                    &format!("wcstol({i},{base})={v} end={} errno={e}", end(&ctx)),
                );
                ctx.memory.write::<u32>(end_at, 1);
                set_errno0(&mut ctx);
                let u = wcstoul(&mut ctx, s_at, end_at, base);
                let e = errno(&mut ctx);
                wine(
                    BATCH1,
                    &format!("wcstoul({i},{base})={u} end={} errno={e}", end(&ctx)),
                );
            }
        }
        for (i, s) in WCSTOL.iter().enumerate() {
            let s_at = putw(&mut ctx, A, &w(s));
            set_errno0(&mut ctx);
            let r = _wtoi(&mut ctx, s_at);
            wine(BATCH1, &format!("_wtoi({i})={r} errno={}", errno(&mut ctx)));
        }
        let five = putw(&mut ctx, A, &w("5"));
        for base in [1, 37] {
            ctx.memory.write::<u32>(end_at, 1);
            set_errno0(&mut ctx);
            let v = wcstol(&mut ctx, five, end_at, base);
            let untouched = (ctx.memory.read::<u32>(end_at) == 1) as i32;
            wine(
                BATCH1,
                &format!(
                    "wcstol(base {base})={v} errno={} end={untouched}",
                    errno(&mut ctx)
                ),
            );
        }
    });
}

#[test]
fn math() {
    in_own_process(concat!(module_path!(), "::math"), || {
        let mut ctx = ctx();
        for (name, x, y) in [
            ("3,4", 3.0, 4.0),
            ("1e308,1e308", 1e308, 1e308),
            ("-0,-0", -0.0, -0.0),
            ("inf,nan", f64::INFINITY, f64::NAN),
            ("1e-310,1e-310", 1e-310, 1e-310),
        ] {
            wine(
                BATCH1,
                &format!("_hypot({name})={}", bits(_hypot(&mut ctx, x, y))),
            );
        }
        wine(
            BATCH1,
            &format!("_cabs(3,4)={}", bits(_cabs(&mut ctx, 3.0, 4.0))),
        );
        wine(
            BATCH1,
            &format!("_cabs(-5,12)={}", bits(_cabs(&mut ctx, -5.0, 12.0))),
        );
        set_errno0(&mut ctx);
        wine(
            BATCH1,
            &format!("_cabs(1e200,1e200)={}", bits(_cabs(&mut ctx, 1e200, 1e200))),
        );
        wine(BATCH1, &format!("_cabs errno={}", errno(&mut ctx)));
        for (name, x) in [("8", 8.0), ("0.1", 0.1), ("-1024", -1024.0)] {
            wine(
                BATCH1,
                &format!("_logb({name})={}", bits(_logb(&mut ctx, x))),
            );
        }
        set_errno0(&mut ctx);
        wine(BATCH1, &format!("_logb(0)={}", bits(_logb(&mut ctx, 0.0))));
        wine(BATCH1, &format!("_logb(0) errno={}", errno(&mut ctx)));
        for (name, x) in [
            ("inf", f64::INFINITY),
            ("-inf", f64::NEG_INFINITY),
            ("4.9e-324", 4.9e-324),
        ] {
            wine(
                BATCH1,
                &format!("_logb({name})={}", bits(_logb(&mut ctx, x))),
            );
        }
        for (name, x, y) in [
            ("1,2", 1.0, 2.0),
            ("1,0", 1.0, 0.0),
            ("0,-1", 0.0, -1.0),
            ("1,1", 1.0, 1.0),
        ] {
            wine(
                BATCH1,
                &format!("_nextafter({name})={}", bits(_nextafter(&mut ctx, x, y))),
            );
        }
        set_errno0(&mut ctx);
        let r = _nextafter(&mut ctx, f64::MAX, f64::INFINITY);
        wine(BATCH1, &format!("_nextafter(max,inf)={}", bits(r)));
        wine(
            BATCH1,
            &format!("_nextafter(max,inf) errno={}", errno(&mut ctx)),
        );
    });
}

/// The probe's %g of its _CI* arguments.
fn g(x: f64) -> String {
    format!("{x}")
}

#[test]
fn ci_functions() {
    in_own_process(concat!(module_path!(), "::ci_functions"), || {
        let mut ctx = ctx();
        type F = fn(&mut Context);
        let one: [(&str, F); 13] = [
            ("_CIacos", _CIacos),
            ("_CIasin", _CIasin),
            ("_CIatan", _CIatan),
            ("_CIcos", _CIcos),
            ("_CIcosh", _CIcosh),
            ("_CIexp", _CIexp),
            ("_CIlog", _CIlog),
            ("_CIlog10", _CIlog10),
            ("_CIsin", _CIsin),
            ("_CIsinh", _CIsinh),
            ("_CIsqrt", _CIsqrt),
            ("_CItan", _CItan),
            ("_CItanh", _CItanh),
        ];
        let two: [(&str, F); 3] = [
            ("_CIatan2", _CIatan2),
            ("_CIfmod", _CIfmod),
            ("_CIpow", _CIpow),
        ];
        let xs = [0.5, -0.25, 2.0, 0.0, -1.0, 4.0];
        for (name, f) in one {
            for x in xs {
                set_errno0(&mut ctx);
                ctx.cpu.fpu.push(x);
                f(&mut ctx);
                let r = ctx.cpu.fpu.get(0);
                ctx.cpu.fpu.pop();
                wine(BATCH1, &format!("{name}({})=={}", g(x), bits(r)));
                wine(
                    BATCH1,
                    &format!("{name}({}) errno={}", g(x), errno(&mut ctx)),
                );
            }
        }
        for (name, f) in two {
            for k in 0..xs.len() - 1 {
                let (x, y) = (xs[k], xs[k + 1]);
                set_errno0(&mut ctx);
                ctx.cpu.fpu.push(x);
                ctx.cpu.fpu.push(y);
                f(&mut ctx);
                let r = ctx.cpu.fpu.get(0);
                ctx.cpu.fpu.pop();
                wine(BATCH1, &format!("{name}({},{})=={}", g(x), g(y), bits(r)));
                wine(
                    BATCH1,
                    &format!("{name}({},{}) errno={}", g(x), g(y), errno(&mut ctx)),
                );
            }
        }
    });
}

#[test]
fn splitpath_makepath() {
    in_own_process(concat!(module_path!(), "::splitpath_makepath"), || {
        let mut ctx = ctx();
        let paths = [
            "c:\\dir\\sub\\name.ext",
            "c:name",
            "\\dir/name.tar.gz",
            "name",
            "dir\\",
            ".hidden",
            "c:",
            "",
            "a.b\\c",
            "x:\\y\\.z",
        ];
        let reset = |ctx: &mut Context| {
            for at in [B, C, D, E] {
                put(ctx, at, b"#");
            }
        };
        for p in paths {
            reset(&mut ctx);
            put(&mut ctx, A, p.as_bytes());
            set_errno0(&mut ctx);
            _splitpath(&mut ctx, A, B, C, D, E);
            let line = format!(
                "_splitpath({p})=[{}][{}][{}][{}] errno={}",
                get(&ctx, B),
                get(&ctx, C),
                get(&ctx, D),
                get(&ctx, E),
                errno(&mut ctx)
            );
            wine(BATCH1, &line);
        }
        reset(&mut ctx);
        put(&mut ctx, A, b"c:\\a\\b.c");
        _splitpath(&mut ctx, A, 0, 0, D, E);
        wine(
            BATCH1,
            &format!("_splitpath(NULLs)=[{}][{}]", get(&ctx, D), get(&ctx, E)),
        );
        let mut long = vec![b'd'; 299];
        long[0] = b'\\';
        long[298] = b'\\';
        put(&mut ctx, 0x5000, &long);
        reset(&mut ctx);
        set_errno0(&mut ctx);
        _splitpath(&mut ctx, 0x5000, B, C, D, E);
        let line = format!(
            "_splitpath(longdir)=[{}][{}][{}][{}] errno={}",
            get(&ctx, B),
            get(&ctx, C),
            get(&ctx, D),
            get(&ctx, E),
            errno(&mut ctx)
        );
        wine(BATCH1, &line);
        reset(&mut ctx);
        set_errno0(&mut ctx);
        _splitpath(&mut ctx, 0x5000, 0, 0, D, E);
        let line = format!(
            "_splitpath(longdir,nodir)=[{}][{}] errno={}",
            get(&ctx, D),
            get(&ctx, E),
            errno(&mut ctx)
        );
        wine(BATCH1, &line);
        putw(&mut ctx, A, &w("c:\\dir\\name.ext"));
        _wsplitpath(&mut ctx, A, B, C, D, E);
        wine(BATCH1, &format!("_wsplitpath.drive={}", hexw(&ctx, B)));
        wine(BATCH1, &format!("_wsplitpath.dir={}", hexw(&ctx, C)));
        wine(BATCH1, &format!("_wsplitpath.fname={}", hexw(&ctx, D)));
        wine(BATCH1, &format!("_wsplitpath.ext={}", hexw(&ctx, E)));
        let parts: [[Option<&str>; 4]; 6] = [
            [Some("c"), Some("dir"), Some("name"), Some("ext")],
            [Some("c:"), Some("dir\\"), Some("name"), Some(".ext")],
            [None, None, Some("name"), None],
            [Some(""), Some("dir/"), Some(""), Some("")],
            [Some("xyz"), None, None, Some("e")],
            [None, Some("\\"), None, None],
        ];
        for (i, p) in parts.iter().enumerate() {
            let mut at = [0u32; 4];
            for (k, part) in p.iter().enumerate() {
                if let Some(s) = part {
                    at[k] = put(&mut ctx, B + 0x100 * k as u32, s.as_bytes());
                }
            }
            put(&mut ctx, A, &[b'X'; 40]);
            _makepath(&mut ctx, A, at[0], at[1], at[2], at[3]);
            wine(BATCH1, &format!("_makepath({i})={}", get(&ctx, A)));
        }
        let at: Vec<u32> = ["c", "dir", "name", "ext"]
            .iter()
            .enumerate()
            .map(|(k, s)| putw(&mut ctx, B + 0x100 * k as u32, &w(s)))
            .collect();
        _wmakepath(&mut ctx, A, at[0], at[1], at[2], at[3]);
        wine(BATCH1, &format!("_wmakepath={}", hexw(&ctx, A)));
    });
}

#[test]
fn files_and_directories() {
    in_own_process(concat!(module_path!(), "::files_and_directories"), || {
        let dir = std::env::temp_dir().join(format!("crtcov-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_current_dir(&dir).unwrap();
        let mut ctx = ctx();
        let s = |ctx: &mut Context, at: u32, text: &str| put(ctx, at, text.as_bytes());
        // (The probe ran in a directory below the drive's root: so does this. kernel32 makes the
        // first directory it sees C:\\, so look before moving.)
        _getcwd(&mut ctx, 0, 0);
        s(&mut ctx, A, "work");
        assert_eq!(_mkdir(&mut ctx, A), 0);
        assert_eq!(_chdir(&mut ctx, A), 0);
        let dir = dir.join("work");
        s(&mut ctx, A, "probe_dir");
        assert_eq!(_mkdir(&mut ctx, A), 0);
        std::fs::write(dir.join("probe_dir/f.txt"), b"x").unwrap();
        let f = s(&mut ctx, B, "probe_dir\\f.txt");
        set_errno0(&mut ctx);
        let r = _access(&mut ctx, f, 0);
        wine(
            BATCH1,
            &format!("_access(f,0)={r} errno={}", errno(&mut ctx)),
        );
        wine(BATCH1, &format!("_access(f,6)={}", _access(&mut ctx, f, 6)));
        wine(
            BATCH1,
            &format!("_access(dir,0)={}", _access(&mut ctx, A, 0)),
        );
        let oserr = |ctx: &mut Context, name: &str, r: i32| {
            format!("{name}={r} errno={} doserrno={}", errno(ctx), doserrno(ctx))
        };
        let none = s(&mut ctx, C, "probe_dir\\none");
        set_errno0(&mut ctx);
        let r = _access(&mut ctx, none, 0);
        wine(BATCH1, &oserr(&mut ctx, "_access(none)", r));
        let nodir = s(&mut ctx, D, "nodir\\none");
        let r = _access(&mut ctx, nodir, 0);
        wine(BATCH1, &oserr(&mut ctx, "_access(nodir)", r));
        let r = _rmdir(&mut ctx, A);
        wine(BATCH1, &oserr(&mut ctx, "_rmdir(nonempty)", r));
        let r = _unlink(&mut ctx, A);
        wine(BATCH1, &oserr(&mut ctx, "_unlink(dir)", r));
        set_errno0(&mut ctx);
        let r = _unlink(&mut ctx, f);
        wine(BATCH1, &format!("_unlink(f)={r} errno={}", errno(&mut ctx)));
        let r = _unlink(&mut ctx, f);
        wine(BATCH1, &oserr(&mut ctx, "_unlink(gone)", r));
        let r = _rmdir(&mut ctx, none);
        wine(BATCH1, &oserr(&mut ctx, "_rmdir(none)", r));
        let cwd = _getcwd(&mut ctx, 0, 0);
        let cwd = get(&ctx, cwd);
        set_errno0(&mut ctx);
        let r = _chdir(&mut ctx, A);
        wine(
            BATCH1,
            &format!("_chdir(dir)={r} errno={}", errno(&mut ctx)),
        );
        let now = _getcwd(&mut ctx, 0, 0);
        let now = get(&ctx, now);
        wine(
            BATCH1,
            &format!(
                "_chdir: cwd ends in probe_dir={}",
                now.ends_with("probe_dir") as i32
            ),
        );
        let x = s(&mut ctx, C, "x.txt");
        let p = _fullpath(&mut ctx, 0, x, 0);
        let ok = p != 0 && get(&ctx, p) == format!("{now}\\x.txt");
        wine(
            BATCH1,
            &format!("_fullpath(NULL) is cwd\\x.txt={}", ok as i32),
        );
        let up = s(&mut ctx, C, "..\\y");
        set_errno0(&mut ctx);
        let p = _fullpath(&mut ctx, E, up, 4);
        wine(
            BATCH1,
            &format!("_fullpath(size 4)={p:08x} errno={}", errno(&mut ctx)),
        );
        let dotdot = s(&mut ctx, C, "..");
        wine(BATCH1, &format!("_chdir(..)={}", _chdir(&mut ctx, dotdot)));
        let nsd = s(&mut ctx, C, "no_such_dir");
        let r = _chdir(&mut ctx, nsd);
        wine(BATCH1, &oserr(&mut ctx, "_chdir(none)", r));
        set_errno0(&mut ctx);
        let r = _rmdir(&mut ctx, A);
        wine(
            BATCH1,
            &format!("_rmdir(empty)={r} errno={}", errno(&mut ctx)),
        );
        let empty = s(&mut ctx, C, "");
        let p = _fullpath(&mut ctx, E, empty, 260);
        wine(
            BATCH1,
            &format!(
                "_fullpath(empty) is cwd={}",
                (p != 0 && get(&ctx, p) == cwd) as i32
            ),
        );
        let rel = s(&mut ctx, C, "a\\.\\b\\..\\c");
        let p = _fullpath(&mut ctx, E, rel, 260);
        let tail = get(&ctx, p);
        wine(
            BATCH1,
            &format!(
                "_fullpath(a/./b/../c) ends={}",
                tail.get(cwd.len()..).unwrap_or("")
            ),
        );
        let abc = s(&mut ctx, C, "abc");
        set_errno0(&mut ctx);
        let p = _fullpath(&mut ctx, E, abc, 3);
        wine(
            BATCH1,
            &format!("_fullpath(size 3)={p:08x} errno={}", errno(&mut ctx)),
        );
        // (Absolute paths: our C: is the program's directory, so only the shape is Wine's.)
        let p = s(&mut ctx, C, "c:\\x\\y");
        for (size, line) in [(7, "_fullpath(c:\\x\\y,7)"), (8, "_fullpath(c:\\x\\y,8)")] {
            let r = _fullpath(&mut ctx, E, p, size);
            let text = if r == 0 {
                "(null)".to_string()
            } else {
                get(&ctx, r)
            };
            wine(BATCH1, &format!("{line}={}", text.replacen("C:", "c:", 1)));
        }
        set_errno0(&mut ctx);
        let r = _fullpath(&mut ctx, E, p, 6);
        let text = if r == 0 {
            "(null)".to_string()
        } else {
            get(&ctx, r)
        };
        wine(
            BATCH1,
            &format!("_fullpath(c:\\x\\y,6)={text} errno={}", errno(&mut ctx)),
        );
        let _ = std::env::set_current_dir(std::env::temp_dir());
        let _ = std::fs::remove_dir_all(&dir);
    });
}

#[test]
fn onexit_tables() {
    in_own_process(concat!(module_path!(), "::onexit_tables"), || {
        let mut ctx = ctx();
        wine(BATCH1, &format!("atexit(NULL)={}", atexit(&mut ctx, 0)));
        wine(
            BATCH1,
            &format!("_onexit(NULL)={:08x}", _onexit(&mut ctx, 0)),
        );
        // __dllonexit: a DLL's private atexit table.
        let (start, end) = (A, A + 4);
        ctx.memory.write::<u32>(start, 0);
        ctx.memory.write::<u32>(end, 0);
        let r = __dllonexit(&mut ctx, 0x1234, 0, end);
        wine(BATCH1, &format!("__dllonexit(NULL start)={r:08x}"));
        let r = __dllonexit(&mut ctx, 0x1234, start, end);
        wine(BATCH1, &format!("__dllonexit(NULL *start)={r:08x}"));
        let table = malloc(&mut ctx, 4);
        ctx.memory.write::<u32>(table, 0x1111);
        ctx.memory.write::<u32>(start, table);
        ctx.memory.write::<u32>(end, table + 4);
        let r = __dllonexit(&mut ctx, 0x2222, start, end);
        let (s, e) = (ctx.memory.read::<u32>(start), ctx.memory.read::<u32>(end));
        let line = format!(
            "__dllonexit(1 entry)={r:08x} entries={} [0]={:08x} [1]={:08x}",
            (e - s) / 4,
            ctx.memory.read::<u32>(s),
            ctx.memory.read::<u32>(s + 4)
        );
        wine(BATCH1, &line);
        ctx.memory.write::<u32>(end, s);
        let r = __dllonexit(&mut ctx, 0x3333, start, end);
        let (s, e) = (ctx.memory.read::<u32>(start), ctx.memory.read::<u32>(end));
        let line = format!(
            "__dllonexit(empty)={r:08x} entries={} [0]={:08x}",
            (e - s) / 4,
            ctx.memory.read::<u32>(s)
        );
        wine(BATCH1, &line);
    });
}
