//! GetFileType of every kind of handle (issue 2735): an unknown, closed or NULL handle is
//! FILE_TYPE_UNKNOWN with ERROR_INVALID_HANDLE, not a type.
// Ported from Wine's dlls/kernel32/tests/file.c test_GetFileType (3285-3372), Windows' results
// (its todo_wine lines included: a file mapping is UNKNOWN with ERROR_INVALID_HANDLE, a
// mailslot UNKNOWN with NO_ERROR); console.c 5052-5055 (a console handle is FILE_TYPE_CHAR).
// Not ported: CreateFileA("nul") (FILE_TYPE_CHAR on Windows; DOS device names aren't modelled)
// and CreateNamedPipeW (not implemented).
use super::*;
use crate::test_util::{context, in_own_process};
use crate::{HANDLE, Ptr};
use runtime::Context;

const FILE_TYPE_UNKNOWN: u32 = 0;
const FILE_TYPE_DISK: u32 = 1;
const FILE_TYPE_CHAR: u32 = 2;
const FILE_TYPE_PIPE: u32 = 3;
const ERROR_INVALID_HANDLE: u32 = 6;
const STD_OUTPUT_HANDLE: u32 = 0xffff_fff5;
const SENTINEL: u32 = 12_345_678;
const GENERIC_RW: u32 = 0xc000_0000;
const PAGE_READWRITE: u32 = 4;

fn put(ctx: &mut Context, at: u32, s: &str) {
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        at,
        format!("{s}\0").as_bytes()
    ));
}

/// GetFileType after SetLastError(12345678), as Wine's test calls it: (type, last error).
fn file_type(ctx: &mut Context, h: u32) -> (u32, u32) {
    set_last_error(SENTINEL);
    let t = GetFileType(ctx, h);
    (t, last_error())
}

fn open(ctx: &mut Context, name: &str, disp: CreationDisposition) -> HANDLE {
    put(ctx, 0x2000, name);
    CreateFileA(
        ctx,
        Ptr::new(0x2000),
        GENERIC_RW,
        0,
        Ptr::new(0),
        Ok(disp),
        0,
        0,
    )
}

/// The process's directory: a fresh temporary one, so the test's file is its own.
fn in_temp_dir(tag: &str) -> std::path::PathBuf {
    let root = std::env::temp_dir().join(format!("winapi-gft-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::env::set_current_dir(&root).unwrap();
    root
}

/// file.c 3290-3299 and 3307-3313: a file is FILE_TYPE_DISK, both ends of an anonymous pipe
/// FILE_TYPE_PIPE.
#[test]
fn disk_file_and_pipe_ends() {
    in_own_process(concat!(module_path!(), "::disk_file_and_pipe_ends"), || {
        let root = in_temp_dir("disk");
        let mut ctx = context();
        init_state(0x40_0000, 0..0);
        let h = open(&mut ctx, "gft.tst", CreationDisposition::CREATE_ALWAYS);
        assert!(!h.is_invalid());
        assert_eq!(GetFileType(&mut ctx, h.to_raw()), FILE_TYPE_DISK);
        assert!(CloseHandle(&mut ctx, h));
        let (pr, pw) = (0x3000u32, 0x3004u32);
        assert!(CreatePipe(&mut ctx, pr, pw, 0, 0));
        let r = ctx.memory.read::<u32>(pr);
        let w = ctx.memory.read::<u32>(pw);
        assert_eq!(GetFileType(&mut ctx, r), FILE_TYPE_PIPE);
        assert_eq!(GetFileType(&mut ctx, w), FILE_TYPE_PIPE);
        assert!(CloseHandle(&mut ctx, HANDLE::from_raw(w)));
        assert!(CloseHandle(&mut ctx, HANDLE::from_raw(r)));
        let _ = std::fs::remove_dir_all(root);
    });
}

/// file.c 3301-3305: GetFileType(STD_OUTPUT_HANDLE) is GetFileType(GetStdHandle(...)), also
/// once SetStdHandle has put a file there (kernelbase GetFileType resolves it through
/// GetStdHandle); console.c 5052-5055: the console's handles are FILE_TYPE_CHAR, a created
/// screen buffer too.
#[test]
fn std_handle_values_resolve_through_get_std_handle() {
    in_own_process(
        concat!(
            module_path!(),
            "::std_handle_values_resolve_through_get_std_handle"
        ),
        || {
            let root = in_temp_dir("std");
            // SAFETY: this child process runs only this test, on one thread, before any read.
            unsafe { std::env::set_var("THESEUS_STRICT", "0") };
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let out = GetStdHandle(&mut ctx, STD_OUTPUT_HANDLE);
            assert_eq!(GetFileType(&mut ctx, out), FILE_TYPE_CHAR);
            assert_eq!(
                GetFileType(&mut ctx, STD_OUTPUT_HANDLE),
                GetFileType(&mut ctx, out)
            );
            let f = open(&mut ctx, "std.tst", CreationDisposition::CREATE_ALWAYS);
            assert!(!f.is_invalid());
            assert!(SetStdHandle(&mut ctx, STD_OUTPUT_HANDLE, f.to_raw()));
            assert_eq!(GetFileType(&mut ctx, STD_OUTPUT_HANDLE), FILE_TYPE_DISK);
            assert!(SetStdHandle(&mut ctx, STD_OUTPUT_HANDLE, out));
            assert!(CloseHandle(&mut ctx, f));
            assert_eq!(GetFileType(&mut ctx, STD_OUTPUT_HANDLE), FILE_TYPE_CHAR);

            assert!(AllocConsole(&mut ctx));
            // CreateConsoleScreenBuffer(GENERIC_READ|GENERIC_WRITE, 0, NULL,
            // CONSOLE_TEXTMODE_BUFFER, NULL)
            let buf = CreateConsoleScreenBuffer(&mut ctx, GENERIC_RW, 0, 0, 1, 0);
            assert_ne!(buf, u32::MAX);
            assert_eq!(GetFileType(&mut ctx, buf), FILE_TYPE_CHAR);
            assert!(CloseHandle(&mut ctx, HANDLE::from_raw(buf)));
            assert_eq!(
                file_type(&mut ctx, buf),
                (FILE_TYPE_UNKNOWN, ERROR_INVALID_HANDLE)
            );
            let _ = std::fs::remove_dir_all(root);
        },
    );
}

/// file.c 3322-3372: a file mapping (of a file or of the paging file), a mutex and the current
/// process and thread pseudo-handles are FILE_TYPE_UNKNOWN with ERROR_INVALID_HANDLE; a
/// mailslot is FILE_TYPE_UNKNOWN with NO_ERROR.
#[test]
fn objects_that_are_not_files() {
    in_own_process(
        concat!(module_path!(), "::objects_that_are_not_files"),
        || {
            let root = in_temp_dir("objs");
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let unknown = (FILE_TYPE_UNKNOWN, ERROR_INVALID_HANDLE);

            std::fs::write(root.join("map.tst"), [0u8; 0x1000]).unwrap();
            let f = open(&mut ctx, "map.tst", CreationDisposition::OPEN_EXISTING);
            assert!(!f.is_invalid());
            let m = CreateFileMappingA(&mut ctx, f, 0, PAGE_READWRITE, 0, 0x1000, 0);
            assert!(!m.is_null());
            assert_eq!(file_type(&mut ctx, m.to_raw()), unknown);
            assert!(CloseHandle(&mut ctx, m));
            assert!(CloseHandle(&mut ctx, f));

            let m =
                CreateFileMappingA(&mut ctx, HANDLE::invalid(), 0, PAGE_READWRITE, 0, 0x1000, 0);
            assert!(!m.is_null());
            assert_eq!(file_type(&mut ctx, m.to_raw()), unknown);
            assert!(CloseHandle(&mut ctx, m));

            put(&mut ctx, 0x2100, r"\\.\mailslot\wine_test");
            let slot = CreateMailslotA(&mut ctx, Ptr::new(0x2100), 0, 0, 0);
            assert!(!slot.is_invalid());
            assert_eq!(file_type(&mut ctx, slot.to_raw()), (FILE_TYPE_UNKNOWN, 0));
            assert!(CloseHandle(&mut ctx, slot));

            let process = GetCurrentProcess(&mut ctx);
            assert_eq!(file_type(&mut ctx, process), unknown);
            let thread = GetCurrentThread(&mut ctx);
            assert_eq!(file_type(&mut ctx, thread.to_raw()), unknown);

            let mutex = CreateMutexA(&mut ctx, Ptr::new(0), true, Ptr::new(0));
            assert!(!mutex.is_null());
            assert_eq!(file_type(&mut ctx, mutex.to_raw()), unknown);
            assert!(CloseHandle(&mut ctx, mutex));
            let _ = std::fs::remove_dir_all(root);
        },
    );
}

/// Issue 2735: a number that was never a handle, a closed file's handle and NULL are
/// FILE_TYPE_UNKNOWN with ERROR_INVALID_HANDLE (kernelbase GetFileType: NtQueryVolumeInformationFile
/// fails with STATUS_INVALID_HANDLE), so a CRT doesn't adopt a dead inherited handle.
#[test]
fn unknown_closed_and_null_handles() {
    in_own_process(
        concat!(module_path!(), "::unknown_closed_and_null_handles"),
        || {
            let root = in_temp_dir("dead");
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let unknown = (FILE_TYPE_UNKNOWN, ERROR_INVALID_HANDLE);
            assert_eq!(file_type(&mut ctx, 0x1234_5678), unknown);
            assert_eq!(file_type(&mut ctx, 0), unknown);
            let f = open(&mut ctx, "dead.tst", CreationDisposition::CREATE_ALWAYS);
            assert!(!f.is_invalid());
            assert_eq!(GetFileType(&mut ctx, f.to_raw()), FILE_TYPE_DISK);
            assert!(CloseHandle(&mut ctx, f));
            assert_eq!(file_type(&mut ctx, f.to_raw()), unknown);
            let _ = std::fs::remove_dir_all(root);
        },
    );
}
