//! ntdll's NtQueryInformationFile (ntquery_file.rs; issue 2538) and GetFileInformationByHandle's
//! serial number and file index (issue 2536). Expected values are Wine's tests' (Windows'
//! behaviour): ntdll tests file.c test_file_name_information 3895-3925,
//! test_file_all_name_information 4085-4115, test_file_id_information 4422-4459 and
//! test_file_attribute_tag_information 4484-4504; where a value is Wine's implementation's, its
//! function is named. A topic module of its own.
// provenance: wine-data dlls/ntdll/tests/file.c (test expectations)

use super::*;
use crate::test_util::{context, in_own_process};
use crate::{HANDLE, Ptr};

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const SHARE_ALL: u32 = 7;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
const FILE_ATTRIBUTE_ARCHIVE: u32 = 0x20;
const FILE_ATTRIBUTE_NOT_CONTENT_INDEXED: u32 = 0x2000;

const FILE_DIRECTORY_INFORMATION: u32 = 1;
const FILE_BASIC_INFORMATION: u32 = 4;
const FILE_STANDARD_INFORMATION: u32 = 5;
const FILE_INTERNAL_INFORMATION: u32 = 6;
const FILE_ACCESS_INFORMATION: u32 = 8;
const FILE_NAME_INFORMATION: u32 = 9;
const FILE_POSITION_INFORMATION: u32 = 14;
const FILE_ALL_INFORMATION: u32 = 18;
const FILE_END_OF_FILE_INFORMATION: u32 = 20;
const FILE_NETWORK_OPEN_INFORMATION: u32 = 34;
const FILE_ATTRIBUTE_TAG_INFORMATION: u32 = 35;
const FILE_ID_INFORMATION: u32 = 59;
const FILE_MAXIMUM_INFORMATION: u32 = 84;
/// GetFileInformationByHandleEx's FileIdInfo.
const FILE_ID_INFO: u32 = 18;

const STATUS_SUCCESS: u32 = 0;
const STATUS_BUFFER_OVERFLOW: u32 = 0x8000_0005;
const STATUS_NOT_IMPLEMENTED: u32 = 0xc000_0002;
const STATUS_INVALID_INFO_CLASS: u32 = 0xc000_0003;
const STATUS_INFO_LENGTH_MISMATCH: u32 = 0xc000_0004;
const STATUS_ACCESS_VIOLATION: u32 = 0xc000_0005;
const STATUS_INVALID_HANDLE: u32 = 0xc000_0008;

const NAME_AT: u32 = 0x2000;
const PREFIX_AT: u32 = 0x2200;
const TEMP_NAME_AT: u32 = 0x2400;
const BUF: u32 = 0x3000;
const INFO_AT: u32 = 0x3800;
const IO: u32 = 0x4000;
const WRITTEN_AT: u32 = 0x4100;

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

fn r16(ctx: &runtime::Context, addr: u32) -> u16 {
    ctx.memory.read::<u16>(addr)
}

fn r32(ctx: &runtime::Context, addr: u32) -> u32 {
    ctx.memory.read::<u32>(addr)
}

fn r64(ctx: &runtime::Context, addr: u32) -> u64 {
    ctx.memory.read::<u64>(addr)
}

fn wide(ctx: &runtime::Context, addr: u32, bytes: u32) -> String {
    let units: Vec<u16> = (0..bytes / 2).map(|i| r16(ctx, addr + 2 * i)).collect();
    String::from_utf16_lossy(&units)
}

/// A fresh C: drive with C:\TEMP (GetTempPath's directory), made the current directory.
fn own_drive(tag: &str) -> std::path::PathBuf {
    let dir = super::test_tmpdir::fresh_dir(&format!("winapi-k32ntquery-{tag}"));
    std::fs::create_dir_all(dir.join("TEMP")).unwrap();
    init_state(0x40_0000, 0..0);
    dir
}

/// GetTempFileNameA(GetTempPathA(), "abc", 0): the file the Wine tests make.
fn temp_file(ctx: &mut runtime::Context) -> String {
    assert!(GetTempPathA(ctx, 260, NAME_AT) != 0);
    put_a(ctx, PREFIX_AT, "abc");
    assert!(GetTempFileNameA(ctx, NAME_AT, PREFIX_AT, 0, TEMP_NAME_AT) != 0);
    ctx.memory.read_str(TEMP_NAME_AT)
}

fn open(ctx: &mut runtime::Context, name: &str, access: u32, flags: u32) -> HANDLE {
    put_a(ctx, NAME_AT, name);
    let h = CreateFileA(
        ctx,
        Ptr::new(NAME_AT),
        access,
        SHARE_ALL,
        Ptr::new(0),
        Ok(CreationDisposition::OPEN_EXISTING),
        flags,
        0,
    );
    assert!(!h.is_invalid(), "CreateFileA({name}): {}", last_error());
    h
}

/// NtQueryInformationFile through ntdll's export, the IO_STATUS_BLOCK filled with 0xcc first:
/// (status, io.Status, io.Information).
fn nt_query(ctx: &mut runtime::Context, h: u32, buf: u32, len: u32, class: u32) -> (u32, u32, u32) {
    fill(ctx, IO, 8, 0xcc);
    let status = crate::ntdll::NtQueryInformationFile(ctx, h, IO, buf, len, class);
    (status, r32(ctx, IO), r32(ctx, IO + 4))
}

/// test_file_name_information 3895-3925 on a temp file: one byte short of the structure, the
/// structure alone (the name cut after two characters), then room for the whole name.
#[test]
fn name_information_as_ntdll_tests_check_it() {
    in_own_process(
        concat!(module_path!(), "::name_information_as_ntdll_tests_check_it"),
        || {
            let _drive = own_drive("name");
            let mut ctx = context();
            let file = temp_file(&mut ctx);
            let expected = file.strip_prefix("C:").unwrap().to_string();
            let h = open(&mut ctx, &file, GENERIC_READ, 0).to_raw();

            let (status, io_status, _) = nt_query(&mut ctx, h, BUF, 7, FILE_NAME_INFORMATION);
            assert_eq!((status, io_status), (STATUS_INFO_LENGTH_MISMATCH, status));

            fill(&mut ctx, BUF, 0x200, 0xcc);
            let (status, io_status, information) =
                nt_query(&mut ctx, h, BUF, 8, FILE_NAME_INFORMATION);
            assert_eq!(status, STATUS_BUFFER_OVERFLOW);
            assert_eq!(io_status, STATUS_BUFFER_OVERFLOW);
            assert_eq!(r32(&ctx, BUF), 2 * expected.len() as u32);
            assert_eq!(r16(&ctx, BUF + 4 + 4), 0xcccc, "FileName[2] untouched");
            assert_eq!(
                char::from_u32(u32::from(r16(&ctx, BUF + 4 + 2))),
                expected.chars().nth(1)
            );
            assert_eq!(information, 8);

            fill(&mut ctx, BUF, 0x200, 0xcc);
            let (status, io_status, information) =
                nt_query(&mut ctx, h, BUF, 0x200, FILE_NAME_INFORMATION);
            assert_eq!((status, io_status), (STATUS_SUCCESS, STATUS_SUCCESS));
            let len = r32(&ctx, BUF);
            assert_eq!(len, 2 * expected.len() as u32);
            assert_eq!(r16(&ctx, BUF + 4 + len), 0xcccc, "no terminator");
            assert!(wide(&ctx, BUF + 4, len).eq_ignore_ascii_case(&expected));
            assert_eq!(information, 4 + len);
        },
    );
}

/// test_file_all_name_information 4085-4115: FILE_ALL_INFORMATION's name (FileName at 100), cut
/// and whole, on a directory handle; and the structure's other parts as Wine's
/// NtQueryInformationFile fills them (Standard at 40: Directory TRUE; Ea 0, Access 0, Mode 0,
/// Alignment 1, its FIXMEs).
#[test]
fn all_information_as_ntdll_tests_check_it() {
    in_own_process(
        concat!(module_path!(), "::all_information_as_ntdll_tests_check_it"),
        || {
            let _drive = own_drive("all");
            let mut ctx = context();
            let h = open(
                &mut ctx,
                "C:\\TEMP",
                GENERIC_READ,
                FILE_FLAG_BACKUP_SEMANTICS,
            )
            .to_raw();
            let expected = "\\TEMP";

            let (status, _, _) = nt_query(&mut ctx, h, BUF, 103, FILE_ALL_INFORMATION);
            assert_eq!(status, STATUS_INFO_LENGTH_MISMATCH);

            fill(&mut ctx, BUF, 0x200, 0xcc);
            let (status, io_status, information) =
                nt_query(&mut ctx, h, BUF, 104, FILE_ALL_INFORMATION);
            assert_eq!((status, io_status), (STATUS_BUFFER_OVERFLOW, status));
            assert_eq!(r32(&ctx, BUF + 96), 2 * expected.len() as u32);
            assert_eq!(r16(&ctx, BUF + 100 + 4), 0xcccc, "FileName[2] untouched");
            assert_eq!(r16(&ctx, BUF + 100 + 2), u16::from(b'T'));
            assert_eq!(information, 104);

            fill(&mut ctx, BUF, 0x200, 0xcc);
            let (status, io_status, information) =
                nt_query(&mut ctx, h, BUF, 0x200, FILE_ALL_INFORMATION);
            assert_eq!((status, io_status), (STATUS_SUCCESS, STATUS_SUCCESS));
            let len = r32(&ctx, BUF + 96);
            assert_eq!(len, 2 * expected.len() as u32);
            assert_eq!(r16(&ctx, BUF + 100 + len), 0xcccc);
            assert!(wide(&ctx, BUF + 100, len).eq_ignore_ascii_case(expected));
            assert_eq!(information, 100 + len);
            // Basic: a directory's attributes; Standard: sizes 0, one link, Directory.
            assert_eq!(r32(&ctx, BUF + 32), FILE_ATTRIBUTE_DIRECTORY);
            assert_eq!((r64(&ctx, BUF + 40), r64(&ctx, BUF + 48)), (0, 0));
            assert_eq!(r32(&ctx, BUF + 56), 1);
            assert_eq!(ctx.memory.read::<u8>(BUF + 60), 0, "DeletePending");
            assert_eq!(ctx.memory.read::<u8>(BUF + 61), 1, "Directory");
            assert_eq!(
                [r32(&ctx, BUF + 72), r32(&ctx, BUF + 76)],
                [0, 0],
                "Ea, Access"
            );
            assert_eq!(r32(&ctx, BUF + 88), 0, "Mode");
            assert_eq!(r32(&ctx, BUF + 92), 1, "AlignmentRequirement");
        },
    );
}

/// test_file_id_information 4422-4459 (issue 2536): FileIdInformation's VolumeSerialNumber is
/// GetFileInformationByHandle's dwVolumeSerialNumber (its high half filled), its FileId's low
/// 64 bits nFileIndexLow/High and the rest 0; GetFileInformationByHandleEx FileIdInfo and
/// FileInternalInformation report the same; the serial is GetVolumeInformation's for C:.
#[test]
fn id_information_agrees_with_by_handle_information() {
    in_own_process(
        concat!(
            module_path!(),
            "::id_information_agrees_with_by_handle_information"
        ),
        || {
            let _drive = own_drive("id");
            let mut ctx = context();
            let file = temp_file(&mut ctx);
            let h = open(&mut ctx, &file, GENERIC_READ, 0);

            fill(&mut ctx, BUF, 24, 0x11);
            let (status, _, information) =
                nt_query(&mut ctx, h.to_raw(), BUF, 24, FILE_ID_INFORMATION);
            assert_eq!((status, information), (STATUS_SUCCESS, 24));

            fill(&mut ctx, INFO_AT, 52, 0x22);
            assert!(GetFileInformationByHandle(&mut ctx, h, Ptr::new(INFO_AT)));
            let serial = r32(&ctx, INFO_AT + 28);
            let (index_high, index_low) = (r32(&ctx, INFO_AT + 44), r32(&ctx, INFO_AT + 48));
            assert_eq!(r32(&ctx, BUF), serial);
            assert_ne!(r32(&ctx, BUF + 4), 0x1111_1111);
            assert_eq!(
                [r32(&ctx, BUF + 8), r32(&ctx, BUF + 12)],
                [index_low, index_high]
            );
            assert_eq!([r32(&ctx, BUF + 16), r32(&ctx, BUF + 20)], [0, 0]);
            assert_ne!((u64::from(index_high) << 32) | u64::from(index_low), 0);

            // The same through GetFileInformationByHandleEx and FileInternalInformation.
            fill(&mut ctx, INFO_AT, 24, 0x33);
            assert!(GetFileInformationByHandleEx(
                &mut ctx,
                h.to_raw(),
                FILE_ID_INFO,
                INFO_AT,
                24
            ));
            assert_eq!(r64(&ctx, INFO_AT), r64(&ctx, BUF));
            assert_eq!(r64(&ctx, INFO_AT + 8), r64(&ctx, BUF + 8));
            let (status, _, _) =
                nt_query(&mut ctx, h.to_raw(), INFO_AT, 8, FILE_INTERNAL_INFORMATION);
            assert_eq!(status, STATUS_SUCCESS);
            assert_eq!(r64(&ctx, INFO_AT), r64(&ctx, BUF + 8));

            // GetVolumeInformationA("C:\\")'s serial number.
            put_a(&mut ctx, NAME_AT, "C:\\");
            assert!(super::GetVolumeInformationA(
                &mut ctx, NAME_AT, 0, 0, INFO_AT, 0, 0, 0, 0
            ));
            assert_eq!(r32(&ctx, INFO_AT), serial);
        },
    );
}

/// test_file_attribute_tag_information 4484-4504: one byte short, a handle that names nothing,
/// then a temp file's attributes (archive, the content-indexing bit aside) and no reparse tag.
#[test]
fn attribute_tag_information_as_ntdll_tests_check_it() {
    in_own_process(
        concat!(
            module_path!(),
            "::attribute_tag_information_as_ntdll_tests_check_it"
        ),
        || {
            let _drive = own_drive("tag");
            let mut ctx = context();
            let file = temp_file(&mut ctx);
            let h = open(&mut ctx, &file, GENERIC_READ, 0).to_raw();
            let tag = FILE_ATTRIBUTE_TAG_INFORMATION;
            assert_eq!(
                nt_query(&mut ctx, h, BUF, 7, tag).0,
                STATUS_INFO_LENGTH_MISMATCH
            );
            assert_eq!(
                nt_query(&mut ctx, 0xdead_beef, BUF, 8, tag).0,
                STATUS_INVALID_HANDLE
            );
            fill(&mut ctx, BUF, 8, 0x11);
            assert_eq!(nt_query(&mut ctx, h, BUF, 8, tag).0, STATUS_SUCCESS);
            assert_eq!(
                r32(&ctx, BUF) & !FILE_ATTRIBUTE_NOT_CONTENT_INDEXED,
                FILE_ATTRIBUTE_ARCHIVE
            );
            assert_eq!(r32(&ctx, BUF + 4), 0, "ReparseTag");
        },
    );
}

/// The order of Wine's checks (dlls/ntdll/unix/file.c NtQueryInformationFile): Information 0
/// first; a class out of range (STATUS_INVALID_INFO_CLASS), then the class's size
/// (STATUS_INFO_LENGTH_MISMATCH), then the handle (STATUS_INVALID_HANDLE), then a class its
/// switch lacks (STATUS_NOT_IMPLEMENTED, the buffer unread); Status always stored. An
/// IO_STATUS_BLOCK or buffer outside memory is the kernel probe's STATUS_ACCESS_VIOLATION.
#[test]
fn checks_in_wine_order() {
    in_own_process(concat!(module_path!(), "::checks_in_wine_order"), || {
        let _drive = own_drive("order");
        let mut ctx = context();
        let file = temp_file(&mut ctx);
        let h = open(&mut ctx, &file, GENERIC_READ, 0).to_raw();
        let bad = 0xdead_beef;
        let checks = [
            (h, BUF, 0x100, 0, STATUS_INVALID_INFO_CLASS),
            (
                bad,
                0,
                0,
                FILE_MAXIMUM_INFORMATION,
                STATUS_INVALID_INFO_CLASS,
            ),
            (
                bad,
                0,
                39,
                FILE_BASIC_INFORMATION,
                STATUS_INFO_LENGTH_MISMATCH,
            ),
            (
                bad,
                0,
                0,
                FILE_DIRECTORY_INFORMATION,
                STATUS_INFO_LENGTH_MISMATCH,
            ),
            (bad, BUF, 40, FILE_BASIC_INFORMATION, STATUS_INVALID_HANDLE),
            // A wineserver class: no size check, the handle is checked.
            (bad, 0, 0, FILE_ACCESS_INFORMATION, STATUS_INVALID_HANDLE),
            (h, 0, 72, FILE_DIRECTORY_INFORMATION, STATUS_NOT_IMPLEMENTED),
            (h, 0, 40, FILE_BASIC_INFORMATION, STATUS_ACCESS_VIOLATION),
        ];
        for (handle, buf, len, class, want) in checks {
            let (status, io_status, information) = nt_query(&mut ctx, handle, buf, len, class);
            assert_eq!(status, want, "class {class} len {len}");
            assert_eq!(io_status, want, "class {class}: io.Status");
            assert_eq!(information, 0, "class {class}: io.Information");
        }
        let status =
            crate::ntdll::NtQueryInformationFile(&mut ctx, h, 0, BUF, 40, FILE_BASIC_INFORMATION);
        assert_eq!(status, STATUS_ACCESS_VIOLATION, "no IO_STATUS_BLOCK");
    });
}

/// A file's fixed-size classes after writing 5 bytes and moving to offset 2 (Wine:
/// fill_file_info and NtQueryInformationFile's cases; Information is the structure's size):
/// Basic's archive attribute, Standard's EndOfFile and one link, Position 2, EndOfFile 5,
/// NetworkOpen's EndOfFile and attributes.
#[test]
fn file_classes_report_size_and_position() {
    in_own_process(
        concat!(module_path!(), "::file_classes_report_size_and_position"),
        || {
            let _drive = own_drive("fixed");
            let mut ctx = context();
            let file = temp_file(&mut ctx);
            let h = open(&mut ctx, &file, GENERIC_READ | GENERIC_WRITE, 0);
            put_a(&mut ctx, INFO_AT, "hello");
            let wrote = WriteFile(
                &mut ctx,
                h.to_raw(),
                Ptr::new(INFO_AT),
                5,
                Ptr::new(WRITTEN_AT),
                Ptr::new(0),
            );
            assert_ne!(wrote, 0);
            assert_eq!(
                SetFilePointer(&mut ctx, h, 2, Ptr::new(0), Ok(MoveMethod::FILE_BEGIN)),
                2
            );
            let h = h.to_raw();

            let (status, _, information) = nt_query(&mut ctx, h, BUF, 40, FILE_BASIC_INFORMATION);
            assert_eq!((status, information), (STATUS_SUCCESS, 40));
            assert_eq!(r32(&ctx, BUF + 32), FILE_ATTRIBUTE_ARCHIVE);

            let (status, _, information) =
                nt_query(&mut ctx, h, BUF, 24, FILE_STANDARD_INFORMATION);
            assert_eq!((status, information), (STATUS_SUCCESS, 24));
            assert_eq!(r64(&ctx, BUF + 8), 5, "EndOfFile");
            assert_eq!(r32(&ctx, BUF + 16), 1, "NumberOfLinks");
            assert_eq!(ctx.memory.read::<u8>(BUF + 21), 0, "Directory");

            let (status, _, information) = nt_query(&mut ctx, h, BUF, 8, FILE_POSITION_INFORMATION);
            assert_eq!((status, information), (STATUS_SUCCESS, 8));
            assert_eq!(r64(&ctx, BUF), 2);

            let (status, _, _) = nt_query(&mut ctx, h, BUF, 8, FILE_END_OF_FILE_INFORMATION);
            assert_eq!(status, STATUS_SUCCESS);
            assert_eq!(r64(&ctx, BUF), 5);

            let (status, _, information) =
                nt_query(&mut ctx, h, BUF, 56, FILE_NETWORK_OPEN_INFORMATION);
            assert_eq!((status, information), (STATUS_SUCCESS, 56));
            assert_eq!(r64(&ctx, BUF + 40), 5, "EndOfFile");
            assert_eq!(r32(&ctx, BUF + 48), FILE_ATTRIBUTE_ARCHIVE);
        },
    );
}
