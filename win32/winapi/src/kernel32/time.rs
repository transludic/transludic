use runtime::Context;

#[win32_derive::dllexport]
pub fn GetTickCount(_ctx: &mut Context) -> u32 {
    runtime::tsc_resync(); // waits and clock reads: the next rdtsc reads the clock
    (crate::idle::clock_ns() / 1_000_000) as u32 // host().time(), unless the program spins on it
}

/// Timer callbacks (timeSetEvent) would run beside the sleep on their own thread: here the
/// ones that come due run during it (programs check that their timer ticks across a Sleep).
#[win32_derive::dllexport]
pub fn Sleep(ctx: &mut Context, dwMilliseconds: u32) {
    runtime::tsc_resync(); // waits and clock reads: the next rdtsc reads the clock
    if dwMilliseconds == 0 {
        // Give the rest of the time slice to a thread that waits for its turn.
        crate::winmm::run_timers(ctx);
        crate::gil::yield_now();
        return;
    }
    let end = host::host().time().wrapping_add(dwMilliseconds);
    loop {
        crate::winmm::run_timers(ctx);
        let now = host::host().time();
        let left = end.wrapping_sub(now) as i32;
        if left <= 0 {
            break;
        }
        let wait = crate::winmm::next_timer_in(now).map_or(left, |due| due.clamp(1, left));
        crate::gil::blocking(|| host::sleep(std::time::Duration::from_millis(wait as u64)));
    }
}

/// True if another thread ran.
#[win32_derive::dllexport]
pub fn SwitchToThread(_ctx: &mut Context) -> bool {
    crate::gil::yield_now()
}

#[win32_derive::dllexport]
pub fn SleepEx(ctx: &mut Context, dwMilliseconds: u32, _bAlertable: bool) -> u32 {
    Sleep(ctx, dwMilliseconds);
    0
}

#[win32_derive::dllexport]
pub fn GetTimeZoneInformation(ctx: &mut Context, lpTimeZoneInformation: crate::Ptr<u8>) -> u32 /* TIME_ZONE_ID */
{
    // TIME_ZONE_INFORMATION is 172 bytes: only the bias (UTC = local + bias, in minutes), as
    // GetLocalTime uses it; no names or daylight saving rules.
    ctx.memory[lpTimeZoneInformation.addr..][..172].fill(0);
    ctx.memory
        .write::<i32>(lpTimeZoneInformation.addr, -host::wall_clock().1);
    0 // TIME_ZONE_ID_UNKNOWN
}

#[win32_derive::dllexport]
pub fn FileTimeToLocalFileTime(
    ctx: &mut Context,
    lpFileTime: crate::Ptr<u64>,
    lpLocalFileTime: crate::Ptr<u64>,
) -> bool {
    let time = lpFileTime.read(&ctx.memory).unwrap_or(0);
    lpLocalFileTime.write(&mut ctx.memory, time).is_some()
}

#[win32_derive::dllexport]
pub fn FileTimeToSystemTime(
    ctx: &mut Context,
    _lpFileTime: crate::Ptr<u64>,
    lpSystemTime: crate::Ptr<u8>,
) -> bool {
    // SYSTEMTIME is 16 bytes; the game only shows these values incidentally.
    ctx.memory[lpSystemTime.addr..][..16].fill(0);
    true
}

/// Millisecond-resolution performance counter backed by the host clock.
#[win32_derive::dllexport]
pub fn QueryPerformanceCounter(ctx: &mut Context, lpPerformanceCount: crate::Ptr<u64>) -> bool {
    runtime::tsc_resync(); // waits and clock reads: the next rdtsc reads the clock
    let now = crate::idle::clock_ns() / 1_000_000; // host().time(), unless the program spins on it
    lpPerformanceCount.write(&mut ctx.memory, now).unwrap();
    true
}

#[win32_derive::dllexport]
pub fn QueryPerformanceFrequency(ctx: &mut Context, lpFrequency: crate::Ptr<u64>) -> bool {
    lpFrequency.write(&mut ctx.memory, 1000).unwrap();
    true
}

/// FILETIME units (100 ns) from 1601-01-01 to 1970-01-01.
const UNIX_EPOCH_FILETIME: i64 = 116_444_736_000_000_000;

/// (year, month, day) for days since 1970-01-01 (Howard Hinnant's civil_from_days).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + (month <= 2) as i64, month, day)
}

/// Days since 1970-01-01 for a date (days_from_civil).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// The MS-DOS date and time (two-second steps, 1980 to 2107) of a FILETIME, clamped to that range.
fn dos_date_time(filetime: u64) -> (u16, u16) {
    let secs = (filetime as i64 - UNIX_EPOCH_FILETIME).div_euclid(10_000_000);
    let (y, m, d) = civil_from_days(secs.div_euclid(86400));
    let rem = secs.rem_euclid(86400);
    if y < 1980 {
        return (1 << 5 | 1, 0); // 1980-01-01 00:00:00
    }
    if y > 2107 {
        return (127 << 9 | 12 << 5 | 31, 23 << 11 | 59 << 5 | 29); // 2107-12-31 23:59:58
    }
    let date = ((y - 1980) << 9 | m << 5 | d) as u16;
    let time = ((rem / 3600) << 11 | (rem / 60 % 60) << 5 | (rem % 60) / 2) as u16;
    (date, time)
}

/// Windows fails for a time outside the MS-DOS range; here it reads as the nearest end of it
/// instead, since the file times this kernel32 reports are zero (1601): Red Alert's Load
/// Mission list converts each save's time.
#[win32_derive::dllexport]
pub fn FileTimeToDosDateTime(
    ctx: &mut Context,
    lpFileTime: crate::Ptr<u64>,
    lpFatDate: crate::Ptr<u16>,
    lpFatTime: crate::Ptr<u16>,
) -> bool {
    let Some(filetime) = lpFileTime.read(&ctx.memory) else {
        return false;
    };
    let (date, time) = dos_date_time(filetime);
    lpFatDate.write(&mut ctx.memory, date).is_some()
        && lpFatTime.write(&mut ctx.memory, time).is_some()
}

#[win32_derive::dllexport]
pub fn DosDateTimeToFileTime(
    ctx: &mut Context,
    wFatDate: u32,
    wFatTime: u32,
    lpFileTime: crate::Ptr<u64>,
) -> bool {
    let (date, time) = (wFatDate as i64 & 0xffff, wFatTime as i64 & 0xffff);
    let days = days_from_civil(
        1980 + (date >> 9),
        (date >> 5 & 15).max(1),
        (date & 31).max(1),
    );
    let secs = days * 86400 + (time >> 11) * 3600 + (time >> 5 & 63) * 60 + (time & 31) * 2;
    let filetime = (secs * 10_000_000 + UNIX_EPOCH_FILETIME) as u64;
    lpFileTime.write(&mut ctx.memory, filetime).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dos_times() {
        // 2026-12-03 12:34:56 UTC
        let secs = days_from_civil(2026, 12, 3) * 86400 + 12 * 3600 + 34 * 60 + 56;
        let ft = (secs * 10_000_000 + UNIX_EPOCH_FILETIME) as u64;
        let (date, time) = dos_date_time(ft);
        assert_eq!((date >> 9, date >> 5 & 15, date & 31), (46, 12, 3));
        assert_eq!((time >> 11, time >> 5 & 63, time & 31), (12, 34, 28));
        assert_eq!(dos_date_time(0), (0x21, 0));
        assert_eq!(civil_from_days(days_from_civil(1980, 1, 1)), (1980, 1, 1));
        assert_eq!(civil_from_days(0), (1970, 1, 1));
    }
}
