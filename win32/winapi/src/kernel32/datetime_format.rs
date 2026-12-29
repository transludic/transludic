//! GetDateFormatA/W and GetTimeFormatA/W: a SYSTEMTIME (or now) through a picture string or the
//! locale's default one (kernel32's carried locales, locale_data.rs).

#![allow(non_snake_case)]

use runtime::Context;

use super::locale::{by_lcid, info_w};

const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INVALID_FLAGS: u32 = 1004;
const LOCALE_NOUSEROVERRIDE: u32 = 0x8000_0000;
const DATE_SHORTDATE: u32 = 1;
const DATE_LONGDATE: u32 = 2;
const DATE_YEARMONTH: u32 = 8;
const DATE_MONTHDAY: u32 = 0x80;
const TIME_NOMINUTESORSECONDS: u32 = 1;
const TIME_NOSECONDS: u32 = 2;
const TIME_NOTIMEMARKER: u32 = 4;
const TIME_FORCE24HOURFORMAT: u32 = 8;
// LCTYPEs (winnls.h).
const LOCALE_SSHORTDATE: u32 = 0x1f;
const LOCALE_SLONGDATE: u32 = 0x20;
const LOCALE_SYEARMONTH: u32 = 0x1006;
const LOCALE_SMONTHDAY: u32 = 0x78;
const LOCALE_STIMEFORMAT: u32 = 0x1003;
const LOCALE_S1159: u32 = 0x28;
const LOCALE_S2359: u32 = 0x29;
const LOCALE_SDAYNAME1: u32 = 0x2a;
const LOCALE_SABBREVDAYNAME1: u32 = 0x31;
const LOCALE_SMONTHNAME1: u32 = 0x38;
const LOCALE_SABBREVMONTHNAME1: u32 = 0x44;

/// A SYSTEMTIME's eight WORDs: year, month, day of week, day, hour, minute, second, ms.
type SystemTime = [u16; 8];

fn read_time(ctx: &Context, addr: u32) -> Option<SystemTime> {
    let b = crate::guest::bytes(&ctx.memory, addr, 16)?;
    let mut t = [0u16; 8];
    for (v, c) in t.iter_mut().zip(b.chunks_exact(2)) {
        *v = u16::from_le_bytes(c.try_into().ok()?);
    }
    Some(t)
}

fn leap(y: u32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

/// The date checked as SystemTimeToFileTime checks it (years 1601..=30827, a real month and day)
/// with its day of week recomputed, as Wine's get_date_format does by the FILETIME round trip.
fn normalize_date(t: SystemTime) -> Option<SystemTime> {
    let (y, m, d) = (u32::from(t[0]), u32::from(t[1]), u32::from(t[3]));
    if !(1601..=30827).contains(&y) || !(1..=12).contains(&m) {
        return None;
    }
    let days_in = [
        31,
        if leap(y) { 29 } else { 28 },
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
    let mi = m.checked_sub(1)? as usize;
    if d < 1 || d > *days_in.get(mi)? {
        return None;
    }
    // Day of week (0 = Sunday), Sakamoto's method.
    let offs = [0u32, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    // (y >= 1601 and d <= 31: no overflow; checked all the same.)
    let yy = if m < 3 { y.checked_sub(1)? } else { y };
    let dow = yy
        .checked_add(yy.checked_div(4)?)?
        .checked_sub(yy.checked_div(100)?)?
        .checked_add(yy.checked_div(400)?)?
        .checked_add(*offs.get(mi)?)?
        .checked_add(d)?
        % 7;
    Some([t[0], t[1], dow as u16, t[3], 0, 0, 0, 0])
}

/// The length of the picture element at the start of `p`: a quoted run (with '' as a quote), a
/// run of one letter from `accept`, else 1. Wine: get_pattern_len.
fn pattern_len(p: &[u16], accept: &str) -> usize {
    let Some(&first) = p.first() else { return 0 };
    if first == u16::from(b'\'') {
        let mut i = 1;
        while let Some(&c) = p.get(i) {
            if c != u16::from(b'\'') {
                i = i.saturating_add(1);
                continue;
            }
            i = i.saturating_add(1);
            if p.get(i) != Some(&u16::from(b'\'')) {
                return i;
            }
            i = i.saturating_add(1);
        }
        return p.len();
    }
    if !accept.encode_utf16().any(|c| c == first) {
        return 1;
    }
    p.iter().take_while(|&&c| c == first).count()
}

/// The quoted text of a quoted run of `count` units (doubled quotes are one).
fn quoted(p: &[u16], count: usize, out: &mut Vec<u16>) {
    let mut i = 1;
    while i < count {
        if p.get(i) == Some(&u16::from(b'\'')) {
            i = i.saturating_add(1);
        }
        if i < count {
            if let Some(&c) = p.get(i) {
                out.push(c);
            }
        }
        i = i.saturating_add(1);
    }
}

fn push_num(out: &mut Vec<u16>, v: u32, min_digits: usize) {
    out.extend(format!("{v:0min_digits$}").encode_utf16());
}

fn push_info(out: &mut Vec<u16>, loc: &'static super::locale_data::Locale, lctype: u32) {
    if let Ok(s) = info_w(loc, lctype) {
        out.extend(s.encode_utf16());
    }
}

/// Wine: dlls/kernelbase/locale.c get_date_format (the picture letters y, M, d, g and quotes;
/// era names (g) are empty in the carried Gregorian locales).
// provenance: wine-informed dlls/kernelbase/locale.c get_date_format
fn date_format(
    loc: &'static super::locale_data::Locale,
    flags: u32,
    time: Option<SystemTime>,
    format: Option<Vec<u16>>,
) -> Result<Vec<u16>, u32> {
    let override_ = flags & LOCALE_NOUSEROVERRIDE != 0;
    let format = match format {
        None => {
            let lctype =
                match flags & (DATE_SHORTDATE | DATE_LONGDATE | DATE_YEARMONTH | DATE_MONTHDAY) {
                    0 | DATE_SHORTDATE => LOCALE_SSHORTDATE,
                    DATE_LONGDATE => LOCALE_SLONGDATE,
                    DATE_YEARMONTH => LOCALE_SYEARMONTH,
                    DATE_MONTHDAY => LOCALE_SMONTHDAY,
                    _ => return Err(ERROR_INVALID_FLAGS),
                };
            info_w(loc, lctype)
                .map(|s| s.encode_utf16().collect::<Vec<u16>>())
                .unwrap_or_default()
        }
        Some(f) => {
            if override_
                || flags & (DATE_SHORTDATE | DATE_LONGDATE | DATE_YEARMONTH | DATE_MONTHDAY) != 0
            {
                return Err(ERROR_INVALID_FLAGS);
            }
            f
        }
    };
    let t = match time {
        Some(t) => normalize_date(t).ok_or(ERROR_INVALID_PARAMETER)?,
        None => super::wide::system_time(true),
    };
    Ok(date_picture(loc, &format, t))
}

/// `t`'s date through the picture `format`.
fn date_picture(
    loc: &'static super::locale_data::Locale,
    format: &[u16],
    t: SystemTime,
) -> Vec<u16> {
    let (year, month, dow, day) = (
        u32::from(t[0]),
        u32::from(t[1]),
        u32::from(t[2]),
        u32::from(t[3]),
    );
    let mut out = Vec::new();
    let mut p = format;
    while let Some(&first) = p.first() {
        let count = pattern_len(p, "yMd").max(1);
        match char::from_u32(u32::from(first)).unwrap_or('\0') {
            '\'' => quoted(p, count, &mut out),
            'y' => push_num(&mut out, if count <= 2 { year % 100 } else { year }, 2),
            'M' if count <= 2 => push_num(&mut out, month, count),
            'M' => push_info(
                &mut out,
                loc,
                (if count == 3 {
                    LOCALE_SABBREVMONTHNAME1
                } else {
                    LOCALE_SMONTHNAME1
                })
                .wrapping_add(month)
                .wrapping_sub(1),
            ),
            'd' if count <= 2 => push_num(&mut out, day, count),
            'd' => push_info(
                &mut out,
                loc,
                (if count == 3 {
                    LOCALE_SABBREVDAYNAME1
                } else {
                    LOCALE_SDAYNAME1
                })
                .wrapping_add(dow.wrapping_add(6) % 7),
            ),
            'g' => {}
            _ => out.push(first),
        }
        p = p.get(count..).unwrap_or(&[]);
    }
    out
}

/// A date and time of day in the locale's short date and time pictures, joined by a space,
/// each only if asked for; for any year (an OLE Automation date starts at year 100, before
/// SystemTimeToFileTime's 1601). `t` is a SYSTEMTIME's eight WORDs, already validated. None for
/// an LCID that isn't carried.
pub fn locale_date_time(lcid: u32, t: [u16; 8], date: bool, time: bool) -> Option<Vec<u16>> {
    let loc = by_lcid(lcid)?;
    let mut out = Vec::new();
    if date {
        let format: Vec<u16> = info_w(loc, LOCALE_SSHORTDATE)
            .ok()?
            .encode_utf16()
            .collect();
        out = date_picture(loc, &format, t);
    }
    if time {
        if date {
            out.push(u16::from(b' '));
        }
        out.extend(time_format(loc, 0, Some(t), None).ok()?);
    }
    Some(out)
}

/// Wine: dlls/kernelbase/locale.c get_time_format (H, h, m, s, t, quotes; the TIME_* flags drop
/// minutes/seconds/markers with the separator before them).
// provenance: wine-informed dlls/kernelbase/locale.c get_time_format
fn time_format(
    loc: &'static super::locale_data::Locale,
    flags: u32,
    time: Option<SystemTime>,
    format: Option<Vec<u16>>,
) -> Result<Vec<u16>, u32> {
    let format = match format {
        None => info_w(loc, LOCALE_STIMEFORMAT)
            .map(|s| s.encode_utf16().collect::<Vec<u16>>())
            .unwrap_or_default(),
        Some(_) if flags & LOCALE_NOUSEROVERRIDE != 0 => return Err(ERROR_INVALID_FLAGS),
        Some(f) => f,
    };
    let t = match time {
        Some(t) => {
            if t[7] > 999 || t[6] > 59 || t[5] > 59 || t[4] > 23 {
                return Err(ERROR_INVALID_PARAMETER);
            }
            t
        }
        None => super::wide::system_time(true),
    };
    let (hour, minute, second) = (u32::from(t[4]), u32::from(t[5]), u32::from(t[6]));
    let mut out: Vec<u16> = Vec::new();
    let mut last = 0usize;
    let mut skip = false;
    let mut p = &format[..];
    while let Some(&first) = p.first() {
        let count = pattern_len(p, "Hhmst").max(1);
        let c = char::from_u32(u32::from(first)).unwrap_or('\0');
        let val = match c {
            '\'' => {
                if !skip {
                    quoted(p, count, &mut out);
                }
                None
            }
            'H' => Some(hour),
            'h' => Some(if flags & TIME_FORCE24HOURFORMAT != 0 {
                hour
            } else if hour % 12 == 0 {
                12
            } else {
                hour % 12
            }),
            'm' if flags & TIME_NOMINUTESORSECONDS != 0 => {
                out.truncate(last);
                skip = true;
                None
            }
            'm' => Some(minute),
            's' if flags & (TIME_NOMINUTESORSECONDS | TIME_NOSECONDS) != 0 => {
                out.truncate(last);
                skip = true;
                None
            }
            's' => Some(second),
            't' if flags & TIME_NOTIMEMARKER != 0 => {
                out.truncate(last);
                skip = true;
                None
            }
            't' => {
                let marker = info_w(
                    loc,
                    if hour < 12 {
                        LOCALE_S1159
                    } else {
                        LOCALE_S2359
                    },
                )
                .unwrap_or("");
                let units: Vec<u16> = marker.encode_utf16().collect();
                // "t" is the marker's first character, "tt" all of it.
                out.extend(if count > 1 {
                    &units[..]
                } else {
                    units.get(..1).unwrap_or(&[])
                });
                skip = false;
                None
            }
            _ => {
                if !skip || c == ' ' {
                    out.push(first);
                }
                None
            }
        };
        if let Some(v) = val {
            push_num(&mut out, v, count.min(2));
            last = out.len();
            skip = false;
        }
        p = p.get(count..).unwrap_or(&[]);
    }
    Ok(out)
}

/// The format string: None for NULL (the locale's), Err for one that isn't readable.
fn read_format(ctx: &Context, addr: u32, ansi: bool) -> Result<Option<Vec<u16>>, ()> {
    if addr == 0 {
        return Ok(None);
    }
    crate::user32::guest_text(ctx, addr, ansi)
        .map(Some)
        .ok_or(())
}

/// Writes `text` + NUL (as A or W) into the buffer: the length with the NUL; with `len` 0 only
/// the length; too small: 0 with ERROR_INSUFFICIENT_BUFFER (Wine copies what fits first, the W
/// form NUL-terminated).
fn answer(ctx: &mut Context, text: &[u16], buf: u32, len: i32, ansi: bool) -> i32 {
    let mut units = text.to_vec();
    units.push(0);
    let need = units.len() as i32;
    if len == 0 {
        return need;
    }
    let fit = units.len().min(len.max(0) as usize);
    // Too small for the W form: Wine's lstrcpynW, len - 1 units and a NUL. (The A form converts
    // with WideCharToMultiByte, which writes what fits without a NUL.)
    if !ansi && fit < units.len() && fit > 0 {
        units.truncate(fit.saturating_sub(1));
        units.push(0);
    }
    let bytes: Vec<u8> = if ansi {
        units
            .iter()
            .take(fit)
            .map(|&c| super::unicode_to_cp1252(c).unwrap_or(b'?'))
            .collect()
    } else {
        units
            .iter()
            .take(fit)
            .flat_map(|c| c.to_le_bytes())
            .collect()
    };
    if !crate::guest::write_bytes(&mut ctx.memory, buf, &bytes) {
        super::set_last_error(998); // ERROR_NOACCESS
        return 0;
    }
    if need > len {
        super::set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return 0;
    }
    need
}

fn get_format(
    ctx: &mut Context,
    date: bool,
    ansi: bool,
    lcid: u32,
    flags: u32,
    lpTime: u32,
    lpFormat: u32,
    buf: u32,
    len: i32,
) -> i32 {
    if len < 0 || (len != 0 && buf == 0) {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let Some(loc) = by_lcid(lcid) else {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    };
    let time = if lpTime == 0 {
        None
    } else {
        match read_time(ctx, lpTime) {
            Some(t) => Some(t),
            None => {
                super::set_last_error(998);
                return 0;
            }
        }
    };
    let Ok(format) = read_format(ctx, lpFormat, ansi) else {
        crate::guest::bad_pointer("GetDate/TimeFormat(lpFormat)", lpFormat);
        return 0;
    };
    let result = if date {
        date_format(loc, flags, time, format)
    } else {
        time_format(loc, flags, time, format)
    };
    match result {
        Ok(text) => answer(ctx, &text, buf, len, ansi),
        Err(e) => {
            super::set_last_error(e);
            0
        }
    }
}

/// GetDateFormatA. Wine: dlls/kernelbase/locale.c GetDateFormatA -> GetDateFormatW ->
/// get_date_format.
#[win32_derive::dllexport]
pub fn GetDateFormatA(
    ctx: &mut Context,
    Locale: u32,
    dwFlags: u32,
    lpDate: u32,
    lpFormat: u32,
    lpDateStr: u32,
    cchDate: i32,
) -> i32 {
    get_format(
        ctx, true, true, Locale, dwFlags, lpDate, lpFormat, lpDateStr, cchDate,
    )
}

/// GetDateFormatW. Wine: dlls/kernelbase/locale.c GetDateFormatW.
#[win32_derive::dllexport]
pub fn GetDateFormatW(
    ctx: &mut Context,
    Locale: u32,
    dwFlags: u32,
    lpDate: u32,
    lpFormat: u32,
    lpDateStr: u32,
    cchDate: i32,
) -> i32 {
    get_format(
        ctx, true, false, Locale, dwFlags, lpDate, lpFormat, lpDateStr, cchDate,
    )
}

/// GetTimeFormatA. Wine: dlls/kernelbase/locale.c GetTimeFormatA -> GetTimeFormatW ->
/// get_time_format.
#[win32_derive::dllexport]
pub fn GetTimeFormatA(
    ctx: &mut Context,
    Locale: u32,
    dwFlags: u32,
    lpTime: u32,
    lpFormat: u32,
    lpTimeStr: u32,
    cchTime: i32,
) -> i32 {
    get_format(
        ctx, false, true, Locale, dwFlags, lpTime, lpFormat, lpTimeStr, cchTime,
    )
}

/// GetTimeFormatW. Wine: dlls/kernelbase/locale.c GetTimeFormatW.
#[win32_derive::dllexport]
pub fn GetTimeFormatW(
    ctx: &mut Context,
    Locale: u32,
    dwFlags: u32,
    lpTime: u32,
    lpFormat: u32,
    lpTimeStr: u32,
    cchTime: i32,
) -> i32 {
    get_format(
        ctx, false, false, Locale, dwFlags, lpTime, lpFormat, lpTimeStr, cchTime,
    )
}
