//! The C runtime's time zone: the variables _daylight, _timezone, _dstbias and _tzname (in guest
//! memory, where a program may read or write them), _tzset, and the daylight saving rules local
//! time follows (issue 0774).
//!
//! The variables start as Pacific time (both Microsoft's runtimes and Wine's) until the first
//! _tzset, which localtime, mktime and strftime's %Z run once. With TZ set
//! ("tzn[+|-]hh[:mm[:ss]][dzn]") the zone comes from it, and daylight time follows the United
//! States' rules; without, from GetTimeZoneInformation (whose zone here has no daylight time).
//!
//! Microsoft's msvcrt.dll 6.00 and msvcr71 7.10 (tools/wineprobe/msvcrt_time.native.txt,
//! .msvcr71.native.txt) and Wine differ in three places, and each runtime follows its own:
//! - the names: Microsoft's take three characters of TZ, Wine's two;
//! - after "tzn[+|-]", Microsoft's skip only digits (so in "ABC 5DEF" the daylight name is " 5D"),
//!   Wine's strtol also leading blanks;
//! - the rules: Microsoft's always use 1987-2006's (first Sunday of April to the last of
//!   October), Wine's switch to 2007's (second Sunday of March to the first of November).
//!
//! Daylight time starts at 2:00 standard time and ends at 2:00 daylight time, i.e. 2:00 plus
//! _dstbias in standard time, in both.

use runtime::Context;

use super::{block, ms::ms_crt, read_ptr, state, write_ptr};

/// The zone's numbers, as the variables hold them.
#[derive(Clone, Copy, Debug)]
pub(super) struct Zone {
    /// Nonzero when the zone has daylight time (with TZ: the daylight name's first character).
    pub daylight: i32,
    /// Seconds west of UTC: UTC = local standard time + timezone.
    pub timezone: i32,
    /// Seconds added to standard time in daylight time (usually -3600).
    pub dstbias: i32,
}

/// Size of each _tzname buffer: programs (Mozilla, says Wine) write names into them.
const TZNAME_SIZE: u32 = 64;

/// The variables' guest addresses, made (with their initial values) at the first use.
// provenance: wine-informed dlls/msvcrt/time.c MSVCRT___daylight MSVCRT___timezone MSVCRT__dstbias MSVCRT__tzname
// Wine: dlls/msvcrt/time.c: _daylight 1, _timezone 28800, _dstbias -3600, _tzname "PST"/"PDT" in
// 64-byte buffers; Microsoft's msvcrt.dll 6.00 and msvcr71 start the same
// (tools/wineprobe/msvcrt_time "initial").
pub(super) fn daylight_var(ctx: &mut Context) -> u32 {
    block(ctx, "_daylight", 4, |ctx, a| ctx.memory.write::<i32>(a, 1))
}

pub(super) fn timezone_var(ctx: &mut Context) -> u32 {
    block(ctx, "_timezone", 4, |ctx, a| {
        ctx.memory.write::<i32>(a, 28800)
    })
}

pub(super) fn dstbias_var(ctx: &mut Context) -> u32 {
    block(ctx, "_dstbias", 4, |ctx, a| {
        ctx.memory.write::<i32>(a, -3600)
    })
}

/// _tzname: two pointers, to the standard and the daylight name's buffers.
pub(super) fn tzname_var(ctx: &mut Context) -> u32 {
    let ps = super::ptr_size(ctx);
    block(ctx, "_tzname", ps.wrapping_mul(2), |ctx, a| {
        let std = super::galloc(ctx, TZNAME_SIZE);
        let dst = super::galloc(ctx, TZNAME_SIZE);
        crate::guest::write_bytes(&mut ctx.memory, std, b"PST\0");
        crate::guest::write_bytes(&mut ctx.memory, dst, b"PDT\0");
        write_ptr(ctx, a, std);
        write_ptr(ctx, a.wrapping_add(ps), dst);
    })
}

/// The zone, after the first _tzset.
pub(super) fn zone(ctx: &mut Context) -> Zone {
    tz_init(ctx);
    let (d, t, b) = (daylight_var(ctx), timezone_var(ctx), dstbias_var(ctx));
    Zone {
        daylight: ctx.memory.read::<i32>(d),
        timezone: ctx.memory.read::<i32>(t),
        dstbias: ctx.memory.read::<i32>(b),
    }
}

/// _tzset once: the time functions read the zone the first time they need it. A _tzset the
/// program called before doesn't count: that first use reads TZ again (Wine's time test sets
/// TZ, calls _tzset, removes TZ, and expects mktime to use the system's zone).
// Wine: dlls/msvcrt/time.c _tzset_init (its own flag, which _tzset doesn't set).
pub(super) fn tz_init(ctx: &mut Context) {
    let first = !std::mem::replace(&mut state().tz_init_done, true);
    if first || state().ms_tzname.is_none() {
        tzset(ctx);
    }
}

/// _tzset: the zone from TZ, or the system's.
// provenance: clean Microsoft msvcrt.dll 6.00 / msvcr71.dll 7.10 _tzset (observed) + wine-informed dlls/msvcrt/time.c _tzset
// Wine: dlls/msvcrt/time.c _tzset (TZ: the names with lstrcpynA(.., 3), _timezone from strtol's
// hours, minutes and seconds, _daylight the character after them, _dstbias untouched; no TZ:
// GetTimeZoneInformation's Bias (+ StandardBias with a StandardDate), _daylight and _dstbias from
// DaylightDate/DaylightBias, the names in the ANSI code page).
#[win32_derive::dllexport(cdecl)]
pub fn _tzset(ctx: &mut Context) {
    tzset(ctx);
}

fn tzset(ctx: &mut Context) {
    let tz_name = super::static_str(ctx, "TZ");
    let tz = super::getenv_quiet(ctx, tz_name);
    let tz = if tz == 0 {
        Vec::new()
    } else {
        ctx.memory.read_cstr(tz).to_vec()
    };
    let (d, t, b) = (daylight_var(ctx), timezone_var(ctx), dstbias_var(ctx));
    let names = if tz.is_empty() {
        let tzi = block(ctx, "tzset tzi", 172, |_, _| {});
        crate::kernel32::GetTimeZoneInformation(ctx, crate::Ptr::new(tzi));
        let field = |ctx: &Context, off: u32| ctx.memory.read::<i32>(tzi.wrapping_add(off));
        let month = |ctx: &Context, off: u32| {
            ctx.memory
                .read::<u16>(tzi.wrapping_add(off).wrapping_add(2))
        };
        // TIME_ZONE_INFORMATION: Bias 0, StandardName 4, StandardDate 68, StandardBias 84,
        // DaylightName 88, DaylightDate 152, DaylightBias 168.
        let mut timezone = field(ctx, 0).wrapping_mul(60);
        if month(ctx, 68) != 0 {
            timezone = timezone.wrapping_add(field(ctx, 84).wrapping_mul(60));
        }
        let (daylight, dstbias) = if month(ctx, 152) != 0 {
            (
                1,
                field(ctx, 168)
                    .wrapping_sub(field(ctx, 84))
                    .wrapping_mul(60),
            )
        } else {
            (0, 0)
        };
        ctx.memory.write::<i32>(t, timezone);
        ctx.memory.write::<i32>(d, daylight);
        ctx.memory.write::<i32>(b, dstbias);
        [
            super::strftime::tzname(ctx, false),
            super::strftime::tzname(ctx, true),
        ]
    } else {
        let parsed = parse_tz(&tz, ms_crt());
        ctx.memory.write::<i32>(t, parsed.timezone);
        ctx.memory.write::<i32>(d, parsed.daylight);
        parsed.names
    };
    let names_at = tzname_var(ctx);
    let ps = super::ptr_size(ctx);
    for (i, name) in names.iter().enumerate() {
        let buf = read_ptr(ctx, names_at.wrapping_add(ps.wrapping_mul(i as u32)));
        // The program may have pointed _tzname elsewhere: a bad pointer is reported, not a fault
        // here.
        let n = name.len().min(TZNAME_SIZE.saturating_sub(1) as usize);
        let mut text = name.get(..n).unwrap_or(&[]).to_vec();
        text.push(0);
        if !crate::guest::write_bytes(&mut ctx.memory, buf, &text) {
            crate::guest::bad_pointer("_tzset", buf);
        }
    }
    state().ms_tzname = Some(names);
}

/// What _tzset makes of a TZ value.
#[derive(Debug, PartialEq)]
pub(super) struct ParsedTz {
    pub names: [Vec<u8>; 2],
    pub timezone: i32,
    pub daylight: i32,
}

/// "tzn[+|-]hh[:mm[:ss]][dzn]", Microsoft's way (`ms`) or Wine's.
// provenance: clean Microsoft msvcrt.dll 6.00 / msvcr71.dll 7.10 _tzset (observed) + wine-informed dlls/msvcrt/time.c _tzset
pub(super) fn parse_tz(tz: &[u8], ms: bool) -> ParsedTz {
    // Both read the name's three characters without looking for the end of a shorter TZ.
    if tz.len() < 3 {
        crate::faked::faked!(
            kind: "differs",
            "msvcrt",
            "TZ shorter than three characters: no offset or daylight name (the runtimes read past its end)"
        );
    }
    let at = |p: usize| tz.get(p).copied().unwrap_or(0);
    let mut p = 3usize.min(tz.len());
    let negative = at(p) == b'-';
    if matches!(at(p), b'+' | b'-') {
        p = p.saturating_add(1);
    }
    // atol (Microsoft's value) and strtol (Wine's value and position) skip leading blanks.
    let number = |p: usize| -> (i32, usize) {
        let mut q = p;
        while matches!(at(q), b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r') {
            q = q.saturating_add(1);
        }
        // A sign, as atol and strtol take one ("EST5:-30EDT").
        let neg = at(q) == b'-';
        if matches!(at(q), b'+' | b'-') {
            q = q.saturating_add(1);
        }
        let start = q;
        let mut v: i32 = 0;
        while at(q).is_ascii_digit() {
            v = v
                .wrapping_mul(10)
                .wrapping_add(i32::from(at(q).wrapping_sub(b'0')));
            q = q.saturating_add(1);
        }
        let v = if neg { v.wrapping_neg() } else { v };
        (v, if q == start { p } else { q })
    };
    let digits_end = |p: usize| {
        let mut q = p;
        while at(q).is_ascii_digit() {
            q = q.saturating_add(1);
        }
        q
    };
    let (hours, end) = number(p);
    p = if ms { digits_end(p) } else { end };
    let mut timezone = hours.wrapping_mul(3600);
    for scale in [60, 1] {
        if at(p) != b':' {
            break;
        }
        let (v, end) = number(p.saturating_add(1));
        timezone = timezone.wrapping_add(v.wrapping_mul(scale));
        p = if ms {
            digits_end(p.saturating_add(1))
        } else {
            end
        };
    }
    if negative {
        timezone = timezone.wrapping_neg();
    }
    let daylight = i32::from(at(p) as i8);
    let take = if ms { 3 } else { 2 };
    let name = |from: usize| -> Vec<u8> {
        let rest = tz.get(from..).unwrap_or(&[]);
        rest.iter()
            .take_while(|&&c| c != 0)
            .take(take)
            .copied()
            .collect()
    };
    ParsedTz {
        names: [name(0), name(p)],
        timezone,
        daylight,
    }
}

/// Day of the month of the `n`th (1-based; 5 = the last) Sunday of `month` in `year`.
fn nth_sunday(year: i64, month: i64, n: i64) -> i64 {
    let first = super::time::days_from_civil(year, month, 1);
    // 1970-01-01 was a Thursday (4).
    // Small values (a year, a month, n <= 5): wrapping never wraps.
    let wday = first.wrapping_add(4).rem_euclid(7);
    let first_sunday = 7i64.wrapping_sub(wday).rem_euclid(7).wrapping_add(1);
    let (next_year, next_month) = if month == 12 {
        (year.wrapping_add(1), 1)
    } else {
        (year, month.wrapping_add(1))
    };
    let len = super::time::days_from_civil(next_year, next_month, 1).wrapping_sub(first);
    let mut day = first_sunday.wrapping_add(n.wrapping_sub(1).wrapping_mul(7));
    while day > len {
        day = day.wrapping_sub(7);
    }
    day
}

/// Whether `local_std` (seconds since 1970 in local standard time) falls in daylight time.
// provenance: clean Microsoft msvcrt.dll 6.00 / msvcr71.dll 7.10 _isindst (observed) + wine-informed dlls/msvcrt/time.c is_dst
// Wine: dlls/msvcrt/time.c is_dst (no daylight: never; with the system zone's DaylightDate its
// rules; else the United States' 2007 rules from 2007 on, 1987's before; the change is judged
// by SystemTimeToTzSpecificLocalTime with DaylightBias = _dstbias / 60).
pub(super) fn in_dst(zone: Zone, local_std: i64, ms: bool) -> bool {
    if zone.daylight == 0 {
        return false;
    }
    let days = local_std.div_euclid(86_400);
    let (year, _, _) = super::time::civil(days);
    let ((start_month, start_n), (end_month, end_n)) = if !ms && year >= 2007 {
        ((3, 2), (11, 1))
    } else {
        ((4, 1), (10, 5))
    };
    let start =
        (super::time::days_from_civil(year, start_month, nth_sunday(year, start_month, start_n)))
            .saturating_mul(86_400)
            .saturating_add(7200);
    let end = (super::time::days_from_civil(year, end_month, nth_sunday(year, end_month, end_n)))
        .saturating_mul(86_400)
        .saturating_add(7200)
        .saturating_add(i64::from(zone.dstbias));
    (start..end).contains(&local_std)
}

/// __p__daylight: &_daylight.
// provenance: wine-informed dlls/msvcrt/time.c __p__daylight
// Wine: dlls/msvcrt/time.c __p__daylight (and __daylight, the same in msvcrt.dll and msvcr80+).
#[win32_derive::dllexport(cdecl)]
pub fn __p__daylight(ctx: &mut Context) -> u32 {
    daylight_var(ctx)
}

// Wine: dlls/msvcrt/msvcrt.spec __daylight (__p__daylight)
#[win32_derive::dllexport(cdecl)]
pub fn __daylight(ctx: &mut Context) -> u32 {
    daylight_var(ctx)
}

/// __p__timezone: &_timezone.
// provenance: wine-informed dlls/msvcrt/time.c __p__timezone
// Wine: dlls/msvcrt/time.c __p__timezone.
#[win32_derive::dllexport(cdecl)]
pub fn __p__timezone(ctx: &mut Context) -> u32 {
    timezone_var(ctx)
}

/// __p__dstbias: &_dstbias.
// provenance: wine-informed dlls/msvcrt/time.c __p__dstbias
// Wine: dlls/msvcrt/time.c __p__dstbias (and __dstbias, msvcrt.dll and msvcr80+).
#[win32_derive::dllexport(cdecl)]
pub fn __p__dstbias(ctx: &mut Context) -> u32 {
    dstbias_var(ctx)
}

// Wine: dlls/msvcrt/msvcrt.spec __dstbias (__p__dstbias)
#[win32_derive::dllexport(cdecl)]
pub fn __dstbias(ctx: &mut Context) -> u32 {
    dstbias_var(ctx)
}

/// __p__tzname: _tzname, the array of the two names.
// provenance: wine-informed dlls/msvcrt/time.c __p__tzname
// Wine: dlls/msvcrt/time.c __p__tzname.
#[win32_derive::dllexport(cdecl)]
pub fn __p__tzname(ctx: &mut Context) -> u32 {
    tzname_var(ctx)
}

/// _get_tzname: name `index` (0 standard, 1 daylight) into `buf`, its size with the terminator
/// in *ret.
// provenance: wine-informed dlls/msvcrt/time.c _get_tzname
// Wine: dlls/msvcrt/time.c _get_tzname (index other than 0/1, NULL ret, or a buffer and size
// that don't agree: EINVAL; no buffer and size 0: only the size; too small: buf[0] = 0, ERANGE
// without errno).
#[win32_derive::dllexport(cdecl)]
pub fn _get_tzname(ctx: &mut Context, ret: u32, buf: u32, #[size_t] size: u32, index: i32) -> i32 {
    let names = tzname_var(ctx);
    let ps = super::ptr_size(ctx);
    let name_at = match index {
        0 => read_ptr(ctx, names),
        1 => read_ptr(ctx, names.wrapping_add(ps)),
        _ => {
            super::set_errno(ctx, super::EINVAL);
            return super::EINVAL;
        }
    };
    if ret == 0 || (buf == 0) != (size == 0) {
        super::set_errno(ctx, super::EINVAL);
        return super::EINVAL;
    }
    let name = ctx.memory.read_cstr(name_at).to_vec();
    let need = u32::try_from(name.len())
        .unwrap_or(u32::MAX)
        .saturating_add(1);
    // size_t*: 8 bytes for a 64-bit program.
    if ctx.cpu.long_mode() {
        ctx.memory.write::<u64>(ret, u64::from(need));
    } else {
        ctx.memory.write::<u32>(ret, need);
    }
    if buf == 0 {
        return 0;
    }
    if need > size {
        ctx.memory.write::<u8>(buf, 0);
        return super::ERANGE;
    }
    let mut text = name;
    text.push(0);
    if !crate::guest::write_bytes(&mut ctx.memory, buf, &text) {
        crate::guest::bad_pointer("_get_tzname", buf);
    }
    0
}
