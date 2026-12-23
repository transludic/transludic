//! GetFileInformationByHandleEx (vista.rs's export calls `query`; issue 2464: the stub's
//! FALSE/ERROR_NOT_SUPPORTED left Wine's file.c test reading a 0xffffffff FileNameLength for
//! hours). Wine's kernelbase passes each FILE_INFO_BY_HANDLE_CLASS to NtQueryInformationFile or
//! NtQueryDirectoryFile (dlls/kernelbase/file.c GetFileInformationByHandleEx); this module
//! answers the classes those implement from what winapi keeps about an open file: its host path
//! (file.rs handle_path), the times ftime.rs keeps, the read-only marks wide.rs keeps.
//!
//! The directory classes walk a snapshot of the directory's entries taken by the handle's first
//! query (and again by a Restart class), with one cursor per handle in `CURSORS`, as Wine keeps a
//! per-handle directory cache (dlls/ntdll/unix/file.c get_cached_dir_data). Handle values are
//! never reused (handle.rs Handles::reserve counts up), so a cursor can't leak into a later
//! handle; cursors of closed handles (file.rs drops their path) are pruned.
// provenance: wine-informed dlls/kernelbase/file.c GetFileInformationByHandleEx, dlls/ntdll/unix/file.c NtQueryInformationFile NtQueryDirectoryFile get_dir_data_entry fill_file_info

use std::collections::HashMap;
use std::io::{Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use runtime::Context;

use super::{Object, lock, set_last_error};

const ERROR_INVALID_FUNCTION: u32 = 1;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_NO_MORE_FILES: u32 = 18;
const ERROR_BAD_LENGTH: u32 = 24;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_MORE_DATA: u32 = 234;
const ERROR_NOACCESS: u32 = 998;

const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
const FILE_ATTRIBUTE_ARCHIVE: u32 = 0x20;

/// The directory structures' layouts (include/winternl.h FILE_ID_BOTH_DIRECTORY_INFORMATION,
/// FILE_FULL_DIRECTORY_INFORMATION): both start with FILE_DIRECTORY_INFORMATION's fields
/// (NextEntryOffset 0, FileIndex 4, four times 8-39, EndOfFile 40, AllocationSize 48,
/// FileAttributes 56, FileNameLength 60), then EaSize 64.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DirKind {
    /// FileIdBothDirectoryInformation: ShortNameLength 68 (a CHAR), ShortName 70-93, FileId 96,
    /// FileName 104.
    IdBoth,
    /// FileFullDirectoryInformation: FileName 68.
    Full,
}

impl DirKind {
    /// Where FileName starts: Wine's dir_info_size(class, 0).
    fn header(self) -> usize {
        match self {
            DirKind::IdBoth => 104,
            DirKind::Full => 68,
        }
    }
}

/// What a class asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Query {
    Basic,
    Standard,
    Name,
    AttributeTag,
    Id,
    Dir {
        kind: DirKind,
        restart: bool,
    },
    /// A class Wine's NtQueryInformationFile has no answer for (STATUS_NOT_IMPLEMENTED,
    /// ERROR_INVALID_FUNCTION), after its size and handle checks; `min` is the NT class's
    /// info_sizes entry (0: none, the server's get_file_info checks only the handle).
    NotImplemented {
        min: u32,
    },
}

impl Query {
    /// The smallest buffer the class takes: NtQueryInformationFile's info_sizes (sizeof the
    /// structure), NtQueryDirectoryFile's dir_info_align(dir_info_size(class, 1)) (a header and
    /// one WCHAR, 8-aligned). A smaller one is STATUS_INFO_LENGTH_MISMATCH, ERROR_BAD_LENGTH.
    fn min_size(self) -> u32 {
        match self {
            Query::Basic => 40,       // FILE_BASIC_INFORMATION
            Query::Standard => 24,    // FILE_STANDARD_INFORMATION
            Query::Name => 8,         // FILE_NAME_INFORMATION (a ULONG and a WCHAR, padded)
            Query::AttributeTag => 8, // FILE_ATTRIBUTE_TAG_INFORMATION
            Query::Id => 24,          // FILE_ID_INFORMATION
            Query::Dir { kind, .. } => match kind {
                DirKind::IdBoth => 112,
                DirKind::Full => 72,
            },
            Query::NotImplemented { min } => min,
        }
    }
}

/// The class's query, or the error GetFileInformationByHandleEx fails it with before looking at
/// the handle or the buffer (Wine: dlls/kernelbase/file.c GetFileInformationByHandleEx, whose
/// switch comes first; class values: include/minwinbase.h FILE_INFO_BY_HANDLE_CLASS).
fn classify(class: u32) -> Result<Query, u32> {
    Ok(match class {
        0 => Query::Basic,
        1 => Query::Standard,
        2 => Query::Name,
        9 => Query::AttributeTag,
        10 | 11 => Query::Dir {
            kind: DirKind::IdBoth,
            restart: class == 11,
        },
        14 | 15 => Query::Dir {
            kind: DirKind::Full,
            restart: class == 15,
        },
        18 => Query::Id,
        // FileStreamInfo, FileCompressionInfo, FileAlignmentInfo: kernelbase asks
        // NtQueryInformationFile for FileStreamInformation (22), FileCompressionInformation (28)
        // and FileAlignmentInformation (17), which checks the size (info_sizes: 30, none, 4)
        // and the handle, then has no case for them (its default and the server's
        // get_file_info answer STATUS_NOT_IMPLEMENTED, which RtlNtStatusToDosError makes
        // ERROR_INVALID_FUNCTION: dlls/ntdll/error.h). As Wine; Windows answers them.
        7 => Query::NotImplemented { min: 30 },
        8 => Query::NotImplemented { min: 0 },
        17 => Query::NotImplemented { min: 4 },
        // FileIdExtdDirectoryInfo(+Restart): kernelbase asks NtQueryDirectoryFile for
        // FileIdExtdDirectoryInformation, which its switch doesn't take:
        // STATUS_INVALID_INFO_CLASS, ERROR_INVALID_PARAMETER. As Wine; Windows answers them.
        19 | 20 => {
            log::warn!(
                "GetFileInformationByHandleEx class {class}: not implemented (as Wine): ERROR_INVALID_PARAMETER"
            );
            return Err(ERROR_INVALID_PARAMETER);
        }
        // FileRemoteProtocolInfo, FileStorageInfo, FileDispositionInfoEx, FileRenameInfoEx,
        // FileCaseSensitiveInfo, FileNormalizedNameInfo: Wine's FIXME, ERROR_CALL_NOT_IMPLEMENTED.
        13 | 16 | 21 | 22 | 23 | 24 => {
            let _ = crate::unimplemented_call!(
                "kernel32!GetFileInformationByHandleEx(an unimplemented class)",
                0u32,
                class
            );
            return Err(120);
        }
        // The set-only classes (FileRenameInfo, FileDispositionInfo, FileAllocationInfo,
        // FileEndOfFileInfo, FileIoPriorityHintInfo) and anything past the last class:
        // ERROR_INVALID_PARAMETER (Wine's kernel32 tests file.c 4683, 4800-4818).
        _ => return Err(ERROR_INVALID_PARAMETER),
    })
}

/// GetFileInformationByHandleEx(handle, class, buffer, size): see the module comment.
// Wine: dlls/kernelbase/file.c GetFileInformationByHandleEx (set_ntstatus: FALSE and the
// status's Win32 error, the buffer as far as the call filled it).
pub(super) fn query(ctx: &mut Context, handle: u32, class: u32, buf: u32, size: u32) -> bool {
    match query_inner(ctx, handle, class, buf, size) {
        Ok(()) => true,
        Err(error) => {
            set_last_error(error);
            false
        }
    }
}

fn query_inner(ctx: &mut Context, handle: u32, class: u32, buf: u32, size: u32) -> Result<(), u32> {
    let q = classify(class)?;
    // Wine: dlls/ntdll/unix/file.c NtQueryInformationFile (len < info_sizes[class]) and
    // NtQueryDirectoryFile (length < dir_info_align(dir_info_size(class, 1))):
    // STATUS_INFO_LENGTH_MISMATCH (kernel32 tests file.c 4684, 4686: a size of 0).
    if size < q.min_size() {
        return Err(ERROR_BAD_LENGTH);
    }
    if let Query::NotImplemented { .. } = q {
        // Wine's path never looks at the buffer for these.
        file_handle_path(handle)?;
        log::warn!(
            "GetFileInformationByHandleEx class {class}: not implemented (as Wine): ERROR_INVALID_FUNCTION"
        );
        return Err(ERROR_INVALID_FUNCTION);
    }
    // A NULL buffer: NtQueryDirectoryFile's STATUS_ACCESS_VIOLATION (file.c 4685); the NT
    // kernel's probe of a user buffer fails any range outside the process's memory the same way,
    // so this is no fault and no fake.
    if buf < 0x1000 || crate::guest::bytes(&ctx.memory, buf, size as usize).is_none() {
        return Err(ERROR_NOACCESS);
    }
    let path = file_handle_path(handle)?;
    match q {
        Query::Dir { kind, restart } => {
            // Wine: NtQueryDirectoryFile asks server_get_unix_fd for FILE_LIST_DIRECTORY (FILE_READ_DATA's
            // bit) first: a handle without it is ERROR_ACCESS_DENIED, even a file's ...
            if !super::file::file_access_allows(handle, false) {
                return Err(super::last_error());
            }
            // ... then a handle that isn't a directory's is STATUS_INVALID_PARAMETER (one only
            // the overlay has is a directory).
            let Some(dir) = path.filter(|p| super::file::is_merged_dir(p)) else {
                return Err(ERROR_INVALID_PARAMETER);
            };
            let out = guest_buffer(ctx, buf, size)?;
            query_dir(handle, &dir, kind, restart, out)
        }
        Query::Name => {
            let out = guest_buffer(ctx, buf, size)?;
            match put_name_info(out, path.as_deref())? {
                NameCopied { cut: true, .. } => Err(ERROR_MORE_DATA),
                NameCopied { cut: false, .. } => Ok(()),
            }
        }
        _ => {
            let info = FileFacts::of(handle, path.as_deref());
            let out = guest_buffer(ctx, buf, size)?;
            match q {
                Query::Basic => put_basic(out, &info),
                Query::Standard => put_standard(out, &info),
                Query::AttributeTag => put_attribute_tag(out, &info),
                Query::Id => put_id(out, &info, path.as_deref()),
                Query::Name | Query::Dir { .. } | Query::NotImplemented { .. } => {
                    Err(ERROR_INVALID_PARAMETER)
                }
            }
        }
    }
}

/// The buffer's bytes (already probed by `query_inner`).
fn guest_buffer(ctx: &mut Context, buf: u32, size: u32) -> Result<&mut [u8], u32> {
    crate::guest::bytes_mut(&mut ctx.memory, buf, size as usize).ok_or(ERROR_NOACCESS)
}

/// The host path of `handle`, which must be an open file or directory: None for a file whose
/// path wasn't recorded. A handle that names nothing is ERROR_INVALID_HANDLE (Wine:
/// server_get_unix_fd's STATUS_INVALID_HANDLE); a pipe, console or other non-file object too,
/// reported (Windows answers some classes for those).
fn file_handle_path(handle: u32) -> Result<Option<PathBuf>, u32> {
    let is_file = match lock().objects.get(crate::HANDLE::from_raw(handle)) {
        Some(Object::File(_)) => true,
        Some(_) => false,
        None => {
            if super::file::std_or_token(handle) {
                crate::faked::faked!(
                    "kernel32",
                    "GetFileInformationByHandleEx of a standard handle or token: ERROR_INVALID_HANDLE"
                );
            }
            return Err(ERROR_INVALID_HANDLE);
        }
    };
    if !is_file {
        crate::faked::faked!(
            "kernel32",
            "GetFileInformationByHandleEx of a non-file object (pipe, mailslot, console...): ERROR_INVALID_HANDLE"
        );
        return Err(ERROR_INVALID_HANDLE);
    }
    Ok(super::file::handle_path(handle))
}

/// What the information classes report about an open file or directory (also
/// NtQueryInformationFile's: ntquery_file.rs).
pub(super) struct FileFacts {
    /// A directory, also one only the THESEUS_OVERLAY has (file.rs is_merged_dir).
    pub(super) is_dir: bool,
    /// Creation, last access, last write (ftime.rs, as GetFileTime gives them).
    pub(super) times: [u64; 3],
    pub(super) attributes: u32,
    /// EndOfFile (0 for a directory).
    pub(super) len: u64,
    /// GetVolumeInformation's serial number for the file's drive.
    pub(super) volume_serial: u32,
}

impl FileFacts {
    pub(super) fn of(handle: u32, path: Option<&Path>) -> FileFacts {
        let is_dir = path.is_some_and(super::file::is_merged_dir);
        let len = if is_dir { 0 } else { open_file_len(handle) };
        FileFacts {
            is_dir,
            // A file without a recorded path: GetFileTime's zero times.
            times: path.map(super::ftime::get).unwrap_or([0; 3]),
            attributes: match path {
                _ if is_dir => FILE_ATTRIBUTE_DIRECTORY,
                Some(p) => FILE_ATTRIBUTE_ARCHIVE | super::wide::read_only_attr(p),
                None => FILE_ATTRIBUTE_ARCHIVE,
            },
            len,
            volume_serial: volume_serial(path),
        }
    }
}

/// The open file's size, from the handle's own host file (as GetFileSize finds it).
fn open_file_len(handle: u32) -> u64 {
    let mut kernel32 = lock();
    let Some(Object::File(file)) = kernel32.objects.get_mut(crate::HANDLE::from_raw(handle)) else {
        return 0;
    };
    let pos = file.stream_position().unwrap_or(0);
    let len = file.seek(SeekFrom::End(0)).unwrap_or(0);
    let _ = file.seek(SeekFrom::Start(pos));
    len
}

/// A file's allocation size: Wine reports st_blocks * 512, which a 4 KiB-block host file system
/// rounds up to 4 KiB (NTFS's default cluster too); the host layer has no block counts.
pub(super) fn allocation(len: u64) -> u64 {
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "AllocationSize (file information classes) is EndOfFile rounded up to 4 KiB: the host layer has no block counts (sparse or compressed files differ)"
    );
    len.checked_add(4095)
        .map_or(u64::MAX & !4095, |v| v & !4095)
}

/// The FileId of the file at host path `path`: Wine reports the inode (st_ino), which the host
/// layer doesn't have (nor does the web build's file store), so it is a hash of the path:
/// stable for the run, distinct per file, never 0 and never 0xffffffff in its low half.
pub(super) fn file_id(path: &Path) -> u64 {
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "FileId (GetFileInformationByHandleEx FileIdBothDirectoryInfo/FileIdInfo) is a hash of the host path, not an NTFS file reference (no inodes in the host layer)"
    );
    // FNV-1a over the path, ASCII case folded (one file whatever case named it).
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in path.to_string_lossy().bytes() {
        h ^= u64::from(b.to_ascii_lowercase());
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    if h as u32 == u32::MAX {
        h ^= 1;
    }
    h.max(1)
}

/// GetVolumeInformation's serial numbers (kernel32/extra.rs GetVolumeInformationA): C:'s, and
/// the THESEUS_CDROM drive's.
pub(super) const VOLUME_SERIAL_C: u32 = 0x1234_5678;
pub(super) const VOLUME_SERIAL_CD: u32 = 0x1996_1108;

/// GetVolumeInformation's serial number for the drive `path` is on: the CD-ROM's, else C:'s.
pub(super) fn volume_serial(path: Option<&Path>) -> u32 {
    let on_cd =
        super::file::cd_root_real().is_some_and(|cd| path.is_some_and(|p| p.starts_with(&cd)));
    if on_cd {
        VOLUME_SERIAL_CD
    } else {
        VOLUME_SERIAL_C
    }
}

/// `bytes` at `offset` of `out`; ERROR_NOACCESS (never a panic) past its end, which the
/// min_size checks rule out.
pub(super) fn put(out: &mut [u8], offset: usize, bytes: &[u8]) -> Result<(), u32> {
    let end = offset.checked_add(bytes.len()).ok_or(ERROR_NOACCESS)?;
    let dst = out.get_mut(offset..end).ok_or(ERROR_NOACCESS)?;
    for (d, s) in dst.iter_mut().zip(bytes) {
        *d = *s;
    }
    Ok(())
}

pub(super) fn put_u32(out: &mut [u8], offset: usize, v: u32) -> Result<(), u32> {
    put(out, offset, &v.to_le_bytes())
}

pub(super) fn put_u64(out: &mut [u8], offset: usize, v: u64) -> Result<(), u32> {
    put(out, offset, &v.to_le_bytes())
}

/// The four times at `offset` in FILE_BASIC_INFORMATION's (and the directory structures')
/// order: creation, last access, last write, change. Wine: fill_file_info's get_file_times
/// (ctime as ChangeTime); winapi keeps no change time, and a write changes both, so it is the
/// last write time (an attribute or rename change doesn't move it).
pub(super) fn put_times(out: &mut [u8], offset: usize, times: [u64; 3]) -> Result<(), u32> {
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "ChangeTime (file information classes) is the last write time: winapi keeps no change time"
    );
    let [creation, access, write] = times;
    for (i, t) in [creation, access, write, write].into_iter().enumerate() {
        put_u64(out, offset.saturating_add(i.saturating_mul(8)), t)?;
    }
    Ok(())
}

/// FILE_BASIC_INFORMATION (40 bytes). Wine: fill_file_info FileBasicInformation.
pub(super) fn put_basic(out: &mut [u8], info: &FileFacts) -> Result<(), u32> {
    put(out, 0, &[0; 40])?;
    put_times(out, 0, info.times)?;
    put_u32(out, 32, info.attributes)
}

/// FILE_STANDARD_INFORMATION (24 bytes). Wine: fill_file_info FileStandardInformation (a
/// directory: sizes 0, one link) and NtQueryInformationFile (DeletePending FALSE, its FIXME:
/// winapi doesn't track delete-on-close either). One link: the host layer reports no link
/// counts, and the files programs make have one (CreateHardLink's don't: hardlink.rs).
pub(super) fn put_standard(out: &mut [u8], info: &FileFacts) -> Result<(), u32> {
    if !info.is_dir {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "NumberOfLinks (FileStandardInformation) is always 1: the host layer reports no link counts"
        );
    }
    put(out, 0, &[0; 24])?;
    let (alloc, eof) = if info.is_dir {
        (0, 0)
    } else {
        (allocation(info.len), info.len)
    };
    put_u64(out, 0, alloc)?;
    put_u64(out, 8, eof)?;
    put_u32(out, 16, 1)?; // NumberOfLinks
    put(out, 20, &[0, u8::from(info.is_dir)]) // DeletePending, Directory
}

/// FILE_ID_INFORMATION (24 bytes): the volume's serial number and the 128-bit FileId (Wine:
/// NtQueryInformationFile FileIdInformation, the inode in the low 64 bits).
pub(super) fn put_id(out: &mut [u8], info: &FileFacts, path: Option<&Path>) -> Result<(), u32> {
    put_u64(out, 0, u64::from(info.volume_serial))?;
    put_u64(out, 8, path.map(file_id).unwrap_or(1))?;
    put_u64(out, 16, 0)
}

/// FILE_ATTRIBUTE_TAG_INFORMATION (8 bytes): no reparse points here (tag 0).
pub(super) fn put_attribute_tag(out: &mut [u8], info: &FileFacts) -> Result<(), u32> {
    put_u32(out, 0, info.attributes)?;
    put_u32(out, 4, 0)
}

/// How much of the name put_name_info wrote.
pub(super) struct NameCopied {
    /// Bytes of FileName written.
    pub(super) bytes: usize,
    /// The name didn't fit: STATUS_BUFFER_OVERFLOW.
    pub(super) cut: bool,
}

/// FILE_NAME_INFORMATION at the start of `out`: the path without its drive
/// ("\TEMP\abc1.tmp"), FileNameLength in bytes, the name unterminated. A buffer too small for
/// the whole name gets FileNameLength and as many of the name's bytes as fit, nothing after
/// them: STATUS_BUFFER_OVERFLOW, which GetFileInformationByHandleEx makes FALSE and
/// ERROR_MORE_DATA (Wine: dlls/ntdll/unix/file.c server_get_name_info; ntdll tests file.c
/// 3896-3911).
pub(super) fn put_name_info(out: &mut [u8], path: Option<&Path>) -> Result<NameCopied, u32> {
    let name: Vec<u8> = guest_name(path)
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let name_len = u32::try_from(name.len()).unwrap_or(u32::MAX);
    put_u32(out, 0, name_len)?;
    let room = out.len().saturating_sub(4);
    let n = name.len().min(room);
    put(out, 4, name.get(..n).unwrap_or(&[]))?;
    Ok(NameCopied {
        bytes: n,
        cut: n < name.len(),
    })
}

/// The Windows path of host path `path` below its drive's root, as FileNameInformation gives it
/// (Wine: server_get_name_info skips the "\??\C:" volume part): "\" and the components, with
/// the host's spelling (Wine's comes from the Unix name too). The CD-ROM's root is checked
/// first (it is a directory of C:).
fn guest_name(path: Option<&Path>) -> String {
    let rel = path.and_then(|p| {
        super::file::cd_root_real()
            .and_then(|cd| p.strip_prefix(&cd).ok().map(Path::to_path_buf))
            .or_else(|| {
                p.strip_prefix(super::file::c_root())
                    .ok()
                    .map(Path::to_path_buf)
            })
    });
    let Some(rel) = rel else {
        // A THESEUS_OVERLAY copy or a redirected file: its guest path isn't kept.
        crate::faked::faked!(
            "kernel32",
            "GetFileInformationByHandleEx FileNameInfo of a file outside the drive roots (an overlay or redirected copy): only its file name"
        );
        let file = path
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        return format!("\\{file}");
    };
    let mut name = String::new();
    for c in rel.components() {
        name.push('\\');
        name.push_str(&c.as_os_str().to_string_lossy());
    }
    if name.is_empty() {
        name.push('\\');
    }
    name
}

/// One entry of a directory snapshot.
struct DirItem {
    name: String,
    host: PathBuf,
    is_dir: bool,
    len: u64,
}

/// A directory handle's enumeration: the snapshot and the next entry to return. Once every entry
/// is returned the snapshot is dropped (`items` empty, `pos` 0), so later queries keep
/// answering ERROR_NO_MORE_FILES until a Restart class (as Wine's cached dir_data, whose pos
/// stays at its count).
struct Cursor {
    dir: PathBuf,
    items: Vec<DirItem>,
    pos: usize,
}

static CURSORS: Mutex<Option<HashMap<u32, Cursor>>> = Mutex::new(None);

/// The directory `dir`'s entries for NtQueryDirectoryFile: "." and ".." first, then the merged
/// view's entries (file.rs merged_entries) in NTFS order, by name ignoring case (Wine:
/// dlls/ntdll/unix/file.c read_directory_data_readdir appends "." and "..", init_cached_dir_data
/// sorts the rest with name_compare, wcsicmp then wcscmp).
fn snapshot(dir: &Path) -> Vec<DirItem> {
    let parent = dir.parent().unwrap_or(dir).to_path_buf();
    let mut items = vec![
        DirItem {
            name: ".".into(),
            host: dir.to_path_buf(),
            is_dir: true,
            len: 0,
        },
        DirItem {
            name: "..".into(),
            host: parent,
            is_dir: true,
            len: 0,
        },
    ];
    let mut rest: Vec<DirItem> = super::file::merged_entries(dir)
        .into_iter()
        .filter(|e| e.name != "." && e.name != "..")
        .map(|e| DirItem {
            host: dir.join(&e.name),
            name: e.name,
            is_dir: e.is_dir,
            len: if e.is_dir { 0 } else { e.len },
        })
        .collect();
    rest.sort_by(|a, b| {
        (a.name.to_ascii_uppercase(), &a.name).cmp(&(b.name.to_ascii_uppercase(), &b.name))
    });
    items.extend(rest);
    items
}

/// The directory query on `handle` (directory `dir`) into `out`.
fn query_dir(
    handle: u32,
    dir: &Path,
    kind: DirKind,
    restart: bool,
    out: &mut [u8],
) -> Result<(), u32> {
    let mut cursors = CURSORS.lock().unwrap_or_else(|e| e.into_inner());
    let cursors = cursors.get_or_insert_with(Default::default);
    let fresh = restart || cursors.get(&handle).is_none_or(|c| c.dir != dir);
    if fresh {
        // Closed handles' cursors go (file.rs forgets a closed handle's path).
        cursors.retain(|&h, _| h == handle || super::file::handle_path(h).is_some());
        cursors.insert(
            handle,
            Cursor {
                dir: dir.to_path_buf(),
                items: snapshot(dir),
                pos: 0,
            },
        );
    }
    let cursor = cursors.get_mut(&handle).ok_or(ERROR_NO_MORE_FILES)?;
    let result = fill_dir(out, kind, cursor);
    if cursor.pos >= cursor.items.len() {
        cursor.items = Vec::new();
        cursor.pos = 0;
    }
    result
}

/// x rounded up to 8 (Wine: dir_info_align), None past usize.
fn align8(x: usize) -> Option<usize> {
    x.checked_add(7).map(|v| v & !7)
}

/// Fill `out` with the cursor's next entries, as Wine's NtQueryDirectoryFile loop over
/// get_dir_data_entry does (single_entry FALSE): each entry starts 8-aligned after the last; an
/// entry whose fixed part doesn't fit, or (but for the first) whose name doesn't, waits for the
/// next call (STATUS_MORE_ENTRIES, a success); the first entry is always returned, its name cut
/// to the room left, which consumes it and fails the call with STATUS_BUFFER_OVERFLOW
/// (ERROR_MORE_DATA; ntdll tests directory.c 683-701). Each entry's NextEntryOffset is the
/// distance to the next, 0 in the last. No entries left: STATUS_NO_MORE_FILES.
fn fill_dir(out: &mut [u8], kind: DirKind, cursor: &mut Cursor) -> Result<(), u32> {
    let header = kind.header();
    let max = out.len();
    let mut used = 0usize;
    let mut last: Option<usize> = None;
    let mut overflow = false;
    while let Some(item) = cursor.items.get(cursor.pos) {
        let start = align8(used).ok_or(ERROR_NOACCESS)?;
        let Some(name_at) = start.checked_add(header).filter(|&e| e <= max) else {
            break;
        };
        let room = max.saturating_sub(name_at);
        let name: Vec<u8> = item
            .name
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        if last.is_some() && name.len() > room {
            break;
        }
        put_entry(out, start, kind, item, &name)?;
        let n = name.len().min(room);
        put(out, name_at, name.get(..n).unwrap_or(&[]))?;
        used = name_at.saturating_add(n);
        if let Some(prev) = last {
            let next = u32::try_from(start.saturating_sub(prev)).map_err(|_| ERROR_NOACCESS)?;
            put_u32(out, prev, next)?;
        }
        last = Some(start);
        cursor.pos = cursor.pos.saturating_add(1);
        if n < name.len() {
            overflow = true;
            break;
        }
    }
    match last {
        None => Err(ERROR_NO_MORE_FILES),
        Some(_) if overflow => Err(ERROR_MORE_DATA),
        Some(_) => Ok(()),
    }
}

/// One directory entry's fixed part at `start` (NextEntryOffset 0 until a next entry follows).
/// Wine: get_dir_data_entry and fill_file_info FileDirectoryInformation (a directory's sizes 0),
/// FileIdBothDirectoryInformation (FileId the inode). EaSize is the reparse tag: none here.
fn put_entry(
    out: &mut [u8],
    start: usize,
    kind: DirKind,
    item: &DirItem,
    name: &[u8],
) -> Result<(), u32> {
    let header = kind.header();
    put(out, start, &vec![0; header])?;
    let at = |off: usize| start.saturating_add(off);
    let times = super::ftime::get(&item.host);
    put_times(out, at(8), times)?;
    let (eof, alloc) = if item.is_dir {
        (0, 0)
    } else {
        (item.len, allocation(item.len))
    };
    put_u64(out, at(40), eof)?;
    put_u64(out, at(48), alloc)?;
    let attributes = if item.is_dir {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        FILE_ATTRIBUTE_ARCHIVE | super::wide::read_only_attr(&item.host)
    };
    put_u32(out, at(56), attributes)?;
    put_u32(out, at(60), u32::try_from(name.len()).unwrap_or(u32::MAX))?;
    if kind == DirKind::IdBoth {
        // No 8.3 names (as FindFirstFile's cAlternateFileName): ShortNameLength 0, which is
        // what Windows gives on a volume with 8.3 name generation off.
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "FileIdBothDirectoryInfo: no 8.3 short names (ShortNameLength 0, as on a volume with 8.3 names off)"
        );
        put_u64(out, at(96), file_id(&item.host))?;
    }
    Ok(())
}
