// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// The test_printf_format and test_StrCmpLogicalW case tables (marked `provenance: wine-data`
// beside them) are copied from Wine 12.0-rc1 dlls/shlwapi/tests/string.c:
//   Copyright 2003 Jon Griffiths
// Those tables are under the GNU Lesser General Public License, version 2.1 or (at your option)
// any later version, as Wine is (LICENSES/LGPL-2.1-or-later.txt); the rest of this file is
// Apache-2.0 (LICENSE).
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

// provenance: wine-data dlls/shlwapi/tests/string.c test_printf_format (LGPL-2.1-or-later)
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

    put_a(&mut ctx, end_a, b"end");
    put_w(&mut ctx, end_w, "end");
    put_a(&mut ctx, str_a, b"str");
    put_w(&mut ctx, str_w, "str");

    // Ported from Wine 12.0-rc1 `dlls/shlwapi/tests/string.c::test_printf_format` (lines 1954-2050).
    // Each row appends `|%s` with sentinel `"end"`/`L"end"` so wrong argument-size consumption
    // or wrong narrow/wide string interpretation corrupts the output immediately.
    enum ArgSpec {
        None,
        U32(u32),
        U64(u64),
        Str(u32, u32), // (arg_a, arg_w)
        Char(u32),
    }
    let wine_rows: &[(&str, ArgSpec, &[u8], &[u16])] = &[
        (
            "%qu",
            ArgSpec::None,
            b"qu|end",
            &[
                b'q' as u16,
                b'u' as u16,
                b'|' as u16,
                b'e' as u16,
                b'n' as u16,
                b'd' as u16,
            ],
        ),
        (
            "%ll",
            ArgSpec::None,
            b"|end",
            &[b'|' as u16, b'e' as u16, b'n' as u16, b'd' as u16],
        ),
        ("%lu", ArgSpec::U32(65537), b"65537|end", &[]),
        ("%llu", ArgSpec::U64(10), b"10|end", &[]),
        ("%lllllllu", ArgSpec::U64(10), b"10|end", &[]),
        ("%#lx", ArgSpec::U32(10), b"0xa|end", &[]),
        (
            "%#llx",
            ArgSpec::U64(0x10_0000_0000),
            b"0x1000000000|end",
            &[],
        ),
        (
            "%#lllx",
            ArgSpec::U64(0x10_0000_0000),
            b"0x1000000000|end",
            &[],
        ),
        ("%hu", ArgSpec::U32(65537), b"1|end", &[]),
        ("%hlu", ArgSpec::U32(65537), b"1|end", &[]),
        ("%hllx", ArgSpec::U64(0x1_0000_0010), b"100000010|end", &[]),
        ("%hlllx", ArgSpec::U64(0x1_0000_0010), b"100000010|end", &[]),
        ("%llhx", ArgSpec::U64(0x1_0000_0010), b"100000010|end", &[]),
        ("%lllhx", ArgSpec::U64(0x1_0000_0010), b"100000010|end", &[]),
        ("%lhu", ArgSpec::U32(65537), b"1|end", &[]),
        ("%hhu", ArgSpec::U32(65537), b"1|end", &[]),
        ("%hwu", ArgSpec::U32(65537), b"1|end", &[]),
        ("%whu", ArgSpec::U32(65537), b"1|end", &[]),
        (
            "%##lhllwlx",
            ArgSpec::U64(0x10_0000_0010),
            b"0x1000000010|end",
            &[],
        ),
        ("%##lhlwlx", ArgSpec::U32(0x0000_0010), b"0x10|end", &[]),
        (
            "%04lhlwllx",
            ArgSpec::U64(0x10_0000_0010),
            b"1000000010|end",
            &[],
        ),
        ("%s", ArgSpec::Str(str_a, str_w), b"str|end", &[]),
        ("%S", ArgSpec::Str(str_w, str_a), b"str|end", &[]),
        ("%ls", ArgSpec::Str(str_w, str_w), b"str|end", &[]),
        ("%lS", ArgSpec::Str(str_w, str_w), b"str|end", &[]),
        ("%lls", ArgSpec::Str(str_a, str_w), b"str|end", &[]),
        ("%llS", ArgSpec::Str(str_w, str_a), b"str|end", &[]),
        ("%llls", ArgSpec::Str(str_w, str_w), b"str|end", &[]),
        ("%lllS", ArgSpec::Str(str_w, str_w), b"str|end", &[]),
        ("%lllls", ArgSpec::Str(str_a, str_w), b"str|end", &[]),
        ("%llllS", ArgSpec::Str(str_w, str_a), b"str|end", &[]),
        ("%hs", ArgSpec::Str(str_a, str_a), b"str|end", &[]),
        ("%hS", ArgSpec::Str(str_a, str_a), b"str|end", &[]),
        ("%ws", ArgSpec::Str(str_w, str_w), b"str|end", &[]),
        ("%wS", ArgSpec::Str(str_w, str_w), b"str|end", &[]),
        ("%hhs", ArgSpec::Str(str_a, str_a), b"str|end", &[]),
        ("%hhS", ArgSpec::Str(str_a, str_a), b"str|end", &[]),
        ("%wws", ArgSpec::Str(str_w, str_w), b"str|end", &[]),
        ("%wwS", ArgSpec::Str(str_w, str_w), b"str|end", &[]),
        ("%wwws", ArgSpec::Str(str_w, str_w), b"str|end", &[]),
        ("%wwwS", ArgSpec::Str(str_w, str_w), b"str|end", &[]),
        ("%hws", ArgSpec::Str(str_w, str_a), b"str|end", &[]),
        ("%hwS", ArgSpec::Str(str_w, str_a), b"str|end", &[]),
        ("%whs", ArgSpec::Str(str_w, str_a), b"str|end", &[]),
        ("%whS", ArgSpec::Str(str_w, str_a), b"str|end", &[]),
        ("%hwls", ArgSpec::Str(str_w, str_a), b"str|end", &[]),
        ("%hwlls", ArgSpec::Str(str_w, str_a), b"str|end", &[]),
        ("%hwlS", ArgSpec::Str(str_w, str_a), b"str|end", &[]),
        ("%hwllS", ArgSpec::Str(str_w, str_a), b"str|end", &[]),
        ("%lhws", ArgSpec::Str(str_w, str_a), b"str|end", &[]),
        ("%llhws", ArgSpec::Str(str_w, str_a), b"str|end", &[]),
        ("%lhwS", ArgSpec::Str(str_w, str_a), b"str|end", &[]),
        ("%llhwS", ArgSpec::Str(str_w, str_a), b"str|end", &[]),
        (
            "%c",
            ArgSpec::Char(0x95c8),
            b"\xc8|end",
            &[0x95c8, b'|' as u16, b'e' as u16, b'n' as u16, b'd' as u16],
        ),
        (
            "%lc",
            ArgSpec::Char(0x95c8),
            b"?|end",
            &[0x95c8, b'|' as u16, b'e' as u16, b'n' as u16, b'd' as u16],
        ),
        (
            "%llc",
            ArgSpec::Char(0x95c8),
            b"\xc8|end",
            &[0x95c8, b'|' as u16, b'e' as u16, b'n' as u16, b'd' as u16],
        ),
        (
            "%lllc",
            ArgSpec::Char(0x95c8),
            b"?|end",
            &[0x95c8, b'|' as u16, b'e' as u16, b'n' as u16, b'd' as u16],
        ),
        (
            "%llllc",
            ArgSpec::Char(0x95c8),
            b"\xc8|end",
            &[0x95c8, b'|' as u16, b'e' as u16, b'n' as u16, b'd' as u16],
        ),
        (
            "%lllllc",
            ArgSpec::Char(0x95c8),
            b"?|end",
            &[0x95c8, b'|' as u16, b'e' as u16, b'n' as u16, b'd' as u16],
        ),
        (
            "%C",
            ArgSpec::Char(0x95c8),
            b"?|end",
            &[0x00c8, b'|' as u16, b'e' as u16, b'n' as u16, b'd' as u16],
        ),
        (
            "%lC",
            ArgSpec::Char(0x95c8),
            b"?|end",
            &[0x95c8, b'|' as u16, b'e' as u16, b'n' as u16, b'd' as u16],
        ),
        (
            "%llC",
            ArgSpec::Char(0x95c8),
            b"?|end",
            &[0x00c8, b'|' as u16, b'e' as u16, b'n' as u16, b'd' as u16],
        ),
        (
            "%lllC",
            ArgSpec::Char(0x95c8),
            b"?|end",
            &[0x95c8, b'|' as u16, b'e' as u16, b'n' as u16, b'd' as u16],
        ),
        (
            "%llllC",
            ArgSpec::Char(0x95c8),
            b"?|end",
            &[0x00c8, b'|' as u16, b'e' as u16, b'n' as u16, b'd' as u16],
        ),
        (
            "%lllllC",
            ArgSpec::Char(0x95c8),
            b"?|end",
            &[0x95c8, b'|' as u16, b'e' as u16, b'n' as u16, b'd' as u16],
        ),
        (
            "%hc",
            ArgSpec::Char(0x95c8),
            b"\xc8|end",
            &[0x00c8, b'|' as u16, b'e' as u16, b'n' as u16, b'd' as u16],
        ),
        (
            "%hhc",
            ArgSpec::Char(0x95c8),
            b"\xc8|end",
            &[0x00c8, b'|' as u16, b'e' as u16, b'n' as u16, b'd' as u16],
        ),
        (
            "%hhhc",
            ArgSpec::Char(0x95c8),
            b"\xc8|end",
            &[0x00c8, b'|' as u16, b'e' as u16, b'n' as u16, b'd' as u16],
        ),
        (
            "%wc",
            ArgSpec::Char(0x95c8),
            b"?|end",
            &[0x95c8, b'|' as u16, b'e' as u16, b'n' as u16, b'd' as u16],
        ),
        (
            "%wC",
            ArgSpec::Char(0x95c8),
            b"?|end",
            &[0x95c8, b'|' as u16, b'e' as u16, b'n' as u16, b'd' as u16],
        ),
        (
            "%hwc",
            ArgSpec::Char(0x95c8),
            b"?|end",
            &[0x00c8, b'|' as u16, b'e' as u16, b'n' as u16, b'd' as u16],
        ),
        (
            "%whc",
            ArgSpec::Char(0x95c8),
            b"?|end",
            &[0x00c8, b'|' as u16, b'e' as u16, b'n' as u16, b'd' as u16],
        ),
        (
            "%hwC",
            ArgSpec::Char(0x95c8),
            b"?|end",
            &[0x00c8, b'|' as u16, b'e' as u16, b'n' as u16, b'd' as u16],
        ),
        (
            "%whC",
            ArgSpec::Char(0x95c8),
            b"?|end",
            &[0x00c8, b'|' as u16, b'e' as u16, b'n' as u16, b'd' as u16],
        ),
        ("%I64u", ArgSpec::U64(10), b"10|end", &[]),
        ("%llI64u", ArgSpec::U64(10), b"10|end", &[]),
        ("%I64llu", ArgSpec::U64(10), b"10|end", &[]),
        ("%I64s", ArgSpec::Str(str_a, str_w), b"str|end", &[]),
        ("%q%u", ArgSpec::U32(10), b"q10|end", &[]),
        ("%lhw%u", ArgSpec::None, b"%u|end", &[]),
        ("%u% ", ArgSpec::U32(10), b"10|end", &[]),
        ("%u% %u", ArgSpec::U32(10), b"10%u|end", &[]),
        ("%  ll u", ArgSpec::None, b" u|end", &[]),
        ("% llu", ArgSpec::U64(10), b"10|end", &[]),
        ("%# llx", ArgSpec::U64(10), b"0xa|end", &[]),
        ("%  #llx", ArgSpec::U64(10), b"0xa|end", &[]),
    ];

    for (spec, arg_spec, exp_a, exp_w_override) in wine_rows {
        let full = format!("{spec}|%s");
        put_a(&mut ctx, fmt_a, full.as_bytes());
        put_w(&mut ctx, fmt_w, &full);
        let exp_w: Vec<u16> = if exp_w_override.is_empty() {
            exp_a.iter().copied().map(u16::from).collect()
        } else {
            exp_w_override.to_vec()
        };

        let write_args = |ctx: &mut Context, wide: bool| match *arg_spec {
            ArgSpec::None => {
                ctx.memory
                    .write::<u32>(va, if wide { end_w } else { end_a });
            }
            ArgSpec::U32(v) | ArgSpec::Char(v) => {
                ctx.memory.write::<u32>(va, v);
                ctx.memory
                    .write::<u32>(va + 4, if wide { end_w } else { end_a });
            }
            ArgSpec::U64(v) => {
                ctx.memory.write::<u32>(va, v as u32);
                ctx.memory.write::<u32>(va + 4, (v >> 32) as u32);
                ctx.memory
                    .write::<u32>(va + 8, if wide { end_w } else { end_a });
            }
            ArgSpec::Str(a_ptr, w_ptr) => {
                ctx.memory
                    .write::<u32>(va, if wide { w_ptr } else { a_ptr });
                ctx.memory
                    .write::<u32>(va + 4, if wide { end_w } else { end_a });
            }
        };

        write_args(&mut ctx, false);
        let na = wvnsprintfA(&mut ctx, out_a, 128, fmt_a, va);
        assert_eq!(na, exp_a.len() as i32, "wvnsprintfA len for {spec}");
        let got_a = ctx.memory.read_cstr(out_a);
        assert_eq!(got_a, *exp_a, "wvnsprintfA out for {spec}");

        write_args(&mut ctx, true);
        let nw = wvnsprintfW(&mut ctx, out_w, 128, fmt_w, va);
        assert_eq!(nw, exp_w.len() as i32, "wvnsprintfW len for {spec}");
        let got_w: Vec<u16> = (0..exp_w.len())
            .map(|k| ctx.memory.read::<u16>(out_w + (k as u32) * 2))
            .collect();
        assert_eq!(got_w, exp_w, "wvnsprintfW out for {spec}");
        assert_eq!(ctx.memory.read::<u16>(out_w + (exp_w.len() as u32) * 2), 0);
    }

    // Standard conversions (%% %d %i %o %X %p %hd %zd %td %jd %*d %.*s %*.*s).
    put_a(&mut ctx, fmt_a, b"%%|%d|%i|%o|%X|%p|%hd|%*.*s");
    ctx.memory.write::<i32>(va, -42);
    ctx.memory.write::<i32>(va + 4, 17);
    ctx.memory.write::<u32>(va + 8, 0o755);
    ctx.memory.write::<u32>(va + 12, 0x2a);
    ctx.memory.write::<u32>(va + 16, 0x1234abcd);
    ctx.memory.write::<u32>(va + 20, 0x0001_fffe);
    ctx.memory.write::<u32>(va + 24, 5);
    ctx.memory.write::<u32>(va + 28, 2);
    ctx.memory.write::<u32>(va + 32, str_a);
    assert_eq!(wvnsprintfA(&mut ctx, out_a, 128, fmt_a, va), 33);
    assert_eq!(
        ctx.memory.read_str(out_a),
        "%|-42|17|755|2A|1234ABCD|-2|   st"
    );

    // W1: code page 1252 conversions in both directions (U+2019 <-> 0x92) and unrepresentable -> '?'.
    let quote_w = 0x2840;
    let quote_a = 0x2880;
    let cyr_w = 0x28c0;
    put_w(&mut ctx, quote_w, "It\u{2019}s");
    put_a(&mut ctx, quote_a, b"It\x92s");
    put_w(&mut ctx, cyr_w, "\u{0410}\u{4e2d}");

    put_a(&mut ctx, fmt_a, b"%ls|%S|%lc|%C");
    ctx.memory.write::<u32>(va, quote_w);
    ctx.memory.write::<u32>(va + 4, cyr_w);
    ctx.memory.write::<u32>(va + 8, 0x2019);
    ctx.memory.write::<u32>(va + 12, 0x0410);
    assert_eq!(wvnsprintfA(&mut ctx, out_a, 64, fmt_a, va), 11);
    assert_eq!(ctx.memory.read_cstr(out_a), b"It\x92s|??|\x92|?");

    put_w(&mut ctx, fmt_w, "%hs|%S|%hc|%C");
    ctx.memory.write::<u32>(va, quote_a);
    ctx.memory.write::<u32>(va + 4, quote_a);
    ctx.memory.write::<u32>(va + 8, 0x92);
    ctx.memory.write::<u32>(va + 12, 0x80); // Euro sign in cp1252 -> U+20AC
    assert_eq!(wvnsprintfW(&mut ctx, out_w, 64, fmt_w, va), 13);
    assert_eq!(
        ctx.memory.read_wstr(out_w).to_string_lossy(),
        "It\u{2019}s|It\u{2019}s|\u{2019}|\u{20ac}"
    );

    // W6: %n after dynamic `*` stores total output count across the entire format string (8, not 5).
    put_a(&mut ctx, fmt_a, b"abc%*d%n");
    ctx.memory.write::<u32>(va, 5);
    ctx.memory.write::<u32>(va + 4, 7);
    ctx.memory.write::<u32>(va + 8, n_out);
    ctx.memory.write::<i32>(n_out, -1);
    assert_eq!(wvnsprintfA(&mut ctx, out_a, 64, fmt_a, va), 8);
    assert_eq!(ctx.memory.read_str(out_a), "abc    7");
    assert_eq!(ctx.memory.read::<i32>(n_out), 8);

    // W6: positional %1$s returns -1 and empties buffer (buf[0] = 0).
    put_a(&mut ctx, fmt_a, b"%1$s");
    put_a(&mut ctx, out_a, b"stale");
    assert_eq!(wvnsprintfA(&mut ctx, out_a, 64, fmt_a, va), -1);
    assert_eq!(ctx.memory.read::<u8>(out_a), 0);

    // W6: exact-length output (len == limit) returns `limit` without writing a NUL terminator.
    put_a(&mut ctx, fmt_a, b"12345");
    crate::guest::write_bytes(&mut ctx.memory, out_a, &[0xbf; 8]);
    assert_eq!(wvnsprintfA(&mut ctx, out_a, 5, fmt_a, va), 5);
    assert_eq!(
        ctx.memory.read::<[u8; 6]>(out_a),
        [b'1', b'2', b'3', b'4', b'5', 0xbf]
    );

    put_w(&mut ctx, fmt_w, "12345");
    crate::guest::write_bytes(&mut ctx.memory, out_w, &[0xbf; 14]);
    assert_eq!(wvnsprintfW(&mut ctx, out_w, 5, fmt_w, va), 5);
    assert_eq!(
        ctx.memory.read::<[u16; 6]>(out_w),
        [
            b'1' as u16,
            b'2' as u16,
            b'3' as u16,
            b'4' as u16,
            b'5' as u16,
            0xbfbf
        ]
    );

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

    // W7: huge dynamic `*` width/precision and huge literal width with limit=0x7fffffff cannot OOM.
    put_a(&mut ctx, fmt_a, b"%*d");
    ctx.memory.write::<u32>(va, 999_999_999);
    ctx.memory.write::<u32>(va + 4, 1);
    crate::guest::write_bytes(&mut ctx.memory, out_a, &[0xbf; 12]);
    assert_eq!(wvnsprintfA(&mut ctx, out_a, 8, fmt_a, va), -1);
    assert_eq!(ctx.memory.read::<[u8; 8]>(out_a), *b"       \0");
    assert_eq!(ctx.memory.read::<u8>(out_a + 8), 0xbf);

    ctx.memory.write::<i32>(va, -999_999_999);
    ctx.memory.write::<u32>(va + 4, 7);
    assert_eq!(wvnsprintfA(&mut ctx, out_a, 8, fmt_a, va), -1);
    assert_eq!(ctx.memory.read::<[u8; 8]>(out_a), *b"7      \0");

    put_a(&mut ctx, fmt_a, b"%.*d");
    ctx.memory.write::<u32>(va, 999_999_999);
    ctx.memory.write::<u32>(va + 4, 1);
    assert_eq!(wvnsprintfA(&mut ctx, out_a, 8, fmt_a, va), -1);
    assert_eq!(ctx.memory.read::<[u8; 8]>(out_a), *b"0000000\0");

    put_a(&mut ctx, fmt_a, b"%999999999d");
    ctx.memory.write::<u32>(va, 1);
    assert_eq!(wvnsprintfA(&mut ctx, out_a, 0x7fff_ffff, fmt_a, va), -1);

    // W7: bad %s / %n / va_list pointers fail cleanly with buf[0] = 0 instead of trapping.
    put_a(&mut ctx, fmt_a, b"%s");
    put_a(&mut ctx, out_a, b"keep");
    ctx.memory.write::<u32>(va, 0xffff_f000);
    assert_eq!(wvnsprintfA(&mut ctx, out_a, 32, fmt_a, va), -1);
    assert_eq!(ctx.memory.read::<u8>(out_a), 0);

    put_a(&mut ctx, out_a, b"keep");
    ctx.memory.write::<u32>(va, 0x100);
    assert_eq!(wvnsprintfA(&mut ctx, out_a, 32, fmt_a, va), -1);
    assert_eq!(ctx.memory.read::<u8>(out_a), 0);

    put_a(&mut ctx, fmt_a, b"hi%n");
    put_a(&mut ctx, out_a, b"keep");
    ctx.memory.write::<u32>(va, 0xffff_f000);
    assert_eq!(wvnsprintfA(&mut ctx, out_a, 32, fmt_a, va), -1);
    assert_eq!(ctx.memory.read::<u8>(out_a), 0);

    put_a(&mut ctx, fmt_a, b"%d");
    put_a(&mut ctx, out_a, b"keep");
    assert_eq!(wvnsprintfA(&mut ctx, out_a, 32, fmt_a, 0xffff_f000), -1);
    assert_eq!(ctx.memory.read::<u8>(out_a), 0);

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

// provenance: wine-data dlls/shlwapi/tests/string.c test_StrCmpLogicalW (LGPL-2.1-or-later)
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

    // Wine test_StrCmpA/W soft-hyphen checks: StrCmpNIA/NW/NIW compare lengths 2 vs 3 ("a\0" vs "a\xadd").
    // (Note: StrCmpNA narrows both lengths to 2; under NT4 ms_sort U+00AD is punctuation rather than
    // Win10's unsortable, so StrCmpNA(s4, s5, 3) is -1 here whereas Wine 12's Win10 table gives 0.)
    assert_eq!(StrCmpNIA(&mut ctx, s4, s5, 3), -1);
    assert_eq!(StrCmpNIA(&mut ctx, s5, s4, 3), 1);
    assert_eq!(StrCmpNW(&mut ctx, w4, w5, 3), -1);
    assert_eq!(StrCmpNW(&mut ctx, w5, w4, 3), 1);
    assert_eq!(StrCmpNIW(&mut ctx, w4, w5, 3), -1);
    assert_eq!(StrCmpNIW(&mut ctx, w5, w4, 3), 1);
    assert!(!StrIsIntlEqualA(&mut ctx, false, s4, s5, 3));
    assert!(!StrIsIntlEqualW(&mut ctx, false, w4, w5, 3));

    // W3: ChrCmpIA / ChrCmpIW use CompareString sort order (punctuation '_' < 'A', 'a' == 'A').
    assert_eq!(ChrCmpIA(&mut ctx, b'a' as u32, b'a' as u32), 0);
    assert_eq!(ChrCmpIA(&mut ctx, b'b' as u32, b'B' as u32), 0);
    assert_eq!(ChrCmpIA(&mut ctx, b'a' as u32, b'z' as u32), -1);
    assert_eq!(ChrCmpIA(&mut ctx, b'_' as u32, b'A' as u32), -1);
    assert_eq!(ChrCmpIW(&mut ctx, b'a' as u32, b'a' as u32), 0);
    assert_eq!(ChrCmpIW(&mut ctx, b'b' as u32, b'B' as u32), 0);
    assert_eq!(ChrCmpIW(&mut ctx, b'_' as u32, b'A' as u32), -1);
    assert_eq!(ChrCmpIW(&mut ctx, 0x00e9, b'f' as u32), -1);

    // W3: Wine dlls/shlwapi/tests/string.c::test_StrCmpLogicalW (full ordered list).
    let logical_strs: &[&str] = &[
        "",
        "$",
        "@",
        "|",
        "\u{2603}",
        "001",
        "1",
        "02",
        "02a",
        "2",
        "2a",
        "2B",
        "2c",
        "10",
        "11",
        "123",
        "\u{ff11}\u{ff12}\u{ff13}",
        "124",
        "\u{ff11}\u{ff12}\u{ff14}",
        "1234",
        "\u{ff11}\u{ff12}\u{ff13}\u{ff14}",
        "1000000000000000000",
        "10000000000000000000",
        "10000000000000000001",
        "10000000000000000001000000000000000000",
        "100000000000000000010000000000000000000",
        "100000000000000000010000000000000000001",
        "10000000000000000001000000000000000001",
        "100000000000000000010000000000000000010",
        "100000000000000000010000000000000000011",
        "10000000000000000001000000000000000010",
        "10000000000000000001000000000000000011",
        "1000000000000000001",
        "10000000000000000010",
        "10000000000000000011",
        "1000000000000000010",
        "1000000000000000011",
        "a",
        "\u{1f9ad}",
    ];
    let p_la = 0x3800;
    let p_lb = 0x3a00;
    for (ai, sa) in logical_strs.iter().enumerate() {
        put_w(&mut ctx, p_la, sa);
        for (bi, sb) in logical_strs.iter().enumerate() {
            put_w(&mut ctx, p_lb, sb);
            let res = StrCmpLogicalW(&mut ctx, p_la, p_lb);
            if ai < bi {
                assert!(res < 0, "StrCmpLogicalW({sa:?}, {sb:?}) = {res}, want < 0");
            } else if ai == bi {
                assert_eq!(res, 0, "StrCmpLogicalW({sa:?}, {sb:?}) = {res}, want 0");
            } else {
                assert!(res > 0, "StrCmpLogicalW({sa:?}, {sb:?}) = {res}, want > 0");
            }
        }
    }
    put_w(&mut ctx, p_la, "_a");
    put_w(&mut ctx, p_lb, "A");
    assert_eq!(StrCmpLogicalW(&mut ctx, p_la, p_lb), -1);
    assert!(StrCmpLogicalW(&mut ctx, 0, p_lb) < 0);
    assert!(StrCmpLogicalW(&mut ctx, p_lb, 0) < 0);
    assert!(StrCmpLogicalW(&mut ctx, 0, 0) < 0);

    // W9: unreadable source pointers fail instead of treating source as empty string.
    assert_eq!(StrCmpCA(&mut ctx, 0xffff_f000, s_abc), -2);
    assert_eq!(StrCmpCW(&mut ctx, 0xffff_f000, w_abc), -2);
    assert_eq!(StrCmpICA(&mut ctx, 0x100, s_abc), -2);
    assert_eq!(StrCmpICW(&mut ctx, 0x100, w_abc), -2);
    put_w(&mut ctx, p_la, "keep");
    assert_eq!(StrCpyW(&mut ctx, p_la, 0xffff_f000), 0);
    assert_eq!(ctx.memory.read_wstr(p_la).to_string_lossy(), "keep");
    assert_eq!(StrCpyNW(&mut ctx, p_la, 0xffff_f000, 8), 0);
    assert_eq!(ctx.memory.read_wstr(p_la).to_string_lossy(), "keep");
    put_a(&mut ctx, p_la, b"keep");
    assert_eq!(StrCatBuffA(&mut ctx, p_la, 0xffff_f000, 16), 0);
    assert_eq!(ctx.memory.read_str(p_la), "keep");
    put_w(&mut ctx, p_la, "keep");
    assert_eq!(StrCatBuffW(&mut ctx, p_la, 0xffff_f000, 16), 0);
    assert_eq!(ctx.memory.read_wstr(p_la).to_string_lossy(), "keep");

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
