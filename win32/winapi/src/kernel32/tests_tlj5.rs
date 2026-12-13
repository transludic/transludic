//! tlj-first worklist (tljk32-fixes5): kernel32 functions TLJ's demo imports that no test ran or
//! checked: GetStringTypeExA, CreateProcessW, FindResourceA and ExitThread. A topic module of its
//! own, so new tests don't append to the shared test files.
// provenance: wine-data dlls/kernel32/tests/resource.c test_find_resource (test expectations)
// provenance: wine-data dlls/kernel32/tests/process.c test_CommandLine (test expectations)
// provenance: wine-data dlls/kernel32/tests/thread.c test_CreateThread_basic (test expectations)

use super::*;
use crate::Ptr;
use crate::test_util::{context, context_of, in_own_process};

const BUF: u32 = 0x3000;
const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_INVALID_PARAMETER: u32 = 87;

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

fn get_w(ctx: &runtime::Context, addr: u32, n: usize) -> Vec<u16> {
    (0..n)
        .map(|i| ctx.memory.read::<u16>(addr + 2 * i as u32))
        .collect()
}

/// GetStringTypeExA is GetStringTypeA (Wine: dlls/kernel32/locale.c GetStringTypeExA calls it):
/// the CT_CTYPE1 types of "Aa0 !\t\x80\xe9\xff" in code page 1252, as recorded under Wine 12 by
/// tools/wineprobe/kernel32_wtrace_0506_0508.c (wine_ported_tests.rs wtrace_0506_0508), and an
/// info type other than CT_CTYPE1/2/3 is ERROR_INVALID_PARAMETER.
#[test]
fn get_string_type_ex_a_is_get_string_type_a() {
    let mut ctx = context();
    put_a(&mut ctx, 0x1000, b"Aa0 !\t\x80\xe9\xff");
    set_last_error(0xdead_beef);
    assert!(GetStringTypeExA(
        &mut ctx,
        0x409,
        1,
        Ptr::new(0x1000),
        9,
        Ptr::new(BUF)
    ));
    assert_eq!(last_error(), 0xdead_beef);
    assert_eq!(
        get_w(&ctx, BUF, 9),
        [
            0x381, 0x382, 0x284, 0x248, 0x210, 0x268, 0x200, 0x302, 0x302
        ]
    );
    set_last_error(0xdead_beef);
    assert!(!GetStringTypeExA(
        &mut ctx,
        0x409,
        8,
        Ptr::new(0x1000),
        1,
        Ptr::new(BUF)
    ));
    assert_eq!(last_error(), ERROR_INVALID_PARAMETER);
}

/// CreateProcessW of a program that isn't there: FALSE with ERROR_FILE_NOT_FOUND (Wine's
/// process.c test_CommandLine 1121-1149: command lines naming no existing program,
/// "Expected ERROR_FILE_NOT_FOUND"), by application name or by command line.
#[test]
fn create_process_w_of_a_missing_program() {
    let mut ctx = context();
    put_w(&mut ctx, 0x1000, "c:\\no-such-dir\\no-such-program.exe");
    put_w(&mut ctx, 0x1400, "no-such-program.exe arg");
    for (app, cmd) in [(0x1000, 0), (0, 0x1400), (0x1000, 0x1400)] {
        set_last_error(0xdead_beef);
        assert!(!CreateProcessW(
            &mut ctx, app, cmd, 0, 0, false, 0, 0, 0, 0x2000, 0x2400
        ));
        assert_eq!(last_error(), ERROR_FILE_NOT_FOUND, "{app:#x} {cmd:#x}");
    }
}

/// A resource section at SECTION (image base 0, so an RVA is an address): type "WINE" and type
/// RT_MENU (4), each with resource id 1 in US English, both "MENU".
const SECTION: u32 = 0x4000;

fn resource_section() -> Vec<u8> {
    let mut s = vec![0u8; 0xa4];
    let dir = |s: &mut Vec<u8>, at: usize, named: u16, ids: u16| {
        s[at + 12..at + 14].copy_from_slice(&named.to_le_bytes());
        s[at + 14..at + 16].copy_from_slice(&ids.to_le_bytes());
    };
    let entry = |s: &mut Vec<u8>, at: usize, name: u32, off: u32| {
        s[at..at + 4].copy_from_slice(&name.to_le_bytes());
        s[at + 4..at + 8].copy_from_slice(&off.to_le_bytes());
    };
    const SUB: u32 = 0x8000_0000;
    // Root: the named type first, then the ids.
    dir(&mut s, 0x00, 1, 1);
    entry(&mut s, 0x10, SUB | 0x90, SUB | 0x20);
    entry(&mut s, 0x18, 4, SUB | 0x38);
    // Names: id 1 of each type.
    dir(&mut s, 0x20, 0, 1);
    entry(&mut s, 0x30, 1, SUB | 0x50);
    dir(&mut s, 0x38, 0, 1);
    entry(&mut s, 0x48, 1, SUB | 0x68);
    // Languages: 0x409, to the one data entry.
    dir(&mut s, 0x50, 0, 1);
    entry(&mut s, 0x60, 0x409, 0x80);
    dir(&mut s, 0x68, 0, 1);
    entry(&mut s, 0x78, 0x409, 0x80);
    // The data entry: RVA and size.
    s[0x80..0x84].copy_from_slice(&(SECTION + 0xa0).to_le_bytes());
    s[0x84..0x88].copy_from_slice(&4u32.to_le_bytes());
    // The type's name, counted UTF-16.
    s[0x90..0x92].copy_from_slice(&4u16.to_le_bytes());
    for (i, u) in "WINE".encode_utf16().enumerate() {
        s[0x92 + 2 * i..0x94 + 2 * i].copy_from_slice(&u.to_le_bytes());
    }
    s[0xa0..0xa4].copy_from_slice(b"MENU");
    s
}

/// FindResourceA (resource.c test_find_resource 467-484, there as FindResourceW): id 1 of
/// RT_MENU is found; id 1 of RT_DIALOG is ERROR_RESOURCE_TYPE_NOT_FOUND, id 2 of RT_MENU
/// ERROR_RESOURCE_NAME_NOT_FOUND. A type named by a string is found too, and its data is the
/// resource's (SizeofResource, LoadResource, LockResource).
#[test]
fn find_resource_a() {
    in_own_process(concat!(module_path!(), "::find_resource_a"), || {
        let mut ctx = context_of(0x20000);
        let section = resource_section();
        put_a(&mut ctx, SECTION, &section);
        init_state(0, SECTION..SECTION + section.len() as u32);
        put_a(&mut ctx, 0x10100, b"WINE\0");

        for typ in [4, 0x10100] {
            set_last_error(0xdead_beef);
            let rsrc = FindResourceA(&mut ctx, 0, 1, typ);
            assert_ne!(rsrc, 0, "type {typ:#x}: resource not found");
            assert_eq!(SizeofResource(&mut ctx, 0, rsrc), 4);
            let hglobal = LoadResource(&mut ctx, 0, rsrc);
            let data = LockResource(&mut ctx, hglobal);
            let bytes: Vec<u8> = (0..4).map(|i| ctx.memory.read::<u8>(data + i)).collect();
            assert_eq!(bytes, b"MENU");
        }

        set_last_error(0xdead_beef);
        assert_eq!(FindResourceA(&mut ctx, 0, 1, 5), 0, "resource found");
        assert_eq!(last_error(), 1813); // ERROR_RESOURCE_TYPE_NOT_FOUND

        set_last_error(0xdead_beef);
        assert_eq!(FindResourceA(&mut ctx, 0, 2, 4), 0, "resource found");
        assert_eq!(last_error(), 1814); // ERROR_RESOURCE_NAME_NOT_FOUND
    });
}

/// FindResourceA in a module without a resource directory: NULL with
/// ERROR_RESOURCE_DATA_NOT_FOUND (Wine: dlls/kernelbase/loader.c FindResourceExW, whose
/// LdrFindResource_U finds no directory: STATUS_RESOURCE_DATA_NOT_FOUND).
#[test]
fn find_resource_a_without_resources() {
    in_own_process(
        concat!(module_path!(), "::find_resource_a_without_resources"),
        || {
            let mut ctx = context();
            init_state(0, 0..0);
            set_last_error(0xdead_beef);
            assert_eq!(FindResourceA(&mut ctx, 0, 1, 4), 0, "resource found");
            assert_eq!(last_error(), 1812); // ERROR_RESOURCE_DATA_NOT_FOUND
        },
    );
}

/// ExitThread on a thread other than the first ends that thread alone: its handle is signalled
/// and its exit code is ExitThread's (Wine's thread.c test_CreateThread_basic 466-473: each
/// thread's GetExitCodeThread code is the one it ended with), while the process carries on.
#[test]
fn exit_thread_ends_its_thread() {
    in_own_process(
        concat!(module_path!(), "::exit_thread_ends_its_thread"),
        || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let tid = 7;
            let h = {
                let mut k = lock();
                k.next_thread_id = k.next_thread_id.max(tid + 1);
                k.objects.add(Object::thread(tid, false))
            };
            assert_eq!(WaitForSingleObject(&mut ctx, h, 0), 0x102); // WAIT_TIMEOUT
            assert!(GetExitCodeThread(&mut ctx, h, Ptr::new(0x2000)));
            assert_eq!(ctx.memory.read::<u32>(0x2000), 259); // STILL_ACTIVE

            // As CreateThread counts a new thread in, before it starts.
            crate::gil::thread_created();
            let raw = h.to_raw();
            std::thread::spawn(move || {
                let mut t = context();
                t.thread_id = tid;
                t.thread_handle = raw;
                ExitThread(&mut t, 42);
            });
            // ExitThread doesn't return: the host thread parks for good. Wait for its end.
            let mut ended = false;
            for _ in 0..500 {
                assert!(GetExitCodeThread(&mut ctx, h, Ptr::new(0x2000)));
                if ctx.memory.read::<u32>(0x2000) != 259 {
                    ended = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(ended, "the thread didn't end");
            assert_eq!(ctx.memory.read::<u32>(0x2000), 42);
            assert_eq!(WaitForSingleObject(&mut ctx, h, 0), 0);
        },
    );
}

// ---- ReplaceFile: Wine's file.c test_ReplaceFileA (4122-4407) and test_ReplaceFileW (4409-4525)

/// test_ReplaceFileA/W: with a backup, the backup gets the replaced file's data and the
/// replaced name the replacement's; without one, the replaced data is gone. A read-only or
/// directory replaced file, and a read-only replacement, are ERROR_ACCESS_DENIED; a replacement
/// open (GENERIC_READ, sharing read and delete) ERROR_SHARING_VIOLATION; a missing replaced
/// file ERROR_FILE_NOT_FOUND (Windows may also say ERROR_ACCESS_DENIED); a NULL name
/// ERROR_INVALID_PARAMETER (Wine: kernelbase/file.c ReplaceFileW, "First two arguments are
/// mandatory"). ReplaceFile is ReplaceFileW (kernel32.spec).
#[test]
fn replace_file() {
    in_own_process(concat!(module_path!(), "::replace_file"), || {
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        let dir = super::test_tmpdir::fresh_dir("winapi-k32tlj5-replace");
        let read = |name: &str| std::fs::read(dir.join(name)).ok();
        let write = |name: &str, data: &[u8]| std::fs::write(dir.join(name), data).unwrap();
        put_a(&mut ctx, 0x1000, b"replaced\0");
        put_a(&mut ctx, 0x1100, b"replacement\0");
        put_a(&mut ctx, 0x1200, b"backup\0");
        put_a(&mut ctx, 0x1300, b"missing\0");

        // With a backup.
        write("replaced", b"file-to-replace");
        write("replacement", b"new-file");
        write("backup", b"backup-file");
        assert!(ReplaceFileA(
            &mut ctx,
            Ptr::new(0x1000),
            Ptr::new(0x1100),
            Ptr::new(0x1200),
            0,
            0,
            0
        ));
        assert_eq!(read("replaced").as_deref(), Some(&b"new-file"[..]));
        assert_eq!(read("backup").as_deref(), Some(&b"file-to-replace"[..]));
        assert_eq!(read("replacement"), None);

        // Without one.
        write("replacement", b"newer-file");
        assert!(ReplaceFileA(
            &mut ctx,
            Ptr::new(0x1000),
            Ptr::new(0x1100),
            Ptr::new(0),
            0,
            0,
            0
        ));
        assert_eq!(read("replaced").as_deref(), Some(&b"newer-file"[..]));
        assert_eq!(read("replacement"), None);

        // A read-only replaced file, then a read-only replacement: nothing moves.
        write("replacement", b"new-file");
        assert!(SetFileAttributesA(&mut ctx, Ptr::new(0x1000), 1));
        set_last_error(0xdead_beef);
        assert!(!ReplaceFileA(
            &mut ctx,
            Ptr::new(0x1000),
            Ptr::new(0x1100),
            Ptr::new(0x1200),
            0,
            0,
            0
        ));
        assert_eq!(last_error(), 5);
        assert!(SetFileAttributesA(&mut ctx, Ptr::new(0x1000), 0x80));
        assert!(SetFileAttributesA(&mut ctx, Ptr::new(0x1100), 1));
        set_last_error(0xdead_beef);
        assert!(!ReplaceFileA(
            &mut ctx,
            Ptr::new(0x1000),
            Ptr::new(0x1100),
            Ptr::new(0),
            0,
            0,
            0
        ));
        assert_eq!(last_error(), 5);
        assert!(SetFileAttributesA(&mut ctx, Ptr::new(0x1100), 0x80));
        assert_eq!(read("replaced").as_deref(), Some(&b"newer-file"[..]));
        assert_eq!(read("replacement").as_deref(), Some(&b"new-file"[..]));

        // The replacement open, sharing read and delete only.
        put_w(&mut ctx, 0x1400, "replacement");
        let h = CreateFileW(
            &mut ctx,
            Ptr::new(0x1400),
            0x8010_0000, // GENERIC_READ | SYNCHRONIZE
            1 | 4,       // FILE_SHARE_READ | FILE_SHARE_DELETE
            Ptr::new(0),
            Ok(CreationDisposition::OPEN_EXISTING),
            0,
            0,
        );
        assert!(!h.is_invalid());
        set_last_error(0xdead_beef);
        assert!(!ReplaceFileA(
            &mut ctx,
            Ptr::new(0x1000),
            Ptr::new(0x1100),
            Ptr::new(0),
            0,
            0,
            0
        ));
        assert_eq!(last_error(), 32); // ERROR_SHARING_VIOLATION
        assert!(CloseHandle(&mut ctx, h));

        // A missing replaced file; a NULL name.
        set_last_error(0xdead_beef);
        assert!(!ReplaceFileA(
            &mut ctx,
            Ptr::new(0x1300),
            Ptr::new(0x1100),
            Ptr::new(0),
            0,
            0,
            0
        ));
        assert_eq!(last_error(), ERROR_FILE_NOT_FOUND);
        set_last_error(0xdead_beef);
        assert!(!ReplaceFileA(
            &mut ctx,
            Ptr::new(0),
            Ptr::new(0x1100),
            Ptr::new(0),
            0,
            0,
            0
        ));
        assert_eq!(last_error(), ERROR_INVALID_PARAMETER);

        // ReplaceFileW and ReplaceFile; a directory as the replaced file.
        put_w(&mut ctx, 0x1500, "replaced");
        assert!(ReplaceFileW(
            &mut ctx,
            Ptr::new(0x1500),
            Ptr::new(0x1400),
            Ptr::new(0),
            0,
            0,
            0
        ));
        assert_eq!(read("replaced").as_deref(), Some(&b"new-file"[..]));
        write("replacement", b"newest-file");
        assert!(ReplaceFile(
            &mut ctx,
            Ptr::new(0x1500),
            Ptr::new(0x1400),
            Ptr::new(0),
            0,
            0,
            0
        ));
        assert_eq!(read("replaced").as_deref(), Some(&b"newest-file"[..]));
        std::fs::remove_file(dir.join("replaced")).unwrap();
        std::fs::create_dir(dir.join("replaced")).unwrap();
        write("replacement", b"new-file");
        set_last_error(0xdead_beef);
        assert!(!ReplaceFileW(
            &mut ctx,
            Ptr::new(0x1500),
            Ptr::new(0x1400),
            Ptr::new(0),
            0,
            0,
            0
        ));
        assert_eq!(last_error(), 5);
        let _ = std::fs::remove_dir_all(&dir);
    });
}
