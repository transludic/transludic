// SPDX-License-Identifier: Apache-2.0
//! Wine-derived tests for shlwapi string functions:
//! - wnsprintfA/W & wvnsprintfA/W argument-consumption table and overflow behavior (L3, L28)
//! - StrCmp* negative counts, Windows sort order, and NULL handling (L4, L14, L29)
//! - StrStrNW/NIW and StrRStrIA/IW matches extending past the boundary (L12, L13)
//! - StrChrW(s, 0), StrRChr* boundary/embedded-NUL, and StrDup*(NULL) (L30)
//!
//! Expected values ported from Wine 12.0-rc1 `dlls/shlwapi/tests/string.c` and
//! `dlls/kernelbase/string.c`.

use super::*;
use crate::kernel32;

const ERROR_INVALID_PARAMETER: u32 = 87;

fn put_a(ctx: &mut Context, addr: u32, s: &[u8]) {
    let mut b = s.to_vec();
    b.push(0);
    crate::guest::write_bytes(&mut ctx.memory, addr, &b);
}

fn put_a_raw(ctx: &mut Context, addr: u32, s: &[u8]) {
    crate::guest::write_bytes(&mut ctx.memory, addr, s);
}

fn put_w(ctx: &mut Context, addr: u32, s: &str) {
    let b: Vec<u8> = s
        .encode_utf16()
        .chain(std::iter::once(0))
        .flat_map(u16::to_le_bytes)
        .collect();
    crate::guest::write_bytes(&mut ctx.memory, addr, &b);
}

fn put_w_raw(ctx: &mut Context, addr: u32, units: &[u16]) {
    let b: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
    crate::guest::write_bytes(&mut ctx.memory, addr, &b);
}

fn setup_ctx() -> Context {
    let ctx = crate::test_util::context();
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    ctx
}

#[test]
fn wvnsprintf_arg_consumption_table_and_overflow() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::wvnsprintf_arg_consumption_table_and_overflow"
        ),
        run_printf_tests,
    );
}

fn run_printf_tests() {
    let mut ctx = setup_ctx();
    let end_a = 0x2000;
    let end_w = 0x2020;
    let str_a = 0x2060;
    let str_w = 0x2080;
    let n_out = 0x20c0;
    let fmt_a = 0x2100;
    let fmt_w = 0x2200;
    let out_a = 0x2400;
    let out_w = 0x2600;
    let va = 0x3000;

    put_a(&mut ctx, end_a, b"END");
    put_w(&mut ctx, end_w, "END");
    put_a(&mut ctx, str_a, b"hello");
    put_w(&mut ctx, str_w, "hello");

    // Table covering every conversion letter, size prefix, and * width/precision.
    // Each entry appends `|%s` with a sentinel string ("END"); if the tested specifier consumes
    // the wrong number of stack bytes, the trailing `|END` will be missing or corrupted.
    let f64_bits = 3.5f64.to_bits();
    let f64_lo = f64_bits as u32;
    let f64_hi = (f64_bits >> 32) as u32;
    let i64_val: u64 = 0x0000_0001_0000_002a;
    let i64_lo = i64_val as u32;
    let i64_hi = (i64_val >> 32) as u32;

    let cases_a: &[(&str, &[u32], &str)] = &[
        ("%%", &[], "%|END"),
        ("%d", &[-42i32 as u32], "-42|END"),
        ("%i", &[17], "17|END"),
        ("%u", &[65537], "65537|END"),
        ("%o", &[0o755], "755|END"),
        ("%x", &[0x2a], "2a|END"),
        ("%X", &[0x2a], "2A|END"),
        ("%p", &[0x1234abcd], "1234ABCD|END"),
        ("%c", &[b'Z' as u32], "Z|END"),
        ("%C", &[b'Q' as u32], "Q|END"),
        ("%s", &[str_a], "hello|END"),
        ("%S", &[str_w], "hello|END"),
        ("%n", &[n_out], "|END"),
        ("%.1f", &[f64_lo, f64_hi], "3.5|END"),
        ("%.1e", &[f64_lo, f64_hi], "3.5e+000|END"),
        ("%.1E", &[f64_lo, f64_hi], "3.5E+000|END"),
        ("%g", &[f64_lo, f64_hi], "3.5|END"),
        ("%G", &[f64_lo, f64_hi], "3.5|END"),
        ("%a", &[f64_lo, f64_hi], "0x1.c000000000000p+1|END"),
        ("%A", &[f64_lo, f64_hi], "0X1.C000000000000P+1|END"),
        // Size prefixes (4-byte vs 8-byte on 32-bit x86).
        ("%hd", &[0x0001_fffe], "-2|END"),
        ("%hhd", &[0x0001_fffe], "-2|END"),
        ("%hu", &[65537], "1|END"),
        ("%ld", &[-9i32 as u32], "-9|END"),
        ("%lu", &[65537], "65537|END"),
        ("%lld", &[i64_lo, i64_hi], "4294967338|END"),
        ("%llu", &[i64_lo, i64_hi], "4294967338|END"),
        ("%llx", &[i64_lo, i64_hi], "10000002a|END"),
        ("%I64u", &[i64_lo, i64_hi], "4294967338|END"),
        ("%I64x", &[i64_lo, i64_hi], "10000002a|END"),
        ("%I32u", &[65537], "65537|END"),
        ("%Id", &[-5i32 as u32], "-5|END"),
        ("%zd", &[-5i32 as u32], "-5|END"),
        ("%td", &[-5i32 as u32], "-5|END"),
        ("%jd", &[i64_lo, i64_hi], "4294967338|END"),
        ("%Lf", &[f64_lo, f64_hi], "3.500000|END"),
        ("%hs", &[str_a], "hello|END"),
        ("%ls", &[str_w], "hello|END"),
        ("%ws", &[str_w], "hello|END"),
        ("%Fs", &[str_a], "hello|END"),
        ("%Ns", &[str_a], "hello|END"),
        // * width and .* precision (L3 motivating examples).
        ("%*d", &[4, 7], "   7|END"),
        ("%.*s", &[3, str_a], "hel|END"),
        ("%*.*s", &[5, 2, str_a], "   he|END"),
    ];

    for &(spec, args, expected) in cases_a {
        let full = format!("{spec}|%s");
        put_a(&mut ctx, fmt_a, full.as_bytes());
        for (idx, &arg) in args.iter().enumerate() {
            ctx.memory.write::<u32>(va + 4 * idx as u32, arg);
        }
        ctx.memory.write::<u32>(va + 4 * args.len() as u32, end_a);
        let n = wvnsprintfA(&mut ctx, out_a, 128, fmt_a, va);
        let got = ctx.memory.read_str(out_a);
        assert_eq!(got, expected, "wvnsprintfA failed for spec {spec}");
        assert_eq!(n, expected.len() as i32, "wvnsprintfA len for {spec}");
    }

    // L3 motivating examples directly.
    put_a(&mut ctx, fmt_a, b"%.*s: %d");
    ctx.memory.write::<u32>(va, 3);
    ctx.memory.write::<u32>(va + 4, str_a);
    ctx.memory.write::<u32>(va + 8, 99);
    assert_eq!(wvnsprintfA(&mut ctx, out_a, 64, fmt_a, va), 7);
    assert_eq!(ctx.memory.read_str(out_a), "hel: 99");

    put_a(&mut ctx, fmt_a, b"%.1f %s");
    ctx.memory.write::<u32>(va, f64_lo);
    ctx.memory.write::<u32>(va + 4, f64_hi);
    ctx.memory.write::<u32>(va + 8, str_a);
    assert_eq!(wvnsprintfA(&mut ctx, out_a, 64, fmt_a, va), 9);
    assert_eq!(ctx.memory.read_str(out_a), "3.5 hello");

    // Wide counterpart checks with sentinel `|END`.
    let cases_w: &[(&str, &[u32], &str)] = &[
        ("%o", &[0o755], "755|END"),
        ("%.1f", &[f64_lo, f64_hi], "3.5|END"),
        ("%g", &[f64_lo, f64_hi], "3.5|END"),
        ("%I64x", &[i64_lo, i64_hi], "10000002a|END"),
        ("%s", &[str_w], "hello|END"),
        ("%S", &[str_a], "hello|END"),
        ("%hs", &[str_a], "hello|END"),
        ("%ls", &[str_w], "hello|END"),
        ("%.*s", &[3, str_w], "hel|END"),
    ];
    for &(spec, args, expected) in cases_w {
        let full = format!("{spec}|%s");
        put_w(&mut ctx, fmt_w, &full);
        for (idx, &arg) in args.iter().enumerate() {
            ctx.memory.write::<u32>(va + 4 * idx as u32, arg);
        }
        ctx.memory.write::<u32>(va + 4 * args.len() as u32, end_w);
        let n = wvnsprintfW(&mut ctx, out_w, 128, fmt_w, va);
        let got = ctx.memory.read_wstr(out_w).to_string_lossy();
        assert_eq!(got, expected, "wvnsprintfW failed for spec {spec}");
        assert_eq!(n, expected.len() as i32, "wvnsprintfW len for {spec}");
    }

    // Overflow & boundary behavior from Wine dlls/shlwapi/tests/string.c::test_StrXXX_overflows.
    let long_a = 0x2800;
    put_a(&mut ctx, long_a, b"0123456789abcdef");
    put_a(&mut ctx, fmt_a, b"%s");
    ctx.memory.write::<u32>(va, long_a);
    crate::guest::write_bytes(&mut ctx.memory, out_a, &[0xbf; 16]);
    assert_eq!(wvnsprintfA(&mut ctx, out_a, 10, fmt_a, va), -1);
    assert_eq!(ctx.memory.read::<u8>(out_a + 9), 0);
    assert_eq!(ctx.memory.read::<u8>(out_a + 10), 0xbf);

    crate::guest::write_bytes(&mut ctx.memory, out_a, &[0xbf; 4]);
    assert_eq!(wvnsprintfA(&mut ctx, out_a + 1, 0, fmt_a, va), -1);
    assert_eq!(ctx.memory.read::<u8>(out_a + 1), 0xbf);

    put_a(&mut ctx, fmt_a, b"");
    crate::guest::write_bytes(&mut ctx.memory, out_a, &[0xbf; 4]);
    assert_eq!(wvnsprintfA(&mut ctx, out_a, 1, fmt_a, va), 0);
    assert_eq!(ctx.memory.read::<u8>(out_a), 0);
    assert_eq!(ctx.memory.read::<u8>(out_a + 1), 0xbf);

    // L3 OOM guard: huge dynamic `*` width/precision cannot OOM and preserves truncation.
    put_a(&mut ctx, fmt_a, b"%*d");
    ctx.memory.write::<u32>(va, 999_999_999);
    ctx.memory.write::<u32>(va + 4, 1);
    crate::guest::write_bytes(&mut ctx.memory, out_a, &[0xbf; 12]);
    assert_eq!(wvnsprintfA(&mut ctx, out_a, 8, fmt_a, va), -1);
    assert_eq!(ctx.memory.read::<[u8; 8]>(out_a), *b"       \0");
    assert_eq!(ctx.memory.read::<u8>(out_a + 8), 0xbf);

    // Negative huge dynamic `*` width left-aligns without OOM.
    ctx.memory.write::<i32>(va, -999_999_999);
    ctx.memory.write::<u32>(va + 4, 7);
    assert_eq!(wvnsprintfA(&mut ctx, out_a, 8, fmt_a, va), -1);
    assert_eq!(ctx.memory.read::<[u8; 8]>(out_a), *b"7      \0");

    // Huge dynamic `.*` precision cannot OOM.
    put_a(&mut ctx, fmt_a, b"%.*d");
    ctx.memory.write::<u32>(va, 999_999_999);
    ctx.memory.write::<u32>(va + 4, 1);
    assert_eq!(wvnsprintfA(&mut ctx, out_a, 8, fmt_a, va), -1);
    assert_eq!(ctx.memory.read::<[u8; 8]>(out_a), *b"0000000\0");

    // L28: unmapped output buffer returns failure instead of reporting success.
    assert_eq!(wvnsprintfA(&mut ctx, 0xffff_f000, 16, fmt_a, va), -1);
    assert_eq!(StrCpyW(&mut ctx, 0xffff_f000, str_w), 0);
    assert_eq!(StrCpyNW(&mut ctx, 0xffff_f000, str_w, 4), 0);
    assert_eq!(SHStrDupA(&mut ctx, str_a, 0xffff_f000), 0x8000_4003);
}

#[test]
fn str_cmp_wine_order_negative_count_and_null() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::str_cmp_wine_order_negative_count_and_null"
        ),
        run_cmp_tests,
    );
}

fn run_cmp_tests() {
    let mut ctx = setup_ctx();
    let s1 = 0x2000;
    let s2 = 0x2020;
    let s3 = 0x2040;
    let s4 = 0x2060;
    let s5 = 0x2080;
    let s_abc = 0x20a0;
    let s_xyz = 0x20c0;
    let w1 = 0x2100;
    let w2 = 0x2140;
    let w3 = 0x2180;
    let w4 = 0x21c0;
    let w5 = 0x2200;
    let w_abc = 0x2240;
    let w_xyz = 0x2280;

    // Ported from Wine dlls/shlwapi/tests/string.c::test_StrCmpA & test_StrCmpW.
    put_a_raw(&mut ctx, s1, b"abcdef\0");
    put_a_raw(&mut ctx, s2, b"aBcdef\0");
    put_a_raw(&mut ctx, s3, b"a\0b");
    put_a_raw(&mut ctx, s4, b"a\0c");
    put_a_raw(&mut ctx, s5, b"a\xadd");
    put_a(&mut ctx, s_abc, b"abc");
    put_a(&mut ctx, s_xyz, b"xyz");

    put_w(&mut ctx, w1, "abcdef");
    put_w(&mut ctx, w2, "aBcdef");
    put_w_raw(&mut ctx, w3, &[b'a' as u16, 0, b'b' as u16]);
    put_w_raw(&mut ctx, w4, &[b'a' as u16, 0, b'c' as u16]);
    put_w_raw(&mut ctx, w5, &[b'a' as u16, 0xad, b'd' as u16]);
    put_w(&mut ctx, w_abc, "abc");
    put_w(&mut ctx, w_xyz, "xyz");

    // L29: NULL string handling (Wine test_StrCmpA / test_StrCmpW).
    kernel32::set_last_error(0xdeadbeef);
    assert_eq!(StrCmpNA(&mut ctx, 0, 0, 0), 0);
    assert_eq!(kernel32::GetLastError(&mut ctx), 0xdeadbeef);

    kernel32::set_last_error(0xdeadbeef);
    assert_eq!(StrCmpNIA(&mut ctx, 0, 0, 0), -2);
    assert_eq!(kernel32::GetLastError(&mut ctx), ERROR_INVALID_PARAMETER);

    kernel32::set_last_error(0xdeadbeef);
    assert_eq!(StrCmpNW(&mut ctx, 0, 0, 0), -2);
    assert_eq!(kernel32::GetLastError(&mut ctx), ERROR_INVALID_PARAMETER);

    kernel32::set_last_error(0xdeadbeef);
    assert_eq!(StrCmpNIW(&mut ctx, 0, 0, 0), -2);
    assert_eq!(kernel32::GetLastError(&mut ctx), ERROR_INVALID_PARAMETER);

    assert_eq!(StrCmpW(&mut ctx, 0, w1), -2);
    assert_eq!(StrCmpIW(&mut ctx, w1, 0), -2);

    for cs in [false, true] {
        kernel32::set_last_error(0xdeadbeef);
        assert!(!StrIsIntlEqualA(&mut ctx, cs, 0, 0, 0));
        assert_eq!(kernel32::GetLastError(&mut ctx), ERROR_INVALID_PARAMETER);
        kernel32::set_last_error(0xdeadbeef);
        assert!(!IntlStrEqWorkerA(&mut ctx, cs, 0, 0, 0));
        assert_eq!(kernel32::GetLastError(&mut ctx), ERROR_INVALID_PARAMETER);
        kernel32::set_last_error(0xdeadbeef);
        assert!(!StrIsIntlEqualW(&mut ctx, cs, 0, 0, 0));
        assert_eq!(kernel32::GetLastError(&mut ctx), ERROR_INVALID_PARAMETER);
        kernel32::set_last_error(0xdeadbeef);
        assert!(!IntlStrEqWorkerW(&mut ctx, cs, 0, 0, 0));
        assert_eq!(kernel32::GetLastError(&mut ctx), ERROR_INVALID_PARAMETER);
    }

    // Count == 0 stops early without modifying LastError.
    kernel32::set_last_error(0xdeadbeef);
    assert_eq!(StrCmpNA(&mut ctx, s1, s2, 0), 0);
    assert_eq!(StrCmpNIA(&mut ctx, s1, s2, 0), 0);
    assert_eq!(StrCmpNW(&mut ctx, w1, w2, 0), 0);
    assert_eq!(StrCmpNIW(&mut ctx, w1, w2, 0), 0);
    assert!(StrIsIntlEqualA(&mut ctx, true, s1, s2, 0));
    assert!(StrIsIntlEqualW(&mut ctx, true, w1, w2, 0));
    assert_eq!(kernel32::GetLastError(&mut ctx), 0xdeadbeef);

    // L4: negative count compares the whole string (not early-return equal).
    assert_eq!(StrCmpNA(&mut ctx, s_abc, s_xyz, -1), -1);
    assert_eq!(StrCmpNIA(&mut ctx, s_abc, s_xyz, -1), -1);
    assert_eq!(StrCmpNW(&mut ctx, w_abc, w_xyz, -1), -1);
    assert_eq!(StrCmpNIW(&mut ctx, w_abc, w_xyz, -1), -1);
    assert_eq!(StrCmpNCA(&mut ctx, s_abc, s_xyz, -1), -1);
    assert_eq!(StrCmpNICA(&mut ctx, s_abc, s_xyz, -1), -1);
    assert_eq!(StrCmpNCW(&mut ctx, w_abc, w_xyz, -1), -1);
    assert_eq!(StrCmpNICW(&mut ctx, w_abc, w_xyz, -1), -1);
    assert!(!IntlStrEqWorkerA(&mut ctx, false, s_abc, s_xyz, -1));
    assert!(!IntlStrEqWorkerW(&mut ctx, false, w_abc, w_xyz, -1));
    assert!(!StrIsIntlEqualA(&mut ctx, true, s_abc, s_xyz, -5));
    assert!(!StrIsIntlEqualW(&mut ctx, true, w_abc, w_xyz, -5));
    assert!(StrIsIntlEqualA(&mut ctx, false, s1, s2, -1));
    assert!(StrIsIntlEqualW(&mut ctx, false, w1, w2, -1));

    // L14: Windows sort order ('a' < 'B' in CompareString, whereas raw ASCII has 'B' < 'a').
    assert_eq!(StrCmpW(&mut ctx, w1, w2), -1);
    assert_eq!(StrCmpIW(&mut ctx, w1, w2), 0);
    assert_eq!(StrCmpNA(&mut ctx, s1, s2, 6), -1);
    assert_eq!(StrCmpNIA(&mut ctx, s1, s2, 6), 0);
    assert_eq!(StrCmpNW(&mut ctx, w1, w2, 6), -1);
    assert_eq!(StrCmpNIW(&mut ctx, w1, w2, 6), 0);
    assert_eq!(StrCmpNA(&mut ctx, s3, s4, 3), 0);
    assert_eq!(StrCmpNIA(&mut ctx, s3, s4, 3), 0);
    assert_eq!(StrCmpNW(&mut ctx, w3, w4, 3), 0);
    assert_eq!(StrCmpNIW(&mut ctx, w3, w4, 3), 0);
    // Windows sort order vs raw code-unit order: '_' < 'A' < 'a' < 'B' and 'é' (0xE9) < 'f' (0x66).
    let w_under = 0x22c0;
    let w_cap_a = 0x22e0;
    let w_eacute = 0x2300;
    let w_f = 0x2320;
    put_w(&mut ctx, w_under, "_a");
    put_w(&mut ctx, w_cap_a, "A");
    put_w(&mut ctx, w_eacute, "\u{00e9}");
    put_w(&mut ctx, w_f, "f");
    assert_eq!(StrCmpW(&mut ctx, w_under, w_cap_a), -1);
    assert_eq!(StrCmpIW(&mut ctx, w_under, w_cap_a), -1);
    assert_eq!(StrCmpW(&mut ctx, w_eacute, w_f), -1);
    assert_eq!(StrCmpIW(&mut ctx, w_eacute, w_f), -1);
    assert_eq!(StrCmpCW(&mut ctx, w_under, w_cap_a), 1); // raw: '_' (0x5f) > 'A' (0x41)
    assert_eq!(StrCmpCW(&mut ctx, w_eacute, w_f), 1); // raw: 0xe9 > 0x66

    // Wine soft-hyphen checks: StrCmpNA narrows both lengths to 2 (CompareStringA of "a\0" vs "a\xad"),
    // while StrCmpNIA/NW/NIW compare lengths 2 vs 3 ("a\0" vs "a\xadd").
    let lcid = kernel32::GetThreadLocale(&mut ctx);
    let expected_na = kernel32::CompareStringA(
        &mut ctx,
        lcid,
        0,
        crate::Ptr::new(s4),
        2,
        crate::Ptr::new(s5),
        2,
    )
    .wrapping_sub(2);
    assert_eq!(StrCmpNA(&mut ctx, s4, s5, 3), expected_na);
    assert_eq!(StrCmpNIA(&mut ctx, s4, s5, 3), -1);
    assert_eq!(StrCmpNIA(&mut ctx, s5, s4, 3), 1);
    assert_eq!(StrCmpNW(&mut ctx, w4, w5, 3), -1);
    assert_eq!(StrCmpNW(&mut ctx, w5, w4, 3), 1);
    assert_eq!(StrCmpNIW(&mut ctx, w4, w5, 3), -1);
    assert_eq!(StrCmpNIW(&mut ctx, w5, w4, 3), 1);
    assert!(!StrIsIntlEqualA(&mut ctx, false, s4, s5, 3));
    assert!(!StrIsIntlEqualW(&mut ctx, false, w4, w5, 3));

    // C-locale forms stay raw code-unit order ('b' 0x62 > 'B' 0x42).
    assert_eq!(StrCmpCA(&mut ctx, s1, s2), 1);
    assert_eq!(StrCmpCW(&mut ctx, w1, w2), 1);
    assert_eq!(StrCmpNCA(&mut ctx, s1, s2, 6), 1);
    assert_eq!(StrCmpNCW(&mut ctx, w1, w2, 6), 1);

    // ChrCmpIA / ChrCmpIW (Wine test_StrCmpA / test_StrCmpW).
    assert_eq!(ChrCmpIA(&mut ctx, b'a' as u32, b'a' as u32), 0);
    assert_eq!(ChrCmpIA(&mut ctx, b'b' as u32, b'B' as u32), 0);
    assert_eq!(ChrCmpIA(&mut ctx, b'a' as u32, b'z' as u32), -1);
    assert_eq!(ChrCmpIW(&mut ctx, b'a' as u32, b'z' as u32), -1);
}

#[test]
fn str_search_boundaries_and_chr_dup_edge_cases() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::str_search_boundaries_and_chr_dup_edge_cases"
        ),
        run_search_and_edge_tests,
    );
}

fn run_search_and_edge_tests() {
    let mut ctx = setup_ctx();

    // L12: StrStrNW / StrStrNIW (Wine test_StrStrNW / test_StrStrNIW).
    let deadbeef = 0x2000;
    let beef = 0x2040;
    let beef_lo = 0x2060;
    let abcdef = 0x2080;
    let cd = 0x20a0;
    put_w(&mut ctx, deadbeef, "DeAdBeEf");
    put_w(&mut ctx, beef, "BeEf");
    put_w(&mut ctx, beef_lo, "beef");
    put_w(&mut ctx, abcdef, "abcdef");
    put_w(&mut ctx, cd, "cd");

    assert_eq!(StrStrNW(&mut ctx, abcdef, cd, 3), abcdef + 4);
    assert_eq!(StrStrNIW(&mut ctx, abcdef, cd, 3), abcdef + 4);
    for count in 0..=4 {
        assert_eq!(StrStrNW(&mut ctx, deadbeef, beef, count), 0);
        assert_eq!(StrStrNIW(&mut ctx, deadbeef, beef_lo, count), 0);
    }
    for count in 5..=9 {
        assert_eq!(StrStrNW(&mut ctx, deadbeef, beef, count), deadbeef + 8);
        assert_eq!(StrStrNIW(&mut ctx, deadbeef, beef_lo, count), deadbeef + 8);
    }

    // L13: StrRStrIA / StrRStrIW (Wine test_StrRStrI + L13 example).
    let test_a = 0x2100;
    let test2_a = 0x2120;
    let xxabc_a = 0x2140;
    let pat_a = 0x2160;
    let pat_ax = 0x2170;
    let pat_ay = 0x2180;
    let pat_ab = 0x2190;
    let pat_abc = 0x21a0;
    put_a(&mut ctx, test_a, b"yAxxxxAy");
    put_a(&mut ctx, test2_a, b"ABABABAB");
    put_a(&mut ctx, xxabc_a, b"xxabc");
    put_a(&mut ctx, pat_a, b"A");
    put_a(&mut ctx, pat_ax, b"aX");
    put_a(&mut ctx, pat_ay, b"Ay");
    put_a(&mut ctx, pat_ab, b"ab");
    put_a(&mut ctx, pat_abc, b"abc");

    assert_eq!(StrRStrIA(&mut ctx, test_a, test_a + 4, pat_a), test_a + 1);
    assert_eq!(StrRStrIA(&mut ctx, test_a, test_a + 4, pat_ax), test_a + 1);
    assert_eq!(StrRStrIA(&mut ctx, test_a, test_a + 4, pat_ay), 0);
    assert_eq!(
        StrRStrIA(&mut ctx, test2_a, test2_a + 4, pat_ab),
        test2_a + 2
    );
    assert_eq!(
        StrRStrIA(&mut ctx, test2_a, test2_a + 3, pat_ab),
        test2_a + 2
    );
    assert_eq!(StrRStrIA(&mut ctx, test2_a, test2_a + 2, pat_ab), test2_a);
    assert_eq!(StrRStrIA(&mut ctx, test2_a, test2_a + 1, pat_ab), test2_a);
    assert_eq!(StrRStrIA(&mut ctx, test2_a, test2_a, pat_ab), 0);
    assert_eq!(
        StrRStrIA(&mut ctx, xxabc_a, xxabc_a + 3, pat_abc),
        xxabc_a + 2
    );

    let test2_w = 0x2200;
    let xxabc_w = 0x2240;
    let pat_ab_w = 0x2280;
    let pat_abc_w = 0x22a0;
    put_w(&mut ctx, test2_w, "ABABABAB");
    put_w(&mut ctx, xxabc_w, "xxabc");
    put_w(&mut ctx, pat_ab_w, "ab");
    put_w(&mut ctx, pat_abc_w, "abc");
    assert_eq!(
        StrRStrIW(&mut ctx, test2_w, test2_w + 6, pat_ab_w),
        test2_w + 4
    );
    assert_eq!(StrRStrIW(&mut ctx, test2_w, test2_w + 2, pat_ab_w), test2_w);
    assert_eq!(StrRStrIW(&mut ctx, test2_w, test2_w, pat_ab_w), 0);
    assert_eq!(
        StrRStrIW(&mut ctx, xxabc_w, xxabc_w + 6, pat_abc_w),
        xxabc_w + 4
    );

    // L30: StrChrW(s, 0) returns pointer to terminating NUL.
    assert_eq!(StrChrW(&mut ctx, abcdef, 0), abcdef + 12);

    // L30: StrRChrA/IA include character at lpEnd.
    let abc_a = 0x2300;
    put_a(&mut ctx, abc_a, b"abc");
    assert_eq!(StrRChrA(&mut ctx, abc_a, abc_a + 2, b'c' as u32), abc_a + 2);
    assert_eq!(
        StrRChrIA(&mut ctx, abc_a, abc_a + 2, b'C' as u32),
        abc_a + 2
    );

    // L30: StrRChrW/IW scan past embedded NUL inside [lpStart, lpEnd).
    let emb_w = 0x2320;
    put_w_raw(&mut ctx, emb_w, &[b'a' as u16, 0, b'x' as u16, b'Y' as u16]);
    assert_eq!(StrRChrW(&mut ctx, emb_w, emb_w + 8, b'x' as u32), emb_w + 4);
    assert_eq!(
        StrRChrIW(&mut ctx, emb_w, emb_w + 8, b'y' as u32),
        emb_w + 6
    );

    // L30: StrDupA/W(NULL) allocate a new empty NUL-terminated string.
    let dup_a = StrDupA(&mut ctx, 0);
    assert_ne!(dup_a, 0);
    assert_eq!(ctx.memory.read::<u8>(dup_a), 0);
    kernel32::LocalFree(&mut ctx, dup_a);

    let dup_w = StrDupW(&mut ctx, 0);
    assert_ne!(dup_w, 0);
    assert_eq!(ctx.memory.read::<u16>(dup_w), 0);
    kernel32::LocalFree(&mut ctx, dup_w);
}
