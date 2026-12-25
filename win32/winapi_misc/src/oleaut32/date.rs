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
/// Days between OLE epoch (1899-12-30) and Unix epoch (1970-01-01).
const OLE_TO_UNIX_DAYS: i32 = 25_569;
/// Days between civil epoch 0000-03-01 and Unix epoch 1970-01-01 (Hinnant civil calendar).
const CIVIL_TO_UNIX_DAYS: i32 = 719_468;

const DAYS_IN_MONTH: [i32; 13] = [0, 31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
const CUMULATIVE_DAYS: [u16; 13] = [0, 0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];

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

fn is_leap_year(y: i32) -> bool {
    (y.wrapping_rem(4) == 0) && ((y.wrapping_rem(100) != 0) || (y.wrapping_rem(400) == 0))
}

fn days_in_month(year: i32, month: i32) -> i32 {
    if month == 2 && is_leap_year(year) {
        29
    } else {
        DAYS_IN_MONTH
            .get(usize::try_from(month).unwrap_or(0))
            .copied()
            .unwrap_or(31)
    }
}

/// Convert an OLE day count (days since 1899-12-30) to Gregorian `(year, month, day)` using
/// Howard Hinnant's proleptic Gregorian civil calendar conversion.
fn civil_from_ole_days(ole_days: i32) -> (u16, u16, u16) {
    let z = ole_days
        .wrapping_sub(OLE_TO_UNIX_DAYS)
        .wrapping_add(CIVIL_TO_UNIX_DAYS);
    let era = if z >= 0 {
        z.wrapping_div(146_097)
    } else {
        z.wrapping_sub(146_096).wrapping_div(146_097)
    };
    let doe = z.wrapping_sub(era.wrapping_mul(146_097));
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
    (year as u16, m as u16, d as u16)
}

/// Convert Gregorian `(year, month, day)` to an OLE day count (days since 1899-12-30) using
/// Howard Hinnant's proleptic Gregorian civil calendar conversion.
fn ole_days_from_civil(year: i32, month: i32, day: i32) -> i32 {
    let y = if month <= 2 {
        year.wrapping_sub(1)
    } else {
        year
    };
    let era = if y >= 0 {
        y.wrapping_div(400)
    } else {
        y.wrapping_sub(399).wrapping_div(400)
    };
    let yoe = y.wrapping_sub(era.wrapping_mul(400));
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

/// Normalize out-of-range fields in `ud` by rolling seconds/minutes/hours/days/months/years.
// Wine: dlls/oleaut32/variant.c VARIANT_RollUdate
fn roll_udate(ud: &mut UDate) -> Result<(), u32> {
    let mut year = i32::from(ud.st.year as i16);
    let mut month = i32::from(ud.st.month as i16);
    let mut day = i32::from(ud.st.day as i16);
    let mut hour = i32::from(ud.st.hour as i16);
    let mut minute = i32::from(ud.st.minute as i16);
    let mut second = i32::from(ud.st.second as i16);

    if !(-9999..=9999).contains(&year) {
        return Err(E_INVALIDARG);
    }
    if (0..=49).contains(&year) {
        year = year.wrapping_add(2000);
    } else if (50..=99).contains(&year) {
        year = year.wrapping_add(1900);
    }

    minute = minute.wrapping_add(second.wrapping_div(60));
    second = second.wrapping_rem(60);
    hour = hour.wrapping_add(minute.wrapping_div(60));
    minute = minute.wrapping_rem(60);
    day = day.wrapping_add(hour.wrapping_div(24));
    hour = hour.wrapping_rem(24);
    year = year.wrapping_add(month.wrapping_div(12));
    month = month.wrapping_rem(12);
    if month <= 0 {
        month = month.wrapping_add(12);
        year = year.wrapping_sub(1);
    }

    let mut guard = 0u32;
    while day > days_in_month(year, month) {
        if guard > 40_000 {
            return Err(E_INVALIDARG);
        }
        guard = guard.saturating_add(1);
        day = day.wrapping_sub(days_in_month(year, month));
        month = month.wrapping_add(1);
        if month > 12 {
            month = 1;
            year = year.wrapping_add(1);
        }
    }
    while day <= 0 {
        if guard > 80_000 {
            return Err(E_INVALIDARG);
        }
        guard = guard.saturating_add(1);
        month = month.wrapping_sub(1);
        if month <= 0 {
            month = month.wrapping_add(12);
            year = year.wrapping_sub(1);
        }
        day = day.wrapping_add(days_in_month(year, month));
    }

    if second < 0 {
        second = second.wrapping_add(60);
        minute = minute.wrapping_sub(1);
    }
    if minute < 0 {
        minute = minute.wrapping_add(60);
        hour = hour.wrapping_sub(1);
    }
    if hour < 0 {
        hour = hour.wrapping_add(24);
        day = day.wrapping_sub(1);
    }
    if year <= 0 {
        year = year.wrapping_add(2000);
    }

    ud.st.year = year as u16;
    ud.st.month = month as u16;
    ud.st.day = day as u16;
    ud.st.hour = hour as u16;
    ud.st.minute = minute as u16;
    ud.st.second = second as u16;
    Ok(())
}

pub(super) fn date_from_udate(ud_in: UDate, flags: u32) -> Result<f64, u32> {
    let mut ud = ud_in;
    roll_udate(&mut ud)?;

    let mut date_val = 0.0f64;
    if flags & VAR_TIMEVALUEONLY == 0 {
        let days = ole_days_from_civil(
            i32::from(ud.st.year as i16),
            i32::from(ud.st.month as i16),
            i32::from(ud.st.day as i16),
        );
        date_val = f64::from(days);
    }

    if (flags & VAR_TIMEVALUEONLY != 0) || (flags & VAR_DATEVALUEONLY == 0) {
        let sign = if date_val < 0.0 { -1.0 } else { 1.0 };
        date_val += f64::from(ud.st.hour) / 24.0 * sign;
        date_val += f64::from(ud.st.minute) / 1440.0 * sign;
        date_val += f64::from(ud.st.second) / 86_400.0 * sign;
    }
    Ok(date_val)
}

pub(super) fn udate_from_date(date_in: f64) -> Result<UDate, u32> {
    if !(date_in > (DATE_MIN - 1.0) && date_in < (DATE_MAX + 1.0)) {
        return Err(E_INVALIDARG);
    }

    let date_part = if date_in < 0.0 {
        date_in.ceil()
    } else {
        date_in.floor()
    };
    let mut time_part = (date_in - date_part).abs() + 0.00000000001;
    if time_part >= 1.0 {
        time_part -= 0.00000000001;
    }

    let (year, month, day) = civil_from_ole_days(date_in as i32);

    let week_f = (date_part + 1.5) / 7.0;
    let raw_dow = ((week_f - week_f.floor()) * 7.0) as u16;
    let day_of_week = match raw_dow {
        0 => 5,
        1 => 6,
        d => d.wrapping_sub(2),
    };

    let leap_adj = if month > 2 && is_leap_year(i32::from(year)) {
        1u16
    } else {
        0u16
    };
    let cum = CUMULATIVE_DAYS
        .get(usize::from(month))
        .copied()
        .unwrap_or(0);
    let day_of_year = leap_adj.wrapping_add(cum).wrapping_add(day);

    time_part *= 24.0;
    let hour = time_part as u16;
    time_part -= f64::from(hour);
    time_part *= 60.0;
    let minute = time_part as u16;
    time_part -= f64::from(minute);
    time_part *= 60.0;
    let second = time_part as u16;
    time_part -= f64::from(second);

    let mut ud = UDate {
        st: SystemTime {
            year,
            month,
            day_of_week,
            day,
            hour,
            minute,
            second,
            milliseconds: 0,
        },
        day_of_year,
    };

    if (date_in < DATE_MAX || hour != 23 || minute != 59 || second != 59) && time_part > 0.5 {
        if ud.st.second < 59 {
            ud.st.second = ud.st.second.saturating_add(1);
        } else {
            ud.st.second = 0;
            if ud.st.minute < 59 {
                ud.st.minute = ud.st.minute.saturating_add(1);
            } else {
                ud.st.minute = 0;
                if ud.st.hour < 23 {
                    ud.st.hour = ud.st.hour.saturating_add(1);
                } else {
                    ud.st.hour = 0;
                    ud.st.day = ud.st.day.saturating_add(1);
                    if ud.st.day > 28 {
                        let _ = roll_udate(&mut ud);
                    }
                }
            }
        }
    }

    Ok(ud)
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
    _lcid: u32,
    dwFlags: u32,
    pDateOut: u32,
) -> u32 {
    if pUdateIn == 0 || pDateOut == 0 {
        return E_INVALIDARG;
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
pub fn VarUdateFromDate(ctx: &mut Context, dateIn: f64, _dwFlags: u32, lpUdate: u32) -> u32 {
    if lpUdate == 0 {
        return E_INVALIDARG;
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
