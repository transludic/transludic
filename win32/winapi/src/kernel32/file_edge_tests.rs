//! File reads at the end of the file and of 0 bytes, seeks past it and with bad arguments.

use super::*;
use crate::test_util::{context, in_own_process};

const BUF: u32 = 0x3000;
const COUNT: u32 = 0x2ff0;

/// A file of `data` in the system's temporary directory, opened as kernel32 opens files.
fn open(name: &str, data: &[u8]) -> (crate::HANDLE, std::path::PathBuf) {
    let path = std::env::temp_dir().join(format!("winapi-edge-{}-{name}", std::process::id()));
    std::fs::write(&path, data).unwrap();
    let file = host::fs::OpenOptions::new().read(true).open(&path).unwrap();
    (lock().objects.add(Object::File(file.into())), path)
}

fn read(ctx: &mut Context, h: crate::HANDLE, n: u32) -> (bool, u32) {
    ctx.memory.write::<u32>(COUNT, 0xdead);
    let ok = ReadFile(ctx, h, Ptr::new(BUF), n, Ptr::new(COUNT), Ptr::new(0));
    (ok, ctx.memory.read::<u32>(COUNT))
}

/// ReadFile of 0 bytes, of more than is left, and at the end succeeds with what there was (0
/// at the end, as Windows reports end of file to a synchronous read), also after seeking past
/// the end; an empty file reads 0.
#[test]
fn read_file_at_eof_and_zero_length() {
    in_own_process(
        concat!(module_path!(), "::read_file_at_eof_and_zero_length"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0x40_0000, 0..0);
            let (h, path) = open("five", b"hello");
            assert_eq!(read(&mut ctx, h, 0), (true, 0));
            assert_eq!(read(&mut ctx, h, 3), (true, 3));
            assert_eq!(read(&mut ctx, h, 100), (true, 2));
            assert_eq!(read(&mut ctx, h, 100), (true, 0));
            assert_eq!(read(&mut ctx, h, 0), (true, 0));
            let at = SetFilePointer(&mut ctx, h, 1000, Ptr::new(0), Ok(MoveMethod::FILE_BEGIN));
            assert_eq!(at, 1000);
            assert_eq!(read(&mut ctx, h, 10), (true, 0));
            // A read without a count pointer.
            assert!(ReadFile(
                &mut ctx,
                h,
                Ptr::new(BUF),
                4,
                Ptr::new(0),
                Ptr::new(0)
            ));
            CloseHandle(&mut ctx, h);
            std::fs::remove_file(path).unwrap();

            let (h, path) = open("empty", b"");
            assert_eq!(read(&mut ctx, h, 0), (true, 0));
            assert_eq!(read(&mut ctx, h, 16), (true, 0));
            CloseHandle(&mut ctx, h);
            std::fs::remove_file(path).unwrap();
        },
    );
}

/// SetFilePointer and CreateFile with a value outside their enums (a move method of 3, a
/// creation disposition of 0 or 6) fail with ERROR_INVALID_PARAMETER instead of panicking in
/// the argument's conversion.
#[test]
fn bad_enum_arguments() {
    in_own_process(concat!(module_path!(), "::bad_enum_arguments"), || {
        let mut ctx = context();
        crate::kernel32::init_state(0x40_0000, 0..0);
        let (h, path) = open("enum", b"data");
        assert_eq!(
            SetFilePointer(&mut ctx, h, 0, Ptr::new(0), Err(3)),
            INVALID_SET_FILE_POINTER
        );
        assert_eq!(crate::kernel32::GetLastError(&mut ctx), 87);
        CloseHandle(&mut ctx, h);
        std::fs::remove_file(path).unwrap();
        ctx.memory.write::<[u8; 8]>(0x2000, *b"a.txt\0\0\0");
        for bad in [0, 6, u32::MAX] {
            let h = CreateFileA(
                &mut ctx,
                Ptr::new(0x2000),
                0x8000_0000,
                0,
                Ptr::new(0),
                Err(bad),
                0,
                0,
            );
            assert!(h.is_invalid(), "disposition {bad}");
        }
    });
}

/// A directory's listing as Windows gives it: "." and ".." first (they match "*.*" and "*"),
/// then the entries by name case-insensitively (NTFS's order); a pattern that names one file
/// has no dots, and a missing directory has no entries at all.
#[test]
fn find_entries_dots_and_order() {
    in_own_process(
        concat!(module_path!(), "::find_entries_dots_and_order"),
        || {
            let root = std::env::temp_dir().join(format!("winapi-find-{}", std::process::id()));
            let prof = root.join("savegames").join("New001");
            std::fs::create_dir_all(prof.join("checkpoints")).unwrap();
            for f in ["New001", "blam.sav", "savegame.bin"] {
                std::fs::write(prof.join(f), b"x").unwrap();
            }
            std::env::set_current_dir(&root).unwrap();
            let names = |p: &str| -> Vec<(String, bool)> {
                find_entries(p)
                    .into_iter()
                    .map(|e| (e.name, e.is_dir))
                    .collect()
            };
            let d = |n: &str, dir: bool| (n.to_string(), dir);
            assert_eq!(
                names("savegames\\*.*"),
                [d(".", true), d("..", true), d("New001", true)]
            );
            assert_eq!(
                names("savegames\\New001\\*"),
                [
                    d(".", true),
                    d("..", true),
                    d("blam.sav", false),
                    d("checkpoints", true),
                    d("New001", false),
                    d("savegame.bin", false),
                ]
            );
            assert_eq!(names("savegames\\New001\\blam.sav"), [d("blam.sav", false)]);
            assert!(names("missing\\*").is_empty());
            let _ = std::fs::remove_dir_all(&root);
        },
    );
}

/// FindFirstFile's pattern rules: the expected values are Wine's own, from its fixup_mask
/// (dlls/kernelbase/file.c:1261-1280) and match_filename/match_filename_part
/// (dlls/ntdll/unix/file.c:1135-1240) compiled from the 12.0-rc1 source and run on each case
/// (a C harness; the case-insensitive default). "New001." finds "New001" (trailing dots go),
/// "ab??" finds "ab", "*." finds only names without an extension, "a.b.*" finds "a.b".
// provenance: clean dlls/ntdll/unix/file.c match_filename (expected values: Wine-run outputs, tools/wineprobe/match_filename.sh)
#[test]
fn dos_match_extension_wildcards() {
    for (pattern, name, want) in [
        ("*.*", "New001", true),
        ("*.*", "blam.sav", true),
        ("*", "New001", true),
        ("New001.*", "New001", true),
        ("*.sav", "New001", false),
        ("*.sav", "blam.sav", true),
        ("*.???", "README", true),
        ("a.*", "b", false),
        ("*.*", ".", true),
        ("New001.", "New001", true),
        (".", "New001", false),
        ("", "New001", false),
        ("", "", true),
        (".*", "", true),
        ("a.b.*", "a.b", true),
        ("ab??", "ab", true),
        ("*.", "abc", true),
        ("*.", "a.txt", false),
        ("*.txt", "a.txt", true),
        ("*.txt", "a.txt.bak", false),
        ("?", "ab", false),
        ("a?c", "abc", true),
        ("A?C", "abc", true),
        ("*", "..", true),
        (".", "..", false),
        ("*.*", "..", true),
        ("x.", "x.y", false),
        ("ab?", "ab.c", false),
        ("*.tx?", "a.tx", true),
        ("*.", ".", true),
        ("New001 ", "New001", true),
        ("a*b", "aXXb", true),
        ("a*b", "aXXc", false),
        ("*.???", "a.b.c", true),
        ("file.?", "file", true),
        ("?.?", "a", true),
        ("*.BAK", "save.bak", true),
        ("S*.dat", "save1.DAT", true),
    ] {
        assert_eq!(dos_match(pattern, name), want, "{pattern} vs {name}");
    }
}
