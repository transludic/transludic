//! InternetCanonicalizeUrlW against Wine's shlwapi UrlCanonicalizeA tables (dlls/shlwapi/tests/url.c).
//!
//! The export behaves like UrlCanonicalize with URL_WININET_COMPATIBILITY and, unless ICU_NO_ENCODE is given,
//! URL_ESCAPE_UNSAFE. The ICU_* bits equal the URL_* bits, except that ICU_NO_ENCODE is the inverse of
//! URL_ESCAPE_UNSAFE, so a row's URL_* flags translate to ICU flags by flipping that one bit. Rows for
//! UrlCanonicalize without WININET_COMPATIBILITY or with URL_FILE_USE_PATHURL cannot be reached through
//! the export and are not run (see questions.md).

use super::*;

#[path = "tests_canon_rows.rs"]
mod rows;

use super::canon::{EscapeFlags, escape};

const URL_ESCAPE_UNSAFE: u32 = 0x2000_0000;
const URL_WININET_COMPATIBILITY: u32 = 0x8000_0000;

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
    for i in 0..1024u32 {
        let u = ctx.memory.read::<u16>(addr + i * 2);
        if u == 0 {
            break;
        }
        out.push(u);
    }
    String::from_utf16_lossy(&out)
}

const URL_PTR: u32 = 0x2000;
const LEN_PTR: u32 = 0x2f00;
const OUT_BUF: u32 = 0x3000;

/// Canonicalizes `url` as UrlCanonicalizeW(url, buf, &len, url_flags | URL_WININET_COMPATIBILITY) would.
fn canon(ctx: &mut Context, url: &str, url_flags: u32) -> Option<String> {
    let icu = (url_flags & !URL_WININET_COMPATIBILITY) ^ URL_ESCAPE_UNSAFE;
    write_w(ctx, URL_PTR, url);
    ctx.memory.write::<u32>(LEN_PTR, 1024);
    if InternetCanonicalizeUrlW(ctx, URL_PTR, OUT_BUF, LEN_PTR, icu) {
        Some(read_w(ctx, OUT_BUF))
    } else {
        None
    }
}

/// Rows whose result differs from Wine's on purpose-less grounds: no rule found in the documentation or
/// in the other rows explains them (questions.md, Q1 and Q2). A row listed here must still differ; one
/// that starts to pass has to be taken off the list.
const KNOWN_DIFFERENCES: &[(&str, u32)] = &[
    // Q1: a backslash next to dots at the start of a rooted path in a scheme-less or unknown-scheme URL.
    ("/\\././a", 0),
    ("wine:/\\././a", 0),
    ("/\\/././a", 0),
    ("wine:/\\/././a", 0),
    ("/\\/././a/", 0),
    ("wine:/\\/././a/", 0),
    // Q2: '#' then a backslash then '?' in a file: URL is not reordered.
    ("file://a/b#\\?c\\d", 0x8000_0000),
];

fn check(ctx: &mut Context, url: &str, url_flags: u32, expect: &str, bad: &mut Vec<String>) {
    // InternetCanonicalizeUrl always sets WININET_COMPATIBILITY and cannot set URL_FILE_USE_PATHURL.
    const PATHURL: u32 = 0x0001_0000;
    if url_flags & PATHURL != 0 {
        return;
    }
    let got = canon(ctx, url, url_flags | URL_WININET_COMPATIBILITY);
    let known = KNOWN_DIFFERENCES
        .iter()
        .any(|&(u, f)| u == url && f == url_flags);
    if known {
        if got.as_deref() == Some(expect) {
            bad.push(format!(
                "{url:?} flags {url_flags:#x} now passes: take it off KNOWN_DIFFERENCES"
            ));
        }
        return;
    }
    if got.as_deref() != Some(expect) {
        bad.push(format!(
            "{url:?} flags {url_flags:#x}: expected {expect:?}, got {got:?}"
        ));
    }
}

fn report(name: &str, bad: Vec<String>) {
    assert!(
        bad.is_empty(),
        "{name}: {} rows differ from Wine:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

#[test]
fn canonicalize_unknown_scheme_rows() {
    let mut ctx = crate::test_util::context();
    let mut bad = Vec::new();
    for &(url, fl, expect, _) in rows::UNK {
        check(&mut ctx, url, fl, expect, &mut bad);
        check(
            &mut ctx,
            &format!("wine:{url}"),
            fl,
            &format!("wine:{expect}"),
            &mut bad,
        );
    }
    report("unk_scheme_tests", bad);
}

#[test]
fn canonicalize_http_like_rows() {
    // Wine url.c:2101-2124: the same rows under eleven schemes; ftp, local, res and wais keep backslashes.
    const PREFIXES: &[(&str, bool)] = &[
        ("ftp", true),
        ("gopher", false),
        ("http", false),
        ("https", false),
        ("local", true),
        ("news", false),
        ("nntp", false),
        ("res", true),
        ("snews", false),
        ("telnet", false),
        ("wais", true),
    ];
    let mut ctx = crate::test_util::context();
    let mut bad = Vec::new();
    for &(url, fl, expect, expect_ftp) in rows::HTTP {
        for &(prefix, ftp_like) in PREFIXES {
            let want = match expect_ftp {
                Some(e) if ftp_like => e,
                _ => expect,
            };
            check(
                &mut ctx,
                &format!("{prefix}:{url}"),
                fl,
                &format!("{prefix}:{want}"),
                &mut bad,
            );
        }
    }
    report("http_tests", bad);
}

#[test]
fn canonicalize_opaque_scheme_rows() {
    let mut ctx = crate::test_util::context();
    let mut bad = Vec::new();
    for &(url, fl, expect, _) in rows::OPAQUE {
        for prefix in ["about", "javascript", "mailto", "shell", "vbscript"] {
            check(
                &mut ctx,
                &format!("{prefix}:{url}"),
                fl,
                &format!("{prefix}:{expect}"),
                &mut bad,
            );
        }
    }
    report("opaque_tests", bad);
}

#[test]
fn canonicalize_file_rows() {
    let mut ctx = crate::test_util::context();
    let mut bad = Vec::new();
    for &(url, fl, expect, _) in rows::FILE {
        check(&mut ctx, url, fl, expect, &mut bad);
    }
    report("file_tests", bad);
}

#[test]
fn canonicalize_misc_rows() {
    let mut ctx = crate::test_util::context();
    let mut bad = Vec::new();
    for &(url, fl, expect, _) in rows::MISC {
        check(&mut ctx, url, fl, expect, &mut bad);
    }
    // Wine url.c:1998-1999: the mk: row split over two lines in the table above.
    let mk = "mk:@MSITStore:C:\\Program Files/AutoCAD 2008\\Help/acad_acg.chm::/WSfacf1429558a55de1a7524c1004e616f8b-322b.htm";
    check(&mut ctx, mk, 0, mk, &mut bad);
    report("misc_tests", bad);
}

fn units(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

#[test]
fn escape_rows_by_scheme() {
    // Wine url.c:83-163 TEST_ESCAPE (UrlEscapeA): which characters escape depends on the scheme.
    // URL_ESCAPE_SEGMENT_ONLY (0x2000) has no ICU_* flag, so those rows are not reachable.
    const SEGMENT_ONLY: u32 = 0x2000;
    const SPACES_ONLY: u32 = 0x0400_0000;
    const PERCENT: u32 = 0x1000;
    let mut bad = Vec::new();
    for &(url, fl, expect, _) in rows::ESCAPE {
        if fl & SEGMENT_ONLY != 0 {
            continue;
        }
        let flags = EscapeFlags {
            spaces_only: fl & SPACES_ONLY != 0,
            percent: fl & PERCENT != 0,
        };
        let got = String::from_utf16_lossy(&escape(&units(url), flags));
        if got != expect {
            bad.push(format!(
                "{url:?} flags {fl:#x}: expected {expect:?}, got {got:?}"
            ));
        }
    }
    report("TEST_ESCAPE", bad);
}

#[test]
fn canonicalize_default_flags_escape_by_scheme() {
    // Default ICU flags (WININET_COMPATIBILITY | ESCAPE_UNSAFE): the rewritten URL goes through UrlEscapeW,
    // whose rules depend on the scheme. Each expectation composes a canonicalize row with a TEST_ESCAPE row:
    //  - network path: url.c:1800 (`\\a/b &c` -> `file://\\a\b &c`), TEST_ESCAPE `file://////foo/bar\baz` ->
    //    `file://foo/bar/baz` (four slashes after `file:` fold to two, backslashes turn to slashes);
    //  - '#' in file: and '&' anywhere: TEST_ESCAPE `file:///f o^&`{}|][\"<>\%o/b#a r\baz`;
    //  - mailto: TEST_ESCAPE `mailto:fo/o@b\%a?\r.b#\az` -> `mailto:fo%2Fo@b%5C%a%3F%5Cr.b%23%5Caz`;
    //  - `http:foo/bar` (no slash after the colon): TEST_ESCAPE `http:foo/bar\ba?z\` -> `http:foo%2Fbar%2Fba?z\`.
    let mut ctx = crate::test_util::context();
    let mut bad = Vec::new();
    for (url, expect) in [
        ("\\\\server\\share\\x.htm", "file://server/share/x.htm"),
        ("file://server/share/x.htm", "file://server/share/x.htm"),
        ("\\\\a/b &c", "file://a/b%20%26c"),
        ("file:///c:/c#notes.txt", "file://c:/c%23notes.txt"),
        ("http://a/b&c", "http://a/b%26c"),
        ("mailto:x@y?subject=a b", "mailto:x@y%3Fsubject=a%20b"),
        ("http:foo/bar", "http:foo%2Fbar"),
    ] {
        check(&mut ctx, url, URL_ESCAPE_UNSAFE, expect, &mut bad);
    }
    report("default flags", bad);
}

#[test]
fn canonicalize_decode_stops_at_an_escaped_nul() {
    // Wine kernelbase/path.c UrlCanonicalizeW: after the in-place unescape the string length is taken with
    // wcslen, so text after an escaped NUL is gone and the length does not count it.
    let mut ctx = crate::test_util::context();
    write_w(&mut ctx, URL_PTR, "http://a/b%00c");
    ctx.memory.write::<u32>(LEN_PTR, 64);
    assert!(InternetCanonicalizeUrlW(
        &mut ctx,
        URL_PTR,
        OUT_BUF,
        LEN_PTR,
        0x1000_0000
    ));
    assert_eq!(read_w(&ctx, OUT_BUF), "http://a/b");
    assert_eq!(ctx.memory.read::<u32>(LEN_PTR), 10);
}
