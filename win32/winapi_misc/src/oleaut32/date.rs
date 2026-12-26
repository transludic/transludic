// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// udate_from_date follows Wine's dlls/oleaut32/variant.c; the rest is this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/oleaut32/variant.c:
//   Copyright 1998 Jean-Claude Cote
//   Copyright 2003 Jon Griffiths
//   Copyright 2005 Daniel Remenak
//   Copyright 2006 Google (Benjamin Arai)
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! OLE Automation date/time conversions: `VarDateFromUdateEx`, `VarDateFromUdate`,
//! `VarUdateFromDate`, `SystemTimeToVariantTime`, `VariantTimeToSystemTime`,
//! `DosDateTimeToVariantTime`, and `VariantTimeToDosDateTime`.
// provenance-default: wine-informed (dlls/oleaut32/variant.c date conversions; own structure)

#![allow(non_snake_case)]

use runtime::Context;

const S_OK: u32 = 0;
const E_INVALIDARG: u32 = 0x8007_0057;

const VAR_TIMEVALUEONLY: u32 = 0x0001;
const VAR_DATEVALUEONLY: u32 = 0x0002;

const DATE_MIN: f64 = -657_434.0;
const DATE_MAX: f64 = 2_958_465.0;
const DATE_MAX_DAYS: i32 = 2_958_465;
/// Days between OLE epoch (1899-12-30) and Unix epoch (1970-01-01).
const OLE_TO_UNIX_DAYS: i32 = 25_569;
/// Days between civil epoch 0000-03-01 and Unix epoch 1970-01-01 (Hinnant civil calendar).
const CIVIL_TO_UNIX_DAYS: i32 = 719_468;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct SystemTime {
    pub year: u16,
    pub month: u16,
    pub day_of_week: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
    pub milliseconds: u16,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct UDate {
    pub st: SystemTime,
    pub day_of_year: u16,
}

/// Convert an OLE day count (days since 1899-12-30) to proleptic Gregorian `(year, month, day)`
/// using Howard Hinnant's civil calendar algorithm.
fn civil_from_ole_days(ole_days: i32) -> (i32, u16, u16) {
    let z = ole_days
        .wrapping_sub(OLE_TO_UNIX_DAYS)
        .wrapping_add(CIVIL_TO_UNIX_DAYS);
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = doe
        .wrapping_sub(doe.wrapping_div(1_460))
        .wrapping_add(doe.wrapping_div(36_524))
        .wrapping_sub(doe.wrapping_div(146_096))
        .wrapping_div(365);
    let y = yoe.wrapping_add(era.wrapping_mul(400));
    let doy = doe.wrapping_sub(
        yoe.wrapping_mul(365)
            .wrapping_add(yoe.wrapping_div(4))
            .wrapping_sub(yoe.wrapping_div(100)),
    );
    let mp = doy.wrapping_mul(5).wrapping_add(2).wrapping_div(153);
    let d = doy
        .wrapping_sub(mp.wrapping_mul(153).wrapping_add(2).wrapping_div(5))
        .wrapping_add(1);
    let m = if mp < 10 {
        mp.wrapping_add(3)
    } else {
        mp.wrapping_sub(9)
    };
    let year = if m <= 2 { y.wrapping_add(1) } else { y };
    (year, m as u16, d as u16)
}

/// Convert proleptic Gregorian `(year, month, day)` to an OLE day count (days since 1899-12-30)
/// using Howard Hinnant's civil calendar algorithm.
fn ole_days_from_civil(year: i32, month: i32, day: i32) -> i32 {
    let y = if month <= 2 {
        year.wrapping_sub(1)
    } else {
        year
    };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if month > 2 {
        month.wrapping_sub(3)
    } else {
        month.wrapping_add(9)
    };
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
        .wrapping_sub(CIVIL_TO_UNIX_DAYS)
        .wrapping_add(OLE_TO_UNIX_DAYS)
}

/// Normalize out-of-range fields in `ud` using Euclidean integer division and civil calendar math,
/// returning `(ole_days, hour, minute, second)`.
fn normalize_udate(ud: &UDate) -> Result<(i32, u16, u16, u16), u32> {
    let raw_year = i32::from(ud.st.year as i16);
    if !(-9999..=9999).contains(&raw_year) {
        return Err(E_INVALIDARG);
    }
    let year = match raw_year {
        0..=49 => raw_year.wrapping_add(2000),
        50..=99 => raw_year.wrapping_add(1900),
        y => y,
    };
    let month = i32::from(ud.st.month as i16);
    let day = i32::from(ud.st.day as i16);

    let total_secs = i64::from(ud.st.hour as i16)
        .wrapping_mul(3_600)
        .wrapping_add(i64::from(ud.st.minute as i16).wrapping_mul(60))
        .wrapping_add(i64::from(ud.st.second as i16));
    let day_carry = total_secs.div_euclid(86_400) as i32;
    let sec_of_day = total_secs.rem_euclid(86_400) as u32;

    let month0 = month.wrapping_sub(1);
    let adj_year = year.wrapping_add(month0.div_euclid(12));
    let adj_month = month0.rem_euclid(12).wrapping_add(1);

    let base_days = ole_days_from_civil(adj_year, adj_month, 1);
    let mut ole_days = base_days
        .checked_add(day)
        .and_then(|d| d.checked_add(day_carry))
        .and_then(|d| d.checked_sub(1))
        .ok_or(E_INVALIDARG)?;

    let (mut norm_year, norm_month, norm_day) = civil_from_ole_days(ole_days);
    if norm_year <= 0 {
        norm_year = norm_year.wrapping_add(2000);
        ole_days = ole_days_from_civil(norm_year, i32::from(norm_month), i32::from(norm_day));
    }

    let hour = sec_of_day.wrapping_div(3_600) as u16;
    let minute = sec_of_day.wrapping_rem(3_600).wrapping_div(60) as u16;
    let second = sec_of_day.wrapping_rem(60) as u16;
    Ok((ole_days, hour, minute, second))
}

pub(super) fn date_from_udate(ud_in: UDate, flags: u32) -> Result<f64, u32> {
    let (ole_days, hour, minute, second) = normalize_udate(&ud_in)?;

    let mut date_val = if flags & VAR_TIMEVALUEONLY == 0 {
        f64::from(ole_days)
    } else {
        0.0
    };

    if (flags & VAR_TIMEVALUEONLY != 0) || (flags & VAR_DATEVALUEONLY == 0) {
        let sign = if date_val < 0.0 { -1.0 } else { 1.0 };
        let secs = f64::from(hour) * 3_600.0 + f64::from(minute) * 60.0 + f64::from(second);
        date_val += (secs / 86_400.0) * sign;
    }
    Ok(date_val)
}

// provenance: wine-port dlls/oleaut32/variant.c VarUdateFromDate (LGPL-2.1-or-later)
pub(super) fn udate_from_date(date_in: f64) -> Result<UDate, u32> {
    if !(date_in > (DATE_MIN - 1.0) && date_in < (DATE_MAX + 1.0)) {
        return Err(E_INVALIDARG);
    }

    let mut whole_days = date_in.trunc() as i32;
    // Wine dlls/oleaut32/variant.c VarUdateFromDate adds 1e-11 of a day before splitting time
    // (omitting it if the sum reaches 1.0) so exact half-seconds on large day counts do not
    // round down from IEEE-754 representation drift (X7).
    let mut frac_day = date_in.fract().abs() + 1e-11;
    if frac_day >= 1.0 {
        frac_day -= 1e-11;
    }
    let mut secs = (frac_day * 86_400.0).round() as u32;
    if secs >= 86_400 {
        if whole_days < DATE_MAX_DAYS {
            whole_days = whole_days.wrapping_add(1);
            secs = 0;
        } else {
            secs = 86_399;
        }
    }

    let (year_i, month, day) = civil_from_ole_days(whole_days);
    // OLE day 0 (1899-12-30) was Saturday (6), so (days + 6) mod 7 yields Sunday=0..Saturday=6.
    let day_of_week = whole_days.wrapping_add(6).rem_euclid(7) as u16;
    let day_of_year = whole_days
        .wrapping_sub(ole_days_from_civil(year_i, 1, 1))
        .wrapping_add(1) as u16;

    let hour = secs.wrapping_div(3_600) as u16;
    let minute = secs.wrapping_rem(3_600).wrapping_div(60) as u16;
    let second = secs.wrapping_rem(60) as u16;

    Ok(UDate {
        st: SystemTime {
            year: year_i as u16,
            month,
            day_of_week,
            day,
            hour,
            minute,
            second,
            milliseconds: 0,
        },
        day_of_year,
    })
}

fn read_systemtime(ctx: &Context, addr: u32) -> Option<SystemTime> {
    let bytes = crate::guest::user_bytes(&ctx.memory, addr, 16)?;
    let word = |i: usize| -> u16 {
        let off = i.saturating_mul(2);
        bytes
            .get(off..off.saturating_add(2))
            .and_then(|b| <[u8; 2]>::try_from(b).ok())
            .map_or(0, u16::from_le_bytes)
    };
    Some(SystemTime {
        year: word(0),
        month: word(1),
        day_of_week: word(2),
        day: word(3),
        hour: word(4),
        minute: word(5),
        second: word(6),
        milliseconds: word(7),
    })
}

fn write_systemtime(ctx: &mut Context, addr: u32, st: SystemTime) -> bool {
    let [y0, y1] = st.year.to_le_bytes();
    let [m0, m1] = st.month.to_le_bytes();
    let [w0, w1] = st.day_of_week.to_le_bytes();
    let [d0, d1] = st.day.to_le_bytes();
    let [h0, h1] = st.hour.to_le_bytes();
    let [mn0, mn1] = st.minute.to_le_bytes();
    let [s0, s1] = st.second.to_le_bytes();
    let [ms0, ms1] = st.milliseconds.to_le_bytes();
    let buf = [
        y0, y1, m0, m1, w0, w1, d0, d1, h0, h1, mn0, mn1, s0, s1, ms0, ms1,
    ];
    crate::guest::write_user(&mut ctx.memory, addr, &buf)
}

fn read_udate(ctx: &Context, addr: u32) -> Option<UDate> {
    let st = read_systemtime(ctx, addr)?;
    let day_of_year = crate::guest::user_bytes(&ctx.memory, addr.checked_add(16)?, 2)
        .and_then(|b| <[u8; 2]>::try_from(b).ok())
        .map(u16::from_le_bytes)?;
    Some(UDate { st, day_of_year })
}

fn write_udate(ctx: &mut Context, addr: u32, ud: UDate) -> bool {
    let Some(doy_addr) = addr.checked_add(16) else {
        return false;
    };
    write_systemtime(ctx, addr, ud.st)
        && crate::guest::write_user(&mut ctx.memory, doy_addr, &ud.day_of_year.to_le_bytes())
}

/// VarDateFromUdateEx (ordinal 319): converts an unpacked `UDATE` to a variant `DATE` (`f64`).
// provenance: wine-informed dlls/oleaut32/variant.c VarDateFromUdateEx
// Wine: dlls/oleaut32/variant.c VarDateFromUdateEx, oleaut32.spec 319 VarDateFromUdateEx
#[win32_derive::dllexport]
pub fn VarDateFromUdateEx(
    ctx: &mut Context,
    pUdateIn: u32,
    lcid: u32,
    dwFlags: u32,
    pDateOut: u32,
) -> u32 {
    if pUdateIn == 0 || pDateOut == 0 {
        return E_INVALIDARG;
    }
    if super::variant::is_non_english_lcid(lcid) {
        crate::faked::faked!(
            kind: "flag",
            "oleaut32",
            "VarDateFromUdateEx: non-English LCID ignored (using Gregorian calendar)"
        );
    }
    if dwFlags & !(VAR_TIMEVALUEONLY | VAR_DATEVALUEONLY) != 0 {
        crate::faked::faked!(
            kind: "flag",
            "oleaut32",
            "VarDateFromUdateEx: unknown dwFlags ignored (only VAR_TIMEVALUEONLY/VAR_DATEVALUEONLY honored)"
        );
    }
    let Some(ud) = read_udate(ctx, pUdateIn) else {
        crate::guest::bad_pointer("VarDateFromUdateEx", pUdateIn);
        return E_INVALIDARG;
    };
    let val = match date_from_udate(ud, dwFlags) {
        Ok(v) => v,
        Err(hr) => return hr,
    };
    if !crate::guest::write_user(&mut ctx.memory, pDateOut, &val.to_bits().to_le_bytes()) {
        crate::guest::bad_pointer("VarDateFromUdateEx", pDateOut);
        return E_INVALIDARG;
    }
    S_OK
}

/// VarDateFromUdateEx by ordinal (319).
// Wine: dlls/oleaut32/oleaut32.spec 319 VarDateFromUdateEx
#[win32_derive::dllexport]
pub fn ordinal319(ctx: &mut Context, pUdateIn: u32, lcid: u32, dwFlags: u32, pDateOut: u32) -> u32 {
    VarDateFromUdateEx(ctx, pUdateIn, lcid, dwFlags, pDateOut)
}

/// VarDateFromUdate (ordinal 330): converts an unpacked `UDATE` to a variant `DATE` using en-US.
// provenance: wine-informed dlls/oleaut32/variant.c VarDateFromUdate
// Wine: dlls/oleaut32/variant.c VarDateFromUdate, oleaut32.spec 330 VarDateFromUdate
#[win32_derive::dllexport]
pub fn VarDateFromUdate(ctx: &mut Context, pUdateIn: u32, dwFlags: u32, pDateOut: u32) -> u32 {
    const LCID_EN_US: u32 = 0x0409;
    VarDateFromUdateEx(ctx, pUdateIn, LCID_EN_US, dwFlags, pDateOut)
}

/// VarDateFromUdate by ordinal (330).
// Wine: dlls/oleaut32/oleaut32.spec 330 VarDateFromUdate
#[win32_derive::dllexport]
pub fn ordinal330(ctx: &mut Context, pUdateIn: u32, dwFlags: u32, pDateOut: u32) -> u32 {
    VarDateFromUdate(ctx, pUdateIn, dwFlags, pDateOut)
}

/// VarUdateFromDate (ordinal 331): unpacks a variant `DATE` (`f64`) into a `UDATE`.
// provenance: wine-informed dlls/oleaut32/variant.c VarUdateFromDate
// Wine: dlls/oleaut32/variant.c VarUdateFromDate, oleaut32.spec 331 VarUdateFromDate
#[win32_derive::dllexport]
pub fn VarUdateFromDate(ctx: &mut Context, dateIn: f64, dwFlags: u32, lpUdate: u32) -> u32 {
    if lpUdate == 0 {
        return E_INVALIDARG;
    }
    if dwFlags != 0 {
        crate::faked::faked!(
            kind: "flag",
            "oleaut32",
            "VarUdateFromDate: dwFlags ignored (calendar flags not implemented)"
        );
    }
    let ud = match udate_from_date(dateIn) {
        Ok(v) => v,
        Err(hr) => return hr,
    };
    if !write_udate(ctx, lpUdate, ud) {
        crate::guest::bad_pointer("VarUdateFromDate", lpUdate);
        return E_INVALIDARG;
    }
    S_OK
}

/// VarUdateFromDate by ordinal (331).
// Wine: dlls/oleaut32/oleaut32.spec 331 VarUdateFromDate
#[win32_derive::dllexport]
pub fn ordinal331(ctx: &mut Context, dateIn: f64, dwFlags: u32, lpUdate: u32) -> u32 {
    VarUdateFromDate(ctx, dateIn, dwFlags, lpUdate)
}

/// SystemTimeToVariantTime (ordinal 184): converts a `SYSTEMTIME` to a variant `DATE`.
/// Returns 1 (TRUE) on success, 0 (FALSE) on invalid date or pointer.
// provenance: wine-informed dlls/oleaut32/variant.c SystemTimeToVariantTime
// Wine: dlls/oleaut32/variant.c SystemTimeToVariantTime, oleaut32.spec 184 SystemTimeToVariantTime
#[win32_derive::dllexport]
pub fn SystemTimeToVariantTime(ctx: &mut Context, lpSt: u32, pDateOut: u32) -> i32 {
    if lpSt == 0 || pDateOut == 0 {
        return 0;
    }
    let Some(st) = read_systemtime(ctx, lpSt) else {
        crate::guest::bad_pointer("SystemTimeToVariantTime", lpSt);
        return 0;
    };
    if st.month > 12 || st.day > 31 || (st.year as i16) < 0 {
        return 0;
    }
    let ud = UDate { st, day_of_year: 0 };
    let Ok(val) = date_from_udate(ud, 0) else {
        return 0;
    };
    if !crate::guest::write_user(&mut ctx.memory, pDateOut, &val.to_bits().to_le_bytes()) {
        crate::guest::bad_pointer("SystemTimeToVariantTime", pDateOut);
        return 0;
    }
    1
}

/// SystemTimeToVariantTime by ordinal (184).
// Wine: dlls/oleaut32/oleaut32.spec 184 SystemTimeToVariantTime
#[win32_derive::dllexport]
pub fn ordinal184(ctx: &mut Context, lpSt: u32, pDateOut: u32) -> i32 {
    SystemTimeToVariantTime(ctx, lpSt, pDateOut)
}

/// VariantTimeToSystemTime (ordinal 185): converts a variant `DATE` into a `SYSTEMTIME`.
/// Returns 1 (TRUE) on success, 0 (FALSE) if out of range or invalid pointer.
// provenance: wine-informed dlls/oleaut32/variant.c VariantTimeToSystemTime
// Wine: dlls/oleaut32/variant.c VariantTimeToSystemTime, oleaut32.spec 185 VariantTimeToSystemTime
#[win32_derive::dllexport]
pub fn VariantTimeToSystemTime(ctx: &mut Context, dateIn: f64, lpSt: u32) -> i32 {
    if lpSt == 0 {
        return 0;
    }
    let Ok(ud) = udate_from_date(dateIn) else {
        return 0;
    };
    if !write_systemtime(ctx, lpSt, ud.st) {
        crate::guest::bad_pointer("VariantTimeToSystemTime", lpSt);
        return 0;
    }
    1
}

/// VariantTimeToSystemTime by ordinal (185).
// Wine: dlls/oleaut32/oleaut32.spec 185 VariantTimeToSystemTime
#[win32_derive::dllexport]
pub fn ordinal185(ctx: &mut Context, dateIn: f64, lpSt: u32) -> i32 {
    VariantTimeToSystemTime(ctx, dateIn, lpSt)
}

/// DosDateTimeToVariantTime (ordinal 14): converts a DOS packed date/time pair to a variant `DATE`.
/// Returns 1 (TRUE) on success, 0 (FALSE) on invalid fields or pointer.
// provenance: wine-informed dlls/oleaut32/variant.c DosDateTimeToVariantTime
// Wine: dlls/oleaut32/variant.c DosDateTimeToVariantTime, oleaut32.spec 14 DosDateTimeToVariantTime
#[win32_derive::dllexport]
pub fn DosDateTimeToVariantTime(
    ctx: &mut Context,
    wDosDate: u16,
    wDosTime: u16,
    pDateOut: u32,
) -> i32 {
    if pDateOut == 0 {
        return 0;
    }
    let year = 1980u16.wrapping_add(wDosDate >> 9);
    let month = (wDosDate >> 5) & 0x0f;
    let day = wDosDate & 0x1f;
    let hour = wDosTime >> 11;
    let minute = (wDosTime >> 5) & 0x3f;
    let second = (wDosTime & 0x1f) << 1;

    if year > 2099 || month > 12 || hour > 23 || minute > 59 || second > 59 {
        return 0;
    }
    let ud = UDate {
        st: SystemTime {
            year,
            month,
            day_of_week: 0,
            day,
            hour,
            minute,
            second,
            milliseconds: 0,
        },
        day_of_year: 0,
    };
    let Ok(val) = date_from_udate(ud, 0) else {
        return 0;
    };
    if !crate::guest::write_user(&mut ctx.memory, pDateOut, &val.to_bits().to_le_bytes()) {
        crate::guest::bad_pointer("DosDateTimeToVariantTime", pDateOut);
        return 0;
    }
    1
}

/// DosDateTimeToVariantTime by ordinal (14).
// Wine: dlls/oleaut32/oleaut32.spec 14 DosDateTimeToVariantTime
#[win32_derive::dllexport]
pub fn ordinal14(ctx: &mut Context, wDosDate: u16, wDosTime: u16, pDateOut: u32) -> i32 {
    DosDateTimeToVariantTime(ctx, wDosDate, wDosTime, pDateOut)
}

/// VariantTimeToDosDateTime (ordinal 13): converts a variant `DATE` into a DOS packed date/time.
/// Returns 1 (TRUE) on success, 0 (FALSE) if out of DOS range (1980..=2099) or invalid pointer.
// provenance: wine-informed dlls/oleaut32/variant.c VariantTimeToDosDateTime
// Wine: dlls/oleaut32/variant.c VariantTimeToDosDateTime, oleaut32.spec 13 VariantTimeToDosDateTime
#[win32_derive::dllexport]
pub fn VariantTimeToDosDateTime(
    ctx: &mut Context,
    dateIn: f64,
    pwDosDate: u32,
    pwDosTime: u32,
) -> i32 {
    if pwDosDate == 0 || pwDosTime == 0 {
        return 0;
    }
    let Ok(ud) = udate_from_date(dateIn) else {
        return 0;
    };
    if !(1980..=2099).contains(&ud.st.year) {
        return 0;
    }
    let dos_date = ud.st.day | (ud.st.month << 5) | (ud.st.year.saturating_sub(1980) << 9);
    let dos_time = (ud.st.second >> 1) | (ud.st.minute << 5) | (ud.st.hour << 11);
    if !crate::guest::write_user(&mut ctx.memory, pwDosDate, &dos_date.to_le_bytes())
        || !crate::guest::write_user(&mut ctx.memory, pwDosTime, &dos_time.to_le_bytes())
    {
        return 0;
    }
    1
}

/// VariantTimeToDosDateTime by ordinal (13).
// Wine: dlls/oleaut32/oleaut32.spec 13 VariantTimeToDosDateTime
#[win32_derive::dllexport]
pub fn ordinal13(ctx: &mut Context, dateIn: f64, pwDosDate: u32, pwDosTime: u32) -> i32 {
    VariantTimeToDosDateTime(ctx, dateIn, pwDosDate, pwDosTime)
}
