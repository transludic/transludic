//! QueryDosDeviceA/W (dosdev.rs). Expected values: Wine 12's kernel32 tests
//! (third_party/wine/wine-12.0-rc1/dlls/kernel32/tests/volume.c test_query_dos_deviceA, 90-134,
//! and test_dos_devices 136-152), and the buffer rules of Wine's dlls/kernelbase/volume.c
//! QueryDosDeviceW. Expected values are Wine's `ok()` conditions.

use super::*;
use crate::test_util::context;

const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;

const NAME: u32 = 0x2000;
const BUF: u32 = 0x3000;
const BUF2: u32 = 0x6000;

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

/// volume.c:98-101: callers must guess the buffer size; QueryDosDeviceA(NULL, NULL, 0) fails
/// with ERROR_INSUFFICIENT_BUFFER (W the same).
#[test]
fn zero_sized_buffer_is_insufficient() {
    let mut ctx = context();
    set_last_error(0xdeadbeef);
    assert_eq!(QueryDosDeviceA(&mut ctx, 0, 0, 0), 0);
    assert_eq!(GetLastError(&mut ctx), ERROR_INSUFFICIENT_BUFFER);
    put_a(&mut ctx, NAME, "C:");
    set_last_error(0xdeadbeef);
    assert_eq!(QueryDosDeviceA(&mut ctx, NAME, BUF, 0), 0);
    assert_eq!(GetLastError(&mut ctx), ERROR_INSUFFICIENT_BUFFER);
    set_last_error(0xdeadbeef);
    assert_eq!(QueryDosDeviceW(&mut ctx, 0, BUF, 0), 0);
    assert_eq!(GetLastError(&mut ctx), ERROR_INSUFFICIENT_BUFFER);
}

/// volume.c:103-121: the list (NULL name) succeeds, and every name in it can be queried.
/// QueryDosDeviceW: names NUL-terminated, then a final NUL; the count includes it.
#[test]
fn every_listed_device_can_be_queried() {
    let mut ctx = context();
    set_last_error(0xdeadbeef);
    let ret = QueryDosDeviceA(&mut ctx, 0, BUF, 32768);
    assert!(ret > 0);
    assert_ne!(GetLastError(&mut ctx), ERROR_INSUFFICIENT_BUFFER);
    let bytes: Vec<u8> = (0..ret).map(|i| ctx.memory.read::<u8>(BUF + i)).collect();
    assert_eq!(bytes.last(), Some(&0));
    assert_eq!(bytes.get(bytes.len().wrapping_sub(2)), Some(&0));
    let names: Vec<String> = bytes
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect();
    assert!(names.iter().any(|n| n == "C:"), "{names:?}");
    for name in &names {
        put_a(&mut ctx, NAME, name);
        assert_ne!(QueryDosDeviceA(&mut ctx, NAME, BUF2, 2000), 0, "{name}");
    }
}

/// volume.c:123-132: each drive "a:".."z:" either maps or fails with ERROR_FILE_NOT_FOUND, and
/// at least one maps to a HARDDISK (or RAMDISK) device. test_dos_devices 143-149 relies on an
/// unused letter failing.
#[test]
fn drive_letters_map_to_devices_or_are_not_found() {
    let mut ctx = context();
    let mut found = false;
    let mut unused = false;
    for l in b'a'..=b'z' {
        let name = format!("{}:", char::from(l));
        put_a(&mut ctx, NAME, &name);
        set_last_error(0xdeadbeef);
        let ret = QueryDosDeviceA(&mut ctx, NAME, BUF, 32767);
        if ret == 0 {
            assert_eq!(GetLastError(&mut ctx), ERROR_FILE_NOT_FOUND, "{name}");
            unused = true;
        } else if ctx.memory.read_str(BUF).to_uppercase().contains("HARDDISK") {
            found = true;
        }
    }
    assert!(found);
    assert!(unused);
}

/// Wine's QueryDosDeviceW: the target, its NUL and a second NUL when it fits (the count
/// includes both); without room for the second NUL, one; a target longer than bufsize - 1 is
/// ERROR_INSUFFICIENT_BUFFER. Names are case-insensitive.
#[test]
fn target_buffer_sizes() {
    let mut ctx = context();
    let target = "\\Device\\HarddiskVolume1";
    let len = target.len() as u32;
    put_w(&mut ctx, NAME, "c:");
    assert_eq!(QueryDosDeviceW(&mut ctx, NAME, BUF, 100), len + 2);
    assert_eq!(ctx.memory.read_wstr(BUF).to_string_lossy(), target);
    assert_eq!(ctx.memory.read::<u16>(BUF + 2 * (len + 1)), 0);
    assert_eq!(QueryDosDeviceW(&mut ctx, NAME, BUF, len + 1), len + 1);
    set_last_error(0xdeadbeef);
    assert_eq!(QueryDosDeviceW(&mut ctx, NAME, BUF, len), 0);
    assert_eq!(GetLastError(&mut ctx), ERROR_INSUFFICIENT_BUFFER);
    put_a(&mut ctx, NAME, "C:");
    assert_eq!(QueryDosDeviceA(&mut ctx, NAME, BUF, 100), len + 2);
    assert_eq!(ctx.memory.read_str(BUF), target);
}

/// Wine's QueryDosDeviceW list: a name that leaves no room for the final NUL is
/// ERROR_INSUFFICIENT_BUFFER ("C:\0" + "\0" needs 4 units).
#[test]
fn list_buffer_sizes() {
    let mut ctx = context();
    let full = QueryDosDeviceW(&mut ctx, 0, BUF, 1000);
    assert!(full >= 4);
    assert_eq!(QueryDosDeviceW(&mut ctx, 0, BUF, full), full);
    set_last_error(0xdeadbeef);
    assert_eq!(QueryDosDeviceW(&mut ctx, 0, BUF, full - 1), 0);
    assert_eq!(GetLastError(&mut ctx), ERROR_INSUFFICIENT_BUFFER);
    set_last_error(0xdeadbeef);
    assert_eq!(QueryDosDeviceW(&mut ctx, 0, BUF, 3), 0);
    assert_eq!(GetLastError(&mut ctx), ERROR_INSUFFICIENT_BUFFER);
}

/// An output buffer in the null page is an access violation on Windows and Wine (the target is
/// written unguarded): here ERROR_NOACCESS (guest::bad_pointer), page 0 untouched.
#[test]
fn null_page_target_is_refused() {
    let mut ctx = context();
    put_a(&mut ctx, NAME, "C:");
    let page0 = |ctx: &runtime::Context| {
        (0..0x100u32)
            .map(|i| ctx.memory.read::<u8>(i))
            .collect::<Vec<u8>>()
    };
    let before = page0(&ctx);
    for buf in [0u32, 0x10] {
        set_last_error(0xdeadbeef);
        assert_eq!(QueryDosDeviceA(&mut ctx, NAME, buf, 100), 0, "{buf:#x}");
        assert_eq!(GetLastError(&mut ctx), 998);
        set_last_error(0xdeadbeef);
        assert_eq!(QueryDosDeviceW(&mut ctx, 0, buf, 100), 0, "{buf:#x}");
        assert_eq!(GetLastError(&mut ctx), 998);
    }
    assert_eq!(page0(&ctx), before);
}
