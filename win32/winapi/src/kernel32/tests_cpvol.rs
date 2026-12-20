//! GetCPInfoExA/W, GetLogicalDriveStringsW and GetVolumeNameForVolumeMountPointA/W. Expected
//! values: Wine 12's kernel32 tests (third_party/wine/wine-12.0-rc1/dlls/kernel32/tests): codepage.c
//! test_thread_codepage (1157-1182), locale.c test_GetCPInfo (5058-5100) and volume.c
//! test_GetVolumeNameForVolumeMountPointA/W (256-346) and test_GetLogicalDriveStringsW
//! (383-420). Expected values are Wine's `ok()` conditions.

use super::*;
use crate::test_util::context;

const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INVALID_NAME: u32 = 123;
const ERROR_FILENAME_EXCED_RANGE: u32 = 206;
const ERROR_NOT_A_REPARSE_POINT: u32 = 4390;

const BUF: u32 = 0x3000;
const PATH: u32 = 0x2000;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &[u8]) {
    for (i, b) in s.iter().enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, *b);
    }
}

fn put_w(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, u) in s.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(addr + 2 * i as u32, u);
    }
}

fn get_w(ctx: &runtime::Context, addr: u32, n: usize) -> Vec<u16> {
    (0..n as u32)
        .map(|i| ctx.memory.read::<u16>(addr + 2 * i))
        .collect()
}

/// codepage.c:1159-1162 and 1174-1182: GetCPInfoExA of CP_ACP and CP_THREAD_ACP succeeds and
/// reports the ANSI code page (GetACP); locale.c:1896 reads CodePage the same way.
#[test]
fn cpinfoexa_of_the_ansi_aliases_is_the_acp() {
    let mut ctx = context();
    let acp = GetACP(&mut ctx);
    for cp in [0u32, 3] {
        put_a(&mut ctx, BUF, &[0; 284]);
        set_last_error(0xdeadbeef);
        assert!(GetCPInfoExA(&mut ctx, cp, 0, BUF), "cp {cp}");
        assert_eq!(ctx.memory.read::<u32>(BUF + 20), acp, "CodePage of {cp}");
        assert_eq!(ctx.memory.read::<u32>(BUF), 1, "MaxCharSize of {cp}");
        assert_eq!(
            ctx.memory.read::<u16>(BUF + 18),
            0x3f,
            "UnicodeDefaultChar of {cp}"
        );
        assert_eq!(ctx.memory.read_str(BUF + 24), "ANSI Latin 1");
    }
}

/// locale.c:5058-5070 and 5089-5100: GetCPInfoExW of UTF-7 and UTF-8: DefaultChar '?' and 0,
/// no lead bytes, MaxCharSize 5 and 4, UnicodeDefaultChar 0xfffd, CodePage, and the names
/// "65000 (UTF-7)" and "65001 (UTF-8)".
#[test]
fn cpinfoexw_of_utf7_and_utf8() {
    let mut ctx = context();
    for (cp, max, name) in [
        (65000u32, 5u32, "65000 (UTF-7)"),
        (65001, 4, "65001 (UTF-8)"),
    ] {
        put_a(&mut ctx, BUF, &[0xcc; 544]);
        assert!(GetCPInfoExW(&mut ctx, cp, 0, BUF), "cp {cp}");
        assert_eq!(ctx.memory.read::<u32>(BUF), max);
        assert_eq!(ctx.memory.read::<u8>(BUF + 4), 0x3f);
        assert_eq!(ctx.memory.read::<u8>(BUF + 5), 0);
        for i in 0..12 {
            assert_eq!(
                ctx.memory.read::<u8>(BUF + 6 + i),
                0,
                "LeadByte[{i}] of {cp}"
            );
        }
        assert_eq!(ctx.memory.read::<u16>(BUF + 18), 0xfffd);
        assert_eq!(ctx.memory.read::<u32>(BUF + 20), cp);
        assert_eq!(ctx.memory.read_wstr(BUF + 24).to_string_lossy(), name);
    }
}

/// kernelbase/locale.c GetCPInfoExW: a NULL CPINFOEX or a code page without a table
/// (CP_SYMBOL, locale.c:5035) is ERROR_INVALID_PARAMETER, for both forms.
#[test]
fn cpinfoex_failures() {
    let mut ctx = context();
    for (cp, buf) in [(0u32, 0u32), (42, BUF)] {
        set_last_error(0xdeadbeef);
        assert!(!GetCPInfoExW(&mut ctx, cp, 0, buf));
        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
        set_last_error(0xdeadbeef);
        assert!(!GetCPInfoExA(&mut ctx, cp, 0, buf));
        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
    }
}

/// volume.c:394-418: the size with the final NUL is 4 per drive + 1; too small a buffer
/// returns that size and leaves the buffer alone; otherwise size-1 WCHARs of "X:\\\0" entries
/// with uppercase letters, then a NUL.
#[test]
fn logical_drive_strings_w() {
    let mut ctx = context();
    let size = GetLogicalDriveStringsW(&mut ctx, 0, 0);
    assert_eq!(size % 4, 1, "size = {size}");
    ctx.memory.write::<u16>(BUF, 0);
    assert_eq!(GetLogicalDriveStringsW(&mut ctx, 2, BUF), size);
    assert_eq!(ctx.memory.read::<u16>(BUF), 0, "buf changed");
    let size2 = GetLogicalDriveStringsW(&mut ctx, size, BUF);
    assert_eq!(size2, size - 1);
    let w = get_w(&ctx, BUF, size as usize);
    for entry in w[..size2 as usize].chunks(4) {
        assert!((u16::from(b'A')..=u16::from(b'Z')).contains(&entry[0]));
        assert_eq!(&entry[1..], &[u16::from(b':'), u16::from(b'\\'), 0]);
    }
    assert_eq!(w[size2 as usize], 0);
    // The A form agrees.
    assert_eq!(GetLogicalDriveStringsA(&mut ctx, 0, 0), size);
}

/// volume.c:267-319 (A) and 330-346 (W): a buffer of 0 (or 10) is ERROR_FILENAME_EXCED_RANGE;
/// "c:\\" gives a "\\\\?\\Volume{" name; a directory is ERROR_NOT_A_REPARSE_POINT; a drive that
/// doesn't exist is ERROR_FILE_NOT_FOUND with the backslash and ERROR_INVALID_NAME without.
#[test]
fn volume_name_for_volume_mount_point() {
    let mut ctx = context();
    let call_a = |ctx: &mut runtime::Context, path: &str, len: u32| {
        put_a(ctx, PATH, format!("{path}\0").as_bytes());
        set_last_error(0xdeadbeef);
        let ok = GetVolumeNameForVolumeMountPointA(ctx, PATH, BUF, len);
        (ok, last_error())
    };
    assert_eq!(
        call_a(&mut ctx, "c:\\", 0),
        (false, ERROR_FILENAME_EXCED_RANGE)
    );
    assert_eq!(call_a(&mut ctx, "c:\\", 260).0, true);
    let name = ctx.memory.read_str(BUF);
    assert!(name.starts_with("\\\\?\\Volume{"), "{name}");
    assert_eq!(name.len(), 49, "{name}");
    assert_eq!(
        call_a(&mut ctx, "c:\\", 10),
        (false, ERROR_FILENAME_EXCED_RANGE)
    );
    assert_eq!(
        call_a(&mut ctx, "C:\\TEMP\\", 260),
        (false, ERROR_NOT_A_REPARSE_POINT)
    );
    assert_eq!(call_a(&mut ctx, "q:\\", 260), (false, ERROR_FILE_NOT_FOUND));
    assert_eq!(call_a(&mut ctx, "q:", 260), (false, ERROR_INVALID_NAME));

    put_w(&mut ctx, PATH, "c:\\");
    set_last_error(0xdeadbeef);
    assert!(!GetVolumeNameForVolumeMountPointW(&mut ctx, PATH, BUF, 0));
    assert_eq!(last_error(), ERROR_FILENAME_EXCED_RANGE);
    assert!(GetVolumeNameForVolumeMountPointW(&mut ctx, PATH, BUF, 260));
    let wname = ctx.memory.read_wstr(BUF).to_string_lossy();
    assert_eq!(wname, name, "the A and W names of C: agree");
}

/// Output buffers in the null page (NULL, 0x10) are an access violation on Windows and Wine
/// (each writes the buffer unguarded: dlls/kernelbase/volume.c GetLogicalDriveStringsW,
/// GetVolumeNameForVolumeMountPointW, dlls/kernelbase/locale.c GetCPInfoExW): here the call
/// fails with ERROR_NOACCESS (guest::bad_pointer) and page 0 is left untouched.
#[test]
fn null_page_output_buffers_are_refused() {
    let mut ctx = context();
    put_w(&mut ctx, PATH, "C:\\");
    put_a(&mut ctx, PATH + 0x100, b"C:\\\0");
    let page0 = |ctx: &runtime::Context| {
        (0..0x100u32)
            .map(|i| ctx.memory.read::<u8>(i))
            .collect::<Vec<u8>>()
    };
    let before = page0(&ctx);
    for buf in [0u32, 0x10] {
        // NULL CPINFOEX / volume-name buffers are ERROR_INVALID_PARAMETER (checked first).
        let refused = if buf == 0 {
            ERROR_INVALID_PARAMETER
        } else {
            998
        };
        set_last_error(0xdeadbeef);
        assert_eq!(GetLogicalDriveStringsW(&mut ctx, 100, buf), 0, "{buf:#x}");
        assert_eq!(last_error(), 998);
        set_last_error(0xdeadbeef);
        assert_eq!(GetLogicalDriveStringsA(&mut ctx, 100, buf), 0, "{buf:#x}");
        assert_eq!(last_error(), 998);
        set_last_error(0xdeadbeef);
        assert!(!GetCPInfoExW(&mut ctx, 0, 0, buf), "{buf:#x}");
        assert_eq!(last_error(), refused);
        set_last_error(0xdeadbeef);
        assert!(!GetCPInfoExA(&mut ctx, 0, 0, buf), "{buf:#x}");
        assert_eq!(last_error(), refused);
        set_last_error(0xdeadbeef);
        assert!(
            !GetVolumeNameForVolumeMountPointW(&mut ctx, PATH, buf, 50),
            "{buf:#x}"
        );
        assert_eq!(last_error(), refused);
        set_last_error(0xdeadbeef);
        assert!(
            !GetVolumeNameForVolumeMountPointA(&mut ctx, PATH + 0x100, buf, 50),
            "{buf:#x}"
        );
        assert_eq!(last_error(), refused);
    }
    assert_eq!(page0(&ctx), before);
}
