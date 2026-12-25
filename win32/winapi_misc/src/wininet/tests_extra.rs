//! Unit tests for WinINet URL parsing/canonicalization and wide HTTP/FTP/Gopher/cookie APIs.

use super::*;
use crate::kernel32::GetLastError;

fn write_w(ctx: &mut Context, addr: u32, s: &str) {
    let mut bytes = Vec::new();
    for u in s.encode_utf16() {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    bytes.extend_from_slice(&0u16.to_le_bytes());
    assert!(crate::guest::write_bytes(&mut ctx.memory, addr, &bytes));
}

fn read_w(ctx: &Context, addr: u32, len: Option<usize>) -> String {
    let mut out = Vec::new();
    let max = len.unwrap_or(512);
    for i in 0..max {
        let u = ctx.memory.read::<u16>(addr + (i as u32) * 2);
        if len.is_none() && u == 0 {
            break;
        }
        out.push(u);
    }
    String::from_utf16_lossy(&out)
}

#[test]
fn internet_crack_and_canonicalize_url_w() {
    let mut ctx = crate::test_util::context();
    let url_ptr = 0x2000;
    let uc = 0x2400;
    let scheme_buf = 0x2500;
    let host_buf = 0x2600;
    let user_buf = 0x2700;
    let pass_buf = 0x2800;
    let path_buf = 0x2900;
    let extra_buf = 0x2a00;

    write_w(
        &mut ctx,
        url_ptr,
        "https://alice:secret@example.com:8443/a/b.html?q=1#top",
    );

    // Wine dlls/wininet/tests/url.c:630 — InternetCrackUrlW ignores dwStructSize
    // (only InternetCrackUrlA enforces it).
    ctx.memory.write::<[u32; 15]>(
        uc,
        [
            40, scheme_buf, 32, 0, host_buf, 64, 0, user_buf, 32, pass_buf, 32, path_buf, 64,
            extra_buf, 64,
        ],
    );
    assert!(InternetCrackUrlW(&mut ctx, url_ptr, 0, 0, uc));
    assert_eq!(read_w(&ctx, scheme_buf, None), "https");

    // Full copy into caller buffers
    ctx.memory.write::<[u32; 15]>(
        uc,
        [
            60, scheme_buf, 32, 0, host_buf, 64, 0, user_buf, 32, pass_buf, 32, path_buf, 64,
            extra_buf, 64,
        ],
    );
    assert!(InternetCrackUrlW(&mut ctx, url_ptr, 0, 0, uc));
    assert_eq!(ctx.memory.read::<i32>(uc + 12), 4); // INTERNET_SCHEME_HTTPS
    assert_eq!(ctx.memory.read::<u16>(uc + 24), 8443);
    assert_eq!(read_w(&ctx, scheme_buf, None), "https");
    assert_eq!(ctx.memory.read::<u32>(uc + 8), 5);
    assert_eq!(read_w(&ctx, host_buf, None), "example.com");
    assert_eq!(read_w(&ctx, user_buf, None), "alice");
    assert_eq!(read_w(&ctx, pass_buf, None), "secret");
    assert_eq!(read_w(&ctx, path_buf, None), "/a/b.html");
    assert_eq!(read_w(&ctx, extra_buf, None), "?q=1#top");

    // In-place pointer mode (lpsz == 0 && dwLen != 0) + default HTTP port
    write_w(&mut ctx, url_ptr, "http://host.local/dir/file");
    ctx.memory
        .write::<[u32; 15]>(uc, [60, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 1, 0, 0]);
    assert!(InternetCrackUrlW(&mut ctx, url_ptr, 0, 0, uc));
    assert_eq!(ctx.memory.read::<i32>(uc + 12), 3); // INTERNET_SCHEME_HTTP
    assert_eq!(ctx.memory.read::<u16>(uc + 24), 80);
    let h_ptr = ctx.memory.read::<u32>(uc + 16);
    let h_len = ctx.memory.read::<u32>(uc + 20) as usize;
    assert_eq!(read_w(&ctx, h_ptr, Some(h_len)), "host.local");
    let p_ptr = ctx.memory.read::<u32>(uc + 44);
    let p_len = ctx.memory.read::<u32>(uc + 48) as usize;
    assert_eq!(read_w(&ctx, p_ptr, Some(p_len)), "/dir/file");

    // Missing scheme -> ERROR_INTERNET_UNRECOGNIZED_SCHEME (12006)
    write_w(&mut ctx, url_ptr, "noscheme/path");
    assert!(!InternetCrackUrlW(&mut ctx, url_ptr, 0, 0, uc));
    assert_eq!(GetLastError(&mut ctx), 12006);

    // InternetCanonicalizeUrlW: collapses dot segments and encodes spaces
    let out_buf = 0x2c00;
    let len_ptr = 0x2e00;
    write_w(&mut ctx, url_ptr, "http://example.com/a/./b/../my file.txt");
    ctx.memory.write::<u32>(len_ptr, 4);
    assert!(!InternetCanonicalizeUrlW(
        &mut ctx, url_ptr, out_buf, len_ptr, 0
    ));
    assert_eq!(GetLastError(&mut ctx), 122);
    let need = ctx.memory.read::<u32>(len_ptr);
    assert_eq!(need, "http://example.com/a/my%20file.txt".len() as u32 + 1);
    assert!(InternetCanonicalizeUrlW(
        &mut ctx, url_ptr, out_buf, len_ptr, 0
    ));
    assert_eq!(
        read_w(&ctx, out_buf, None),
        "http://example.com/a/my%20file.txt"
    );
    assert_eq!(
        ctx.memory.read::<u32>(len_ptr),
        "http://example.com/a/my%20file.txt".len() as u32
    );

    // N8: Wine dlls/wininet/tests/url.c:117-177 — empty path/host returns pointer + len 0 (not NULL),
    // gopher & socks ports are 0, file: URLs return DOS path in buffer mode and raw path in pointer mode.
    write_w(&mut ctx, url_ptr, "http://www.winehq.org?test=123");
    ctx.memory
        .write::<[u32; 15]>(uc, [60, 0, 1, 0, 0, 1, 0, 0, 1, 0, 1, 0, 1, 0, 1]);
    assert!(InternetCrackUrlW(&mut ctx, url_ptr, 0, 0, uc));
    assert_eq!(ctx.memory.read::<u32>(uc + 16), url_ptr + 7 * 2);
    assert_eq!(ctx.memory.read::<u32>(uc + 20), 14);
    assert_eq!(ctx.memory.read::<u32>(uc + 28), 0); // absent username -> NULL
    assert_eq!(ctx.memory.read::<u32>(uc + 44), url_ptr + 21 * 2); // empty path -> non-NULL pointer
    assert_eq!(ctx.memory.read::<u32>(uc + 48), 0);
    assert_eq!(ctx.memory.read::<u32>(uc + 52), url_ptr + 21 * 2);
    assert_eq!(ctx.memory.read::<u32>(uc + 56), 9);

    write_w(&mut ctx, url_ptr, "http://www.winehq.org");
    ctx.memory
        .write::<[u32; 15]>(uc, [60, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 1, 0, 1]);
    assert!(InternetCrackUrlW(&mut ctx, url_ptr, 0, 0, uc));
    assert_eq!(ctx.memory.read::<u32>(uc + 44), url_ptr + 21 * 2);
    assert_eq!(ctx.memory.read::<u32>(uc + 48), 0);
    assert_eq!(ctx.memory.read::<u32>(uc + 52), 0); // absent extra -> NULL

    write_w(&mut ctx, url_ptr, "fide:///C:/dir/file.xml");
    ctx.memory
        .write::<[u32; 15]>(uc, [60, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 1, 0, 0]);
    assert!(InternetCrackUrlW(&mut ctx, url_ptr, 0, 0, uc));
    assert_eq!(ctx.memory.read::<u32>(uc + 16), url_ptr + 7 * 2); // empty host on unknown scheme -> non-NULL
    assert_eq!(ctx.memory.read::<u32>(uc + 20), 0);

    // gopher and socks default ports are 0 (Wine internet.c:2241-2254, tests/url.c:175).
    for (u, expected_scheme) in [
        ("gopher://www.winehq.org/site/about#hi", 2),
        ("socks://proxy.example/path", 8),
    ] {
        write_w(&mut ctx, url_ptr, u);
        ctx.memory
            .write::<[u32; 15]>(uc, [60, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 1, 0, 1]);
        assert!(InternetCrackUrlW(&mut ctx, url_ptr, 0, 0, uc));
        assert_eq!(ctx.memory.read::<i32>(uc + 12), expected_scheme);
        assert_eq!(ctx.memory.read::<u16>(uc + 24), 0);
    }

    // file: URLs — pointer mode keeps raw path; buffer mode converts to DOS path (Wine tests/url.c:136-166).
    let file_cases = [
        (
            "file:///C:/Program%20Files/Atmel/STK500.xml",
            "/C:/Program%20Files/Atmel/STK500.xml",
            "C:\\Program Files\\Atmel\\STK500.xml",
        ),
        (
            "file://C:/Program%20Files/Atmel/..",
            "C:/Program%20Files/Atmel/..",
            "C:\\Program%20Files\\Atmel\\..\\",
        ),
        (
            "file:///C:/Program%20Files/Atmel/.",
            "/C:/Program%20Files/Atmel/.",
            "C:\\Program Files\\Atmel\\.\\",
        ),
    ];
    for (u, raw_path, dos_path) in file_cases {
        write_w(&mut ctx, url_ptr, u);
        ctx.memory
            .write::<[u32; 15]>(uc, [60, 0, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 1, 0, 0]);
        assert!(InternetCrackUrlW(&mut ctx, url_ptr, 0, 0, uc));
        assert_eq!(ctx.memory.read::<u32>(uc + 16), 0); // file: drive/empty host -> NULL
        let pp = ctx.memory.read::<u32>(uc + 44);
        let pl = ctx.memory.read::<u32>(uc + 48) as usize;
        assert_eq!(read_w(&ctx, pp, Some(pl)), raw_path);

        ctx.memory
            .write::<[u32; 15]>(uc, [60, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, path_buf, 128, 0, 0]);
        assert!(InternetCrackUrlW(&mut ctx, url_ptr, 0, 0, uc));
        assert_eq!(read_w(&ctx, path_buf, None), dos_path);
    }

    // N9: Wine dlls/wininet/tests/url.c:1300-1340 InternetCanonicalizeUrl_test + backslash/file:/.. cases.
    let canon = |ctx: &mut Context, input: &str, flags: u32| -> String {
        write_w(ctx, url_ptr, input);
        ctx.memory.write::<u32>(len_ptr, 256);
        assert!(InternetCanonicalizeUrlW(
            ctx, url_ptr, out_buf, len_ptr, flags
        ));
        read_w(ctx, out_buf, None)
    };
    let wine_src = "http://www.winehq.org/%27/ /./>/#>  ";
    assert_eq!(
        canon(&mut ctx, wine_src, 0),
        "http://www.winehq.org/%27/%20/%3E/#>"
    );
    assert_eq!(
        canon(&mut ctx, wine_src, 0x0200_0000),
        "http://www.winehq.org/%27/%20/%3E/#>"
    ); // ICU_BROWSER_MODE
    assert_eq!(
        canon(&mut ctx, wine_src, 0x8000_0000),
        "http://www.winehq.org/%27/%20/%3E/#>"
    ); // ICU_ESCAPE
    assert_eq!(
        canon(&mut ctx, wine_src, 0x1000_0000),
        "http://www.winehq.org/'/%20/%3E/#>"
    ); // ICU_DECODE
    assert_eq!(
        canon(&mut ctx, wine_src, 0x0000_1000),
        "http://www.winehq.org/%2527/%20/%3E/#>"
    ); // ICU_ENCODE_PERCENT
    assert_eq!(
        canon(&mut ctx, wine_src, 0x0400_0000),
        "http://www.winehq.org/%27/%20/>/#>"
    ); // ICU_ENCODE_SPACES_ONLY
    assert_eq!(
        canon(&mut ctx, wine_src, 0x2000_0000),
        "http://www.winehq.org/%27/ />/#>"
    ); // ICU_NO_ENCODE
    assert_eq!(
        canon(&mut ctx, wine_src, 0x0800_0000),
        "http://www.winehq.org/%27/%20/./%3E/#>"
    ); // ICU_NO_META
    // Backslash -> slash, trailing slash after .., and file: URL conversion
    // (Wine UrlCanonicalizeW + UrlEscapeW: with URL_ESCAPE_UNSAFE, WINE_URL_BASH_AS_SLASH turns \ -> /;
    // with ICU_NO_ENCODE, URL_WININET_COMPATIBILITY preserves DOS backslashes).
    assert_eq!(canon(&mut ctx, "http://a/b\\c", 0), "http://a/b/c");
    assert_eq!(canon(&mut ctx, "http://a/b/..", 0), "http://a/");
    assert_eq!(canon(&mut ctx, "http://a/b/.", 0), "http://a/b/");
    assert_eq!(
        canon(&mut ctx, "file:///c:/foo/bar/../baz", 0),
        "file://c:/foo/baz"
    );
    assert_eq!(
        canon(&mut ctx, "file:///c:/foo/bar/../baz", 0x2000_0000),
        "file://c:\\foo\\baz"
    );
    assert_eq!(canon(&mut ctx, "c:\\foo\\bar\\..", 0), "file://c:/foo/");
    assert_eq!(
        canon(&mut ctx, "c:\\foo\\bar\\..", 0x2000_0000),
        "file://c:\\foo\\"
    );
}

#[test]
fn wide_http_ftp_gopher_cookies_and_handles() {
    let mut ctx = crate::test_util::context();
    let host = 0x3000;
    let path = 0x3100;
    let hdrs = 0x3200;
    let buf = 0x3400;
    let len = 0x3600;
    let err_out = 0x3604;

    write_w(&mut ctx, host, "example.com");
    write_w(&mut ctx, path, "/index.html");
    write_w(&mut ctx, hdrs, "Accept: */*\r\n");

    let sess = InternetOpenW(&mut ctx, 0, 1, 0, 0, 0);
    assert_ne!(sess, 0);

    // Callback swap on wide variant
    assert_eq!(InternetSetStatusCallbackW(&mut ctx, sess, 0x40_2000), 0);
    assert_eq!(InternetSetStatusCallbackW(&mut ctx, sess, 0), 0x40_2000);

    // FTP/Gopher connect fails offline; HTTP connect succeeds
    assert_eq!(InternetConnectW(&mut ctx, sess, host, 21, 0, 0, 1, 0, 0), 0);
    assert_eq!(GetLastError(&mut ctx), 12007);
    let conn = InternetConnectW(&mut ctx, sess, host, 80, 0, 0, 3, 0, 0);
    assert_ne!(conn, 0);

    // InternetQueryOptionW reports handle types
    ctx.memory.write::<u32>(len, 4);
    assert!(InternetQueryOptionW(&mut ctx, conn, 9, buf, len));
    assert_eq!(ctx.memory.read::<u32>(buf), 4); // INTERNET_HANDLE_TYPE_CONNECT_HTTP

    let req = HttpOpenRequestW(&mut ctx, conn, 0, path, 0, 0, 0, 0, 0);
    assert_ne!(req, 0);
    ctx.memory.write::<u32>(len, 4);
    assert!(InternetQueryOptionW(&mut ctx, req, 9, buf, len));
    assert_eq!(ctx.memory.read::<u32>(buf), 13); // INTERNET_HANDLE_TYPE_HTTP_REQUEST

    assert!(HttpAddRequestHeadersW(&mut ctx, req, hdrs, u32::MAX, 0));
    assert!(!HttpSendRequestW(&mut ctx, req, 0, 0, 0, 0));
    assert_eq!(GetLastError(&mut ctx), 12007);
    assert!(!HttpSendRequestExW(&mut ctx, req, 0, 0, 0, 0));
    assert_eq!(GetLastError(&mut ctx), 12007);
    assert!(!HttpEndRequestW(&mut ctx, req, 0, 0, 0));
    assert_eq!(GetLastError(&mut ctx), 12019);
    assert!(!HttpQueryInfoW(&mut ctx, req, 19, buf, len, 0));
    assert_eq!(GetLastError(&mut ctx), 12150);

    // Data / write / pointer / find / error dlg / last response / set option
    assert!(!InternetQueryDataAvailable(&mut ctx, req, len, 0, 0));
    assert_eq!(GetLastError(&mut ctx), 12019);
    assert!(!InternetWriteFile(&mut ctx, req, buf, 4, len));
    assert_eq!(GetLastError(&mut ctx), 12019);
    assert_eq!(InternetSetFilePointer(&mut ctx, req, 0, 0, 0, 0), u32::MAX);
    assert!(!InternetFindNextFileW(&mut ctx, sess, buf));
    assert_eq!(GetLastError(&mut ctx), 12018);
    // Wine dlls/wininet/dialogs.c:486-615: !hWnd without NO_UI(0x08) -> ERROR_INVALID_HANDLE(6);
    // default dwError (12007) with NO_UI(0x08) -> ERROR_CANCELLED(1223), or ERROR_SUCCESS(0)
    // with FLAGS_ERROR_UI_FILTER_FOR_ERRORS(0x01).
    assert_eq!(InternetErrorDlg(&mut ctx, 0, req, 12007, 0, 0), 6);
    assert_eq!(InternetErrorDlg(&mut ctx, 0, req, 12007, 0x08, 0), 1223);
    assert_eq!(InternetErrorDlg(&mut ctx, 0, req, 12007, 0x08 | 0x01, 0), 0);
    ctx.memory.write::<u32>(len, 16);
    assert!(InternetGetLastResponseInfoW(&mut ctx, err_out, buf, len));
    assert_eq!(ctx.memory.read::<u32>(err_out), 0);
    assert_eq!(ctx.memory.read::<u32>(len), 0);
    assert!(!InternetSetOptionExW(&mut ctx, sess, 2, buf, 4, 0));
    assert_eq!(GetLastError(&mut ctx), 12009);

    // Cookies round-trip
    let url = 0x3800;
    let cname = 0x3900;
    let cval = 0x3940;
    write_w(&mut ctx, url, "http://cookie-test.example/");
    write_w(&mut ctx, cname, "sid");
    write_w(&mut ctx, cval, "abc123");
    ctx.memory.write::<u32>(len, 64);
    assert!(!InternetGetCookieW(&mut ctx, url, 0, buf, len));
    assert_eq!(GetLastError(&mut ctx), 259);
    assert!(InternetSetCookieW(&mut ctx, url, cname, cval));
    assert!(InternetGetCookieW(&mut ctx, url, 0, buf, len));
    assert_eq!(read_w(&ctx, buf, None), "sid=abc123");

    // OpenUrlW + FTP + Gopher offline refusals
    assert_eq!(InternetOpenUrlW(&mut ctx, sess, url, 0, 0, 0, 0), 0);
    assert_eq!(GetLastError(&mut ctx), 12007);
    assert!(!FtpCommandW(&mut ctx, conn, 0, 0, path, 0, 0));
    assert!(!FtpCreateDirectoryW(&mut ctx, conn, path));
    assert!(!FtpDeleteFileW(&mut ctx, conn, path));
    assert_eq!(FtpFindFirstFileW(&mut ctx, conn, path, buf, 0, 0), 0);
    assert!(!FtpGetCurrentDirectoryW(&mut ctx, conn, buf, len));
    assert!(!FtpGetFileW(&mut ctx, conn, path, path, 0, 0, 0, 0));
    assert_eq!(FtpOpenFileW(&mut ctx, conn, path, 0, 0, 0), 0);
    assert!(!FtpPutFileW(&mut ctx, conn, path, path, 0, 0));
    assert!(!FtpRemoveDirectoryW(&mut ctx, conn, path));
    assert!(!FtpRenameFileW(&mut ctx, conn, path, path));
    assert!(!FtpSetCurrentDirectoryW(&mut ctx, conn, path));
    assert!(!GopherCreateLocatorW(
        &mut ctx, host, 70, 0, path, 0, buf, len
    ));
    assert_eq!(GopherFindFirstFileW(&mut ctx, conn, path, 0, buf, 0, 0), 0);
    assert!(!GopherGetAttributeW(
        &mut ctx, conn, path, 0, buf, 16, len, 0, 0
    ));
    assert_eq!(GopherOpenFileW(&mut ctx, conn, path, 0, 0, 0), 0);

    assert!(InternetCloseHandle(&mut ctx, req));
    assert!(InternetCloseHandle(&mut ctx, conn));
    assert!(InternetCloseHandle(&mut ctx, sess));
}

#[test]
fn review_blocker_regressions() {
    let mut ctx = crate::test_util::context();
    let url_ptr = 0x4000;
    let uc = 0x4200;
    let host_buf = 0x4300;
    let path_buf = 0x4400;
    let out_buf = 0x4600;
    let len_ptr = 0x4800;
    let err_ptr = 0x4804;

    // Blocker 2: Wine tests/url.c:762-798 — keep ?query/#fragment in lpszUrlPath when
    // ExtraInfo is not requested, and split it when lpszExtraInfo==NULL && dwExtraInfoLength!=0.
    write_w(
        &mut ctx,
        url_ptr,
        "http://www.winehq.org/site/about?foo=bar&baz=1#frag",
    );
    ctx.memory.write::<[u32; 15]>(
        uc,
        [60, 0, 0, 0, host_buf, 64, 0, 0, 0, 0, 0, path_buf, 64, 0, 0],
    );
    assert!(InternetCrackUrlW(&mut ctx, url_ptr, 0, 0, uc));
    assert_eq!(read_w(&ctx, host_buf, None), "www.winehq.org");
    assert_eq!(
        read_w(&ctx, path_buf, None),
        "/site/about?foo=bar&baz=1#frag"
    );
    assert_eq!(ctx.memory.read::<u32>(uc + 48), 30);
    assert_eq!(ctx.memory.read::<u32>(uc + 56), 0);

    ctx.memory.write::<[u32; 15]>(
        uc,
        [
            60, 0, 0, 0, host_buf, 64, 0, 0, 0, 0, 0, path_buf, 64, 0, 64,
        ],
    );
    assert!(InternetCrackUrlW(&mut ctx, url_ptr, 0, 0, uc));
    assert_eq!(read_w(&ctx, path_buf, None), "/site/about");
    assert_eq!(ctx.memory.read::<u32>(uc + 48), 11);
    let extra_ptr = ctx.memory.read::<u32>(uc + 52);
    let extra_len = ctx.memory.read::<u32>(uc + 56) as usize;
    assert_eq!(extra_len, 19);
    assert_eq!(
        read_w(&ctx, extra_ptr, Some(extra_len)),
        "?foo=bar&baz=1#frag"
    );

    // Blocker 3: Wine cookie.c:759-771 — NULL buffer returns TRUE with BYTE count;
    // too-small buffer returns FALSE + ERROR_INSUFFICIENT_BUFFER with BYTE count;
    // success writes WCHAR count including NUL.
    let curl = 0x4900;
    let cname = 0x4980;
    let cval = 0x49c0;
    write_w(&mut ctx, curl, "http://cookie-units.example/");
    write_w(&mut ctx, cname, "k");
    write_w(&mut ctx, cval, "val"); // "k=val" -> 5 chars, 6 WCHARs w/ NUL, 12 bytes
    assert!(InternetSetCookieW(&mut ctx, curl, cname, cval));

    ctx.memory.write::<u32>(len_ptr, 0);
    assert!(InternetGetCookieW(&mut ctx, curl, 0, 0, len_ptr));
    assert_eq!(ctx.memory.read::<u32>(len_ptr), 12);

    ctx.memory.write::<u32>(len_ptr, 4);
    assert!(!InternetGetCookieW(&mut ctx, curl, 0, out_buf, len_ptr));
    assert_eq!(GetLastError(&mut ctx), 122);
    assert_eq!(ctx.memory.read::<u32>(len_ptr), 12);

    ctx.memory.write::<u32>(len_ptr, 6);
    assert!(InternetGetCookieW(&mut ctx, curl, 0, out_buf, len_ptr));
    assert_eq!(read_w(&ctx, out_buf, None), "k=val");
    assert_eq!(ctx.memory.read::<u32>(len_ptr), 6);

    // Blocker 4: Wine internet.c:1496-1515 — InternetGetLastResponseInfoW returns TRUE
    // with *lpdwError=0 and *lpdwBufferLength=0 even if lpszBuffer==NULL or *len==0.
    ctx.memory.write::<u32>(err_ptr, 99);
    ctx.memory.write::<u32>(len_ptr, 10);
    assert!(InternetGetLastResponseInfoW(&mut ctx, err_ptr, 0, len_ptr));
    assert_eq!(ctx.memory.read::<u32>(err_ptr), 0);
    assert_eq!(ctx.memory.read::<u32>(len_ptr), 0);

    ctx.memory.write::<u16>(out_buf, 0x1234);
    ctx.memory.write::<u32>(err_ptr, 77);
    ctx.memory.write::<u32>(len_ptr, 0);
    assert!(InternetGetLastResponseInfoW(
        &mut ctx, err_ptr, out_buf, len_ptr
    ));
    assert_eq!(ctx.memory.read::<u32>(err_ptr), 0);
    assert_eq!(ctx.memory.read::<u32>(len_ptr), 0);
    assert_eq!(ctx.memory.read::<u16>(out_buf), 0x1234);

    // Cleanup: InternetCanonicalizeUrlW rejects NULL buffer or *lpdwBufferLength==0 with 87.
    ctx.memory.write::<u32>(len_ptr, 64);
    assert!(!InternetCanonicalizeUrlW(&mut ctx, url_ptr, 0, len_ptr, 0));
    assert_eq!(GetLastError(&mut ctx), 87);
    ctx.memory.write::<u32>(len_ptr, 0);
    assert!(!InternetCanonicalizeUrlW(
        &mut ctx, url_ptr, out_buf, len_ptr, 0
    ));
    assert_eq!(GetLastError(&mut ctx), 87);

    // Blocker 1: Bad user pointers (null page + past guest memory) fail cleanly without panic.
    let sess = InternetOpenW(&mut ctx, 0, 1, 0, 0, 0);
    for bad in [0x100u32, 0xffff_fff0u32] {
        assert!(!InternetCrackUrlW(&mut ctx, url_ptr, 0, 0, bad));
        assert_eq!(GetLastError(&mut ctx), 87);
        assert!(!InternetCanonicalizeUrlW(
            &mut ctx, url_ptr, out_buf, bad, 0
        ));
        assert_eq!(GetLastError(&mut ctx), 87);
        assert!(!InternetGetCookieW(&mut ctx, curl, 0, 0, bad));
        assert_eq!(GetLastError(&mut ctx), 87);
        assert!(!InternetGetLastResponseInfoW(
            &mut ctx, bad, out_buf, len_ptr
        ));
        assert_eq!(GetLastError(&mut ctx), 87);
        assert!(!InternetQueryOptionW(&mut ctx, sess, 9, out_buf, bad));
        assert_eq!(GetLastError(&mut ctx), 87);
        ctx.memory.write::<u32>(len_ptr, 4);
        assert!(!InternetQueryOptionW(&mut ctx, sess, 9, bad, len_ptr));
        assert_eq!(GetLastError(&mut ctx), 87);
    }
    assert!(InternetCloseHandle(&mut ctx, sess));
}

#[test]
fn close_handle_invalidates_children_and_http_errors_match_wine() {
    let mut ctx = crate::test_util::context();
    let host = 0x5000;
    let path = 0x5100;
    let hdr1 = 0x5200;
    let hdr2 = 0x5280;
    let buf = 0x5400;
    let len = 0x5600;
    write_w(&mut ctx, host, "example.com");
    write_w(&mut ctx, path, "/test");
    write_w(&mut ctx, hdr1, "X-Test: one\r\n");
    write_w(&mut ctx, hdr2, "x-test: two\r\n");

    let sess = InternetOpenW(&mut ctx, 0, 1, 0, 0, 0);
    let conn = InternetConnectW(&mut ctx, sess, host, 80, 0, 0, 3, 0, 0);
    let req = HttpOpenRequestW(&mut ctx, conn, 0, path, 0, 0, 0, 0, 0);
    assert_ne!(req, 0);

    // N10: HttpAddRequestHeadersW — NULL headers -> TRUE; ADD_IF_NEW fails on duplicate
    // (ERROR_HTTP_INVALID_HEADER = 12153); unhandled modifier logs faked!.
    assert!(HttpAddRequestHeadersW(&mut ctx, req, 0, 0, 0));
    assert!(HttpAddRequestHeadersW(
        &mut ctx,
        req,
        hdr1,
        u32::MAX,
        0x1000_0000
    ));
    assert!(!HttpAddRequestHeadersW(
        &mut ctx,
        req,
        hdr2,
        u32::MAX,
        0x1000_0000
    ));
    assert_eq!(GetLastError(&mut ctx), 12153);
    assert!(HttpAddRequestHeadersW(
        &mut ctx,
        req,
        hdr2,
        u32::MAX,
        0x8000_0000
    ));
    assert!(HttpAddRequestHeadersW(
        &mut ctx,
        req,
        hdr2,
        u32::MAX,
        0x4000_0000
    ));
    assert!(
        crate::faked::snapshot()
            .iter()
            .any(|(_, area, what, _)| *area == "wininet" && what.contains("dwModifiers"))
    );

    // N10: unknown handles return ERROR_INTERNET_INCORRECT_HANDLE_TYPE (12018), not 6.
    let bogus = 0x00ff_9999;
    assert_eq!(HttpOpenRequestW(&mut ctx, bogus, 0, path, 0, 0, 0, 0, 0), 0);
    assert_eq!(GetLastError(&mut ctx), 12018);
    assert!(!HttpAddRequestHeadersW(&mut ctx, bogus, hdr1, u32::MAX, 0));
    assert_eq!(GetLastError(&mut ctx), 12018);
    assert!(!HttpSendRequestW(&mut ctx, bogus, 0, 0, 0, 0));
    assert_eq!(GetLastError(&mut ctx), 12018);
    assert!(!HttpSendRequestExW(&mut ctx, bogus, 0, 0, 0, 0));
    assert_eq!(GetLastError(&mut ctx), 12018);
    assert!(!HttpEndRequestW(&mut ctx, bogus, 0, 0, 0));
    assert_eq!(GetLastError(&mut ctx), 12018);

    // N10: HttpEndRequestW rejects non-NULL lpBuffersOut with ERROR_INVALID_PARAMETER (87).
    assert!(!HttpEndRequestW(&mut ctx, req, buf, 0, 0));
    assert_eq!(GetLastError(&mut ctx), 87);

    // N10: InternetReadFile on unsent HTTP request returns 12019 (Wine tests/http.c:884).
    ctx.memory.write::<u32>(len, 99);
    assert!(!InternetReadFile(&mut ctx, req, buf, 16, len));
    assert_eq!(GetLastError(&mut ctx), 12019);
    assert_eq!(ctx.memory.read::<u32>(len), 0);

    // N11: InternetErrorDlg Wine dwError cases.
    assert_eq!(InternetErrorDlg(&mut ctx, 0, req, 12161, 0x08, 0), 12162); // COOKIE_NEEDS_CONFIRMATION -> DECLINED
    assert_eq!(InternetErrorDlg(&mut ctx, 0, req, 12038, 0x08, 0), 1223); // SEC_CERT_CN_INVALID -> CANCELLED
    assert_eq!(InternetErrorDlg(&mut ctx, 0, 0, 12044, 0x08, 0), 87); // CLIENT_AUTH_CERT_NEEDED without req -> 87
    assert_eq!(InternetErrorDlg(&mut ctx, 0, req, 12040, 0x08, 0), 0); // HTTPS_TO_HTTP_ON_REDIR + NO_UI -> 0
    assert_eq!(InternetErrorDlg(&mut ctx, 1, req, 12040, 0, 0), 1223); // HTTPS_TO_HTTP_ON_REDIR w/ UI -> CANCELLED
    assert_eq!(InternetErrorDlg(&mut ctx, 1, req, 12039, 0, 0), 0); // HTTP_TO_HTTPS_ON_REDIR -> 0
    assert_eq!(InternetErrorDlg(&mut ctx, 0, sess, 12038, 0x08, 0), 0); // non-request handle -> 0

    // N7: closing parent invalidates child connections and requests (Wine invalidate_handle).
    assert!(InternetCloseHandle(&mut ctx, sess));
    assert!(!InternetCloseHandle(&mut ctx, conn));
    assert_eq!(GetLastError(&mut ctx), 6);
    assert!(!InternetCloseHandle(&mut ctx, req));
    assert_eq!(GetLastError(&mut ctx), 6);
    ctx.memory.write::<u32>(len, 4);
    assert!(!InternetQueryOptionW(&mut ctx, req, 9, buf, len));
    assert_eq!(GetLastError(&mut ctx), 6);

    // Closing connection invalidates its request while keeping session alive.
    let s2 = InternetOpenW(&mut ctx, 0, 1, 0, 0, 0);
    let c2 = InternetConnectW(&mut ctx, s2, host, 80, 0, 0, 3, 0, 0);
    let r2 = HttpOpenRequestW(&mut ctx, c2, 0, path, 0, 0, 0, 0, 0);
    assert!(InternetCloseHandle(&mut ctx, c2));
    assert!(!InternetCloseHandle(&mut ctx, r2));
    assert_eq!(GetLastError(&mut ctx), 6);
    assert!(InternetCloseHandle(&mut ctx, s2));
}

#[test]
fn cookies_match_wine_domain_path_and_attributes() {
    let mut ctx = crate::test_util::context();
    let url = 0x6000;
    let data = 0x6200;
    let buf = 0x6400;
    let len = 0x6800;

    // Wine dlls/wininet/tests/internet.c test_complicated_cookie (distinct domain so tests do not collide).
    let set = |ctx: &mut Context, u: &str, d: &str| -> bool {
        write_w(ctx, url, u);
        write_w(ctx, data, d);
        InternetSetCookieW(ctx, url, 0, data)
    };
    let get = |ctx: &mut Context, u: &str| -> Option<String> {
        write_w(ctx, url, u);
        ctx.memory.write::<u32>(len, 256);
        if InternetGetCookieW(ctx, url, 0, buf, len) {
            Some(read_w(ctx, buf, None))
        } else {
            None
        }
    };

    assert!(set(
        &mut ctx,
        "http://www.n6-cookie.example/bar",
        "A=B; domain=.n6-cookie.example"
    ));
    assert!(set(
        &mut ctx,
        "http://www.n6-cookie.example/bar",
        "C=D; domain=.n6-cookie.example; path=/"
    ));
    assert!(set(
        &mut ctx,
        "http://www.n6-cookie.example",
        "E=F; domain=n6-cookie.example"
    ));
    assert!(set(
        &mut ctx,
        "http://www.n6-cookie.example",
        "G=H; domain=.n6-cookie.example; invalid=attr; path=/foo"
    ));
    assert!(set(
        &mut ctx,
        "http://www.n6-cookie.example/bar.html",
        "I=J; domain=.n6-cookie.example"
    ));
    assert!(set(
        &mut ctx,
        "http://www.n6-cookie.example/bar/",
        "K=L; domain=.n6-cookie.example"
    ));
    assert!(set(
        &mut ctx,
        "http://www.n6-cookie.example/bar/",
        "M=N; domain=.n6-cookie.example; path=/foo/"
    ));
    assert!(set(
        &mut ctx,
        "http://www.n6-cookie.example/bar/",
        "O=P; secure; path=/bar"
    ));

    // http://testing.n6-cookie.example -> A=B, C=D, E=F, I=J (length 18, 19 WCHARs / 38 bytes).
    write_w(&mut ctx, url, "http://testing.n6-cookie.example");
    ctx.memory.write::<u32>(len, 1024);
    assert!(InternetGetCookieW(&mut ctx, url, 0, 0, len));
    assert_eq!(ctx.memory.read::<u32>(len), 38);
    let root = get(&mut ctx, "http://testing.n6-cookie.example").unwrap_or_default();
    assert_eq!(root.len(), 18);
    for want in ["A=B", "C=D", "E=F", "I=J"] {
        assert!(root.contains(want), "missing {want} in {root}");
    }
    for unwant in ["G=H", "K=L", "M=N", "O=P"] {
        assert!(!root.contains(unwant), "unexpected {unwant} in {root}");
    }

    // /foobar -> path "/" (no G=H); /foobar/ -> path "/foobar/" (has G=H, no M=N);
    // /foo/bar -> path "/foo/" (has G=H and M=N); /bar/foo -> path "/bar/" (has K=L).
    let foobar = get(&mut ctx, "http://testing.n6-cookie.example/foobar").unwrap_or_default();
    assert!(!foobar.contains("G=H"));
    let foobar_dir = get(&mut ctx, "http://testing.n6-cookie.example/foobar/").unwrap_or_default();
    assert!(foobar_dir.contains("G=H"));
    assert!(!foobar_dir.contains("M=N"));
    let foo_bar = get(&mut ctx, "http://testing.n6-cookie.example/foo/bar").unwrap_or_default();
    assert!(foo_bar.contains("G=H"));
    assert!(foo_bar.contains("M=N"));
    let bar_foo = get(&mut ctx, "http://testing.n6-cookie.example/bar/foo").unwrap_or_default();
    assert!(bar_foo.contains("K=L"));
    assert!(!bar_foo.contains("O=P"));

    // Secure cookie O=P returned only on https://www.n6-cookie.example/bar/.
    let https_bar = get(&mut ctx, "https://www.n6-cookie.example/bar/").unwrap_or_default();
    assert!(https_bar.contains("O=P"));

    // Expires attribute: future date accepted + faked!; past date removes cookie; empty expires keeps session cookie.
    assert!(set(
        &mut ctx,
        "http://testing.n6-cookie.example",
        "Q=R; expires="
    ));
    assert!(
        get(&mut ctx, "http://testing.n6-cookie.example/")
            .unwrap_or_default()
            .contains("Q=R")
    );
    assert!(set(
        &mut ctx,
        "http://testing.n6-cookie.example",
        "A=B; expires=Fri, 01-Jan-2038 00:00:00 GMT"
    ));
    assert!(
        crate::faked::snapshot()
            .iter()
            .any(|(_, area, what, _)| *area == "wininet" && what.contains("expires"))
    );
    assert!(set(
        &mut ctx,
        "http://testing.n6-cookie.example",
        "Q=R; expires=Thu, 01-Jan-1970 00:00:00 GMT"
    ));
    assert!(
        !get(&mut ctx, "http://testing.n6-cookie.example/")
            .unwrap_or_default()
            .contains("Q=R")
    );

    // Illegal domain -> ERROR_INVALID_PARAMETER (87); httponly -> ERROR_INVALID_OPERATION (4317).
    assert!(!set(
        &mut ctx,
        "http://www.aaa.n6-cookie.example/bar",
        "E=F; domain=different.com"
    ));
    assert_eq!(GetLastError(&mut ctx), 87);
    assert!(!set(
        &mut ctx,
        "http://www.aaa.n6-cookie.example/bar",
        "H=1; httponly"
    ));
    assert_eq!(GetLastError(&mut ctx), 4317);

    // Invalid URLs (Wine test_cookie_url & test_null).
    write_w(&mut ctx, url, "about:blank");
    ctx.memory.write::<u32>(len, 64);
    assert!(!InternetGetCookieW(&mut ctx, url, 0, buf, len));
    assert_eq!(GetLastError(&mut ctx), 87);
    assert!(!set(&mut ctx, "server", "server"));
    assert_eq!(GetLastError(&mut ctx), 12006);
    assert!(!set(&mut ctx, "http://", "server"));
    // No matching cookies sets ERROR_NO_MORE_ITEMS (259) without overwriting *lpdwSize (Wine cookie.c:773).
    write_w(&mut ctx, url, "http://no-cookies-here.example/");
    ctx.memory.write::<u32>(len, 1024);
    assert!(!InternetGetCookieW(&mut ctx, url, 0, 0, len));
    assert_eq!(GetLastError(&mut ctx), 259);
    assert_eq!(ctx.memory.read::<u32>(len), 1024);
}
