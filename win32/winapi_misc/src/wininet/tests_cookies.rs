//! Cookie expiry and name matching: the rows of Wine's dlls/wininet/tests/internet.c and runs of
//! Wine 12.0-rc1 (cookie_dates_probe.wine.txt, replayed by tests_cookie_dates.rs).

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

pub(super) fn set(ctx: &mut Context, url: &str, data: &str) -> bool {
    write_w(ctx, URL, url);
    write_w(ctx, DATA, data);
    InternetSetCookieW(ctx, URL, 0, DATA)
}

/// The cookie string for `url`, or the last error when there is none.
pub(super) fn get(ctx: &mut Context, url: &str) -> Result<String, u32> {
    write_w(ctx, URL, url);
    ctx.memory.write::<u32>(LEN, 256);
    if InternetGetCookieW(ctx, URL, 0, BUF, LEN) {
        Ok(read_w(ctx, BUF))
    } else {
        Err(GetLastError(ctx))
    }
}

pub(super) const NO_MORE_ITEMS: u32 = 259;

/// An `expires` date before now deletes the cookie (tests/internet.c:734-741 sets dates in the past
/// and reads nothing back).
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

/// A date far in the future keeps the cookie; an empty `expires=` is a session cookie
/// (tests/internet.c:734-748).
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

/// A cookie whose name differs only in case is the same cookie, and the new spelling is the one kept
/// (Wine 12.0-rc1: `foo=1`, `bar=2`, `FOO=3` read back as `bar=2; FOO=3`).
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

/// A cookie whose date has passed since it was set is gone when it is read. The clock is moved, not
/// waited for: the read checks the date against the clock (`set_test_clock`).
#[test]
fn an_expired_cookie_is_not_returned() {
    let mut ctx = crate::test_util::context();
    let url = "http://www.lapse.example/";
    assert!(set(
        &mut ctx,
        url,
        "L=M; expires=Mon, 01-Jun-2037 00:00:00 GMT"
    ));
    assert_eq!(get(&mut ctx, url).as_deref(), Ok("L=M"));
    // 2037-06-01 00:00:00 UTC is 2127427200 seconds after 1970; one second before it the cookie stays. The
    // other tests' cookies end in 2038 and later, so moving the clock this far does not touch them.
    // The read itself drops the cookie once its date has passed: only the clock moves here.
    super::extra::set_test_clock(Some(2127427199));
    assert_eq!(get(&mut ctx, url).as_deref(), Ok("L=M"));
    super::extra::set_test_clock(Some(2127427200));
    let after = get(&mut ctx, url);
    super::extra::set_test_clock(None);
    assert_eq!(after, Err(NO_MORE_ITEMS));
}
