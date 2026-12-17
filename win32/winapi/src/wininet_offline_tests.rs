//! wininet's offline session calls. Expected values: Wine's dlls/wininet/internet.c and
//! http.c paths for each case (cited at each export) and tests/http.c's offline answer for
//! InternetOpenUrlA.

use super::*;
use crate::kernel32::{GetLastError, set_last_error};

fn last(ctx: &mut Context) -> u32 {
    GetLastError(ctx)
}

#[test]
fn offline_session() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    let (url, buf, n) = (0x2000, 0x2100, 0x2200);
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        url,
        b"http://www.example.com/\0"
    ));

    // INTERNET_OPEN_TYPE_PROXY needs a proxy name.
    assert_eq!(InternetOpenA(ctx, 0, 3, 0, 0, 0), 0);
    assert_eq!(last(ctx), 87);
    set_last_error(0xdead_beef);
    let s = InternetOpenA(ctx, 0, 0, 0, 0, 0);
    assert_ne!(s, 0);
    assert_eq!(last(ctx), 0);

    assert_eq!(InternetSetStatusCallback(ctx, s, 0x40_1000), 0);
    assert_eq!(InternetSetStatusCallback(ctx, s, 0), 0x40_1000);
    assert_eq!(InternetSetStatusCallback(ctx, 0x1234, 0), u32::MAX);

    assert_eq!(InternetOpenUrlA(ctx, s, 0, 0, 0, 0, 0), 0);
    assert_eq!(last(ctx), 87);
    assert_eq!(InternetOpenUrlA(ctx, 0, url, 0, 0, 0, 0), 0);
    assert_eq!(last(ctx), 12018);
    assert_eq!(InternetOpenUrlA(ctx, s, url, 0, 0, 0, 0), 0);
    assert_eq!(last(ctx), 12007);

    ctx.memory.write::<u32>(n, 0xdead_beef);
    assert!(!InternetReadFile(ctx, s, 0, 16, n));
    assert_eq!((last(ctx), ctx.memory.read::<u32>(n)), (87, 0));
    assert!(!InternetReadFile(ctx, s, buf, 16, n));
    assert_eq!(last(ctx), 12018);
    assert!(!InternetReadFile(ctx, 0x1234, buf, 16, n));
    assert_eq!(last(ctx), 6);

    assert!(!HttpQueryInfoA(ctx, s, 19, buf, n, 0));
    assert_eq!(last(ctx), 12018);
    assert!(!HttpQueryInfoA(ctx, 0, 19, buf, n, 0));
    assert_eq!(last(ctx), 12018);

    assert!(InternetCloseHandle(ctx, s));
    assert!(!InternetCloseHandle(ctx, s));
    assert_eq!(last(ctx), 6);
    assert_eq!(InternetSetStatusCallback(ctx, s, 0), u32::MAX);
    assert!(
        crate::faked::snapshot()
            .iter()
            .any(|(_, area, what, _)| *area == "wininet" && what.contains("InternetOpenUrlA"))
    );
}
