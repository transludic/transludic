//! The msvcrt functions Microsoft's d3dx9_27 imports that the C runtime lacked: _clearfp,
//! _strdate, _strtime, _tempnam (deusex-web plans/BUNDLED_MS_DLLS.md). Expected values:
//! Microsoft's documentation of _strdate ("mm/dd/yy", year in two digits) and _strtime
//! ("hh:mm:ss", 24-hour) and _tempnam (TMP when it names a directory, else `dir`, else the
//! current directory when `dir` is NULL; NULL when neither exists), Wine's dlls/msvcrt/file.c
//! for _tempnam's name (GetTempFileName's, its file deleted again) and dlls/msvcrt/math.c
//! _clearfp.

use runtime::Context;

use super::tests::{ctx, get, put};
use super::*;
use crate::test_util::in_own_process;

#[test]
fn clearfp_reports_no_pending_exceptions() {
    in_own_process(
        concat!(module_path!(), "::clearfp_reports_no_pending_exceptions"),
        || {
            let mut ctx = ctx();
            assert_eq!(_clearfp(&mut ctx), 0);
            assert_eq!(_clearfp(&mut ctx), 0, "nothing set since");
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|&(kind, area, what, n)| {
                        kind == "ignores"
                            && area == "msvcrt"
                            && what.starts_with("_clearfp:")
                            && n == 2
                    })
            );
        },
    );
}

#[test]
fn date_and_time_text() {
    // 2000-02-29 01:02:03 (a leap day, a year ending in 00) and 1999-12-31 23:59:59.
    let leap = 951_782_400 + 3723;
    assert_eq!(time::date_time_text(leap, true), b"02/29/00\0");
    assert_eq!(time::date_time_text(leap, false), b"01:02:03\0");
    assert_eq!(time::date_time_text(946_684_799, true), b"12/31/99\0");
    assert_eq!(time::date_time_text(946_684_799, false), b"23:59:59\0");
    assert_eq!(time::date_time_text(0, true), b"01/01/70\0");
    assert_eq!(time::date_time_text(0, false), b"00:00:00\0");
    // 2026-12-09 13:05:00 (afternoon: 24-hour).
    assert_eq!(time::date_time_text(1_796_821_500, true), b"12/09/26\0");
    assert_eq!(time::date_time_text(1_796_821_500, false), b"13:05:00\0");
}

#[test]
fn strdate_strtime_fill_and_return_the_buffer() {
    in_own_process(
        concat!(
            module_path!(),
            "::strdate_strtime_fill_and_return_the_buffer"
        ),
        || {
            let mut ctx = ctx();
            let a = put(&mut ctx, tests::A, b"xxxxxxxxxxxx");
            assert_eq!(_strdate(&mut ctx, a), a);
            let d = get(&ctx, a);
            let b = d.as_bytes();
            assert_eq!((b.len(), b[2], b[5]), (8, b'/', b'/'), "{d}");
            let (m, day): (u32, u32) = (d[0..2].parse().unwrap(), d[3..5].parse().unwrap());
            assert!((1..=12).contains(&m) && (1..=31).contains(&day), "{d}");
            assert_eq!(ctx.memory.read::<u8>(a + 9), b'x', "9 bytes written");

            let t = put(&mut ctx, tests::B, b"xxxxxxxxxxxx");
            assert_eq!(_strtime(&mut ctx, t), t);
            let s = get(&ctx, t);
            let b = s.as_bytes();
            assert_eq!((b.len(), b[2], b[5]), (8, b':', b':'), "{s}");
            let h: u32 = s[0..2].parse().unwrap();
            assert!(h < 24, "{s}");
        },
    );
}

#[test]
fn tempnam_follows_microsofts_directory_order() {
    in_own_process(
        concat!(
            module_path!(),
            "::tempnam_follows_microsofts_directory_order"
        ),
        || {
            let root = std::env::temp_dir().join(format!("winapi-tempnam-{}", std::process::id()));
            std::fs::create_dir_all(root.join("given")).unwrap();
            std::fs::create_dir_all(root.join("tmpvar")).unwrap();
            std::env::set_current_dir(&root).unwrap();
            let mut ctx = ctx();
            let given = put(&mut ctx, tests::A, b"given");
            let pre = put(&mut ctx, tests::B, b"d3dx");
            let missing = put(&mut ctx, tests::C, b"missing");
            let name_of = |ctx: &mut Context, p: u32| {
                assert_ne!(p, 0);
                let s = get(ctx, p);
                heap::free(ctx, p);
                s
            };
            let hex_tmp = |name: &str, dir: &str| {
                let hex = name
                    .strip_prefix(dir)
                    .and_then(|r| r.strip_prefix("d3d"))
                    .and_then(|r| r.strip_suffix(".tmp"))
                    .unwrap_or_else(|| panic!("{name} in {dir}"));
                assert!(u32::from_str_radix(hex, 16).is_ok_and(|n| n != 0), "{name}");
            };

            // TMP unset: Windows' TMP, GetTempPath's directory, wins over `dir`.
            let p = _tempnam(&mut ctx, given, pre);
            hex_tmp(&name_of(&mut ctx, p), "C:\\TEMP\\");
            assert_eq!(
                std::fs::read_dir(root.join("TEMP")).unwrap().count(),
                0,
                "deleted"
            );
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|&(kind, area, what, _)| {
                        kind == "differs" && area == "msvcrt" && what.starts_with("_tempnam:")
                    })
            );

            // TMP naming a directory.
            let tmp = put(&mut ctx, tests::D, b"TMP=tmpvar");
            assert_eq!(_putenv(&mut ctx, tmp), 0);
            let p = _tempnam(&mut ctx, given, pre);
            hex_tmp(&name_of(&mut ctx, p), "tmpvar\\");
            assert_eq!(std::fs::read_dir(root.join("tmpvar")).unwrap().count(), 0);

            // TMP naming no directory: `dir`; with `dir` NULL, the current directory; with
            // `dir` missing too, NULL.
            let tmp = put(&mut ctx, tests::D, b"TMP=nowhere");
            assert_eq!(_putenv(&mut ctx, tmp), 0);
            let p = _tempnam(&mut ctx, given, pre);
            hex_tmp(&name_of(&mut ctx, p), "given\\");
            let p = _tempnam(&mut ctx, 0, pre);
            let cwd = crate::kernel32::current_dir_win();
            let cwd = if cwd.ends_with('\\') {
                cwd
            } else {
                format!("{cwd}\\")
            };
            hex_tmp(&name_of(&mut ctx, p), &cwd);
            assert_eq!(_tempnam(&mut ctx, missing, pre), 0);

            // A directory too long for GetTempFileName (over MAX_PATH - 14) is no directory:
            // nothing is written past a block.
            let mut long = b"TMP=".to_vec();
            long.extend(std::iter::repeat_n(b'x', 300));
            let tmp = put(&mut ctx, tests::D, &long);
            assert_eq!(_putenv(&mut ctx, tmp), 0);
            let p = _tempnam(&mut ctx, given, pre);
            hex_tmp(&name_of(&mut ctx, p), "given\\");
            let long_dir = put(&mut ctx, tests::E, &long[4..]);
            assert_eq!(_tempnam(&mut ctx, long_dir, pre), 0);

            std::env::set_current_dir(std::env::temp_dir()).unwrap();
            std::fs::remove_dir_all(&root).unwrap();
        },
    );
}
