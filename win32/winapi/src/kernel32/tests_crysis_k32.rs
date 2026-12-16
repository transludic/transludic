//! Kernel32 functions Crysis imports that no test ran (coverage/api-needed-2026-12-16):
//! MoveFileExA, GetSystemWindowsDirectoryA/W, GetSystemWow64DirectoryA/W and OpenFileMappingA.
//! Expected values: Wine's dlls/kernel32/tests/file.c test_MoveFileA (6516-6590: a rename with
//! MOVEFILE_REPLACE_EXISTING, onto an existing file without it ERROR_ALREADY_EXISTS),
//! file.c 99 (GetSystemWindowsDirectory beside GetWindowsDirectory), and Wine's own code where no
//! test runs on a 32-bit, non-WoW64 Windows (dlls/kernelbase/file.c GetSystemWow64DirectoryA/W:
//! 0 with ERROR_CALL_NOT_IMPLEMENTED); virtual.c test_CreateFileMapping (a named mapping is
//! found by OpenFileMapping, an unknown name is ERROR_FILE_NOT_FOUND). A topic module of its
//! own.
// provenance: wine-data dlls/kernel32/tests/file.c, virtual.c (test expectations)

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &[u8]) {
    for (i, &b) in s.iter().enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

fn get_a(ctx: &runtime::Context, addr: u32, n: usize) -> Vec<u8> {
    (0..n as u32)
        .map(|i| ctx.memory.read::<u8>(addr + i))
        .collect()
}

#[test]
fn move_file_ex_a_renames_and_replaces() {
    in_own_process(
        concat!(module_path!(), "::move_file_ex_a_renames_and_replaces"),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-k32-movefileexa");
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            std::fs::write(dir.join("winetest_file1"), b"one").unwrap();
            std::fs::write(dir.join("winetest_file3"), b"three").unwrap();
            let (f1, f2, f3) = (0x2000u32, 0x2100u32, 0x2200u32);
            put_a(&mut ctx, f1, b"winetest_file1\0");
            put_a(&mut ctx, f2, b"winetest_file2\0");
            put_a(&mut ctx, f3, b"winetest_file3\0");
            // file.c 6560: a rename to a new name.
            assert!(MoveFileExA(&mut ctx, Ptr::new(f1), Ptr::new(f2), 1));
            assert!(!dir.join("winetest_file1").exists());
            assert_eq!(std::fs::read(dir.join("winetest_file2")).unwrap(), b"one");
            // Onto an existing file: refused without MOVEFILE_REPLACE_EXISTING...
            set_last_error(0xdead_beef);
            assert!(!MoveFileExA(&mut ctx, Ptr::new(f3), Ptr::new(f2), 0));
            assert_eq!(last_error(), 183, "ERROR_ALREADY_EXISTS");
            // ...replaced with it.
            assert!(MoveFileExA(&mut ctx, Ptr::new(f3), Ptr::new(f2), 1));
            assert_eq!(std::fs::read(dir.join("winetest_file2")).unwrap(), b"three");
            assert!(!dir.join("winetest_file3").exists());
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

#[test]
fn system_windows_and_wow64_directories() {
    let mut ctx = context();
    let (a, b) = (0x2000u32, 0x2400u32);
    let n = GetWindowsDirectoryA(&mut ctx, Ptr::new(a), 260);
    assert!(n > 0);
    assert_eq!(GetSystemWindowsDirectoryA(&mut ctx, Ptr::new(b), 260), n);
    assert_eq!(
        get_a(&ctx, a, n as usize + 1),
        get_a(&ctx, b, n as usize + 1)
    );
    let nw = GetWindowsDirectoryW(&mut ctx, Ptr::new(a), 260);
    assert_eq!(GetSystemWindowsDirectoryW(&mut ctx, Ptr::new(b), 260), nw);
    assert_eq!(
        get_a(&ctx, a, 2 * nw as usize),
        get_a(&ctx, b, 2 * nw as usize)
    );
    set_last_error(0xdead_beef);
    assert_eq!(GetSystemWow64DirectoryA(&mut ctx, Ptr::new(a), 260), 0);
    assert_eq!(last_error(), 120, "ERROR_CALL_NOT_IMPLEMENTED");
    set_last_error(0xdead_beef);
    assert_eq!(GetSystemWow64DirectoryW(&mut ctx, Ptr::new(a), 260), 0);
    assert_eq!(last_error(), 120, "ERROR_CALL_NOT_IMPLEMENTED");
}

#[test]
fn open_file_mapping_a_finds_a_named_mapping() {
    in_own_process(
        concat!(
            module_path!(),
            "::open_file_mapping_a_finds_a_named_mapping"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let (name, other) = (0x2000u32, 0x2100u32);
            put_a(&mut ctx, name, b"winetest_mapping\0");
            put_a(&mut ctx, other, b"winetest_nothing\0");
            // CreateFileMappingA(INVALID_HANDLE_VALUE, NULL, PAGE_READWRITE, 0, 4096, name)
            let h = CreateFileMappingA(&mut ctx, crate::HANDLE::invalid(), 0, 4, 0, 4096, name);
            assert!(!h.is_null());
            let o = OpenFileMappingA(&mut ctx, 4 /* FILE_MAP_READ */, false, name);
            assert_ne!(o, 0);
            set_last_error(0xdead_beef);
            assert_eq!(OpenFileMappingA(&mut ctx, 4, false, other), 0);
            assert_eq!(last_error(), 2, "ERROR_FILE_NOT_FOUND");
        },
    );
}

/// EncodePointer/DecodePointer round-trip (Wine: dlls/ntdll/tests/rtl.c test_pointer_encoding
/// 5543-5562: Decode(Encode(p)) gives p back for NULL, 1 and a high value; the encoding itself,
/// a process-cookie rotation there, is an identity here, logged with faked!).
#[test]
fn encode_decode_pointer_round_trip() {
    let mut ctx = context();
    for p in [0u32, 1, 0x0040_1000, 0xdead_beef, u32::MAX] {
        let e = EncodePointer(&mut ctx, p);
        assert_eq!(DecodePointer(&mut ctx, e), p);
    }
}

/// GetConsoleOutputCP is the OEM code page until SetConsoleOutputCP: Microsoft's docs (Console
/// Code Pages: a console starts with the system's OEM code page), and Wine's conhost the same
/// (dlls/kernel32/tests/console.c 832 saves it as the code page to restore).
#[test]
fn console_output_cp_is_the_oem_cp() {
    let mut ctx = context();
    assert_eq!(GetConsoleOutputCP(&mut ctx), GetOEMCP(&mut ctx));
}

/// GetFileSizeEx and SetFilePointerEx on a 10-byte file, as Microsoft documents them:
/// FILE_BEGIN/CURRENT/END move to the offset given, the new position stored as a LARGE_INTEGER;
/// a bad method is ERROR_INVALID_PARAMETER (Wine: dlls/kernelbase/file.c SetFilePointerEx's
/// default case, STATUS_INVALID_PARAMETER).
#[test]
fn file_size_ex_and_set_file_pointer_ex() {
    in_own_process(
        concat!(module_path!(), "::file_size_ex_and_set_file_pointer_ex"),
        || {
            let dir = super::test_tmpdir::fresh_dir("winapi-k32-fptrex");
            std::fs::write(dir.join("f.bin"), b"0123456789").unwrap();
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_a(&mut ctx, 0x2000, b"f.bin\0");
            let f = CreateFileA(
                &mut ctx,
                Ptr::new(0x2000),
                0x8000_0000, // GENERIC_READ
                1,
                Ptr::new(0),
                Ok(CreationDisposition::OPEN_EXISTING),
                0x80,
                0,
            );
            assert!(!f.is_invalid());
            let out = 0x3000u32;
            assert!(GetFileSizeEx(&mut ctx, f, out));
            assert_eq!(ctx.memory.read::<u64>(out), 10);
            let neg = |d: i64| ((d as u64) as u32, ((d as u64) >> 32) as u32);
            let (lo, hi) = neg(4);
            assert!(SetFilePointerEx(&mut ctx, f, lo, hi, out, 0)); // FILE_BEGIN
            assert_eq!(ctx.memory.read::<u64>(out), 4);
            let (lo, hi) = neg(3);
            assert!(SetFilePointerEx(&mut ctx, f, lo, hi, out, 1)); // FILE_CURRENT
            assert_eq!(ctx.memory.read::<u64>(out), 7);
            let (lo, hi) = neg(-1);
            assert!(SetFilePointerEx(&mut ctx, f, lo, hi, out, 2)); // FILE_END
            assert_eq!(ctx.memory.read::<u64>(out), 9);
            set_last_error(0xdead_beef);
            assert!(!SetFilePointerEx(&mut ctx, f, 0, 0, out, 3));
            assert_eq!(last_error(), 87, "ERROR_INVALID_PARAMETER");
            // The size is unchanged by the seeks.
            assert!(GetFileSizeEx(&mut ctx, f, out));
            assert_eq!(ctx.memory.read::<u64>(out), 10);
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// GetDateFormatW, en-US, Wine's dlls/kernel32/tests/locale.c test_GetDateFormatW 1144-1180:
/// the day of week comes from the date (an invalid wDayOfWeek and time are ignored); 1601-01-01
/// is the first date; 1600-12-31 is ERROR_INVALID_PARAMETER.
#[test]
fn get_date_format_w_as_wine() {
    let mut ctx = context();
    let (st, fmt, buf) = (0x2000u32, 0x2100u32, 0x2200u32);
    for (i, u) in "dddd d MMMM yyyy".encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(fmt + 2 * i as u32, u);
    }
    let lcid = 0x0409;
    let mut run = |ctx: &mut runtime::Context, f: [u16; 8]| {
        for (i, v) in f.iter().enumerate() {
            ctx.memory.write::<u16>(st + 2 * i as u32, *v);
        }
        let n = GetDateFormatW(ctx, lcid, 0, st, fmt, buf, 100);
        let s: Vec<u16> = (0..n.max(0) as u32)
            .map(|i| ctx.memory.read::<u16>(buf + 2 * i))
            .take_while(|&u| u != 0)
            .collect();
        (n, String::from_utf16_lossy(&s))
    };
    let want = "Wednesday 23 October 2002";
    let r = run(&mut ctx, [2002, 10, 45612, 23, 65432, 34512, 65535, 12345]);
    assert_eq!(r, (want.len() as i32 + 1, want.to_string()));
    let want = "Monday 1 January 1601";
    let r = run(&mut ctx, [1601, 1, 0, 1, 0, 0, 0, 0]);
    assert_eq!(r, (want.len() as i32 + 1, want.to_string()));
    set_last_error(0xdead_beef);
    assert_eq!(run(&mut ctx, [1600, 12, 0, 31, 23, 59, 59, 999]).0, 0);
    assert_eq!(last_error(), 87, "ERROR_INVALID_PARAMETER");
}
