//! PathRemoveFileSpecW and StrStrIW against Wine's tests.

use super::*;

fn put_w(ctx: &mut Context, at: u32, s: &str) -> u32 {
    let mut b: Vec<u8> = s.encode_utf16().flat_map(u16::to_le_bytes).collect();
    b.extend([0, 0]);
    assert!(crate::guest::write_bytes(&mut ctx.memory, at, &b));
    at
}

fn get_w(ctx: &Context, at: u32) -> String {
    String::from_utf16_lossy(&read_w(ctx, at).unwrap_or_default())
}

/// Ported from Wine's dlls/kernelbase/tests/path.c test_path_manipulation: (path,
/// remove_file_ret, remove_file), the rows without a \\?\Volume prefix.
#[test]
fn path_remove_file_spec_w_wine_table() {
    let rows: &[(&str, bool, &str)] = &[
        ("Q:", false, "Q:"),
        ("|:", true, ""),
        ("Q:\\\\", true, "Q:\\"),
        ("Q:\\\\test1", true, "Q:\\"),
        ("Q:\\test1\\test2", true, "Q:\\test1"),
        ("Q:\\test1\\\\test2", true, "Q:\\test1"),
        ("Q:\\test1\\\\\\test2", true, "Q:\\test1\\"),
        ("Q:\\test1\\test2\\", true, "Q:\\test1\\test2"),
        ("Q:\\test1\\\\test2\\", true, "Q:\\test1\\\\test2"),
        ("Q:\\test1\\test2\\\\", true, "Q:\\test1\\test2"),
        ("Q:/test1/test2", true, "Q:"),
        ("Q:/test1\\test2", true, "Q:/test1"),
        ("0:/test1/test2", true, ""),
        ("test", true, ""),
        ("\\\\?\\Q:\\", false, "\\\\?\\Q:\\"),
        ("\\\\?\\Q:\\a", true, "\\\\?\\Q:\\"),
        ("\\\\?\\Q:\\\\", true, "\\\\?\\Q:\\"),
        ("\\\\?\\Q:", false, "\\\\?\\Q:"),
        ("\\\\?\\aa\\", true, "\\\\?\\aa"),
        ("\\\\?\\aa", true, "\\\\?"),
        ("\\\\.\\Q:\\", true, "\\\\.\\Q:"),
        ("\\\\.\\Q:", true, "\\\\."),
        ("\\\\.\\", true, "\\\\."),
        ("\\\\?\\", true, "\\\\?"),
        ("?", true, ""),
        ("\\?", true, "\\"),
        ("\\\\?", true, "\\"),
        ("\\\\*", true, "\\\\"),
        ("\\\\\\a", true, "\\\\\\"),
        ("\\\\\\\\.", true, "\\\\"),
        ("\\\\a", true, "\\\\"),
        ("\\\\a\\", true, "\\\\a"),
        ("\\\\a\\Q:\\", true, "\\\\a\\Q:"),
        ("\\\\a\\Q:", true, "\\\\a"),
        ("\\\\aa\\b\\c", true, "\\\\aa\\b"),
        ("\\\\Q:", false, "\\\\Q:"),
        ("\\\\\\Q:", true, "\\\\\\"),
        ("\\??\\Q:\\", true, "\\??\\Q:"),
        ("||||Q:\\aaa", true, "||||Q:"),
        ("\\\\\\\\Q:\\", true, "\\\\\\\\Q:"),
        ("\\\\\\\\Q:", true, "\\\\"),
        ("\\\\", false, "\\\\"),
        ("\\\\\\\\\\\\", true, "\\\\\\\\"),
        ("\\", false, "\\"),
        ("\\a", true, "\\"),
        ("\\a\\b", true, "\\a"),
        ("\\\\a\\\\b", true, "\\\\a"),
    ];
    let mut ctx = crate::test_util::context();
    for &(path, ret, expect) in rows {
        let p = put_w(&mut ctx, 0x3000, path);
        assert_eq!(PathRemoveFileSpecW(&mut ctx, p), ret, "{path:?}");
        assert_eq!(get_w(&ctx, p), expect, "{path:?}");
    }
    // A volume GUID path's root is 49 characters: nothing past it is FALSE.
    let vol = "\\\\?\\Volume{e51a1864-6f2d-4019-b73d-f4e60e600c26}\\";
    let p = put_w(&mut ctx, 0x3000, vol);
    assert!(!PathRemoveFileSpecW(&mut ctx, p));
    let p = put_w(&mut ctx, 0x3000, &format!("{vol}dir"));
    assert!(PathRemoveFileSpecW(&mut ctx, p));
    assert_eq!(get_w(&ctx, p), vol);
    // NULL and empty: FALSE.
    assert!(!PathRemoveFileSpecW(&mut ctx, 0));
    let p = put_w(&mut ctx, 0x3000, "");
    assert!(!PathRemoveFileSpecW(&mut ctx, p));
    // Crysis's case: its own module path.
    let p = put_w(&mut ctx, 0x3000, "C:\\Games\\Crysis\\Bin32\\Crysis.exe");
    assert!(PathRemoveFileSpecW(&mut ctx, p));
    assert_eq!(get_w(&ctx, p), "C:\\Games\\Crysis\\Bin32");
}

/// Ported from Wine's dlls/shlwapi/tests/string.c test_StrStrIW.
#[test]
fn str_str_i_w_wine_cases() {
    crate::test_util::in_own_process(concat!(module_path!(), "::str_str_i_w_wine_cases"), || {
        crate::kernel32::init_state(0, 0..0);
        let mut ctx = crate::test_util::context();
        let hay = put_w(&mut ctx, 0x3000, "DeAdBeEf");
        let empty = put_w(&mut ctx, 0x3100, "");
        assert_eq!(StrStrIW(&mut ctx, empty, empty), 0);
        for (search, expect) in [
            ("", None),
            ("DeAd", Some(0)),
            ("dead", Some(0)),
            ("AdBe", Some(2)),
            ("adbe", Some(2)),
            ("BeEf", Some(4)),
            ("beef", Some(4)),
            ("cafe", None),
        ] {
            let s = put_w(&mut ctx, 0x3200, search);
            let want = expect.map_or(0, |i: u32| hay + 2 * i);
            assert_eq!(StrStrIW(&mut ctx, hay, s), want, "{search:?}");
        }
        // NULL either side: NULL (the Win2k-crashing cases, Wine's answer).
        assert_eq!(StrStrIW(&mut ctx, 0, hay), 0);
        assert_eq!(StrStrIW(&mut ctx, hay, 0), 0);
    });
}

/// StrStrIW compares in the thread's locale (Wine: dlls/kernelbase/string.c StrStrIW ->
/// StrCmpNIW -> CompareStringW(GetThreadLocale(), NORM_IGNORECASE)), not the user default:
/// after SetThreadLocale to a locale whose sort has no section of its own, CompareStringW is
/// handed that locale, which it notes in the faked registry (kernel32/strings.rs sort_for_lcid).
#[test]
fn str_str_i_w_uses_thread_locale() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::str_str_i_w_uses_thread_locale"),
        || {
            crate::kernel32::init_state(0, 0..0);
            let mut ctx = crate::test_util::context();
            let hay = put_w(&mut ctx, 0x3000, "DeAdBeEf");
            let s = put_w(&mut ctx, 0x3200, "beef");
            let noted = || {
                crate::faked::snapshot()
                    .iter()
                    .any(|(_, a, w, _)| *a == "kernel32" && w.contains("no section of its own"))
            };
            assert_eq!(StrStrIW(&mut ctx, hay, s), hay + 8);
            assert!(!noted(), "the user default (en-US) has the default sort");
            // de-DE (0x407): a carried locale with no sort section of its own.
            assert!(crate::kernel32::SetThreadLocale(&mut ctx, 0x407));
            assert_eq!(crate::kernel32::GetThreadLocale(&mut ctx), 0x407);
            assert_eq!(StrStrIW(&mut ctx, hay, s), hay + 8);
            assert!(noted(), "CompareStringW was given the thread locale");
        },
    );
}
