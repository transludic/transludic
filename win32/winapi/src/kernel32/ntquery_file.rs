//! ntdll's NtQueryInformationFile (issue 2538: missing, GetProcAddress gave Wine's kernel32
//! tests file.c test_hard_link NULL and its call read an unset FILE_NAME_INFORMATION). The
//! classes are answered from what byhandle_info.rs reports for GetFileInformationByHandleEx (the
//! same facts and structure writers), with NT's status codes and IO_STATUS_BLOCK: Status on
//! every return, Information the bytes written (0 on a failure, except the name classes'
//! partial copy). FileAccessInformation, FileModeInformation and
//! FileIoCompletionNotificationInformation are the wineserver's: the handle's granted access and
//! its open's mode options, recorded here when CreateFile, NtCreateFile or CreatePipe opens it.
// provenance: wine-informed dlls/ntdll/unix/file.c NtQueryInformationFile fill_file_info server_get_name_info, server/fd.c default_fd_get_file_info get_handle_fd_obj, server/handle.c alloc_handle, dlls/kernelbase/file.c CreateFileW get_nt_file_options

use std::collections::HashMap;
use std::io::Seek;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use runtime::Context;

use super::Object;
use super::byhandle_info::{self as by, FileFacts};

const STATUS_SUCCESS: u32 = 0;
const STATUS_BUFFER_OVERFLOW: u32 = 0x8000_0005;
const STATUS_NOT_IMPLEMENTED: u32 = 0xc000_0002;
const STATUS_INVALID_INFO_CLASS: u32 = 0xc000_0003;
const STATUS_INFO_LENGTH_MISMATCH: u32 = 0xc000_0004;
const STATUS_ACCESS_VIOLATION: u32 = 0xc000_0005;
const STATUS_INVALID_HANDLE: u32 = 0xc000_0008;
const STATUS_OBJECT_TYPE_MISMATCH: u32 = 0xc000_0024;

/// FileMaximumInformation (include/winternl.h): one past the last class.
const FILE_MAXIMUM_INFORMATION: u32 = 84;

/// FILE_ALL_ACCESS: FILE_STAT_INFORMATION's EffectiveAccess as Wine reports it (its FIXME).
const FILE_ALL_ACCESS: u32 = 0x001f_01ff;

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const GENERIC_EXECUTE: u32 = 0x2000_0000;
const GENERIC_ALL: u32 = 0x1000_0000;
const DELETE: u32 = 0x0001_0000;
const SYNCHRONIZE: u32 = 0x0010_0000;
const FILE_READ_ATTRIBUTES: u32 = 0x80;
const FILE_WRITE_ATTRIBUTES: u32 = 0x100;

const FILE_WRITE_THROUGH: u32 = 0x2;
const FILE_SEQUENTIAL_ONLY: u32 = 0x4;
const FILE_NO_INTERMEDIATE_BUFFERING: u32 = 0x8;
const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x20;
/// The open options FILE_MODE_INFORMATION reports: FILE_WRITE_THROUGH, FILE_SEQUENTIAL_ONLY,
/// FILE_NO_INTERMEDIATE_BUFFERING, FILE_SYNCHRONOUS_IO_ALERT and _NONALERT (Wine:
/// default_fd_get_file_info FileModeInformation).
const MODE_OPTIONS: u32 = 0x3e;

/// What the wineserver keeps of a file handle's open that FileAccessInformation and
/// FileModeInformation report: the handle's granted access, the open's mode options.
#[derive(Clone, Copy)]
struct Opened {
    access: u32,
    mode: u32,
}

/// Each file handle's Opened, by raw handle (dropped with its object: CloseHandle).
static OPENED: Mutex<Option<HashMap<u32, Opened>>> = Mutex::new(None);

/// CreateFileA/W (or kernel32's own open) opened `handle` with `access` and `flags`: kernelbase's
/// CreateFileW asks NtCreateFile for access | SYNCHRONIZE | FILE_READ_ATTRIBUTES, DELETE too for
/// FILE_FLAG_DELETE_ON_CLOSE, with get_nt_file_options' options (FILE_SYNCHRONOUS_IO_NONALERT
/// unless FILE_FLAG_OVERLAPPED).
// Wine: dlls/kernelbase/file.c CreateFileW, get_nt_file_options
pub(super) fn note_create_file(handle: u32, access: u32, flags: u32) {
    const FILE_FLAG_WRITE_THROUGH: u32 = 0x8000_0000;
    const FILE_FLAG_OVERLAPPED: u32 = 0x4000_0000;
    const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
    const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;
    const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
    let mut asked = access | SYNCHRONIZE | FILE_READ_ATTRIBUTES;
    if flags & FILE_FLAG_DELETE_ON_CLOSE != 0 {
        asked |= DELETE;
    }
    let mut options = 0;
    for (flag, option) in [
        (FILE_FLAG_NO_BUFFERING, FILE_NO_INTERMEDIATE_BUFFERING),
        (FILE_FLAG_SEQUENTIAL_SCAN, FILE_SEQUENTIAL_ONLY),
        (FILE_FLAG_WRITE_THROUGH, FILE_WRITE_THROUGH),
    ] {
        if flags & flag != 0 {
            options |= option;
        }
    }
    if flags & FILE_FLAG_OVERLAPPED == 0 {
        options |= FILE_SYNCHRONOUS_IO_NONALERT;
    }
    note_nt_open(handle, asked, options);
}

/// NtCreateFile opened `handle` for `access` with `options` (Wine: server/fd.c open_fd keeps the
/// options as fd->options, server/handle.c alloc_handle the granted access).
pub(super) fn note_nt_open(handle: u32, access: u32, options: u32) {
    let opened = Opened {
        access: granted(access),
        mode: options & MODE_OPTIONS,
    };
    OPENED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(Default::default)
        .insert(handle, opened);
}

/// CloseHandle closed `handle`'s object.
pub(super) fn forget(handle: u32) {
    if let Some(m) = OPENED.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        m.remove(&handle);
    }
}

fn opened(handle: u32) -> Option<Opened> {
    let handle = crate::handle::key_of(handle);
    let guard = OPENED.lock().unwrap_or_else(|e| e.into_inner());
    guard.as_ref().and_then(|m| m.get(&handle)).copied()
}

/// The access a file handle asked for `asked` is granted (Wine: server/handle.c alloc_handle
/// and check_object_access, for an object without a security descriptor as the server's files
/// are; server/file.c file_type's generic mapping): MAXIMUM_ALLOWED is FILE_ALL_ACCESS, each
/// GENERIC_ bit its FILE_GENERIC_ rights, and the handle-flag bits (RESERVED_ALL) are dropped.
fn granted(asked: u32) -> u32 {
    const MAXIMUM_ALLOWED: u32 = 0x0200_0000;
    const RESERVED_ALL: u32 = 0x0c00_0000;
    if asked & MAXIMUM_ALLOWED != 0 {
        return FILE_ALL_ACCESS;
    }
    let mut access =
        asked & !(GENERIC_READ | GENERIC_WRITE | GENERIC_EXECUTE | GENERIC_ALL | RESERVED_ALL);
    for (generic, rights) in [
        (GENERIC_READ, 0x0012_0089),    // FILE_GENERIC_READ
        (GENERIC_WRITE, 0x0012_0116),   // FILE_GENERIC_WRITE
        (GENERIC_EXECUTE, 0x0012_00a0), // FILE_GENERIC_EXECUTE
        (GENERIC_ALL, FILE_ALL_ACCESS),
    ] {
        if asked & generic != 0 {
            access |= rights;
        }
    }
    access
}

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
    let path = match target(handle, class) {
        Ok(Target::File(path)) => path,
        Ok(Target::Pipe(end)) => return server_info(ctx, Some(end), buf, len, class),
        Err(status) => return (status, 0),
    };
    if server_class(class) {
        return server_info(ctx, opened(handle), buf, len, class);
    }
    if !answered(class) {
        // Wine's switch has no case for these: its default, or for a class without a size the
        // server's default_fd_get_file_info, is STATUS_NOT_IMPLEMENTED.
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

/// The classes the wineserver answers from the handle itself: FileAccessInformation,
/// FileModeInformation, FileIoCompletionNotificationInformation.
fn server_class(class: u32) -> bool {
    matches!(class, 8 | 16 | 41)
}

/// FileAccessInformation's AccessFlags, FileModeInformation's Mode or
/// FileIoCompletionNotificationInformation's Flags for a handle opened as `opened` says, as the
/// wineserver answers them (server/fd.c default_fd_get_file_info): a buffer under the 4-byte
/// structure is STATUS_INFO_LENGTH_MISMATCH, after the handle's checks; Information is the
/// reply's 4 bytes. Flags are 0: fd->comp_flags starts clear (alloc_fd_object) and winapi has
/// no SetFileCompletionNotificationModes to set them.
fn server_info(
    ctx: &mut Context,
    opened: Option<Opened>,
    buf: u32,
    len: u32,
    class: u32,
) -> (u32, u32) {
    let Some(opened) = opened else {
        crate::faked::faked!(
            "kernel32",
            "NtQueryInformationFile FileAccess/FileMode/FileIoCompletionNotificationInformation of a file msvcrt's fopen/_open opened (no CreateFile access or mode recorded): STATUS_NOT_IMPLEMENTED"
        );
        return (STATUS_NOT_IMPLEMENTED, 0);
    };
    if len < 4 {
        return (STATUS_INFO_LENGTH_MISMATCH, 0);
    }
    let value = match class {
        8 => opened.access,
        16 => opened.mode,
        _ => 0,
    };
    // The NT kernel's probe of the caller's buffer, as for the other classes.
    if buf < 0x1000 {
        return (STATUS_ACCESS_VIOLATION, 0);
    }
    let Some(out) = crate::guest::bytes_mut(&mut ctx.memory, buf, 4) else {
        return (STATUS_ACCESS_VIOLATION, 0);
    };
    match by::put_u32(out, 0, value) {
        Ok(()) => (STATUS_SUCCESS, 4),
        Err(_) => (STATUS_ACCESS_VIOLATION, 0),
    }
}

/// A CreatePipe end's Opened: kernelbase's CreatePipe opens the read end for GENERIC_READ |
/// FILE_WRITE_ATTRIBUTES | SYNCHRONIZE and the write end for GENERIC_WRITE |
/// FILE_READ_ATTRIBUTES | SYNCHRONIZE, both FILE_SYNCHRONOUS_IO_NONALERT.
// Wine: dlls/kernelbase/sync.c CreatePipe
fn pipe_end(write: bool) -> Opened {
    let asked = if write {
        GENERIC_WRITE | FILE_READ_ATTRIBUTES
    } else {
        GENERIC_READ | FILE_WRITE_ATTRIBUTES
    };
    Opened {
        access: granted(asked | SYNCHRONIZE),
        mode: FILE_SYNCHRONOUS_IO_NONALERT,
    }
}

/// A CreateMailslot handle's Opened: kernel32's CreateMailslotW asks NtCreateMailslotFile for
/// GENERIC_READ | SYNCHRONIZE, FILE_SYNCHRONOUS_IO_NONALERT, and the server's
/// mailslot_map_access keeps FILE_GENERIC_READ of it; mailslot_get_file_info passes the
/// wineserver's classes to default_fd_get_file_info.
// Wine: dlls/kernel32/sync.c CreateMailslotW, server/mailslot.c mailslot_map_access
fn mailslot() -> Opened {
    Opened {
        access: granted(GENERIC_READ | SYNCHRONIZE),
        mode: FILE_SYNCHRONOUS_IO_NONALERT,
    }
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
            // Wine: std.NumberOfLinks, st_nlink for a file (1 for a directory).
            if !facts.is_dir {
                crate::faked::faked!(
                    kind: "differs",
                    "kernel32",
                    "NumberOfLinks (FileStatInformation) is always 1: the host layer reports no link counts"
                );
            }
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
    let mut kernel32 = super::lock_io(handle);
    match kernel32.objects.get_mut(crate::HANDLE::from_raw(handle)) {
        Some(Object::File(file)) => file.stream_position().unwrap_or(0),
        _ => 0,
    }
}

/// What a handle names for NtQueryInformationFile.
enum Target {
    /// An open file or directory: its host path (None: not recorded).
    File(Option<PathBuf>),
    /// A CreatePipe end or a CreateMailslot handle, for the wineserver's classes (server_class).
    Pipe(Opened),
}

/// What `handle` names, asked for class `class`. A handle that names nothing is
/// STATUS_INVALID_HANDLE (Wine: server_get_unix_fd), and so is a FindFirstFile handle
/// (kernelbase's heap block, not a kernel handle). An object that isn't a file (an event,
/// mutex, semaphore, timer, thread, process, token, file mapping or toolhelp snapshot, or the
/// current process, thread or process-token pseudo-handle) is STATUS_OBJECT_TYPE_MISMATCH:
/// Wine's server finds no fd for it (server/fd.c get_handle_fd_obj, server/object.c
/// get_obj_fd, server/handle.c get_magic_handle), and on Windows a section isn't a file object
/// either. A pipe end or a mailslot answers the wineserver's classes as its creator opened it
/// (pipe_end, mailslot); their other classes and the standard handles (the console) are
/// refused, reported: Wine asks their server objects, which winapi doesn't model.
fn target(handle: u32, class: u32) -> Result<Target, u32> {
    const CURRENT_PROCESS: u32 = 0xffff_ffff;
    const CURRENT_THREAD: u32 = 0xffff_fffe;
    const CURRENT_PROCESS_TOKEN: u32 = 0xffff_fffc;
    enum Found {
        File,
        Pipe(bool),
        Mailslot,
        Search,
        NotAFile,
        Nothing,
    }
    let found = match super::lock_io(handle)
        .objects
        .get(crate::HANDLE::from_raw(handle))
    {
        Some(Object::File(_)) => Found::File,
        Some(Object::Pipe(end)) => Found::Pipe(end.is_write_end()),
        Some(Object::Mailslot(_)) => Found::Mailslot,
        Some(Object::FindHandle(_)) => Found::Search,
        Some(_) => Found::NotAFile,
        None => Found::Nothing,
    };
    let pseudo = matches!(
        handle,
        CURRENT_PROCESS | CURRENT_THREAD | CURRENT_PROCESS_TOKEN
    );
    match found {
        Found::File => Ok(Target::File(super::file::handle_path(handle))),
        Found::Pipe(write) if server_class(class) => Ok(Target::Pipe(pipe_end(write))),
        Found::Mailslot if server_class(class) => Ok(Target::Pipe(mailslot())),
        Found::Pipe(_) | Found::Mailslot => {
            crate::faked::faked!(
                "kernel32",
                "NtQueryInformationFile of a pipe or mailslot for a class other than FileAccess/FileMode/FileIoCompletionNotificationInformation: STATUS_NOT_IMPLEMENTED"
            );
            Err(STATUS_NOT_IMPLEMENTED)
        }
        Found::Search => Err(STATUS_INVALID_HANDLE),
        Found::NotAFile => Err(STATUS_OBJECT_TYPE_MISMATCH),
        Found::Nothing if pseudo || handle == crate::advapi32::TOKEN_HANDLE => {
            Err(STATUS_OBJECT_TYPE_MISMATCH)
        }
        Found::Nothing if super::file::std_or_token(handle) => {
            crate::faked::faked!(
                "kernel32",
                "NtQueryInformationFile of a standard handle (the console): STATUS_NOT_IMPLEMENTED"
            );
            Err(STATUS_NOT_IMPLEMENTED)
        }
        Found::Nothing => Err(STATUS_INVALID_HANDLE),
    }
}
