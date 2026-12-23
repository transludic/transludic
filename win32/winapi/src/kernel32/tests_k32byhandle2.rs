//! GetFileInformationByHandleEx classes and error orders tests_k32byhandle.rs left untested
//! (issue 2537): FileIdInfo, FileAttributeTagInfo, FileFullDirectoryInfo(+Restart), the classes
//! Wine answers STATUS_NOT_IMPLEMENTED or STATUS_INVALID_INFO_CLASS for, and the directory
//! classes' access check before their directory check. Expected values are Wine's tests'
//! (Windows' behaviour) where they have one: ntdll tests file.c
//! test_file_attribute_tag_information 4484-4504 and test_file_id_information 4422-4459;
//! otherwise Wine's implementation's, its function named. A topic module of its own.
// provenance: wine-data dlls/ntdll/tests/file.c (test expectations)

use super::*;
use crate::test_util::{context, in_own_process};
use crate::{HANDLE, Ptr};

const GENERIC_READ: u32 = 0x8000_0000;
const FILE_READ_ATTRIBUTES: u32 = 0x80;
const SHARE_ALL: u32 = 7;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
const FILE_ATTRIBUTE_ARCHIVE: u32 = 0x20;
const FILE_ATTRIBUTE_NOT_CONTENT_INDEXED: u32 = 0x2000;

const FILE_STREAM_INFO: u32 = 7;
const FILE_COMPRESSION_INFO: u32 = 8;
const FILE_ATTRIBUTE_TAG_INFO: u32 = 9;
const FILE_ID_BOTH_DIRECTORY_INFO: u32 = 10;
const FILE_FULL_DIRECTORY_INFO: u32 = 14;
const FILE_FULL_DIRECTORY_RESTART_INFO: u32 = 15;
const FILE_ALIGNMENT_INFO: u32 = 17;
const FILE_ID_INFO: u32 = 18;
const FILE_ID_EXTD_DIRECTORY_INFO: u32 = 19;
const FILE_ID_EXTD_DIRECTORY_RESTART_INFO: u32 = 20;

const ERROR_INVALID_FUNCTION: u32 = 1;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_NO_MORE_FILES: u32 = 18;
const ERROR_BAD_LENGTH: u32 = 24;
const ERROR_INVALID_PARAMETER: u32 = 87;

const NAME_AT: u32 = 0x2000;
const PREFIX_AT: u32 = 0x2200;
const TEMP_NAME_AT: u32 = 0x2400;
const BUF: u32 = 0x3000;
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

fn r32(ctx: &runtime::Context, addr: u32) -> u32 {
    ctx.memory.read::<u32>(addr)
}

fn wide(ctx: &runtime::Context, addr: u32, bytes: u32) -> String {
    let units: Vec<u16> = (0..bytes / 2)
        .map(|i| ctx.memory.read::<u16>(addr + 2 * i))
        .collect();
    String::from_utf16_lossy(&units)
}

/// A fresh C: drive with C:\TEMP (GetTempPath's directory), made the current directory.
fn own_drive(tag: &str) -> std::path::PathBuf {
    let dir = super::test_tmpdir::fresh_dir(&format!("winapi-k32byhandle2-{tag}"));
    std::fs::create_dir_all(dir.join("TEMP")).unwrap();
    init_state(0x40_0000, 0..0);
    dir
}

/// GetTempFileNameA(GetTempPathA(), "abc", 0): the file the Wine tests make.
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
fn query(ctx: &mut runtime::Context, h: u32, class: u32, buf: u32, size: u32) -> (bool, u32) {
    set_last_error(0xdead_beef);
    let ok = GetFileInformationByHandleEx(ctx, h, class, buf, size);
    (ok, last_error())
}

/// FileStreamInfo, FileCompressionInfo and FileAlignmentInfo go to NtQueryInformationFile
/// (FileStreamInformation 22, FileCompressionInformation 28, FileAlignmentInformation 17),
/// which checks the size (info_sizes 30, none, 4: STATUS_INFO_LENGTH_MISMATCH,
/// ERROR_BAD_LENGTH) and the handle (STATUS_INVALID_HANDLE) before its switch's default
/// (STATUS_NOT_IMPLEMENTED, ERROR_INVALID_FUNCTION), never reading the buffer (Wine:
/// dlls/ntdll/unix/file.c NtQueryInformationFile, server/fd.c default_fd_get_file_info). The
/// FileIdExtdDirectory classes are NtQueryDirectoryFile's STATUS_INVALID_INFO_CLASS
/// (ERROR_INVALID_PARAMETER).
#[test]
fn unanswered_classes_fail_in_wine_order() {
    in_own_process(
        concat!(module_path!(), "::unanswered_classes_fail_in_wine_order"),
        || {
            let _drive = own_drive("order");
            let mut ctx = context();
            let file = temp_file(&mut ctx);
            let h = open(&mut ctx, &file, GENERIC_READ, 0).to_raw();
            let bad = 0xdead_beef;
            let checks = [
                (bad, FILE_STREAM_INFO, BUF, 29, ERROR_BAD_LENGTH),
                (bad, FILE_STREAM_INFO, BUF, 30, ERROR_INVALID_HANDLE),
                (h, FILE_STREAM_INFO, 0, 30, ERROR_INVALID_FUNCTION),
                (bad, FILE_COMPRESSION_INFO, 0, 0, ERROR_INVALID_HANDLE),
                (h, FILE_COMPRESSION_INFO, 0, 0, ERROR_INVALID_FUNCTION),
                (bad, FILE_ALIGNMENT_INFO, BUF, 3, ERROR_BAD_LENGTH),
                (bad, FILE_ALIGNMENT_INFO, BUF, 4, ERROR_INVALID_HANDLE),
                (h, FILE_ALIGNMENT_INFO, BUF, 4, ERROR_INVALID_FUNCTION),
                (
                    h,
                    FILE_ID_EXTD_DIRECTORY_INFO,
                    BUF,
                    1024,
                    ERROR_INVALID_PARAMETER,
                ),
                (
                    h,
                    FILE_ID_EXTD_DIRECTORY_RESTART_INFO,
                    BUF,
                    1024,
                    ERROR_INVALID_PARAMETER,
                ),
            ];
            for (handle, class, buf, size, error) in checks {
                assert_eq!(
                    query(&mut ctx, handle, class, buf, size),
                    (false, error),
                    "handle {handle:#x} class {class} size {size}"
                );
            }
        },
    );
}

/// NtQueryDirectoryFile asks for FILE_LIST_DIRECTORY (server_get_unix_fd) before it looks at
/// whether the handle is a directory's: a file handle without FILE_READ_DATA is
/// ERROR_ACCESS_DENIED, one with it ERROR_INVALID_PARAMETER (Wine: dlls/ntdll/unix/file.c
/// NtQueryDirectoryFile).
#[test]
fn directory_classes_check_access_first() {
    in_own_process(
        concat!(module_path!(), "::directory_classes_check_access_first"),
        || {
            let _drive = own_drive("access");
            let mut ctx = context();
            let file = temp_file(&mut ctx);
            let attrs_only = open(&mut ctx, &file, FILE_READ_ATTRIBUTES, 0).to_raw();
            let readable = open(&mut ctx, &file, GENERIC_READ, 0).to_raw();
            for class in [FILE_ID_BOTH_DIRECTORY_INFO, FILE_FULL_DIRECTORY_INFO] {
                assert_eq!(
                    query(&mut ctx, attrs_only, class, BUF, 1024),
                    (false, ERROR_ACCESS_DENIED),
                    "class {class}"
                );
                assert_eq!(
                    query(&mut ctx, readable, class, BUF, 1024),
                    (false, ERROR_INVALID_PARAMETER),
                    "class {class}"
                );
            }
        },
    );
}

/// test_file_attribute_tag_information 4484-4504 through kernelbase: one byte short, then a
/// temp file's attributes (archive, the content-indexing bit aside) and no reparse tag; a
/// directory's are FILE_ATTRIBUTE_DIRECTORY. test_file_id_information 4422-4459: FileIdInfo's
/// FileId high 64 bits are 0 and its serial's high half is filled.
#[test]
fn attribute_tag_and_id_info() {
    in_own_process(
        concat!(module_path!(), "::attribute_tag_and_id_info"),
        || {
            let _drive = own_drive("tag");
            let mut ctx = context();
            let file = temp_file(&mut ctx);
            let h = open(&mut ctx, &file, GENERIC_READ, 0).to_raw();
            assert_eq!(
                query(&mut ctx, h, FILE_ATTRIBUTE_TAG_INFO, BUF, 7),
                (false, ERROR_BAD_LENGTH)
            );
            fill(&mut ctx, BUF, 8, 0x11);
            assert!(query(&mut ctx, h, FILE_ATTRIBUTE_TAG_INFO, BUF, 8).0);
            assert_eq!(
                r32(&ctx, BUF) & !FILE_ATTRIBUTE_NOT_CONTENT_INDEXED,
                FILE_ATTRIBUTE_ARCHIVE
            );
            assert_eq!(r32(&ctx, BUF + 4), 0, "ReparseTag");

            let dir = open(
                &mut ctx,
                "C:\\TEMP",
                GENERIC_READ,
                FILE_FLAG_BACKUP_SEMANTICS,
            )
            .to_raw();
            assert!(query(&mut ctx, dir, FILE_ATTRIBUTE_TAG_INFO, BUF, 8).0);
            assert_eq!(r32(&ctx, BUF), FILE_ATTRIBUTE_DIRECTORY);

            assert_eq!(
                query(&mut ctx, h, FILE_ID_INFO, BUF, 23),
                (false, ERROR_BAD_LENGTH)
            );
            fill(&mut ctx, BUF, 24, 0x11);
            assert!(query(&mut ctx, h, FILE_ID_INFO, BUF, 24).0);
            assert_ne!(r32(&ctx, BUF + 4), 0x1111_1111);
            assert_eq!([r32(&ctx, BUF + 16), r32(&ctx, BUF + 20)], [0, 0]);
            assert_ne!([r32(&ctx, BUF + 8), r32(&ctx, BUF + 12)], [0, 0]);
        },
    );
}

/// FileFullDirectoryInfo on the temp directory: FILE_FULL_DIRECTORY_INFORMATION entries
/// (FileName at 68: Wine's dir_info_size), ".", "..", then the files, then FALSE and
/// ERROR_NO_MORE_FILES, which stays; FileFullDirectoryRestartInfo starts over at "." (Wine:
/// dlls/ntdll/unix/file.c NtQueryDirectoryFile, its cached dir_data).
#[test]
fn full_directory_lists_then_restarts() {
    in_own_process(
        concat!(module_path!(), "::full_directory_lists_then_restarts"),
        || {
            let _drive = own_drive("full");
            let mut ctx = context();
            let file = temp_file(&mut ctx);
            let base = file.rsplit('\\').next().unwrap().to_string();
            let dir = open(
                &mut ctx,
                "C:\\TEMP",
                GENERIC_READ,
                FILE_FLAG_BACKUP_SEMANTICS,
            )
            .to_raw();
            let mut names = Vec::new();
            let mut ended = false;
            for _ in 0..MAX_PASSES {
                fill(&mut ctx, BUF, 1024, 0xff);
                match query(&mut ctx, dir, FILE_FULL_DIRECTORY_INFO, BUF, 1024) {
                    (true, _) => {
                        let mut at = BUF;
                        for _ in 0..MAX_PASSES {
                            let len = r32(&ctx, at + 60);
                            assert_ne!(r32(&ctx, at + 56), 0xffff_ffff, "attributes");
                            names.push(wide(&ctx, at + 68, len.min(512)));
                            let next = r32(&ctx, at);
                            if next == 0 {
                                break;
                            }
                            assert_eq!(next % 8, 0);
                            at += next;
                        }
                    }
                    (false, ERROR_NO_MORE_FILES) => {
                        ended = true;
                        break;
                    }
                    other => panic!("{other:?}"),
                }
            }
            assert!(ended, "no ERROR_NO_MORE_FILES");
            assert_eq!(
                names.get(..2),
                Some(&[".".to_string(), "..".to_string()][..])
            );
            assert!(
                names.iter().any(|n| n.eq_ignore_ascii_case(&base)),
                "{names:?}"
            );
            assert_eq!(
                query(&mut ctx, dir, FILE_FULL_DIRECTORY_INFO, BUF, 1024),
                (false, ERROR_NO_MORE_FILES)
            );
            assert!(query(&mut ctx, dir, FILE_FULL_DIRECTORY_RESTART_INFO, BUF, 1024).0);
            assert_eq!(wide(&ctx, BUF + 68, r32(&ctx, BUF + 60)), ".");
        },
    );
}
