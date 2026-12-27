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
//! Time: time_t values, struct tm (in the thread's block, as msvcrt returns it), local time by
//! the C runtime's time zone (tz.rs), mktime, asctime/ctime's text, _strdate/_strtime, clock().
//!
//! Microsoft's msvcrt.dll 6.00 and msvcr71 7.10 (tools/wineprobe/msvcrt_time.native.txt,
//! .msvcr71.native.txt; issue 0774) differ from Wine's, and in those two runtimes Microsoft's
//! way is followed:
//! - a time out of range (negative, or past the last) gives NULL or -1 without setting errno;
//!   gmtime takes no negative time (Wine's msvcr70+ go back to -43200);
//! - mktime adds _timezone, and _dstbias when tm_isdst > 0 or (< 0) the given local time is in
//!   daylight time, then fills *tm with localtime of the result: a time below 0 or past the
//!   range is -1 with *tm untouched (Wine's checks the year first, sets EINVAL, and fills *tm
//!   from its own normalization);
//! - the daylight rules are always 1987-2006's (tz.rs).
//! msvcrt.dll 6.00 has no 64-bit functions; msvcrt.dll's (_gmtime64, _localtime64, _mktime64)
//! follow msvcr71's, the Microsoft code we have for them. The functions only Wine's msvcrt.dll
//! and msvcr80+ have (the _s forms, _mkgmtime) are Wine's.

use runtime::Context;

use super::{
    EINVAL, ERANGE, Tls,
    ms::{ms_crt, ms_crt_for},
    set_errno, tls, tz,
};

/// _MAX__TIME64_T: 3001-01-01 07:59:59 UTC (Wine's msvcrt.h).
// provenance: wine-data dlls/msvcrt/msvcrt.h _MAX__TIME64_T
const MAX_TIME64: i64 = 0x7_9340_6FFF;

fn now() -> (i64, i64) {
    let (ms, tz_minutes) = host::wall_clock();
    ((ms / 1000.0).floor() as i64, tz_minutes as i64 * 60)
}

// provenance: other-LicenseRef-PublicDomain Howard Hinnant, "chrono-Compatible Low-Level Date Algorithms" (howardhinnant.github.io/date_algorithms.html: "Consider these donated to the public domain.") civil_from_days (LicenseRef-PublicDomain)
/// Days since 1970-01-01 -> (year, month 1-12, day 1-31) (Howard Hinnant's civil_from_days).
pub(super) fn civil(days: i64) -> (i64, u32, u32) {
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

// provenance: other-LicenseRef-PublicDomain Howard Hinnant, "chrono-Compatible Low-Level Date Algorithms" (howardhinnant.github.io/date_algorithms.html: "Consider these donated to the public domain.") days_from_civil (LicenseRef-PublicDomain)
/// Days from 1970-01-01 to `year`-`month`-`day` (month 1-12; any day, counted on; Howard
/// Hinnant's days_from_civil).
pub(super) fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    // Wrapping operations: the callers' years are i32 values plus a carry, far inside i64.
    let y = if month <= 2 {
        year.wrapping_sub(1)
    } else {
        year
    };
    let era = y.div_euclid(400);
    let yoe = y.wrapping_sub(era.wrapping_mul(400));
    let mp = month.wrapping_add(9).rem_euclid(12);
    let doy = mp
        .wrapping_mul(153)
        .wrapping_add(2)
        .wrapping_div(5)
        .wrapping_add(day)
        .wrapping_sub(1);
    let doe = yoe
        .wrapping_mul(365)
        .wrapping_add(yoe.wrapping_div(4))
        .wrapping_sub(yoe.wrapping_div(100))
        .wrapping_add(doy);
    era.wrapping_mul(146_097)
        .wrapping_add(doe)
        .wrapping_sub(719_468)
}

fn is_leap(y: i64) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

/// struct tm's nine ints: sec, min, hour, mday, mon, year, wday, yday, isdst.
type Tm = [i32; 9];

/// The broken-down form of `t` (seconds since 1970 in whatever zone `t` is counted in).
fn fields(t: i64, isdst: bool) -> Tm {
    let (days, secs) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    let (y, m, d) = civil(days);
    let yday = days.wrapping_sub(days_from_civil(y, 1, 1));
    [
        secs.rem_euclid(60) as i32,
        secs.wrapping_div(60).rem_euclid(60) as i32,
        secs.wrapping_div(3600) as i32,
        d as i32,
        (m as i32).wrapping_sub(1),
        y.wrapping_sub(1900) as i32,
        days.wrapping_add(4).rem_euclid(7) as i32,
        yday as i32,
        i32::from(isdst),
    ]
}

fn write_tm(ctx: &mut Context, at: u32, tm: &Tm) {
    for (i, &v) in tm.iter().enumerate() {
        ctx.memory
            .write::<i32>(at.wrapping_add((i as u32).wrapping_mul(4)), v);
    }
}

fn read_tm(ctx: &Context, at: u32) -> Tm {
    let mut tm = [0; 9];
    for (i, v) in tm.iter_mut().enumerate() {
        *v = ctx
            .memory
            .read::<i32>(at.wrapping_add((i as u32).wrapping_mul(4)));
    }
    tm
}

/// The thread's struct tm holding `tm`.
fn thread_tm(ctx: &mut Context, tm: &Tm) -> u32 {
    let at = tls(ctx).wrapping_add(Tls::TM);
    write_tm(ctx, at, tm);
    at
}

/// errno for a time out of range: EINVAL in Wine's runtimes, untouched in Microsoft's
/// msvcrt.dll and msvcr71.
fn out_of_range(ctx: &mut Context) {
    if !ms_crt_for(ctx) {
        set_errno(ctx, EINVAL);
    }
}

/// A NULL time pointer where Microsoft's runtimes fault: Wine's answer, noted.
fn null_time(what: &'static str) {
    if ms_crt() {
        log::warn!(
            "msvcrt {what}: NULL argument; Microsoft's msvcrt.dll and msvcr71 fault here, Wine's answer is given"
        );
        crate::faked::faked!(
            kind: "differs",
            "msvcrt",
            "time function given NULL: Wine's answer (Microsoft's msvcrt.dll and msvcr71 fault)"
        );
    }
}

/// gmtime's range of times.
// provenance: wine-informed dlls/msvcrt/time.c MIN_GMTIME64_TIME MAX_GMTIME64_TIME
// Wine: dlls/msvcrt/time.c: msvcr70-120 -43200.._MAX__TIME64_T + 46800 (msvcrt.dll, which a
// 64-bit program gets, 0.._MAX__TIME64_T). Microsoft's 32-bit msvcrt.dll and msvcr71 take no
// negative time, and msvcr71's _gmtime64 goes to _MAX__TIME64_T + 46800 (tools/wineprobe/msvcrt_time; msvcrt.dll 6.00 has no
// 64-bit functions, so msvcr71's answer stands for msvcrt.dll's too).
fn gmtime_range(ctx: &Context) -> std::ops::RangeInclusive<i64> {
    if ms_crt_for(ctx) {
        0..=MAX_TIME64 + 46_800
    } else {
        // (The same as the _s forms'.)
        gmtime_s_range()
    }
}

/// The _s forms' range (Wine's functions only: msvcrt.dll and msvcr80+): Wine's,
/// 0.._MAX__TIME64_T in msvcrt.dll, -43200.._MAX__TIME64_T + 46800 later.
// provenance: wine-informed dlls/msvcrt/time.c MIN_GMTIME64_TIME MAX_GMTIME64_TIME
fn gmtime_s_range() -> std::ops::RangeInclusive<i64> {
    if super::version::msvcr_ver() == 0 {
        0..=MAX_TIME64
    } else {
        -43_200..=MAX_TIME64 + 46_800
    }
}

/// localtime's range: Wine's 0.._MAX__TIME64_T; Microsoft's takes the times its _gmtime64 does
/// (msvcr71's _localtime64(_MAX__TIME64_T + 1) is a time, tools/wineprobe/msvcrt_time).
// provenance: wine-informed dlls/msvcrt/time.c _localtime64_s
fn localtime_range(ctx: &Context) -> std::ops::RangeInclusive<i64> {
    if ms_crt_for(ctx) {
        0..=MAX_TIME64 + 46_800
    } else {
        0..=MAX_TIME64
    }
}

/// The local time of `t` (seconds since 1970, UTC) by the runtime's time zone: standard time
/// (UTC - _timezone), moved by -_dstbias when that falls in daylight time.
// provenance: wine-informed dlls/msvcrt/time.c _localtime64_s
// Wine: dlls/msvcrt/time.c _localtime64_s (_tzset_init; secs - _timezone; is_dst: then
// - _dstbias and tm_isdst 1).
pub(super) fn local_tm(ctx: &mut Context, t: i64) -> Tm {
    let zone = tz::zone(ctx);
    let std = t.saturating_sub(i64::from(zone.timezone));
    let dst = tz::in_dst(zone, std, ms_crt_for(ctx));
    fields(
        if dst {
            std.saturating_sub(i64::from(zone.dstbias))
        } else {
            std
        },
        dst,
    )
}

/// Wine's gmtime/localtime fail through their _s forms into the thread's tm, which is then all
/// -1 (Microsoft's leave it alone).
// Wine: dlls/msvcrt/time.c _gmtime64 / _localtime64 (the _s form on data->time_buffer).
fn invalid_thread_tm(ctx: &mut Context) {
    if !ms_crt_for(ctx) {
        thread_tm(ctx, &INVALID_TM);
    }
}

/// struct tm of all -1, as the _s functions leave it on an error.
// provenance: wine-informed dlls/msvcrt/time.c write_invalid_msvcrt_tm
const INVALID_TM: Tm = [-1; 9];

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

/// time: _time32 in a 32-bit program, _time64 in a 64-bit one (issue 0917: x64 programs' time_t
/// is 64 bits).
// Wine: dlls/msvcrt/msvcrt.spec time (-arch=win32 _time32, -arch=win64 _time64)
#[win32_derive::dllexport(cdecl)]
pub fn time(ctx: &mut Context, out: u32) -> i64 {
    if ctx.cpu.long_mode() {
        _time64(ctx, out)
    } else {
        i64::from(_time32(ctx, out))
    }
}

/// gmtime of a 64-bit time: the thread's struct tm, or NULL out of range.
// provenance: wine-informed dlls/msvcrt/time.c _gmtime64 _gmtime64_s
// Wine: dlls/msvcrt/time.c _gmtime64 (_gmtime64_s into the thread's buffer: NULL secs or out of
// range is EINVAL and NULL).
#[win32_derive::dllexport(cdecl)]
pub fn _gmtime64(ctx: &mut Context, t: u32) -> u32 {
    if t == 0 {
        null_time("_gmtime64");
        set_errno(ctx, EINVAL);
        return 0;
    }
    gmtime_of(ctx, ctx.memory.read::<i64>(t))
}

fn gmtime_of(ctx: &mut Context, t: i64) -> u32 {
    if !gmtime_range(ctx).contains(&t) {
        out_of_range(ctx);
        invalid_thread_tm(ctx);
        return 0;
    }
    thread_tm(ctx, &fields(t, false))
}

/// gmtime / _gmtime32: of a 32-bit time (NULL: NULL).
// provenance: wine-informed dlls/msvcrt/time.c _gmtime32
// Wine: dlls/msvcrt/time.c _gmtime32 (NULL secs: NULL without errno; else _gmtime64).
#[win32_derive::dllexport(cdecl)]
pub fn _gmtime32(ctx: &mut Context, t: u32) -> u32 {
    if t == 0 {
        null_time("_gmtime32");
        return 0;
    }
    gmtime_of(ctx, i64::from(ctx.memory.read::<i32>(t)))
}

// Wine: dlls/msvcrt/msvcrt.spec gmtime (-arch=win32 _gmtime32, -arch=win64 _gmtime64)
#[win32_derive::dllexport(cdecl)]
pub fn gmtime(ctx: &mut Context, t: u32) -> u32 {
    if ctx.cpu.long_mode() {
        _gmtime64(ctx, t)
    } else {
        _gmtime32(ctx, t)
    }
}

/// _gmtime64_s / _gmtime32_s: gmtime into *res; EINVAL for NULL or out of range, *res all -1.
// provenance: wine-informed dlls/msvcrt/time.c _gmtime64_s _gmtime32_s
// Wine: dlls/msvcrt/time.c _gmtime64_s.
#[win32_derive::dllexport(cdecl)]
pub fn _gmtime64_s(ctx: &mut Context, res: u32, t: u32) -> i32 {
    let t = (t != 0).then(|| ctx.memory.read::<i64>(t));
    gmtime_s(ctx, res, t)
}

// Wine: dlls/msvcrt/time.c _gmtime32_s
#[win32_derive::dllexport(cdecl)]
pub fn _gmtime32_s(ctx: &mut Context, res: u32, t: u32) -> i32 {
    let t = (t != 0).then(|| i64::from(ctx.memory.read::<i32>(t)));
    gmtime_s(ctx, res, t)
}

fn gmtime_s(ctx: &mut Context, res: u32, t: Option<i64>) -> i32 {
    match t.filter(|t| res != 0 && gmtime_s_range().contains(t)) {
        Some(t) => {
            write_tm(ctx, res, &fields(t, false));
            0
        }
        None => {
            if res != 0 {
                write_tm(ctx, res, &INVALID_TM);
            }
            set_errno(ctx, EINVAL);
            EINVAL
        }
    }
}

/// localtime of a 64-bit time: the thread's struct tm, or NULL out of range.
// provenance: wine-informed dlls/msvcrt/time.c _localtime64 _localtime64_s
// Wine: dlls/msvcrt/time.c _localtime64 (_localtime64_s: NULL, negative or past _MAX__TIME64_T is
// EINVAL).
#[win32_derive::dllexport(cdecl)]
pub fn _localtime64(ctx: &mut Context, t: u32) -> u32 {
    if t == 0 {
        null_time("_localtime64");
        set_errno(ctx, EINVAL);
        return 0;
    }
    localtime_of(ctx, ctx.memory.read::<i64>(t))
}

fn localtime_of(ctx: &mut Context, t: i64) -> u32 {
    if !localtime_range(ctx).contains(&t) {
        out_of_range(ctx);
        invalid_thread_tm(ctx);
        return 0;
    }
    let tm = local_tm(ctx, t);
    thread_tm(ctx, &tm)
}

/// localtime / _localtime32: of a 32-bit time (NULL: NULL).
// provenance: wine-informed dlls/msvcrt/time.c _localtime32
// Wine: dlls/msvcrt/time.c _localtime32 (NULL secs: NULL without errno; else _localtime64).
#[win32_derive::dllexport(cdecl)]
pub fn _localtime32(ctx: &mut Context, t: u32) -> u32 {
    if t == 0 {
        null_time("_localtime32");
        return 0;
    }
    localtime_of(ctx, i64::from(ctx.memory.read::<i32>(t)))
}

// Wine: dlls/msvcrt/msvcrt.spec localtime (-arch=win32 _localtime32, -arch=win64 _localtime64)
#[win32_derive::dllexport(cdecl)]
pub fn localtime(ctx: &mut Context, t: u32) -> u32 {
    if ctx.cpu.long_mode() {
        _localtime64(ctx, t)
    } else {
        _localtime32(ctx, t)
    }
}

/// _localtime64_s / _localtime32_s: localtime into *res; EINVAL for NULL or out of range, *res
/// all -1.
// provenance: wine-informed dlls/msvcrt/time.c _localtime64_s _localtime32_s
// Wine: dlls/msvcrt/time.c _localtime64_s, _localtime32_s.
#[win32_derive::dllexport(cdecl)]
pub fn _localtime64_s(ctx: &mut Context, res: u32, t: u32) -> i32 {
    let t = (t != 0).then(|| ctx.memory.read::<i64>(t));
    localtime_s(ctx, res, t)
}

// Wine: dlls/msvcrt/time.c _localtime32_s
#[win32_derive::dllexport(cdecl)]
pub fn _localtime32_s(ctx: &mut Context, res: u32, t: u32) -> i32 {
    let t = (t != 0).then(|| i64::from(ctx.memory.read::<i32>(t)));
    localtime_s(ctx, res, t)
}

fn localtime_s(ctx: &mut Context, res: u32, t: Option<i64>) -> i32 {
    match t.filter(|t| res != 0 && (0..=MAX_TIME64).contains(t)) {
        Some(t) => {
            let tm = local_tm(ctx, t);
            write_tm(ctx, res, &tm);
            0
        }
        None => {
            if res != 0 {
                write_tm(ctx, res, &INVALID_TM);
            }
            set_errno(ctx, EINVAL);
            EINVAL
        }
    }
}

/// Local seconds since 1970 of `tm`'s fields, counted on (month 13 is next January, second
/// -1 the minute before...), and the year after the months are carried.
fn tm_seconds(tm: &Tm) -> (i64, i64) {
    let [sec, min, hour, mday, mon, year, ..] = tm.map(i64::from);
    // i32 fields in i64: wrapping never wraps.
    let year = year.wrapping_add(mon.div_euclid(12));
    let mon = mon.rem_euclid(12);
    let days = days_from_civil(year.wrapping_add(1900), mon.wrapping_add(1), 1)
        .wrapping_add(mday)
        .wrapping_sub(1);
    (day_seconds(days, hour, min, sec), year)
}

/// days * 86400 + hour * 3600 + min * 60 + sec (i32-sized fields: no wrap in i64).
fn day_seconds(days: i64, hour: i64, min: i64, sec: i64) -> i64 {
    days.wrapping_mul(86_400)
        .wrapping_add(hour.wrapping_mul(3600))
        .wrapping_add(min.wrapping_mul(60))
        .wrapping_add(sec)
}

/// mktime in Microsoft's msvcrt.dll and msvcr71: see the module comment. `wide` is _mktime64's
/// range (local years to 3000), else mktime's 32-bit one.
// provenance: clean Microsoft msvcrt.dll 6.00 / msvcr71.dll 7.10 mktime _mktime64 (observed, tools/wineprobe/msvcrt_time)
fn mktime_ms(ctx: &mut Context, at: u32, wide: bool) -> i64 {
    let tm = read_tm(ctx, at);
    let (local, year) = tm_seconds(&tm);
    let zone = tz::zone(ctx);
    let mut t = local.saturating_add(i64::from(zone.timezone));
    let isdst = tm[8];
    if isdst > 0 || (isdst < 0 && tz::in_dst(zone, local, true)) {
        t = t.saturating_add(i64::from(zone.dstbias));
    }
    let in_range = if wide {
        year <= 1100
    } else {
        t <= i64::from(i32::MAX)
    };
    if t < 0 || !in_range || !localtime_range(ctx).contains(&t) {
        return -1;
    }
    let out = local_tm(ctx, t);
    write_tm(ctx, at, &out);
    t
}

/// mktime / _mkgmtime in Wine's runtimes: the year (after carrying the months) must be 1970 to
/// 3000; *tm gets the normalized local time; a result before 1970 is -1 (both EINVAL).
// provenance: wine-informed dlls/msvcrt/time.c mktime_helper
// Wine: dlls/msvcrt/time.c mktime_helper (tm_mon reduced mod 12 into the year first; the fields
// counted on through a FILETIME; local: is_dst of that time decides with tm_isdst whether to add
// _dstbias, and a time that adding it moves out of daylight time is standard; then + _timezone).
fn mktime_wine(ctx: &mut Context, at: u32, local: bool) -> i64 {
    let mut tm = read_tm(ctx, at);
    // C's / and %: toward zero.
    let mut year = i64::from(tm[5]).wrapping_add(i64::from(tm[4].wrapping_div(12)));
    tm[4] = tm[4].wrapping_rem(12);
    if tm[4] < 0 {
        tm[4] = tm[4].wrapping_add(12);
        year = year.wrapping_sub(1);
    }
    ctx.memory.write::<i32>(at.wrapping_add(16), tm[4]);
    if !(70..=1100).contains(&year) {
        set_errno(ctx, EINVAL);
        return -1;
    }
    let [sec, min, hour, mday, mon, ..] = tm.map(i64::from);
    let days = days_from_civil(year.wrapping_add(1900), mon.wrapping_add(1), 1)
        .wrapping_add(mday)
        .wrapping_sub(1);
    let wall = day_seconds(days, hour, min, sec);
    let mut t = wall;
    let mut shown = wall;
    let mut dst = false;
    if local {
        let zone = tz::zone(ctx);
        let bias = i64::from(zone.dstbias);
        dst = tz::in_dst(zone, wall, ms_crt_for(ctx));
        let isdst = tm[8];
        if (isdst <= -1 && dst) || isdst >= 1 {
            t = wall.wrapping_add(bias);
            if tz::in_dst(zone, t, ms_crt_for(ctx)) {
                dst = true;
            } else {
                shown = t;
                dst = false;
            }
        } else if isdst == 0 && dst {
            shown = wall.wrapping_sub(bias);
        }
        t = t.wrapping_add(i64::from(zone.timezone));
    }
    write_tm(ctx, at, &fields(shown, dst));
    if t < 0 {
        set_errno(ctx, EINVAL);
        return -1;
    }
    t
}

/// _mktime64: *tm (local time) as a time_t, *tm normalized.
// provenance: wine-informed dlls/msvcrt/time.c _mktime64
// Wine: dlls/msvcrt/time.c _mktime64; Microsoft's msvcr71 differs (mktime_ms).
#[win32_derive::dllexport(cdecl)]
pub fn _mktime64(ctx: &mut Context, tm: u32) -> i64 {
    if tm == 0 {
        null_time("_mktime64");
        return -1;
    }
    if ms_crt_for(ctx) {
        mktime_ms(ctx, tm, true)
    } else {
        mktime_wine(ctx, tm, true)
    }
}

/// _mktime32 / mktime: _mktime64, -1 past 2038.
// provenance: wine-informed dlls/msvcrt/time.c _mktime32
// Wine: dlls/msvcrt/time.c _mktime32 (a result past 32 bits is -1, *tm normalized all the same).
#[win32_derive::dllexport(cdecl)]
pub fn _mktime32(ctx: &mut Context, tm: u32) -> i32 {
    if tm == 0 {
        null_time("mktime");
        return -1;
    }
    let t = if ms_crt_for(ctx) {
        mktime_ms(ctx, tm, false)
    } else {
        mktime_wine(ctx, tm, true)
    };
    i32::try_from(t).unwrap_or(-1)
}

// Wine: dlls/msvcrt/msvcrt.spec mktime (-arch=win32 _mktime32, -arch=win64 _mktime64)
#[win32_derive::dllexport(cdecl)]
pub fn mktime(ctx: &mut Context, tm: u32) -> i64 {
    if ctx.cpu.long_mode() {
        _mktime64(ctx, tm)
    } else {
        i64::from(_mktime32(ctx, tm))
    }
}

/// _mkgmtime64 / _mkgmtime32 / _mkgmtime: *tm as UTC (tm_isdst ignored), *tm normalized.
// provenance: wine-informed dlls/msvcrt/time.c _mkgmtime64 _mkgmtime32
// Wine: dlls/msvcrt/time.c _mkgmtime64 (mktime_helper without the zone), _mkgmtime32 (past 32
// bits: -1). msvcrt.dll and msvcr80+ only.
#[win32_derive::dllexport(cdecl)]
pub fn _mkgmtime64(ctx: &mut Context, tm: u32) -> i64 {
    if tm == 0 {
        return -1;
    }
    mktime_wine(ctx, tm, false)
}

// Wine: dlls/msvcrt/time.c _mkgmtime32
#[win32_derive::dllexport(cdecl)]
pub fn _mkgmtime32(ctx: &mut Context, tm: u32) -> i32 {
    if tm == 0 {
        return -1;
    }
    i32::try_from(mktime_wine(ctx, tm, false)).unwrap_or(-1)
}

// Wine: dlls/msvcrt/msvcrt.spec _mkgmtime (-arch=win32 _mkgmtime32, -arch=win64 _mkgmtime64)
#[win32_derive::dllexport(cdecl)]
pub fn _mkgmtime(ctx: &mut Context, tm: u32) -> i64 {
    if ctx.cpu.long_mode() {
        _mkgmtime64(ctx, tm)
    } else {
        i64::from(_mkgmtime32(ctx, tm))
    }
}

// provenance: wine-port dlls/msvcrt/time.c asctime_buf (lines 1610-1638) (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/time.c asctime, asctime_buf
/// "Thu Jan 01 00:00:00 1970\n" in the thread's buffer.
#[win32_derive::dllexport(cdecl)]
pub fn asctime(ctx: &mut Context, tm: u32) -> u32 {
    let tm = read_tm(ctx, tm);
    let Some(text) = asctime_text(&tm) else {
        set_errno(ctx, EINVAL);
        return 0;
    };
    let buf = tls(ctx) + Tls::ASCTIME;
    ctx.memory[buf..][..text.len()].copy_from_slice(text.as_bytes());
    ctx.memory.write::<u8>(buf + text.len() as u32, 0);
    buf
}

/// asctime's 25 characters for `f`, or None for a field out of range.
// provenance: wine-port dlls/msvcrt/time.c asctime_buf (lines 1610-1638) (LGPL-2.1-or-later)
fn asctime_text(f: &Tm) -> Option<String> {
    let (sec, min, hour, mday, mon, year, wday) = (f[0], f[1], f[2], f[3], f[4], f[5], f[6]);
    let mlen = [
        31,
        28i32.wrapping_add(i32::from(is_leap(i64::from(year).wrapping_add(1900)))),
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
        || mlen.get(mon as usize).is_none_or(|&n| mday > n)
    {
        return None;
    }
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let text = format!(
        "{} {} {:02} {:02}:{:02}:{:02} {}{:03}\n",
        DAYS.get(wday as usize)?,
        MONTHS.get(mon as usize)?,
        mday,
        hour,
        min,
        sec,
        char::from(b'1'.wrapping_add(year.wrapping_add(900).wrapping_div(1000) as u8)),
        year.wrapping_add(900).wrapping_rem(1000)
    );
    Some(text)
}

#[win32_derive::dllexport(cdecl)]
pub fn _ctime64(ctx: &mut Context, t: u32) -> u32 {
    let tm = _localtime64(ctx, t);
    if tm == 0 { 0 } else { asctime(ctx, tm) }
}

// Wine: dlls/msvcrt/time.c _ctime32
#[win32_derive::dllexport(cdecl)]
pub fn _ctime32(ctx: &mut Context, t: u32) -> u32 {
    let tm = _localtime32(ctx, t);
    if tm == 0 { 0 } else { asctime(ctx, tm) }
}

// Wine: dlls/msvcrt/msvcrt.spec ctime (-arch=win32 _ctime32, -arch=win64 _ctime64; _wctime
// follows it: -arch=win64 _wctime64)
#[win32_derive::dllexport(cdecl)]
pub fn ctime(ctx: &mut Context, t: u32) -> u32 {
    if ctx.cpu.long_mode() {
        _ctime64(ctx, t)
    } else {
        _ctime32(ctx, t)
    }
}

/// _ctime64_s / _ctime32_s: ctime's 26 characters into `out` (`len` >= 26).
// provenance: wine-informed dlls/msvcrt/time.c _ctime64_s _ctime32_s asctime_s
// Wine: dlls/msvcrt/time.c _ctime64_s (NULL out or len < 26: EINVAL, out untouched; else
// out[0] = 0; NULL time or a negative one: EINVAL; then _localtime64_s and asctime_s).
#[win32_derive::dllexport(cdecl)]
pub fn _ctime64_s(ctx: &mut Context, out: u32, len: u32, t: u32) -> i32 {
    let t = (t != 0).then(|| ctx.memory.read::<i64>(t));
    ctime_s(ctx, out, len, t)
}

// Wine: dlls/msvcrt/time.c _ctime32_s
#[win32_derive::dllexport(cdecl)]
pub fn _ctime32_s(ctx: &mut Context, out: u32, len: u32, t: u32) -> i32 {
    let t = (t != 0).then(|| i64::from(ctx.memory.read::<i32>(t)));
    ctime_s(ctx, out, len, t)
}

fn ctime_s(ctx: &mut Context, out: u32, len: u32, t: Option<i64>) -> i32 {
    if out == 0 || len < 26 {
        set_errno(ctx, EINVAL);
        return EINVAL;
    }
    ctx.memory.write::<u8>(out, 0);
    let Some(t) = t.filter(|&t| t >= 0) else {
        set_errno(ctx, EINVAL);
        return EINVAL;
    };
    // A tm and text of its own: the thread's gmtime/localtime/asctime buffers stay as they were
    // (Wine's _ctime64_s formats into locals and the caller's buffer only).
    if !(0..=MAX_TIME64).contains(&t) {
        set_errno(ctx, EINVAL);
        return EINVAL;
    }
    let tm = local_tm(ctx, t);
    let Some(text) = asctime_text(&tm) else {
        set_errno(ctx, EINVAL);
        return EINVAL;
    };
    let mut bytes = text.into_bytes();
    bytes.push(0);
    if !crate::guest::write_bytes(&mut ctx.memory, out, &bytes) {
        crate::guest::bad_pointer("_ctime64_s", out);
        return EINVAL;
    }
    0
}

/// The local date or time as "MM/DD/YY" or "HH:MM:SS" (by the system's clock and offset, as
/// GetLocalTime gives them; not the C runtime's TZ).
fn clock_text(date: bool) -> [u8; 8] {
    let (t, offset) = now();
    text_of(t.saturating_add(offset), date)
}

/// "mm/dd/yy" or "hh:mm:ss" with its NUL for `t`, seconds since 1970 already shifted for local
/// time: two digits each, the year's last two.
pub(super) fn date_time_text(t: i64, date: bool) -> Vec<u8> {
    let mut v = text_of(t, date).to_vec();
    v.push(0);
    v
}

fn text_of(t: i64, date: bool) -> [u8; 8] {
    let [sec, min, hour, mday, mon, year, ..] = fields(t, false);
    let two = |v: i32| {
        [
            b'0'.wrapping_add(v.wrapping_div(10).rem_euclid(10) as u8),
            b'0'.wrapping_add(v.rem_euclid(10) as u8),
        ]
    };
    let (a, b, c, sep) = if date {
        (
            two(mon.wrapping_add(1)),
            two(mday),
            two(year.rem_euclid(100)),
            b'/',
        )
    } else {
        (two(hour), two(min), two(sec), b':')
    };
    [a[0], a[1], sep, b[0], b[1], sep, c[0], c[1]]
}

/// The text and its NUL into `at` (bytes, or UTF-16 units when `wide`); a buffer outside guest
/// memory is reported, not a fault here.
fn put_clock_text(ctx: &mut Context, at: u32, date: bool, wide: bool) {
    let text = clock_text(date);
    let units = text.iter().chain(std::iter::once(&0));
    let bytes: Vec<u8> = if wide {
        units.flat_map(|&b| u16::from(b).to_le_bytes()).collect()
    } else {
        units.copied().collect()
    };
    if !crate::guest::write_bytes(&mut ctx.memory, at, &bytes) {
        let what = match (date, wide) {
            (true, false) => "_strdate",
            (false, false) => "_strtime",
            (true, true) => "_wstrdate",
            (false, true) => "_wstrtime",
        };
        crate::guest::bad_pointer(what, at);
    }
}

/// _strdate / _strtime (and the wide forms): "MM/DD/YY" / "HH:MM:SS" into the buffer, which
/// they return.
// provenance: wine-informed dlls/msvcrt/time.c _strdate _strtime _wstrdate _wstrtime
// Wine: dlls/msvcrt/time.c _strdate (GetLocalTime's month, day, two-digit year), _strtime,
// _wstrdate (GetDateFormatW "MM'/'dd'/'yy"), _wstrtime ("HH':'mm':'ss").
// Microsoft's d3dx9_27 imports _strdate and _strtime.
#[win32_derive::dllexport(cdecl)]
pub fn _strdate(ctx: &mut Context, buf: u32) -> u32 {
    put_clock_text(ctx, buf, true, false);
    buf
}

// Wine: dlls/msvcrt/time.c _strtime
#[win32_derive::dllexport(cdecl)]
pub fn _strtime(ctx: &mut Context, buf: u32) -> u32 {
    put_clock_text(ctx, buf, false, false);
    buf
}

// Wine: dlls/msvcrt/time.c _wstrdate
#[win32_derive::dllexport(cdecl)]
pub fn _wstrdate(ctx: &mut Context, buf: u32) -> u32 {
    put_clock_text(ctx, buf, true, true);
    buf
}

// Wine: dlls/msvcrt/time.c _wstrtime
#[win32_derive::dllexport(cdecl)]
pub fn _wstrtime(ctx: &mut Context, buf: u32) -> u32 {
    put_clock_text(ctx, buf, false, true);
    buf
}

/// _strdate_s / _strtime_s (and the wide forms): NULL is EINVAL, fewer than 9 characters
/// ERANGE (both set errno); the buffer's first character is cleared first.
// provenance: wine-informed dlls/msvcrt/time.c _strdate_s _strtime_s _wstrdate_s _wstrtime_s
// Wine: dlls/msvcrt/time.c _strdate_s.
fn clock_text_s(ctx: &mut Context, buf: u32, size: u32, date: bool, wide: bool) -> i32 {
    if buf != 0 && size != 0 {
        if wide {
            ctx.memory.write::<u16>(buf, 0);
        } else {
            ctx.memory.write::<u8>(buf, 0);
        }
    }
    if buf == 0 {
        set_errno(ctx, EINVAL);
        return EINVAL;
    }
    if size < 9 {
        set_errno(ctx, ERANGE);
        return ERANGE;
    }
    put_clock_text(ctx, buf, date, wide);
    0
}

// Wine: dlls/msvcrt/time.c _strdate_s
#[win32_derive::dllexport(cdecl)]
pub fn _strdate_s(ctx: &mut Context, buf: u32, size: u32) -> i32 {
    clock_text_s(ctx, buf, size, true, false)
}

// Wine: dlls/msvcrt/time.c _strtime_s
#[win32_derive::dllexport(cdecl)]
pub fn _strtime_s(ctx: &mut Context, buf: u32, size: u32) -> i32 {
    clock_text_s(ctx, buf, size, false, false)
}

// Wine: dlls/msvcrt/time.c _wstrdate_s
#[win32_derive::dllexport(cdecl)]
pub fn _wstrdate_s(ctx: &mut Context, buf: u32, size: u32) -> i32 {
    clock_text_s(ctx, buf, size, true, true)
}

// Wine: dlls/msvcrt/time.c _wstrtime_s
#[win32_derive::dllexport(cdecl)]
pub fn _wstrtime_s(ctx: &mut Context, buf: u32, size: u32) -> i32 {
    clock_text_s(ctx, buf, size, false, true)
}

/// wcsftime: strftime of the format narrowed (C locale: characters above 0xff can't be), the
/// result widened into `out`, at most `max` characters, terminated only if it fits.
// provenance: clean Microsoft msvcrt.dll 6.00 / msvcr71.dll 7.10 wcsftime (observed, tools/wineprobe/msvcrt_time) + wine-informed dlls/msvcrt/time.c wcsftime_helper
// Wine: dlls/msvcrt/time.c wcsftime_helper (msvcr90 and before: _wcstombs_l of the format,
// strftime_impl into a max * 4 buffer, 0 there making it empty, then _mbstowcs_l(str, s, max)).
// Microsoft's msvcrt.dll and msvcr71: a format that won't narrow is EILSEQ and 0 with `out`
// untouched, and so is an empty result (strftime's 0); the buffer is max * 2.
#[win32_derive::dllexport(cdecl)]
pub fn wcsftime(ctx: &mut Context, out: u32, max: u32, format: u32, tm: u32) -> u32 {
    let ms = ms_crt_for(ctx);
    if format == 0 {
        null_time("wcsftime");
        set_errno(ctx, EINVAL);
        return 0;
    }
    let wfmt = ctx.memory.read_wstr(format).into_vec();
    let narrow: Vec<u8> = wfmt.iter().map_while(|&u| u8::try_from(u).ok()).collect();
    let cut = narrow.len() < wfmt.len();
    // A 64-bit program's msvcrt.dll formats what comes before such a character, with EILSEQ
    // (the recording in tests_crt_rules_x64.rs).
    if cut && !ctx.cpu.long_mode() {
        set_errno(ctx, if ms { super::EILSEQ } else { EINVAL });
        if !ms && out != 0 && max != 0 {
            ctx.memory.write::<u16>(out, 0);
        }
        return 0;
    };
    if max == 0 && ms {
        return 0;
    }
    // The runtimes' buffer is max * 2 (Microsoft's) or max * 4 (Wine's); no conversion makes
    // more than 64 characters, so a buffer of that much per format character is never the
    // limit, and a huge max asks for no more.
    let cap = u32::try_from(narrow.len())
        .unwrap_or(u32::MAX)
        .saturating_add(1)
        .saturating_mul(64);
    let size = max.saturating_mul(if ms { 2 } else { 4 }).min(cap).max(1);
    let Some(tmp) = crate::kernel32::lock()
        .process_heap
        .try_alloc(&mut ctx.memory, size)
    else {
        set_errno(ctx, super::ENOMEM);
        return 0;
    };
    let fmt = super::gstr(ctx, &narrow);
    let errno_before = super::errno_value(ctx);
    let n = super::strftime_ms::strftime_any(ctx, tmp, size, fmt, tm, 0);
    let fell_back = n == 0 && super::errno_value(ctx) != errno_before;
    if ms && n == 0 && fell_back && !super::ms::ms71() {
        // A format Microsoft's would read past ('%' at the end): msvcrt.dll 6.00 reads on and
        // msvcr71 doesn't, so msvcrt.dll keeps Wine's answer (0, EINVAL, the buffer emptied).
        if out != 0 && max != 0 {
            ctx.memory.write::<u16>(out, 0);
        }
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, fmt);
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, tmp);
        return 0;
    }
    if ms && n == 0 {
        // Microsoft's strftime sets no errno (issue 0735), and msvcr71's wcsftime(L"%") is 0
        // with errno and the buffer untouched (tools/wineprobe/msvcrt_time).
        super::set_errno(ctx, errno_before);
    }
    if cut {
        super::set_errno(ctx, super::EILSEQ);
    }
    let text = if n == 0 {
        Vec::new()
    } else {
        ctx.memory.read_cstr(tmp).to_vec()
    };
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, fmt);
    crate::kernel32::lock()
        .process_heap
        .free(&mut ctx.memory, tmp);
    if ms && n == 0 {
        return 0;
    }
    // mbstowcs(out, text, max): with no buffer, the length; else up to max characters, the
    // terminator included if it fits.
    let len = u32::try_from(text.len()).unwrap_or(u32::MAX);
    if out == 0 {
        return len;
    }
    for (i, &b) in text
        .iter()
        .chain(std::iter::once(&0))
        .take(max as usize)
        .enumerate()
    {
        ctx.memory
            .write::<u16>(out.wrapping_add((i as u32).wrapping_mul(2)), u16::from(b));
    }
    len.min(max)
}

/// Milliseconds since the process started.
// Wine: dlls/msvcrt/time.c clock (the time since init_time, which runs when msvcrt loads; issue
// 0918: not since clock's first call). Here the start is kernel32's init_state, the process's.
#[win32_derive::dllexport(cdecl)]
pub fn clock(_ctx: &mut Context) -> i32 {
    static START: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let now = host::host().time_ns();
    let start = crate::kernel32::start_ns().unwrap_or_else(|| *START.get_or_init(|| now));
    now.saturating_sub(start).wrapping_div(1_000_000) as i32
}

/// _wctime: ctime as UTF-16, in the thread's buffer (26 characters); through ctime, _wctime64 in a
/// 64-bit program (issue 0917).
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
