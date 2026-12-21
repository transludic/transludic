//! ntdll's NtQueryInformationFile (issue 2538: missing, GetProcAddress gave Wine's kernel32
//! tests file.c test_hard_link NULL and its call read an unset FILE_NAME_INFORMATION). The
//! classes are answered from what byhandle_info.rs reports for GetFileInformationByHandleEx (the
//! same facts and structure writers), with NT's status codes and IO_STATUS_BLOCK: Status on
//! every return, Information the bytes written (0 on a failure, except the name classes'
//! partial copy).
// provenance: wine-informed dlls/ntdll/unix/file.c NtQueryInformationFile fill_file_info server_get_name_info, server/fd.c default_fd_get_file_info

use std::io::Seek;
use std::path::{Path, PathBuf};

use runtime::Context;

use super::byhandle_info::{self as by, FileFacts};
use super::{Object, lock};

const STATUS_SUCCESS: u32 = 0;
const STATUS_BUFFER_OVERFLOW: u32 = 0x8000_0005;
const STATUS_NOT_IMPLEMENTED: u32 = 0xc000_0002;
const STATUS_INVALID_INFO_CLASS: u32 = 0xc000_0003;
const STATUS_INFO_LENGTH_MISMATCH: u32 = 0xc000_0004;
const STATUS_ACCESS_VIOLATION: u32 = 0xc000_0005;
const STATUS_INVALID_HANDLE: u32 = 0xc000_0008;

/// FileMaximumInformation (include/winternl.h): one past the last class.
const FILE_MAXIMUM_INFORMATION: u32 = 84;

/// FILE_ALL_ACCESS: FILE_STAT_INFORMATION's EffectiveAccess as Wine reports it (its FIXME).
const FILE_ALL_ACCESS: u32 = 0x001f_01ff;

/// The 32-bit size of each class's structure that NtQueryInformationFile checks the buffer
/// against before anything else (Wine's info_sizes; a variable tail counts its first element,
/// FILE_RENAME_INFORMATION, FILE_NAMES_INFORMATION and FILE_STREAM_INFORMATION's minus it).
/// 0: a class the wineserver answers (or refuses), with no size check here.
fn fixed_size(class: u32) -> u32 {
    match class {
        1 | 2 => 72,   // FILE_(FULL_)DIRECTORY_INFORMATION
        3 => 96,       // FILE_BOTH_DIRECTORY_INFORMATION
        4 => 40,       // FILE_BASIC_INFORMATION
        5 => 24,       // FILE_STANDARD_INFORMATION
        6 | 14 => 8,   // FILE_INTERNAL_INFORMATION, FILE_POSITION_INFORMATION
        7 | 17 => 4,   // FILE_EA_INFORMATION, FILE_ALIGNMENT_INFORMATION
        9 => 8,        // FILE_NAME_INFORMATION
        10 | 12 => 14, // FILE_RENAME_INFORMATION, FILE_NAMES_INFORMATION
        13 => 1,       // FILE_DISPOSITION_INFORMATION
        15 => 12,      // FILE_FULL_EA_INFORMATION
        18 => 104,     // FILE_ALL_INFORMATION
        19 | 20 => 8,  // FILE_ALLOCATION_INFORMATION, FILE_END_OF_FILE_INFORMATION
        22 => 30,      // FILE_STREAM_INFORMATION
        23 | 35 => 8,  // FILE_PIPE_INFORMATION, FILE_ATTRIBUTE_TAG_INFORMATION
        24 => 40,      // FILE_PIPE_LOCAL_INFORMATION
        26 | 59 => 24, // FILE_MAILSLOT_QUERY_INFORMATION, FILE_ID_INFORMATION
        34 => 56,      // FILE_NETWORK_OPEN_INFORMATION
        68 => 72,      // FILE_STAT_INFORMATION
        _ => 0,
    }
}

/// NtQueryInformationFile(handle, io, buffer, length, class): the class's structure for an
/// open file or directory. The answered classes are those Wine's switch has: Basic, Standard,
/// Internal, Ea, Name, Position, All, EndOfFile, NetworkOpen, AttributeTag, Id, Stat.
// Wine: dlls/ntdll/unix/file.c NtQueryInformationFile
pub(crate) fn nt_query_information_file(
    ctx: &mut Context,
    handle: u32,
    io: u32,
    buf: u32,
    len: u32,
    class: u32,
) -> u32 {
    // Wine's first store is io->Information = 0; an IO_STATUS_BLOCK that can't take it is the
    // NT kernel's probe failure.
    if !put_io(ctx, io, None, 0) {
        return STATUS_ACCESS_VIOLATION;
    }
    let (status, information) = answer(ctx, handle, buf, len, class);
    put_io(ctx, io, Some(status), information);
    status
}

/// Store the IO_STATUS_BLOCK's Status (when given) and Information; false when it isn't
/// writable guest memory.
fn put_io(ctx: &mut Context, io: u32, status: Option<u32>, information: u32) -> bool {
    if io < 0x1000 {
        return false;
    }
    let Some(block) = crate::guest::bytes_mut(&mut ctx.memory, io, 8) else {
        return false;
    };
    if let Some(status) = status {
        for (d, s) in block.iter_mut().zip(status.to_le_bytes()) {
            *d = s;
        }
    }
    for (d, s) in block.iter_mut().skip(4).zip(information.to_le_bytes()) {
        *d = s;
    }
    true
}

/// The status and the IO_STATUS_BLOCK's Information, in Wine's order of checks: the class,
/// the buffer's size, the handle, then the class's answer.
fn answer(ctx: &mut Context, handle: u32, buf: u32, len: u32, class: u32) -> (u32, u32) {
    if class == 0 || class >= FILE_MAXIMUM_INFORMATION {
        return (STATUS_INVALID_INFO_CLASS, 0);
    }
    let size = fixed_size(class);
    if size != 0 && len < size {
        return (STATUS_INFO_LENGTH_MISMATCH, 0);
    }
    let path = match file_path(handle) {
        Ok(path) => path,
        Err(status) => return (status, 0),
    };
    if !answered(class) {
        // Wine's switch has no case for these (its default, or the server's get_file_info, is
        // STATUS_NOT_IMPLEMENTED); the server answers FileAccessInformation,
        // FileModeInformation and FileIoCompletionNotificationInformation, which winapi
        // doesn't.
        if matches!(class, 8 | 16 | 41) {
            crate::faked::faked!(
                "kernel32",
                "NtQueryInformationFile FileAccess/FileMode/FileIoCompletionNotificationInformation (the wineserver's classes): STATUS_NOT_IMPLEMENTED"
            );
        }
        log::warn!("NtQueryInformationFile class {class}: STATUS_NOT_IMPLEMENTED");
        return (STATUS_NOT_IMPLEMENTED, 0);
    }
    // The NT kernel probes the caller's buffer: a range outside the process's memory is
    // STATUS_ACCESS_VIOLATION (no fault, no fake).
    if buf < 0x1000 {
        return (STATUS_ACCESS_VIOLATION, 0);
    }
    let Ok(n) = usize::try_from(len) else {
        return (STATUS_ACCESS_VIOLATION, 0);
    };
    // The name alone needs no file facts.
    let facts = (class != 9).then(|| FileFacts::of(handle, path.as_deref()));
    let pos = position(handle);
    let Some(out) = crate::guest::bytes_mut(&mut ctx.memory, buf, n) else {
        return (STATUS_ACCESS_VIOLATION, 0);
    };
    let filled = match &facts {
        None => {
            by::put_name_info(out, path.as_deref()).map(|name| Filled::Named { header: 4, name })
        }
        Some(facts) => fill(out, class, facts, path.as_deref(), pos),
    };
    match filled {
        // Wine: a success with no Information yet is info_sizes[class].
        Ok(Filled::Fixed) => (STATUS_SUCCESS, size),
        // server_get_name_info: FileNameLength is the whole name's; a buffer too small for it
        // gets as much as fits, STATUS_BUFFER_OVERFLOW, and Information counts what was copied
        // (ntdll tests file.c 3896-3925, 4085-4115).
        Ok(Filled::Named { header, name }) => {
            let information = u32::try_from(name.bytes)
                .ok()
                .and_then(|b| b.checked_add(header))
                .unwrap_or(len);
            let status = if name.cut {
                STATUS_BUFFER_OVERFLOW
            } else {
                STATUS_SUCCESS
            };
            (status, information)
        }
        // A store past the buffer: only a buffer shorter than the structure, refused above.
        Err(_) => (STATUS_INFO_LENGTH_MISMATCH, 0),
    }
}

/// The classes `fill` answers.
fn answered(class: u32) -> bool {
    matches!(class, 4 | 5 | 6 | 7 | 9 | 14 | 18 | 20 | 34 | 35 | 59 | 68)
}

/// What `fill` wrote: a fixed structure, or one ending in a name (FileName at `header`).
enum Filled {
    Fixed,
    Named { header: u32, name: by::NameCopied },
}

/// Write class `class`'s structure into `out` (at least its fixed size); FileNameInformation is
/// `answer`'s.
fn fill(
    out: &mut [u8],
    class: u32,
    facts: &FileFacts,
    path: Option<&Path>,
    pos: u64,
) -> Result<Filled, u32> {
    let (alloc, eof) = sizes(facts);
    match class {
        4 => by::put_basic(out, facts)?,
        5 => by::put_standard(out, facts)?,
        // FILE_INTERNAL_INFORMATION IndexNumber: Wine's st_ino, FileIdInfo's FileId here.
        6 => by::put_u64(out, 0, index_number(path))?,
        // FILE_EA_INFORMATION: no extended attributes (Wine: EaSize 0).
        7 => by::put_u32(out, 0, 0)?,
        14 => by::put_u64(out, 0, pos)?,
        18 => {
            // FILE_ALL_INFORMATION: Basic 0, Standard 40, Internal 64, Ea 72, Access 76,
            // Position 80, Mode 88, Alignment 92, Name 96 (FileName 100). AccessFlags 0, Mode
            // 0 and AlignmentRequirement 1 are Wine's values (its FIXMEs).
            by::put_basic(out, facts)?;
            by::put_standard(tail(out, 40)?, facts)?;
            by::put_u64(out, 64, index_number(path))?;
            by::put_u32(out, 72, 0)?;
            by::put_u32(out, 76, 0)?;
            by::put_u64(out, 80, pos)?;
            by::put_u32(out, 88, 0)?;
            by::put_u32(out, 92, 1)?;
            return Ok(Filled::Named {
                header: 100,
                name: by::put_name_info(tail(out, 96)?, path)?,
            });
        }
        20 => by::put_u64(out, 0, eof)?,
        34 => {
            // FILE_NETWORK_OPEN_INFORMATION: four times, AllocationSize 32, EndOfFile 40,
            // FileAttributes 48.
            by::put_times(out, 0, facts.times)?;
            by::put_u64(out, 32, alloc)?;
            by::put_u64(out, 40, eof)?;
            by::put_u32(out, 48, facts.attributes)?;
        }
        35 => by::put_attribute_tag(out, facts)?,
        59 => by::put_id(out, facts, path)?,
        68 => {
            // FILE_STAT_INFORMATION: FileId 0, four times 8, AllocationSize 40, EndOfFile 48,
            // FileAttributes 56, ReparseTag 60, NumberOfLinks 64, EffectiveAccess 68.
            by::put_u64(out, 0, index_number(path))?;
            by::put_times(out, 8, facts.times)?;
            by::put_u64(out, 40, alloc)?;
            by::put_u64(out, 48, eof)?;
            by::put_u32(out, 56, facts.attributes)?;
            by::put_u32(out, 60, 0)?;
            by::put_u32(out, 64, 1)?;
            by::put_u32(out, 68, FILE_ALL_ACCESS)?;
        }
        _ => return Err(0),
    }
    Ok(Filled::Fixed)
}

/// AllocationSize and EndOfFile: a directory's are 0 (Wine: fill_file_info).
fn sizes(facts: &FileFacts) -> (u64, u64) {
    if facts.is_dir {
        (0, 0)
    } else {
        (by::allocation(facts.len), facts.len)
    }
}

/// `out` from byte `at` on (a structure inside FILE_ALL_INFORMATION).
fn tail(out: &mut [u8], at: usize) -> Result<&mut [u8], u32> {
    out.get_mut(at..).ok_or(0)
}

/// The file's IndexNumber (FileInternalInformation), the FileId FileIdInfo reports.
fn index_number(path: Option<&Path>) -> u64 {
    path.map(by::file_id).unwrap_or(1)
}

/// The handle's file position (Wine: lseek(fd, 0, SEEK_CUR)).
fn position(handle: u32) -> u64 {
    let mut kernel32 = lock();
    match kernel32.objects.get_mut(crate::HANDLE::from_raw(handle)) {
        Some(Object::File(file)) => file.stream_position().unwrap_or(0),
        _ => 0,
    }
}

/// The host path of `handle`, an open file or directory (None: its path wasn't recorded). A
/// handle that names nothing is STATUS_INVALID_HANDLE (Wine: server_get_unix_fd); a pipe,
/// console, mailslot or standard handle is refused, reported: Wine asks the server's object
/// for those classes, which winapi doesn't model.
fn file_path(handle: u32) -> Result<Option<PathBuf>, u32> {
    let kind = match lock().objects.get(crate::HANDLE::from_raw(handle)) {
        Some(Object::File(_)) => Some(true),
        Some(_) => Some(false),
        None => None,
    };
    match kind {
        Some(true) => Ok(super::file::handle_path(handle)),
        Some(false) => {
            crate::faked::faked!(
                "kernel32",
                "NtQueryInformationFile of a non-file object (pipe, mailslot, console...): STATUS_NOT_IMPLEMENTED"
            );
            Err(STATUS_NOT_IMPLEMENTED)
        }
        None if super::file::std_or_token(handle) => {
            crate::faked::faked!(
                "kernel32",
                "NtQueryInformationFile of a standard handle or token: STATUS_NOT_IMPLEMENTED"
            );
            Err(STATUS_NOT_IMPLEMENTED)
        }
        None => Err(STATUS_INVALID_HANDLE),
    }
}
