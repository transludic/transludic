//! tlj-first worklist (k32tlj3): the error codes of SetCurrentDirectory, CreateDirectory and
//! GetVolumeInformation's root check, as Wine's kernel32 tests (directory.c, volume.c) expect
//! them. Expected values are those tests' (Wine's dlls/kernel32/tests/directory.c and
//! volume.c). A topic module of its own, so new tests don't append to the shared test files.
// provenance: wine-data dlls/kernel32/tests/directory.c, dlls/kernel32/tests/volume.c (test expectations)

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_PATH_NOT_FOUND: u32 = 3;
const ERROR_INVALID_NAME: u32 = 123;
const ERROR_DIR_NOT_ROOT: u32 = 144;
const ERROR_ALREADY_EXISTS: u32 = 183;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) -> Ptr<u8> {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
    Ptr::new(addr)
}

fn put_w(ctx: &mut runtime::Context, addr: u32, s: &str) -> Ptr<u16> {
    for (i, u) in s.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(addr + 2 * i as u32, u);
    }
    Ptr::new(addr)
}

/// A fresh directory of this process's (the C: drive), made the current one, with the Windows
/// directory Windows always has.
fn own_drive(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("winapi-k32tlj3-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("WINDOWS")).unwrap();
    std::env::set_current_dir(&dir).unwrap();
    init_state(0x40_0000, 0..0);
    dir
}

/// Wine directory.c test_SetCurrentDirectoryA: a missing directory is ERROR_FILE_NOT_FOUND,
/// one under a missing directory ERROR_PATH_NOT_FOUND (both A and W).
#[test]
fn set_current_directory_errors_as_wine() {
    in_own_process(
        concat!(module_path!(), "::set_current_directory_errors_as_wine"),
        || {
            own_drive("chdir");
            let mut ctx = context();
            set_last_error(0);
            let p = put_a(&mut ctx, 0x2000, "\\some_dummy_dir");
            assert!(!SetCurrentDirectoryA(&mut ctx, p));
            assert_eq!(last_error(), ERROR_FILE_NOT_FOUND);
            let p = put_a(&mut ctx, 0x2000, "\\some_dummy\\subdir");
            assert!(!SetCurrentDirectoryA(&mut ctx, p));
            assert_eq!(last_error(), ERROR_PATH_NOT_FOUND);
            set_last_error(0);
            let p = put_w(&mut ctx, 0x2000, "\\some_dummy_dir");
            assert!(!SetCurrentDirectoryW(&mut ctx, p));
            assert_eq!(last_error(), ERROR_FILE_NOT_FOUND);
            let p = put_w(&mut ctx, 0x2000, "\\some_dummy\\subdir");
            assert!(!SetCurrentDirectoryW(&mut ctx, p));
            assert_eq!(last_error(), ERROR_PATH_NOT_FOUND);
            let p = put_a(&mut ctx, 0x2000, "C:\\WINDOWS");
            assert!(SetCurrentDirectoryA(&mut ctx, p));
        },
    );
}

/// Wine directory.c test_CreateDirectoryA/W: NULL and "" are ERROR_PATH_NOT_FOUND; "." and an
/// existing directory ERROR_ALREADY_EXISTS; a name with '?' or '*' ERROR_INVALID_NAME (nothing
/// made); a directory under a missing one ERROR_PATH_NOT_FOUND.
#[test]
fn create_directory_errors_as_wine() {
    in_own_process(
        concat!(module_path!(), "::create_directory_errors_as_wine"),
        || {
            let dir = own_drive("mkdir");
            let mut ctx = context();
            set_last_error(0xdead_beef);
            assert!(!CreateDirectoryA(&mut ctx, Ptr::new(0), 0));
            assert_eq!(last_error(), ERROR_PATH_NOT_FOUND, "NULL");
            set_last_error(0xdead_beef);
            let p = put_a(&mut ctx, 0x2000, "");
            assert!(!CreateDirectoryA(&mut ctx, p, 0));
            assert_eq!(last_error(), ERROR_PATH_NOT_FOUND, "\"\"");
            let p = put_a(&mut ctx, 0x2000, ".");
            assert!(!CreateDirectoryA(&mut ctx, p, 0));
            assert_eq!(last_error(), ERROR_ALREADY_EXISTS, ".");
            let p = put_a(&mut ctx, 0x2000, "C:\\Please Remove Me");
            assert!(CreateDirectoryA(&mut ctx, p, 0));
            let p = put_a(&mut ctx, 0x2000, "C:\\Please Remove Me");
            assert!(!CreateDirectoryA(&mut ctx, p, 0));
            assert_eq!(last_error(), ERROR_ALREADY_EXISTS);
            for name in ["C:\\Please Remove Me?", "C:\\Please Remove Me*"] {
                set_last_error(0xdead_beef);
                let p = put_a(&mut ctx, 0x2000, name);
                assert!(!CreateDirectoryA(&mut ctx, p, 0), "{name}");
                assert_eq!(last_error(), ERROR_INVALID_NAME, "{name}");
                let w = put_w(&mut ctx, 0x2000, name);
                assert!(!CreateDirectoryW(&mut ctx, w, 0), "{name}");
                assert_eq!(last_error(), ERROR_INVALID_NAME, "{name}");
            }
            assert!(!dir.join("Please Remove Me?").exists());
            assert!(!dir.join("Please Remove Me*").exists());
            let p = put_a(&mut ctx, 0x2000, "C:\\Missing Dir/Please Remove Me");
            assert!(!CreateDirectoryA(&mut ctx, p, 0));
            assert_eq!(last_error(), ERROR_PATH_NOT_FOUND);
            set_last_error(0xdead_beef);
            assert!(!CreateDirectoryW(&mut ctx, Ptr::new(0), 0));
            assert_eq!(last_error(), ERROR_PATH_NOT_FOUND, "NULL (W)");
            let w = put_w(&mut ctx, 0x2000, "C:\\Missing Dir\\x");
            assert!(!CreateDirectoryW(&mut ctx, w, 0));
            assert_eq!(last_error(), ERROR_PATH_NOT_FOUND);
        },
    );
}

/// Wine volume.c test_GetVolumeInformationA: a drive root (also as \\?\ and \\.\, and NULL) is
/// fine; a directory with a trailing '\' is ERROR_DIR_NOT_ROOT, without it ERROR_INVALID_NAME;
/// a bare "C:" names the drive's current directory: fine at its root, ERROR_INVALID_NAME in a
/// subdirectory.
#[test]
fn volume_information_root_check_as_wine() {
    in_own_process(
        concat!(module_path!(), "::volume_information_root_check_as_wine"),
        || {
            own_drive("vol");
            let mut ctx = context();
            let fs = 0x3000u32;
            let vol = |ctx: &mut runtime::Context, root: Option<&str>| {
                let r = root.map_or(0, |s| put_a(ctx, 0x2000, s).addr);
                set_last_error(0xdead_beef);
                GetVolumeInformationA(ctx, r, 0, 0, 0, 0, 0, fs, 32)
            };
            for root in [None, Some("C:\\"), Some("\\\\?\\C:\\"), Some("\\\\.\\C:\\")] {
                assert!(vol(&mut ctx, root), "{root:?}");
            }
            assert_eq!(ctx.memory.read_str(fs), "NTFS");
            assert!(!vol(&mut ctx, Some("C:\\WINDOWS\\")));
            assert_eq!(last_error(), ERROR_DIR_NOT_ROOT);
            assert!(!vol(&mut ctx, Some("C:\\WINDOWS")));
            assert_eq!(last_error(), ERROR_INVALID_NAME);
            let p = put_a(&mut ctx, 0x2400, "C:\\");
            assert!(SetCurrentDirectoryA(&mut ctx, p));
            assert!(vol(&mut ctx, Some("C:")), "C: at the root");
            let p = put_a(&mut ctx, 0x2400, "C:\\WINDOWS");
            assert!(SetCurrentDirectoryA(&mut ctx, p));
            assert!(!vol(&mut ctx, Some("C:")), "C: in a subdirectory");
            assert_eq!(last_error(), ERROR_INVALID_NAME);
            // NULL is the current drive's root ("\"), wherever on it the current directory is.
            assert!(vol(&mut ctx, None));
        },
    );
}
