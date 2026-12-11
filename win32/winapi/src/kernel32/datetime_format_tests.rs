//! GetDateFormatA/GetTimeFormatA. The expected values are Wine's dlls/kernel32/tests/locale.c
//! test_GetDateFormatA and test_GetTimeFormatA (en-US), which pass on Windows.

use crate::kernel32::{GetDateFormatA, GetTimeFormatA, GetTimeFormatW, last_error, set_last_error};
use crate::test_util::context_of;

const LCID: u32 = 0x409;
const NUO: u32 = 0x8000_0000;
const TIME: u32 = 0x1000;
const FMT: u32 = 0x2000;
const BUF: u32 = 0x3000;

fn set_time(ctx: &mut runtime::Context, t: [u16; 8]) {
    for (i, v) in t.iter().enumerate() {
        ctx.memory.write::<u16>(TIME + 2 * i as u32, *v);
    }
}

fn fmt(ctx: &mut runtime::Context, f: Option<&str>) -> u32 {
    let Some(f) = f else { return 0 };
    for (i, b) in f.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(FMT + i as u32, b);
    }
    FMT
}

fn out(ctx: &runtime::Context) -> String {
    let mut s = String::new();
    for i in 0.. {
        let b = ctx.memory.read::<u8>(BUF + i);
        if b == 0 {
            break;
        }
        s.push(b as char);
    }
    s
}

fn time_str(ctx: &mut runtime::Context, flags: u32, f: Option<&str>) -> Option<String> {
    let f = fmt(ctx, f);
    let r = GetTimeFormatA(ctx, LCID, flags, TIME, f, BUF, 80);
    if r == 0 {
        return None;
    }
    let s = out(ctx);
    assert_eq!(r as usize, s.len() + 1);
    Some(s)
}

fn date_str(ctx: &mut runtime::Context, flags: u32, f: Option<&str>) -> Option<String> {
    let f = fmt(ctx, f);
    let r = GetDateFormatA(ctx, LCID, flags, TIME, f, BUF, 80);
    if r == 0 {
        return None;
    }
    let s = out(ctx);
    assert_eq!(r as usize, s.len() + 1);
    Some(s)
}

#[test]
fn get_time_format_a() {
    let mut ctx = context_of(0x10000);
    let ctx = &mut ctx;
    set_time(ctx, [0x0202; 8]);
    set_last_error(0);
    assert_eq!(time_str(ctx, 8, Some("tt HH':'mm'@'ss")), None);
    assert_eq!(last_error(), 87);
    set_time(ctx, [0x0202, 0x0202, 0x0202, 0x0202, 8, 56, 13, 22]);
    assert_eq!(
        time_str(ctx, 8, Some("tt HH':'mm'@'ss")).as_deref(),
        Some("AM 08:56@13")
    );
    assert_eq!(time_str(ctx, NUO | 8, Some("HH")), None);
    assert_eq!(last_error(), 1004);
    let f = fmt(ctx, Some(" HH"));
    assert_eq!(GetTimeFormatA(ctx, LCID, 8, TIME, f, BUF, 2), 0);
    assert_eq!(last_error(), 122);
    let f = fmt(ctx, Some("tt HH':'mm'@'ss"));
    assert_eq!(GetTimeFormatA(ctx, LCID, 8, TIME, f, 0, 0), 12);
    assert_eq!(time_str(ctx, NUO | 1, None).as_deref(), Some("8 AM"));
    assert_eq!(time_str(ctx, 1, Some("m1s2m3s4")).as_deref(), Some(""));
    assert_eq!(time_str(ctx, NUO | 2, None).as_deref(), Some("8:56 AM"));
    assert_eq!(
        time_str(ctx, 2, Some("h:m:s tt")).as_deref(),
        Some("8:56 AM")
    );
    assert_eq!(
        time_str(ctx, 2, Some("h.@:m.@:s.@:tt")).as_deref(),
        Some("8.@:56AM")
    );
    assert_eq!(time_str(ctx, 2, Some("s1s2s3")).as_deref(), Some(""));
    assert_eq!(time_str(ctx, 0, Some("t/tt")).as_deref(), Some("A/AM"));
    ctx.memory.write::<u16>(TIME + 8, 13);
    assert_eq!(time_str(ctx, 0, Some("t/tt")).as_deref(), Some("P/PM"));
    assert_eq!(time_str(ctx, 4, Some("h1t2tt3m")).as_deref(), Some("156"));
    assert_eq!(
        time_str(ctx, 8, Some("h:m:s tt")).as_deref(),
        Some("13:56:13 PM")
    );
    assert_eq!(time_str(ctx, 8, Some("h:m:s")).as_deref(), Some("13:56:13"));
    set_time(ctx, [0x0202, 0x0202, 0x0202, 0x0202, 14, 5, 3, 22]);
    assert_eq!(
        time_str(ctx, 0, Some("h hh H HH m mm s ss t tt")).as_deref(),
        Some("2 02 14 14 5 05 3 03 P PM")
    );
    ctx.memory.write::<u16>(TIME + 8, 0);
    assert_eq!(
        time_str(ctx, 0, Some("h/H/hh/HH")).as_deref(),
        Some("12/0/12/00")
    );
    assert_eq!(
        time_str(ctx, 0, Some("h:m:s tt")).as_deref(),
        Some("12:5:3 AM")
    );
}

#[test]
fn get_date_format_a() {
    let mut ctx = context_of(0x10000);
    let ctx = &mut ctx;
    set_time(ctx, [0x0202; 8]);
    set_last_error(0);
    assert_eq!(date_str(ctx, 0, Some("ddd',' MMM dd yy")), None);
    assert_eq!(last_error(), 87);
    // 2002-05-04 (a Saturday; the given day of week, 3, is recomputed).
    set_time(ctx, [2002, 5, 3, 4, 0x0202, 0x0202, 0x0202, 0x0202]);
    assert_eq!(
        date_str(ctx, 0, Some("ddd',' MMM dd yy")).as_deref(),
        Some("Sat, May 04 02")
    );
    assert_eq!(date_str(ctx, NUO, Some("ddd',' MMM dd yy")), None);
    assert_eq!(last_error(), 1004);
    ctx.memory.write::<u16>(TIME + 8, 36); // an invalid hour doesn't matter
    assert_eq!(
        date_str(ctx, 0, Some("ddd',' MMM dd ''''yy")).as_deref(),
        Some("Sat, May 04 '02")
    );
    let f = fmt(ctx, Some("ddd',' MMM dd ''''yy"));
    assert_eq!(GetDateFormatA(ctx, LCID, 0, TIME, f, 0, 0), 16);
    let f = fmt(ctx, Some("ddd"));
    assert_eq!(GetDateFormatA(ctx, LCID, 0, TIME, f, BUF, 2), 0);
    assert_eq!(last_error(), 122);
    assert_eq!(date_str(ctx, NUO, None).as_deref(), Some("5/4/2002"));
    let long = date_str(ctx, NUO | 2, None).unwrap_or_default();
    assert!(
        long == "Saturday, May 04, 2002" || long == "Saturday, May 4, 2002",
        "{long}"
    );
    assert_eq!(date_str(ctx, NUO | 8, Some("ddd',' MMM dd ''''yy")), None);
    assert_eq!(last_error(), 1004);
    assert_eq!(date_str(ctx, 8 | 1 | 2, Some("m/d/y")), None);
    assert_eq!(last_error(), 1004);
}

/// Review fixes. The W form with too small a buffer: 0, ERROR_INSUFFICIENT_BUFFER, and the buffer
/// holds len - 1 units and a NUL (Wine get_time_format's lstrcpynW). An unreadable format: 0,
/// ERROR_NOACCESS (Windows faults reading it; see guest::bad_pointer).
#[test]
fn get_time_format_w_short_and_bad_format() {
    let mut ctx = context_of(0x10000);
    let ctx = &mut ctx;
    set_time(ctx, [0x0202, 0x0202, 0x0202, 0x0202, 8, 56, 13, 22]);
    for (i, c) in "HH:mm\0".encode_utf16().enumerate() {
        ctx.memory.write::<u16>(FMT + 2 * i as u32, c);
    }
    for i in 0..8 {
        ctx.memory.write::<u16>(BUF + 2 * i, 0xffff);
    }
    set_last_error(0);
    assert_eq!(GetTimeFormatW(ctx, LCID, 0, TIME, FMT, BUF, 3), 0);
    assert_eq!(last_error(), 122);
    let got: Vec<u16> = (0..4)
        .map(|i| ctx.memory.read::<u16>(BUF + 2 * i))
        .collect();
    assert_eq!(got, [u16::from(b'0'), u16::from(b'8'), 0, 0xffff]);

    set_last_error(0);
    assert_eq!(GetTimeFormatA(ctx, LCID, 0, TIME, 0xffff_fff0, BUF, 80), 0);
    assert_eq!(last_error(), 998);
}
