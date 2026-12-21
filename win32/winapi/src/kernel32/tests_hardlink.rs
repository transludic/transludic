//! CreateHardLinkA/W (hardlink.rs; issue 2539). Expected values are Wine's tests' (Windows'
//! behaviour): kernel32 tests file.c test_hard_link 6422-6497; where a value is Wine's
//! implementation's, its function is named. A topic module of its own.
// provenance: wine-data dlls/kernel32/tests/file.c (test expectations)

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const FILE_READ_DATA: u32 = 1;
const GENERIC_WRITE: u32 = 0x4000_0000;
const FILE_NAME_INFORMATION: u32 = 9;

const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_PATH_NOT_FOUND: u32 = 3;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_ALREADY_EXISTS: u32 = 183;

const NAME_AT: u32 = 0x2000;
const OTHER_AT: u32 = 0x2400;
const BUF: u32 = 0x3000;
const IO: u32 = 0x4000;
const READ_AT: u32 = 0x4100;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) -> u32 {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
    addr
}

fn put_w(ctx: &mut runtime::Context, addr: u32, s: &str) -> u32 {
    for (i, u) in s.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(addr + 2 * i as u32, u);
    }
    addr
}

/// A fresh C: drive with C:\TEMP, made the current directory (test_hard_link's
/// SetCurrentDirectoryA(temp_dir)).
fn own_drive(ctx: &mut runtime::Context, tag: &str) -> std::path::PathBuf {
    let dir = super::test_tmpdir::fresh_dir(&format!("winapi-k32hardlink-{tag}"));
    std::fs::create_dir_all(dir.join("TEMP")).unwrap();
    init_state(0x40_0000, 0..0);
    put_a(ctx, NAME_AT, "C:\\TEMP");
    assert!(SetCurrentDirectoryA(ctx, Ptr::new(NAME_AT)));
    dir
}

/// The disk as the file store whatever the parent's environment holds (an exported
/// THESEUS_FS_OVERLAY=1 would make these real-link tests meet the refusal instead). Called first
/// in an own-process child, before any file call caches the choice.
fn disk_store() {
    // Safety: this test's own process (--test-threads=1), before any file call reads it.
    unsafe { envvar::remove_var("THESEUS_FS_OVERLAY") };
}

/// CreateHardLinkA(new, existing) with the last error 0xdeadbeef before: (result, last error).
fn link(ctx: &mut runtime::Context, new: &str, existing: &str) -> (bool, u32) {
    put_a(ctx, NAME_AT, new);
    put_a(ctx, OTHER_AT, existing);
    set_last_error(0xdead_beef);
    let ok = CreateHardLinkA(ctx, Ptr::new(NAME_AT), Ptr::new(OTHER_AT), 0);
    (ok, last_error())
}

/// file.c's create_file: a file holding its own name.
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

fn ok_a(ctx: &mut runtime::Context, f: fn(&mut runtime::Context, Ptr<u8>) -> bool, name: &str) {
    put_a(ctx, NAME_AT, name);
    assert!(f(ctx, Ptr::new(NAME_AT)), "{name}: {}", last_error());
}

/// test_hard_link 6435-6497, step by step: a link to a file is the file (its contents, and a
/// handle on it is named by the link); then the refusals, each with Windows' error.
#[test]
fn replays_wine_test_hard_link() {
    in_own_process(
        concat!(module_path!(), "::replays_wine_test_hard_link"),
        || {
            disk_store();
            let mut ctx = context();
            let _drive = own_drive(&mut ctx, "wine");
            for dir in ["winetest_dir1", "winetest_dir2"] {
                put_a(&mut ctx, NAME_AT, dir);
                assert!(CreateDirectoryA(&mut ctx, Ptr::new(NAME_AT), 0), "{dir}");
            }
            create_file(&mut ctx, "winetest_file1");
            create_file(&mut ctx, "winetest_file2");

            assert_eq!(
                link(&mut ctx, "winetest_file3", "winetest_file1").0,
                true,
                "{}",
                last_error()
            );
            put_a(&mut ctx, NAME_AT, "winetest_file3");
            let h = CreateFileA(
                &mut ctx,
                Ptr::new(NAME_AT),
                FILE_READ_DATA,
                0,
                Ptr::new(0),
                Ok(CreationDisposition::OPEN_EXISTING),
                0,
                0,
            );
            assert!(!h.is_invalid(), "{}", last_error());

            let status = crate::ntdll::NtQueryInformationFile(
                &mut ctx,
                h.to_raw(),
                IO,
                BUF,
                200,
                FILE_NAME_INFORMATION,
            );
            assert_eq!(status, 0);
            let len = ctx.memory.read::<u32>(BUF);
            let name: Vec<u16> = (0..len / 2)
                .map(|i| ctx.memory.read::<u16>(BUF + 4 + 2 * i))
                .collect();
            let name = String::from_utf16_lossy(&name);
            assert!(name.ends_with("\\winetest_file3"), "{name}");

            assert!(ReadFile(
                &mut ctx,
                h,
                Ptr::new(BUF),
                20,
                Ptr::new(READ_AT),
                Ptr::new(0)
            ));
            let size = ctx.memory.read::<u32>(READ_AT);
            assert_eq!(
                ctx.memory.read_str(BUF).get(..size as usize),
                Some("winetest_file1")
            );
            assert!(CloseHandle(&mut ctx, h));
            ok_a(&mut ctx, DeleteFileA, "winetest_file3");

            let refusals = [
                ("winetest_file2", "winetest_file1", ERROR_ALREADY_EXISTS),
                ("WineTest_File1", "winetest_file1", ERROR_ALREADY_EXISTS),
                ("winetest_file3", "winetest_dir1", ERROR_ACCESS_DENIED),
                // Windows past XP; XP said ERROR_ALREADY_EXISTS.
                ("winetest_dir2", "winetest_dir1", ERROR_ACCESS_DENIED),
                ("winetest_dir1", "winetest_file1", ERROR_ALREADY_EXISTS),
            ];
            for (new, existing, error) in refusals {
                assert_eq!(
                    link(&mut ctx, new, existing),
                    (false, error),
                    "{new} -> {existing}"
                );
            }

            ok_a(&mut ctx, RemoveDirectoryA, "winetest_dir1");
            ok_a(&mut ctx, RemoveDirectoryA, "winetest_dir2");
            ok_a(&mut ctx, DeleteFileA, "winetest_file1");
            ok_a(&mut ctx, DeleteFileA, "winetest_file2");
        },
    );
}

/// What Wine's path gives for missing names (dlls/kernelbase/file.c CreateHardLinkW:
/// RtlDosPathNameToNtPathName_U refuses an empty or NULL name, ERROR_PATH_NOT_FOUND; NtOpenFile
/// of a missing file, STATUS_OBJECT_NAME_NOT_FOUND, ERROR_FILE_NOT_FOUND; NtSetInformationFile
/// FileLinkInformation into a missing directory, STATUS_OBJECT_PATH_NOT_FOUND), through both
/// exports; and a link made with CreateHardLinkW is the file too.
#[test]
fn missing_names_fail_as_wine() {
    in_own_process(
        concat!(module_path!(), "::missing_names_fail_as_wine"),
        || {
            disk_store();
            let mut ctx = context();
            let drive = own_drive(&mut ctx, "missing");
            create_file(&mut ctx, "file1");
            assert_eq!(link(&mut ctx, "", "file1"), (false, ERROR_PATH_NOT_FOUND));
            assert_eq!(link(&mut ctx, "file3", ""), (false, ERROR_PATH_NOT_FOUND));
            assert_eq!(
                link(&mut ctx, "file3", "nofile"),
                (false, ERROR_FILE_NOT_FOUND)
            );
            assert_eq!(
                link(&mut ctx, "nodir\\file3", "file1"),
                (false, ERROR_PATH_NOT_FOUND)
            );
            set_last_error(0xdead_beef);
            assert!(!CreateHardLinkA(
                &mut ctx,
                Ptr::new(0),
                Ptr::new(OTHER_AT),
                0
            ));
            assert_eq!(last_error(), ERROR_PATH_NOT_FOUND);
            assert!(!drive.join("TEMP").join("file3").exists());

            put_w(&mut ctx, NAME_AT, "C:\\TEMP\\file4");
            put_w(&mut ctx, OTHER_AT, "file1");
            set_last_error(0xdead_beef);
            assert!(CreateHardLinkW(
                &mut ctx,
                Ptr::new(NAME_AT),
                Ptr::new(OTHER_AT),
                0
            ));
            assert_eq!(last_error(), 0xdead_beef, "success leaves the last error");
            assert_eq!(
                std::fs::read(drive.join("TEMP").join("file4")).unwrap(),
                b"file1"
            );
            put_w(&mut ctx, NAME_AT, "file4");
            set_last_error(0xdead_beef);
            assert!(!CreateHardLinkW(
                &mut ctx,
                Ptr::new(NAME_AT),
                Ptr::new(OTHER_AT),
                0
            ));
            assert_eq!(last_error(), ERROR_ALREADY_EXISTS);
        },
    );
}

/// THESEUS_FS_OVERLAY's in-memory files have no second names: the link is refused as a host
/// file system without links refuses it under Wine (link() EPERM, file_set_error's
/// STATUS_ACCESS_DENIED: ERROR_ACCESS_DENIED), reported through faked!, and no name is made.
#[test]
fn file_store_without_links_refuses_reported() {
    in_own_process(
        concat!(
            module_path!(),
            "::file_store_without_links_refuses_reported"
        ),
        || {
            // Safety: this test's own process, before any file call reads it.
            unsafe { envvar::set_var("THESEUS_FS_OVERLAY", "1") };
            let mut ctx = context();
            let _drive = own_drive(&mut ctx, "nolinks");
            create_file(&mut ctx, "file1");
            assert_eq!(
                link(&mut ctx, "file3", "file1"),
                (false, ERROR_ACCESS_DENIED)
            );
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(_, area, what, _)| *area == "kernel32"
                        && what.contains("CreateHardLink: the file store has no hard links")),
                "{:?}",
                crate::faked::snapshot()
            );
            put_a(&mut ctx, NAME_AT, "file3");
            assert_eq!(GetFileAttributesA(&mut ctx, Ptr::new(NAME_AT)), u32::MAX);
        },
    );
}
