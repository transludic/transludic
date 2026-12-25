//! r1 review fixes for cov-k32file3 (issue 2843):
//! - CreateFileMapping checks file handle access before growing (returns ERROR_ACCESS_DENIED,
//!   not ERROR_NOT_ENOUGH_MEMORY), including under THESEUS_FS_OVERLAY=1;
//! - find_short_wine::is_invalid_dos_char treats any char > 0x7f as invalid (hashed as '_');
//! - ReadFile/WriteFile log a faked! when touching a PAGE_GUARD buffer;
//! - WriteFile allows reading from a PAGE_EXECUTE buffer;
//! - ReadFile checks buffer protection before advancing overlapped file position;
//! - name_refusal strips forward-slash device prefixes (`//./`, `//?/`, `/??/`).

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_NOACCESS: u32 = 998;
const PAGE_READONLY: u32 = 0x02;
const PAGE_READWRITE: u32 = 0x04;
const PAGE_EXECUTE: u32 = 0x10;
const PAGE_EXECUTE_READ: u32 = 0x20;
const PAGE_GUARD: u32 = 0x100;
const NAME_AT: u32 = 0x2000;
const BYTES_AT: u32 = 0x2400;
const OV_AT: u32 = 0x2800;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) -> u32 {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
    addr
}

fn own_drive(ctx: &mut runtime::Context, tag: &str) -> std::path::PathBuf {
    let dir = super::test_tmpdir::fresh_dir(&format!("winapi-k32file3-r1-{tag}"));
    std::fs::create_dir_all(dir.join("TEMP")).unwrap();
    init_state(0x40_0000, 0..0);
    put_a(ctx, NAME_AT, "C:\\TEMP");
    assert!(SetCurrentDirectoryA(ctx, Ptr::new(NAME_AT)));
    dir
}

fn reserve_low_memory(size: usize) {
    let mut m = super::mappings();
    m.set_limit(size);
    assert!(m.reserve_at("null".into(), 0, 0x10000));
}

fn run_readonly_mapping_no_grow(tag: &str, overlay: bool) {
    if overlay {
        unsafe { std::env::set_var("THESEUS_FS_OVERLAY", "1") };
    }
    let mut ctx = context();
    let _dir = own_drive(&mut ctx, tag);
    put_a(&mut ctx, NAME_AT, "six.tmp");
    let hw = CreateFileA(
        &mut ctx,
        Ptr::new(NAME_AT),
        GENERIC_READ | GENERIC_WRITE,
        0,
        Ptr::new(0),
        Ok(CreationDisposition::CREATE_ALWAYS),
        0x80,
        0,
    );
    assert!(!hw.is_invalid());
    let data_addr = 0x3000;
    for (i, &b) in b"abcdef".iter().enumerate() {
        ctx.memory.write::<u8>(data_addr + i as u32, b);
    }
    assert_eq!(
        WriteFile(
            &mut ctx,
            hw.to_raw(),
            Ptr::new(data_addr),
            6,
            Ptr::new(BYTES_AT),
            Ptr::new(0),
        ),
        1
    );
    assert!(CloseHandle(&mut ctx, hw));

    // Reopen read-only and request PAGE_READWRITE past EOF: must fail with ERROR_ACCESS_DENIED
    // (5), not ERROR_NOT_ENOUGH_MEMORY (8), and must not grow the 6-byte file.
    let hr = CreateFileA(
        &mut ctx,
        Ptr::new(NAME_AT),
        GENERIC_READ,
        1,
        Ptr::new(0),
        Ok(CreationDisposition::OPEN_EXISTING),
        0x80,
        0,
    );
    assert!(!hr.is_invalid());
    set_last_error(0xdead_beef);
    let m = CreateFileMappingA(&mut ctx, hr, 0, PAGE_READWRITE, 0, 0x1000, 0);
    assert!(m.is_null());
    assert_eq!(last_error(), ERROR_ACCESS_DENIED);
    assert_eq!(GetFileSize(&mut ctx, hr, Ptr::new(0)), 6);

    // PAGE_EXECUTE_READ on a GENERIC_READ-only handle also fails with ERROR_ACCESS_DENIED.
    set_last_error(0xdead_beef);
    let m = CreateFileMappingA(&mut ctx, hr, 0, PAGE_EXECUTE_READ, 0, 0, 0);
    assert!(m.is_null());
    assert_eq!(last_error(), ERROR_ACCESS_DENIED);

    // PAGE_READONLY within the file's size succeeds.
    let m = CreateFileMappingA(&mut ctx, hr, 0, PAGE_READONLY, 0, 0, 0);
    assert!(!m.is_null());
    assert!(CloseHandle(&mut ctx, m));
    assert!(CloseHandle(&mut ctx, hr));
}

#[test]
fn mapping_checks_handle_access_before_grow_disk() {
    in_own_process(
        concat!(
            module_path!(),
            "::mapping_checks_handle_access_before_grow_disk"
        ),
        || run_readonly_mapping_no_grow("ro-disk", false),
    );
}

#[test]
fn mapping_checks_handle_access_before_grow_overlay() {
    in_own_process(
        concat!(
            module_path!(),
            "::mapping_checks_handle_access_before_grow_overlay"
        ),
        || run_readonly_mapping_no_grow("ro-overlay", true),
    );
}

#[test]
fn find_short_wine_hashes_non_ascii_as_underscore() {
    // Wine: dlls/ntdll/unix/file.c is_invalid_dos_char: ch > 0x7f -> '_'
    let short = super::find_short_wine::wine_short_name("café.txt").expect("not legal 8.3");
    assert!(
        short.starts_with("CAF_~"),
        "expected non-ASCII 'é' to hash as '_', got {short}"
    );
    assert!(short.ends_with(".TXT"), "got {short}");
    let ext_short = super::find_short_wine::wine_short_name("file.tést").expect("not legal 8.3");
    assert!(
        ext_short.ends_with(".T_S"),
        "expected non-ASCII extension char to become '_', got {ext_short}"
    );
}

#[test]
fn writefile_allows_page_execute_and_logs_page_guard() {
    in_own_process(
        concat!(
            module_path!(),
            "::writefile_allows_page_execute_and_logs_page_guard"
        ),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x80_0000);
            let _dir = own_drive(&mut ctx, "execguard");
            reserve_low_memory(0x80_0000);
            put_a(&mut ctx, NAME_AT, "eg.tmp");
            let h = CreateFileA(
                &mut ctx,
                Ptr::new(NAME_AT),
                GENERIC_READ | GENERIC_WRITE,
                0,
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                0x80,
                0,
            );
            assert!(!h.is_invalid());
            let mem = VirtualAlloc(&mut ctx, Ptr::new(0), 0x2000, 0x1000, PAGE_READWRITE);
            assert_ne!(mem, 0);
            for (i, &b) in b"hello!".iter().enumerate() {
                ctx.memory.write::<u8>(mem + i as u32, b);
            }
            // WriteFile from a PAGE_EXECUTE buffer succeeds.
            assert!(VirtualProtect(
                &mut ctx,
                mem,
                0x1000,
                PAGE_EXECUTE,
                BYTES_AT
            ));
            assert_eq!(
                WriteFile(
                    &mut ctx,
                    h.to_raw(),
                    Ptr::new(mem),
                    6,
                    Ptr::new(BYTES_AT),
                    Ptr::new(0),
                ),
                1
            );
            assert_eq!(ctx.memory.read::<u32>(BYTES_AT), 6);

            // PAGE_GUARD buffer logs a faked! site.
            assert!(VirtualProtect(
                &mut ctx,
                mem + 0x1000,
                0x1000,
                PAGE_READWRITE | PAGE_GUARD,
                BYTES_AT,
            ));
            let before: u64 = crate::faked::snapshot()
                .iter()
                .filter(|(_, _, what, _)| what.contains("PAGE_GUARD"))
                .map(|(_, _, _, n)| *n)
                .sum();
            assert_eq!(
                WriteFile(
                    &mut ctx,
                    h.to_raw(),
                    Ptr::new(mem + 0x1000),
                    4,
                    Ptr::new(BYTES_AT),
                    Ptr::new(0),
                ),
                1
            );
            let after: u64 = crate::faked::snapshot()
                .iter()
                .filter(|(_, _, what, _)| what.contains("PAGE_GUARD"))
                .map(|(_, _, _, n)| *n)
                .sum();
            assert!(after > before, "expected PAGE_GUARD faked! hit");
            assert!(CloseHandle(&mut ctx, h));
        },
    );
}

#[test]
fn readfile_buffer_check_precedes_overlapped_seek() {
    in_own_process(
        concat!(
            module_path!(),
            "::readfile_buffer_check_precedes_overlapped_seek"
        ),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x80_0000);
            let _dir = own_drive(&mut ctx, "ovorder");
            reserve_low_memory(0x80_0000);
            put_a(&mut ctx, NAME_AT, "ov.tmp");
            let h = CreateFileA(
                &mut ctx,
                Ptr::new(NAME_AT),
                GENERIC_READ | GENERIC_WRITE,
                0,
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                0x80,
                0,
            );
            assert!(!h.is_invalid());
            let data = 0x3000;
            for i in 0..32u32 {
                ctx.memory.write::<u8>(data + i, b'a' + (i as u8 % 26));
            }
            assert_eq!(
                WriteFile(
                    &mut ctx,
                    h.to_raw(),
                    Ptr::new(data),
                    32,
                    Ptr::new(BYTES_AT),
                    Ptr::new(0)
                ),
                1
            );
            // Reset file pointer to 0.
            assert_eq!(
                SetFilePointer(&mut ctx, h, 0, Ptr::new(0), Ok(MoveMethod::FILE_BEGIN)),
                0
            );
            let ro = VirtualAlloc(&mut ctx, Ptr::new(0), 0x1000, 0x1000, PAGE_READONLY);
            assert_ne!(ro, 0);
            // OVERLAPPED with Offset = 16 (at OV_AT + 8).
            for off in (0..20).step_by(4) {
                ctx.memory.write::<u32>(OV_AT + off, 0);
            }
            ctx.memory.write::<u32>(OV_AT + 8, 16);
            set_last_error(0xdead_beef);
            assert!(!ReadFile(
                &mut ctx,
                h,
                Ptr::new(ro),
                8,
                Ptr::new(BYTES_AT),
                Ptr::new(OV_AT),
            ));
            assert_eq!(last_error(), ERROR_NOACCESS);
            // File pointer must still be 0, not 16.
            assert_eq!(
                SetFilePointer(&mut ctx, h, 0, Ptr::new(0), Ok(MoveMethod::FILE_CURRENT)),
                0
            );
            assert!(CloseHandle(&mut ctx, h));
        },
    );
}

#[test]
fn name_refusal_strips_slash_device_prefixes() {
    assert_eq!(super::k32file3::name_refusal("//./C:/TEMP/a"), None);
    assert_eq!(super::k32file3::name_refusal("//?/C:/TEMP/a"), None);
    assert_eq!(super::k32file3::name_refusal("/??/C:/TEMP/a"), None);
    assert_eq!(super::k32file3::name_refusal("//./C:/bad:dir/a"), Some(123));
}
