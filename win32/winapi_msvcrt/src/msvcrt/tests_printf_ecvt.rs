//! Tests for %Z/%hZ/%wZ format specifiers, binary-mode fwprintf, and _ecvt/_fcvt
//! (A1-25 + A1-32).

use super::ecvt::cvt_format;
use super::printf::*;
use super::stdio::*;
use crate::test_util::{context_of, in_own_process};

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

fn put_w(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, u) in s.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(addr + (i as u32) * 2, u);
    }
}

#[test]
fn printf_z_specifiers() {
    let mut ctx = context_of(0x40_0000);
    let out = 0x2000;
    let fmt = 0x2200;
    let str_a = 0x2400;
    let str_w = 0x2500;
    let ansi_s = 0x2600;
    let uni_s = 0x2620;
    let null_buf_s = 0x2640;
    put_a(&mut ctx, str_a, "not wide");
    put_w(&mut ctx, str_w, "wide");
    // ANSI_STRING { Length: 2, MaximumLength: 8, Buffer: str_a }
    ctx.memory.write::<u16>(ansi_s, 2);
    ctx.memory.write::<u16>(ansi_s + 2, 8);
    ctx.memory.write::<u32>(ansi_s + 4, str_a);
    // UNICODE_STRING { Length: 4 (2 chars), MaximumLength: 8, Buffer: str_w }
    ctx.memory.write::<u16>(uni_s, 4);
    ctx.memory.write::<u16>(uni_s + 2, 8);
    ctx.memory.write::<u32>(uni_s + 4, str_w);
    // ANSI_STRING { Length: 1, MaximumLength: 1, Buffer: NULL }
    ctx.memory.write::<u16>(null_buf_s, 1);
    ctx.memory.write::<u16>(null_buf_s + 2, 1);
    ctx.memory.write::<u32>(null_buf_s + 4, 0);

    let va = 0x2700;
    put_a(&mut ctx, fmt, "%Z");
    ctx.memory.write::<u32>(va, ansi_s);
    assert_eq!(vsprintf(&mut ctx, out, fmt, va), 2);
    assert_eq!(ctx.memory.read_str(out), "no");

    put_a(&mut ctx, fmt, "%wZ");
    ctx.memory.write::<u32>(va, uni_s);
    assert_eq!(vsprintf(&mut ctx, out, fmt, va), 2);
    assert_eq!(ctx.memory.read_str(out), "wi");

    put_a(&mut ctx, fmt, "%Z");
    ctx.memory.write::<u32>(va, null_buf_s);
    assert_eq!(vsprintf(&mut ctx, out, fmt, va), 6);
    assert_eq!(ctx.memory.read_str(out), "(null)");

    // Wide swprintf with %Z and %hZ reads ANSI_STRING.
    put_w(&mut ctx, fmt, "%Z|%hZ");
    ctx.memory.write::<u16>(ansi_s, 8);
    ctx.memory.write::<u32>(va, ansi_s);
    ctx.memory.write::<u32>(va + 4, ansi_s);
    assert_eq!(vswprintf(&mut ctx, out, fmt, va), 17);
    assert_eq!(
        ctx.memory.read_wstr(out).to_string_lossy(),
        "not wide|not wide"
    );
}

#[test]
fn fwprintf_binary_stream_writes_utf16le() {
    in_own_process(
        concat!(module_path!(), "::fwprintf_binary_stream_writes_utf16le"),
        || {
            let dir =
                std::env::temp_dir().join(format!("winapi-fwprintf-bin-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::env::set_current_dir(&dir).unwrap();
            let mut ctx = super::tests::ctx();
            let path = 0x2000;
            let mode = 0x2100;
            let fmt = 0x2200;
            put_a(&mut ctx, path, "bin.tst");
            put_a(&mut ctx, mode, "wb");
            let fp = fopen(&mut ctx, path, mode);
            assert_ne!(fp, 0);
            put_w(&mut ctx, fmt, "unicode\n");
            let ret = vfwprintf(&mut ctx, fp, fmt, 0);
            assert_eq!(ret, 8);
            assert_eq!(ftell(&mut ctx, fp), 16);
            assert_eq!(fclose(&mut ctx, fp), 0);
        },
    );
}

#[test]
fn ecvt_and_fcvt_match_msvc_rules() {
    let cases: &[(f64, i32, &str, i32, &str, i32, i32)] = &[
        (45.0, 2, "45", 2, "4500", 2, 0),
        (0.0001, 1, "1", -3, "", -3, 0),
        (0.0001, 10, "1000000000", -3, "1000000", -3, 0),
        (-111.0001, 5, "11100", 3, "11100010", 3, 1),
        (0.0, 5, "00000", 0, "00000", 0, 0),
        (-0.0, 0, "", 0, "", 0, 1),
        (-123.0001, -3, "", 3, "", 3, 1),
        (99.99, 1, "1", 3, "1000", 3, 0),
        (0.0063, 2, "63", -2, "1", -1, 0),
        (0.09999999996, 2, "10", 0, "10", 0, 0),
        (0.6, 0, "", 1, "1", 1, 0),
        (0.49, 0, "", 0, "", 0, 0),
        (f64::NAN, 2, "1$", 1, "1#R", 1, 0),
        (f64::NAN, 5, "1#QNB", 1, "1#QNAN", 1, 0),
        (-f64::NAN, 2, "1$", 1, "1#J", 1, 1),
        (-f64::NAN, 5, "1#IND", 1, "1#IND0", 1, 1),
        (f64::INFINITY, 2, "1$", 1, "1#J", 1, 0),
        (f64::INFINITY, 5, "1#INF", 1, "1#INF0", 1, 0),
    ];
    for &(val, cnt, ee, ed, fe, fd, sgn) in cases {
        let (ds, d, s) = cvt_format(val, cnt, false);
        assert_eq!(
            (String::from_utf8_lossy(&ds).as_ref(), d, s),
            (ee, ed, sgn),
            "_ecvt({val}, {cnt})"
        );
        let (ds, d, s) = cvt_format(val, cnt, true);
        assert_eq!(
            (String::from_utf8_lossy(&ds).as_ref(), d, s),
            (fe, fd, sgn),
            "_fcvt({val}, {cnt})"
        );
    }
}
