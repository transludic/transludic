//! _searchenv, _wsearchenv, _getmbcp, _setmbcp and _ismbblead's lead bytes (deusex-web issue
//! 1325). Each check prints the line tools/wineprobe/msvcrt_dir_exports.c prints and finds it
//! in the output of Microsoft's msvcrt.dll 6.00 and msvcr71.dll 7.10 run natively
//! (probes/msvcrt_dir_exports.*native.txt).

use super::tests::{A, B, C, ctx, errno, put, putw, set_errno0};
use super::*;
use crate::test_util::in_own_process;

const MS0: &str = include_str!("probes/msvcrt_dir_exports.native.txt");
const MS71: &str = include_str!("probes/msvcrt_dir_exports.msvcr71.native.txt");

#[track_caller]
fn ms(line: &str) {
    super::tests::wine_in(MS0, line);
    super::tests::wine_in(MS71, line);
}

/// Guest scratch for results beyond tests.rs's A..E strings.
const RES: u32 = 0x4800;

#[test]
fn setmbcp_getmbcp_lead_bytes() {
    in_own_process(
        concat!(module_path!(), "::setmbcp_getmbcp_lead_bytes"),
        || {
            let mut c = ctx();
            ms(&format!("_getmbcp initial={}", _getmbcp(&mut c)));
            for cp in [
                1252, 932, 936, 949, 950, 437, 1250, 12345, 65001, -1, -2, -3, -4, 0, 1252,
            ] {
                set_errno0(&mut c);
                let r = _setmbcp(&mut c, cp);
                let lead = |c: &mut runtime::Context, b: u32| i32::from(_ismbblead(c, b) != 0);
                let line = format!(
                    "_setmbcp({cp})={r} errno={} _getmbcp={} lead81={} lead83={} leadE0={} leadA1={}",
                    errno(&mut c),
                    _getmbcp(&mut c),
                    lead(&mut c, 0x81),
                    lead(&mut c, 0x83),
                    lead(&mut c, 0xe0),
                    lead(&mut c, 0xa1)
                );
                ms(&line);
            }
        },
    );
}

/// The result at RES, narrow or wide, with the current directory as "<cwd>".
fn result(c: &runtime::Context, wide: bool, cwd: &str) -> String {
    let s = if wide {
        String::from_utf16_lossy(&c.memory.read_wstr(RES).into_vec())
    } else {
        String::from_utf8_lossy(c.memory.read_cstr(RES)).into_owned()
    };
    match s.get(..cwd.len()) {
        Some(head) if head.eq_ignore_ascii_case(cwd) => {
            format!("<cwd>{}", s.get(cwd.len()..).unwrap_or(""))
        }
        _ => s,
    }
}

fn search(c: &mut runtime::Context, cwd: &str, name: &str, var: &str) {
    for i in 0..260 {
        c.memory.write::<u8>(RES + i, b'x');
    }
    let n = put(c, A, name.as_bytes());
    let v = put(c, B, var.as_bytes());
    set_errno0(c);
    _searchenv(c, n, v, RES);
    let line = format!(
        "_searchenv({name},{var})=\"{}\" errno={}",
        result(c, false, cwd),
        errno(c)
    );
    ms(&line);
}

fn wsearch(c: &mut runtime::Context, cwd: &str, name: &str, var: &str) {
    for i in 0..520 {
        c.memory.write::<u8>(RES + i, b'x');
    }
    let wn: Vec<u16> = name.encode_utf16().collect();
    let wv: Vec<u16> = var.encode_utf16().collect();
    let n = putw(c, A, &wn);
    let v = putw(c, B, &wv);
    set_errno0(c);
    _wsearchenv(c, n, v, RES);
    let line = format!(
        "_wsearchenv({name},{var})=\"{}\" errno={}",
        result(c, true, cwd),
        errno(c)
    );
    ms(&line);
}

fn putenv(c: &mut runtime::Context, s: &str) {
    let p = put(c, C, s.as_bytes());
    assert_eq!(_putenv(c, p), 0, "{s}");
}

#[test]
fn searchenv_and_wsearchenv() {
    in_own_process(
        concat!(module_path!(), "::searchenv_and_wsearchenv"),
        || {
            let dir = std::env::temp_dir().join(format!("crtcov-se-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            std::env::set_current_dir(&dir).unwrap();
            for d in ["se_test/dir1", "se_test/dir2", "se_test/dir3longer"] {
                std::fs::create_dir_all(d).unwrap();
            }
            for f in [
                "se_test/dir1/1.dat",
                "se_test/dir1/2.dat",
                "se_test/dir2/1.dat",
                "se_test/dir2/3.dat",
                "se_test/dir3longer/3.dat",
                "se_cwd.dat",
                "se_test/dir1/se_cwd.dat",
            ] {
                std::fs::write(f, b"").unwrap();
            }
            let mut c = ctx();
            let cwd = crate::kernel32::current_dir_win();
            let cwd = cwd.trim_end_matches('\\').to_string();
            let base = format!("{cwd}\\se_test");

            putenv(
                &mut c,
                &format!("SE_PATH={base}\\dir1;{base}\\dir2;{base}\\dir3longer;"),
            );
            for (name, var) in [
                ("fail", "SE_PATH"),
                ("1.dat", "SE_PATH"),
                ("2.dat", "SE_PATH"),
                ("3.dat", "SE_PATH"),
                ("se_cwd.dat", "SE_PATH"),
                ("1.dat", "SE_UNSET"),
                ("se_cwd.dat", "SE_UNSET"),
                ("dir1\\1.dat", "SE_PATH"),
                ("se_test\\dir2\\3.dat", "SE_PATH"),
                ("", "SE_PATH"),
                ("se_test", "SE_PATH"),
            ] {
                search(&mut c, &cwd, name, var);
            }
            for (name, var) in [
                ("fail", "SE_PATH"),
                ("1.dat", "SE_PATH"),
                ("3.dat", "SE_PATH"),
                ("se_cwd.dat", "SE_PATH"),
                ("1.dat", "SE_UNSET"),
            ] {
                wsearch(&mut c, &cwd, name, var);
            }

            putenv(&mut c, &format!("SE_PATH=;{base}\\dir1;;{base}\\dir2;;"));
            search(&mut c, &cwd, "1.dat", "SE_PATH");
            search(&mut c, &cwd, "3.dat", "SE_PATH");
            wsearch(&mut c, &cwd, "3.dat", "SE_PATH");
            putenv(
                &mut c,
                &format!("SE_PATH=\"{base}\\dir2\";{base}\\dir3longer\\"),
            );
            search(&mut c, &cwd, "3.dat", "SE_PATH");
            search(&mut c, &cwd, "1.dat", "SE_PATH");
            putenv(&mut c, "SE_PATH=se_test\\dir2");
            search(&mut c, &cwd, "3.dat", "SE_PATH");
            putenv(&mut c, "SE_PATH=");
            search(&mut c, &cwd, "3.dat", "SE_PATH");

            // NULL file or buffer: EINVAL, nothing written (Wine's MSVCRT_CHECK_PMT).
            set_errno0(&mut c);
            let v = put(&mut c, B, b"SE_PATH");
            _searchenv(&mut c, 0, v, RES);
            assert_eq!(errno(&mut c), EINVAL);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
