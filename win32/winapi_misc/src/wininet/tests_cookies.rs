//! Cookie expiry and name matching, against Wine's dlls/wininet/cookie.c and tests/internet.c.

use super::*;
use crate::kernel32::GetLastError;

const URL: u32 = 0x6000;
const DATA: u32 = 0x6200;
const BUF: u32 = 0x6400;
const LEN: u32 = 0x6800;

fn write_w(ctx: &mut Context, addr: u32, s: &str) {
    let mut bytes = Vec::new();
    for u in s.encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    bytes.extend_from_slice(&0u16.to_le_bytes());
    assert!(crate::guest::write_bytes(&mut ctx.memory, addr, &bytes));
}

fn read_w(ctx: &Context, addr: u32) -> String {
    let mut out = Vec::new();
    for i in 0..512u32 {
        let u = ctx.memory.read::<u16>(addr + i * 2);
        if u == 0 {
            break;
        }
        out.push(u);
    }
    String::from_utf16_lossy(&out)
}

fn set(ctx: &mut Context, url: &str, data: &str) -> bool {
    write_w(ctx, URL, url);
    write_w(ctx, DATA, data);
    InternetSetCookieW(ctx, URL, 0, DATA)
}

/// The cookie string for `url`, or the last error when there is none.
fn get(ctx: &mut Context, url: &str) -> Result<String, u32> {
    write_w(ctx, URL, url);
    ctx.memory.write::<u32>(LEN, 256);
    if InternetGetCookieW(ctx, URL, 0, BUF, LEN) {
        Ok(read_w(ctx, BUF))
    } else {
        Err(GetLastError(ctx))
    }
}

const NO_MORE_ITEMS: u32 = 259;

/// dlls/wininet/cookie.c:969-985, 1015-1050: an `expires` date before now deletes the cookie.
#[test]
fn a_past_expiry_date_deletes_the_cookie() {
    let mut ctx = crate::test_util::context();
    for (host, date) in [
        ("past4.example", "Fri, 01-Jan-2021 00:00:00 GMT"),
        ("past2.example", "Fri, 01-Jan-90 00:00:00 GMT"),
        ("past1.example", "Thu, 01 Jan 1970 00:00:00 GMT"),
    ] {
        let url = format!("http://www.{host}/");
        assert!(set(&mut ctx, &url, "A=B"));
        assert_eq!(get(&mut ctx, &url).as_deref(), Ok("A=B"), "{host}");
        assert!(set(&mut ctx, &url, &format!("A=B; expires={date}")));
        assert_eq!(get(&mut ctx, &url), Err(NO_MORE_ITEMS), "{host}: {date}");
    }
}

/// dlls/wininet/tests/internet.c:730-748: a date far in the future keeps the cookie; an empty
/// `expires=` is a session cookie.
#[test]
fn future_and_empty_expiry_keep_the_cookie() {
    let mut ctx = crate::test_util::context();
    let url = "http://www.future.example/";
    assert!(set(
        &mut ctx,
        url,
        "A=B; expires=Fri, 01-Jan-2038 00:00:00 GMT"
    ));
    assert!(set(&mut ctx, url, "Q=R; expires="));
    assert_eq!(get(&mut ctx, url).as_deref(), Ok("A=B; Q=R"));
}

/// dlls/wininet/cookie.c:267-274 find_cookie (wcsnicmp), 1048-1052: a cookie whose name differs
/// only in case is replaced, and the new name is the one kept.
#[test]
fn cookie_names_compare_without_case() {
    let mut ctx = crate::test_util::context();
    let url = "http://www.case.example/";
    assert!(set(&mut ctx, url, "foo=1"));
    assert!(set(&mut ctx, url, "FOO=2"));
    assert_eq!(get(&mut ctx, url).as_deref(), Ok("FOO=2"));
    // The same for the delete: a past date under another spelling of the name removes it.
    assert!(set(
        &mut ctx,
        url,
        "foo=3; expires=Fri, 01-Jan-2021 00:00:00 GMT"
    ));
    assert_eq!(get(&mut ctx, url), Err(NO_MORE_ITEMS));
}

/// dlls/wininet/cookie.c:567-573: reading deletes a cookie whose date has passed since it was set.
#[test]
fn an_expired_cookie_is_not_returned() {
    let mut ctx = crate::test_util::context();
    let url = "http://www.lapse.example/";
    // Two seconds ahead keeps the set from seeing it as past even on a slow machine.
    let (ms, _) = host::wall_clock();
    let secs = (ms / 1000.0) as i64 + 2;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970 (Gregorian).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let date = format!(
        "{}, {:02}-{}-{} {:02}:{:02}:{:02} GMT",
        DAYS[days.rem_euclid(7) as usize],
        day,
        MONTHS[(month - 1) as usize],
        year,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    );
    assert!(set(&mut ctx, url, &format!("L=M; expires={date}")));
    assert_eq!(get(&mut ctx, url).as_deref(), Ok("L=M"));
    std::thread::sleep(std::time::Duration::from_millis(3200));
    assert_eq!(get(&mut ctx, url), Err(NO_MORE_ITEMS));
}
