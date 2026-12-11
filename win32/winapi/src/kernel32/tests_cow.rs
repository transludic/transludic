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
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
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

// provenance: clean (expected behaviour: CREATE_ALWAYS and TRUNCATE_EXISTING empty the file;
// CREATE_NEW of an existing file is ERROR_FILE_EXISTS, 80 (Wine: kernel32 tests file.c
// test_CreateFile td[] row 3))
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
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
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
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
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
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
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
// ERROR_DIR_NOT_EMPTY, 145 (Wine: ntdll/unix/file.c ENOTEMPTY -> STATUS_DIRECTORY_NOT_EMPTY);
// a removed directory is gone, and one made again is empty)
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
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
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

// provenance: clean (expected behaviour: a file can be made in any existing directory; a
// missing directory is ERROR_PATH_NOT_FOUND, 3 (Wine: ntdll tests file.c create_file_test,
// STATUS_OBJECT_PATH_NOT_FOUND); CreateDirectory of an existing directory is
// ERROR_ALREADY_EXISTS, 183 (Wine: kernel32 tests directory.c test_CreateDirectoryA))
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
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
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
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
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
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            put_a(&mut ctx, 0x2000, b"Save\\Deep\\a.sav\0");
            put_a(&mut ctx, 0x2100, b"Save\\Deep\\b.sav\0");
            assert!(MoveFileA(&mut ctx, Ptr::new(0x2000), Ptr::new(0x2100)));
            assert_eq!(guest_bytes("Save\\Deep\\b.sav").unwrap(), b"overlay");
            assert_eq!(guest_bytes("Save\\Deep\\a.sav"), None);
            assert!(root.join("ov/Save/Deep/a.sav").exists());
        },
    );
}

// provenance: clean (expected values: Wine's kernel32 tests file.c test_CreateFile rows 22, 23
// and 26, Windows' results: TRUNCATE_EXISTING without GENERIC_WRITE is ERROR_INVALID_PARAMETER)
/// A refused TRUNCATE_EXISTING (no GENERIC_WRITE) of an overlay file changes nothing: no real
/// copy, no whiteout, the overlay's contents still what the program reads (review of k32cow
/// 1ef99410, bug 1: the copy-up ran before the refusal).
#[test]
fn refused_truncate_leaves_the_overlay_file() {
    in_own_process(
        concat!(module_path!(), "::refused_truncate_leaves_the_overlay_file"),
        || {
            let root = tree("trunc", &[], &[("t.sav", b"overlay")]);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            for access in [0, 0x8000_0000, 2] {
                set_last_error(0xdeadbeef);
                let h = open(
                    &mut ctx,
                    "Save\\t.sav",
                    access,
                    CreationDisposition::TRUNCATE_EXISTING,
                );
                assert!(h.is_invalid(), "{access:#x}");
                assert_eq!(last_error(), 87, "{access:#x}");
                assert!(!root.join("Save/t.sav").exists());
                assert_eq!(guest_bytes("Save\\t.sav").unwrap(), b"overlay");
            }
            assert!(!root.join(".theseus-whiteouts").exists());
        },
    );
}

// provenance: clean (expected behaviour: _O_CREAT|_O_EXCL fails EEXIST on an existing file,
// Wine's msvcrt file.c _wsopen_dispatch maps it to CREATE_NEW)
/// _sopen(_O_CREAT|_O_EXCL|_O_TRUNC) of an overlay file: EEXIST and nothing copied up (review
/// of k32cow 1ef99410, bug 2: an empty real copy masked the overlay's).
#[test]
fn crt_exclusive_create_of_an_overlay_file_changes_nothing() {
    in_own_process(
        concat!(
            module_path!(),
            "::crt_exclusive_create_of_an_overlay_file_changes_nothing"
        ),
        || {
            let root = tree(
                "excl",
                &[],
                &[("e.sav", b"overlay"), ("Deep/d.sav", b"overlay")],
            );
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            put_a(&mut ctx, 0x2000, b"Save\\e.sav\0");
            // _O_WRONLY | _O_CREAT | _O_TRUNC | _O_EXCL
            let fd = crate::msvcrt::_open(&mut ctx, 0x2000, 0x1 | 0x100 | 0x200 | 0x400, 0x180);
            assert_eq!(fd, -1);
            let errno = crate::msvcrt::_errno(&mut ctx);
            assert_eq!(ctx.memory.read::<i32>(errno), 17); // EEXIST
            assert!(!root.join("Save/e.sav").exists());
            assert_eq!(guest_bytes("Save\\e.sav").unwrap(), b"overlay");
            // In a directory only the overlay has: no real directory is made for the failure.
            put_a(&mut ctx, 0x2000, b"Save\\Deep\\d.sav\0");
            let fd = crate::msvcrt::_open(&mut ctx, 0x2000, 0x1 | 0x100 | 0x400, 0x180);
            assert_eq!(fd, -1);
            assert!(!root.join("Save/Deep").exists());
        },
    );
}

// provenance: clean (expected behaviour: _O_RDONLY|_O_CREAT is OPEN_ALWAYS with GENERIC_READ in
// Wine's msvcrt file.c _wsopen_dispatch: an existing file opens for reading, a missing one is
// made)
/// _open(_O_RDONLY|_O_CREAT): an overlay file (read-only on the host, as a shared overlay is)
/// opens for reading with its contents, nothing copied up; a missing file in a directory only
/// the overlay has is made in a real directory (review of k32cow 1ef99410, bug 7).
#[test]
fn crt_read_only_create_mirrors_create_file() {
    in_own_process(
        concat!(module_path!(), "::crt_read_only_create_mirrors_create_file"),
        || {
            let root = tree("rdcreat", &[], &[("r.sav", b"overlay"), ("Deep/x", b"x")]);
            let ov = root.join("ov/Save/r.sav");
            let mut perms = std::fs::metadata(&ov).unwrap().permissions();
            perms.set_readonly(true);
            std::fs::set_permissions(&ov, perms).unwrap();
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            put_a(&mut ctx, 0x2000, b"Save\\r.sav\0");
            let fd = crate::msvcrt::_open(&mut ctx, 0x2000, 0x100 | 0x8000, 0x180);
            assert!(fd >= 0);
            assert_eq!(crate::msvcrt::_read(&mut ctx, fd, 0x3000, 16), 7);
            assert_eq!(crate::msvcrt::_close(&mut ctx, fd), 0);
            assert!(!root.join("Save/r.sav").exists());
            put_a(&mut ctx, 0x2000, b"Save\\Deep\\new.sav\0");
            let fd = crate::msvcrt::_open(&mut ctx, 0x2000, 0x100 | 0x8000, 0x180);
            assert!(fd >= 0);
            assert_eq!(crate::msvcrt::_close(&mut ctx, fd), 0);
            assert!(root.join("Save/Deep/new.sav").exists());
            assert!(!root.join("ov/Save/Deep/new.sav").exists());
        },
    );
}

// provenance: clean (expected behaviour: CreateFile's FILE_ATTRIBUTE_READONLY marks the file it
// creates or replaces; the overlay is a shared read-only layer)
/// CREATE_ALWAYS with FILE_ATTRIBUTE_READONLY over an overlay file: the real copy is the one
/// marked read-only, never the overlay's path (review of k32cow 1ef99410, bug 4).
#[test]
fn read_only_mark_goes_on_the_real_copy() {
    in_own_process(
        concat!(module_path!(), "::read_only_mark_goes_on_the_real_copy"),
        || {
            let root = tree("romark", &[], &[("m.sav", b"overlay")]);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            put_a(&mut ctx, 0x2000, b"Save\\m.sav\0");
            let h = CreateFileA(
                &mut ctx,
                Ptr::new(0x2000),
                GENERIC_WRITE,
                3,
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                1, // FILE_ATTRIBUTE_READONLY
                0,
            );
            assert!(!h.is_invalid());
            assert!(CloseHandle(&mut ctx, h));
            assert!(root.join("Save/m.sav").exists());
            assert_ne!(super::wide::read_only_attr(&root.join("Save/m.sav")), 0);
            assert_eq!(super::wide::read_only_attr(&root.join("ov/Save/m.sav")), 0);
        },
    );
}

// provenance: clean (expected behaviour: WritePrivateProfileString creates a profile in any
// existing directory)
/// WritePrivateProfileStringA of a new profile in a directory only the overlay has: written to
/// a real directory made for it, not ERROR_PATH_NOT_FOUND (review of k32cow 1ef99410, bug 6).
#[test]
fn new_profile_in_an_overlay_directory() {
    in_own_process(
        concat!(module_path!(), "::new_profile_in_an_overlay_directory"),
        || {
            let root = tree("inidir", &[], &[("Cfg/other.ini", b"")]);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            put_a(&mut ctx, 0x2000, b"S\0");
            put_a(&mut ctx, 0x2100, b"k\0");
            put_a(&mut ctx, 0x2200, b"v\0");
            put_a(&mut ctx, 0x2300, b".\\Save\\Cfg\\new.ini\0");
            assert!(WritePrivateProfileStringA(
                &mut ctx, 0x2000, 0x2100, 0x2200, 0x2300
            ));
            assert_eq!(
                std::fs::read(root.join("Save/Cfg/new.ini")).unwrap(),
                b"[S]\r\nk=v\r\n"
            );
            assert!(!root.join("ov/Save/Cfg/new.ini").exists());
        },
    );
}

// provenance: clean (expected values: Wine's kernel32 tests file.c test_CreateFile, the
// directory loop 4572-4601: a directory opened as a file is ERROR_ACCESS_DENIED for every
// disposition, TRUNCATE_EXISTING with GENERIC_READ ERROR_INVALID_PARAMETER; rows 22-26)
/// Issue 1268: CREATE_ALWAYS, OPEN_ALWAYS or a write open of a name that is a directory only
/// the overlay has: ERROR_ACCESS_DENIED, no real file masking the directory. And
/// TRUNCATE_EXISTING without GENERIC_WRITE of a read-only file is the parameter error (87)
/// before the read-only one.
#[test]
fn overlay_directory_names_are_not_files() {
    in_own_process(
        concat!(module_path!(), "::overlay_directory_names_are_not_files"),
        || {
            let root = tree("dirname", &[("ro.sav", b"real")], &[("Dir/x.sav", b"x")]);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            for (access, disp) in [
                (GENERIC_WRITE, CreationDisposition::CREATE_ALWAYS),
                (0x8000_0000, CreationDisposition::OPEN_ALWAYS),
                (GENERIC_WRITE, CreationDisposition::OPEN_EXISTING),
                (GENERIC_WRITE, CreationDisposition::CREATE_NEW),
                (0x8000_0000, CreationDisposition::CREATE_NEW),
                (0x8000_0000, CreationDisposition::OPEN_EXISTING),
            ] {
                set_last_error(0xdeadbeef);
                let h = open(&mut ctx, "Save\\Dir", access, disp);
                assert!(h.is_invalid());
                assert_eq!(last_error(), 5);
                assert!(!root.join("Save/Dir").exists());
            }
            assert_eq!(guest_bytes("Save\\Dir\\x.sav").unwrap(), b"x");
            super::wide::set_read_only(&root.join("Save/ro.sav"), true);
            set_last_error(0xdeadbeef);
            let h = open(
                &mut ctx,
                "Save\\ro.sav",
                0x8000_0000,
                CreationDisposition::TRUNCATE_EXISTING,
            );
            assert!(h.is_invalid());
            assert_eq!(last_error(), 87);
        },
    );
}

// provenance: clean (expected values: the directory loop of Wine's kernel32 tests file.c
// test_CreateFile, 4572-4601: a directory is never opened or made as a file, ERROR_ACCESS_DENIED,
// errno EACCES through the CRT; _O_RDONLY|_O_TRUNC from native msvcrt 6.00 and msvcr71,
// probes/msvcrt_stdio_ms*.native.txt: opens, errno 0, size 0 after)
/// Review 2 of k32cow, items 2 and 3: every writer refuses a directory only the overlay has
/// (_open with _O_CREAT, fopen "w"/"a", WritePrivateProfileString, CopyFile's destination), no
/// real file masking it; _open(_O_RDONLY|_O_TRUNC) of an overlay file empties a real copy,
/// never the overlay's.
#[test]
fn every_writer_refuses_an_overlay_directory_name() {
    in_own_process(
        concat!(
            module_path!(),
            "::every_writer_refuses_an_overlay_directory_name"
        ),
        || {
            let root = tree(
                "writers",
                &[("src.sav", b"src")],
                &[("Dir/x.sav", b"x"), ("t.sav", b"overlay")],
            );
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            // A process heap in the 64 KB test memory (mappings place nothing below 64 KB).
            lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
            let errno = |ctx: &mut runtime::Context| {
                let at = crate::msvcrt::_errno(ctx);
                ctx.memory.read::<i32>(at)
            };
            put_a(&mut ctx, 0x2000, b"Save\\Dir\0");
            // _O_WRONLY|_O_CREAT, _O_RDONLY|_O_CREAT, _O_WRONLY|_O_CREAT|_O_EXCL
            for oflag in [0x1 | 0x100, 0x100, 0x1 | 0x100 | 0x400] {
                assert_eq!(crate::msvcrt::_open(&mut ctx, 0x2000, oflag, 0x180), -1);
                assert_eq!(errno(&mut ctx), 13, "{oflag:#x}"); // EACCES
            }
            for mode in [&b"w\0"[..], b"a\0"] {
                put_a(&mut ctx, 0x2100, mode);
                assert_eq!(crate::msvcrt::fopen(&mut ctx, 0x2000, 0x2100), 0);
                assert_eq!(errno(&mut ctx), 13);
            }
            put_a(&mut ctx, 0x2200, b"S\0");
            put_a(&mut ctx, 0x2300, b"k\0");
            put_a(&mut ctx, 0x2400, b"v\0");
            put_a(&mut ctx, 0x2500, b".\\Save\\Dir\0");
            set_last_error(0xdeadbeef);
            assert!(!WritePrivateProfileStringA(
                &mut ctx, 0x2200, 0x2300, 0x2400, 0x2500
            ));
            assert_eq!(last_error(), 5);
            // Deleting a key (NULL string) or a whole section (NULL key) is refused the same.
            set_last_error(0xdeadbeef);
            assert!(!WritePrivateProfileStringA(
                &mut ctx, 0x2200, 0x2300, 0, 0x2500
            ));
            assert_eq!(last_error(), 5);
            set_last_error(0xdeadbeef);
            assert!(!WritePrivateProfileStringA(&mut ctx, 0x2200, 0, 0, 0x2500));
            assert_eq!(last_error(), 5);
            // fopen "r" is EACCES as _open(_O_RDONLY) is.
            put_a(&mut ctx, 0x2100, b"r\0");
            assert_eq!(crate::msvcrt::fopen(&mut ctx, 0x2000, 0x2100), 0);
            assert_eq!(errno(&mut ctx), 13);
            assert_eq!(crate::msvcrt::_open(&mut ctx, 0x2000, 0, 0), -1);
            assert_eq!(errno(&mut ctx), 13);
            put_a(&mut ctx, 0x2600, b"Save\\src.sav\0");
            set_last_error(0xdeadbeef);
            assert!(!CopyFileA(
                &mut ctx,
                Ptr::new(0x2600),
                Ptr::new(0x2000),
                false
            ));
            assert_eq!(last_error(), 5);
            assert!(!root.join("Save/Dir").exists());
            assert_eq!(guest_bytes("Save\\Dir\\x.sav").unwrap(), b"x");
            // _O_RDONLY|_O_TRUNC of an overlay file: as Microsoft's msvcrt does to a real one
            // (probes/msvcrt_stdio_ms*.native.txt), it opens with errno 0 and the file is
            // empty after; the emptying is a real copy, the overlay's copy keeps its bytes.
            put_a(&mut ctx, 0x2000, b"Save\\t.sav\0");
            let at = crate::msvcrt::_errno(&mut ctx);
            ctx.memory.write::<i32>(at, 0);
            let fd = crate::msvcrt::_open(&mut ctx, 0x2000, 0x200, 0x180);
            assert!(fd > 2);
            assert_eq!(errno(&mut ctx), 0);
            assert_eq!(crate::msvcrt::_read(&mut ctx, fd, 0x3000, 16), 0);
            assert_eq!(crate::msvcrt::_close(&mut ctx, fd), 0);
            assert_eq!(std::fs::read(root.join("Save/t.sav")).unwrap(), b"");
            assert_eq!(guest_bytes("Save\\t.sav").unwrap(), b"");
            assert_eq!(
                std::fs::read(root.join("ov/Save/t.sav")).unwrap(),
                b"overlay"
            );
        },
    );
}

fn put_w(ctx: &mut runtime::Context, addr: u32, s: &str) {
    for (i, u) in s.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(addr + 2 * i as u32, u);
    }
}

// provenance: clean (expected values: Wine's kernel32 tests file.c test_MoveFileA and
// test_move_file 6572-6575: a file moved onto a directory with MOVEFILE_REPLACE_EXISTING is
// ERROR_ACCESS_DENIED; without it an existing target is ERROR_ALREADY_EXISTS)
/// Issue 1272: MoveFile(Ex) onto the name of a directory only the overlay has is refused as
/// onto a real directory (183 without MOVEFILE_REPLACE_EXISTING, 5 with it): no real file
/// masking the overlay's directory, the source left where it was.
#[test]
fn moving_onto_an_overlay_directory_is_refused() {
    in_own_process(
        concat!(
            module_path!(),
            "::moving_onto_an_overlay_directory_is_refused"
        ),
        || {
            let root = tree("movedir", &[("src.sav", b"src")], &[("Dir/x.sav", b"x")]);
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_w(&mut ctx, 0x2000, "Save\\src.sav");
            put_w(&mut ctx, 0x2400, "Save\\Dir");
            set_last_error(0xdeadbeef);
            assert!(!MoveFileW(&mut ctx, Ptr::new(0x2000), Ptr::new(0x2400)));
            assert_eq!(last_error(), 183);
            set_last_error(0xdeadbeef);
            assert!(!MoveFileExW(
                &mut ctx,
                Ptr::new(0x2000),
                Ptr::new(0x2400),
                1
            ));
            assert_eq!(last_error(), 5);
            assert!(!root.join("Save/Dir").exists());
            assert_eq!(guest_bytes("Save\\src.sav").unwrap(), b"src");
            assert_eq!(guest_bytes("Save\\Dir\\x.sav").unwrap(), b"x");
        },
    );
}

// provenance: clean (expected values: Wine's kernelbase copy_file opens the source with
// CreateFileW(GENERIC_READ, OPEN_EXISTING) and no FILE_FLAG_BACKUP_SEMANTICS; a directory opened
// so is ERROR_ACCESS_DENIED, kernel32 tests file.c test_CreateFile directory loop 4572-4601)
/// Issue 1273: CopyFile whose source is a directory only the overlay has: ERROR_ACCESS_DENIED,
/// as for a real directory, and nothing made at the destination.
#[test]
fn copying_from_an_overlay_directory_is_refused() {
    in_own_process(
        concat!(
            module_path!(),
            "::copying_from_an_overlay_directory_is_refused"
        ),
        || {
            let root = tree("copydir", &[], &[("Dir/x.sav", b"x")]);
            std::fs::create_dir(root.join("Save/Real")).unwrap();
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            put_a(&mut ctx, 0x2400, b"Save\\out.sav\0");
            for src in [&b"Save\\Real\0"[..], b"Save\\Dir\0"] {
                put_a(&mut ctx, 0x2000, src);
                for fail_if_exists in [false, true] {
                    set_last_error(0xdeadbeef);
                    assert!(!CopyFileA(
                        &mut ctx,
                        Ptr::new(0x2000),
                        Ptr::new(0x2400),
                        fail_if_exists
                    ));
                    assert_eq!(last_error(), 5, "{src:?}");
                }
            }
            assert!(!root.join("Save/out.sav").exists());
            assert!(!root.join("Save/Dir").exists());
        },
    );
}

const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

fn open_flags(
    ctx: &mut runtime::Context,
    name: &str,
    access: u32,
    disp: CreationDisposition,
    flags: u32,
) -> crate::HANDLE {
    put_a(ctx, 0x2000, format!("{name}\0").as_bytes());
    CreateFileA(
        ctx,
        Ptr::new(0x2000),
        access,
        3,
        Ptr::new(0),
        Ok(disp),
        flags,
        0,
    )
}

// provenance: clean (expected values: Wine's kernel32 tests file.c test_CreateFile, the
// directory loop 4572-4601, Windows' results: a directory opened without
// FILE_FLAG_BACKUP_SEMANTICS is ERROR_ACCESS_DENIED for dispositions 1-5, GENERIC_READ with
// TRUNCATE_EXISTING ERROR_INVALID_PARAMETER; Wine is todo_wine for CREATE_NEW)
/// Issues 1275 and 1276: a real directory, and one only the overlay has, never open as a file
/// without FILE_FLAG_BACKUP_SEMANTICS: CREATE_NEW too is ERROR_ACCESS_DENIED, never
/// ERROR_FILE_EXISTS; the directories stay as they were.
#[test]
fn directories_never_open_as_files() {
    in_own_process(
        concat!(module_path!(), "::directories_never_open_as_files"),
        || {
            let root = tree("dirfile", &[], &[("Dir/x.sav", b"x")]);
            std::fs::create_dir(root.join("Save/Real")).unwrap();
            std::fs::write(root.join("Save/Real/y.sav"), b"y").unwrap();
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            for name in ["Save\\Real", "Save\\Dir"] {
                // CREATE_NEW 1 .. TRUNCATE_EXISTING 5
                for i in 1..=5u32 {
                    for access in [0x8000_0000, GENERIC_WRITE] {
                        let want = if access == 0x8000_0000 && i == 5 {
                            87
                        } else {
                            5
                        };
                        let Ok(disp) = CreationDisposition::try_from(i) else {
                            panic!("disposition {i}");
                        };
                        set_last_error(0xdeadbeef);
                        let h = open_flags(&mut ctx, name, access, disp, 0);
                        assert!(h.is_invalid(), "{name} {i} {access:#x}");
                        assert_eq!(last_error(), want, "{name} {i} {access:#x}");
                    }
                }
            }
            assert!(root.join("Save/Real").is_dir());
            assert_eq!(guest_bytes("Save\\Real\\y.sav").unwrap(), b"y");
            assert!(!root.join("Save/Dir").exists());
            assert_eq!(guest_bytes("Save\\Dir\\x.sav").unwrap(), b"x");
        },
    );
}

// provenance: clean (expected values: Wine's kernel32 tests file.c test_CreateFileA 1423-1445,
// a directory opened GENERIC_READ, OPEN_EXISTING with FILE_FLAG_BACKUP_SEMANTICS: a handle, last
// error 0, FILE_ATTRIBUTE_DIRECTORY from GetFileInformationByHandle; test_CreateFileW 1706-1710,
// GENERIC_READ|GENERIC_WRITE, OPEN_ALWAYS of an existing directory with the flag opens it)
/// Issue 1275: with FILE_FLAG_BACKUP_SEMANTICS a directory opens, a real one and one only the
/// overlay has alike, and opening it makes nothing in the real tree (no copy-up).
#[test]
fn backup_semantics_opens_directories() {
    in_own_process(
        concat!(module_path!(), "::backup_semantics_opens_directories"),
        || {
            let root = tree("dirhandle", &[], &[("Dir/x.sav", b"x")]);
            std::fs::create_dir(root.join("Save/Real")).unwrap();
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            for name in ["Save\\Real", "Save\\Dir"] {
                set_last_error(0xdeadbeef);
                let h = open_flags(
                    &mut ctx,
                    name,
                    0x8000_0000,
                    CreationDisposition::OPEN_EXISTING,
                    FILE_FLAG_BACKUP_SEMANTICS,
                );
                assert!(!h.is_invalid(), "{name}: {}", last_error());
                assert_eq!(last_error(), 0, "{name}");
                assert!(GetFileInformationByHandle(&mut ctx, h, Ptr::new(0x3000)));
                assert_ne!(ctx.memory.read::<u32>(0x3000) & 0x10, 0, "{name}"); // DIRECTORY
                assert!(CloseHandle(&mut ctx, h));
                let h = open_flags(
                    &mut ctx,
                    name,
                    GENERIC_RW,
                    CreationDisposition::OPEN_ALWAYS,
                    0x80 | FILE_FLAG_BACKUP_SEMANTICS,
                );
                assert!(!h.is_invalid(), "{name}: {}", last_error());
                assert!(CloseHandle(&mut ctx, h));
            }
            assert!(root.join("Save/Real").is_dir());
            assert!(!root.join("Save/Dir").exists());
            assert_eq!(guest_bytes("Save\\Dir\\x.sav").unwrap(), b"x");
        },
    );
}

// provenance: clean (expected behaviour: a CreateFile that fails changes nothing; the copy-up
// is the emulation's own, with no Windows counterpart)
/// Issue 1274: a write open of an overlay file whose host open fails after the copy-up leaves
/// nothing behind: no real copy, no real directories made for it, no whiteout (the overlay's
/// copy is still what the program reads, also after a restart).
#[test]
fn a_failed_open_takes_its_copy_up_back() {
    in_own_process(
        concat!(module_path!(), "::a_failed_open_takes_its_copy_up_back"),
        || {
            let root = tree(
                "undo",
                &[],
                &[("e.sav", b"overlay"), ("Deep/d.sav", b"deep")],
            );
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            for (name, access, disp) in [
                (
                    "Save\\Deep\\d.sav",
                    GENERIC_WRITE,
                    CreationDisposition::OPEN_EXISTING,
                ),
                (
                    "Save\\e.sav",
                    GENERIC_RW,
                    CreationDisposition::TRUNCATE_EXISTING,
                ),
                (
                    "Save\\e.sav",
                    GENERIC_WRITE,
                    CreationDisposition::CREATE_ALWAYS,
                ),
            ] {
                super::file::fail_next_open();
                let h = open(&mut ctx, name, access, disp);
                assert!(h.is_invalid(), "{name}");
            }
            assert!(!root.join("Save/Deep").exists());
            assert!(!root.join("Save/e.sav").exists());
            super::whiteout::reload();
            assert_eq!(guest_bytes("Save\\e.sav").unwrap(), b"overlay");
            assert_eq!(guest_bytes("Save\\Deep\\d.sav").unwrap(), b"deep");
            // Without the injected failure the same open copies up as before.
            let h = open(
                &mut ctx,
                "Save\\Deep\\d.sav",
                GENERIC_WRITE,
                CreationDisposition::OPEN_EXISTING,
            );
            assert!(!h.is_invalid());
            assert_eq!(
                std::fs::read(root.join("Save/Deep/d.sav")).unwrap(),
                b"deep"
            );
        },
    );
}
