//! CreateHardLink's error order and codes against Wine's (issue 2663): the new name's directory
//! is looked up (NtSetInformationFile's get_nt_and_unix_names, STATUS_OBJECT_PATH_NOT_FOUND)
//! before the wineserver's set_fd_name refuses a directory (STATUS_FILE_IS_A_DIRECTORY), and a
//! link across devices is STATUS_NOT_SAME_DEVICE (server/file.c file_set_error: EXDEV),
//! ERROR_NOT_SAME_DEVICE; the per-name state of a link is reported. A topic module of its own.
// provenance: wine-data dlls/ntdll/unix/file.c NtSetInformationFile, server/fd.c set_fd_name, server/file.c file_set_error (expected values)

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;

const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_PATH_NOT_FOUND: u32 = 3;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_NOT_SAME_DEVICE: u32 = 17;
const ERROR_ALREADY_EXISTS: u32 = 183;

const NAME_AT: u32 = 0x2000;
const OTHER_AT: u32 = 0x2400;
const BUF: u32 = 0x3000;
const READ_AT: u32 = 0x4100;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) -> u32 {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
    addr
}

/// A fresh C: drive with C:\TEMP, made the current directory.
fn own_drive(ctx: &mut runtime::Context, tag: &str) -> std::path::PathBuf {
    let dir = super::test_tmpdir::fresh_dir(&format!("winapi-k32hardlink2-{tag}"));
    std::fs::create_dir_all(dir.join("TEMP")).unwrap();
    init_state(0x40_0000, 0..0);
    put_a(ctx, NAME_AT, "C:\\TEMP");
    assert!(SetCurrentDirectoryA(ctx, Ptr::new(NAME_AT)));
    dir
}

/// The disk as the file store whatever the parent's environment holds (an exported
/// THESEUS_FS_OVERLAY=1 would make the real-link checks meet the refusal instead). Called
/// first in an own-process child.
fn disk_store() {
    // Safety: this test's own process (--test-threads=1), before any file call reads it.
    unsafe { envvar::remove_var("THESEUS_FS_OVERLAY") };
}

fn link(ctx: &mut runtime::Context, new: &str, existing: &str) -> (bool, u32) {
    put_a(ctx, NAME_AT, new);
    put_a(ctx, OTHER_AT, existing);
    set_last_error(0xdead_beef);
    let ok = CreateHardLinkA(ctx, Ptr::new(NAME_AT), Ptr::new(OTHER_AT), 0);
    (ok, last_error())
}

fn create_file(ctx: &mut runtime::Context, name: &str) {
    put_a(ctx, NAME_AT, name);
    let h = CreateFileA(
        ctx,
        Ptr::new(NAME_AT),
        GENERIC_WRITE,
        0,
        Ptr::new(0),
        Ok(CreationDisposition::CREATE_ALWAYS),
        0,
        0,
    );
    assert!(!h.is_invalid(), "{name}: {}", last_error());
    put_a(ctx, BUF, name);
    let wrote = WriteFile(
        ctx,
        h.to_raw(),
        Ptr::new(BUF),
        name.len() as u32,
        Ptr::new(READ_AT),
        Ptr::new(0),
    );
    assert_ne!(wrote, 0);
    assert!(CloseHandle(ctx, h));
}

/// Hits so far of the faked! site whose description contains `what`.
fn hits(what: &str) -> u64 {
    crate::faked::snapshot()
        .into_iter()
        .filter(|(_, area, w, _)| *area == "kernel32" && w.contains(what))
        .map(|(_, _, _, n)| n)
        .sum()
}

/// Wine's order: kernelbase's CreateHardLinkW opens the existing name, then
/// NtSetInformationFile(FileLinkInformation) resolves the new name (get_nt_and_unix_names with
/// FILE_OPEN_IF: a missing directory, or a file where a directory should be, is
/// STATUS_OBJECT_PATH_NOT_FOUND), and only then the server's set_fd_name refuses a directory
/// (STATUS_FILE_IS_A_DIRECTORY, ERROR_ACCESS_DENIED) and an existing new name
/// (STATUS_OBJECT_NAME_COLLISION). So a directory linked into a missing directory is
/// ERROR_PATH_NOT_FOUND; into one that is there, ERROR_ACCESS_DENIED. Nothing is made.
#[test]
fn new_name_directory_is_looked_up_before_a_directory_is_refused() {
    in_own_process(
        concat!(
            module_path!(),
            "::new_name_directory_is_looked_up_before_a_directory_is_refused"
        ),
        || {
            disk_store();
            let mut ctx = context();
            let drive = own_drive(&mut ctx, "order");
            put_a(&mut ctx, NAME_AT, "dir1");
            assert!(CreateDirectoryA(&mut ctx, Ptr::new(NAME_AT), 0));
            create_file(&mut ctx, "file1");

            assert_eq!(
                link(&mut ctx, "nodir\\x", "dir1"),
                (false, ERROR_PATH_NOT_FOUND)
            );
            assert_eq!(
                link(&mut ctx, "file1\\x", "dir1"),
                (false, ERROR_PATH_NOT_FOUND)
            );
            assert_eq!(
                link(&mut ctx, "file1\\x", "file1"),
                (false, ERROR_PATH_NOT_FOUND)
            );
            assert!(!drive.join("TEMP").join("nodir").exists());

            assert_eq!(link(&mut ctx, "dir2", "dir1"), (false, ERROR_ACCESS_DENIED));
            assert_eq!(
                link(&mut ctx, "dir1\\x", "dir1"),
                (false, ERROR_ACCESS_DENIED)
            );
            assert_eq!(
                link(&mut ctx, "file1", "dir1"),
                (false, ERROR_ACCESS_DENIED)
            );
            assert!(!drive.join("TEMP").join("dir2").exists());

            // The existing name is opened first: missing, it wins over a missing directory.
            assert_eq!(
                link(&mut ctx, "nodir\\x", "nofile"),
                (false, ERROR_FILE_NOT_FOUND)
            );
            assert_eq!(
                link(&mut ctx, "file1", "dir1\\..\\file1"),
                (false, ERROR_ALREADY_EXISTS)
            );
        },
    );
}

/// link()'s errno as Wine's server maps it (server/file.c file_set_error): EXDEV is
/// STATUS_NOT_SAME_DEVICE, ERROR_NOT_SAME_DEVICE; ENOENT, EACCES and EEXIST as for any file
/// call (STATUS_OBJECT_NAME_NOT_FOUND, STATUS_ACCESS_DENIED, STATUS_OBJECT_NAME_COLLISION).
#[test]
fn link_errors_map_as_wines_server() {
    use std::io::{Error, ErrorKind};
    assert_eq!(
        super::hardlink::link_error(&Error::from(ErrorKind::CrossesDevices)),
        ERROR_NOT_SAME_DEVICE
    );
    assert_eq!(
        super::hardlink::link_error(&Error::from_raw_os_error(18)), // EXDEV
        ERROR_NOT_SAME_DEVICE
    );
    for (kind, code) in [
        (ErrorKind::NotFound, ERROR_FILE_NOT_FOUND),
        (ErrorKind::PermissionDenied, ERROR_ACCESS_DENIED),
        (ErrorKind::AlreadyExists, ERROR_ALREADY_EXISTS),
    ] {
        assert_eq!(
            super::hardlink::link_error(&Error::from(kind)),
            code,
            "{kind:?}"
        );
    }
}

/// A link made: the new name reads the file's bytes, and the per-name read-only mark and times
/// (NTFS keeps them per file) are a reported difference, once per link made and never for a
/// refused one.
#[test]
fn link_made_reports_its_per_name_state() {
    in_own_process(
        concat!(module_path!(), "::link_made_reports_its_per_name_state"),
        || {
            disk_store();
            let mut ctx = context();
            let drive = own_drive(&mut ctx, "made");
            create_file(&mut ctx, "file1");
            let what = "CreateHardLink: the read-only mark and times are kept per name";
            assert_eq!(
                link(&mut ctx, "nodir\\x", "file1"),
                (false, ERROR_PATH_NOT_FOUND)
            );
            assert_eq!(
                link(&mut ctx, "file1", "file1"),
                (false, ERROR_ALREADY_EXISTS)
            );
            assert_eq!(hits(what), 0);
            assert!(link(&mut ctx, "file2", "file1").0);
            assert_eq!(hits(what), 1);
            assert_eq!(
                std::fs::read(drive.join("TEMP").join("file2")).unwrap(),
                b"file1"
            );
            put_a(&mut ctx, NAME_AT, "file2");
            let h = CreateFileA(
                &mut ctx,
                Ptr::new(NAME_AT),
                GENERIC_READ,
                7,
                Ptr::new(0),
                Ok(CreationDisposition::OPEN_EXISTING),
                0,
                0,
            );
            assert!(!h.is_invalid());
            assert!(CloseHandle(&mut ctx, h));
        },
    );
}
