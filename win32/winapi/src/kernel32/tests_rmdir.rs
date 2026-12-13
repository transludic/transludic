//! RemoveDirectoryA/W as Wine's kernel32 tests check them (dlls/kernel32/tests/directory.c
//! test_RemoveDirectoryA 449-484, test_RemoveDirectoryW 487-532): the current directory can't
//! be removed (ERROR_SHARING_VIOLATION) until it is left; a name with '?' or '*' is
//! ERROR_INVALID_NAME. Expected values are those tests' (Windows' behaviour). A topic module
//! of its own.
// provenance: wine-data dlls/kernel32/tests/directory.c (test expectations)

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const ERROR_SHARING_VIOLATION: u32 = 32;
const ERROR_INVALID_NAME: u32 = 123;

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

/// A fresh directory of this process's (the C: drive), made the current one.
fn own_drive(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("winapi-k32rmdir-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("TEMP")).unwrap();
    std::env::set_current_dir(&dir).unwrap();
    init_state(0x40_0000, 0..0);
    dir
}

#[test]
fn remove_directory_a_cwd_and_wildcards() {
    in_own_process(
        concat!(module_path!(), "::remove_directory_a_cwd_and_wildcards"),
        || {
            let dir = own_drive("a");
            let mut ctx = context();
            let tmp = put_a(&mut ctx, 0x2000, "C:\\TEMP\\Please Remove Me");
            assert!(CreateDirectoryA(&mut ctx, Ptr::new(tmp), 0));
            let root = put_a(&mut ctx, 0x2100, "C:\\");
            assert!(SetCurrentDirectoryA(&mut ctx, Ptr::new(tmp)));
            set_last_error(0xdead_beef);
            assert!(!RemoveDirectoryA(&mut ctx, Ptr::new(tmp)));
            assert_eq!(last_error(), ERROR_SHARING_VIOLATION);
            assert!(dir.join("TEMP").join("Please Remove Me").is_dir());
            assert!(SetCurrentDirectoryA(&mut ctx, Ptr::new(root)));
            assert!(RemoveDirectoryA(&mut ctx, Ptr::new(tmp)));
            for wild in ["C:\\TEMP\\Please Remove Me?", "C:\\TEMP\\Please Remove Me*"] {
                let p = put_a(&mut ctx, 0x2200, wild);
                set_last_error(0xdead_beef);
                assert!(!RemoveDirectoryA(&mut ctx, Ptr::new(p)));
                assert_eq!(last_error(), ERROR_INVALID_NAME, "{wild}");
            }
        },
    );
}

#[test]
fn remove_directory_w_cwd_and_wildcards() {
    in_own_process(
        concat!(module_path!(), "::remove_directory_w_cwd_and_wildcards"),
        || {
            let dir = own_drive("w");
            let mut ctx = context();
            let tmp = put_w(&mut ctx, 0x2000, "C:\\TEMP\\Please Remove Me");
            assert!(CreateDirectoryW(&mut ctx, Ptr::new(tmp), 0));
            let root = put_w(&mut ctx, 0x2100, "C:\\");
            assert!(SetCurrentDirectoryW(&mut ctx, Ptr::new(tmp)));
            set_last_error(0xdead_beef);
            assert!(!RemoveDirectoryW(&mut ctx, Ptr::new(tmp)));
            assert_eq!(last_error(), ERROR_SHARING_VIOLATION);
            assert!(dir.join("TEMP").join("Please Remove Me").is_dir());
            assert!(SetCurrentDirectoryW(&mut ctx, Ptr::new(root)));
            assert!(RemoveDirectoryW(&mut ctx, Ptr::new(tmp)));
            // path.c test_GetLongPathNameW 1335: a \\?\ path is no wildcard.
            let pre = put_w(&mut ctx, 0x2300, "\\\\?\\C:\\TEMP\\Prefixed");
            assert!(CreateDirectoryW(&mut ctx, Ptr::new(pre), 0));
            assert!(RemoveDirectoryW(&mut ctx, Ptr::new(pre)));
            assert!(!dir.join("TEMP").join("Prefixed").exists());
            for wild in ["C:\\TEMP\\Please Remove Me?", "C:\\TEMP\\Please Remove Me*"] {
                let p = put_w(&mut ctx, 0x2200, wild);
                set_last_error(0xdead_beef);
                assert!(!RemoveDirectoryW(&mut ctx, Ptr::new(p)));
                assert_eq!(last_error(), ERROR_INVALID_NAME, "{wild}");
            }
        },
    );
}
