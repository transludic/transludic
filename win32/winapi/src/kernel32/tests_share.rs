//! CreateFile share modes (issue 1387): an open whose access the file's other open handles don't
//! share, or whose share mode doesn't allow their access, fails with ERROR_SHARING_VIOLATION.
//! A topic module of its own.

use super::*;
use crate::Ptr;
use crate::test_util::{context, in_own_process};

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const GENERIC_EXECUTE: u32 = 0x2000_0000;
const GENERIC_ALL: u32 = 0x1000_0000;
const FILE_READ_DATA: u32 = 0x1;
const FILE_WRITE_DATA: u32 = 0x2;
const FILE_APPEND_DATA: u32 = 0x4;
const FILE_READ_EA: u32 = 0x8;
const FILE_WRITE_EA: u32 = 0x10;
const FILE_EXECUTE: u32 = 0x20;
const FILE_DELETE_CHILD: u32 = 0x40;
const FILE_READ_ATTRIBUTES: u32 = 0x80;
const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
const DELETE: u32 = 0x1_0000;
const FILE_SHARE_READ: u32 = 1;
const FILE_SHARE_WRITE: u32 = 2;
const FILE_SHARE_DELETE: u32 = 4;
const ERROR_SHARING_VIOLATION: u32 = 32;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &[u8]) {
    for (i, &b) in s.iter().enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
}

/// A fresh directory made the current one, holding `share.dat` ("hello").
fn tree(tag: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("winapi-share-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("share.dat"), b"hello").unwrap();
    std::env::set_current_dir(&root).unwrap();
    root
}

fn open(
    ctx: &mut runtime::Context,
    name: &str,
    access: u32,
    share: u32,
    disp: CreationDisposition,
) -> crate::HANDLE {
    put_a(ctx, 0x2000, format!("{name}\0").as_bytes());
    set_last_error(0xdead_beef);
    CreateFileA(
        ctx,
        Ptr::new(0x2000),
        access,
        share,
        Ptr::new(0),
        Ok(disp),
        0x80,
        0,
    )
}

fn setup() -> runtime::Context {
    let ctx = context();
    init_state(0x40_0000, 0..0);
    lock().process_heap = crate::heap::Heap::new(0x8000, 0x8000);
    ctx
}

// Wine: dlls/kernel32/tests/file.c map_file_access, is_sharing_compatible (2530-2556): the
// expected outcome of each pair of opens (test expectations from Wine's tests: attribution only).
fn map_file_access(mut access: u32) -> u32 {
    if access & GENERIC_READ != 0 {
        access |= 0x12_0089; // FILE_GENERIC_READ
    }
    if access & GENERIC_WRITE != 0 {
        access |= 0x12_0116; // FILE_GENERIC_WRITE
    }
    if access & GENERIC_EXECUTE != 0 {
        access |= 0x12_00a0; // FILE_GENERIC_EXECUTE
    }
    if access & GENERIC_ALL != 0 {
        access |= 0x1f_01ff; // FILE_ALL_ACCESS
    }
    access & !(GENERIC_READ | GENERIC_WRITE | GENERIC_EXECUTE | GENERIC_ALL)
}

fn is_sharing_compatible(a1: u32, mut s1: u32, a2: u32, mut s2: u32) -> bool {
    let mask = FILE_READ_DATA | FILE_WRITE_DATA | FILE_APPEND_DATA | FILE_EXECUTE | DELETE;
    let a1 = map_file_access(a1) & mask;
    let a2 = map_file_access(a2) & mask;
    let all = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    if a1 == 0 {
        s1 = all;
    }
    if a2 == 0 {
        s2 = all;
    }
    let refuses = |a: u32, s: u32| {
        (a & (FILE_READ_DATA | FILE_EXECUTE) != 0 && s & FILE_SHARE_READ == 0)
            || (a & (FILE_WRITE_DATA | FILE_APPEND_DATA) != 0 && s & FILE_SHARE_WRITE == 0)
            || (a & DELETE != 0 && s & FILE_SHARE_DELETE == 0)
    };
    !refuses(a1, s2) && !refuses(a2, s1)
}

/// Wine's kernel32 tests file.c test_file_sharing (2567-2640): every pair of OPEN_EXISTING opens
/// of one file, over its access and sharing modes, succeeds (last error 0) exactly when
/// is_sharing_compatible says so, and fails with ERROR_SHARING_VIOLATION otherwise.
#[test]
fn wine_file_sharing_matrix() {
    in_own_process(
        concat!(module_path!(), "::wine_file_sharing_matrix"),
        || {
            let root = tree("matrix");
            let mut ctx = setup();
            let access_modes = [
                0,
                GENERIC_READ,
                GENERIC_WRITE,
                GENERIC_READ | GENERIC_WRITE,
                DELETE,
                GENERIC_READ | DELETE,
                GENERIC_WRITE | DELETE,
                GENERIC_READ | GENERIC_WRITE | DELETE,
                GENERIC_EXECUTE,
                GENERIC_EXECUTE | DELETE,
                FILE_READ_DATA,
                FILE_WRITE_DATA,
                FILE_APPEND_DATA,
                FILE_READ_EA,
                FILE_WRITE_EA,
                FILE_READ_DATA | FILE_EXECUTE,
                FILE_WRITE_DATA | FILE_EXECUTE,
                FILE_APPEND_DATA | FILE_EXECUTE,
                FILE_READ_EA | FILE_EXECUTE,
                FILE_WRITE_EA | FILE_EXECUTE,
                FILE_EXECUTE,
                FILE_DELETE_CHILD,
                FILE_READ_ATTRIBUTES,
                FILE_WRITE_ATTRIBUTES,
            ];
            let sharing_modes = 0..8u32;
            let mut wrong = Vec::new();
            for &a1 in &access_modes {
                for s1 in sharing_modes.clone() {
                    let h = open(
                        &mut ctx,
                        "share.dat",
                        a1,
                        s1,
                        CreationDisposition::OPEN_EXISTING,
                    );
                    assert!(!h.is_invalid(), "first open {a1:#x}/{s1}");
                    for &a2 in &access_modes {
                        for s2 in sharing_modes.clone() {
                            let h2 = open(
                                &mut ctx,
                                "share.dat",
                                a2,
                                s2,
                                CreationDisposition::OPEN_EXISTING,
                            );
                            let err = last_error();
                            let want_ok = is_sharing_compatible(a1, s1, a2, s2);
                            let got = (!h2.is_invalid(), err);
                            let want = if want_ok {
                                (true, 0)
                            } else {
                                (false, ERROR_SHARING_VIOLATION)
                            };
                            if got != want {
                                wrong.push(format!("{a1:#x}/{s1} then {a2:#x}/{s2}: {got:?}"));
                            }
                            if !h2.is_invalid() {
                                CloseHandle(&mut ctx, h2);
                            }
                        }
                    }
                    CloseHandle(&mut ctx, h);
                }
            }
            let n = wrong.len();
            wrong.truncate(8);
            assert!(n == 0, "{n} wrong pairs, first: {wrong:#?}");
            std::env::set_current_dir(std::env::temp_dir()).unwrap();
            let _ = std::fs::remove_dir_all(root);
        },
    );
}

/// A refused CREATE_ALWAYS or TRUNCATE_EXISTING leaves the file as it was (the share check comes
/// before the overwrite); the name matches whatever its case; after the exclusive handle closes,
/// the file opens again. winmm's mmio.c:526 (mmioOpen MMIO_EXCLUSIVE, then CreateFile) is this.
#[test]
fn exclusive_open_blocks_others_until_closed() {
    in_own_process(
        concat!(
            module_path!(),
            "::exclusive_open_blocks_others_until_closed"
        ),
        || {
            let root = tree("excl");
            let mut ctx = setup();
            let h = open(
                &mut ctx,
                "share.dat",
                GENERIC_READ | GENERIC_WRITE,
                0,
                CreationDisposition::OPEN_EXISTING,
            );
            assert!(!h.is_invalid());
            for (name, access, disp) in [
                (
                    "share.dat",
                    GENERIC_READ,
                    CreationDisposition::OPEN_EXISTING,
                ),
                (
                    "SHARE.DAT",
                    GENERIC_READ,
                    CreationDisposition::OPEN_EXISTING,
                ),
                (
                    "share.dat",
                    GENERIC_WRITE,
                    CreationDisposition::CREATE_ALWAYS,
                ),
                (
                    "share.dat",
                    GENERIC_WRITE,
                    CreationDisposition::TRUNCATE_EXISTING,
                ),
                ("share.dat", GENERIC_READ, CreationDisposition::OPEN_ALWAYS),
            ] {
                let what = format!("{name} {disp:?}");
                let h2 = open(&mut ctx, name, access, 7, disp);
                assert!(h2.is_invalid(), "{what} opened");
                assert_eq!(last_error(), ERROR_SHARING_VIOLATION);
            }
            assert_eq!(std::fs::read(root.join("share.dat")).unwrap(), b"hello");
            // CREATE_NEW reports the existing file first.
            let h2 = open(
                &mut ctx,
                "share.dat",
                GENERIC_WRITE,
                7,
                CreationDisposition::CREATE_NEW,
            );
            assert!(h2.is_invalid());
            assert_eq!(last_error(), 80); // ERROR_FILE_EXISTS
            assert!(CloseHandle(&mut ctx, h));
            let h2 = open(
                &mut ctx,
                "share.dat",
                GENERIC_READ,
                0,
                CreationDisposition::OPEN_EXISTING,
            );
            assert!(!h2.is_invalid());
            assert!(CloseHandle(&mut ctx, h2));
            std::env::set_current_dir(std::env::temp_dir()).unwrap();
            let _ = std::fs::remove_dir_all(root);
        },
    );
}

/// A handle DuplicateHandle copied keeps the file's share entry until its last close.
#[test]
fn duplicate_keeps_the_share_until_the_last_close() {
    in_own_process(
        concat!(
            module_path!(),
            "::duplicate_keeps_the_share_until_the_last_close"
        ),
        || {
            let root = tree("dup");
            let mut ctx = setup();
            let h = open(
                &mut ctx,
                "share.dat",
                GENERIC_READ,
                0,
                CreationDisposition::OPEN_EXISTING,
            );
            assert!(!h.is_invalid());
            let me = 0xffff_ffff; // GetCurrentProcess()
            assert!(DuplicateHandle(
                &mut ctx,
                me,
                h.to_raw(),
                me,
                0x2f00,
                0,
                false,
                2 // DUPLICATE_SAME_ACCESS
            ));
            let dup = crate::HANDLE::from_raw(ctx.memory.read::<u32>(0x2f00));
            assert!(CloseHandle(&mut ctx, h));
            let h2 = open(
                &mut ctx,
                "share.dat",
                GENERIC_READ,
                7,
                CreationDisposition::OPEN_EXISTING,
            );
            assert!(h2.is_invalid());
            assert_eq!(last_error(), ERROR_SHARING_VIOLATION);
            assert!(CloseHandle(&mut ctx, dup));
            let h2 = open(
                &mut ctx,
                "share.dat",
                GENERIC_READ,
                7,
                CreationDisposition::OPEN_EXISTING,
            );
            assert!(!h2.is_invalid());
            assert!(CloseHandle(&mut ctx, h2));
            std::env::set_current_dir(std::env::temp_dir()).unwrap();
            let _ = std::fs::remove_dir_all(root);
        },
    );
}

fn open_flags(
    ctx: &mut runtime::Context,
    name: &str,
    access: u32,
    share: u32,
    disp: CreationDisposition,
    flags: u32,
) -> crate::HANDLE {
    put_a(ctx, 0x2000, format!("{name}\0").as_bytes());
    set_last_error(0xdead_beef);
    CreateFileA(
        ctx,
        Ptr::new(0x2000),
        access,
        share,
        Ptr::new(0),
        Ok(disp),
        flags,
        0,
    )
}

const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;

/// FILE_FLAG_DELETE_ON_CLOSE asks for DELETE access too (Wine: dlls/kernelbase/file.c
/// CreateFileW `access |= DELETE`), so it is refused beside a handle that doesn't share
/// FILE_SHARE_DELETE, and while it is open, an open that doesn't share DELETE is refused
/// (review of k32share-fixes 327ba69d, item 1).
#[test]
fn delete_on_close_asks_for_delete_access() {
    in_own_process(
        concat!(module_path!(), "::delete_on_close_asks_for_delete_access"),
        || {
            let root = tree("doc");
            let mut ctx = setup();
            let rw = FILE_SHARE_READ | FILE_SHARE_WRITE;
            let all = rw | FILE_SHARE_DELETE;
            let h = open(
                &mut ctx,
                "share.dat",
                GENERIC_READ,
                rw,
                CreationDisposition::OPEN_EXISTING,
            );
            assert!(!h.is_invalid());
            let h2 = open_flags(
                &mut ctx,
                "share.dat",
                GENERIC_READ,
                all,
                CreationDisposition::OPEN_EXISTING,
                FILE_FLAG_DELETE_ON_CLOSE,
            );
            assert!(
                h2.is_invalid(),
                "delete-on-close beside a no-delete-share handle"
            );
            assert_eq!(last_error(), ERROR_SHARING_VIOLATION);
            assert!(CloseHandle(&mut ctx, h));

            let h = open_flags(
                &mut ctx,
                "share.dat",
                GENERIC_READ,
                all,
                CreationDisposition::OPEN_EXISTING,
                FILE_FLAG_DELETE_ON_CLOSE,
            );
            assert!(!h.is_invalid());
            let h2 = open(
                &mut ctx,
                "share.dat",
                GENERIC_READ,
                rw,
                CreationDisposition::OPEN_EXISTING,
            );
            assert!(
                h2.is_invalid(),
                "no-delete-share open beside delete-on-close"
            );
            assert_eq!(last_error(), ERROR_SHARING_VIOLATION);
            assert!(CloseHandle(&mut ctx, h));
            std::env::set_current_dir(std::env::temp_dir()).unwrap();
            let _ = std::fs::remove_dir_all(root);
        },
    );
}

/// Parameter errors come before the share check: TRUNCATE_EXISTING without GENERIC_WRITE is
/// ERROR_INVALID_PARAMETER and an empty name ERROR_PATH_NOT_FOUND, though an exclusive handle
/// is open (review of k32share-fixes 327ba69d, item 2).
#[test]
fn parameter_errors_come_before_sharing() {
    in_own_process(
        concat!(module_path!(), "::parameter_errors_come_before_sharing"),
        || {
            let root = tree("order");
            let mut ctx = setup();
            let h = open(
                &mut ctx,
                "share.dat",
                GENERIC_READ | GENERIC_WRITE,
                0,
                CreationDisposition::OPEN_EXISTING,
            );
            assert!(!h.is_invalid());
            let h2 = open(
                &mut ctx,
                "share.dat",
                GENERIC_READ,
                7,
                CreationDisposition::TRUNCATE_EXISTING,
            );
            assert!(h2.is_invalid());
            assert_eq!(last_error(), 87); // ERROR_INVALID_PARAMETER
            let h2 = open(
                &mut ctx,
                "",
                GENERIC_READ,
                7,
                CreationDisposition::OPEN_EXISTING,
            );
            assert!(h2.is_invalid());
            assert_eq!(last_error(), 3); // ERROR_PATH_NOT_FOUND
            assert!(CloseHandle(&mut ctx, h));
            std::env::set_current_dir(std::env::temp_dir()).unwrap();
            let _ = std::fs::remove_dir_all(root);
        },
    );
}

/// How often the difference whose text starts with `what` was logged.
fn differs(what: &str) -> u64 {
    crate::faked::snapshot()
        .iter()
        .filter(|(kind, area, w, _)| {
            (*kind, *area) == ("differs", "kernel32") && w.starts_with(what)
        })
        .map(|(_, _, _, n)| n)
        .sum()
}

/// Two things Windows does to a file that is open, and the hosts here don't, are logged (issue
/// 3071): a deleted file's name stays taken until its last handle closes (Wine:
/// dlls/ntdll/tests/file.c 3303-3334, ERROR_ACCESS_DENIED, todo_wine), and a replacing move
/// over it is refused (the same file, test_file_rename_information, STATUS_ACCESS_DENIED).
/// Neither is logged for a file nobody has open.
#[test]
fn deleting_or_replacing_an_open_file_is_logged() {
    const DELETED: &str = "DeleteFile of a file that is still open";
    const REPLACED: &str = "MoveFileEx(MOVEFILE_REPLACE_EXISTING) over a file that is open";
    in_own_process(
        concat!(
            module_path!(),
            "::deleting_or_replacing_an_open_file_is_logged"
        ),
        || {
            let root = tree("open-gone");
            let mut ctx = setup();
            let all = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
            for name in ["a.dat", "b.dat", "c.dat"] {
                std::fs::write(root.join(name), name).unwrap();
            }
            put_a(&mut ctx, 0x3000, b"share.dat\0");
            // Nobody has the target open: replaced, as Windows does.
            put_a(&mut ctx, 0x2000, b"a.dat\0");
            assert!(MoveFileExA(
                &mut ctx,
                Ptr::new(0x2000),
                Ptr::new(0x3000),
                1 // MOVEFILE_REPLACE_EXISTING
            ));
            assert_eq!((differs(DELETED), differs(REPLACED)), (0, 0));

            let h = open(
                &mut ctx,
                "share.dat",
                GENERIC_READ,
                all,
                CreationDisposition::OPEN_EXISTING,
            );
            assert!(!h.is_invalid());
            put_a(&mut ctx, 0x2000, b"b.dat\0");
            assert!(MoveFileExA(&mut ctx, Ptr::new(0x2000), Ptr::new(0x3000), 1));
            assert_eq!((differs(DELETED), differs(REPLACED)), (0, 1));
            assert!(DeleteFileA(&mut ctx, Ptr::new(0x3000)));
            assert_eq!((differs(DELETED), differs(REPLACED)), (1, 1));

            assert!(CloseHandle(&mut ctx, h));
            put_a(&mut ctx, 0x3000, b"c.dat\0");
            assert!(DeleteFileA(&mut ctx, Ptr::new(0x3000)));
            assert_eq!((differs(DELETED), differs(REPLACED)), (1, 1));
            std::env::set_current_dir(std::env::temp_dir()).unwrap();
            let _ = std::fs::remove_dir_all(root);
        },
    );
}
