//! time, gmtime, localtime, mktime, _mkgmtime, ctime and _wctime in a 64-bit program take and
//! give a 64-bit time_t (issue 0917).
//!
//! Wine: dlls/msvcrt/msvcrt.spec maps each to its _*64 function with -arch=win64 (Microsoft's
//! x64 CRTs define time_t as __time64_t). Expected values are calendar facts: 0x1_0000_0000 is
//! 2106-02-07 06:28:16 UTC, a Sunday.

use super::tests::{A, B, C, ctx, get, put};
use super::*;
use crate::test_util::in_own_process;

const T: i64 = 0x1_0000_0000;

/// A 64-bit context, its zone set to UTC (TZ=GMT0: offset 0, no daylight time).
fn ctx64() -> runtime::Context {
    let mut c = ctx();
    c.cpu.long_mode = true;
    let tz = put(&mut c, C, b"TZ=GMT0");
    assert_eq!(_putenv(&mut c, tz), 0);
    _tzset(&mut c);
    c
}

fn tm_at(c: &runtime::Context, at: u32) -> [i32; 9] {
    std::array::from_fn(|i| c.memory.read::<i32>(at + 4 * i as u32))
}

const TM_T: [i32; 9] = [16, 28, 6, 7, 1, 206, 0, 37, 0];

#[test]
fn time_functions_x64() {
    in_own_process(concat!(module_path!(), "::time_functions_x64"), || {
        let mut c = ctx64();
        // time writes 8 bytes.
        c.memory.write::<u64>(A, u64::MAX);
        // i64::from: the 32-bit signatures returned i32 (the test compiles before the fix).
        #[allow(clippy::useless_conversion)]
        let now = i64::from(time(&mut c, A));
        assert!(now > 1_600_000_000);
        assert_eq!(c.memory.read::<i64>(A), now, "*out is the 64-bit time");

        c.memory.write::<i64>(A, T);
        let tm = gmtime(&mut c, A);
        assert_ne!(tm, 0);
        assert_eq!(tm_at(&c, tm), TM_T, "gmtime");
        let tm = localtime(&mut c, A);
        assert_ne!(tm, 0);
        assert_eq!(tm_at(&c, tm), TM_T, "localtime (UTC)");

        let text = ctime(&mut c, A);
        assert_ne!(text, 0);
        assert_eq!(get(&c, text), "Sun Feb 07 06:28:16 2106\n");
        let wide = _wctime(&mut c, A);
        assert_ne!(wide, 0);
        let units: Vec<u16> = (0..25)
            .map(|i| c.memory.read::<u16>(wide + 2 * i))
            .collect();
        assert_eq!(
            String::from_utf16_lossy(&units),
            "Sun Feb 07 06:28:16 2106\n"
        );

        for (i, v) in TM_T.iter().enumerate() {
            c.memory.write::<i32>(B + 4 * i as u32, *v);
        }
        #[allow(clippy::useless_conversion)]
        let r = i64::from(_mkgmtime(&mut c, B));
        assert_eq!(r, T, "_mkgmtime");
        c.memory.write::<i32>(B + 32, 0);
        #[allow(clippy::useless_conversion)]
        let r = i64::from(mktime(&mut c, B));
        assert_eq!(r, T, "mktime (UTC)");
    });
}

/// strftime's day, month and AM/PM names in a 64-bit program: __lc_time_data's str[] at 8-byte
/// strides (crtcov13 review of issue 0914). The C locale's names (Wine: dlls/msvcrt/locale.c
/// cloc_time_data) for T, a Sunday in February at 06:28.
#[test]
fn strftime_names_x64() {
    in_own_process(concat!(module_path!(), "::strftime_names_x64"), || {
        let mut c = ctx64();
        for (i, v) in TM_T.iter().enumerate() {
            c.memory.write::<i32>(B + 4 * i as u32, *v);
        }
        let fmt = put(&mut c, C, b"%a %A %b %B %p");
        let out = 0x5000;
        let n = strftime(&mut c, out, 64, fmt, B);
        assert_eq!(get(&c, out), "Sun Sunday Feb February AM");
        assert_eq!(n, 26);
    });
}
