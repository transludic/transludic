// SPDX-License-Identifier: LGPL-2.1-or-later
// Adapted from Wine's dlls/msvcrt (Copyright the Wine project authors); see the provenance markers.
//! strftime and _Strftime: the narrow formatter that msvcrt.dll through msvcr90 use. It reads
//! the names and the date and time patterns from an __lc_time_data block (the C locale's, or
//! _Strftime's argument, such as a _Gettnames copy).
// Wine: dlls/msvcrt/time.c strftime_impl, strftime_format, strftime_nstr and strftime_int,
// with _MSVCR_VER <= 90 (STRFTIME_CHAR is char, MAX_SECONDS is 59)
// (tools/wineprobe/msvcrt_batch7).

// provenance: wine-port dlls/msvcrt/time.c strftime_impl strftime_format strftime_nstr strftime_int (LGPL-2.1-or-later)

use runtime::Context;

use super::{EINVAL, ERANGE, set_errno};

/// __lc_time_data's str.names, by index into str[43].
const SHORT_WDAY: usize = 0;
const WDAY: usize = 7;
const SHORT_MON: usize = 14;
const MON: usize = 26;
const AM: usize = 38;
const PM: usize = 39;
const SHORT_DATE: usize = 40;
const DATE: usize = 41;
const TIME: usize = 42;

/// struct tm's fields.
#[derive(Clone, Copy)]
struct Tm {
    sec: i32,
    min: i32,
    hour: i32,
    mday: i32,
    mon: i32,
    year: i32,
    wday: i32,
    yday: i32,
    isdst: i32,
}

/// Why formatting stopped: the result is 0 either way, and str[0] is 0.
struct Stop;

/// The output buffer: `str` with room for `max` characters.
struct Out<'a> {
    ctx: &'a mut Context,
    /// The __lc_time_data whose names and patterns are used.
    td: u32,
    str: u32,
    max: usize,
    pos: usize,
}

impl Out<'_> {
    /// str[i] of the time data, read when a conversion needs it (as Wine does: _Strftime's
    /// unused entries are never touched).
    fn name(&self, i: usize) -> Vec<u8> {
        let p = self
            .ctx
            .memory
            .read::<u32>(self.td.wrapping_add((i as u32).wrapping_mul(4)));
        self.ctx.memory.read_cstr(p).to_vec()
    }

    fn put(&mut self, c: u8) {
        let at = self.str.wrapping_add(self.pos as u32);
        self.ctx.memory.write::<u8>(at, c);
        self.pos = self.pos.wrapping_add(1);
    }

    /// Clear the result: `*str = 0`.
    fn clear(&mut self) {
        self.ctx.memory.write::<u8>(self.str, 0);
    }

    /// MSVCRT_CHECK_PMT: a failed check sets EINVAL (no handler is called: see
    /// _set_invalid_parameter_handler) and clears the result.
    fn check(&mut self, ok: bool) -> Result<(), Stop> {
        if ok {
            return Ok(());
        }
        set_errno(self.ctx, EINVAL);
        self.clear();
        Err(Stop)
    }

    /// strftime_nstr: at most `len` characters of `src`; ERANGE when the buffer fills.
    fn nstr(&mut self, src: &[u8], len: usize) -> Result<(), Stop> {
        for &c in src.iter().take(len) {
            if self.pos >= self.max {
                self.clear();
                set_errno(self.ctx, ERANGE);
                return Err(Stop);
            }
            self.put(c);
        }
        Ok(())
    }

    fn str(&mut self, src: &[u8]) -> Result<(), Stop> {
        self.nstr(src, usize::MAX)
    }

    /// strftime_int: `src`, checked to be in l..=h, zero-padded to `prec` digits by _snprintf
    /// (-1, so ERANGE, when it doesn't fit what is left).
    fn int(&mut self, src: i32, prec: usize, l: i32, h: i32) -> Result<(), Stop> {
        self.check((l..=h).contains(&src))?;
        let text = format!("{src:0prec$}");
        if text.len() > self.max.saturating_sub(self.pos) {
            self.clear();
            set_errno(self.ctx, ERANGE);
            return Err(Stop);
        }
        for &c in text.as_bytes() {
            self.put(c);
        }
        Ok(())
    }

    /// strftime_format: a locale pattern such as "dddd, MMMM dd, yyyy", runs of one letter
    /// choosing the field and its form; 'quoted' text is copied.
    fn format(&mut self, tm: &Tm, fmt: &[u8]) -> Result<(), Stop> {
        let mut f = fmt;
        while let Some(&c) = f.first() {
            let mut count = f.iter().take_while(|&&x| x == c).count();
            match c {
                b'\'' => {
                    if count % 2 != 0 {
                        f = f.get(count..).unwrap_or(&[]);
                        count = f.iter().take_while(|&&x| x != b'\'').count();
                        self.nstr(f, count)?;
                        if f.get(count) == Some(&b'\'') {
                            count = count.wrapping_add(1);
                        }
                    }
                }
                b'd' => {
                    if count > 2 {
                        self.check((0..=6).contains(&tm.wday))?;
                    }
                    match count {
                        1 | 2 => self.int(tm.mday, if count == 1 { 0 } else { 2 }, 1, 31)?,
                        3 => self.str(&self.name(SHORT_WDAY.wrapping_add(tm.wday as usize)))?,
                        _ => {
                            self.nstr(f, count.saturating_sub(4))?;
                            self.str(&self.name(WDAY.wrapping_add(tm.wday as usize)))?;
                        }
                    }
                }
                b'M' => {
                    if count > 2 {
                        self.check((0..=11).contains(&tm.mon))?;
                    }
                    match count {
                        1 | 2 => self.int(
                            tm.mon.wrapping_add(1),
                            if count == 1 { 0 } else { 2 },
                            1,
                            12,
                        )?,
                        3 => self.str(&self.name(SHORT_MON.wrapping_add(tm.mon as usize)))?,
                        _ => {
                            self.nstr(f, count.saturating_sub(4))?;
                            self.str(&self.name(MON.wrapping_add(tm.mon as usize)))?;
                        }
                    }
                }
                b'y' => {
                    if count > 1 {
                        self.check(tm.year >= 0)?;
                    }
                    match count {
                        1 => self.nstr(f, 1)?,
                        2 | 3 => {
                            self.nstr(f, count.saturating_sub(2))?;
                            self.int(tm.year.wrapping_add(1900).wrapping_rem(100), 2, 0, 99)?;
                        }
                        _ => {
                            self.nstr(f, count.saturating_sub(4))?;
                            self.int(tm.year.wrapping_add(1900), 4, 0, 9999)?;
                        }
                    }
                }
                b'h' => {
                    self.check((0..=23).contains(&tm.hour))?;
                    if count > 2 {
                        self.nstr(f, count.saturating_sub(2))?;
                    }
                    self.int(
                        tm.hour.wrapping_add(11).wrapping_rem(12).wrapping_add(1),
                        if count == 1 { 0 } else { 2 },
                        1,
                        12,
                    )?;
                }
                b'H' | b'm' | b's' => {
                    if count > 2 {
                        self.nstr(f, count.saturating_sub(2))?;
                    }
                    let (v, h) = match c {
                        b'H' => (tm.hour, 23),
                        b'm' => (tm.min, 59),
                        _ => (tm.sec, 59),
                    };
                    self.int(v, if count == 1 { 0 } else { 2 }, 0, h)?;
                }
                b'a' | b'A' | b't' => {
                    self.check((0..=23).contains(&tm.hour))?;
                    let ampm = if tm.hour < 12 {
                        self.name(AM)
                    } else {
                        self.name(PM)
                    };
                    let len = if c == b't' && count == 1 {
                        1
                    } else {
                        usize::MAX
                    };
                    self.nstr(&ampm, len)?;
                }
                _ => self.nstr(f, count)?,
            }
            f = f.get(count..).unwrap_or(&[]);
        }
        Ok(())
    }
}

/// _tzset's name for standard (0) or daylight (1) time. With TZ set ("tzn[+|-]hh[:mm[:ss]][dzn]")
/// it is from TZ; otherwise GetTimeZoneInformation's StandardName or DaylightName in the ANSI code
/// page, empty if a character has no byte there.
// Wine: dlls/msvcrt/time.c _tzset (TZ: lstrcpynA(tzname[0], tz, 3), so at most two characters,
// then after the offset lstrcpynA(tzname[1], tz, 3); else WideCharToMultiByte of
// tzi.StandardName/DaylightName) (tools/wineprobe/msvcrt_batch7).
fn tzname(ctx: &mut Context, dst: bool) -> Vec<u8> {
    let tz_name = super::static_str(ctx, "TZ");
    let tz = super::getenv(ctx, tz_name);
    let tz = if tz == 0 {
        Vec::new()
    } else {
        ctx.memory.read_cstr(tz).to_vec()
    };
    if !tz.is_empty() {
        return tz_env_name(&tz, dst);
    }
    let tzi = super::block(ctx, "strftime tzi", 172, |_, _| {});
    crate::kernel32::GetTimeZoneInformation(ctx, crate::Ptr::new(tzi));
    let at = tzi.wrapping_add(if dst { 88 } else { 4 });
    let mut out = Vec::new();
    for i in 0..32u32 {
        let u = ctx.memory.read::<u16>(at.wrapping_add(i.wrapping_mul(2)));
        if u == 0 {
            break;
        }
        match crate::kernel32::unicode_to_cp1252(u) {
            Some(b) => out.push(b),
            None => return Vec::new(),
        }
    }
    out
}

/// The standard (`dst` false) or daylight time name in a TZ value "tzn[+|-]hh[:mm[:ss]][dzn]".
// provenance: wine-port dlls/msvcrt/time.c _tzset (LGPL-2.1-or-later)
// Wine: dlls/msvcrt/time.c _tzset: lstrcpynA(tzname[0], tz, 3) (two characters), then past the
// name, a sign and strtol's offset fields, lstrcpynA(tzname[1], tz, 3).
fn tz_env_name(tz: &[u8], dst: bool) -> Vec<u8> {
    let two = |s: &[u8]| s.iter().take(2).copied().collect::<Vec<u8>>();
    if !dst {
        return two(tz);
    }
    // Past the name (3 characters), a sign, then strtol's digits and ":mm[:ss]".
    let mut i = 3.min(tz.len());
    if matches!(tz.get(i), Some(b'-' | b'+')) {
        i = i.wrapping_add(1);
    }
    let digits = |i: &mut usize| {
        // strtol: blanks, a sign, digits; with no digit the end is where it started.
        let mut j = *i;
        while tz.get(j).is_some_and(|&c| super::string::is_space(c)) {
            j = j.wrapping_add(1);
        }
        if matches!(tz.get(j), Some(b'-' | b'+')) {
            j = j.wrapping_add(1);
        }
        let first = j;
        while tz.get(j).is_some_and(u8::is_ascii_digit) {
            j = j.wrapping_add(1);
        }
        if j > first {
            *i = j;
        }
    };
    digits(&mut i);
    if tz.get(i) == Some(&b':') {
        i = i.wrapping_add(1);
        digits(&mut i);
        if tz.get(i) == Some(&b':') {
            i = i.wrapping_add(1);
            digits(&mut i);
        }
    }
    two(tz.get(i..).unwrap_or(&[]))
}

/// strftime_impl: returns the length written, or 0 (with str[0] = 0) on overflow (ERANGE) or a
/// bad field or conversion (EINVAL).
fn strftime_impl(ctx: &mut Context, str: u32, max: u32, format: u32, tm: u32, td: u32) -> u32 {
    if str == 0 || format == 0 {
        if str != 0 && max != 0 {
            ctx.memory.write::<u8>(str, 0);
        }
        set_errno(ctx, EINVAL);
        return 0;
    }
    let td = if td != 0 {
        td
    } else {
        super::locale::c_time_data(ctx)
    };
    let fmt = ctx.memory.read_cstr(format).to_vec();
    let tm = (tm != 0).then(|| {
        let f = |i: u32| ctx.memory.read::<i32>(tm.wrapping_add(i.wrapping_mul(4)));
        Tm {
            sec: f(0),
            min: f(1),
            hour: f(2),
            mday: f(3),
            mon: f(4),
            year: f(5),
            wday: f(6),
            yday: f(7),
            isdst: f(8),
        }
    });
    let year = tm.map_or(-1, |t| t.year.wrapping_add(1900));
    let mut out = Out {
        ctx,
        td,
        str,
        max: max as usize,
        pos: 0,
    };
    match conversions(&mut out, &fmt, tm.as_ref(), year) {
        Ok(()) => {}
        Err(Stop) => return 0,
    }
    if out.pos == out.max {
        if out.max != 0 {
            out.clear();
        }
        set_errno(out.ctx, ERANGE);
        return 0;
    }
    let end = out.pos;
    out.ctx.memory.write::<u8>(str.wrapping_add(end as u32), 0);
    end as u32
}

/// strftime_impl's loop: literal characters, and the conversions after '%' ('#' for the
/// alternate form).
fn conversions(out: &mut Out, fmt: &[u8], tm: Option<&Tm>, year: i32) -> Result<(), Stop> {
    let mut i = 0;
    while out.pos < out.max {
        let Some(&c) = fmt.get(i) else { break };
        i = i.wrapping_add(1);
        if c != b'%' {
            // The C locale has no lead bytes.
            out.put(c);
            continue;
        }
        let mut conv = fmt.get(i).copied().unwrap_or(0);
        let alternate = conv == b'#';
        if alternate {
            i = i.wrapping_add(1);
            conv = fmt.get(i).copied().unwrap_or(0);
        }
        i = i.wrapping_add(1);
        out.check(tm.is_some())?;
        let Some(tm) = tm else { return Err(Stop) };
        let p2 = if alternate { 0 } else { 2 };
        match conv {
            b'c' => {
                let date = if alternate { DATE } else { SHORT_DATE };
                out.format(tm, &out.name(date))?;
                if out.pos < out.max {
                    out.put(b' ');
                }
                out.format(tm, &out.name(TIME))?;
            }
            b'x' => out.format(tm, &out.name(if alternate { DATE } else { SHORT_DATE }))?,
            b'X' => out.format(tm, &out.name(TIME))?,
            b'a' | b'A' => {
                out.check((0..=6).contains(&tm.wday))?;
                let base = if conv == b'a' { SHORT_WDAY } else { WDAY };
                out.str(&out.name(base.wrapping_add(tm.wday as usize)))?;
            }
            b'b' | b'B' => {
                out.check((0..=11).contains(&tm.mon))?;
                let base = if conv == b'b' { SHORT_MON } else { MON };
                out.str(&out.name(base.wrapping_add(tm.mon as usize)))?;
            }
            b'd' => out.int(tm.mday, p2, 1, 31)?,
            b'H' => out.int(tm.hour, p2, 0, 23)?,
            b'I' => {
                out.check((0..=23).contains(&tm.hour))?;
                out.int(
                    tm.hour.wrapping_add(11).wrapping_rem(12).wrapping_add(1),
                    p2,
                    1,
                    12,
                )?;
            }
            b'j' => out.int(
                tm.yday.wrapping_add(1),
                if alternate { 0 } else { 3 },
                1,
                366,
            )?,
            b'm' => out.int(tm.mon.wrapping_add(1), p2, 1, 12)?,
            b'M' => out.int(tm.min, p2, 0, 59)?,
            b'p' => {
                out.check((0..=23).contains(&tm.hour))?;
                let ampm = out.name(if tm.hour < 12 { AM } else { PM });
                out.str(&ampm)?;
            }
            b'S' => out.int(tm.sec, p2, 0, 59)?,
            b'w' => out.int(tm.wday, 0, 0, 6)?,
            b'y' => {
                out.check(year >= 1900)?;
                out.int(year.wrapping_rem(100), p2, 0, 99)?;
            }
            b'Y' => out.int(year, if alternate { 0 } else { 4 }, 0, 9999)?,
            // Before msvcr140, %z is %Z.
            b'z' | b'Z' => {
                let name = tzname(out.ctx, tm.isdst != 0);
                // _get_tzname: ERANGE (no errno) when the name and its terminator don't fit.
                if name.len().wrapping_add(1) > out.max.saturating_sub(out.pos) {
                    let at = out.str.wrapping_add(out.pos as u32);
                    out.ctx.memory.write::<u8>(at, 0);
                    return Err(Stop);
                }
                for &b in &name {
                    out.put(b);
                }
            }
            b'U' | b'W' => {
                out.check((0..=6).contains(&tm.wday))?;
                out.check((0..=365).contains(&tm.yday))?;
                let first = if conv == b'U' {
                    tm.wday
                } else if tm.wday == 0 {
                    6
                } else {
                    tm.wday.wrapping_sub(1)
                };
                let week = tm
                    .yday
                    .wrapping_div(7)
                    .wrapping_add(i32::from(first <= tm.yday.wrapping_rem(7)));
                out.int(week, p2, 0, 53)?;
            }
            b'%' => out.put(b'%'),
            // "unknown format": MSVCRT_INVALID_PMT, then einval_error.
            _ => {
                out.check(false)?;
            }
        }
    }
    Ok(())
}

/// strftime: format `tm` by `format` in the C locale.
// Wine: dlls/msvcrt/time.c strftime (strftime_helper with no time data: the locale's)
// (tools/wineprobe/msvcrt_batch7).
#[win32_derive::dllexport(cdecl)]
pub fn strftime(ctx: &mut Context, str: u32, max: u32, format: u32, tm: u32) -> u32 {
    strftime_impl(ctx, str, max, format, tm, 0)
}

/// _Strftime: strftime with the names and patterns of `time_data` (the C locale's when NULL).
// Wine: dlls/msvcrt/time.c _Strftime (strftime_helper with time_data).
#[win32_derive::dllexport(cdecl)]
pub fn _Strftime(
    ctx: &mut Context,
    str: u32,
    max: u32,
    format: u32,
    tm: u32,
    time_data: u32,
) -> u32 {
    strftime_impl(ctx, str, max, format, tm, time_data)
}
