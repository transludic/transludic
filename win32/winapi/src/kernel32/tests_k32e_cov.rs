//! Tests for kernel32 functions Crysis needs that no test ran: EncodePointer/DecodePointer,
//! GetConsoleOutputCP, GetDateFormatW, GetFileSizeEx and DebugBreak. Expected values are from
//! Wine's kernel32 tests (locale.c test_GetDateFormatW, file.c test_eof) and Microsoft's docs.
// provenance: wine-data dlls/kernel32/tests/locale.c, file.c (LGPL-2.1-or-later; test expectations)

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

/// Microsoft's EncodePointer docs: DecodePointer of EncodePointer's result is the pointer again,
/// NULL included.
#[test]
fn encode_decode_pointer_round_trip() {
    let mut ctx = context();
    for p in [0u32, 1, 0x40_1000, 0x7fff_fffc, 0xffff_ffff] {
        let e = EncodePointer(&mut ctx, p);
        assert_eq!(DecodePointer(&mut ctx, e), p);
    }
}

/// Microsoft's docs: a process without a console has the OEM code page as its console output
/// code page (437 on en-US Windows, Wine's default too).
#[test]
fn console_output_code_page_is_oem() {
    let mut ctx = context();
    assert_eq!(GetConsoleOutputCP(&mut ctx), GetOEMCP(&mut ctx));
    assert_eq!(GetConsoleOutputCP(&mut ctx), 437);
}

fn put_w(ctx: &mut runtime::Context, at: u32, s: &str) -> u32 {
    for (i, c) in s.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(at + 2 * i as u32, c);
    }
    at
}

fn get_w(ctx: &runtime::Context, at: u32) -> String {
    let units: Vec<u16> = (0..)
        .map(|i| ctx.memory.read::<u16>(at + 2 * i))
        .take_while(|&c| c != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

/// A SYSTEMTIME at `at`.
fn put_time(ctx: &mut runtime::Context, at: u32, t: [u16; 8]) -> u32 {
    for (i, v) in t.iter().enumerate() {
        ctx.memory.write::<u16>(at + 2 * i as u32, *v);
    }
    at
}

// Ported from Wine's dlls/kernel32/tests/locale.c test_GetDateFormatW (1116-1180).
#[test]
fn get_date_format_w_follows_wine() {
    let mut ctx = context();
    const LCID: u32 = 0x409;
    const BUF: u32 = 0x9000;
    const N: i32 = 0x80;
    let empty = put_w(&mut ctx, 0x9400, "");
    let fmt = put_w(&mut ctx, 0x9500, "dddd d MMMM yyyy");
    // 1122-1130: flags with a format: ERROR_INVALID_FLAGS
    put_w(&mut ctx, BUF, "pristine");
    set_last_error(0xdead_beef);
    let r = GetDateFormatW(&mut ctx, 0x800, 2, 0, empty, BUF, N); // LOCALE_SYSTEM_DEFAULT, DATE_LONGDATE
    assert_eq!((r, GetLastError(&mut ctx)), (0, 1004));
    assert_eq!(get_w(&ctx, BUF), "pristine");
    // 1133-1136: no buffer with a length: ERROR_INVALID_PARAMETER
    set_last_error(0xdead_beef);
    let r = GetDateFormatW(&mut ctx, LCID, 0, 0, empty, 0, N);
    assert_eq!((r, GetLastError(&mut ctx)), (0, 87));
    // 1139-1141: no buffer, length 0: the length needed (an empty string: 1)
    assert_eq!(GetDateFormatW(&mut ctx, LCID, 0, 0, empty, 0, 0), 1);
    // 1143-1153: the day of the week comes from the date; a bad time doesn't matter
    let t = put_time(
        &mut ctx,
        0x9600,
        [2002, 10, 45612, 23, 65432, 34512, 65535, 12345],
    );
    let r = GetDateFormatW(&mut ctx, LCID, 0, t, fmt, BUF, N);
    assert_eq!(get_w(&ctx, BUF), "Wednesday 23 October 2002");
    assert_eq!(r, "Wednesday 23 October 2002".len() as i32 + 1);
    // 1157-1166: the first day a SYSTEMTIME can hold
    let t = put_time(&mut ctx, 0x9600, [1601, 1, 0, 1, 0, 0, 0, 0]);
    let r = GetDateFormatW(&mut ctx, LCID, 0, t, fmt, BUF, N);
    assert_eq!(get_w(&ctx, BUF), "Monday 1 January 1601");
    assert_eq!(r, "Monday 1 January 1601".len() as i32 + 1);
    // 1168-1178: the day before it: ERROR_INVALID_PARAMETER, the buffer untouched
    let t = put_time(&mut ctx, 0x9600, [1600, 12, 0, 31, 23, 59, 59, 999]);
    put_w(&mut ctx, BUF, "pristine");
    set_last_error(0xdead_beef);
    let r = GetDateFormatW(&mut ctx, LCID, 0, t, fmt, BUF, N);
    assert_eq!((r, GetLastError(&mut ctx)), (0, 87));
    assert_eq!(get_w(&ctx, BUF), "pristine");
}

// Ported from Wine's dlls/kernel32/tests/file.c test_eof (6619-6630, 6653-6658): a new file is 0 bytes,
// and moving the file pointer doesn't change the size; data written does. A handle that isn't a
// file is ERROR_INVALID_HANDLE (Wine: kernelbase GetFileSizeEx -> NtQueryInformationFile).
#[test]
fn get_file_size_ex_follows_wine() {
    in_own_process(
        concat!(module_path!(), "::get_file_size_ex_follows_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let _dir = super::test_tmpdir::fresh_dir("winapi-k32e-fsize");
            let name = put_w(&mut ctx, 0x9400, "eof.tmp");
            let f = CreateFileW(
                &mut ctx,
                Ptr::new(name),
                0xc001_0000, // GENERIC_READ | GENERIC_WRITE | DELETE
                0,
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                0,
                0,
            );
            assert!(!f.is_invalid());
            ctx.memory.write::<u64>(0x9800, 0xdead_beef_dead_beef);
            assert!(GetFileSizeEx(&mut ctx, f, 0x9800));
            assert_eq!(ctx.memory.read::<u64>(0x9800), 0);
            SetFilePointer(&mut ctx, f, 2, Ptr::new(0), Ok(MoveMethod::FILE_BEGIN));
            assert!(GetFileSizeEx(&mut ctx, f, 0x9800));
            assert_eq!(ctx.memory.read::<u64>(0x9800), 0);
            // SetEndOfFile at offset 2 makes it 2 bytes (test_eof 6653-6658).
            assert!(SetEndOfFile(&mut ctx, f));
            assert!(GetFileSizeEx(&mut ctx, f, 0x9800));
            assert_eq!(ctx.memory.read::<u64>(0x9800), 2);
            assert!(CloseHandle(&mut ctx, f));
            set_last_error(0);
            assert!(!GetFileSizeEx(
                &mut ctx,
                crate::HANDLE::from_raw(0x7777),
                0x9800
            ));
            assert_eq!(GetLastError(&mut ctx), 6);
        },
    );
}

/// DebugBreak returns here (no EXCEPTION_BREAKPOINT: faked, see extra.rs) and leaves the last
/// error alone.
#[test]
fn debug_break_returns() {
    let mut ctx = context();
    set_last_error(0x1234);
    DebugBreak(&mut ctx);
    assert_eq!(GetLastError(&mut ctx), 0x1234);
}
