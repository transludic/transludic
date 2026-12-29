// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)
use runtime::Context;

// Wine: dlls/kernelbase/sync.c GetTickCount
// Lock-free in parallel mode (nolock, issue 2011): host clock, thread-local idle state,
// and self-locked `ddraw::flush_held_presents`.
#[win32_derive::dllexport(nolock)]
pub fn GetTickCount(ctx: &mut Context) -> u32 {
    crate::ddraw::flush_held_presents(&mut ctx.memory, true); // (a held primary write, when due)
    if crate::kernel32::sync::LOCK_YIELD.2 {
        crate::gil::yield_now(); // a thread spinning on the clock should let a waiter run
    }
    runtime::tsc_resync(); // waits and clock reads: the next rdtsc reads the clock
    (crate::idle::clock_ns() / 1_000_000) as u32 // host().time(), unless the program spins on it
}

/// Timer callbacks (timeSetEvent) would run beside the sleep on their own thread: here the
/// ones that come due run during it (programs check that their timer ticks across a Sleep).
/// Not while this thread holds a lock, which the callback's own thread would wait for: here it
/// would enter it recursively (see winmm's on_interrupt).
// Wine: dlls/kernelbase/sync.c Sleep
#[win32_derive::dllexport]
pub fn Sleep(ctx: &mut Context, dwMilliseconds: u32) {
    sleep_unless(ctx, dwMilliseconds, None);
}

/// Sleep, which a wait of winapi's own also ends early once `ended` says so: asked at each
/// gil::signal (MsgWaitForMultipleObjects' naps, which a posted message ends). `ended` isn't
/// asked for 0 or INFINITE.
pub(crate) fn sleep_unless(
    ctx: &mut Context,
    dwMilliseconds: u32,
    ended: Option<&dyn Fn() -> bool>,
) {
    runtime::tsc_resync(); // waits and clock reads: the next rdtsc reads the clock
    crate::ddraw::flush_held_presents(&mut ctx.memory, false); // (a held primary write shows)
    if ctx.thread_id == 1 {
        crate::idle::main_heartbeat(); // (the page's stall check: the main thread waits, not stuck)
    }
    let timers = !crate::kernel32::in_critical_section();
    if dwMilliseconds == 0 {
        // Give the rest of the time slice to a thread that waits for its turn.
        if timers {
            crate::winmm::run_timers(ctx);
        }
        // Nothing else ran: a loop of these spins (idle.rs yielded: after a while, a short sleep).
        if !crate::gil::yield_now() {
            crate::idle::yielded(ctx);
        }
        vbench_after_sleep(ctx, 0);
        return;
    }
    // INFINITE never returns (Wine: Sleep -> SleepEx -> NtDelayExecution with no timeout). The
    // time left is counted from the start in unsigned milliseconds, so a wait of 2^31 ms or
    // more isn't read as already over (issue 1127).
    const INFINITE: u32 = 0xffff_ffff;
    // Each wait at most this long, so a wait's own end time never wraps the 32-bit clock.
    const CHUNK: u32 = 1 << 30;
    let start = host::host().time();
    loop {
        // Whether this thread could run the due timers (another thread's pass may hold them).
        let ran = !timers || crate::winmm::run_timers(ctx);
        let now = host::host().time();
        if dwMilliseconds == INFINITE {
            // No deadline at all (a chain of long timed waits would let parked mode's idle
            // turn advance the virtual clock to each deadline): woken only to run a due
            // winmm timer, then waiting again.
            let due = || {
                timers
                    .then(|| crate::winmm::next_timer_in(host::host().time()))
                    .flatten()
            };
            // A due timer this thread couldn't run (another thread's pass holds them, or a
            // callback is running): wait_until would return at once, so this loop would spin
            // with the turn held. Sleep a millisecond instead (the turn handed over), as a timed
            // Sleep's wait does (reviews of 4cb25af6 and 4a2e02bb). A timer that came due
            // during a pass this thread ran is run at once on the next pass.
            if !ran && due().is_some_and(|d| d <= 0) {
                crate::gil::sleep(1);
                continue;
            }
            crate::gil::wait_until(
                None,
                || due().is_some_and(|d| d <= 0).then_some(()),
                || due().map(|d| d.max(0) as u32),
            );
            continue;
        }
        let elapsed = now.wrapping_sub(start);
        let left = if elapsed >= dwMilliseconds {
            break;
        } else {
            dwMilliseconds.wrapping_sub(elapsed).min(CHUNK)
        };
        let next = if timers {
            crate::winmm::next_timer_in(now)
        } else {
            None
        };
        let wait = next.map_or(left, |due| (due.max(1) as u32).min(left));
        match ended {
            // (Not under the virtual clock: it moves through host::sleep, and with other threads
            // and no deterministic turns a signalled wait's time would never run out.)
            Some(ended) if !host::vclock::on() => {
                let end = host::host().time().wrapping_add(wait);
                if crate::gil::wait_until(Some(end), || ended().then_some(()), || None).is_some() {
                    break;
                }
            }
            _ => crate::gil::sleep(wait),
        }
    }
    vbench_after_sleep(ctx, dwMilliseconds);
    crate::bot::tick();
}

/// True if another thread ran. A loop of these with nothing else to run sleeps a little after a
/// while (idle.rs yielded), as Sleep(0)'s does.
// Wine: dlls/kernelbase/thread.c SwitchToThread -> NtYieldExecution
#[win32_derive::dllexport]
pub fn SwitchToThread(ctx: &mut Context) -> bool {
    let ran = crate::gil::yield_now();
    if !ran {
        crate::idle::yielded(ctx);
    }
    ran
}

#[win32_derive::dllexport]
pub fn GetTimeZoneInformation(ctx: &mut Context, lpTimeZoneInformation: crate::Ptr<u8>) -> u32 /* TIME_ZONE_ID */
{
    // TIME_ZONE_INFORMATION is 172 bytes: only the bias (UTC = local + bias, in minutes), as
    // GetLocalTime uses it; no names or daylight saving rules.
    // Wine: dlls/kernelbase/locale.c GetTimeZoneInformation stores the structure (a bad pointer
    // faults: guest::bad_pointer, TIME_ZONE_ID_INVALID).
    let mut info = [0u8; 172];
    // Bias (UTC = local + bias, in minutes) first.
    for (d, s) in info
        .iter_mut()
        .zip(host::wall_clock().1.wrapping_neg().to_le_bytes())
    {
        *d = s;
    }
    if !crate::guest::write_bytes(&mut ctx.memory, lpTimeZoneInformation.addr, &info) {
        crate::guest::bad_pointer("GetTimeZoneInformation", lpTimeZoneInformation.addr);
        return 0xffff_ffff; // TIME_ZONE_ID_INVALID
    }
    0 // TIME_ZONE_ID_UNKNOWN
}

/// A FILETIME moved by `minutes` (FILETIME counts 100 ns units).
pub fn shift_filetime(ft: u64, minutes: i32) -> u64 {
    ft.wrapping_add_signed(minutes as i64 * 600_000_000)
}

/// The parts of a TIME_ZONE_INFORMATION that say what time it is there (winnt.h: Bias +0,
/// StandardDate +68, StandardBias +84, DaylightDate +152, DaylightBias +168, 172 bytes; a bias
/// is minutes, UTC = local time + bias).
struct TimeZone {
    bias: i64,
    standard_date: [u16; 8],
    standard_bias: i64,
    daylight_date: [u16; 8],
    daylight_bias: i64,
}

/// FILETIME units in a minute and in a day.
const FT_MINUTE: i64 = 600_000_000;
const FT_DAY: i64 = 24 * 60 * FT_MINUTE;
/// Days from 1601-01-01 to 1970-01-01.
const DAYS_1601_TO_1970: i64 = 134_774;

impl TimeZone {
    /// The zone at `at`, or None for a pointer that isn't readable.
    fn read(ctx: &Context, at: u32) -> Option<Self> {
        let info = crate::guest::bytes(&ctx.memory, at, 172)?;
        let long = |at: usize| {
            let b = info.get(at..).and_then(|b| b.first_chunk::<4>().copied());
            i64::from(i32::from_le_bytes(b.unwrap_or_default()))
        };
        let date = |at: usize| {
            std::array::from_fn(|i| {
                let from = at.saturating_add(i.saturating_mul(2));
                let b = info.get(from..).and_then(|b| b.first_chunk::<2>().copied());
                u16::from_le_bytes(b.unwrap_or_default())
            })
        };
        Some(TimeZone {
            bias: long(0),
            standard_date: date(68),
            standard_bias: long(84),
            daylight_date: date(152),
            daylight_bias: long(168),
        })
    }

    /// The bias in force at `utc` (a FILETIME), or None for a change date that names none.
    fn bias_at(&self, utc: i64) -> Option<i64> {
        // wMonth 0: no change date. Without both there is no daylight time, and the standard
        // and daylight biases aren't used (Microsoft's "TIME_ZONE_INFORMATION structure").
        if self.standard_date[1] == 0 || self.daylight_date[1] == 0 {
            return Some(self.bias);
        }
        let standard = self.bias.saturating_add(self.standard_bias);
        let daylight = self.bias.saturating_add(self.daylight_bias);
        // The changes are those of the year of the local standard time.
        let after = |t: i64, bias: i64| t.saturating_add(bias.saturating_mul(FT_MINUTE));
        let local = utc.saturating_sub(standard.saturating_mul(FT_MINUTE));
        let days = local.div_euclid(FT_DAY);
        let (year, ..) = civil_from_days(days.saturating_sub(DAYS_1601_TO_1970));
        // Each date is in the local time in force before its change.
        let to_daylight = change_in(self.daylight_date, year)?.map(|t| after(t, standard));
        let to_standard = change_in(self.standard_date, year)?.map(|t| after(t, daylight));
        let summer = match (to_daylight, to_standard) {
            (Some(start), Some(end)) if start < end => (start..end).contains(&utc),
            // The southern hemisphere: daylight time spans the new year.
            (Some(start), Some(end)) => utc >= start || utc < end,
            _ => false,
        };
        Some(if summer { daylight } else { standard })
    }
}

/// The local time (as a FILETIME) a TIME_ZONE_INFORMATION's change date names in `year`:
/// with wYear 0, the wDay'th (5: the last) wDayOfWeek of wMonth at the time given; else that
/// one date, so no change in another year. None for a date that names none.
fn change_in(date: [u16; 8], year: i64) -> Option<Option<i64>> {
    let [y, month, weekday, week, hour, minute, second, ms] = date;
    if y != 0 {
        let at = checked_filetime(date)?;
        return Some((i64::from(y) == year).then_some(at as i64));
    }
    if month == 0 || !(1..=5).contains(&week) || weekday > 6 {
        return None;
    }
    // A month past December is no error: its change comes after all of the year (probe/k32ex.c).
    if month > 12 {
        let new_year = days_from_civil(year.saturating_add(1), 1, 1);
        let end = new_year.saturating_add(DAYS_1601_TO_1970);
        return Some(Some(end.saturating_mul(FT_DAY)));
    }
    let m = i64::from(month);
    let first = days_from_civil(year, m, 1);
    let next_month = m.rem_euclid(12).saturating_add(1);
    let next = days_from_civil(year.saturating_add(m.div_euclid(12)), next_month, 1);
    // (1970-01-01 was a Thursday, 4 with Sunday 0.)
    let first_weekday = first.saturating_add(4).rem_euclid(7);
    let to_weekday = i64::from(weekday)
        .saturating_sub(first_weekday)
        .rem_euclid(7);
    let weeks = i64::from(week.saturating_sub(1)).saturating_mul(7);
    let mut day = to_weekday.saturating_add(weeks).saturating_add(1);
    if day > next.saturating_sub(first) {
        day = day.saturating_sub(7);
    }
    let year = u16::try_from(year).ok()?;
    let at = checked_filetime([year, month, 0, day as u16, hour, minute, second, ms])?;
    Some(Some(at as i64))
}

/// The SYSTEMTIME fields of a FILETIME, or None before 1601 or after its last year.
fn system_time_fields(ft: i64) -> Option<[u16; 8]> {
    if ft < 0 {
        return None;
    }
    let days = ft.div_euclid(FT_DAY).saturating_sub(DAYS_1601_TO_1970);
    let (y, m, d) = civil_from_days(days);
    if y > 30827 {
        return None;
    }
    // (ft isn't negative here.)
    let ms = ft.rem_euclid(FT_DAY).div_euclid(10_000);
    Some(
        [
            y,
            m,
            days.saturating_add(4).rem_euclid(7),
            d,
            ms.div_euclid(3_600_000),
            ms.div_euclid(60_000).rem_euclid(60),
            ms.div_euclid(1000).rem_euclid(60),
            ms.rem_euclid(1000),
        ]
        .map(|v| v as u16),
    )
}

/// SystemTimeToTzSpecificLocalTime (Microsoft's page of that name): the local time in a zone
/// for a UTC SYSTEMTIME. NULL for the zone is the current one, which here is the host's
/// offset of now, as GetTimeZoneInformation gives it. The errors are probe/k32ex.c's (for
/// NULL times, where that run faults, there is no source); the
/// values around the changes, Wine's kernel32 tests time.c.
#[win32_derive::dllexport]
pub fn SystemTimeToTzSpecificLocalTime(
    ctx: &mut Context,
    lpTimeZoneInformation: u32,
    lpUniversalTime: u32,
    lpLocalTime: u32,
) -> bool {
    let invalid = || {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        false
    };
    if lpUniversalTime == 0 || lpLocalTime == 0 {
        return invalid();
    }
    let Some(utc) = checked_filetime(read_system_time(ctx, lpUniversalTime)) else {
        return invalid();
    };
    let utc = utc as i64;
    let bias = if lpTimeZoneInformation == 0 {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "SystemTimeToTzSpecificLocalTime(NULL zone): the current zone has no daylight saving rules here, so a date of another season gets today's offset"
        );
        i64::from(host::wall_clock().1).saturating_neg()
    } else {
        let Some(zone) = TimeZone::read(ctx, lpTimeZoneInformation) else {
            crate::guest::bad_pointer("SystemTimeToTzSpecificLocalTime", lpTimeZoneInformation);
            return false;
        };
        let Some(bias) = zone.bias_at(utc) else {
            return invalid();
        };
        bias
    };
    let Some(local) = system_time_fields(utc.saturating_sub(bias.saturating_mul(FT_MINUTE))) else {
        return invalid();
    };
    let bytes: Vec<u8> = local.iter().flat_map(|v| v.to_le_bytes()).collect();
    if !crate::guest::write_bytes(&mut ctx.memory, lpLocalTime, &bytes) {
        crate::guest::bad_pointer("SystemTimeToTzSpecificLocalTime", lpLocalTime);
        return false;
    }
    true
}

/// UTC to local time, with the host's offset (host::wall_clock), as GetLocalTime and
/// GetTimeZoneInformation have it.
#[win32_derive::dllexport]
pub fn FileTimeToLocalFileTime(
    ctx: &mut Context,
    lpFileTime: crate::Ptr<u64>,
    lpLocalFileTime: crate::Ptr<u64>,
) -> bool {
    let time = lpFileTime.read(&ctx.memory).unwrap_or(0);
    let local = shift_filetime(time, host::wall_clock().1);
    lpLocalFileTime.write(&mut ctx.memory, local).is_some()
}

/// FileTimeToSystemTime: the date and time a FILETIME names (UTC, to the millisecond); a
/// negative one (the top bit set) is ERROR_INVALID_PARAMETER.
// provenance: wine-informed dlls/kernelbase/file.c FileTimeToSystemTime
#[win32_derive::dllexport]
pub fn FileTimeToSystemTime(
    ctx: &mut Context,
    lpFileTime: crate::Ptr<u64>,
    lpSystemTime: crate::Ptr<u8>,
) -> bool {
    let Some(ft) = lpFileTime.read(&ctx.memory) else {
        crate::guest::bad_pointer("FileTimeToSystemTime", lpFileTime.addr);
        return false;
    };
    // Wine: li->QuadPart < 0 is ERROR_INVALID_PARAMETER (kernel32 tests time.c 401-407).
    let Ok(ft) = i64::try_from(ft) else {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    };
    let ms_total = ft.div_euclid(10_000).saturating_sub(UNIX_EPOCH_MS);
    let secs = ms_total.div_euclid(1000);
    let days = secs.div_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    let rem = secs.rem_euclid(86400);
    // 1970-01-01 was a Thursday (4; Sunday is 0).
    let dow = days.saturating_add(4).rem_euclid(7);
    let fields = [
        y,
        m,
        dow,
        d,
        rem.wrapping_div(3600),
        rem.wrapping_div(60).wrapping_rem(60),
        rem.wrapping_rem(60),
        ms_total.rem_euclid(1000),
    ];
    let bytes: Vec<u8> = fields
        .iter()
        .flat_map(|&v| (v as u16).to_le_bytes())
        .collect();
    // Wine: it stores *systime (a bad pointer faults: guest::bad_pointer).
    if !crate::guest::write_bytes(&mut ctx.memory, lpSystemTime.addr, &bytes) {
        crate::guest::bad_pointer("FileTimeToSystemTime", lpSystemTime.addr);
        return false;
    }
    true
}

/// The performance counter's rate: the 8254 PIT's 1.193182 MHz, Windows 9x's and the NT
/// uniprocessor HAL's QueryPerformanceFrequency (later Windows: 3.579545 MHz ACPI, the TSC,
/// then 10 MHz, as Wine's TICKSPERSEC). Release-era Windows' lowest rate: a program's 32-bit
/// tick maths has the most room, and 1 ms is more than 1000 ticks (issue 1856: it was 1 kHz,
/// so frame timers measuring a few ms read 0 or 1 tick).
/// The value: the PIT's input clock is the PC's 14.31818 MHz crystal (4 x the NTSC colour
/// subcarrier, 315/88 MHz, so exactly 315/22 MHz) divided by 12, 1193181.8 Hz, rounded to
/// 1193182. 1193180 (Wine's dlls/krnl386.exe16/ioports.c Beep divisor, much DOS-era code) is
/// the same clock truncated to 1.19318 MHz; the two differ by 2 ppm.
pub(crate) const QPC_FREQUENCY: u64 = 1_193_182;

/// Performance counter ticks (QPC_FREQUENCY per second) in `ns` nanoseconds of host time.
pub(crate) fn qpc_ticks(ns: u64) -> u64 {
    // (u64 * 21 bits fits in u128: saturating_mul never saturates.)
    u128::from(ns)
        .saturating_mul(u128::from(QPC_FREQUENCY))
        .checked_div(1_000_000_000)
        .unwrap_or(0) as u64
}

/// The performance counter, QPC_FREQUENCY ticks per second of the host's monotonic clock.
// Wine: dlls/ntdll/time.c RtlQueryPerformanceCounter -> NtQueryPerformanceCounter (a monotonic
// counter at the frequency RtlQueryPerformanceFrequency gives).
// Lock-free in parallel mode (nolock, issue 2011): host clock, thread-local idle state,
// and self-locked `ddraw::flush_held_presents`.
#[win32_derive::dllexport(nolock)]
pub fn QueryPerformanceCounter(ctx: &mut Context, lpPerformanceCount: crate::Ptr<u64>) -> bool {
    crate::ddraw::flush_held_presents(&mut ctx.memory, true); // (a held primary write, when due)
    if crate::kernel32::sync::LOCK_YIELD.2 {
        crate::gil::yield_now(); // a thread spinning on the clock should let a waiter run
    }
    runtime::tsc_resync(); // waits and clock reads: the next rdtsc reads the clock
    let now = qpc_ticks(crate::idle::clock_ns()); // host().time(), unless the program spins on it
    // Wine: dlls/ntdll/time.c RtlQueryPerformanceCounter -> NtQueryPerformanceCounter stores *counter (a bad pointer faults:
    // guest::bad_pointer).
    if lpPerformanceCount.write(&mut ctx.memory, now).is_none() {
        crate::guest::bad_pointer("QueryPerformanceCounter", lpPerformanceCount.addr);
        return false;
    }
    true
}

// Lock-free in parallel mode (nolock, issue 2011): constant frequency written to caller buffer.
#[win32_derive::dllexport(nolock)]
pub fn QueryPerformanceFrequency(ctx: &mut Context, lpFrequency: crate::Ptr<u64>) -> bool {
    // Wine: dlls/ntdll/time.c RtlQueryPerformanceFrequency stores *frequency (a bad pointer faults).
    if lpFrequency.write(&mut ctx.memory, QPC_FREQUENCY).is_none() {
        crate::guest::bad_pointer("QueryPerformanceFrequency", lpFrequency.addr);
        return false;
    }
    true
}

/// FILETIME units (100 ns) from 1601-01-01 to 1970-01-01.
const UNIX_EPOCH_FILETIME: i64 = 116_444_736_000_000_000;
/// The same, in milliseconds.
const UNIX_EPOCH_MS: i64 = 11_644_473_600_000;

// provenance-begin: other-LicenseRef-PublicDomain Howard Hinnant, "chrono-Compatible Low-Level Date Algorithms" (howardhinnant.github.io/date_algorithms.html: "Consider these donated to the public domain.") civil_from_days, days_from_civil (LicenseRef-PublicDomain)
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
// provenance-end

/// The MS-DOS date and time (two-second steps, 1980 to 2107) of a FILETIME, clamped to that range.
pub(super) fn dos_date_time(filetime: u64) -> (u16, u16) {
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

/// Strict MS-DOS date and time conversion (1980..=2107), rounding UP to the next 2-second
/// boundary as Windows' FileTimeToDosDateTime does (kernel32 tests time.c 960-1045).
// Wine: dlls/kernelbase/locale.c FileTimeToDosDateTime
fn try_dos_date_time(filetime: u64) -> Option<(u16, u16)> {
    // Round up to the next 2-second (20_000_000 * 100ns) boundary.
    let rounded = filetime.checked_add(19_999_999)?;
    let ft_i64 = i64::try_from(rounded).ok()?;
    let secs = ft_i64
        .checked_sub(UNIX_EPOCH_FILETIME)?
        .div_euclid(10_000_000);
    let (y, m, d) = civil_from_days(secs.div_euclid(86400));
    if !(1980..=2107).contains(&y) {
        return None;
    }
    let rem = secs.rem_euclid(86400);
    let date = ((y.saturating_sub(1980)) << 9 | m << 5 | d) as u16;
    let hours = rem.checked_div(3600).unwrap_or(0);
    let mins = rem
        .checked_div(60)
        .unwrap_or(0)
        .checked_rem(60)
        .unwrap_or(0);
    let secs2 = rem.checked_rem(60).unwrap_or(0) >> 1;
    let time = (hours << 11 | mins << 5 | secs2) as u16;
    Some((date, time))
}

/// FileTimeToDosDateTime: converts a FILETIME in 1980..=2107 to DOS date/time (rounded up to
/// 2-second resolution). NULL out pointers or out-of-range times fail with
/// ERROR_INVALID_PARAMETER.
// Wine: dlls/kernelbase/locale.c FileTimeToDosDateTime
#[win32_derive::dllexport]
pub fn FileTimeToDosDateTime(
    ctx: &mut Context,
    lpFileTime: crate::Ptr<u64>,
    lpFatDate: crate::Ptr<u16>,
    lpFatTime: crate::Ptr<u16>,
) -> bool {
    if lpFileTime.addr == 0 || lpFatDate.addr == 0 || lpFatTime.addr == 0 {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    let Some(filetime) = lpFileTime.read(&ctx.memory) else {
        super::set_last_error(87);
        return false;
    };
    let Some((date, time)) = try_dos_date_time(filetime) else {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    };
    lpFatDate.write(&mut ctx.memory, date).is_some()
        && lpFatTime.write(&mut ctx.memory, time).is_some()
}

/// QueryIdleProcessorCycleTime: reports idle cycle time per logical processor.
// Wine: dlls/kernelbase/process.c QueryIdleProcessorCycleTime (kernel32 tests time.c 1549-1615)
#[win32_derive::dllexport]
pub fn QueryIdleProcessorCycleTime(
    ctx: &mut Context,
    BufferLength: u32,
    ProcessorIdleCycleTime: u32,
) -> bool {
    query_idle_cycle_time(ctx, 0, BufferLength, ProcessorIdleCycleTime)
}

/// QueryIdleProcessorCycleTimeEx: reports idle cycle time per logical processor in a group.
// Wine: dlls/kernelbase/process.c QueryIdleProcessorCycleTimeEx
#[win32_derive::dllexport]
pub fn QueryIdleProcessorCycleTimeEx(
    ctx: &mut Context,
    Group: u32,
    BufferLength: u32,
    ProcessorIdleCycleTime: u32,
) -> bool {
    query_idle_cycle_time(ctx, Group & 0xffff, BufferLength, ProcessorIdleCycleTime)
}

fn query_idle_cycle_time(ctx: &mut Context, group: u32, buf_len_ptr: u32, buf_ptr: u32) -> bool {
    if group != 0 || buf_len_ptr == 0 {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    let Some(cur_len) = crate::guest::bytes(&ctx.memory, buf_len_ptr, 4)
        .and_then(|b| b.try_into().ok())
        .map(u32::from_le_bytes)
    else {
        crate::guest::bad_pointer("QueryIdleProcessorCycleTime", buf_len_ptr);
        return false;
    };
    let count = super::extra::NUMBER_OF_PROCESSORS;
    let needed = count.saturating_mul(8);
    if buf_ptr == 0 {
        if cur_len == 0 {
            let _ = crate::guest::write_bytes(&mut ctx.memory, buf_len_ptr, &needed.to_le_bytes());
        }
        return true;
    }
    if cur_len < needed {
        let _ = crate::guest::write_bytes(&mut ctx.memory, buf_len_ptr, &needed.to_le_bytes());
        super::set_last_error(24); // ERROR_BAD_LENGTH
        return false;
    }
    let idle_cycles = runtime::cycles(crate::idle::clock_ns()); // rdtsc's rate
    for i in 0..count {
        let off = buf_ptr.wrapping_add(i.saturating_mul(8));
        if !crate::guest::write_bytes(&mut ctx.memory, off, &idle_cycles.to_le_bytes()) {
            crate::guest::bad_pointer("QueryIdleProcessorCycleTime", off);
            return false;
        }
    }
    let _ = crate::guest::write_bytes(&mut ctx.memory, buf_len_ptr, &needed.to_le_bytes());
    true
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

// A benchmark window on the virtual clock (host::vclock, `THESEUS_VCLOCK=1`).
//
// `THESEUS_VCLOCK_END=<start>,<end>` (virtual seconds since the clock started): Sleep counts the
// program's paced waits (sleeps of 1 ms or more: one per tick of a game server's main loop)
// between the two points, and at the second one prints
//   `vclock: <ticks> ticks in <secs> virtual s, <wall> s wall, <rate> ticks/s`
// and ends the process with exit code 0 (as ExitProcess does). The program's work between the
// two points is the same in every run, so only the wall time differs between builds.
//
// `THESEUS_PERF_CTL=<fifo>` (natively): `enable` and `disable` are written to the fifo at the
// two points, for `perf stat --delay=-1 --control fifo:<fifo>`, so the counters cover the
// same window.

/// Paced waits so far.
static VB_TICKS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The window, in virtual ns.
static VB_WINDOW: std::sync::LazyLock<Option<(u64, u64)>> = std::sync::LazyLock::new(|| {
    let spec = host::env_var("THESEUS_VCLOCK_END")?;
    let (start, end) = spec.split_once(',').unwrap_or(("0", &spec));
    let secs = |s: &str| Some((s.trim().parse::<f64>().ok()? * 1e9) as u64);
    match (secs(start), secs(end)) {
        (Some(start), Some(end)) if start < end => Some((start, end)),
        _ => {
            log::error!("THESEUS_VCLOCK_END={spec:?}: expected <start>,<end> in seconds");
            None
        }
    }
});

/// At the window's start: ticks and real time (ns).
static VB_STARTED: std::sync::Mutex<Option<(u64, u64)>> = std::sync::Mutex::new(None);

fn vbench_perf_ctl(cmd: &str) {
    #[cfg(not(target_family = "wasm"))]
    if let Some(path) = host::env_var("THESEUS_PERF_CTL") {
        use std::io::Write;
        match std::fs::OpenOptions::new().write(true).open(&path) {
            Ok(mut f) => {
                let _ = f.write_all(format!("{cmd}\n").as_bytes());
            }
            Err(err) => log::warn!("THESEUS_PERF_CTL={path}: {err}"),
        }
    }
    #[cfg(target_family = "wasm")]
    let _ = cmd;
}

/// Called by Sleep once it has waited `ms`.
fn vbench_after_sleep(ctx: &mut Context, ms: u32) {
    if !host::vclock::on() {
        return;
    }
    if ms > 0 {
        VB_TICKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    let Some((start, end)) = *VB_WINDOW else {
        return;
    };
    let now = host::vclock::elapsed_ns();
    let mut started = VB_STARTED.lock().unwrap();
    if started.is_none() && now >= start {
        vbench_perf_ctl("enable");
        *started = Some((
            VB_TICKS.load(std::sync::atomic::Ordering::Relaxed),
            host::host().real_time_ns(),
        ));
    }
    if now >= end {
        let wall = host::host().real_time_ns();
        vbench_perf_ctl("disable");
        let (ticks0, wall0) = started.unwrap();
        drop(started);
        let ticks = VB_TICKS.load(std::sync::atomic::Ordering::Relaxed) - ticks0;
        let secs = (wall - wall0) as f64 / 1e9;
        let line = format!(
            "vclock: {ticks} ticks in {:.3} virtual s, {secs:.4} s wall, {:.2} ticks/s\n",
            (now - start) as f64 / 1e9,
            ticks as f64 / secs
        );
        host::host().console_write(line.as_bytes());
        // Files the program still has open keep what it wrote so far (on the web a file's
        // contents reach storage only when it's flushed or closed): e.g. a game's log, to compare
        // runs by.
        for (_, object) in super::lock().objects.iter_mut() {
            if let super::Object::File(file) = object {
                use std::io::Write;
                let _ = file.flush();
            }
        }
        super::ExitProcess(ctx, 0);
    }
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

    /// Local file times are UTC plus the offset (east positive), and back.
    #[test]
    fn local_file_time_offset() {
        let ft = 133_000_000_000_000_000u64;
        assert_eq!(shift_filetime(ft, 60), ft + 36_000_000_000); // UTC+1: an hour later
        assert_eq!(shift_filetime(ft, -300), ft - 5 * 36_000_000_000); // UTC-5
        assert_eq!(shift_filetime(shift_filetime(ft, -330), 330), ft);
    }
}

// provenance: wine-informed dlls/ntdll/time.c RtlTimeFieldsToTime
/// A SYSTEMTIME's fields (year, month, day of week, day, hour, minute, second, ms) as the
/// FILETIME they name, or None when one is out of range (Wine: RtlTimeFieldsToTime fails, so
/// SystemTimeToFileTime is ERROR_INVALID_PARAMETER).
fn checked_filetime(f: [u16; 8]) -> Option<u64> {
    let [y, m, _, d, hh, mm, ss, ms] = f.map(i64::from);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days_in_month = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if !(1601..=30827).contains(&y)
        || !(1..=days_in_month).contains(&d)
        || hh > 23
        || mm > 59
        || ss > 59
        || ms > 999
    {
        return None;
    }
    // Days from 1970-01-01 (the civil-from-days algorithm), then 100 ns units from 1601. The
    // fields are range-checked above, so none of this overflows; checked all the same.
    let y2 = if m <= 2 { y.checked_sub(1)? } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2.rem_euclid(400);
    let mp = m.checked_add(9)?.rem_euclid(12);
    let doy = mp
        .checked_mul(153)?
        .checked_add(2)?
        .checked_div(5)?
        .checked_add(d)?
        .checked_sub(1)?;
    let days = era
        .checked_mul(146_097)?
        .checked_add(yoe.checked_mul(365)?)?
        .checked_add(yoe.checked_div(4)?)?
        .checked_sub(yoe.checked_div(100)?)?
        .checked_add(doy)?
        .checked_sub(719_468)?;
    let secs = days
        .checked_mul(86400)?
        .checked_add(hh.checked_mul(3600)?)?
        .checked_add(mm.checked_mul(60)?)?
        .checked_add(ss)?;
    let ms_total = secs.checked_mul(1000)?.checked_add(ms)?;
    let ft = ms_total
        .checked_mul(10_000)?
        .checked_add(116_444_736_000_000_000)?;
    u64::try_from(ft).ok()
}

/// Set the clock to `ft` (UTC): the host's clock isn't the program's to change, so as Wine's
/// NtSetSystemTime does, only a time within half a second of now is accepted (a no-op);
/// any other is ERROR_PRIVILEGE_NOT_HELD.
// provenance: wine-informed dlls/ntdll/unix/sync.c NtSetSystemTime
fn set_system_time(ft: u64) -> bool {
    let (ms, _) = host::wall_clock();
    let now = ((ms / 1000.0 + 11_644_473_600.0) * 1e7) as i64;
    let diff = (ft as i64).saturating_sub(now);
    if diff.unsigned_abs() < 5_000_000 {
        return true;
    }
    super::set_last_error(1314); // ERROR_PRIVILEGE_NOT_HELD
    false
}

fn read_system_time(ctx: &Context, at: u32) -> [u16; 8] {
    std::array::from_fn(|i| {
        ctx.memory
            .read::<u16>(at.wrapping_add(2u32.wrapping_mul(i as u32)))
    })
}

// provenance: wine-informed dlls/kernelbase/time.c SetLocalTime
// Wine: dlls/kernelbase/file.c SetLocalTime
#[win32_derive::dllexport]
pub fn SetLocalTime(ctx: &mut Context, lpSystemTime: u32) -> bool {
    let Some(local) = checked_filetime(read_system_time(ctx, lpSystemTime)) else {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    };
    set_system_time(shift_filetime(local, host::wall_clock().1.saturating_neg()))
}

// provenance: wine-informed dlls/kernelbase/time.c SetSystemTime
// Wine: dlls/kernelbase/file.c SetSystemTime
#[win32_derive::dllexport]
pub fn SetSystemTime(ctx: &mut Context, lpSystemTime: u32) -> bool {
    let Some(ft) = checked_filetime(read_system_time(ctx, lpSystemTime)) else {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    };
    set_system_time(ft)
}
