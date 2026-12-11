//! THESEUS_OVERLAY whiteouts, the review of k32wo-fixes a6a0f567 (traces/review-verdicts/
//! k32wo-fixes in deusex-web), bugs 1-3: deletes and renames decide by where the guest path
//! resolved, never by where a host path lies; renames never move the shared overlay's copy; the
//! list is saved whole. A topic module of its own.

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

/// A C: root with `ov/` as THESEUS_OVERLAY: `real` files in the real tree, `over` in the
/// overlay (each under Save\), made the current directory before kernel32 looks at it.
fn tree(tag: &str, real: &[(&str, &[u8])], over: &[(&str, &[u8])]) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("winapi-whiteout2-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("Save")).unwrap();
    std::fs::create_dir_all(root.join("ov").join("Save")).unwrap();
    for (n, b) in real {
        std::fs::write(root.join("Save").join(n), b).unwrap();
    }
    for (n, b) in over {
        std::fs::write(root.join("ov").join("Save").join(n), b).unwrap();
    }
    std::env::set_current_dir(&root).unwrap();
    // SAFETY: this child process runs only this test, on one thread, before the first read.
    unsafe { std::env::set_var("THESEUS_OVERLAY", "ov") };
    root
}

/// The bytes guest file `name` reads as (None: it doesn't open).
fn guest_bytes(name: &str) -> Option<Vec<u8>> {
    std::fs::read(resolve_path(name)).ok()
}

fn listed(pattern: &str) -> Vec<String> {
    super::file::find_entries(pattern)
        .into_iter()
        .map(|e| e.name)
        .collect()
}

// provenance: clean (expected behaviour: DeleteFile deletes the file the program named)
/// Bug 1: a guest path naming a file inside the overlay's directory (C:\ov\Save\x) deletes that
/// file, never the real tree's C:\Save\x, which it would shadow.
#[test]
fn deleting_through_the_overlay_directory_keeps_the_real_file() {
    in_own_process(
        concat!(
            module_path!(),
            "::deleting_through_the_overlay_directory_keeps_the_real_file"
        ),
        || {
            let root = tree("direct", &[("x.sav", b"real")], &[("x.sav", b"overlay")]);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_a(&mut ctx, 0x2000, b"C:\\ov\\Save\\x.sav\0");
            assert!(DeleteFileA(&mut ctx, Ptr::new(0x2000)));
            assert_eq!(std::fs::read(root.join("Save/x.sav")).unwrap(), b"real");
            assert!(!root.join("ov/Save/x.sav").exists());
            assert!(!root.join(".theseus-whiteouts").exists());
        },
    );
}

// provenance: clean (expected behaviour: MoveFile renames: the old name is gone, the new one
// has its contents)
/// Bug 2: MoveFileW of a file only the overlay has: the new name reads its contents from the
/// real tree, the old name is gone (opens and listings), the overlay's copy is untouched.
#[test]
fn renaming_an_overlay_file_copies_and_whites_out() {
    in_own_process(
        concat!(
            module_path!(),
            "::renaming_an_overlay_file_copies_and_whites_out"
        ),
        || {
            let root = tree("mvsrc", &[], &[("a.sav", b"overlay")]);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_w(&mut ctx, 0x2000, "Save\\a.sav");
            put_w(&mut ctx, 0x2100, "Save\\b.sav");
            assert!(MoveFileW(&mut ctx, Ptr::new(0x2000), Ptr::new(0x2100)));
            assert_eq!(std::fs::read(root.join("Save/b.sav")).unwrap(), b"overlay");
            assert_eq!(guest_bytes("Save\\b.sav").unwrap(), b"overlay");
            assert_eq!(guest_bytes("Save\\a.sav"), None);
            assert!(!listed("Save\\*").contains(&"a.sav".to_string()));
            assert_eq!(
                std::fs::read(root.join("ov/Save/a.sav")).unwrap(),
                b"overlay"
            );
        },
    );
}

// provenance: clean (expected behaviour: MoveFileEx(MOVEFILE_REPLACE_EXISTING) replaces the
// target; MoveFile without it fails with ERROR_ALREADY_EXISTS)
/// Bug 2: a target only the overlay has: without MOVEFILE_REPLACE_EXISTING, ERROR_ALREADY_EXISTS;
/// with it, the target reads the source's contents, from the real tree, the overlay untouched.
#[test]
fn renaming_onto_an_overlay_file_replaces_it_in_the_real_tree() {
    in_own_process(
        concat!(
            module_path!(),
            "::renaming_onto_an_overlay_file_replaces_it_in_the_real_tree"
        ),
        || {
            let root = tree("mvdst", &[("new.sav", b"mine")], &[("old.sav", b"overlay")]);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_w(&mut ctx, 0x2000, "Save\\new.sav");
            put_w(&mut ctx, 0x2100, "Save\\old.sav");
            set_last_error(0xdeadbeef);
            assert!(!MoveFileExW(
                &mut ctx,
                Ptr::new(0x2000),
                Ptr::new(0x2100),
                0
            ));
            assert_eq!(last_error(), 183);
            assert!(MoveFileExW(&mut ctx, Ptr::new(0x2000), Ptr::new(0x2100), 1));
            assert_eq!(guest_bytes("Save\\old.sav").unwrap(), b"mine");
            assert_eq!(std::fs::read(root.join("Save/old.sav")).unwrap(), b"mine");
            assert_eq!(guest_bytes("Save\\new.sav"), None);
            assert_eq!(
                std::fs::read(root.join("ov/Save/old.sav")).unwrap(),
                b"overlay"
            );
            // The new file survives a restart (the overlay's copy stays masked).
            super::whiteout::reload();
            assert_eq!(guest_bytes("Save\\old.sav").unwrap(), b"mine");
        },
    );
}

// provenance: clean (expected behaviour: Wine 12 dlls/msvcrt/file.c _wrename renames through
// MoveFileExW)
/// Bug 2: msvcrt's rename of an overlay file behaves as MoveFile: copied, the source whited out,
/// the overlay untouched.
#[test]
fn crt_rename_of_an_overlay_file() {
    in_own_process(
        concat!(module_path!(), "::crt_rename_of_an_overlay_file"),
        || {
            let root = tree("crtmv", &[], &[("a.sav", b"overlay")]);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_a(&mut ctx, 0x2000, b"Save\\a.sav\0");
            put_a(&mut ctx, 0x2100, b"Save\\c.sav\0");
            assert_eq!(crate::msvcrt::rename(&mut ctx, 0x2000, 0x2100), 0);
            assert_eq!(guest_bytes("Save\\c.sav").unwrap(), b"overlay");
            assert_eq!(guest_bytes("Save\\a.sav"), None);
            assert_eq!(
                std::fs::read(root.join("ov/Save/a.sav")).unwrap(),
                b"overlay"
            );
        },
    );
}

// provenance: clean (expected behaviour: a deletion survives a restart, as on a real disk)
/// Bug 3: the saved list is whole and normalised: a hand-edited line ("Save\X.SAV") is read as
/// the same key, no temporary file is left, and a second deletion keeps the first.
#[test]
fn the_whiteout_list_is_saved_whole() {
    in_own_process(
        concat!(module_path!(), "::the_whiteout_list_is_saved_whole"),
        || {
            let root = tree("persist", &[], &[("x.sav", b"o"), ("y.sav", b"o")]);
            std::fs::write(root.join(".theseus-whiteouts"), b"Save\\X.SAV\r\n").unwrap();
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            assert_eq!(guest_bytes("Save\\x.sav"), None);
            put_a(&mut ctx, 0x2000, b"Save\\y.sav\0");
            assert!(DeleteFileA(&mut ctx, Ptr::new(0x2000)));
            assert_eq!(
                std::fs::read_to_string(root.join(".theseus-whiteouts")).unwrap(),
                "save/x.sav\nsave/y.sav\n"
            );
            assert!(!root.join(".theseus-whiteouts.tmp").exists());
            assert!(!listed("*").iter().any(|n| n.starts_with(".theseus")));
        },
    );
}

// provenance: clean (expected values: Wine 12 server/fd.c 2893-2897, a rename onto the same file
// succeeds and changes nothing; 2906, replacing a directory is STATUS_ACCESS_DENIED)
/// Review 2, bug 1 and nit: renaming an overlay file onto itself (case only, with and without
/// MOVEFILE_REPLACE_EXISTING) is TRUE and keeps it; replacing a directory is ERROR_ACCESS_DENIED.
#[test]
fn renaming_an_overlay_file_onto_itself_keeps_it() {
    in_own_process(
        concat!(
            module_path!(),
            "::renaming_an_overlay_file_onto_itself_keeps_it"
        ),
        || {
            let root = tree("self", &[], &[("a.sav", b"overlay")]);
            std::fs::create_dir_all(root.join("Save/Dir")).unwrap();
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_w(&mut ctx, 0x2000, "Save\\a.sav");
            put_w(&mut ctx, 0x2100, "Save\\A.SAV");
            for flags in [0, 1] {
                assert!(MoveFileExW(
                    &mut ctx,
                    Ptr::new(0x2000),
                    Ptr::new(0x2100),
                    flags
                ));
                assert_eq!(guest_bytes("Save\\a.sav").unwrap(), b"overlay");
            }
            // A missing source onto itself: ERROR_FILE_NOT_FOUND.
            put_w(&mut ctx, 0x2200, "Save\\none.sav");
            put_w(&mut ctx, 0x2300, "Save\\NONE.SAV");
            set_last_error(0xdeadbeef);
            assert!(!MoveFileExW(
                &mut ctx,
                Ptr::new(0x2200),
                Ptr::new(0x2300),
                1
            ));
            assert_eq!(last_error(), 2);
            put_w(&mut ctx, 0x2100, "Save\\Dir");
            set_last_error(0xdeadbeef);
            assert!(!MoveFileExW(
                &mut ctx,
                Ptr::new(0x2000),
                Ptr::new(0x2100),
                1
            ));
            assert_eq!(last_error(), 5);
        },
    );
}

// provenance: clean (expected behaviour: a renamed file is as writable as any other)
/// Review 2, bug 2: an overlay file whose host mode is read-only, renamed: the real copy opens
/// for writing.
#[test]
fn a_renamed_overlay_file_is_writable() {
    in_own_process(
        concat!(module_path!(), "::a_renamed_overlay_file_is_writable"),
        || {
            let root = tree("ro", &[], &[("a.sav", b"overlay")]);
            use std::os::unix::fs::PermissionsExt;
            let ov = root.join("ov/Save/a.sav");
            std::fs::set_permissions(&ov, std::fs::Permissions::from_mode(0o444)).unwrap();
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_w(&mut ctx, 0x2000, "Save\\a.sav");
            put_w(&mut ctx, 0x2100, "Save\\b.sav");
            assert!(MoveFileW(&mut ctx, Ptr::new(0x2000), Ptr::new(0x2100)));
            assert!(
                std::fs::OpenOptions::new()
                    .write(true)
                    .open(root.join("Save/b.sav"))
                    .is_ok()
            );
        },
    );
}

// provenance: clean (expected behaviour: a list that can't be read is never overwritten)
/// Review 2, bug 5 and nit: a whiteout list that exists but can't be read (here a directory)
/// is reported at load and never replaced by a later deletion. (The web host's NotFound for an
/// existing file isn't reachable from a native test.)
#[test]
fn an_unreadable_list_is_kept() {
    in_own_process(
        concat!(module_path!(), "::an_unreadable_list_is_kept"),
        || {
            let root = tree("unread", &[], &[("a.sav", b"overlay")]);
            std::fs::create_dir_all(root.join(".theseus-whiteouts")).unwrap();
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_a(&mut ctx, 0x2000, b"Save\\a.sav\0");
            assert!(DeleteFileA(&mut ctx, Ptr::new(0x2000)));
            assert!(root.join(".theseus-whiteouts").is_dir());
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(_, _, what, n)| what.contains("list couldn't be read") && *n > 0)
            );
        },
    );
}

fn move_ex(ctx: &mut runtime::Context, from: &str, to: &str, flags: u32) -> bool {
    put_w(ctx, 0x2000, from);
    put_w(ctx, 0x2400, to);
    set_last_error(0xdeadbeef);
    MoveFileExW(ctx, Ptr::new(0x2000), Ptr::new(0x2400), flags)
}

// provenance: clean (expected behaviour: Wine kernelbase/file.c MoveFileWithProgressW opens the
// source before it looks at the target: a missing source is ERROR_FILE_NOT_FOUND, the target
// untouched)
/// Review 4 of k32wo, bug 1: MoveFileEx from a missing or whited-out source, with or without
/// MOVEFILE_REPLACE_EXISTING, is ERROR_FILE_NOT_FOUND and leaves the target as it was.
#[test]
fn a_missing_source_never_removes_the_target() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_missing_source_never_removes_the_target"
        ),
        || {
            let root = tree("nosrc", &[("t.sav", b"keep")], &[("w.sav", b"overlay")]);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            for flags in [1, 0] {
                assert!(!move_ex(&mut ctx, "Save\\none.sav", "Save\\t.sav", flags));
                assert_eq!(last_error(), 2, "flags {flags}");
                assert_eq!(std::fs::read(root.join("Save/t.sav")).unwrap(), b"keep");
            }
            put_a(&mut ctx, 0x2800, b"Save\\w.sav\0");
            assert!(DeleteFileA(&mut ctx, Ptr::new(0x2800)));
            for flags in [1, 0] {
                assert!(!move_ex(&mut ctx, "Save\\w.sav", "Save\\t.sav", flags));
                assert_eq!(last_error(), 2, "flags {flags}");
                assert_eq!(std::fs::read(root.join("Save/t.sav")).unwrap(), b"keep");
            }
        },
    );
}

// provenance: clean (expected behaviour: MoveFileEx refuses to replace a directory or a
// read-only file, ERROR_ACCESS_DENIED, as delete_file checks the real target too)
/// Review 4 of k32wo, bug 2: a real target hidden behind the overlay's copy of the same name
/// is checked too: a real directory, or a read-only real file, isn't replaced (5).
#[test]
fn the_real_target_is_guarded_too() {
    in_own_process(
        concat!(module_path!(), "::the_real_target_is_guarded_too"),
        || {
            let root = tree(
                "guard",
                &[("src.sav", b"src"), ("ro.sav", b"real")],
                &[("ro.sav", b"overlay"), ("d", b"overlay")],
            );
            std::fs::create_dir_all(root.join("Save/d")).unwrap();
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            super::wide::set_read_only(&root.join("Save/ro.sav"), true);
            assert!(!move_ex(&mut ctx, "Save\\src.sav", "Save\\ro.sav", 1));
            assert_eq!(last_error(), 5);
            assert_eq!(std::fs::read(root.join("Save/ro.sav")).unwrap(), b"real");
            assert!(!move_ex(&mut ctx, "Save\\src.sav", "Save\\d", 1));
            assert_eq!(last_error(), 5);
            assert!(root.join("Save/d").is_dir());
            assert_eq!(std::fs::read(root.join("Save/src.sav")).unwrap(), b"src");
        },
    );
}

// provenance: clean (expected behaviour: two distinct files are never one; Wine server/fd.c
// 2893-2897 treats only the same inode as a rename onto itself)
/// Review 4 of k32wo, bug 3: on a case-sensitive host, two real files differing only in case
/// are two files: renaming one onto the other without replace is ERROR_ALREADY_EXISTS, not a
/// no-op success.
#[test]
fn two_real_files_differing_in_case_are_not_one() {
    in_own_process(
        concat!(
            module_path!(),
            "::two_real_files_differing_in_case_are_not_one"
        ),
        || {
            let root = tree("case2", &[("Case.sav", b"A"), ("case.sav", b"b")], &[]);
            if std::fs::read(root.join("Save/Case.sav")).unwrap() != b"A" {
                return; // a case-insensitive host: one file
            }
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            assert!(!move_ex(&mut ctx, "Save\\Case.sav", "Save\\case.sav", 0));
            assert_eq!(last_error(), 183);
            assert_eq!(std::fs::read(root.join("Save/case.sav")).unwrap(), b"b");
        },
    );
}

// provenance: clean (expected behaviour: Wine server/fd.c 2893-2897 compares the inode: two
// spellings of one file on a case-insensitive host are one file)
/// Review 5 of k32wo: same_entry calls two spellings one file when their directory lists a
/// single entry for them (a case-insensitive host, where both spellings "exist"), and two files
/// when it lists both.
#[test]
fn spellings_of_one_entry_are_one_file() {
    let dir = std::env::temp_dir().join(format!("winapi-whiteout2-same-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("Sub")).unwrap();
    std::fs::write(dir.join("Sub/Game.sav"), b"g").unwrap();
    assert!(super::wide::same_entry(
        &dir.join("Sub/Game.sav"),
        &dir.join("Sub/GAME.SAV")
    ));
    if std::fs::read(dir.join("Sub/GAME.SAV")).is_err() {
        // A case-sensitive host: a second spelling can be a second file.
        std::fs::write(dir.join("Sub/GAME.SAV"), b"G").unwrap();
        assert!(!super::wide::same_entry(
            &dir.join("Sub/Game.sav"),
            &dir.join("Sub/GAME.SAV")
        ));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// provenance: clean (expected values: Wine ntdll/unix/file.c lookup_unix_name, a missing
// directory component is STATUS_OBJECT_PATH_NOT_FOUND, ERROR_PATH_NOT_FOUND; ntdll tests file.c
// create_file_test)
/// Review 5 of k32wo, nit: MoveFileEx from a name whose directory is missing is
/// ERROR_PATH_NOT_FOUND (3); from a missing file in an existing directory, 2.
#[test]
fn a_missing_source_directory_is_path_not_found() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_missing_source_directory_is_path_not_found"
        ),
        || {
            let _root = tree("nodir", &[("t.sav", b"keep")], &[]);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            assert!(!move_ex(&mut ctx, "Save\\Nowhere\\a.sav", "Save\\b.sav", 1));
            assert_eq!(last_error(), 3);
            assert!(!move_ex(&mut ctx, "Save\\a.sav", "Save\\b.sav", 1));
            assert_eq!(last_error(), 2);
        },
    );
}
