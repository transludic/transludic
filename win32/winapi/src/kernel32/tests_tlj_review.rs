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
/// GetDiskFreeSpace(Ex)A of "\\?\C:\" succeeds as "C:\" does (Windows' behaviour).
/// DIVERGENCE, not Windows' behaviour: a directory missing from the hosted tree on C: still
/// reports the drive's space, where Windows and Wine fail with ERROR_FILE_NOT_FOUND. This is
/// the interim for issue 1170 (the hosted tree drops an install's empty directories, such as the
/// Deus Ex demo's Save), checked here with its soft "differs" mark; once 1170 is fixed the
/// Windows error comes back and this half of the test goes.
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
            // GetVolumeInformationA(NULL) agrees: the CD's file system (CDFS) and label.
            let (label, fs) = (0x3000u32, 0x3100u32);
            assert!(GetVolumeInformationA(
                &mut ctx, 0, label, 32, 0, 0, 0, fs, 32
            ));
            assert_eq!(ctx.memory.read_str(label), "CD1");
            assert_eq!(ctx.memory.read_str(fs), "CDFS");
            put_a(&mut ctx, 0x2000, b"C:\\\0");
            assert!(SetCurrentDirectoryA(&mut ctx, Ptr::new(0x2000)));
            assert_eq!(GetDriveTypeA(&mut ctx, 0), 3);
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/ntdll/version.c RtlVerifyVersionInfo checks
// the masks before the structure: STATUS_INVALID_PARAMETER, ERROR_BAD_ARGUMENTS from kernel32)
/// VerifyVersionInfoW with a zero type mask fails with ERROR_BAD_ARGUMENTS without reading the
/// structure (a NULL one doesn't fault). (Not the A form: Wine's VerifyVersionInfoA copies the
/// structure to its W form first, so NULL faults there.)
#[test]
fn verify_version_info_zero_mask_reads_nothing() {
    let mut ctx = context();
    set_last_error(0xdeadbeef);
    assert!(!VerifyVersionInfoW(&mut ctx, 0, 0, 0x18));
    assert_eq!(last_error(), 160);
}

// provenance: clean (expected values: Wine 12 dlls/ntdll/unix/file.c NtCreateFile, FILE_CREATE on
// an existing file is STATUS_OBJECT_NAME_COLLISION before any access check: ERROR_FILE_EXISTS)
/// CREATE_NEW of an existing read-only file is ERROR_FILE_EXISTS (80), not ERROR_ACCESS_DENIED: a
/// loop making unique names retries on 80.
#[test]
fn create_new_on_read_only_file_is_file_exists() {
    in_own_process(
        concat!(
            module_path!(),
            "::create_new_on_read_only_file_is_file_exists"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let _dir = own_dir("crnew");
            put_a(&mut ctx, 0x2000, b"ro.tmp\0");
            let (h, _) = create_a(&mut ctx, 0x2000, 0, CreationDisposition::CREATE_NEW, 1);
            assert!(!h.is_invalid());
            assert!(CloseHandle(&mut ctx, h));
            let (h, e) = create_a(
                &mut ctx,
                0x2000,
                0x4000_0000,
                CreationDisposition::CREATE_NEW,
                0x80,
            );
            assert!(h.is_invalid());
            assert_eq!(e, 80); // ERROR_FILE_EXISTS
            assert!(SetFileAttributesA(&mut ctx, Ptr::new(0x2000), 0x80));
        },
    );
}

// provenance: clean (expected values: Wine 12 dlls/msvcrt/file.c _wunlink/remove -> DeleteFileW and
// rename -> MoveFileExW; dlls/kernelbase/file.c copy_file creates the destination GENERIC_WRITE
// with the source's attributes; a file's attributes go with it on a rename)
/// Read-only marks follow the file through every path: msvcrt's remove refuses a read-only file
/// and its rename moves the mark (a new file at the old name is writable); CopyFile copies the
/// attribute and refuses a read-only destination (ERROR_ACCESS_DENIED); a directory's move
/// carries its files' marks; a file deleted behind kernel32's back leaves no mark on a new file
/// of that name.
#[test]
fn read_only_marks_follow_their_files() {
    in_own_process(
        concat!(module_path!(), "::read_only_marks_follow_their_files"),
        || {
            let mut ctx = context();
            ctx.memory = runtime::Memory::leak_new(0x40_0000);
            init_state(0x40_0000, 0..0);
            // (msvcrt's errno lives in a block of the process heap.)
            lock().process_heap = crate::heap::Heap::new(0x30_0000, 0x4_0000);
            let dir = own_dir("romarks");
            let w = 0x4000_0000u32;
            let ro = |ctx: &mut runtime::Context, name: u32| {
                GetFileAttributesA(ctx, Ptr::new(name)) & 1 != 0
            };
            let make = |ctx: &mut runtime::Context, name: u32, attrs: u32| {
                let (h, e) = create_a(ctx, name, w, CreationDisposition::CREATE_NEW, attrs);
                assert!(!h.is_invalid(), "error {e}");
                assert!(CloseHandle(ctx, h));
            };
            let (a, b, c, d) = (0x2000u32, 0x2100u32, 0x2200u32, 0x2300u32);
            put_a(&mut ctx, a, b"a.tmp\0");
            put_a(&mut ctx, b, b"b.tmp\0");
            put_a(&mut ctx, c, b"c.tmp\0");
            put_a(&mut ctx, d, b"d.tmp\0");
            make(&mut ctx, a, 1);
            // msvcrt: remove refuses it, rename moves its mark.
            assert_eq!(crate::msvcrt::remove(&mut ctx, a), -1);
            assert!(dir.join("a.tmp").exists());
            assert_eq!(crate::msvcrt::rename(&mut ctx, a, b), 0);
            assert!(ro(&mut ctx, b));
            make(&mut ctx, a, 0x80);
            assert!(!ro(&mut ctx, a));
            let (h, _) = create_a(&mut ctx, a, w, CreationDisposition::OPEN_EXISTING, 0x80);
            assert!(!h.is_invalid());
            assert!(CloseHandle(&mut ctx, h));
            // CopyFile: the copy is read-only; a read-only destination refuses the copy.
            assert!(CopyFileA(&mut ctx, Ptr::new(b), Ptr::new(c), false));
            assert!(ro(&mut ctx, c));
            set_last_error(0xdeadbeef);
            assert!(!CopyFileA(&mut ctx, Ptr::new(a), Ptr::new(c), false));
            assert_eq!(last_error(), 5);
            // A file deleted outside kernel32: its name's new file is writable.
            std::fs::remove_file(dir.join("c.tmp")).unwrap();
            make(&mut ctx, c, 0x80);
            assert!(!ro(&mut ctx, c));
            // A directory's move carries its files' marks.
            put_a(&mut ctx, 0x2400, b"sub\0");
            put_a(&mut ctx, 0x2500, b"sub\\in.tmp\0");
            put_a(&mut ctx, 0x2600, b"moved\0");
            put_a(&mut ctx, 0x2700, b"moved\\in.tmp\0");
            assert!(CreateDirectoryA(&mut ctx, Ptr::new(0x2400), 0));
            make(&mut ctx, 0x2500, 1);
            assert!(MoveFileA(&mut ctx, Ptr::new(0x2400), Ptr::new(0x2600)));
            assert!(ro(&mut ctx, 0x2700));
            for n in [b, 0x2700] {
                assert!(SetFileAttributesA(&mut ctx, Ptr::new(n), 0x80));
            }
            let _ = d;
        },
    );
}

// provenance: clean (expected behaviour: Microsoft's GetConsoleScreenBufferInfo docs, the handle
// must be a console screen buffer; a file installed as standard output isn't one)
/// After SetStdHandle(STD_OUTPUT_HANDLE, a file), the standard output handle isn't the console's:
/// GetConsoleScreenBufferInfo on it fails with ERROR_INVALID_HANDLE, while CONOUT$ still works.
#[test]
fn redirected_standard_output_isnt_the_console() {
    in_own_process(
        concat!(
            module_path!(),
            "::redirected_standard_output_isnt_the_console"
        ),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let _dir = own_dir("redir");
            assert!(AllocConsole(&mut ctx));
            put_a(&mut ctx, 0x2000, b"out.txt\0");
            let (f, _) = create_a(
                &mut ctx,
                0x2000,
                0x4000_0000,
                CreationDisposition::CREATE_ALWAYS,
                0x80,
            );
            assert!(!f.is_invalid());
            assert!(SetStdHandle(&mut ctx, 0xffff_fff5, f.to_raw()));
            let out = GetStdHandle(&mut ctx, 0xffff_fff5);
            assert_eq!(out, f.to_raw());
            set_last_error(0xdeadbeef);
            assert!(!GetConsoleScreenBufferInfo(&mut ctx, out, 0x3000));
            assert_eq!(last_error(), 6);
            put_a(&mut ctx, 0x2100, b"CONOUT$\0");
            let (con, _) = create_a(
                &mut ctx,
                0x2100,
                0xc000_0000,
                CreationDisposition::OPEN_EXISTING,
                0,
            );
            assert!(GetConsoleScreenBufferInfo(&mut ctx, con.to_raw(), 0x3000));
            assert!(CloseHandle(&mut ctx, f));
        },
    );
}
