// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// civil, asctime follow Wine (found by the provenance review, issue 628 follow-up); the rest is
// this project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/msvcrt/time.c:
//   Copyright 1996,1998 Marcus Meissner
//   Copyright 1996 Jukka Iivonen
//   Copyright 1997,2000 Uwe Bonnes
//   Copyright 2000 Jon Griffiths
//   Copyright 2004 Hans Leidekker
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! Time: time_t values, struct tm (in the thread's block, as msvcrt returns it), asctime's
//! text, clock(). Local time is UTC shifted by the host's current offset (no DST rules).

use runtime::Context;

use super::{EINVAL, Tls, set_errno, tls};

/// msvcrt's limit: 3000-12-31 23:59:59 UTC.
const MAX_TIME64: i64 = 32_535_215_999;

fn now() -> (i64, i64) {
    let (ms, tz_minutes) = host::wall_clock();
    ((ms / 1000.0).floor() as i64, tz_minutes as i64 * 60)
}

// provenance: other-LicenseRef-PublicDomain Howard Hinnant, "chrono-Compatible Low-Level Date Algorithms" (howardhinnant.github.io/date_algorithms.html: "Consider these donated to the public domain.") civil_from_days (LicenseRef-PublicDomain)
/// Days since 1970-01-01 -> (year, month 1-12, day 1-31) (Howard Hinnant's civil_from_days).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + (m <= 2) as i64, m, d)
}

fn is_leap(y: i64) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

/// Fill the thread's struct tm with `t` (seconds since 1970, already shifted for local time).
fn to_tm(ctx: &mut Context, t: i64) -> u32 {
    if !(0..=MAX_TIME64).contains(&t) {
        set_errno(ctx, EINVAL);
        return 0;
    }
    let (days, secs) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    let (y, m, d) = civil(days);
    let before: [i64; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let yday = before[m as usize - 1] + d as i64 - 1 + (m > 2 && is_leap(y)) as i64;
    let fields = [
        secs % 60,
        secs / 60 % 60,
        secs / 3600,
        d as i64,
        m as i64 - 1,
        y - 1900,
        (days + 4).rem_euclid(7),
        yday,
        0,
    ];
    let tm = tls(ctx) + Tls::TM;
    for (i, v) in fields.into_iter().enumerate() {
        ctx.memory.write::<i32>(tm + 4 * i as u32, v as i32);
    }
    tm
}

fn local_offset() -> i64 {
    now().1
}

#[win32_derive::dllexport(cdecl)]
pub fn _time64(ctx: &mut Context, out: u32) -> i64 {
    let t = now().0;
    if out != 0 {
        ctx.memory.write::<i64>(out, t);
    }
    t
}

#[win32_derive::dllexport(cdecl)]
pub fn _time32(ctx: &mut Context, out: u32) -> i32 {
    let t = now().0 as i32;
    if out != 0 {
        ctx.memory.write::<i32>(out, t);
    }
    t
}

#[win32_derive::dllexport(cdecl)]
pub fn time(ctx: &mut Context, out: u32) -> i32 {
    _time32(ctx, out)
}

#[win32_derive::dllexport(cdecl)]
pub fn _gmtime64(ctx: &mut Context, t: u32) -> u32 {
    let t = ctx.memory.read::<i64>(t);
    to_tm(ctx, t)
}

#[win32_derive::dllexport(cdecl)]
pub fn _localtime64(ctx: &mut Context, t: u32) -> u32 {
    let t = ctx.memory.read::<i64>(t);
    if t < 0 {
        set_errno(ctx, EINVAL);
        return 0;
    }
    to_tm(ctx, t + local_offset())
}

/// gmtime and localtime of msvcrt.dll take a 32-bit time_t.
#[win32_derive::dllexport(cdecl)]
pub fn gmtime(ctx: &mut Context, t: u32) -> u32 {
    let t = ctx.memory.read::<i32>(t) as i64;
    to_tm(ctx, t)
}

#[win32_derive::dllexport(cdecl)]
pub fn localtime(ctx: &mut Context, t: u32) -> u32 {
    let t = ctx.memory.read::<i32>(t) as i64;
    if t < 0 {
        set_errno(ctx, EINVAL);
        return 0;
    }
    to_tm(ctx, t + local_offset())
}

// provenance: wine-port dlls/msvcrt/time.c asctime_buf (lines 1610-1638) (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/time.c asctime, asctime_buf
/// "Thu Jan 01 00:00:00 1970\n" in the thread's buffer.
#[win32_derive::dllexport(cdecl)]
pub fn asctime(ctx: &mut Context, tm: u32) -> u32 {
    let f: Vec<i32> = (0..9).map(|i| ctx.memory.read::<i32>(tm + 4 * i)).collect();
    let (sec, min, hour, mday, mon, year, wday) = (f[0], f[1], f[2], f[3], f[4], f[5], f[6]);
    let mlen = [
        31,
        28 + is_leap(1900 + year as i64) as i32,
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(0..60).contains(&sec)
        || !(0..60).contains(&min)
        || !(0..24).contains(&hour)
        || !(0..12).contains(&mon)
        || !(0..7).contains(&wday)
        || year < 0
        || mday < 0
        || mday > mlen[mon as usize]
    {
        set_errno(ctx, EINVAL);
        return 0;
    }
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let text = format!(
        "{} {} {:02} {:02}:{:02}:{:02} {}{:03}\n",
        DAYS[wday as usize],
        MONTHS[mon as usize],
        mday,
        hour,
        min,
        sec,
        (b'1' + ((year + 900) / 1000) as u8) as char,
        (year + 900) % 1000
    );
    let buf = tls(ctx) + Tls::ASCTIME;
    ctx.memory[buf..][..text.len()].copy_from_slice(text.as_bytes());
    ctx.memory.write::<u8>(buf + text.len() as u32, 0);
    buf
}

#[win32_derive::dllexport(cdecl)]
pub fn _ctime64(ctx: &mut Context, t: u32) -> u32 {
    let tm = _localtime64(ctx, t);
    if tm == 0 { 0 } else { asctime(ctx, tm) }
}

#[win32_derive::dllexport(cdecl)]
pub fn ctime(ctx: &mut Context, t: u32) -> u32 {
    let tm = localtime(ctx, t);
    if tm == 0 { 0 } else { asctime(ctx, tm) }
}

/// Milliseconds since the process started.
#[win32_derive::dllexport(cdecl)]
pub fn clock(_ctx: &mut Context) -> i32 {
    static START: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let now = host::host().time_ns();
    let start = *START.get_or_init(|| now);
    ((now - start) / 1_000_000) as i32
}

/// _wctime: ctime as UTF-16, in the thread's buffer (26 characters).
// Wine: dlls/msvcrt/time.c _wctime32 (_wasctime(_localtime32(time)): asctime's text widened
// into the thread's wasctime buffer; NULL when localtime fails).
#[win32_derive::dllexport(cdecl)]
pub fn _wctime(ctx: &mut Context, t: u32) -> u32 {
    let text = ctime(ctx, t);
    if text == 0 {
        return 0;
    }
    let bytes = ctx.memory.read_cstr(text).to_vec();
    let buf = tls(ctx).wrapping_add(Tls::WASCTIME);
    let n = bytes.len().min(25);
    for (i, &b) in bytes.iter().take(n).enumerate() {
        ctx.memory
            .write::<u16>(buf.wrapping_add((i as u32).wrapping_mul(2)), u16::from(b));
    }
    ctx.memory
        .write::<u16>(buf.wrapping_add((n as u32).wrapping_mul(2)), 0);
    buf
}

/// "mm/dd/yy" or "hh:mm:ss" (with its NUL) for `t`, seconds since 1970 already shifted for
/// local time: two digits each, the year's last two.
pub(super) fn date_time_text(t: i64, date: bool) -> Vec<u8> {
    let (days, secs) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    let text = if date {
        let (y, m, d) = civil(days);
        format!("{m:02}/{d:02}/{:02}\0", y.rem_euclid(100))
    } else {
        format!(
            "{:02}:{:02}:{:02}\0",
            secs.div_euclid(3600),
            secs.div_euclid(60).rem_euclid(60),
            secs.rem_euclid(60)
        )
    };
    text.into_bytes()
}

fn write_now(ctx: &mut Context, buf: u32, date: bool) -> u32 {
    let (t, offset) = now();
    let text = date_time_text(t.saturating_add(offset), date);
    if !crate::guest::write_bytes(&mut ctx.memory, buf, &text) {
        crate::guest::bad_pointer(if date { "_strdate" } else { "_strtime" }, buf);
    }
    buf
}

/// _strdate: today's local date as "mm/dd/yy" into a 9-byte buffer, which it returns.
// Wine: dlls/msvcrt/time.c _strdate (GetLocalTime's month, day and year % 100). Microsoft's
// d3dx9_27 imports it.
#[win32_derive::dllexport(cdecl)]
pub fn _strdate(ctx: &mut Context, date: u32) -> u32 {
    write_now(ctx, date, true)
}

/// _strtime: the local time as "hh:mm:ss" (24-hour) into a 9-byte buffer, which it returns.
// Wine: dlls/msvcrt/time.c _strtime (GetLocalTime's hour, minute and second).
#[win32_derive::dllexport(cdecl)]
pub fn _strtime(ctx: &mut Context, time: u32) -> u32 {
    write_now(ctx, time, false)
}
