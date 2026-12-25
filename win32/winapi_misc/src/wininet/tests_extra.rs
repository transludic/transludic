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

    // Bad dwStructSize -> FALSE / ERROR_INVALID_PARAMETER
    ctx.memory.write::<u32>(uc, 40);
    assert!(!InternetCrackUrlW(&mut ctx, url_ptr, 0, 0, uc));
    assert_eq!(GetLastError(&mut ctx), 87);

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
    assert_eq!(InternetErrorDlg(&mut ctx, 0, req, 12007, 0, 0), 6);
    assert_eq!(InternetErrorDlg(&mut ctx, 0, req, 12007, 0x04, 0), 0);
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
