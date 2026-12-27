//! NtQueryInformationFile's wineserver classes and handle kinds (ntquery_file.rs; issue 2662):
//! FileAccessInformation, FileModeInformation and FileIoCompletionNotificationInformation of
//! files and pipe ends, STATUS_OBJECT_TYPE_MISMATCH for objects that aren't files, the reported
//! refusals; FileEaInformation and FileStatInformation, and the "differs" reports of the file
//! information classes (issue 2663). Expected values are Wine's tests' (Windows' behaviour):
//! ntdll tests file.c test_file_access_information 4460-4481, test_file_mode 4684-4754,
//! _test_completion_flags 4172-4185, test_file_stat_information 4529-4576, test_read_write 5861
//! (a process handle is STATUS_OBJECT_TYPE_MISMATCH), kernel32 tests pipe.c test_CreatePipe
//! 1558-1565; where a value is Wine's implementation's, its function is named. A topic module
//! of its own.
// provenance: wine-data dlls/ntdll/tests/file.c dlls/kernel32/tests/pipe.c (test expectations)

use super::*;
use crate::test_util::{context, in_own_process};
use crate::{HANDLE, Ptr};

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const MAXIMUM_ALLOWED: u32 = 0x0200_0000;
const SYNCHRONIZE: u32 = 0x0010_0000;
const DELETE: u32 = 0x0001_0000;
const FILE_READ_DATA: u32 = 1;
const FILE_ALL_ACCESS: u32 = 0x001f_01ff;
const SHARE_ALL: u32 = 7;
const FILE_FLAG_WRITE_THROUGH: u32 = 0x8000_0000;
const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
const FILE_FLAG_RANDOM_ACCESS: u32 = 0x1000_0000;
const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;
const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;

const FILE_WRITE_THROUGH: u32 = 0x2;
const FILE_SEQUENTIAL_ONLY: u32 = 0x4;
const FILE_NO_INTERMEDIATE_BUFFERING: u32 = 0x8;
const FILE_SYNCHRONOUS_IO_ALERT: u32 = 0x10;
const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x20;
const FILE_NON_DIRECTORY_FILE: u32 = 0x40;
const FILE_RANDOM_ACCESS: u32 = 0x800;
const FILE_DELETE_ON_CLOSE: u32 = 0x1000;
const FILE_NO_COMPRESSION: u32 = 0x8000;
const FILE_OPEN: u32 = 1;

const FILE_BASIC_INFORMATION: u32 = 4;
const FILE_INTERNAL_INFORMATION: u32 = 6;
const FILE_EA_INFORMATION: u32 = 7;
const FILE_ACCESS_INFORMATION: u32 = 8;
const FILE_MODE_INFORMATION: u32 = 16;
const FILE_IO_COMPLETION_NOTIFICATION_INFORMATION: u32 = 41;
const FILE_STAT_INFORMATION: u32 = 68;
// GetFileInformationByHandleEx's classes.
const FILE_BASIC_INFO: u32 = 0;
const FILE_STANDARD_INFO: u32 = 1;

const STATUS_SUCCESS: u32 = 0;
const STATUS_NOT_IMPLEMENTED: u32 = 0xc000_0002;
const STATUS_INFO_LENGTH_MISMATCH: u32 = 0xc000_0004;
const STATUS_INVALID_HANDLE: u32 = 0xc000_0008;
const STATUS_OBJECT_TYPE_MISMATCH: u32 = 0xc000_0024;

const NAME_AT: u32 = 0x2000;
const PREFIX_AT: u32 = 0x2200;
const TEMP_NAME_AT: u32 = 0x2400;
const BUF: u32 = 0x3000;
const INFO_AT: u32 = 0x3800;
const IO: u32 = 0x4000;
const WRITTEN_AT: u32 = 0x4100;
const TIMES_AT: u32 = 0x4200;
const NT_NAME_AT: u32 = 0x5000;
const NT_STRING_AT: u32 = 0x5400;
const NT_ATTR_AT: u32 = 0x5420;
const NT_HANDLE_AT: u32 = 0x5440;
const PIPES_AT: u32 = 0x5480;

fn put_a(ctx: &mut runtime::Context, addr: u32, s: &str) -> u32 {
    for (i, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(addr + i as u32, b);
    }
    addr
}

fn fill(ctx: &mut runtime::Context, addr: u32, len: u32, byte: u8) {
    for i in 0..len {
        ctx.memory.write::<u8>(addr + i, byte);
    }
}

fn r32(ctx: &runtime::Context, addr: u32) -> u32 {
    ctx.memory.read::<u32>(addr)
}

fn r64(ctx: &runtime::Context, addr: u32) -> u64 {
    ctx.memory.read::<u64>(addr)
}

/// The disk as the file store whatever the parent's environment holds (an exported
/// THESEUS_FS_OVERLAY=1 swaps in the web build's store). Called first in an own-process child.
fn disk_store() {
    // Safety: this test's own process (--test-threads=1), before any file call reads it.
    unsafe { envvar::remove_var("THESEUS_FS_OVERLAY") };
}

/// A fresh C: drive with C:\TEMP (GetTempPath's directory), made the current directory.
fn own_drive(tag: &str) -> std::path::PathBuf {
    let dir = super::test_tmpdir::fresh_dir(&format!("winapi-k32ntquery2-{tag}"));
    std::fs::create_dir_all(dir.join("TEMP")).unwrap();
    init_state(0x40_0000, 0..0);
    dir
}

/// GetTempFileNameA(GetTempPathA(), "abc", 0).
fn temp_name(ctx: &mut runtime::Context) -> String {
    assert!(GetTempPathA(ctx, 260, NAME_AT) != 0);
    put_a(ctx, PREFIX_AT, "abc");
    assert!(GetTempFileNameA(ctx, NAME_AT, PREFIX_AT, 0, TEMP_NAME_AT) != 0);
    ctx.memory.read_str(TEMP_NAME_AT)
}

fn create(
    ctx: &mut runtime::Context,
    name: &str,
    access: u32,
    disposition: CreationDisposition,
    flags: u32,
) -> u32 {
    put_a(ctx, NAME_AT, name);
    let h = CreateFileA(
        ctx,
        Ptr::new(NAME_AT),
        access,
        SHARE_ALL,
        Ptr::new(0),
        Ok(disposition),
        flags,
        0,
    );
    assert!(!h.is_invalid(), "CreateFileA({name}): {}", last_error());
    h.to_raw()
}

/// The Wine tests' create_temp_file(flags): a new temp file opened GENERIC_READ |
/// GENERIC_WRITE, CREATE_ALWAYS, flags | FILE_FLAG_DELETE_ON_CLOSE.
fn create_temp_file(ctx: &mut runtime::Context, flags: u32) -> u32 {
    let name = temp_name(ctx);
    create(
        ctx,
        &name,
        GENERIC_READ | GENERIC_WRITE,
        CreationDisposition::CREATE_ALWAYS,
        flags | FILE_FLAG_DELETE_ON_CLOSE,
    )
}

/// NtQueryInformationFile through ntdll's export, the IO_STATUS_BLOCK filled with 0xcc first:
/// (status, io.Status, io.Information).
fn nt_query(ctx: &mut runtime::Context, h: u32, buf: u32, len: u32, class: u32) -> (u32, u32, u32) {
    fill(ctx, IO, 8, 0xcc);
    let status = crate::ntdll::NtQueryInformationFile(ctx, h, IO, buf, len, class);
    (status, r32(ctx, IO), r32(ctx, IO + 4))
}

/// A 4-byte class's value for `h`, asserting the success Wine's server gives (Status in the
/// IO_STATUS_BLOCK, Information the structure's 4 bytes).
fn query_u32(ctx: &mut runtime::Context, h: u32, class: u32) -> u32 {
    fill(ctx, INFO_AT, 4, 0x11);
    assert_eq!(
        nt_query(ctx, h, INFO_AT, 4, class),
        (STATUS_SUCCESS, STATUS_SUCCESS, 4),
        "class {class}"
    );
    r32(ctx, INFO_AT)
}

/// NtCreateFile(&h, access, {"\??\" + dos}, io, NULL, 0, 0, FILE_OPEN, options, NULL, 0), as the
/// test's NtOpenFile(&h, access, &attr, &io, 0, options) asks: (status, handle).
fn nt_open(ctx: &mut runtime::Context, dos: &str, access: u32, options: u32) -> (u32, u32) {
    let name = format!("\\??\\{dos}");
    let units: Vec<u16> = name.encode_utf16().collect();
    for (i, u) in units.iter().enumerate() {
        ctx.memory.write::<u16>(NT_NAME_AT + 2 * i as u32, *u);
    }
    let bytes = 2 * units.len() as u16;
    ctx.memory.write::<u16>(NT_STRING_AT, bytes);
    ctx.memory.write::<u16>(NT_STRING_AT + 2, bytes);
    ctx.memory.write::<u32>(NT_STRING_AT + 4, NT_NAME_AT);
    fill(ctx, NT_ATTR_AT, 24, 0);
    ctx.memory.write::<u32>(NT_ATTR_AT, 24);
    ctx.memory.write::<u32>(NT_ATTR_AT + 8, NT_STRING_AT);
    ctx.memory.write::<u32>(NT_ATTR_AT + 12, 0x40); // OBJ_CASE_INSENSITIVE
    let status = crate::ntdll::NtCreateFile(
        ctx,
        NT_HANDLE_AT,
        access,
        NT_ATTR_AT,
        IO,
        0,
        0,
        0,
        FILE_OPEN,
        options,
        0,
        0,
    );
    (status, r32(ctx, NT_HANDLE_AT))
}

/// Hits so far of the faked! site whose description contains `what`.
fn hits(what: &str) -> u64 {
    crate::faked::snapshot()
        .into_iter()
        .filter(|(_, area, w, _)| *area == "kernel32" && w.contains(what))
        .map(|(_, _, _, n)| n)
        .sum()
}

/// test_file_access_information 4460-4481: a buffer one byte short is
/// STATUS_INFO_LENGTH_MISMATCH, a bad handle STATUS_INVALID_HANDLE, and create_temp_file(0)'s
/// handle has 0x13019f (GENERIC_READ | GENERIC_WRITE mapped, with the SYNCHRONIZE |
/// FILE_READ_ATTRIBUTES kernelbase's CreateFileW adds and DELETE for
/// FILE_FLAG_DELETE_ON_CLOSE). The other accesses are what Wine's server grants for them
/// (server/handle.c alloc_handle and check_object_access, server/file.c file_type's mapping):
/// MAXIMUM_ALLOWED is FILE_ALL_ACCESS; an NtCreateFile handle has no kernelbase additions.
#[test]
fn access_information_as_ntdll_tests_check_it() {
    in_own_process(
        concat!(
            module_path!(),
            "::access_information_as_ntdll_tests_check_it"
        ),
        || {
            disk_store();
            let _drive = own_drive("access");
            let mut ctx = context();
            let h = create_temp_file(&mut ctx, 0);
            assert_eq!(
                nt_query(&mut ctx, h, INFO_AT, 3, FILE_ACCESS_INFORMATION),
                (STATUS_INFO_LENGTH_MISMATCH, STATUS_INFO_LENGTH_MISMATCH, 0)
            );
            assert_eq!(
                nt_query(&mut ctx, 0xdead_beef, INFO_AT, 4, FILE_ACCESS_INFORMATION),
                (STATUS_INVALID_HANDLE, STATUS_INVALID_HANDLE, 0)
            );
            assert_eq!(query_u32(&mut ctx, h, FILE_ACCESS_INFORMATION), 0x0013_019f);
            assert!(CloseHandle(&mut ctx, HANDLE::from_raw(h)));

            let name = temp_name(&mut ctx);
            for (access, granted) in [
                (GENERIC_READ, 0x0012_0089),
                (FILE_READ_DATA, 0x0010_0081),
                (MAXIMUM_ALLOWED, FILE_ALL_ACCESS),
            ] {
                let h = create(
                    &mut ctx,
                    &name,
                    access,
                    CreationDisposition::OPEN_EXISTING,
                    0,
                );
                assert_eq!(
                    query_u32(&mut ctx, h, FILE_ACCESS_INFORMATION),
                    granted,
                    "CreateFileA access {access:#x}"
                );
                assert!(CloseHandle(&mut ctx, HANDLE::from_raw(h)));
            }
            let dos = name.clone();
            let (status, h) = nt_open(
                &mut ctx,
                &dos,
                SYNCHRONIZE | FILE_READ_DATA,
                FILE_SYNCHRONOUS_IO_NONALERT,
            );
            assert_eq!(status, STATUS_SUCCESS);
            assert_eq!(
                query_u32(&mut ctx, h, FILE_ACCESS_INFORMATION),
                SYNCHRONIZE | FILE_READ_DATA
            );
            assert!(CloseHandle(&mut ctx, HANDLE::from_raw(h)));
        },
    );
}

/// test_file_mode 4684-4754, its file rows: NtOpenFile of the file with each option set gives
/// that set's FILE_WRITE_THROUGH, FILE_SEQUENTIAL_ONLY, FILE_NO_INTERMEDIATE_BUFFERING and
/// FILE_SYNCHRONOUS_IO_* bits as the Mode. Then CreateFileA's flags, as kernelbase's
/// get_nt_file_options turns them into options (FILE_SYNCHRONOUS_IO_NONALERT unless
/// FILE_FLAG_OVERLAPPED).
#[test]
fn mode_information_as_ntdll_tests_check_it() {
    in_own_process(
        concat!(module_path!(), "::mode_information_as_ntdll_tests_check_it"),
        || {
            disk_store();
            let _drive = own_drive("mode");
            let mut ctx = context();
            let name = temp_name(&mut ctx);
            for (i, (options, mode)) in [
                (0, 0),
                (FILE_NON_DIRECTORY_FILE, 0),
                (
                    FILE_NON_DIRECTORY_FILE | FILE_SEQUENTIAL_ONLY,
                    FILE_SEQUENTIAL_ONLY,
                ),
                (FILE_WRITE_THROUGH, FILE_WRITE_THROUGH),
                (FILE_SYNCHRONOUS_IO_ALERT, FILE_SYNCHRONOUS_IO_ALERT),
                (
                    FILE_NO_INTERMEDIATE_BUFFERING,
                    FILE_NO_INTERMEDIATE_BUFFERING,
                ),
                (
                    FILE_SYNCHRONOUS_IO_NONALERT | FILE_NON_DIRECTORY_FILE,
                    FILE_SYNCHRONOUS_IO_NONALERT,
                ),
                (FILE_DELETE_ON_CLOSE, 0),
                (FILE_RANDOM_ACCESS | FILE_NO_COMPRESSION, 0),
            ]
            .into_iter()
            .enumerate()
            {
                let h = create(
                    &mut ctx,
                    &name,
                    GENERIC_READ | GENERIC_WRITE,
                    CreationDisposition::CREATE_ALWAYS,
                    0,
                );
                assert!(CloseHandle(&mut ctx, HANDLE::from_raw(h)));
                let (status, h) = nt_open(
                    &mut ctx,
                    &name,
                    SYNCHRONIZE | GENERIC_WRITE | DELETE,
                    options,
                );
                assert_eq!(status, STATUS_SUCCESS, "[{i}] options {options:#x}");
                assert_eq!(
                    query_u32(&mut ctx, h, FILE_MODE_INFORMATION),
                    mode,
                    "[{i}] options {options:#x}"
                );
                assert!(CloseHandle(&mut ctx, HANDLE::from_raw(h)));
            }

            for (flags, mode) in [
                (0, FILE_SYNCHRONOUS_IO_NONALERT),
                (FILE_FLAG_OVERLAPPED, 0),
                (FILE_FLAG_RANDOM_ACCESS, FILE_SYNCHRONOUS_IO_NONALERT),
                (
                    FILE_FLAG_WRITE_THROUGH | FILE_FLAG_SEQUENTIAL_SCAN | FILE_FLAG_NO_BUFFERING,
                    FILE_WRITE_THROUGH
                        | FILE_SEQUENTIAL_ONLY
                        | FILE_NO_INTERMEDIATE_BUFFERING
                        | FILE_SYNCHRONOUS_IO_NONALERT,
                ),
            ] {
                let h = create(
                    &mut ctx,
                    &name,
                    GENERIC_READ,
                    CreationDisposition::OPEN_ALWAYS,
                    flags,
                );
                assert_eq!(
                    query_u32(&mut ctx, h, FILE_MODE_INFORMATION),
                    mode,
                    "CreateFileA flags {flags:#x}"
                );
                assert!(CloseHandle(&mut ctx, HANDLE::from_raw(h)));
            }
        },
    );
}

/// _test_completion_flags 4172-4185 on new handles: STATUS_SUCCESS in both places, Information
/// 4, no flags (Wine's server: alloc_fd_object starts fd->comp_flags at 0, and nothing here
/// sets them); a 3-byte buffer is STATUS_INFO_LENGTH_MISMATCH (default_fd_get_file_info).
#[test]
fn completion_flags_start_clear() {
    in_own_process(
        concat!(module_path!(), "::completion_flags_start_clear"),
        || {
            disk_store();
            let _drive = own_drive("completion");
            let mut ctx = context();
            for flags in [0, FILE_FLAG_OVERLAPPED] {
                let h = create_temp_file(&mut ctx, flags);
                fill(&mut ctx, INFO_AT, 4, 0xef);
                assert_eq!(
                    query_u32(&mut ctx, h, FILE_IO_COMPLETION_NOTIFICATION_INFORMATION),
                    0,
                    "flags {flags:#x}"
                );
                assert_eq!(
                    nt_query(
                        &mut ctx,
                        h,
                        INFO_AT,
                        3,
                        FILE_IO_COMPLETION_NOTIFICATION_INFORMATION
                    ),
                    (STATUS_INFO_LENGTH_MISMATCH, STATUS_INFO_LENGTH_MISMATCH, 0)
                );
                assert!(CloseHandle(&mut ctx, HANDLE::from_raw(h)));
            }
        },
    );
}

/// kernel32 tests pipe.c 1558-1565: CreatePipe's read end has SYNCHRONIZE | READ_CONTROL |
/// FILE_WRITE_ATTRIBUTES | FILE_READ_ATTRIBUTES | FILE_READ_PROPERTIES | FILE_READ_DATA, its
/// write end SYNCHRONIZE | READ_CONTROL | FILE_WRITE_ATTRIBUTES | FILE_READ_ATTRIBUTES |
/// FILE_WRITE_PROPERTIES | FILE_APPEND_DATA | FILE_WRITE_DATA; both opened
/// FILE_SYNCHRONOUS_IO_NONALERT (kernelbase CreatePipe). A CreateMailslot handle has
/// FILE_GENERIC_READ (Wine: kernel32 CreateMailslotW asks GENERIC_READ | SYNCHRONIZE,
/// FILE_SYNCHRONOUS_IO_NONALERT; server/mailslot.c mailslot_map_access). Their other classes
/// are refused and reported.
#[test]
fn pipe_ends_as_kernel32_tests_check_them() {
    in_own_process(
        concat!(module_path!(), "::pipe_ends_as_kernel32_tests_check_them"),
        || {
            disk_store();
            let _drive = own_drive("pipe");
            let mut ctx = context();
            assert!(CreatePipe(&mut ctx, PIPES_AT, PIPES_AT + 4, 0, 0));
            let (read, write) = (r32(&ctx, PIPES_AT), r32(&ctx, PIPES_AT + 4));
            assert_eq!(
                query_u32(&mut ctx, read, FILE_ACCESS_INFORMATION),
                0x0012_0189
            );
            assert_eq!(
                query_u32(&mut ctx, write, FILE_ACCESS_INFORMATION),
                0x0012_0196
            );
            for end in [read, write] {
                assert_eq!(
                    query_u32(&mut ctx, end, FILE_MODE_INFORMATION),
                    FILE_SYNCHRONOUS_IO_NONALERT
                );
                assert_eq!(
                    query_u32(&mut ctx, end, FILE_IO_COMPLETION_NOTIFICATION_INFORMATION),
                    0
                );
            }

            put_a(&mut ctx, NAME_AT, "\\\\.\\mailslot\\k32ntquery2");
            let slot = CreateMailslotA(&mut ctx, Ptr::new(NAME_AT), 0, 0, 0);
            assert!(!slot.is_invalid());
            let slot = slot.to_raw();
            assert_eq!(
                query_u32(&mut ctx, slot, FILE_ACCESS_INFORMATION),
                0x0012_0089
            );
            assert_eq!(
                query_u32(&mut ctx, slot, FILE_MODE_INFORMATION),
                FILE_SYNCHRONOUS_IO_NONALERT
            );
            assert_eq!(
                query_u32(&mut ctx, slot, FILE_IO_COMPLETION_NOTIFICATION_INFORMATION),
                0
            );

            let what = "NtQueryInformationFile of a pipe or mailslot for a class other";
            assert_eq!(hits(what), 0);
            for h in [read, slot] {
                assert_eq!(
                    nt_query(&mut ctx, h, BUF, 40, FILE_BASIC_INFORMATION),
                    (STATUS_NOT_IMPLEMENTED, STATUS_NOT_IMPLEMENTED, 0)
                );
            }
            assert_eq!(hits(what), 2);
        },
    );
}

/// A handle to an object that isn't a file is STATUS_OBJECT_TYPE_MISMATCH for every class (on
/// Windows: ntdll tests file.c 5861, NtQueryEaFile of INVALID_HANDLE_VALUE, the current
/// process; Wine's server finds no fd for an event, mutex, process, thread or token,
/// server/fd.c get_handle_fd_obj, and a mapping's fd has no get_file_info), with Status stored
/// and Information 0. A FindFirstFile handle is no kernel handle: STATUS_INVALID_HANDLE.
#[test]
fn objects_that_are_not_files_mismatch() {
    in_own_process(
        concat!(module_path!(), "::objects_that_are_not_files_mismatch"),
        || {
            disk_store();
            let _drive = own_drive("mismatch");
            let mut ctx = context();
            let event = CreateEventA(&mut ctx, Ptr::new(0), true, false, Ptr::new(0));
            let mutex = CreateMutexA(&mut ctx, Ptr::new(0), false, Ptr::new(0));
            let mapping = CreateFileMappingA(&mut ctx, HANDLE::invalid(), 0, 4, 0, 0x1000, 0);
            assert!(!event.is_invalid() && !mutex.is_invalid() && !mapping.is_invalid());
            let handles = [
                event.to_raw(),
                mutex.to_raw(),
                mapping.to_raw(),
                0xffff_ffff, // GetCurrentProcess()
                0xffff_fffe, // GetCurrentThread()
                0xffff_fffc, // GetCurrentProcessToken()
                crate::advapi32::TOKEN_HANDLE,
            ];
            for h in handles {
                for (len, class) in [
                    (4, FILE_ACCESS_INFORMATION),
                    (4, FILE_MODE_INFORMATION),
                    (40, FILE_BASIC_INFORMATION),
                ] {
                    assert_eq!(
                        nt_query(&mut ctx, h, BUF, len, class),
                        (STATUS_OBJECT_TYPE_MISMATCH, STATUS_OBJECT_TYPE_MISMATCH, 0),
                        "handle {h:#x} class {class}"
                    );
                }
            }
            let name = temp_name(&mut ctx);
            put_a(&mut ctx, NAME_AT, &name);
            let find = FindFirstFileA(&mut ctx, Ptr::new(NAME_AT), Ptr::new(BUF));
            assert!(!find.is_invalid());
            assert_eq!(
                nt_query(&mut ctx, find.to_raw(), INFO_AT, 4, FILE_ACCESS_INFORMATION),
                (STATUS_INVALID_HANDLE, STATUS_INVALID_HANDLE, 0)
            );
        },
    );
}

/// The handles winapi can't answer for are refused, reported: the standard handles (the
/// console, which Wine's server answers from its console objects) and a file msvcrt's
/// fopen/_open opened (msvcrt/stdio.rs adds its Object::File directly, with no CreateFile
/// access or mode recorded): STATUS_NOT_IMPLEMENTED, Status stored, Information 0.
#[test]
fn standard_and_msvcrt_handles_are_refused_reported() {
    in_own_process(
        concat!(
            module_path!(),
            "::standard_and_msvcrt_handles_are_refused_reported"
        ),
        || {
            disk_store();
            let drive = own_drive("refused");
            let mut ctx = context();
            let std_what = "NtQueryInformationFile of a standard handle (the console)";
            assert_eq!(hits(std_what), 0);
            let out = GetStdHandle(&mut ctx, -11i32 as u32);
            for (len, class) in [(4, FILE_ACCESS_INFORMATION), (40, FILE_BASIC_INFORMATION)] {
                assert_eq!(
                    nt_query(&mut ctx, out, BUF, len, class),
                    (STATUS_NOT_IMPLEMENTED, STATUS_NOT_IMPLEMENTED, 0)
                );
            }
            assert_eq!(hits(std_what), 2);

            let path = drive.join("TEMP").join("crt.dat");
            std::fs::write(&path, b"crt").unwrap();
            let file = host::fs::OpenOptions::new().read(true).open(&path).unwrap();
            let h = lock().objects.add(Object::File(file.into())).to_raw();
            let crt_what = "of a file msvcrt's fopen/_open opened";
            assert_eq!(hits(crt_what), 0);
            assert_eq!(
                nt_query(&mut ctx, h, INFO_AT, 4, FILE_MODE_INFORMATION),
                (STATUS_NOT_IMPLEMENTED, STATUS_NOT_IMPLEMENTED, 0)
            );
            assert_eq!(hits(crt_what), 1);
        },
    );
}

/// FileEaInformation: no extended attributes, EaSize 0 and Information 4 (Wine:
/// NtQueryInformationFile FileEaInformation, info_sizes); 3 bytes is
/// STATUS_INFO_LENGTH_MISMATCH.
#[test]
fn ea_information_is_empty() {
    in_own_process(concat!(module_path!(), "::ea_information_is_empty"), || {
        disk_store();
        let _drive = own_drive("ea");
        let mut ctx = context();
        let h = create_temp_file(&mut ctx, 0);
        assert_eq!(query_u32(&mut ctx, h, FILE_EA_INFORMATION), 0);
        assert_eq!(
            nt_query(&mut ctx, h, INFO_AT, 3, FILE_EA_INFORMATION),
            (STATUS_INFO_LENGTH_MISMATCH, STATUS_INFO_LENGTH_MISMATCH, 0)
        );
    });
}

/// test_file_stat_information 4529-4576 on a file of 5 bytes with three different times: each
/// field agrees with GetFileInformationByHandle's (FileId with the file index, the three times,
/// the size, the attributes, the links), ReparseTag 0, EffectiveAccess FILE_ALL_ACCESS
/// (Wine's FIXME); FileId is FileInternalInformation's, Information the structure's 72 bytes.
/// One link is a reported difference (st_nlink in Wine). GetFileInformationByHandle had zero
/// times (issue 2670).
#[test]
fn stat_information_as_ntdll_tests_check_it() {
    in_own_process(
        concat!(module_path!(), "::stat_information_as_ntdll_tests_check_it"),
        || {
            disk_store();
            let _drive = own_drive("stat");
            let mut ctx = context();
            let h = create_temp_file(&mut ctx, 0);
            put_a(&mut ctx, BUF, "hello");
            assert_ne!(
                WriteFile(
                    &mut ctx,
                    h,
                    Ptr::new(BUF),
                    5,
                    Ptr::new(WRITTEN_AT),
                    Ptr::new(0)
                ),
                0
            );
            let times: [u64; 3] = [
                0x01d0_0000_1111_0000,
                0x01d0_0000_2222_0000,
                0x01d0_0000_3333_0000,
            ];
            for (i, t) in times.iter().enumerate() {
                ctx.memory.write::<u64>(TIMES_AT + 8 * i as u32, *t);
            }
            assert!(SetFileTime(
                &mut ctx,
                HANDLE::from_raw(h),
                TIMES_AT,
                TIMES_AT + 8,
                TIMES_AT + 16
            ));
            let links = "NumberOfLinks (FileStatInformation)";
            assert_eq!(hits(links), 0);
            fill(&mut ctx, BUF, 72, 0x11);
            assert_eq!(
                nt_query(&mut ctx, h, BUF, 72, FILE_STAT_INFORMATION),
                (STATUS_SUCCESS, STATUS_SUCCESS, 72)
            );
            assert_eq!(hits(links), 1);
            let by_handle_links = "NumberOfLinks (GetFileInformationByHandle) is always 1";
            assert_eq!(hits(by_handle_links), 0);
            fill(&mut ctx, INFO_AT, 52, 0x22);
            assert!(GetFileInformationByHandle(
                &mut ctx,
                HANDLE::from_raw(h),
                Ptr::new(INFO_AT)
            ));
            assert_eq!(hits(by_handle_links), 1);
            let index =
                u64::from(r32(&ctx, INFO_AT + 44)) << 32 | u64::from(r32(&ctx, INFO_AT + 48));
            assert_eq!(r64(&ctx, BUF), index, "FileId");
            for (i, at) in [(0, 4), (1, 12), (2, 20)] {
                let by_handle = r64(&ctx, INFO_AT + at);
                assert_eq!(r64(&ctx, BUF + 8 + 8 * i), by_handle, "time {i}");
                assert_eq!(by_handle, times[i as usize], "time {i} as set");
            }
            assert_eq!(r64(&ctx, BUF + 48), 5, "EndOfFile");
            assert_eq!(r32(&ctx, INFO_AT + 36), 5);
            assert_eq!(r32(&ctx, BUF + 56), r32(&ctx, INFO_AT), "FileAttributes");
            assert_eq!(r32(&ctx, BUF + 60), 0, "ReparseTag");
            assert_eq!(
                r32(&ctx, BUF + 64),
                r32(&ctx, INFO_AT + 40),
                "NumberOfLinks"
            );
            assert_eq!(r32(&ctx, BUF + 68), FILE_ALL_ACCESS, "EffectiveAccess");

            // FileId is FileInternalInformation's IndexNumber.
            fill(&mut ctx, INFO_AT, 8, 0x33);
            assert_eq!(
                nt_query(&mut ctx, h, INFO_AT, 8, FILE_INTERNAL_INFORMATION),
                (STATUS_SUCCESS, STATUS_SUCCESS, 8)
            );
            assert_eq!(r64(&ctx, INFO_AT), index);
        },
    );
}

/// The file information classes' reported differences, each named by the call that meets it:
/// AllocationSize rounded from EndOfFile and NumberOfLinks 1 (GetFileInformationByHandleEx
/// FileStandardInfo), ChangeTime the last write time (FileBasicInfo).
#[test]
fn file_information_differences_are_reported() {
    in_own_process(
        concat!(
            module_path!(),
            "::file_information_differences_are_reported"
        ),
        || {
            disk_store();
            let _drive = own_drive("differs");
            let mut ctx = context();
            let h = create_temp_file(&mut ctx, 0);
            put_a(&mut ctx, BUF, "hello");
            assert_ne!(
                WriteFile(
                    &mut ctx,
                    h,
                    Ptr::new(BUF),
                    5,
                    Ptr::new(WRITTEN_AT),
                    Ptr::new(0)
                ),
                0
            );
            let alloc = "AllocationSize (file information classes) is EndOfFile rounded up";
            let links = "NumberOfLinks (FileStandardInformation) is always 1";
            let change = "ChangeTime (file information classes) is the last write time";
            assert_eq!((hits(alloc), hits(links), hits(change)), (0, 0, 0));
            fill(&mut ctx, INFO_AT, 24, 0x11);
            assert!(GetFileInformationByHandleEx(
                &mut ctx,
                h,
                FILE_STANDARD_INFO,
                INFO_AT,
                24
            ));
            assert_eq!(r64(&ctx, INFO_AT), 4096, "AllocationSize");
            assert_eq!(r64(&ctx, INFO_AT + 8), 5, "EndOfFile");
            assert_eq!(r32(&ctx, INFO_AT + 16), 1, "NumberOfLinks");
            assert_eq!((hits(alloc), hits(links), hits(change)), (1, 1, 0));
            fill(&mut ctx, INFO_AT, 40, 0x11);
            assert!(GetFileInformationByHandleEx(
                &mut ctx,
                h,
                FILE_BASIC_INFO,
                INFO_AT,
                40
            ));
            assert_eq!(
                r64(&ctx, INFO_AT + 24),
                r64(&ctx, INFO_AT + 16),
                "ChangeTime"
            );
            assert_eq!((hits(alloc), hits(links), hits(change)), (1, 1, 1));
        },
    );
}

/// A directory only THESEUS_OVERLAY has, opened with FILE_FLAG_BACKUP_SEMANTICS:
/// GetFileInformationByHandle reports it a directory of size 0 (kernel32 tests file.c
/// test_CreateFileA 1436-1442), as GetFileInformationByHandleEx does, both by the merged view.
#[test]
fn overlay_directory_handle_is_a_directory() {
    in_own_process(
        concat!(module_path!(), "::overlay_directory_handle_is_a_directory"),
        || {
            disk_store();
            let drive = own_drive("ovdir");
            std::fs::create_dir_all(drive.join("ov").join("TEMP").join("OVDIR")).unwrap();
            // Safety: this test's own process, before the overlay is first read.
            unsafe { envvar::set_var("THESEUS_OVERLAY", "ov") };
            let mut ctx = context();
            let h = create(
                &mut ctx,
                "C:\\TEMP\\OVDIR",
                GENERIC_READ,
                CreationDisposition::OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
            );
            assert!(!drive.join("TEMP").join("OVDIR").exists());
            fill(&mut ctx, INFO_AT, 52, 0x22);
            assert!(GetFileInformationByHandle(
                &mut ctx,
                HANDLE::from_raw(h),
                Ptr::new(INFO_AT)
            ));
            assert_eq!(
                r32(&ctx, INFO_AT) & FILE_ATTRIBUTE_DIRECTORY,
                FILE_ATTRIBUTE_DIRECTORY
            );
            assert_eq!([r32(&ctx, INFO_AT + 32), r32(&ctx, INFO_AT + 36)], [0, 0]);
            fill(&mut ctx, BUF, 40, 0x11);
            assert!(GetFileInformationByHandleEx(
                &mut ctx,
                h,
                FILE_BASIC_INFO,
                BUF,
                40
            ));
            assert_eq!(
                r32(&ctx, BUF + 32) & FILE_ATTRIBUTE_DIRECTORY,
                FILE_ATTRIBUTE_DIRECTORY
            );
        },
    );
}

/// GetFileInformationByHandle reports a read-only file's FILE_ATTRIBUTE_READONLY beside ARCHIVE
/// (issue 2701). Wine: dlls/ntdll/unix/file.c get_file_attributes.
#[test]
fn by_handle_information_reports_read_only() {
    in_own_process(
        concat!(module_path!(), "::by_handle_information_reports_read_only"),
        || {
            disk_store();
            let _drive = own_drive("ro");
            let mut ctx = context();
            let name = temp_name(&mut ctx);
            let h = create(
                &mut ctx,
                &name,
                GENERIC_READ,
                CreationDisposition::OPEN_EXISTING,
                0,
            );
            put_a(&mut ctx, NAME_AT, &name);
            assert!(SetFileAttributesA(&mut ctx, Ptr::new(NAME_AT), 0x21));
            assert!(GetFileInformationByHandle(
                &mut ctx,
                HANDLE::from_raw(h),
                Ptr::new(INFO_AT)
            ));
            assert_eq!(r32(&ctx, INFO_AT), 0x21, "ARCHIVE | READONLY");
        },
    );
}
