//! GetFileInformationByHandleEx (byhandle_info.rs; issue 2464: the stub's FALSE/ERROR_NOT_SUPPORTED
//! left Wine's file.c test reading a 0xffffffff FileNameLength for hours). Expected values are
//! Wine's tests' (Windows' behaviour): kernel32 tests file.c test_GetFileInformationByHandleEx
//! 4659-4830 and test_OpenFileById 4868-4903, ntdll tests file.c 3895-3906 (FileNameInformation
//! in a short buffer) and directory.c 682-701 (a directory entry cut short); where a value is
//! Wine's implementation's, its function is named. A topic module of its own.
// provenance: wine-data dlls/kernel32/tests/file.c dlls/ntdll/tests/file.c dlls/ntdll/tests/directory.c (test expectations)

use super::*;
use crate::test_util::{context, in_own_process};
use crate::{HANDLE, Ptr};

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const SHARE_ALL: u32 = 7;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

const FILE_BASIC_INFO: u32 = 0;
const FILE_STANDARD_INFO: u32 = 1;
const FILE_NAME_INFO: u32 = 2;
const FILE_RENAME_INFO: u32 = 3;
const FILE_DISPOSITION_INFO: u32 = 4;
const FILE_ALLOCATION_INFO: u32 = 5;
const FILE_END_OF_FILE_INFO: u32 = 6;
const FILE_ID_BOTH_DIRECTORY_INFO: u32 = 10;
const FILE_ID_BOTH_DIRECTORY_RESTART_INFO: u32 = 11;
const FILE_IO_PRIORITY_HINT_INFO: u32 = 12;
const FILE_STORAGE_INFO: u32 = 16;
const FILE_NORMALIZED_NAME_INFO: u32 = 24;

const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_NO_MORE_FILES: u32 = 18;
const ERROR_BAD_LENGTH: u32 = 24;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_CALL_NOT_IMPLEMENTED: u32 = 120;
const ERROR_MORE_DATA: u32 = 234;
const ERROR_NOACCESS: u32 = 998;

const NAME_AT: u32 = 0x2000;
const PREFIX_AT: u32 = 0x2200;
const TEMP_NAME_AT: u32 = 0x2400;
const BUF: u32 = 0x3000;
const WRITTEN_AT: u32 = 0x4000;
/// More passes than any listing here needs: a query that never ends fails the test, not hangs it.
const MAX_PASSES: usize = 64;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) -> u32 {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
    addr
}

fn fill(ctx: &mut runtime::Context, addr: u32, len: u32, byte: u8) {
    for i in 0..len {
        ctx.memory.write::<u8>(addr + i, byte);
    }
}

/// A fresh C: drive with C:\TEMP (GetTempPath's directory), made the current directory.
fn own_drive(tag: &str) -> std::path::PathBuf {
    let dir = super::test_tmpdir::fresh_dir(&format!("winapi-k32byhandle-{tag}"));
    std::fs::create_dir_all(dir.join("TEMP")).unwrap();
    init_state(0x40_0000, 0..0);
    dir
}

/// GetTempFileNameA(GetTempPathA(), "abc", 0): the file the Wine test makes.
fn temp_file(ctx: &mut runtime::Context) -> String {
    assert!(GetTempPathA(ctx, 260, NAME_AT) != 0);
    put_a(ctx, PREFIX_AT, "abc");
    assert!(GetTempFileNameA(ctx, NAME_AT, PREFIX_AT, 0, TEMP_NAME_AT) != 0);
    ctx.memory.read_str(TEMP_NAME_AT)
}

fn open(ctx: &mut runtime::Context, name: &str, access: u32, flags: u32) -> HANDLE {
    put_a(ctx, NAME_AT, name);
    let h = CreateFileA(
        ctx,
        Ptr::new(NAME_AT),
        access,
        SHARE_ALL,
        Ptr::new(0),
        Ok(CreationDisposition::OPEN_EXISTING),
        flags,
        0,
    );
    assert!(!h.is_invalid(), "CreateFileA({name}): {}", last_error());
    h
}

/// GetFileInformationByHandleEx with the last error 0xdeadbeef before: (result, last error).
fn query(ctx: &mut runtime::Context, h: HANDLE, class: u32, buf: u32, size: u32) -> (bool, u32) {
    set_last_error(0xdead_beef);
    let ok = GetFileInformationByHandleEx(ctx, h.to_raw(), class, buf, size);
    (ok, last_error())
}

fn r32(ctx: &runtime::Context, addr: u32) -> u32 {
    ctx.memory.read::<u32>(addr)
}

fn r64(ctx: &runtime::Context, addr: u32) -> u64 {
    ctx.memory.read::<u64>(addr)
}

fn wide(ctx: &runtime::Context, addr: u32, bytes: u32) -> String {
    let units: Vec<u16> = (0..bytes / 2)
        .map(|i| ctx.memory.read::<u16>(addr + 2 * i))
        .collect();
    String::from_utf16_lossy(&units)
}

/// One FILE_ID_BOTH_DIR_INFO entry: (NextEntryOffset, FileAttributes, FileNameLength, FileId,
/// FileName). Layout: include/winternl.h FILE_ID_BOTH_DIRECTORY_INFORMATION.
fn entry(ctx: &runtime::Context, at: u32) -> (u32, u32, u32, u64, String) {
    let len = r32(ctx, at + 60);
    (
        r32(ctx, at),
        r32(ctx, at + 56),
        len,
        r64(ctx, at + 96),
        wide(ctx, at + 104, len.min(512)),
    )
}

/// The entries of one FileIdBothDirectoryInfo answer at BUF, checked as file.c 4726-4735 checks
/// them (no field left at the 0xff fill) and each 8-aligned after the last.
fn entries(ctx: &runtime::Context, size: u32) -> Vec<String> {
    let mut names = Vec::new();
    let mut at = BUF;
    for _ in 0..MAX_PASSES {
        let (next, attrs, len, id, name) = entry(ctx, at);
        assert_ne!(attrs, 0xffff_ffff, "{name}");
        assert_ne!(id as u32, 0xffff_ffff, "{name}");
        assert_ne!(len, 0xffff_ffff, "{name}");
        names.push(name);
        if next == 0 {
            return names;
        }
        assert_eq!(next % 8, 0, "NextEntryOffset {next}");
        at += next;
        assert!(at + 104 <= BUF + size, "entry past the buffer");
    }
    panic!("no last entry");
}

/// file.c 4682-4686 (checks[]), on the temp directory: an unknown class, then
/// FileIdBothDirectoryInfo with size 0 or a NULL buffer; 4800-4818: the set-only classes on a
/// file. And what Wine's code gives for the rest: its FIXME classes (kernelbase
/// GetFileInformationByHandleEx: ERROR_CALL_NOT_IMPLEMENTED), a directory class on a file
/// (NtQueryDirectoryFile: STATUS_INVALID_PARAMETER), a closed handle (ERROR_INVALID_HANDLE) and
/// FileNameInformation one byte short of its structure (ntdll tests file.c 3895-3896:
/// STATUS_INFO_LENGTH_MISMATCH).
#[test]
fn errors_as_wine_checks_them() {
    in_own_process(
        concat!(module_path!(), "::errors_as_wine_checks_them"),
        || {
            let _drive = own_drive("err");
            let mut ctx = context();
            let file = temp_file(&mut ctx);
            let dir = open(
                &mut ctx,
                "C:\\TEMP\\",
                GENERIC_READ,
                FILE_FLAG_BACKUP_SEMANTICS,
            );
            let checks = [
                (0xdead_beef, 0, 0, ERROR_INVALID_PARAMETER),
                (FILE_ID_BOTH_DIRECTORY_INFO, 0, 0, ERROR_BAD_LENGTH),
                (FILE_ID_BOTH_DIRECTORY_INFO, 0, 1024, ERROR_NOACCESS),
                (FILE_ID_BOTH_DIRECTORY_INFO, BUF, 0, ERROR_BAD_LENGTH),
            ];
            for (class, buf, size, error) in checks {
                assert_eq!(
                    query(&mut ctx, dir, class, buf, size),
                    (false, error),
                    "class {class:#x} buf {buf:#x} size {size}"
                );
            }
            assert!(CloseHandle(&mut ctx, dir));

            let f = open(&mut ctx, &file, GENERIC_READ, 0);
            for class in [
                FILE_END_OF_FILE_INFO,
                FILE_IO_PRIORITY_HINT_INFO,
                FILE_ALLOCATION_INFO,
                FILE_DISPOSITION_INFO,
                FILE_RENAME_INFO,
            ] {
                assert_eq!(
                    query(&mut ctx, f, class, BUF, 64),
                    (false, ERROR_INVALID_PARAMETER),
                    "class {class}"
                );
            }
            for class in [FILE_STORAGE_INFO, FILE_NORMALIZED_NAME_INFO] {
                assert_eq!(
                    query(&mut ctx, f, class, BUF, 1024),
                    (false, ERROR_CALL_NOT_IMPLEMENTED),
                    "class {class}"
                );
            }
            assert_eq!(
                query(&mut ctx, f, FILE_ID_BOTH_DIRECTORY_INFO, BUF, 1024),
                (false, ERROR_INVALID_PARAMETER)
            );
            assert_eq!(
                query(&mut ctx, f, FILE_NAME_INFO, BUF, 7),
                (false, ERROR_BAD_LENGTH)
            );
            assert!(CloseHandle(&mut ctx, f));
            assert_eq!(
                query(&mut ctx, f, FILE_BASIC_INFO, BUF, 1024),
                (false, ERROR_INVALID_HANDLE)
            );
        },
    );
}

/// file.c 4715-4735: FileIdBothDirectoryInfo on the temp directory, 1024 bytes a call, ends with
/// FALSE and ERROR_NO_MORE_FILES (the test's while (TRUE) has no other way out); the listing is
/// ".", "..", then the files (test_OpenFileById 4871-4873: the first entry is "."). Asked again
/// it stays at ERROR_NO_MORE_FILES; FileIdBothDirectoryRestartInfo starts over at ".".
#[test]
fn id_both_directory_lists_then_no_more_files() {
    in_own_process(
        concat!(
            module_path!(),
            "::id_both_directory_lists_then_no_more_files"
        ),
        || {
            let drive = own_drive("list");
            let mut ctx = context();
            let file = temp_file(&mut ctx);
            let tmp_name = file.rsplit('\\').next().unwrap().to_string();
            std::fs::write(drive.join("TEMP").join("b.dat"), b"0123456789").unwrap();
            std::fs::create_dir(drive.join("TEMP").join("Sub")).unwrap();
            let dir = open(
                &mut ctx,
                "C:\\TEMP",
                GENERIC_READ,
                FILE_FLAG_BACKUP_SEMANTICS,
            );
            let mut names = Vec::new();
            let mut ended = false;
            for _ in 0..MAX_PASSES {
                fill(&mut ctx, BUF, 1024, 0xff);
                match query(&mut ctx, dir, FILE_ID_BOTH_DIRECTORY_INFO, BUF, 1024) {
                    (true, _) => names.extend(entries(&ctx, 1024)),
                    (false, ERROR_NO_MORE_FILES) => {
                        ended = true;
                        break;
                    }
                    other => panic!("{other:?}"),
                }
            }
            assert!(ended, "no ERROR_NO_MORE_FILES");
            let mut want = vec![".".to_string(), "..".to_string()];
            let mut rest = vec![tmp_name, "b.dat".to_string(), "Sub".to_string()];
            rest.sort_by_key(|n| n.to_ascii_uppercase());
            want.extend(rest);
            assert_eq!(names, want);
            assert_eq!(
                query(&mut ctx, dir, FILE_ID_BOTH_DIRECTORY_INFO, BUF, 1024),
                (false, ERROR_NO_MORE_FILES)
            );

            // The entries' fields (Wine: fill_file_info): "b.dat" 10 bytes, ARCHIVE; "Sub" a
            // directory, sizes 0.
            fill(&mut ctx, BUF, 1024, 0xff);
            let (ok, _) = query(
                &mut ctx,
                dir,
                FILE_ID_BOTH_DIRECTORY_RESTART_INFO,
                BUF,
                1024,
            );
            assert!(ok);
            let (_, attrs, len, _, name) = entry(&ctx, BUF);
            assert_eq!((name.as_str(), attrs, len), (".", 0x10, 2));
            let mut at = BUF;
            let mut seen = 0;
            for _ in 0..MAX_PASSES {
                let (next, attrs, _, _, name) = entry(&ctx, at);
                let eof = r64(&ctx, at + 40);
                match name.as_str() {
                    "b.dat" => {
                        assert_eq!((attrs, eof), (0x20, 10));
                        seen += 1;
                    }
                    "Sub" => {
                        assert_eq!((attrs, eof), (0x10, 0));
                        seen += 1;
                    }
                    _ => {}
                }
                if next == 0 {
                    break;
                }
                at += next;
            }
            assert_eq!(seen, 2);
            assert!(CloseHandle(&mut ctx, dir));
        },
    );
}

/// test_OpenFileById 4885-4903: 256 bytes a call finds the temp file's entry, by name, in later
/// calls; ntdll tests directory.c 682-701: a first entry whose name doesn't fit is returned cut
/// to the room left (FileNameLength the whole name's, NextEntryOffset 0, nothing past the
/// buffer written) with STATUS_BUFFER_OVERFLOW (FALSE, ERROR_MORE_DATA); Wine's
/// NtQueryDirectoryFile then moves past it.
#[test]
fn id_both_directory_small_buffers() {
    in_own_process(
        concat!(module_path!(), "::id_both_directory_small_buffers"),
        || {
            // This test edits the directory with std::fs beside the guest's calls, so the
            // guest must see the disk: an exported THESEUS_FS_OVERLAY=1 would hide its file.
            // Safety: this test's own process (--test-threads=1), before any file call.
            unsafe { envvar::remove_var("THESEUS_FS_OVERLAY") };
            let drive = own_drive("small");
            let mut ctx = context();
            let file = temp_file(&mut ctx);
            let tmp_name = file.rsplit('\\').next().unwrap().to_string();
            let dir = open(
                &mut ctx,
                "C:\\TEMP",
                GENERIC_READ,
                FILE_FLAG_BACKUP_SEMANTICS,
            );
            let mut found = false;
            for _ in 0..MAX_PASSES {
                fill(&mut ctx, BUF, 256, 0xff);
                let (ok, err) = query(&mut ctx, dir, FILE_ID_BOTH_DIRECTORY_INFO, BUF, 256);
                assert!(ok, "error {err}");
                if entries(&ctx, 256).contains(&tmp_name) {
                    found = true;
                    break;
                }
            }
            assert!(found);
            assert!(CloseHandle(&mut ctx, dir));

            // 112 bytes, the least the class takes: room for 4 characters of a name.
            std::fs::write(drive.join("TEMP").join("longname.dat"), b"x").unwrap();
            std::fs::remove_file(drive.join("TEMP").join(&tmp_name)).unwrap();
            let dir = open(
                &mut ctx,
                "C:\\TEMP",
                GENERIC_READ,
                FILE_FLAG_BACKUP_SEMANTICS,
            );
            let mut got = Vec::new();
            for _ in 0..MAX_PASSES {
                fill(&mut ctx, BUF, 0x200, 0x55);
                match query(&mut ctx, dir, FILE_ID_BOTH_DIRECTORY_INFO, BUF, 112) {
                    (true, _) => got.push(entries(&ctx, 112)),
                    (false, ERROR_MORE_DATA) => {
                        let (next, _, len, _, _) = entry(&ctx, BUF);
                        assert_eq!((next, len), (0, 24));
                        assert_eq!(wide(&ctx, BUF + 104, 8), "long");
                        assert_eq!(ctx.memory.read::<u32>(BUF + 112), 0x5555_5555);
                        got.push(vec!["(cut)".to_string()]);
                    }
                    (false, ERROR_NO_MORE_FILES) => break,
                    other => panic!("{other:?}"),
                }
            }
            assert_eq!(
                got,
                [vec!["."], vec![".."], vec!["(cut)"]]
                    .map(|v| v.into_iter().map(String::from).collect::<Vec<_>>())
            );
            assert!(CloseHandle(&mut ctx, dir));
        },
    );
}

/// file.c 4737-4798 on the temp file: FileBasicInfo's LastWriteTime moves after a WriteFile
/// (4775); FileStandardInfo has one link, no delete pending, not a directory (4778-4785);
/// FileNameInfo is the path from its first backslash, FileNameLength in bytes (4788-4798). And
/// ntdll tests file.c 3898-3906: FileNameInformation in an 8-byte buffer is
/// STATUS_BUFFER_OVERFLOW (FALSE, ERROR_MORE_DATA) with the whole name's FileNameLength and the
/// two characters that fit, the third untouched. A directory handle (Wine: fill_file_info):
/// FILE_ATTRIBUTE_DIRECTORY, Directory TRUE, sizes 0.
#[test]
fn basic_standard_and_name_of_a_file() {
    in_own_process(
        concat!(module_path!(), "::basic_standard_and_name_of_a_file"),
        || {
            let _drive = own_drive("info");
            let mut ctx = context();
            let file = temp_file(&mut ctx);
            let f = open(&mut ctx, &file, GENERIC_READ, 0);
            fill(&mut ctx, BUF, 1024, 0xff);
            assert_eq!(query(&mut ctx, f, FILE_BASIC_INFO, BUF, 1024).0, true);
            let prev_write = r64(&ctx, BUF + 16);
            assert_eq!(r32(&ctx, BUF + 32), 0x20); // FILE_ATTRIBUTE_ARCHIVE
            assert!(CloseHandle(&mut ctx, f));

            std::thread::sleep(std::time::Duration::from_millis(30));
            let f = open(&mut ctx, &file, GENERIC_WRITE, 0);
            put_a(&mut ctx, 0x2800, &file);
            let n = file.len() as u32;
            assert!(
                WriteFile(
                    &mut ctx,
                    f.to_raw(),
                    Ptr::new(0x2800),
                    n,
                    Ptr::new(WRITTEN_AT),
                    Ptr::new(0)
                ) != 0
            );
            assert!(CloseHandle(&mut ctx, f));

            let f = open(&mut ctx, &file, GENERIC_READ, 0);
            fill(&mut ctx, BUF, 1024, 0xff);
            assert_eq!(query(&mut ctx, f, FILE_BASIC_INFO, BUF, 1024).0, true);
            assert_ne!(r64(&ctx, BUF + 16), prev_write);

            fill(&mut ctx, BUF, 1024, 0xff);
            assert_eq!(query(&mut ctx, f, FILE_STANDARD_INFO, BUF, 1024).0, true);
            assert_eq!(r64(&ctx, BUF + 8), u64::from(n)); // EndOfFile
            assert_eq!(r32(&ctx, BUF + 16), 1); // NumberOfLinks
            assert_eq!(ctx.memory.read::<u8>(BUF + 20), 0); // DeletePending
            assert_eq!(ctx.memory.read::<u8>(BUF + 21), 0); // Directory

            fill(&mut ctx, BUF, 1024, 0xff);
            assert_eq!(query(&mut ctx, f, FILE_NAME_INFO, BUF, 1024).0, true);
            let from_backslash = &file[file.find('\\').unwrap()..];
            let len = r32(&ctx, BUF);
            assert_eq!(len, 2 * from_backslash.len() as u32);
            assert_eq!(wide(&ctx, BUF + 4, len), from_backslash);

            fill(&mut ctx, BUF, 1024, 0xcc);
            assert_eq!(
                query(&mut ctx, f, FILE_NAME_INFO, BUF, 8),
                (false, ERROR_MORE_DATA)
            );
            assert_eq!(r32(&ctx, BUF), len);
            assert_eq!(wide(&ctx, BUF + 4, 4), &from_backslash[..2]);
            assert_eq!(ctx.memory.read::<u16>(BUF + 8), 0xcccc);
            assert!(CloseHandle(&mut ctx, f));

            let dir = open(
                &mut ctx,
                "C:\\TEMP",
                GENERIC_READ,
                FILE_FLAG_BACKUP_SEMANTICS,
            );
            fill(&mut ctx, BUF, 1024, 0xff);
            assert_eq!(query(&mut ctx, dir, FILE_BASIC_INFO, BUF, 40).0, true);
            assert_eq!(r32(&ctx, BUF + 32), 0x10); // FILE_ATTRIBUTE_DIRECTORY
            fill(&mut ctx, BUF, 1024, 0xff);
            assert_eq!(query(&mut ctx, dir, FILE_STANDARD_INFO, BUF, 24).0, true);
            assert_eq!((r64(&ctx, BUF), r64(&ctx, BUF + 8)), (0, 0));
            assert_eq!(ctx.memory.read::<u8>(BUF + 21), 1); // Directory
            fill(&mut ctx, BUF, 1024, 0xff);
            assert_eq!(query(&mut ctx, dir, FILE_NAME_INFO, BUF, 1024).0, true);
            assert_eq!(wide(&ctx, BUF + 4, r32(&ctx, BUF)), "\\TEMP");
            assert!(CloseHandle(&mut ctx, dir));
        },
    );
}
