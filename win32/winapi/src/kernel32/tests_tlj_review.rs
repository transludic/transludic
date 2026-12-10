//! k32tlj review follow-ups (k32cov lane): read-only files across CreateFile and MoveFile, the
//! GetDiskFreeSpace(Ex) root forms, GetDriveType(NULL) on the CD-ROM and VerifyVersionInfo's
//! mask check, each against Wine 12 or Microsoft's documentation. A topic module of its own, so
//! new tests don't append to the shared test files.

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &[u8]) {
    for (i, &b) in s.iter().enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

fn put_w(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, u) in s.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(addr + 2 * i as u32, u);
    }
}

/// A fresh directory of this process's, made the current one.
fn own_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("winapi-k32tlj-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::env::set_current_dir(&dir).unwrap();
    dir
}

fn create_a(
    ctx: &mut runtime::Context,
    name: u32,
    access: u32,
    disposition: CreationDisposition,
    attrs: u32,
) -> (crate::HANDLE, u32) {
    set_last_error(0xdeadbeef);
    let h = CreateFileA(
        ctx,
        Ptr::new(name),
        access,
        7,
        Ptr::new(0),
        Ok(disposition),
        attrs,
        0,
    );
    (h, last_error())
}

// provenance: wine-data dlls/kernel32/tests/file.c test_file_readonly_access (6290-6356) (LGPL-2.1-or-later)
/// A file created with FILE_ATTRIBUTE_READONLY is read-only: it doesn't open for GENERIC_WRITE
/// (ERROR_ACCESS_DENIED), MoveFileA there and back keeps the mark, DeleteFileA refuses it, and
/// once SetFileAttributesA makes it normal it can be deleted.
#[test]
fn read_only_create_and_move_follow_wine() {
    in_own_process(
        concat!(module_path!(), "::read_only_create_and_move_follow_wine"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let _dir = own_dir("ro");
            let (name, name2) = (0x2000u32, 0x2100u32);
            put_a(&mut ctx, name, b"ro1.tmp\0");
            put_a(&mut ctx, name2, b"ro2.tmp\0");
            let (h, _) = create_a(&mut ctx, name, 0, CreationDisposition::CREATE_ALWAYS, 1);
            assert!(!h.is_invalid());
            assert!(CloseHandle(&mut ctx, h));
            let (h, e) = create_a(
                &mut ctx,
                name,
                0x4000_0000,
                CreationDisposition::OPEN_EXISTING,
                0x80,
            );
            assert!(h.is_invalid());
            assert_eq!(e, 5); // ERROR_ACCESS_DENIED
            assert!(MoveFileA(&mut ctx, Ptr::new(name), Ptr::new(name2)));
            assert!(MoveFileA(&mut ctx, Ptr::new(name2), Ptr::new(name)));
            set_last_error(0xdeadbeef);
            assert!(!DeleteFileA(&mut ctx, Ptr::new(name)));
            assert_eq!(last_error(), 5);
            assert_ne!(GetFileAttributesA(&mut ctx, Ptr::new(name)) & 1, 0);
            assert!(SetFileAttributesA(&mut ctx, Ptr::new(name), 0x80));
            assert!(DeleteFileA(&mut ctx, Ptr::new(name)));
        },
    );
}

// provenance: clean (expected values: Microsoft's MoveFileEx docs and Wine 12's
// NtSetInformationFile(FileRenameInformation): replacing a read-only file is ERROR_ACCESS_DENIED)
/// MoveFileExW with MOVEFILE_REPLACE_EXISTING onto a read-only file fails with
/// ERROR_ACCESS_DENIED and leaves both files; a moved read-only file is read-only at its new name
/// and its old name no longer is.
#[test]
fn move_onto_read_only_target_is_refused() {
    in_own_process(
        concat!(module_path!(), "::move_onto_read_only_target_is_refused"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let _dir = own_dir("mvro");
            let (src, dst, other) = (0x2000u32, 0x2100u32, 0x2200u32);
            put_a(&mut ctx, src, b"src.tmp\0");
            put_a(&mut ctx, dst, b"dst.tmp\0");
            put_a(&mut ctx, other, b"other.tmp\0");
            for (n, attrs) in [(src, 0x80), (dst, 1)] {
                let (h, _) = create_a(&mut ctx, n, 0, CreationDisposition::CREATE_NEW, attrs);
                assert!(!h.is_invalid());
                assert!(CloseHandle(&mut ctx, h));
            }
            let (ws, wd, wo) = (0x3000u32, 0x3100u32, 0x3200u32);
            put_w(&mut ctx, ws, "src.tmp");
            put_w(&mut ctx, wd, "dst.tmp");
            put_w(&mut ctx, wo, "other.tmp");
            set_last_error(0xdeadbeef);
            assert!(!MoveFileExW(&mut ctx, Ptr::new(ws), Ptr::new(wd), 1));
            assert_eq!(last_error(), 5);
            assert_ne!(GetFileAttributesA(&mut ctx, Ptr::new(src)), u32::MAX);
            assert_ne!(GetFileAttributesA(&mut ctx, Ptr::new(dst)) & 1, 0);
            // The read-only file moves to a new name: the mark goes with it.
            assert!(MoveFileExW(&mut ctx, Ptr::new(wd), Ptr::new(wo), 0));
            assert_ne!(GetFileAttributesA(&mut ctx, Ptr::new(other)) & 1, 0);
            assert!(MoveFileExW(&mut ctx, Ptr::new(ws), Ptr::new(wd), 0));
            assert_eq!(GetFileAttributesA(&mut ctx, Ptr::new(dst)) & 1, 0);
            assert!(SetFileAttributesA(&mut ctx, Ptr::new(other), 0x80));
        },
    );
}

// provenance: clean (expected values: Microsoft's GetDiskFreeSpaceEx docs, the \\?\ prefix
// naming a path as is; Wine 12 dlls/kernelbase/volume.c GetDiskFreeSpaceExW)
/// GetDiskFreeSpace(Ex)A of "\\?\C:\" succeeds as "C:\" does; a directory missing from the
/// hosted tree on C: still reports the drive's space, a reported difference (Windows fails it),
/// so a game's save screen asking about a save directory it hasn't made yet works.
#[test]
fn disk_free_space_root_forms() {
    in_own_process(
        concat!(module_path!(), "::disk_free_space_root_forms"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let _dir = own_dir("diskfree");
            let (s, spc, bps, free, total) = (0x2000u32, 0x2100u32, 0x2104, 0x2108, 0x210c);
            let (avail, tot) = (0x2200u32, 0x2208u32);
            for root in [&b"\\\\?\\C:\\\0"[..], b"C:\\NoSuchSaveDir\\\0"] {
                put_a(&mut ctx, s, root);
                set_last_error(0xdeadbeef);
                assert!(
                    GetDiskFreeSpaceA(&mut ctx, s, spc, bps, free, total),
                    "{root:?}"
                );
                assert!(GetDiskFreeSpaceExA(&mut ctx, s, avail, tot, 0), "{root:?}");
                assert_eq!(ctx.memory.read::<u64>(tot), 0x7fff_8000);
            }
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(kind, _, what, _)| *kind == "differs"
                        && what.starts_with("GetDiskFreeSpace(Ex) of a directory missing"))
            );
        },
    );
}

// provenance: clean (expected values: Microsoft's GetDriveType docs: NULL uses the root of the
// current directory)
/// GetDriveTypeA(NULL) with the current directory on the CD-ROM drive is DRIVE_CDROM; back on
/// C: it is DRIVE_FIXED.
#[test]
fn drive_type_of_null_follows_the_current_directory() {
    in_own_process(
        concat!(
            module_path!(),
            "::drive_type_of_null_follows_the_current_directory"
        ),
        || {
            let dir = own_dir("cdnull");
            std::fs::create_dir_all(dir.join("CD1")).unwrap();
            // SAFETY: this child process runs only this test, on one thread, before the first
            // read of THESEUS_CDROM.
            unsafe { std::env::set_var("THESEUS_CDROM", "D,CD1,CD1") };
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            assert_eq!(GetDriveTypeA(&mut ctx, 0), 3); // DRIVE_FIXED
            put_a(&mut ctx, 0x2000, b"D:\\\0");
            assert!(SetCurrentDirectoryA(&mut ctx, Ptr::new(0x2000)));
            assert_eq!(GetDriveTypeA(&mut ctx, 0), 5); // DRIVE_CDROM
            put_a(&mut ctx, 0x2000, b"C:\\\0");
            assert!(SetCurrentDirectoryA(&mut ctx, Ptr::new(0x2000)));
            assert_eq!(GetDriveTypeA(&mut ctx, 0), 3);
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/ntdll/version.c RtlVerifyVersionInfo checks
// the masks before the structure: STATUS_INVALID_PARAMETER, ERROR_BAD_ARGUMENTS from kernel32)
/// VerifyVersionInfoA/W with a zero type mask fail with ERROR_BAD_ARGUMENTS without reading the
/// structure (a NULL one doesn't fault).
#[test]
fn verify_version_info_zero_mask_reads_nothing() {
    let mut ctx = context();
    for wide in [false, true] {
        set_last_error(0xdeadbeef);
        let ok = if wide {
            VerifyVersionInfoW(&mut ctx, 0, 0, 0x18)
        } else {
            VerifyVersionInfoA(&mut ctx, 0, 0, 0x18)
        };
        assert!(!ok);
        assert_eq!(last_error(), 160);
    }
}
