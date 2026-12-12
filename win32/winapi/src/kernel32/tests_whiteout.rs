//! THESEUS_OVERLAY whiteouts (issue 1091): a file the program deletes stays deleted, whichever
//! layer supplied it. A topic module of its own.

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &[u8]) {
    for (i, &b) in s.iter().enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

/// A C: root with `ov/` as THESEUS_OVERLAY: `real` files in the real tree, `over` in the
/// overlay (each under Save\), made the current directory before kernel32 looks at it.
fn tree(tag: &str, real: &[(&str, &[u8])], over: &[(&str, &[u8])]) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("winapi-whiteout-{tag}-{}", std::process::id()));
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

fn open(
    ctx: &mut runtime::Context,
    name: u32,
    disposition: CreationDisposition,
) -> (crate::HANDLE, u32) {
    set_last_error(0xdeadbeef);
    let h = CreateFileA(
        ctx,
        Ptr::new(name),
        0xc000_0000,
        3,
        Ptr::new(0),
        Ok(disposition),
        0x80,
        0,
    );
    (h, last_error())
}

fn listed(pattern: &str) -> Vec<String> {
    super::file::find_entries(pattern)
        .into_iter()
        .map(|e| e.name)
        .collect()
}

fn read_all(ctx: &mut runtime::Context, h: crate::HANDLE) -> Vec<u8> {
    assert!(ReadFile(
        ctx,
        h,
        Ptr::new(0x5000),
        64,
        Ptr::new(0x4ff0),
        Ptr::new(0)
    ));
    let len = ctx.memory.read::<u32>(0x4ff0);
    (0..len)
        .map(|i| ctx.memory.read::<u8>(0x5000 + i))
        .collect()
}

// provenance: clean (expected behaviour: Microsoft's DeleteFile docs, a deleted file is gone:
// CreateFile(OPEN_EXISTING) and GetFileAttributes fail with ERROR_FILE_NOT_FOUND and
// FindFirstFile doesn't list it)
/// A file only the overlay supplies: DeleteFileA succeeds, then opening it, its attributes and
/// the listing all show it gone; the overlay's copy is untouched, the whiteout list isn't
/// listed, and the deletion survives a reload of the list (a restart).
#[test]
fn deleting_an_overlay_file_whites_it_out() {
    in_own_process(
        concat!(module_path!(), "::deleting_an_overlay_file_whites_it_out"),
        || {
            let root = tree("ovonly", &[], &[("game.sav", b"overlay")]);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_a(&mut ctx, 0x2000, b"Save\\game.sav\0");
            assert!(listed("Save\\*.sav").contains(&"game.sav".to_string()));
            assert!(DeleteFileA(&mut ctx, Ptr::new(0x2000)));
            let (h, e) = open(&mut ctx, 0x2000, CreationDisposition::OPEN_EXISTING);
            assert!(h.is_invalid());
            assert_eq!(e, 2);
            assert_eq!(GetFileAttributesA(&mut ctx, Ptr::new(0x2000)), u32::MAX);
            assert!(!listed("Save\\*").contains(&"game.sav".to_string()));
            assert!(!listed("*").iter().any(|n| n.starts_with(".theseus")));
            assert!(root.join("ov/Save/game.sav").exists());
            super::whiteout::reload();
            assert_eq!(GetFileAttributesA(&mut ctx, Ptr::new(0x2000)), u32::MAX);
            set_last_error(0xdeadbeef);
            assert!(!DeleteFileA(&mut ctx, Ptr::new(0x2000)));
            assert_eq!(last_error(), 2);
        },
    );
}

// provenance: clean (expected behaviour: as above, for a file both layers have)
/// A file in both layers: DeleteFileA removes the real copy and whites out the overlay's, so
/// neither is seen.
#[test]
fn deleting_a_file_in_both_layers_removes_both() {
    in_own_process(
        concat!(
            module_path!(),
            "::deleting_a_file_in_both_layers_removes_both"
        ),
        || {
            let root = tree(
                "both",
                &[("game.sav", b"real")],
                &[("game.sav", b"overlay")],
            );
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_a(&mut ctx, 0x2000, b"Save\\game.sav\0");
            assert!(DeleteFileA(&mut ctx, Ptr::new(0x2000)));
            assert!(!root.join("Save/game.sav").exists());
            assert!(root.join("ov/Save/game.sav").exists());
            assert_eq!(GetFileAttributesA(&mut ctx, Ptr::new(0x2000)), u32::MAX);
            assert!(!listed("Save\\*").contains(&"game.sav".to_string()));
        },
    );
}

// provenance: clean (expected behaviour: Microsoft's CreateFile docs, CREATE_NEW of a name
// that doesn't exist creates it; what is written reads back)
/// After the delete, CREATE_NEW of the same name makes a real file: what it writes reads back
/// (not the overlay's copy), and the listing shows it once.
#[test]
fn a_file_created_after_its_deletion_is_the_real_one() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_file_created_after_its_deletion_is_the_real_one"
        ),
        || {
            let root = tree("recreate", &[], &[("game.sav", b"overlay")]);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_a(&mut ctx, 0x2000, b"Save\\game.sav\0");
            assert!(DeleteFileA(&mut ctx, Ptr::new(0x2000)));
            let (h, e) = open(&mut ctx, 0x2000, CreationDisposition::CREATE_NEW);
            assert!(!h.is_invalid(), "error {e}");
            put_a(&mut ctx, 0x3000, b"mine");
            assert_ne!(
                WriteFile(
                    &mut ctx,
                    h.to_raw(),
                    Ptr::new(0x3000),
                    4,
                    Ptr::new(0x3100),
                    Ptr::new(0)
                ),
                0
            );
            assert!(CloseHandle(&mut ctx, h));
            assert_eq!(std::fs::read(root.join("Save/game.sav")).unwrap(), b"mine");
            let (h, _) = open(&mut ctx, 0x2000, CreationDisposition::OPEN_EXISTING);
            assert!(!h.is_invalid());
            assert_eq!(read_all(&mut ctx, h), b"mine");
            assert!(CloseHandle(&mut ctx, h));
            let names = listed("Save\\*");
            assert_eq!(
                names.iter().filter(|n| *n == "game.sav").count(),
                1,
                "{names:?}"
            );
        },
    );
}

// provenance: clean (expected behaviour: Microsoft's DeleteFile docs, a deleted file is gone,
// however many times it was made again in between)
/// Delete, create, delete again: the second delete removes the real file and the overlay's copy
/// stays hidden (opening it, its attributes and the listing show it gone), also after a reload
/// of the list.
#[test]
fn a_recreated_file_deleted_again_stays_deleted() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_recreated_file_deleted_again_stays_deleted"
        ),
        || {
            let root = tree("redelete", &[], &[("game.sav", b"overlay")]);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_a(&mut ctx, 0x2000, b"Save\\game.sav\0");
            assert!(DeleteFileA(&mut ctx, Ptr::new(0x2000)));
            let (h, e) = open(&mut ctx, 0x2000, CreationDisposition::CREATE_NEW);
            assert!(!h.is_invalid(), "error {e}");
            assert!(CloseHandle(&mut ctx, h));
            assert!(root.join("Save/game.sav").exists());
            assert!(DeleteFileA(&mut ctx, Ptr::new(0x2000)));
            assert!(!root.join("Save/game.sav").exists());
            assert!(root.join("ov/Save/game.sav").exists());
            for reload in [false, true] {
                if reload {
                    super::whiteout::reload();
                }
                let (h, e) = open(&mut ctx, 0x2000, CreationDisposition::OPEN_EXISTING);
                assert!(h.is_invalid());
                assert_eq!(e, 2);
                assert_eq!(GetFileAttributesA(&mut ctx, Ptr::new(0x2000)), u32::MAX);
                assert!(!listed("Save\\*").contains(&"game.sav".to_string()));
            }
        },
    );
}
