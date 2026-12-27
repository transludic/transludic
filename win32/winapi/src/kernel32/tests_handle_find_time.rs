//! GetModuleHandleExA, FindFirstFileExA/W, QueryUnbiasedInterruptTime,
//! SystemTimeToTzSpecificLocalTime and the UI language (tests_handle_find_time_x64.rs: through
//! the Win64 wrappers). Expected values: Wine's dlls/kernel32/tests module.c
//! testGetModuleHandleEx, file.c test_FindFirstFileExA, time.c
//! test_TzSpecificLocalTimeToSystemTime (its SystemTimeToTzSpecificLocalTime half) and
//! test_GetTimeZoneInformation; Microsoft's pages of the functions; the rows marked
//! `probe/k32ex.c` are what only a run can tell.

use super::test_tmpdir::fresh_dir;
use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const NAME: u32 = 0x2000;
const DATA: u32 = 0x3000;
const MODULE: u32 = 0x2800;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_MOD_NOT_FOUND: u32 = 126;

pub(super) const BASE: u32 = 0x40_0000;

/// A context whose program image (a PE header with SizeOfImage 0x2000) is at BASE.
pub(super) fn with_image() -> Context {
    let mut ctx = context();
    ctx.memory = runtime::Memory::leak_new(0x50_0000);
    init_state(BASE, 0..0);
    ctx.memory.write::<u32>(BASE + 0x3c, 0x80);
    ctx.memory.write::<u32>(BASE + 0x80 + 0x50, 0x2000);
    ctx
}

pub(super) fn put(ctx: &mut Context, at: u32, s: &str) {
    let mut bytes = s.as_bytes().to_vec();
    bytes.push(0);
    assert!(crate::guest::write_bytes(&mut ctx.memory, at, &bytes));
}

#[test]
fn get_module_handle_ex_a() {
    in_own_process(concat!(module_path!(), "::get_module_handle_ex_a"), || {
        let mut ctx = with_image();
        let get = |ctx: &mut Context, flags: u32, name: u32| {
            ctx.memory.write::<[u32; 2]>(MODULE, [0xdead_beef; 2]);
            set_last_error(0xdead_beef);
            let ok = GetModuleHandleExA(ctx, flags, Ptr::new(name), MODULE);
            let [module, after] = ctx.memory.read::<[u32; 2]>(MODULE);
            assert_eq!(after, 0xdead_beef, "a 32-bit HMODULE has 4 bytes");
            (ok, module)
        };
        assert_eq!(get(&mut ctx, 0, 0), (true, BASE));
        put(&mut ctx, NAME, "nosuchmod");
        assert_eq!(get(&mut ctx, 0, NAME), (false, 0));
        assert_eq!(GetLastError(&mut ctx), ERROR_MOD_NOT_FOUND);
        // FROM_ADDRESS (4): the "name" is an address.
        assert_eq!(get(&mut ctx, 4, BASE + 0x1234), (true, BASE));
        assert_eq!(get(&mut ctx, 4, 0xbeef_dead), (false, 0));
        assert_eq!(GetLastError(&mut ctx), ERROR_MOD_NOT_FOUND);
        for flags in [0, 2, 4] {
            assert!(!GetModuleHandleExA(&mut ctx, flags, Ptr::new(0), 0));
            assert_eq!(GetLastError(&mut ctx), ERROR_INVALID_PARAMETER);
        }
        // PIN with UNCHANGED_REFCOUNT ("cannot be used with"), an unknown flag.
        for flags in [3, 8] {
            assert_eq!(get(&mut ctx, flags, 0), (false, 0));
            assert_eq!(GetLastError(&mut ctx), ERROR_INVALID_PARAMETER);
        }
    });
}

/// The NUL-terminated string at `at`.
pub(super) fn text(ctx: &Context, at: u32) -> String {
    ctx.memory.read_str(at).to_string()
}

/// A scratch directory holding one file whose name is no 8.3 name.
pub(super) fn one_file(dir: &str) -> std::path::PathBuf {
    let dir = fresh_dir(dir);
    std::fs::write(dir.join("longfilename.data"), b"12345").unwrap();
    dir
}

/// WIN32_FIND_DATAA: nFileSizeLow +32, cFileName[260] +44, cAlternateFileName[14] +304, 320
/// bytes.
fn find_a(ctx: &mut Context, level: u32, op: u32, filter: u32, flags: u32) -> crate::HANDLE {
    put(ctx, NAME, "longfile*");
    ctx.memory.write::<[u8; 400]>(DATA, [0xcc; 400]);
    set_last_error(0xdead_beef);
    FindFirstFileExA(ctx, Ptr::new(NAME), level, DATA, op, filter, flags)
}

#[test]
fn find_first_file_ex_a() {
    in_own_process(concat!(module_path!(), "::find_first_file_ex_a"), || {
        let mut ctx = context();
        init_state(BASE, 0..0);
        let dir = one_file("winapi-findex-a");
        // FindExInfoStandard, FindExInfoBasic; FindExSearchLimitToDirectories is advisory;
        // FIND_FIRST_EX_CASE_SENSITIVE (1) and FIND_FIRST_EX_LARGE_FETCH (2) are accepted.
        for (level, op, flags) in [
            (0, 0, 0),
            (0, 1, 0),
            (0, 0, 1),
            (0, 0, 2),
            (1, 0, 0),
            (1, 1, 2),
        ] {
            let h = find_a(&mut ctx, level, op, 0, flags);
            assert!(!h.is_invalid(), "level {level} op {op} flags {flags}");
            assert_eq!(text(&ctx, DATA + 44), "longfilename.data");
            assert_eq!(ctx.memory.read::<u32>(DATA + 32), 5);
            // FindExInfoBasic: no short name.
            assert_eq!(text(&ctx, DATA + 304).is_empty(), level == 1);
            assert_eq!(ctx.memory.read::<[u8; 8]>(DATA + 320), [0xcc; 8]);
            FindClose(&mut ctx, h);
        }
        std::fs::remove_dir_all(dir).unwrap();
    });
}

/// The arguments both forms refuse.
#[test]
fn find_first_file_ex_refusals() {
    in_own_process(
        concat!(module_path!(), "::find_first_file_ex_refusals"),
        || {
            let mut ctx = context();
            init_state(BASE, 0..0);
            let dir = one_file("winapi-findex-bad");
            // (level, search operation, filter, flags): FindExInfoMaxInfoLevel and above
            // ("supported values are less than this value"); FindExSearchLimitToDevices ("not
            // available") and above. probe/k32ex.c.
            let bad = [(2, 0, 0, 0), (7, 0, 0, 0), (0, 2, 0, 0), (0, 3, 0, 0)];
            for (level, op, filter, flags) in bad {
                let h = find_a(&mut ctx, level, op, filter, flags);
                assert!(h.is_invalid(), "{level} {op} {filter} {flags}");
                assert_eq!(GetLastError(&mut ctx), ERROR_INVALID_PARAMETER);
                let pattern: Vec<u8> = "longfile*\0"
                    .encode_utf16()
                    .flat_map(u16::to_le_bytes)
                    .collect();
                assert!(crate::guest::write_bytes(&mut ctx.memory, NAME, &pattern));
                set_last_error(0xdead_beef);
                let h = FindFirstFileExW(&mut ctx, Ptr::new(NAME), level, DATA, op, filter, flags);
                assert!(h.is_invalid(), "W {level} {op} {filter} {flags}");
                assert_eq!(GetLastError(&mut ctx), ERROR_INVALID_PARAMETER);
            }
            // probe/k32ex.c: a filter and unknown flags are ignored.
            for (filter, flags) in [(NAME + 0x100, 0), (0, 8)] {
                let h = find_a(&mut ctx, 0, 0, filter, flags);
                assert!(!h.is_invalid(), "{filter} {flags}");
                FindClose(&mut ctx, h);
            }
            std::fs::remove_dir_all(dir).unwrap();
        },
    );
}

#[test]
fn unbiased_interrupt_time() {
    let mut ctx = context();
    let before = GetTickCount64(&mut ctx);
    assert!(QueryUnbiasedInterruptTime(&mut ctx, DATA));
    let after = GetTickCount64(&mut ctx);
    let time = ctx.memory.read::<u64>(DATA);
    assert!(
        (before * 10_000..=after * 10_000).contains(&time),
        "{before} {time} {after}"
    );
    // "fails because it is called with a null parameter".
    assert!(!QueryUnbiasedInterruptTime(&mut ctx, 0));
    assert_eq!(GetLastError(&mut ctx), ERROR_INVALID_PARAMETER);
}

#[test]
fn ui_language_is_the_default_language() {
    let mut ctx = context();
    assert_eq!(GetUserDefaultLangID(&mut ctx), 0x409);
    assert_eq!(GetUserDefaultUILanguage(&mut ctx), 0x409);
    assert_eq!(GetSystemDefaultUILanguage(&mut ctx), 0x409);
}

// --- SystemTimeToTzSpecificLocalTime ----------------------------------------------------------

pub(super) const ZONE: u32 = 0x2000;
pub(super) const UTC: u32 = 0x2100;
pub(super) const LOCAL: u32 = 0x2200;

/// A SYSTEMTIME's fields: year, month, day of week, day, hour, minute, second, ms.
type Time = [u16; 8];

/// TIME_ZONE_INFORMATION: Bias +0, StandardDate +68, StandardBias +84, DaylightDate +152,
/// DaylightBias +168, 172 bytes. A date is (month, week of the month, hour), on a Sunday.
#[derive(Clone, Copy)]
pub(super) struct Zone {
    pub bias: i32,
    pub standard: Time,
    pub standard_bias: i32,
    pub daylight: Time,
    pub daylight_bias: i32,
}

pub(super) const fn date(month: u16, week: u16, hour: u16) -> Time {
    [0, month, 0, week, hour, 0, 0, 0]
}

pub(super) fn put_zone(ctx: &mut Context, zone: &Zone) {
    ctx.memory.write::<[u8; 172]>(ZONE, [0; 172]);
    ctx.memory.write::<u32>(ZONE, zone.bias as u32);
    ctx.memory.write::<Time>(ZONE + 68, zone.standard);
    ctx.memory
        .write::<u32>(ZONE + 84, zone.standard_bias as u32);
    ctx.memory.write::<Time>(ZONE + 152, zone.daylight);
    ctx.memory
        .write::<u32>(ZONE + 168, zone.daylight_bias as u32);
}

/// The local time for `utc` in the zone at `zone_at`, or the last error.
fn local_at(ctx: &mut Context, zone_at: u32, utc: Time) -> Result<Time, u32> {
    ctx.memory.write::<Time>(UTC, utc);
    ctx.memory.write::<Time>(LOCAL, [0xcccc; 8]);
    set_last_error(0xdead_beef);
    if SystemTimeToTzSpecificLocalTime(ctx, zone_at, UTC, LOCAL) {
        Ok(ctx.memory.read::<Time>(LOCAL))
    } else {
        Err(GetLastError(ctx))
    }
}

fn local(ctx: &mut Context, zone: &Zone, utc: Time) -> Result<Time, u32> {
    put_zone(ctx, zone);
    local_at(ctx, ZONE, utc)
}

fn at(year: u16, month: u16, day: u16, hour: u16, minute: u16) -> Time {
    [year, month, 0, day, hour, minute, 0, 0]
}

/// Wine's time.c table: the hour of the local time around both changes, for 1999-2019, in a
/// zone east of Greenwich, one west of it and one of the southern hemisphere.
#[test]
fn around_the_changes() {
    let east = Zone {
        bias: -600,
        standard: date(10, 5, 3),
        standard_bias: 0,
        daylight: date(3, 5, 2),
        daylight_bias: -60,
    };
    let west = Zone {
        bias: 240,
        standard: date(10, 4, 2),
        standard_bias: 0,
        daylight: date(4, 1, 2),
        daylight_bias: -60,
    };
    let south = Zone {
        bias: 240,
        standard: date(4, 1, 2),
        standard_bias: 0,
        daylight: date(10, 4, 2),
        daylight_bias: -60,
    };
    // Each zone's two changes: (zone, month, column of `days`, [(UTC hour, local hour); 3 x
    // (h:00, h:59:59.999, h+1:00)]).
    let cases: [(&Zone, u16, usize, [(u16, u16); 3]); 6] = [
        (&east, 3, 0, [(15, 1), (15, 1), (16, 3)]),
        (&east, 10, 1, [(15, 2), (15, 2), (16, 2)]),
        (&west, 4, 2, [(5, 1), (5, 1), (6, 3)]),
        (&west, 10, 3, [(4, 1), (4, 1), (5, 1)]),
        (&south, 4, 4, [(4, 1), (4, 1), (5, 1)]),
        (&south, 10, 5, [(5, 1), (5, 1), (6, 3)]),
    ];
    // The day of each change (UTC), from 1999.
    let days: [[u16; 6]; 21] = [
        [27, 30, 4, 24, 4, 24],
        [25, 28, 2, 22, 2, 22],
        [24, 27, 1, 28, 1, 28],
        [30, 26, 7, 27, 7, 27],
        [29, 25, 6, 26, 6, 26],
        [27, 30, 4, 24, 4, 24],
        [26, 29, 3, 23, 3, 23],
        [25, 28, 2, 22, 2, 22],
        [24, 27, 1, 28, 1, 28],
        [29, 25, 6, 26, 6, 26],
        [28, 24, 5, 25, 5, 25],
        [27, 30, 4, 24, 4, 24],
        [26, 29, 3, 23, 3, 23],
        [24, 27, 1, 28, 1, 28],
        [30, 26, 7, 27, 7, 27],
        [29, 25, 6, 26, 6, 26],
        [28, 24, 5, 25, 5, 25],
        [26, 29, 3, 23, 3, 23],
        [25, 28, 2, 22, 2, 22],
        [24, 27, 1, 28, 1, 28],
        [30, 26, 7, 27, 7, 27],
    ];
    let mut ctx = context();
    for (year, days) in (1999u16..).zip(days) {
        for (zone, month, column, hours) in &cases {
            for (i, &(utc, want)) in hours.iter().enumerate() {
                let mut time = at(year, *month, days[*column], utc, 0);
                if i == 1 {
                    time = [year, *month, 0, days[*column], utc, 59, 59, 999];
                }
                let got = local(&mut ctx, zone, time).unwrap();
                assert_eq!(got[4], want, "{time:?} bias {}: {got:?}", zone.bias);
            }
        }
    }
}

/// The whole result: date, weekday, minutes and ms carried over day, month and year; the
/// biases that apply; zones without a change.
#[test]
fn whole_result() {
    let mut ctx = context();
    // Wine: time.c 345-371.
    let zone = Zone {
        bias: 0,
        standard: date(10, 5, 2),
        standard_bias: 0,
        daylight: date(4, 1, 2),
        daylight_bias: -60,
    };
    assert_eq!(
        local(&mut ctx, &zone, at(2012, 12, 31, 23, 1)),
        Ok([2012, 12, 1, 31, 23, 1, 0, 0])
    );
    // No change dates: Bias alone, whatever the other two say.
    let fixed = Zone {
        bias: -330,
        standard: [0; 8],
        standard_bias: 17,
        daylight: [0; 8],
        daylight_bias: -60,
    };
    assert_eq!(
        local(&mut ctx, &fixed, [2023, 12, 9, 31, 20, 45, 7, 8]),
        Ok([2024, 1, 1, 1, 2, 15, 7, 8])
    );
    assert_eq!(
        local(&mut ctx, &fixed, at(2024, 2, 28, 23, 0)),
        Ok([2024, 2, 4, 29, 4, 30, 0, 0])
    );
    // Only one of the two dates: "the time zone data is invalid and no changes will be
    // applied".
    for (standard, daylight) in [(date(10, 5, 3), [0; 8]), ([0; 8], date(3, 5, 2))] {
        let half = Zone {
            standard,
            daylight,
            ..fixed
        };
        for month in [1, 7] {
            assert_eq!(
                local(&mut ctx, &half, at(2004, month, 10, 12, 0)).map(|t| [t[4], t[5]]),
                Ok([17, 30])
            );
        }
    }
    // StandardBias in standard time, DaylightBias in daylight time.
    let odd = Zone {
        bias: 60,
        standard: date(10, 5, 3),
        standard_bias: 15,
        daylight: date(3, 5, 2),
        daylight_bias: -45,
    };
    let hm = |r: Result<Time, u32>| r.map(|t| [t[4], t[5]]);
    assert_eq!(
        hm(local(&mut ctx, &odd, at(2004, 1, 10, 12, 0))),
        Ok([10, 45])
    );
    assert_eq!(
        hm(local(&mut ctx, &odd, at(2004, 7, 10, 12, 0))),
        Ok([11, 45])
    );
}

/// A NULL zone is the current one, whose offset is FileTimeToLocalFileTime's.
#[test]
fn null_zone_is_the_current_one() {
    let mut ctx = context();
    let utc = at(2024, 6, 15, 12, 34);
    let local = local_at(&mut ctx, 0, utc).unwrap();
    ctx.memory.write::<Time>(UTC, utc);
    ctx.memory.write::<Time>(LOCAL, local);
    assert!(SystemTimeToFileTime(&mut ctx, UTC, 0x2300));
    assert!(SystemTimeToFileTime(&mut ctx, LOCAL, 0x2308));
    assert!(FileTimeToLocalFileTime(
        &mut ctx,
        Ptr::new(0x2300),
        Ptr::new(0x2310)
    ));
    assert_eq!(
        ctx.memory.read::<u64>(0x2308),
        ctx.memory.read::<u64>(0x2310)
    );
}

#[test]
fn invalid_times_and_zones() {
    let mut ctx = context();
    let zone = Zone {
        bias: 60,
        standard: date(10, 5, 3),
        standard_bias: 0,
        daylight: date(3, 5, 2),
        daylight_bias: -60,
    };
    // probe/k32ex.c (month 0 and minute 60 are not in it).
    for utc in [
        at(2004, 13, 1, 12, 0),
        at(2004, 0, 1, 12, 0),
        at(2004, 2, 30, 12, 0),
        at(2004, 6, 1, 24, 0),
        at(2004, 6, 1, 12, 60),
        at(1600, 6, 1, 12, 0),
    ] {
        assert_eq!(
            local(&mut ctx, &zone, utc),
            Err(ERROR_INVALID_PARAMETER),
            "{utc:?}"
        );
    }
    let good = at(2004, 6, 1, 12, 0);
    // Week 6 and week 0 name no change date; a standard date in month 13 is taken.
    let late = Zone {
        standard: date(13, 5, 3),
        ..zone
    };
    assert_eq!(local(&mut ctx, &late, good).map(|t| t[4]), Ok(12));
    for daylight in [date(3, 6, 2), date(3, 0, 2)] {
        assert_eq!(
            local(&mut ctx, &Zone { daylight, ..zone }, good),
            Err(ERROR_INVALID_PARAMETER),
            "{daylight:?}"
        );
    }
    // Dates with a year. In another year no change happens ("it will only occur one time",
    // Microsoft's TIME_ZONE_INFORMATION page), where the recorded run gives daylight time.
    let once = Zone {
        standard: [2004, 10, 0, 15, 3, 0, 0, 0],
        daylight: [2004, 3, 0, 15, 2, 0, 0, 0],
        ..zone
    };
    let hour = |r: Result<Time, u32>| r.map(|t| t[4]);
    assert_eq!(hour(local(&mut ctx, &once, good)), Ok(12));
    assert_eq!(hour(local(&mut ctx, &once, at(2004, 12, 1, 12, 0))), Ok(11));
    assert_eq!(hour(local(&mut ctx, &once, at(2005, 6, 1, 12, 0))), Ok(11));
    // NULL times. No source: the recorded run faults on them.
    put_zone(&mut ctx, &zone);
    ctx.memory.write::<Time>(UTC, good);
    assert!(!SystemTimeToTzSpecificLocalTime(&mut ctx, ZONE, 0, LOCAL));
    assert_eq!(GetLastError(&mut ctx), ERROR_INVALID_PARAMETER);
    assert!(!SystemTimeToTzSpecificLocalTime(&mut ctx, ZONE, UTC, 0));
    assert_eq!(GetLastError(&mut ctx), ERROR_INVALID_PARAMETER);
}

/// The recorded run's answer (probe/k32_review.c, "huge bias"): the largest DaylightBias, a
/// January date near the end of the calendar, which is in standard time.
#[test]
fn a_huge_daylight_bias_leaves_january() {
    let mut ctx = context();
    let zone = Zone {
        bias: 0,
        standard: date(10, 5, 3),
        standard_bias: 0,
        daylight: date(3, 5, 2),
        daylight_bias: i32::MAX,
    };
    let got = local(&mut ctx, &zone, at(30827, 1, 10, 12, 30));
    assert_eq!(
        got.map(|t| [t[0], t[1], t[3], t[4], t[5]]),
        Ok([30827, 1, 10, 12, 30])
    );
}
