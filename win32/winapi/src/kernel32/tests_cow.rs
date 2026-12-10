//! THESEUS_OVERLAY copy-up on write (issue 1251): a change to a file the shared overlay supplies
//! goes to a real copy, never the overlay, and directories are whited out as files are (review
//! of k32wo-fixes a6a0f567, bug 4). A topic module of its own.

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &[u8]) {
    for (i, &b) in s.iter().enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

/// A C: root with `ov/` as THESEUS_OVERLAY: `real` files under the real Save\, `over` files
/// under the overlay's Save\ (a name with a '/' makes its directories), made the current
/// directory before kernel32 looks at it.
fn tree(tag: &str, real: &[(&str, &[u8])], over: &[(&str, &[u8])]) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("winapi-cow-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("Save")).unwrap();
    std::fs::create_dir_all(root.join("ov").join("Save")).unwrap();
    for (n, b) in real {
        std::fs::write(root.join("Save").join(n), b).unwrap();
    }
    for (n, b) in over {
        let p = root.join("ov").join("Save").join(n);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b).unwrap();
    }
    std::env::set_current_dir(&root).unwrap();
    // SAFETY: this child process runs only this test, on one thread, before the first read.
    unsafe { std::env::set_var("THESEUS_OVERLAY", "ov") };
    root
}

fn open(
    ctx: &mut runtime::Context,
    name: &str,
    access: u32,
    disp: CreationDisposition,
) -> crate::HANDLE {
    put_a(ctx, 0x2000, format!("{name}\0").as_bytes());
    CreateFileA(
        ctx,
        Ptr::new(0x2000),
        access,
        3,
        Ptr::new(0),
        Ok(disp),
        0x80,
        0,
    )
}

fn write(ctx: &mut runtime::Context, h: crate::HANDLE, data: &[u8]) {
    put_a(ctx, 0x5000, data);
    let n = data.len() as u32;
    assert_ne!(
        WriteFile(
            ctx,
            h.to_raw(),
            Ptr::new(0x5000),
            n,
            Ptr::new(0x4ff0),
            Ptr::new(0)
        ),
        0
    );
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

const GENERIC_WRITE: u32 = 0x4000_0000;
const GENERIC_RW: u32 = 0xc000_0000;

// provenance: clean (expected behaviour: a write changes the file the program opened, and
// only it; the overlay is a shared read-only layer)
/// CreateFile for writing (OPEN_EXISTING) of an overlay file: the write lands in a real copy
/// of it (the rest of its contents kept), the overlay's copy unchanged; later reads see it,
/// also after a restart.
#[test]
fn writing_an_overlay_file_copies_it_up() {
    in_own_process(
        concat!(module_path!(), "::writing_an_overlay_file_copies_it_up"),
        || {
            let root = tree("write", &[], &[("a.sav", b"overlay")]);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let h = open(
                &mut ctx,
                "Save\\a.sav",
                GENERIC_RW,
                CreationDisposition::OPEN_EXISTING,
            );
            assert!(!h.is_invalid());
            write(&mut ctx, h, b"X");
            assert!(CloseHandle(&mut ctx, h));
            assert_eq!(
                std::fs::read(root.join("ov/Save/a.sav")).unwrap(),
                b"overlay"
            );
            assert_eq!(std::fs::read(root.join("Save/a.sav")).unwrap(), b"Xverlay");
            assert_eq!(guest_bytes("Save\\a.sav").unwrap(), b"Xverlay");
            super::whiteout::reload();
            assert_eq!(guest_bytes("Save\\a.sav").unwrap(), b"Xverlay");
            assert_eq!(listed("Save\\*.sav"), ["a.sav"]);
        },
    );
}

// provenance: clean (expected behaviour: CREATE_ALWAYS and TRUNCATE_EXISTING empty the file)
/// CREATE_ALWAYS and TRUNCATE_EXISTING of overlay files (any access): an empty real file, the
/// overlay's copies unchanged.
#[test]
fn truncating_an_overlay_file_copies_it_up_empty() {
    in_own_process(
        concat!(
            module_path!(),
            "::truncating_an_overlay_file_copies_it_up_empty"
        ),
        || {
            let root = tree(
                "trunc",
                &[],
                &[("a.sav", b"overlay"), ("b.sav", b"overlay")],
            );
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let h = open(
                &mut ctx,
                "Save\\a.sav",
                0x8000_0000,
                CreationDisposition::CREATE_ALWAYS,
            );
            assert!(!h.is_invalid());
            assert!(CloseHandle(&mut ctx, h));
            let h = open(
                &mut ctx,
                "Save\\b.sav",
                GENERIC_WRITE,
                CreationDisposition::TRUNCATE_EXISTING,
            );
            assert!(!h.is_invalid());
            assert!(CloseHandle(&mut ctx, h));
            for n in ["a.sav", "b.sav"] {
                assert_eq!(
                    std::fs::read(root.join("ov/Save").join(n)).unwrap(),
                    b"overlay"
                );
                assert_eq!(guest_bytes(&format!("Save\\{n}")).unwrap(), b"");
            }
            // CREATE_NEW on an overlay file: ERROR_FILE_EXISTS, nothing copied.
            std::fs::write(root.join("ov/Save/c.sav"), b"overlay").unwrap();
            set_last_error(0xdeadbeef);
            let h = open(
                &mut ctx,
                "Save\\c.sav",
                GENERIC_WRITE,
                CreationDisposition::CREATE_NEW,
            );
            assert!(h.is_invalid());
            assert_eq!(last_error(), 80);
            assert!(!root.join("Save/c.sav").exists());
        },
    );
}

// provenance: clean (expected behaviour: C fopen "a" appends, "w" truncates)
/// msvcrt fopen "a" and "w" of overlay files: real copies (appended to, emptied), the overlay's
/// copies unchanged; "r" reads the overlay's.
#[test]
fn crt_fopen_for_writing_copies_up() {
    in_own_process(
        concat!(module_path!(), "::crt_fopen_for_writing_copies_up"),
        || {
            let root = tree("fopen", &[], &[("a.txt", b"one"), ("w.txt", b"old")]);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_a(&mut ctx, 0x2000, b"Save\\a.txt\0");
            put_a(&mut ctx, 0x2100, b"a\0");
            let f = crate::msvcrt::fopen(&mut ctx, 0x2000, 0x2100);
            assert_ne!(f, 0);
            put_a(&mut ctx, 0x2200, b"two\0");
            assert!(crate::msvcrt::fputs(&mut ctx, 0x2200, f) >= 0);
            assert_eq!(crate::msvcrt::fclose(&mut ctx, f), 0);
            assert_eq!(std::fs::read(root.join("Save/a.txt")).unwrap(), b"onetwo");
            assert_eq!(std::fs::read(root.join("ov/Save/a.txt")).unwrap(), b"one");
            put_a(&mut ctx, 0x2000, b"Save\\w.txt\0");
            put_a(&mut ctx, 0x2100, b"w\0");
            let f = crate::msvcrt::fopen(&mut ctx, 0x2000, 0x2100);
            assert_ne!(f, 0);
            assert_eq!(crate::msvcrt::fclose(&mut ctx, f), 0);
            assert_eq!(guest_bytes("Save\\w.txt").unwrap(), b"");
            assert_eq!(std::fs::read(root.join("ov/Save/w.txt")).unwrap(), b"old");
        },
    );
}

// provenance: clean (expected behaviour: CopyFile replaces the destination's contents)
/// CopyFileA onto an overlay file: the destination reads the source's contents from a real
/// file; the overlay's copy unchanged.
#[test]
fn copying_onto_an_overlay_file_copies_up() {
    in_own_process(
        concat!(module_path!(), "::copying_onto_an_overlay_file_copies_up"),
        || {
            let root = tree("copy", &[("src.sav", b"mine")], &[("dst.sav", b"overlay")]);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_a(&mut ctx, 0x2000, b"Save\\src.sav\0");
            put_a(&mut ctx, 0x2100, b"Save\\dst.sav\0");
            assert!(CopyFileA(
                &mut ctx,
                Ptr::new(0x2000),
                Ptr::new(0x2100),
                false
            ));
            assert_eq!(guest_bytes("Save\\dst.sav").unwrap(), b"mine");
            assert_eq!(
                std::fs::read(root.join("ov/Save/dst.sav")).unwrap(),
                b"overlay"
            );
        },
    );
}

// provenance: clean (expected behaviour: RemoveDirectory of a non-empty directory is
// ERROR_DIR_NOT_EMPTY; a removed directory is gone, and one made again is empty)
/// A directory only the overlay has: RemoveDirectory refuses it while it lists files
/// (ERROR_DIR_NOT_EMPTY); once they're deleted it goes (not listed, its overlay files hidden);
/// made again it is empty, and a file made in it is a real one.
#[test]
fn overlay_directories_are_whited_out() {
    in_own_process(
        concat!(module_path!(), "::overlay_directories_are_whited_out"),
        || {
            let root = tree("dirs", &[], &[("Sub/a.sav", b"overlay")]);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_a(&mut ctx, 0x2000, b"Save\\Sub\0");
            set_last_error(0xdeadbeef);
            assert!(!RemoveDirectoryA(&mut ctx, Ptr::new(0x2000)));
            assert_eq!(last_error(), 145);
            put_a(&mut ctx, 0x2100, b"Save\\Sub\\a.sav\0");
            assert!(DeleteFileA(&mut ctx, Ptr::new(0x2100)));
            assert!(RemoveDirectoryA(&mut ctx, Ptr::new(0x2000)));
            assert!(!listed("Save\\*").contains(&"Sub".to_string()));
            assert_eq!(GetFileAttributesA(&mut ctx, Ptr::new(0x2000)), u32::MAX);
            assert!(root.join("ov/Save/Sub/a.sav").exists());
            assert!(CreateDirectoryA(&mut ctx, Ptr::new(0x2000), 0));
            let inside: Vec<String> = listed("Save\\Sub\\*")
                .into_iter()
                .filter(|n| n != "." && n != "..")
                .collect();
            assert!(inside.is_empty(), "{inside:?}");
            let h = open(
                &mut ctx,
                "Save\\Sub\\new.sav",
                GENERIC_WRITE,
                CreationDisposition::CREATE_NEW,
            );
            assert!(!h.is_invalid());
            assert!(CloseHandle(&mut ctx, h));
            assert!(root.join("Save/Sub/new.sav").exists());
        },
    );
}

// provenance: clean (expected behaviour: a file can be made in any existing directory)
/// A file made in a directory only the overlay has: its real directory is made for it; a
/// directory neither layer has stays ERROR_PATH_NOT_FOUND. CreateDirectory of an overlay-only
/// directory is ERROR_ALREADY_EXISTS.
#[test]
fn files_made_in_overlay_directories_get_real_parents() {
    in_own_process(
        concat!(
            module_path!(),
            "::files_made_in_overlay_directories_get_real_parents"
        ),
        || {
            let root = tree("parents", &[], &[("Deep/x.sav", b"overlay")]);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let h = open(
                &mut ctx,
                "Save\\Deep\\new.sav",
                GENERIC_WRITE,
                CreationDisposition::CREATE_ALWAYS,
            );
            assert!(!h.is_invalid());
            assert!(CloseHandle(&mut ctx, h));
            assert!(root.join("Save/Deep/new.sav").exists());
            assert_eq!(guest_bytes("Save\\Deep\\x.sav").unwrap(), b"overlay");
            set_last_error(0xdeadbeef);
            let h = open(
                &mut ctx,
                "Save\\Nowhere\\new.sav",
                GENERIC_WRITE,
                CreationDisposition::CREATE_ALWAYS,
            );
            assert!(h.is_invalid());
            assert_eq!(last_error(), 3);
            assert!(!root.join("Save/Nowhere").exists());
            std::fs::create_dir_all(root.join("ov/Save/OnlyOv")).unwrap();
            put_a(&mut ctx, 0x2000, b"Save\\OnlyOv\0");
            set_last_error(0xdeadbeef);
            assert!(!CreateDirectoryA(&mut ctx, Ptr::new(0x2000), 0));
            assert_eq!(last_error(), 183);
        },
    );
}

// provenance: clean (expected behaviour: WritePrivateProfileString changes the file it names)
/// WritePrivateProfileStringA to a profile the overlay supplies: a real copy gets the change,
/// the overlay's copy is unchanged.
#[test]
fn writing_an_overlay_profile_copies_it_up() {
    in_own_process(
        concat!(module_path!(), "::writing_an_overlay_profile_copies_it_up"),
        || {
            let root = tree("ini", &[], &[("game.ini", b"[S]\r\na=1\r\n")]);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_a(&mut ctx, 0x2000, b"S\0");
            put_a(&mut ctx, 0x2100, b"b\0");
            put_a(&mut ctx, 0x2200, b"2\0");
            put_a(&mut ctx, 0x2300, b".\\Save\\game.ini\0");
            assert!(WritePrivateProfileStringA(
                &mut ctx, 0x2000, 0x2100, 0x2200, 0x2300
            ));
            assert_eq!(
                std::fs::read(root.join("ov/Save/game.ini")).unwrap(),
                b"[S]\r\na=1\r\n"
            );
            assert_eq!(
                guest_bytes("Save\\game.ini").unwrap(),
                b"[S]\r\na=1\r\nb=2\r\n"
            );
        },
    );
}

// provenance: clean (expected behaviour: MoveFile renames within any existing directory)
/// A file renamed inside a directory only the overlay has: the real directory is made for the
/// renamed copy, the overlay untouched.
#[test]
fn renaming_inside_an_overlay_directory() {
    in_own_process(
        concat!(module_path!(), "::renaming_inside_an_overlay_directory"),
        || {
            let root = tree("mvdir", &[], &[("Deep/a.sav", b"overlay")]);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_a(&mut ctx, 0x2000, b"Save\\Deep\\a.sav\0");
            put_a(&mut ctx, 0x2100, b"Save\\Deep\\b.sav\0");
            assert!(MoveFileA(&mut ctx, Ptr::new(0x2000), Ptr::new(0x2100)));
            assert_eq!(guest_bytes("Save\\Deep\\b.sav").unwrap(), b"overlay");
            assert_eq!(guest_bytes("Save\\Deep\\a.sav"), None);
            assert!(root.join("ov/Save/Deep/a.sav").exists());
        },
    );
}
