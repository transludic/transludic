//! GetVolumePathNameA/W. Expected values: Wine 12's kernel32 tests
//! (third_party/wine/wine-12.0-rc1/dlls/kernel32/tests/volume.c test_GetVolumePathNameA, 767-1004,
//! and test_GetVolumePathNameW, 1006-1040): the `ok()` conditions, Windows' (non-broken) results.
//! GetCurrentDirectoryA's volume.c:966 check reads GetVolumePathNameA of the current directory.
// Ported from Wine's dlls/kernel32/tests/volume.c (test expectations).

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const NO_ERROR: u32 = 0;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INVALID_NAME: u32 = 123;
const ERROR_FILENAME_EXCED_RANGE: u32 = 206;

const NAME: u32 = 0x2000;
const OUT: u32 = 0x3000;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

fn put_w(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, u) in s.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(addr + 2 * i as u32, u);
    }
}

/// GetVolumePathNameA(name, out, len) as volume.c's loop calls it: the result, the last error and
/// the output string; the byte at out[len] (0x11 before the call) must be untouched.
fn vpn_a(
    ctx: &mut runtime::Context,
    name: Option<&str>,
    out: bool,
    len: u32,
) -> (bool, u32, String) {
    let name_ptr = match name {
        Some(n) => {
            put_a(ctx, NAME, n);
            NAME
        }
        None => 0,
    };
    ctx.memory.write::<u8>(OUT, 0);
    if len < 260 {
        ctx.memory.write::<u8>(OUT + len, 0x11);
    }
    set_last_error(0xdead_beef);
    let ret = GetVolumePathNameA(ctx, name_ptr, if out { OUT } else { 0 }, len);
    let err = last_error();
    if len < 260 {
        assert_eq!(
            ctx.memory.read::<u8>(OUT + len),
            0x11,
            "{name:?} len {len}: byte after the buffer"
        );
    }
    (ret, err, ctx.memory.read_str(OUT))
}

/// volume.c 776-938: the test_paths table (file name, expected path, length, error).
/// Run alone: the tables read the process's current directory and drives.
#[test]
fn volume_path_name_a_table() {
    in_own_process(
        concat!(module_path!(), "::volume_path_name_a_table"),
        volume_path_name_a_table_body,
    );
}

fn volume_path_name_a_table_body() {
    let mut ctx = context();
    let cases: &[(Option<&str>, Option<&str>, u32, u32)] = &[
        (None, None, 0, ERROR_INVALID_PARAMETER),
        (Some(""), None, 0, ERROR_INVALID_PARAMETER),
        (Some("C:\\"), None, 0, ERROR_INVALID_PARAMETER),
        (Some("C:\\"), Some("C:\\"), 0, ERROR_INVALID_PARAMETER),
        (Some("C:\\"), Some("C:\\"), 1, ERROR_FILENAME_EXCED_RANGE),
        (Some("C:\\"), Some("C:\\"), 260, NO_ERROR),
        (Some("c:\\"), Some("C:\\"), 260, NO_ERROR),
        (Some("\\\\$$$"), Some("C:\\"), 1, ERROR_INVALID_NAME),
        (Some("C:\\windows\\system32"), Some("C:\\"), 260, NO_ERROR),
        (
            Some("C:\\windows\\system32\\AnInvalidFolder"),
            Some("C:\\"),
            260,
            NO_ERROR,
        ),
        (
            Some("\\\\?\\C:\\AnInvalidFolder"),
            Some("\\\\?\\C:\\"),
            260,
            NO_ERROR,
        ),
        (
            Some("\\\\?\\InvalidDrive:\\AnInvalidFolder"),
            Some(""),
            260,
            ERROR_INVALID_NAME,
        ),
        (
            Some("\\\\?\\Volume{00000000-00-0000-0000-000000000000}\\AnInvalidFolder"),
            Some(""),
            260,
            ERROR_INVALID_NAME,
        ),
        (
            Some("\\\\ReallyBogus\\InvalidDrive:\\AnInvalidFolder"),
            Some(""),
            260,
            ERROR_INVALID_NAME,
        ),
        (Some("M::"), Some("C:\\"), 4, ERROR_FILE_NOT_FOUND),
        (Some("C:"), Some("C:"), 2, ERROR_FILENAME_EXCED_RANGE),
        (Some("C:"), Some("C:"), 3, NO_ERROR),
        (Some("C:\\"), Some("C:"), 2, ERROR_FILENAME_EXCED_RANGE),
        (Some("C:\\"), Some("C:"), 3, NO_ERROR),
        (Some("C::"), Some("C:"), 2, ERROR_FILENAME_EXCED_RANGE),
        (Some("C::"), Some("C:"), 3, NO_ERROR),
        (
            Some("C:\\windows\\system32\\AnInvalidFolder"),
            Some("C:"),
            3,
            NO_ERROR,
        ),
        (
            Some("\\\\?\\C:\\AnInvalidFolder"),
            Some("\\\\?\\C:"),
            3,
            ERROR_FILENAME_EXCED_RANGE,
        ),
        (
            Some("\\\\?\\C:\\AnInvalidFolder"),
            Some("\\\\?\\C:"),
            6,
            ERROR_FILENAME_EXCED_RANGE,
        ),
        (
            Some("\\\\?\\C:\\AnInvalidFolder"),
            Some("\\\\?\\C:"),
            7,
            NO_ERROR,
        ),
        (
            Some("\\\\?\\c:\\AnInvalidFolder"),
            Some("\\\\?\\c:"),
            7,
            NO_ERROR,
        ),
        (Some("C:/"), Some("C:\\"), 4, NO_ERROR),
        (Some("M:/"), Some(""), 4, ERROR_FILE_NOT_FOUND),
        (
            Some("?:ABC:DEF:\\AnInvalidFolder"),
            Some("?:\\"),
            260,
            ERROR_FILE_NOT_FOUND,
        ),
        (Some("s:omefile"), Some("S:\\"), 260, ERROR_FILE_NOT_FOUND),
        (Some("C:/windows/system32"), Some("C:\\"), 260, NO_ERROR),
    ];
    for (i, &(name, path, len, error)) in cases.iter().enumerate() {
        let (ret, err, got) = vpn_a(&mut ctx, name, path.is_some(), len);
        assert_eq!(ret, error == NO_ERROR, "test {i} {name:?}: ret (err {err})");
        if ret {
            assert_eq!(Some(got.as_str()), path, "test {i} {name:?}: path");
        } else {
            assert_eq!(err, error, "test {i} {name:?}: error");
        }
    }
}

/// volume.c 962-1003: relative names, "\??\" names, "C:.", "C::" and "C:ABC:DEF:\..." all give
/// the current directory's volume ("\??\" ones its first three characters).
/// Run alone: the tables read the process's current directory and drives.
#[test]
fn volume_path_name_a_relative_and_global_prefix() {
    in_own_process(
        concat!(
            module_path!(),
            "::volume_path_name_a_relative_and_global_prefix"
        ),
        volume_path_name_a_relative_and_global_prefix_body,
    );
}

fn volume_path_name_a_relative_and_global_prefix_body() {
    let mut ctx = context();
    let n = GetCurrentDirectoryA(&mut ctx, 260, Ptr::new(0x4000));
    assert!(n > 0);
    let cwd = ctx.memory.read_str(0x4000);
    let (ret, _, expect) = vpn_a(&mut ctx, Some(&cwd), true, 260);
    assert!(
        ret,
        "volume.c:966: GetVolumePathNameA of the current directory"
    );
    for rel in [
        "InvalidDrive:\\AnInvalidFolder",
        "relative/path",
        "somefile:def",
    ] {
        let (ret, err, got) = vpn_a(&mut ctx, Some(rel), true, 260);
        assert!(ret, "{rel}: err {err}");
        assert_eq!(got, expect, "{rel}");
    }
    let root: String = cwd.chars().take(3).collect();
    for g in [
        "\\??\\CdRom0",
        "\\??\\ReallyBogus",
        "\\??\\C:\\NonExistent",
        "\\??\\M:\\NonExistent",
    ] {
        let (ret, err, got) = vpn_a(&mut ctx, Some(g), true, 260);
        assert!(ret, "{g}: err {err}");
        assert_eq!(got, root, "{g}");
    }
    let (ret, _, c_dot) = vpn_a(&mut ctx, Some("C:."), true, 260);
    assert!(ret);
    let (ret, err, _) = vpn_a(&mut ctx, Some("C::"), true, 1);
    assert!(!ret);
    assert_eq!(err, ERROR_FILENAME_EXCED_RANGE);
    let (ret, _, got) = vpn_a(&mut ctx, Some("C::"), true, 260);
    assert!(ret);
    assert_eq!(got, c_dot);
    let (ret, _, got) = vpn_a(&mut ctx, Some("C:ABC:DEF:\\AnInvalidFolder"), true, 260);
    assert!(ret);
    assert_eq!(got, c_dot);
}

/// volume.c 1006-1040: the W form with 1..4 WCHARs of room for "C:\".
/// Run alone: the tables read the process's current directory and drives.
#[test]
fn volume_path_name_w_lengths() {
    in_own_process(
        concat!(module_path!(), "::volume_path_name_w_lengths"),
        volume_path_name_w_lengths_body,
    );
}

fn volume_path_name_w_lengths_body() {
    let mut ctx = context();
    put_w(&mut ctx, NAME, "C:\\");
    for len in 1..=4u32 {
        ctx.memory.write::<u16>(OUT, 0);
        ctx.memory.write::<u16>(OUT + 2 * len, 0x11);
        set_last_error(0xdead_beef);
        let ret = GetVolumePathNameW(&mut ctx, NAME, OUT, len);
        assert_eq!(ctx.memory.read::<u16>(OUT + 2 * len), 0x11, "len {len}");
        match len {
            1 | 2 => {
                assert!(!ret, "len {len}");
                assert_eq!(last_error(), ERROR_FILENAME_EXCED_RANGE, "len {len}");
            }
            3 => {
                assert!(ret);
                assert_eq!(ctx.memory.read_wstr(OUT).to_string_lossy(), "C:");
            }
            _ => {
                assert!(ret);
                assert_eq!(ctx.memory.read_wstr(OUT).to_string_lossy(), "C:\\");
            }
        }
    }
}
