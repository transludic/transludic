//! The ntdll string, path and file functions Wine's kernel32 tests file.c looks up by name
//! (get_nt_pathW, test__lcreat: issue 1405, where file.c jumped to a NULL
//! RtlAnsiStringToUnicodeString).
// Expected values: Wine's dlls/kernel32/tests/file.c test__lcreat (360-391, Windows' results,
// the todo_wine FILE_OPEN_IF row included), dlls/ntdll/tests/path.c
// test_RtlDosPathNameToNtPathName_U's table, and for the string functions the UNICODE_STRING
// layout of dlls/ntdll/rtlstr.c RtlAnsiStringToUnicodeString / RtlFreeUnicodeString.
use super::*;
use crate::kernel32::{CloseHandle, CreationDisposition, init_state, lock};
use crate::test_util::{context, in_own_process};

const STATUS_ACCESS_DENIED: u32 = 0xc000_0022;
const STATUS_CANNOT_DELETE: u32 = 0xc000_0121;
const STATUS_NOT_A_DIRECTORY: u32 = 0xc000_0103;
const STATUS_INVALID_PARAMETER: u32 = 0xc000_000d;
const STATUS_OBJECT_NAME_COLLISION: u32 = 0xc000_0035;
const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const DELETE: u32 = 0x1_0000;
const SYNC: u32 = 0x10_0000; // SYNCHRONIZE
const SHARE_ALL: u32 = 7;
const FILE_OPEN: u32 = 1;
const FILE_CREATE: u32 = 2;
const FILE_OPEN_IF: u32 = 3;
const FILE_DIRECTORY_FILE: u32 = 0x1;
const FILE_NON_DIRECTORY_FILE: u32 = 0x40;
const FILE_DELETE_ON_CLOSE: u32 = 0x1000;

fn setup() -> Context {
    let ctx = context();
    init_state(0x40_0000, 0..0);
    lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
    ctx
}

fn put_a(ctx: &mut Context, addr: u32, s: &str) {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

fn put_w(ctx: &mut Context, addr: u32, s: &str) {
    for (i, u) in s.encode_utf16().chain([0]).enumerate() {
        ctx.memory.write::<u16>(addr + 2 * i as u32, u);
    }
}

/// The UNICODE_STRING at `us`: (Length, MaximumLength, text up to Length).
fn read_us(ctx: &Context, us: u32) -> (u16, u16, String) {
    let len = ctx.memory.read::<u16>(us);
    let max = ctx.memory.read::<u16>(us + 2);
    let buf = ctx.memory.read::<u32>(us + 4);
    let units: Vec<u16> = (0..u32::from(len) / 2)
        .map(|i| ctx.memory.read::<u16>(buf + 2 * i))
        .collect();
    (len, max, String::from_utf16_lossy(&units))
}

/// file.c binds these four with GetProcAddress(ntdll) and calls them unchecked (file.c:90-94,
/// 286-292, 368): each has to be a builtin export, or the call jumps to 0 (issue 1405).
#[test]
fn file_c_ntdll_imports_are_builtins() {
    for name in [
        "RtlAnsiStringToUnicodeString",
        "RtlDosPathNameToNtPathName_U",
        "RtlFreeUnicodeString",
        "NtCreateFile",
    ] {
        let key = format!("ntdll::{name}");
        assert!(
            crate::BUILTIN_TABLE.iter().any(|(n, _)| *n == key),
            "{key} isn't a builtin"
        );
    }
}

/// RtlAnsiStringToUnicodeString: Length is the UTF-16 size without the NUL, an allocated
/// buffer's MaximumLength the size with it, and the text NUL-terminated; a caller's buffer
/// too small for text and NUL is STATUS_BUFFER_OVERFLOW (Length already set).
/// RtlFreeUnicodeString then zeroes the string.
#[test]
fn ansi_to_unicode_and_free() {
    in_own_process(
        concat!(module_path!(), "::ansi_to_unicode_and_free"),
        || {
            let mut ctx = setup();
            let (text, ansi, uni) = (0x1000, 0x1100, 0x1200);
            put_a(&mut ctx, text, "C:\\tst.tmp");
            RtlInitAnsiString(&mut ctx, ansi, text);
            assert_eq!(
                RtlAnsiStringToUnicodeString(&mut ctx, uni, ansi, 1),
                STATUS_SUCCESS
            );
            assert_eq!(read_us(&ctx, uni), (20, 22, "C:\\tst.tmp".to_string()));
            let buf = ctx.memory.read::<u32>(uni + 4);
            assert_eq!(ctx.memory.read::<u16>(buf + 20), 0, "NUL-terminated");
            RtlFreeUnicodeString(&mut ctx, uni);
            assert_eq!(ctx.memory.read::<u32>(uni), 0);
            assert_eq!(ctx.memory.read::<u32>(uni + 4), 0);

            // The caller's own buffer: 20 bytes hold the text but not its NUL.
            ctx.memory.write::<u16>(uni, 0);
            ctx.memory.write::<u16>(uni + 2, 20);
            ctx.memory.write::<u32>(uni + 4, 0x1400);
            assert_eq!(
                RtlAnsiStringToUnicodeString(&mut ctx, uni, ansi, 0),
                STATUS_BUFFER_OVERFLOW
            );
            assert_eq!(ctx.memory.read::<u16>(uni), 20);
            ctx.memory.write::<u16>(uni + 2, 22);
            assert_eq!(
                RtlAnsiStringToUnicodeString(&mut ctx, uni, ansi, 0),
                STATUS_SUCCESS
            );
            assert_eq!(read_us(&ctx, uni), (20, 22, "C:\\tst.tmp".to_string()));
        },
    );
}

/// Rows of ntdll's path.c test_RtlDosPathNameToNtPathName_U table that don't depend on the
/// current directory: (DOS path, NT path, file part offset in characters or -1 for NULL), and
/// its error paths (NULL, "").
#[test]
fn dos_path_to_nt_path() {
    in_own_process(concat!(module_path!(), "::dos_path_to_nt_path"), || {
        let mut ctx = setup();
        let (dos, nt, part) = (0x1000, 0x1400, 0x1410);
        for (path, want, offset) in [
            ("c:\\", "\\??\\c:\\", -1),
            ("c:/foo", "\\??\\c:\\foo", 7),
            ("c:/foo.", "\\??\\c:\\foo", 7),
            ("c:/foo/", "\\??\\c:\\foo\\", -1),
            ("C:/foo/bar", "\\??\\C:\\foo\\bar", 11),
            ("c:/foo/../bar", "\\??\\c:\\bar", 7),
            ("\\\\foo", "\\??\\UNC\\foo", -1),
            ("//foo/", "\\??\\UNC\\foo\\", -1),
            ("//", "\\??\\UNC\\", -1),
            ("//./foo/bar", "\\??\\foo\\bar", 8),
            ("\\\\.\\foo", "\\??\\foo", 4),
            ("//?/foo/bar", "\\??\\foo\\bar", 8),
            ("\\\\?\\foo/", "\\??\\foo/", 4),
            ("\\\\?\\/", "\\??\\/", 4),
            // path.c 497-501, 526-537: local-device paths, collapsed.
            ("//.", "\\??\\", -1),
            ("//./", "\\??\\", -1),
            ("//.//", "\\??\\", -1),
            ("//./foo/", "\\??\\foo\\", -1),
            ("//./foo/.", "\\??\\foo", 4),
            ("//./foo/..", "\\??\\", -1),
            ("//./foo. . ", "\\??\\foo", 4),
            ("//?/foo. . ", "\\??\\foo", 4),
            ("\\\\.", "\\??\\", -1),
            ("\\\\.\\", "\\??\\", -1),
            ("\\\\.\\/", "\\??\\", -1),
            ("\\\\.\\foo/", "\\??\\foo\\", -1),
            ("\\\\.\\foo/bar", "\\??\\foo\\bar", 8),
            ("\\\\.\\foo/.", "\\??\\foo", 4),
            ("\\\\.\\foo/..", "\\??\\", -1),
            ("\\\\.\\foo. . ", "\\??\\foo", 4),
            ("\\\\.\\CONIN$", "\\??\\CONIN$", 4),
            ("\\\\?", "\\??\\", -1),
            ("\\\\?\\", "\\??\\", -1),
        ] {
            put_w(&mut ctx, dos, path);
            ctx.memory.write::<u32>(part, 0xdead_beef);
            assert!(
                RtlDosPathNameToNtPathName_U(&mut ctx, dos, nt, part, 0),
                "{path}"
            );
            let (len, max, text) = read_us(&ctx, nt);
            assert_eq!(text, want, "{path}");
            assert_eq!(usize::from(len), 2 * want.encode_utf16().count(), "{path}");
            assert!(max >= len + 2, "{path}");
            let buf = ctx.memory.read::<u32>(nt + 4);
            let got = ctx.memory.read::<u32>(part);
            let want_part = if offset < 0 {
                0
            } else {
                buf + 2 * offset as u32
            };
            assert_eq!(got, want_part, "{path}: file part");
            RtlFreeUnicodeString(&mut ctx, nt);
        }
        assert!(!RtlDosPathNameToNtPathName_U(&mut ctx, 0, nt, part, 0));
        put_w(&mut ctx, dos, "");
        assert!(!RtlDosPathNameToNtPathName_U(&mut ctx, dos, nt, part, 0));
        put_w(&mut ctx, dos, " "); // path.c 580
        assert!(!RtlDosPathNameToNtPathName_U(&mut ctx, dos, nt, part, 0));
    });
}

/// A DOS device name isn't modelled (path.c 493-497: "\\windows\\nul" is "\\??\\nul"): the
/// faked registry says so.
#[test]
fn dos_device_names_are_faked() {
    in_own_process(
        concat!(module_path!(), "::dos_device_names_are_faked"),
        || {
            let mut ctx = setup();
            let (dos, nt) = (0x1000, 0x1400);
            put_w(&mut ctx, dos, "C:\\windows\\nul");
            assert!(RtlDosPathNameToNtPathName_U(&mut ctx, dos, nt, 0, 0));
            RtlFreeUnicodeString(&mut ctx, nt);
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(_, area, what, _)| *area == "ntdll" && what.contains("DOS device name")),
                "{:?}",
                crate::faked::snapshot()
            );
        },
    );
}

/// Wine: dlls/ntdll/rtlstr.c RtlAnsiStringToUnicodeString 572-575: with doalloc, MaximumLength
/// and Buffer are stored before the allocation is checked, so a failed one leaves Buffer NULL
/// (STATUS_NO_MEMORY) for RtlFreeUnicodeString; doalloc is a BOOLEAN, only its low byte counts
/// (0x100 is FALSE: the caller's buffer).
#[test]
fn ansi_to_unicode_alloc_failure_and_boolean() {
    in_own_process(
        concat!(
            module_path!(),
            "::ansi_to_unicode_alloc_failure_and_boolean"
        ),
        || {
            let mut ctx = setup();
            let (text, ansi, uni) = (0x2000u32, 0x1100, 0x1200);
            // 0x5000 characters: 0xa002 bytes with the NUL, more than the 32 KB process heap holds.
            for i in 0..0x5000u32 {
                ctx.memory.write::<u8>(text + i, b'a');
            }
            ctx.memory.write::<u8>(text + 0x5000, 0);
            RtlInitAnsiString(&mut ctx, ansi, text);
            ctx.memory.write::<u16>(uni + 2, 0x1234);
            ctx.memory.write::<u32>(uni + 4, 0xdead_beef);
            assert_eq!(
                RtlAnsiStringToUnicodeString(&mut ctx, uni, ansi, 1),
                STATUS_NO_MEMORY
            );
            assert_eq!(ctx.memory.read::<u16>(uni), 0xa000);
            assert_eq!(ctx.memory.read::<u16>(uni + 2), 0xa002);
            assert_eq!(ctx.memory.read::<u32>(uni + 4), 0, "Buffer NULL");
            RtlFreeUnicodeString(&mut ctx, uni); // frees nothing

            put_a(&mut ctx, text, "C:\\tst.tmp");
            RtlInitAnsiString(&mut ctx, ansi, text);
            ctx.memory.write::<u16>(uni + 2, 22);
            ctx.memory.write::<u32>(uni + 4, 0x1400);
            assert_eq!(
                RtlAnsiStringToUnicodeString(&mut ctx, uni, ansi, 0x100),
                STATUS_SUCCESS
            );
            assert_eq!(
                ctx.memory.read::<u32>(uni + 4),
                0x1400,
                "the caller's buffer"
            );
            assert_eq!(read_us(&ctx, uni), (20, 22, "C:\\tst.tmp".to_string()));
        },
    );
}

/// NtCreateFile on the NT name of `file`, OBJ_CASE_INSENSITIVE as file.c's: (status, handle,
/// IO_STATUS_BLOCK.Information).
fn nt_open(
    ctx: &mut Context,
    file: &str,
    access: u32,
    disposition: u32,
    options: u32,
) -> (u32, u32, u32) {
    let (dos, nt, attr, io, handle) = (0x1000, 0x1400, 0x1500, 0x1540, 0x1580);
    put_w(ctx, dos, file);
    assert!(RtlDosPathNameToNtPathName_U(ctx, dos, nt, 0, 0));
    for (off, v) in [(0, 24), (4, 0), (8, nt), (12, 0x40), (16, 0), (20, 0)] {
        ctx.memory.write::<u32>(attr + off, v);
    }
    ctx.memory.write::<u32>(handle, 0xdead_beef);
    ctx.memory.write::<u32>(io + 4, 0xdead_beef);
    let status = NtCreateFile(
        ctx,
        handle,
        access,
        attr,
        io,
        0,
        0,
        SHARE_ALL,
        disposition,
        options,
        0,
        0,
    );
    RtlFreeUnicodeString(ctx, nt);
    (
        status,
        ctx.memory.read::<u32>(handle),
        ctx.memory.read::<u32>(io + 4),
    )
}

/// file.c test__lcreat 360-391: a read-only file (here made by CreateFileA with
/// FILE_ATTRIBUTE_READONLY, as _lcreat(name, 1) makes it) refuses write access
/// (STATUS_ACCESS_DENIED), delete-on-close (STATUS_CANNOT_DELETE, FILE_OPEN_IF too on Windows)
/// and FILE_DIRECTORY_FILE (STATUS_NOT_A_DIRECTORY, before the delete check), and stays.
/// Then the plain cases: FILE_OPEN of it is FILE_OPENED, FILE_CREATE of a new name
/// FILE_CREATED and of an existing one STATUS_OBJECT_NAME_COLLISION; no OBJECT_ATTRIBUTES is
/// STATUS_INVALID_PARAMETER (Wine: dlls/ntdll/unix/file.c NtCreateFile).
#[test]
fn nt_create_file_lcreat_rows() {
    in_own_process(
        concat!(module_path!(), "::nt_create_file_lcreat_rows"),
        || {
            let dir = std::env::temp_dir().join(format!("winapi-ntcreate-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            std::env::set_current_dir(&dir).unwrap();
            let mut ctx = setup();
            let file = crate::kernel32::full_path("tst.tmp");
            put_a(&mut ctx, 0x1800, &file);
            let h = crate::kernel32::CreateFileA(
                &mut ctx,
                crate::Ptr::new(0x1800),
                GENERIC_WRITE,
                0,
                crate::Ptr::new(0),
                Ok(CreationDisposition::CREATE_NEW),
                1, // FILE_ATTRIBUTE_READONLY
                0,
            );
            assert!(!h.is_invalid());
            assert!(CloseHandle(&mut ctx, h));

            let rw = GENERIC_READ | GENERIC_WRITE | DELETE;
            let doc = FILE_DELETE_ON_CLOSE | FILE_NON_DIRECTORY_FILE;
            let rows = [
                (rw, FILE_OPEN, doc, STATUS_ACCESS_DENIED),
                (DELETE, FILE_OPEN, doc, STATUS_CANNOT_DELETE),
                (
                    DELETE,
                    FILE_OPEN,
                    FILE_DELETE_ON_CLOSE | FILE_DIRECTORY_FILE,
                    STATUS_NOT_A_DIRECTORY,
                ),
                (DELETE, FILE_OPEN_IF, doc, STATUS_CANNOT_DELETE),
            ];
            for (access, disposition, options, want) in rows {
                let (status, _, _) = nt_open(&mut ctx, &file, access, disposition, options);
                assert_eq!(status, want, "{access:#x} {disposition} {options:#x}");
                assert!(dir.join("tst.tmp").exists(), "file was deleted");
            }

            // FILE_SYNCHRONOUS_IO_NONALERT (0x20) without SYNCHRONIZE.
            let (status, _, _) = nt_open(&mut ctx, &file, GENERIC_READ, FILE_OPEN, 0x20);
            assert_eq!(status, STATUS_INVALID_PARAMETER);
            let (status, h, info) = nt_open(&mut ctx, &file, GENERIC_READ | SYNC, FILE_OPEN, 0x20);
            assert_eq!((status, info), (STATUS_SUCCESS, 1)); // FILE_OPENED
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(h)));
            let other = crate::kernel32::full_path("new.tmp");
            let (status, h, info) =
                nt_open(&mut ctx, &other, GENERIC_WRITE | SYNC, FILE_CREATE, 0x20);
            assert_eq!((status, info), (STATUS_SUCCESS, 2)); // FILE_CREATED
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(h)));
            assert!(dir.join("new.tmp").exists());
            let (status, _, _) = nt_open(&mut ctx, &other, GENERIC_WRITE | SYNC, FILE_CREATE, 0x20);
            assert_eq!(status, STATUS_OBJECT_NAME_COLLISION);
            // No FILE_SYNCHRONOUS_IO_*: an overlapped handle.
            let (status, h, _) = nt_open(&mut ctx, &other, GENERIC_READ, FILE_OPEN, 0);
            assert_eq!(status, STATUS_SUCCESS);
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(h)));
            assert_eq!(
                NtCreateFile(
                    &mut ctx,
                    0x1580,
                    GENERIC_READ,
                    0,
                    0x1540,
                    0,
                    0,
                    7,
                    1,
                    0,
                    0,
                    0
                ),
                STATUS_INVALID_PARAMETER
            );
            std::env::set_current_dir(std::env::temp_dir()).unwrap();
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}

/// Wine's NtCreateFile and open_fd on the rows the round-1 review named:
/// - *handle is 0 on any failure (unix/file.c NtCreateFile: `*handle = 0` first), and the
///   IO_STATUS_BLOCK's Information is left alone (`done:` stores only Status);
/// - FILE_DELETE_ON_CLOSE without DELETE access is STATUS_INVALID_PARAMETER and the file stays
///   (server/fd.c open_fd's first check);
/// - FILE_DIRECTORY_FILE with FILE_SUPERSEDE, FILE_OVERWRITE or FILE_OVERWRITE_IF is
///   STATUS_INVALID_PARAMETER (open_fd);
/// - a directory opens without FILE_DIRECTORY_FILE (open_fd's open_file_or_dir): FILE_OPENED;
/// - FILE_OVERWRITE truncates with read access alone (open_fd adds FILE_WRITE_DATA):
///   FILE_OVERWRITTEN, the file empty;
/// - "\??\foo" names a DOS device "foo", not a file of the current directory
///   (nt_to_unix_file_name_no_root -> get_dos_device: STATUS_OBJECT_NAME_NOT_FOUND).
#[test]
fn nt_create_file_review_rows() {
    in_own_process(
        concat!(module_path!(), "::nt_create_file_review_rows"),
        || {
            let dir = std::env::temp_dir().join(format!("winapi-ntcreate2-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("sub")).unwrap();
            std::fs::write(dir.join("foo"), b"0123456789").unwrap();
            std::env::set_current_dir(&dir).unwrap();
            let mut ctx = setup();
            let file = crate::kernel32::full_path("foo");
            let sub = crate::kernel32::full_path("sub");
            let read = GENERIC_READ | SYNC;
            let doc = FILE_DELETE_ON_CLOSE | 0x20;
            assert_eq!(
                nt_open(&mut ctx, &file, read, FILE_OPEN, doc),
                (STATUS_INVALID_PARAMETER, 0, 0xdead_beef)
            );
            assert!(dir.join("foo").exists(), "kept");
            // A missing name is not found first (NtCreateFile's name lookup, before open_fd).
            let missing = crate::kernel32::full_path("missing");
            assert_eq!(
                nt_open(&mut ctx, &missing, read, FILE_OPEN, doc).0,
                0xc000_0034 // STATUS_OBJECT_NAME_NOT_FOUND
            );
            assert_eq!(
                nt_open(&mut ctx, &missing, read, 4, FILE_DIRECTORY_FILE | 0x20).0,
                0xc000_0034
            );
            for disposition in [0, 4, 5] {
                assert_eq!(
                    nt_open(
                        &mut ctx,
                        &sub,
                        read,
                        disposition,
                        FILE_DIRECTORY_FILE | 0x20
                    ),
                    (STATUS_INVALID_PARAMETER, 0, 0xdead_beef),
                    "disposition {disposition}"
                );
            }
            let (status, h, info) = nt_open(&mut ctx, &sub, read, FILE_OPEN, 0x20);
            assert_eq!(
                (status, info),
                (STATUS_SUCCESS, 1),
                "a directory, options 0"
            );
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(h)));
            let (status, h, info) = nt_open(&mut ctx, &file, read, 4, 0x20); // FILE_OVERWRITE
            assert_eq!((status, info), (STATUS_SUCCESS, 3)); // FILE_OVERWRITTEN
            assert!(CloseHandle(&mut ctx, crate::HANDLE::from_raw(h)));
            assert_eq!(std::fs::metadata(dir.join("foo")).unwrap().len(), 0);
            // "\??\foo", by its NT name.
            let (nt, attr, io, handle) = (0x1400u32, 0x1500u32, 0x1540u32, 0x1580u32);
            put_w(&mut ctx, 0x1600, "\\??\\foo");
            ctx.memory.write::<u16>(nt, 14);
            ctx.memory.write::<u16>(nt + 2, 16);
            ctx.memory.write::<u32>(nt + 4, 0x1600);
            for (off, v) in [(0, 24), (4, 0), (8, nt), (12, 0x40), (16, 0), (20, 0)] {
                ctx.memory.write::<u32>(attr + off, v);
            }
            ctx.memory.write::<u32>(handle, 0xdead_beef);
            let status = NtCreateFile(
                &mut ctx, handle, read, attr, io, 0, 0, SHARE_ALL, FILE_OPEN, 0x20, 0, 0,
            );
            assert_eq!(status, 0xc000_0034); // STATUS_OBJECT_NAME_NOT_FOUND
            assert_eq!(ctx.memory.read::<u32>(handle), 0);
            std::env::set_current_dir(std::env::temp_dir()).unwrap();
            let _ = std::fs::remove_dir_all(&dir);
        },
    );
}
