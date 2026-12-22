//! kernel32/tests/file.c fixes (coverage topic k32file3): FindFirstFile's wildcard table
//! (test_FindFirstFile_wildcards), MoveFile onto a wildcard name, CreateFile's error codes for
//! a directory named with a trailing backslash and for a colon inside a path.

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_PATH_NOT_FOUND: u32 = 3;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_NAME: u32 = 123;
const NAME_AT: u32 = 0x2000;
const OTHER_AT: u32 = 0x2400;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) -> u32 {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
    addr
}

/// A fresh C: drive with C:\TEMP, made the current directory (as tests_hardlink's own_drive).
fn own_drive(ctx: &mut runtime::Context, tag: &str) -> std::path::PathBuf {
    let dir = super::test_tmpdir::fresh_dir(&format!("winapi-k32file3-{tag}"));
    std::fs::create_dir_all(dir.join("TEMP")).unwrap();
    init_state(0x40_0000, 0..0);
    put_a(ctx, NAME_AT, "C:\\TEMP");
    assert!(SetCurrentDirectoryA(ctx, Ptr::new(NAME_AT)));
    dir
}

/// CreateFileA(name, GENERIC_READ | GENERIC_WRITE, share read/write, disposition, flags), the
/// last error 0xdeadbeef before: (opened, last error). An opened handle is closed.
fn open(
    ctx: &mut runtime::Context,
    name: &str,
    disposition: CreationDisposition,
    flags: u32,
) -> (bool, u32) {
    put_a(ctx, NAME_AT, name);
    set_last_error(0xdead_beef);
    let h = CreateFileA(
        ctx,
        Ptr::new(NAME_AT),
        GENERIC_READ | GENERIC_WRITE,
        3,
        Ptr::new(0),
        Ok(disposition),
        flags,
        0,
    );
    let err = last_error();
    if !h.is_invalid() {
        assert!(CloseHandle(ctx, h));
    }
    (!h.is_invalid(), err)
}

/// Wine's dlls/kernel32/tests/file.c test_FindFirstFile_wildcards table (Wine authors,
/// LGPL-2.1-or-later): each pattern and the names Windows lists for it in a directory of
/// WILD_FILES. Expected values are Windows' (the test passes there), some matched only through
/// a name's short (8.3) name (".a" by "*." and "a*.").
const WILD_FILES: [&str; 14] = [
    "..a", "..a.a", ".a", ".a..a", ".a.a", ".aaa", "a", "a..a", "a.a", "a.a.a", "aa", "aaa",
    "aaaa", " .a",
];
const WILD_TABLE: &[(&str, &[&str])] = &[
    (
        "*.*.*",
        &[
            ".", "..", "..a", "..a.a", ".a", ".a..a", ".a.a", ".aaa", "a", "a..a", "a.a", "a.a.a",
            "aa", "aaa", "aaaa", " .a",
        ],
    ),
    (
        "*.*.",
        &[
            ".", "..", "..a", "..a.a", ".a", ".a..a", ".a.a", ".aaa", "a", "a..a", "a.a", "a.a.a",
            "aa", "aaa", "aaaa", " .a",
        ],
    ),
    (
        ".*.*",
        &[".", "..", "..a", "..a.a", ".a", ".a..a", ".a.a", ".aaa"],
    ),
    (
        "*.*",
        &[
            ".", "..", "..a", "..a.a", ".a", ".a..a", ".a.a", ".aaa", "a", "a..a", "a.a", "a.a.a",
            "aa", "aaa", "aaaa", " .a",
        ],
    ),
    (
        ".*",
        &[".", "..", "..a", "..a.a", ".a", ".a..a", ".a.a", ".aaa"],
    ),
    (". *", &[]),
    (
        "*.",
        &[".", "..", "a", ".a", "..a", "aa", "aaa", "aaaa", ".aaa"],
    ),
    (
        "*",
        &[
            ".", "..", "..a", "..a.a", ".a", ".a..a", ".a.a", ".aaa", "a", "a..a", "a.a", "a.a.a",
            "aa", "aaa", "aaaa", " .a",
        ],
    ),
    ("*..*", &[".", "..", "..a", "..a.a", ".a..a", "a..a"]),
    (
        "*..",
        &[".", "..", "a", ".a", "..a", "aa", "aaa", "aaaa", ".aaa"],
    ),
    (".*.", &[".", "..", ".a", ".aaa"]),
    ("..*", &[".", "..", "..a", "..a.a"]),
    (
        "**",
        &[
            ".", "..", "..a", "..a.a", ".a", ".a..a", ".a.a", ".aaa", "a", "a..a", "a.a", "a.a.a",
            "aa", "aaa", "aaaa", " .a",
        ],
    ),
    (
        "**.",
        &[
            ".", "..", "..a", "..a.a", ".a", ".a..a", ".a.a", ".aaa", "a", "a..a", "a.a", "a.a.a",
            "aa", "aaa", "aaaa", " .a",
        ],
    ),
    (
        "*. ",
        &[
            ".", "..", "..a", "..a.a", ".a", ".a..a", ".a.a", ".aaa", "a", "a..a", "a.a", "a.a.a",
            "aa", "aaa", "aaaa", " .a",
        ],
    ),
    (
        "* .",
        &[".", "..", "a", ".a", "..a", "aa", "aaa", "aaaa", ".aaa"],
    ),
    (
        "* . ",
        &[
            ".", "..", "..a", "..a.a", ".a", ".a..a", ".a.a", ".aaa", "a", "a..a", "a.a", "a.a.a",
            "aa", "aaa", "aaaa", " .a",
        ],
    ),
    ("* . *", &[]),
    (
        "*.. ",
        &[
            ".", "..", "..a", "..a.a", ".a", ".a..a", ".a.a", ".aaa", "a", "a..a", "a.a", "a.a.a",
            "aa", "aaa", "aaaa", " .a",
        ],
    ),
    (
        "*. .",
        &[".", "..", "a", ".a", "..a", "aa", "aaa", "aaaa", ".aaa"],
    ),
    (
        "* ..",
        &[".", "..", "a", ".a", "..a", "aa", "aaa", "aaaa", ".aaa"],
    ),
    (" *..", &[]),
    ("..* ", &[".", "..", "..a", "..a.a"]),
    ("* .*.", &[" .a"]),
    ("a*.", &["..a", ".a", ".aaa", "a", "aa", "aaa", "aaaa"]),
    (
        "*a ",
        &[
            "..a", "..a.a", ".a", ".a..a", ".a.a", ".aaa", "a", "a..a", "a.a", "a.a.a", "aa",
            "aaa", "aaaa", " .a",
        ],
    ),
    ("*aa*", &[".aaa", "a.a.a", "aa", "aaa", "aaaa"]),
    ("aa*.", &[".aaa", "aa", "aaa", "aaaa"]),
    ("aa.*", &["aa"]),
    ("a a*.*", &[]),
    ("a\"*\"a", &["a..a", "a.a.a"]),
    ("aa*.*", &[".aaa", "a.a.a", "aa", "aaa", "aaaa"]),
    ("a ?.*", &[]),
    ("? a.*", &[]),
    ("a* a", &[]),
    (" *a", &[" .a"]),
    ("* *", &[" .a"]),
    ("a* .", &["a", ".a", "..a", "aa", "aaa", "aaaa", ".aaa"]),
    (" ?a", &[]),
    ("* .a", &[" .a"]),
    ("< .a", &[" .a"]),
    ("** .a", &[" .a"]),
    ("<< .a", &[" .a"]),
    ("aa? ", &["aa", "aaa"]),
    ("aa\"*", &["aa"]),
    (
        "*.a",
        &[
            "..a", "..a.a", ".a", ".a..a", ".a.a", "a..a", "a.a", "a.a.a", " .a",
        ],
    ),
    (
        "<.a",
        &[
            "..a", "..a.a", ".a", ".a..a", ".a.a", "a..a", "a.a", "a.a.a", " .a",
        ],
    ),
    ("<.<.<", &["..a", "..a.a", ".a..a", ".a.a", "a..a", "a.a.a"]),
    (
        "<.<.< ",
        &["..a", "..a.a", ".a..a", ".a.a", "a..a", "a.a.a"],
    ),
    (
        "<.<.",
        &[
            ".", "..", "..a", "..a.a", ".a", ".a..a", ".a.a", ".aaa", "a..a", "a.a", "a.a.a", " .a",
        ],
    ),
    ("< .<.", &[" .a"]),
    ("< .<. ", &[" .a"]),
    (
        "<.<. ",
        &[
            ".", "..", "..a", "..a.a", ".a", ".a..a", ".a.a", ".aaa", "a..a", "a.a", "a.a.a", " .a",
        ],
    ),
    (".<.<", &["..a", "..a.a", ".a..a", ".a.a"]),
    (
        "<.<",
        &[
            ".", "..", "..a", "..a.a", ".a", ".a..a", ".a.a", ".aaa", "a..a", "a.a", "a.a.a", " .a",
        ],
    ),
    (".<", &[".", "..", ".a", ".aaa"]),
    (
        "<.",
        &[".", "..", "a", ".a", "..a", "aa", "aaa", "aaaa", ".aaa"],
    ),
    (
        "<",
        &[".", "..", "..a", ".a", ".aaa", "a", "aa", "aaa", "aaaa"],
    ),
    ("<..<", &["..a", ".a..a", "a..a"]),
    (
        "<..",
        &[".", "..", "a", ".a", "..a", "aa", "aaa", "aaaa", ".aaa"],
    ),
    (".<.", &[".", "..", ".a", ".aaa"]),
    ("..<", &["..a"]),
    (
        "<<",
        &[
            ".", "..", "..a", "..a.a", ".a", ".a..a", ".a.a", ".aaa", "a", "a..a", "a.a", "a.a.a",
            "aa", "aaa", "aaaa", " .a",
        ],
    ),
    (
        "<<.",
        &[
            ".", "..", "..a", "..a.a", ".a", ".a..a", ".a.a", ".aaa", "a", "a..a", "a.a", "a.a.a",
            "aa", "aaa", "aaaa", " .a",
        ],
    ),
    (
        "<. ",
        &[".", "..", "..a", ".a", ".aaa", "a", "aa", "aaa", "aaaa"],
    ),
    (
        "< .",
        &[".", "..", "a", ".a", "..a", "aa", "aaa", "aaaa", ".aaa"],
    ),
    (
        "< . ",
        &[".", "..", "..a", ".a", ".aaa", "a", "aa", "aaa", "aaaa"],
    ),
    (
        "<.. ",
        &[".", "..", "..a", ".a", ".aaa", "a", "aa", "aaa", "aaaa"],
    ),
    (
        "<. .",
        &[".", "..", "a", ".a", "..a", "aa", "aaa", "aaaa", ".aaa"],
    ),
    (
        "< ..",
        &[".", "..", "a", ".a", "..a", "aa", "aaa", "aaaa", ".aaa"],
    ),
    (" <..", &[]),
    ("..< ", &["..a"]),
    ("?", &[".", "..", "a"]),
    ("?.", &[".", "..", "a"]),
    ("?. ", &[".", "..", "a"]),
    ("? .*", &[]),
    ("??.", &[".", "..", "a", "aa"]),
    ("??. ", &[".", "..", "a", "aa"]),
    ("???.", &[".", "..", "a", "aa", "aaa"]),
    ("?.??.", &[".", "..", ".a", "a", "a.a", " .a"]),
    (". ?", &[]),
    (">", &[".", "..", "a"]),
    (">.", &[".", "..", "a"]),
    (">. ", &[".", "..", "a"]),
    (">>.", &[".", "..", "a", "aa"]),
    (">>. ", &[".", "..", "a", "aa"]),
    (">>>.", &[".", "..", "a", "aa", "aaa"]),
    (">.>>.", &[".", "..", ".a", "a.a", " .a"]),
];

/// Every pattern of Wine's wildcard table lists exactly the names Windows does, the ones a
/// short name matches included (Wine: dlls/ntdll/unix/file.c append_entry matches the long
/// name, then the short one).
#[test]
fn find_first_file_wildcard_table() {
    in_own_process(
        concat!(module_path!(), "::find_first_file_wildcard_table"),
        || {
            let root = std::env::temp_dir().join(format!("winapi-wild-{}", std::process::id()));
            std::fs::create_dir_all(&root).unwrap();
            for f in WILD_FILES {
                std::fs::write(root.join(f), b"").unwrap();
            }
            std::env::set_current_dir(&root).unwrap();
            let mut wrong = Vec::new();
            for (pattern, want) in WILD_TABLE {
                let mut got: Vec<String> =
                    find_entries(pattern).into_iter().map(|e| e.name).collect();
                got.sort();
                let mut want: Vec<String> = want.iter().map(|s| s.to_string()).collect();
                want.sort();
                if got != want {
                    wrong.push(format!("{pattern:?}: got {got:?} want {want:?}"));
                }
            }
            let _ = std::fs::remove_dir_all(&root);
            // A match through the short name only is logged: Wine's hashed short name, not the
            // ~N name cAlternateFileName reports (find_short_wine.rs).
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(_, area, what, _)| *area == "kernel32"
                        && what.contains(
                            "FindFirstFile: a wildcard matches a name by Wine's hashed short name"
                        )),
                "{:?}",
                crate::faked::snapshot()
            );
            assert!(
                wrong.is_empty(),
                "{} patterns wrong:\n{}",
                wrong.len(),
                wrong.join("\n")
            );
        },
    );
}

/// MoveFileA onto a name with wildcards is ERROR_INVALID_NAME and makes nothing; the source
/// stays (kernel32 tests file.c test_MoveFileA 2148-2180, "wild?.*": Windows' NT result; Wine:
/// dlls/ntdll/unix/file.c refuses INVALID_NT_CHARS in the rename target). A missing source is
/// still reported first, ERROR_FILE_NOT_FOUND.
#[test]
fn move_file_onto_a_wildcard_name() {
    in_own_process(
        concat!(module_path!(), "::move_file_onto_a_wildcard_name"),
        || {
            let mut ctx = context();
            let dir = own_drive(&mut ctx, "move");
            std::fs::write(dir.join("TEMP").join("src.tmp"), b"x").unwrap();
            for to in ["wild?.*", "C:\\TEMP\\wild*.x", "a<b", "a|b", "a\"b"] {
                put_a(&mut ctx, NAME_AT, "src.tmp");
                put_a(&mut ctx, OTHER_AT, to);
                set_last_error(0xdead_beef);
                assert!(
                    !MoveFileA(&mut ctx, Ptr::new(NAME_AT), Ptr::new(OTHER_AT)),
                    "{to}"
                );
                assert_eq!(last_error(), ERROR_INVALID_NAME, "{to}");
            }
            let left: Vec<String> = std::fs::read_dir(dir.join("TEMP"))
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            assert_eq!(left, ["src.tmp"]);
            put_a(&mut ctx, NAME_AT, "missing.tmp");
            put_a(&mut ctx, OTHER_AT, "wild?.*");
            set_last_error(0xdead_beef);
            assert!(!MoveFileA(&mut ctx, Ptr::new(NAME_AT), Ptr::new(OTHER_AT)));
            assert_eq!(last_error(), ERROR_FILE_NOT_FOUND);
        },
    );
}

/// CreateFileA's errors for a name's shape (kernel32 tests file.c test_CreateFileA 1282-1412
/// and _lcreat "testfi/" 435-439, Windows' results): an existing directory with a trailing
/// backslash is ERROR_PATH_NOT_FOUND without FILE_FLAG_BACKUP_SEMANTICS (ERROR_ACCESS_DENIED
/// without the backslash) and opens with it; creating "testfi/" fails, ERROR_PATH_NOT_FOUND
/// (Wine's answer; Windows' ERROR_INVALID_NAME is accepted too) and makes nothing; a ':' inside
/// a directory component ("C:c:\\windows") is ERROR_INVALID_NAME.
#[test]
fn create_file_name_shapes() {
    in_own_process(concat!(module_path!(), "::create_file_name_shapes"), || {
        const BACKUP: u32 = 0x0200_0000;
        let mut ctx = context();
        let dir = own_drive(&mut ctx, "shapes");
        std::fs::create_dir_all(dir.join("TEMP").join("removeme")).unwrap();
        use CreationDisposition::*;
        assert_eq!(
            open(&mut ctx, "removeme", OPEN_EXISTING, 0x80),
            (false, ERROR_ACCESS_DENIED)
        );
        assert_eq!(
            open(&mut ctx, "removeme\\", OPEN_EXISTING, 0x80),
            (false, ERROR_PATH_NOT_FOUND)
        );
        assert_eq!(
            open(&mut ctx, "C:\\TEMP\\", OPEN_EXISTING, 0x80),
            (false, ERROR_PATH_NOT_FOUND)
        );
        assert!(open(&mut ctx, "removeme\\", OPEN_EXISTING, BACKUP).0);
        assert_eq!(
            open(&mut ctx, "testfi/", CREATE_ALWAYS, 0x80),
            (false, ERROR_PATH_NOT_FOUND)
        );
        assert_eq!(
            open(&mut ctx, "testfi\\", CREATE_NEW, 0x80),
            (false, ERROR_PATH_NOT_FOUND)
        );
        assert!(!dir.join("TEMP").join("testfi").exists());
        assert_eq!(
            open(&mut ctx, "C:c:\\windows", OPEN_EXISTING, 0x80),
            (false, ERROR_INVALID_NAME)
        );
        assert_eq!(
            open(&mut ctx, "C:\\TEMP\\x:y\\z", CREATE_ALWAYS, 0x80),
            (false, ERROR_INVALID_NAME)
        );
        // Not refused by shape: a drive, a \\?\ prefix, a plain file.
        assert_eq!(super::k32file3::name_refusal("\\\\?\\C:\\TEMP\\a"), None);
        assert_eq!(super::k32file3::name_refusal("C:\\TEMP\\a"), None);
        assert!(open(&mut ctx, "plain.tmp", CREATE_ALWAYS, 0x80).0);
    });
}

const FIND_AT: u32 = 0x3000;

/// FindFirstFileA(pattern) with the last error 0xdeadbeef before: the handle (None: failed, with
/// the last error), and the first entry's name and attributes.
fn find_first(
    ctx: &mut runtime::Context,
    pattern: &str,
) -> Result<(crate::HANDLE, String, u32), u32> {
    put_a(ctx, NAME_AT, pattern);
    set_last_error(0xdead_beef);
    let h = FindFirstFileA(ctx, Ptr::new(NAME_AT), Ptr::new(FIND_AT));
    if h.is_invalid() {
        return Err(last_error());
    }
    let attrs = ctx.memory.read::<u32>(FIND_AT);
    let name = ctx.memory.read_str(FIND_AT + 44).to_string();
    Ok((h, name, attrs))
}

/// FindFirstFile of a DOS device name lists the device: its name as spelled, archive, size 0;
/// FindNextFile then has nothing (ERROR_NO_MORE_FILES) and FindClose closes the search (kernel32
/// tests file.c test_FindFirstFileA 2870-2909, Windows' results; Wine: dlls/kernelbase/file.c
/// FindFirstFileExW, RtlIsDosDeviceName_U). In a missing directory: ERROR_PATH_NOT_FOUND.
#[test]
fn find_first_file_on_a_device() {
    in_own_process(
        concat!(module_path!(), "::find_first_file_on_a_device"),
        || {
            let mut ctx = context();
            let _dir = own_drive(&mut ctx, "device");
            for (pattern, name) in [
                ("C:\\nul", "nul"),
                ("lpt1", "lpt1"),
                ("C:\\TEMP\\Com3.txt", "Com3"),
                ("aux :", "aux"),
            ] {
                let (h, got, attrs) =
                    find_first(&mut ctx, pattern).unwrap_or_else(|e| panic!("{pattern}: {e}"));
                assert_eq!((got.as_str(), attrs), (name, 0x20), "{pattern}");
                assert_eq!(ctx.memory.read::<u32>(FIND_AT + 32), 0, "{pattern}: size");
                set_last_error(0xdead_beef);
                assert!(!FindNextFileA(&mut ctx, h, Ptr::new(FIND_AT)), "{pattern}");
                assert_eq!(last_error(), 18, "{pattern}"); // ERROR_NO_MORE_FILES
                assert!(FindClose(&mut ctx, h), "{pattern}");
            }
            assert_eq!(
                find_first(&mut ctx, "C:\\nothere\\nul").err(),
                Some(ERROR_PATH_NOT_FOUND)
            );
            // Not devices: COM0, a longer name, a wildcard last component.
            for p in ["com0", "nul1", "C:\\nul\\*", "\\\\server\\share\\nul"] {
                assert_eq!(super::k32file3::dos_device(p), None, "{p}");
            }
            assert_eq!(super::k32file3::dos_device("\\\\.\\CON"), Some((4, 3)));
            assert_eq!(super::k32file3::dos_device("C:conout$"), Some((2, 7)));
        },
    );
}

/// FindFirstFile's error when nothing is found: ERROR_FILE_NOT_FOUND in an existing directory,
/// ERROR_PATH_NOT_FOUND in a missing one (with or without a mask, relative too),
/// ERROR_DIRECTORY when the directory part is a file (kernel32 tests file.c test_FindFirstFileA
/// 2812-2868, Windows' results; Wine: dlls/kernelbase/file.c FindFirstFileExW opens the
/// directory first).
#[test]
fn find_first_file_errors() {
    in_own_process(concat!(module_path!(), "::find_first_file_errors"), || {
        let mut ctx = context();
        let dir = own_drive(&mut ctx, "finderr");
        std::fs::write(dir.join("TEMP").join("plain.txt"), b"x").unwrap();
        for (pattern, err) in [
            ("C:\\TEMP\\nothere.txt", ERROR_FILE_NOT_FOUND),
            ("C:\\TEMP\\foo\\", ERROR_PATH_NOT_FOUND),
            ("C:\\TEMP\\foo", ERROR_FILE_NOT_FOUND),
            ("C:\\TEMP\\foo\\bar.txt", ERROR_PATH_NOT_FOUND),
            ("C:\\TEMP\\foo\\*.*", ERROR_PATH_NOT_FOUND),
            ("foo\\bar.txt", ERROR_PATH_NOT_FOUND),
            ("C:\\TEMP\\plain.txt\\*", 267), // ERROR_DIRECTORY
        ] {
            assert_eq!(find_first(&mut ctx, pattern).err(), Some(err), "{pattern}");
        }
    });
}

/// CreateFileMapping of an empty file with no size is ERROR_FILE_INVALID; a size past the
/// file's end beyond 2^54 bytes is ERROR_NOT_ENOUGH_MEMORY; both NULL (kernel32 tests file.c
/// test_MapFile 3266-3276; Wine: server/mapping.c create_mapping).
#[test]
fn file_mapping_size_refusals() {
    in_own_process(
        concat!(module_path!(), "::file_mapping_size_refusals"),
        || {
            let mut ctx = context();
            let _dir = own_drive(&mut ctx, "mapsize");
            put_a(&mut ctx, NAME_AT, "empty.tmp");
            let h = CreateFileA(
                &mut ctx,
                Ptr::new(NAME_AT),
                GENERIC_READ | GENERIC_WRITE,
                0,
                Ptr::new(0),
                Ok(CreationDisposition::CREATE_ALWAYS),
                0x80,
                0,
            );
            assert!(!h.is_invalid());
            const PAGE_READWRITE: u32 = 4;
            for (high, low, err) in [(0, 0, 1006), (0x800_0000, 0x1_0000, 8)] {
                set_last_error(0xdead_beef);
                let m = CreateFileMappingA(&mut ctx, h, 0, PAGE_READWRITE, high, low, 0);
                assert!(m.is_null(), "{high:#x}:{low:#x}");
                assert_eq!(last_error(), err, "{high:#x}:{low:#x}");
            }
            // A size the file can grow to still maps.
            let m = CreateFileMappingA(&mut ctx, h, 0, PAGE_READWRITE, 0, 0x1000, 0);
            assert!(!m.is_null());
            assert!(CloseHandle(&mut ctx, m));
            assert!(CloseHandle(&mut ctx, h));
        },
    );
}
