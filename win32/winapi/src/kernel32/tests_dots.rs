//! Trailing dots and spaces in path components (issue 1484): Windows drops every trailing '.'
//! and ' ' from a path's last component and one trailing '.' from a component a separator
//! follows, before the name reaches the file system. "\\?\" names are taken literally.

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const ERROR_PATH_NOT_FOUND: u32 = 3;
const ERROR_ALREADY_EXISTS: u32 = 183;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, &b) in s.as_bytes().iter().chain(&[0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

fn mkdir(ctx: &mut runtime::Context, name: &str) -> bool {
    put_a(ctx, 0x2000, name);
    CreateDirectoryA(ctx, Ptr::new(0x2000), 0)
}

fn rmdir(ctx: &mut runtime::Context, name: &str) -> bool {
    put_a(ctx, 0x2000, name);
    RemoveDirectoryA(ctx, Ptr::new(0x2000))
}

/// The host entries of `dir`, sorted.
fn entries(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

// provenance: wine-data (expected values: Wine 12 dlls/kernel32/tests/directory.c 252-345, the NT
// answers)
/// directory.c's trailing dot and space checks, run twice in one directory: the first run
/// leaves nothing behind, so the second passes too (issue 1484: the host kept
/// "Please Remove Me." and the next run's CreateDirectoryA failed with ERROR_ALREADY_EXISTS).
#[test]
fn trailing_dots_and_spaces_follow_windows() {
    in_own_process(
        concat!(module_path!(), "::trailing_dots_and_spaces_follow_windows"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = super::test_tmpdir::fresh_dir("winapi-k32dots");
            for _run in 0..2 {
                // 252-272: one trailing dot is dropped, also before a separator.
                assert!(mkdir(&mut ctx, "Please Remove Me."));
                assert_eq!(entries(&dir), ["Please Remove Me"]);
                assert!(mkdir(&mut ctx, "Please Remove Me./Please Remove Me"));
                assert!(rmdir(&mut ctx, "Please Remove Me./Please Remove Me"));
                assert!(rmdir(&mut ctx, "Please Remove Me"));
                // 274-299: two trailing dots: both go at the end, one before a separator.
                assert!(mkdir(&mut ctx, "Please Remove Me.."));
                assert_eq!(entries(&dir), ["Please Remove Me"]);
                assert!(!mkdir(&mut ctx, "Please Remove Me../Please Remove Me"));
                assert_eq!(last_error(), ERROR_PATH_NOT_FOUND);
                assert!(rmdir(&mut ctx, "Please Remove Me"));
                // 301-345: trailing spaces go at the end, never before a separator.
                for name in ["Please Remove Me ", "Please Remove Me  "] {
                    assert!(mkdir(&mut ctx, name));
                    assert_eq!(entries(&dir), ["Please Remove Me"]);
                    assert!(!mkdir(&mut ctx, &format!("{name}/Please Remove Me")));
                    assert_eq!(last_error(), ERROR_PATH_NOT_FOUND);
                    assert!(rmdir(&mut ctx, "Please Remove Me"));
                }
                assert!(entries(&dir).is_empty());
            }
            // A name that is only dots and spaces past the last separator names its directory.
            assert!(mkdir(&mut ctx, "sub"));
            assert!(!mkdir(&mut ctx, "sub\\ "));
            assert_eq!(last_error(), ERROR_ALREADY_EXISTS);
            assert!(rmdir(&mut ctx, "sub. "));
            assert!(entries(&dir).is_empty());
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

// provenance: clean (Windows path rules: GetFullPathName drops the same dots and spaces)
/// GetFullPathName's text drops them too; a "\\?\" name keeps its literal component.
#[test]
fn full_path_and_device_names() {
    in_own_process(
        concat!(module_path!(), "::full_path_and_device_names"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let dir = super::test_tmpdir::fresh_dir("winapi-k32dots-full");
            let base = super::extra::full_path("x");
            let base = base.strip_suffix("x").unwrap();
            assert_eq!(super::extra::full_path("a. ."), format!("{base}a"));
            assert_eq!(super::extra::full_path("a.\\b. "), format!("{base}a\\b"));
            assert_eq!(super::extra::full_path("a..\\b"), format!("{base}a.\\b"));
            assert_eq!(super::extra::full_path("a \\b"), format!("{base}a \\b"));
            assert!(mkdir(&mut ctx, &format!("\\\\?\\{base}lit.")));
            assert_eq!(entries(&dir), ["lit."]);
            assert!(rmdir(&mut ctx, &format!("\\\\?\\{base}lit.")));
            assert!(entries(&dir).is_empty());
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
