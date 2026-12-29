//! Wide-character (W) file, directory and environment functions, plus the attribute, move
//! and time functions the A side was missing. Paths go through resolve_path like the A
//! versions: the initial host cwd is C:\.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use std::io::{Seek, SeekFrom};

use runtime::Context;

use super::file::{
    CreationDisposition, FindEntry, FindHandle, current_dir_win, find_entries, resolve_path,
    resolve_real,
};
use super::{Object, io_error_code, lock, set_last_error};
use crate::Ptr;

const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
const FILE_ATTRIBUTE_ARCHIVE: u32 = 0x20;
const FILE_ATTRIBUTE_READONLY: u32 = 0x1;
pub(super) const INVALID_FILE_ATTRIBUTES: u32 = 0xffff_ffff;
const ERROR_INVALID_HANDLE: u32 = 6;

pub(super) fn wstr(ctx: &Context, p: Ptr<u16>) -> String {
    // NULL is read as empty: a 64-bit program has nothing at address 0 to read.
    if p.addr == 0 {
        return String::new();
    }
    ctx.memory.read_wstr(p.addr).to_string_lossy()
}

/// `wstr` of an ANSI string.
pub(super) fn astr(ctx: &Context, p: Ptr<u8>) -> String {
    if p.addr == 0 {
        return String::new();
    }
    ctx.memory.read_str(p.addr)
}

/// A NULL path fails the call with ERROR_PATH_NOT_FOUND. Wine's kernel32 tests have that for
/// CreateFileW and DeleteFileW (file.c 1691, 1966) and allow it for DeleteFileA (1882); the
/// other calls' is recorded under Wine 12 (tools/wineprobe null_strings.c).
pub(super) fn null_path(p: u32) -> bool {
    if p == 0 {
        set_last_error(3); // ERROR_PATH_NOT_FOUND
    }
    p == 0
}

/// The same for SetCurrentDirectory and RemoveDirectory, whose error is ERROR_INVALID_NAME
/// (null_strings.c).
pub(super) fn null_directory(p: u32) -> bool {
    if p == 0 {
        set_last_error(123); // ERROR_INVALID_NAME
    }
    p == 0
}

/// Write `s` plus a terminator into a buffer of `size` units, GetCurrentDirectory-style:
/// returns the length written, or the size needed (with terminator) if it doesn't fit.
pub(super) fn put_wstr(ctx: &mut Context, buf: Ptr<u16>, size: u32, s: &str) -> u32 {
    let units: Vec<u16> = s.encode_utf16().collect();
    if (size as usize) < units.len() + 1 {
        return units.len() as u32 + 1;
    }
    for (i, u) in units.iter().chain(std::iter::once(&0)).enumerate() {
        ctx.memory.write::<u16>(buf.addr + 2 * i as u32, *u);
    }
    units.len() as u32
}

fn ok_or_error<T>(r: std::io::Result<T>, what: &str, name: &str) -> bool {
    match r {
        Ok(_) => true,
        Err(err) => {
            // (A refusal has said why itself.)
            if !err
                .get_ref()
                .is_some_and(|e| e.is::<super::share::Refused>())
            {
                log::warn!("{what}({name:?}): {err}");
            }
            set_last_error(io_error_code(&err));
            false
        }
    }
}

#[win32_derive::dllexport]
pub fn GetCommandLineW(_ctx: &mut Context) -> u32 {
    lock().command_line.command_line_16
}

#[win32_derive::dllexport]
pub fn GetCurrentDirectoryW(ctx: &mut Context, nBufferLength: u32, lpBuffer: Ptr<u16>) -> u32 {
    put_wstr(ctx, lpBuffer, nBufferLength, &current_dir_win())
}

// Wine: dlls/kernelbase/file.c SetCurrentDirectoryW
#[win32_derive::dllexport]
pub fn SetCurrentDirectoryW(ctx: &mut Context, lpPathName: Ptr<u16>) -> bool {
    if null_directory(lpPathName.addr) {
        return false;
    }
    let name = wstr(ctx, lpPathName);
    set_current_directory(&name, "SetCurrentDirectoryW")
}

/// The error for a host path that isn't there: ERROR_PATH_NOT_FOUND when its directory is
/// missing too, else ERROR_FILE_NOT_FOUND (Wine: NtCreateFile/NtOpenFile's
/// STATUS_OBJECT_PATH_NOT_FOUND and STATUS_OBJECT_NAME_NOT_FOUND).
pub(crate) fn not_found_code(path: &std::path::Path) -> u32 {
    let parent_missing = path
        .parent()
        .is_some_and(|p| !p.as_os_str().is_empty() && !super::file::is_merged_dir(p));
    if parent_missing { 3 } else { 2 }
}

/// SetCurrentDirectory's result, with the last error Wine's RtlSetCurrentDirectory_U gives a
/// failure (dlls/ntdll/path.c: NtOpenFile of the directory): a missing directory
/// ERROR_FILE_NOT_FOUND, one under a missing directory ERROR_PATH_NOT_FOUND (kernel32 tests
/// directory.c 535-542), a file ERROR_DIRECTORY (STATUS_NOT_A_DIRECTORY).
pub(crate) fn set_current_directory(name: &str, what: &str) -> bool {
    match super::file::set_current_dir(name) {
        Ok(()) => {
            log::debug!("{what}({name:?})");
            true
        }
        Err(err) => {
            log::warn!("{what}({name:?}): {err}");
            set_last_error(match err.kind() {
                std::io::ErrorKind::NotFound => not_found_code(&resolve_path(name)),
                std::io::ErrorKind::NotADirectory => 267, // ERROR_DIRECTORY
                _ => io_error_code(&err),
            });
            false
        }
    }
}

pub(crate) fn file_attributes(name: &str) -> u32 {
    // Wine: dlls/kernelbase/file.c GetFileAttributesW (NtQueryFullAttributesFile): a regular
    // file is FILE_ATTRIBUTE_ARCHIVE (plus READONLY once set), a directory DIRECTORY; a
    // missing file is ERROR_FILE_NOT_FOUND, a missing directory on its path
    // ERROR_PATH_NOT_FOUND (both recorded under Wine: tools/wineprobe/kernel32_k32cov.c).
    let path = resolve_path(name);
    if !host::fs::exists(&path) {
        // A directory only THESEUS_OVERLAY has (resolve_path shadows files only).
        if super::file::is_merged_dir(&path) {
            return FILE_ATTRIBUTE_DIRECTORY;
        }
        set_last_error(not_found_code(&path));
        return INVALID_FILE_ATTRIBUTES;
    }
    if host::fs::is_dir(&path) {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        FILE_ATTRIBUTE_ARCHIVE | read_only_attr(&path)
    }
}

/// Files the program made read-only (SetFileAttributes, CreateFile/_lcreat with
/// FILE_ATTRIBUTE_READONLY, CopyFile of a read-only file): Wine keeps the attribute in the
/// file's Unix permissions; winapi keeps it for this run only (counted as faked). A mark goes
/// with its file through MoveFile, msvcrt's rename and a directory's move, and goes away when
/// the file is deleted (DeleteFile, msvcrt's remove/_unlink) or is found gone.
static READ_ONLY: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());

fn read_only_marks() -> std::sync::MutexGuard<'static, Vec<std::path::PathBuf>> {
    READ_ONLY.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether any file is marked read-only (callers skip their checks while none is).
pub(crate) fn any_read_only() -> bool {
    !read_only_marks().is_empty()
}

/// Mark `path` read-only or not (see READ_ONLY).
pub(super) fn set_read_only(path: &std::path::Path, on: bool) {
    let mut ro = read_only_marks();
    ro.retain(|p| p != path);
    if on {
        ro.push(path.to_path_buf());
        drop(ro);
        crate::faked::faked!(
            "kernel32",
            "FILE_ATTRIBUTE_READONLY is kept in memory only: reported back, DeleteFile/CreateFile for writing/a replacing MoveFileEx refuse the file, but it isn't kept past the run"
        );
    }
}

/// The marks of `src` and of everything under it (a directory's files) move to `dst`.
pub(crate) fn rename_read_only(src: &std::path::Path, dst: &std::path::Path) {
    let mut ro = read_only_marks();
    for p in ro.iter_mut() {
        if let Ok(rest) = p.strip_prefix(src) {
            *p = if rest.as_os_str().is_empty() {
                dst.to_path_buf()
            } else {
                dst.join(rest)
            };
        }
    }
}

/// Remove a resolved file: when shadowed by THESEUS_OVERLAY, leave the shared overlay untouched,
/// remove any underlying real copy, add a whiteout, and clear read-only on both; otherwise unlink
/// `opened_path` and clear read-only.
pub(super) fn unlink_resolved(
    real: &std::path::Path,
    overlay_path: Option<&std::path::Path>,
    opened_path: &std::path::Path,
) -> std::io::Result<()> {
    if let Some(ov) = overlay_path {
        remove_if_there(real)?;
        super::whiteout::add(super::file::c_root(), real);
        set_read_only(ov, false);
        set_read_only(real, false);
        return Ok(());
    }
    host::fs::remove_file(opened_path)?;
    set_read_only(opened_path, false);
    Ok(())
}

/// DeleteFile of `path`: ERROR_ACCESS_DENIED for a read-only file (Wine: the server refuses
/// to unlink a file whose Unix mode has no write bit, STATUS_CANNOT_DELETE; kernel32 tests
/// file.c 342-348), else the host's answer; a deleted file is no longer read-only. msvcrt's
/// remove and _unlink delete through it (Wine: dlls/msvcrt/file.c _wunlink calls DeleteFileW).
/// `name` is a guest path; the answer is the host path the program saw deleted.
pub(crate) fn delete_file(name: &str) -> std::io::Result<std::path::PathBuf> {
    use super::share::refuse;
    // No name is no path (kernel32 tests file.c 1880-1890, 1965-1969).
    if name.is_empty() {
        return Err(refuse(name, 3, "DeleteFile without a name"));
    }
    let site = super::file::resolve_site(name);
    // Windows opens the file for DELETE, so every handle with data access must share that
    // (share.rs); a directory is ERROR_ACCESS_DENIED (file.c 1919-1923), as is a file mapped
    // as an image (1936-1940).
    if super::share::delete_unshared(name) {
        let why = "DeleteFile: an open handle doesn't share FILE_SHARE_DELETE";
        return Err(refuse(name, 32, why));
    }
    if super::file::is_merged_dir(&site.real) {
        return Err(refuse(name, 5, "DeleteFile of a directory"));
    }
    if super::k32file3::is_image_mapped_key(&super::share::key(name)) {
        let why = "DeleteFile of a file mapped as an image (SEC_IMAGE)";
        return Err(refuse(name, 5, why));
    }
    if super::share::is_open(name) {
        // Windows keeps the name until the last handle closes, and refuses to open it (Wine:
        // dlls/ntdll/tests/file.c 3303-3334 test_file_disposition_information, todo_wine there:
        // Wine 12 keeps the name too, but opens the old file by it); the host frees the name at
        // once (issue 3071).
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "DeleteFile of a file that is still open: its name is free at once (Windows: ERROR_ACCESS_DENIED until the last handle closes)"
        );
    }
    // A file THESEUS_OVERLAY supplies: the shared overlay is left as it is; a real copy under
    // it goes, and the path is whited out (whiteout.rs, issue 1091).
    if let Some(ov) = site.overlay {
        if read_only_attr(&ov) != 0 || read_only_attr(&site.real) != 0 {
            return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        }
        unlink_resolved(&site.real, Some(&ov), &ov)?;
        super::share::moved(&site.real, None);
        return Ok(ov);
    }
    let path = resolve_path(name);
    if read_only_attr(&path) != 0 {
        return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
    }
    unlink_resolved(&site.real, None, &path)?;
    super::share::moved(&site.real, None);
    Ok(path)
}

/// CreateDirectory of guest path `name` over THESEUS_OVERLAY: a directory the merged view
/// already has (in either layer) is ERROR_ALREADY_EXISTS; its real parents are made (they may
/// exist only in the overlay). The answer is the real directory made.
pub(crate) fn create_dir_guest(name: &str) -> std::io::Result<std::path::PathBuf> {
    let site = super::file::resolve_site(name);
    if host::fs::exists(&site.real)
        || site.overlay.is_some()
        || super::file::overlay_dir_of(&site.real).is_some()
    {
        return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists));
    }
    super::file::make_real_parents(super::file::c_root(), &site.real);
    host::fs::create_dir(&site.real)?;
    Ok(site.real)
}

/// RemoveDirectory of guest path `name` over THESEUS_OVERLAY: the merged view's directory must
/// be empty (ERROR_DIR_NOT_EMPTY); its real directory goes and, when the overlay has one too,
/// the path is whited out (whiteout.rs), hiding all the overlay has under it. The shared
/// overlay is never touched.
pub(crate) fn remove_dir_guest(name: &str) -> std::io::Result<std::path::PathBuf> {
    let real = resolve_real(name);
    if super::file::overlay_dir_of(&real).is_none() {
        host::fs::remove_dir(&real)?;
        return Ok(real);
    }
    if super::file::merged_entries(&real)
        .iter()
        .any(|e| e.name != "." && e.name != "..")
    {
        return Err(std::io::Error::from(std::io::ErrorKind::DirectoryNotEmpty));
    }
    if host::fs::is_dir(&real) {
        host::fs::remove_dir(&real)?;
    }
    super::whiteout::add(super::file::c_root(), &real);
    Ok(real)
}

/// Copy `from` to a new `to` with the host's default mode: never the shared overlay's
/// read-only mode (std::fs::copy carries it over, and a later write would be refused).
pub(crate) fn copy_writable(from: &std::path::Path, to: &std::path::Path) -> std::io::Result<()> {
    let data = host::fs::read(from)?;
    host::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(to)
        .and_then(|mut f| std::io::Write::write_all(&mut f, &data))
}

/// Remove the file `path`; one that isn't there is fine.
fn remove_if_there(path: &std::path::Path) -> std::io::Result<()> {
    match host::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Why `move_guest` failed.
pub(crate) enum MoveError {
    /// The target exists and wasn't to be replaced.
    Exists,
    /// The target is read-only.
    ReadOnly,
    /// A directory on the source's way is missing (ERROR_PATH_NOT_FOUND).
    PathNotFound,
    Io(std::io::Error),
}

/// Whether two existing host paths that differ only in case are one file: on a
/// case-insensitive host (macOS, Windows) both spellings exist and name the same entry. The
/// same directory (recursively) and a listing of it that doesn't have both names as separate
/// entries (host-neutral; Wine compares the inode, server/fd.c 2893-2897).
pub(super) fn same_entry(a: &std::path::Path, b: &std::path::Path) -> bool {
    if a == b {
        return true;
    }
    let (Some(pa), Some(pb), Some(na), Some(nb)) =
        (a.parent(), b.parent(), a.file_name(), b.file_name())
    else {
        return false;
    };
    let (na, nb) = (na.to_string_lossy(), nb.to_string_lossy());
    if !na.eq_ignore_ascii_case(&nb) || !same_entry(pa, pb) {
        return false;
    }
    let Ok(entries) = host::fs::read_dir(pa) else {
        return false;
    };
    let has = |n: &str| entries.iter().any(|e| e.name == n);
    !(has(&na) && has(&nb))
}

/// Rename guest file `from` to `to` (replacing an existing target only if `replace`), over
/// THESEUS_OVERLAY without touching it (review of a6a0f567): a source the overlay supplies is
/// copied to the target's real path, then its real copy removed and the source whited out; a
/// target the overlay supplies is replaced in the real tree, its overlay copy masked by a
/// whiteout. The answer: the host source and target, for notifications.
pub(crate) fn move_guest(
    from: &str,
    to: &str,
    replace: bool,
) -> Result<(std::path::PathBuf, std::path::PathBuf), MoveError> {
    let replace = if replace {
        Replace::Unused
    } else {
        Replace::No
    };
    rename_guest(from, to, replace)
}

/// Whether a move may take the place of an existing target.
#[derive(PartialEq, Clone, Copy)]
enum Replace {
    No,
    /// MoveFileEx: of a file that isn't open or mapped as an image.
    Unused,
    /// ReplaceFile, made to replace a file in use.
    InUse,
}

fn rename_guest(
    from: &str,
    to: &str,
    replace: Replace,
) -> Result<(std::path::PathBuf, std::path::PathBuf), MoveError> {
    // Windows renames through a DELETE open of the source (share.rs).
    if super::share::delete_unshared(from) {
        let why = "MoveFile: an open handle doesn't share FILE_SHARE_DELETE";
        return Err(MoveError::Io(super::share::refuse(from, 32, why)));
    }
    let (src, dst) = (
        super::file::resolve_site(from),
        super::file::resolve_site(to),
    );
    // A rename onto itself (the same name, or one differing only in case: the resolver folds
    // case) succeeds and changes nothing, with or without replace (Wine: server/fd.c
    // 2893-2897, the same inode).
    // (Compared folded: resolve_real matches case only for names the real tree has, and an
    // overlay-only file's two spellings are two real paths. Two real files that both exist
    // and differ only in case, on a case-sensitive host, are two files: not folded.)
    // When both spellings exist: one file on a case-insensitive host, two on a case-sensitive
    // one (same_entry decides, never the spelling alone).
    let same = src.real == dst.real
        || (src
            .real
            .to_string_lossy()
            .eq_ignore_ascii_case(&dst.real.to_string_lossy())
            && (!(host::fs::exists(&src.real) && host::fs::exists(&dst.real))
                || same_entry(&src.real, &dst.real)));
    if same {
        let seen = resolve_path(from);
        // A missing (or deleted) source is ERROR_FILE_NOT_FOUND all the same.
        if !host::fs::exists(&seen) {
            return Err(MoveError::Io(std::io::Error::from(
                std::io::ErrorKind::NotFound,
            )));
        }
        return Ok((seen.clone(), seen));
    }
    // The source must be there before the target is looked at, let alone removed: a missing
    // (or deleted) source is ERROR_FILE_NOT_FOUND, with or without replace, the target left
    // alone (Wine: kernelbase/file.c MoveFileWithProgressW opens the source first).
    if !host::fs::exists(&resolve_path(from)) {
        // A missing directory on the way: ERROR_PATH_NOT_FOUND (the merged view's directories).
        if src
            .real
            .parent()
            .is_some_and(|d| !super::file::is_merged_dir(d))
        {
            return Err(MoveError::PathNotFound);
        }
        return Err(MoveError::Io(std::io::Error::from(
            std::io::ErrorKind::NotFound,
        )));
    }
    // What the program sees at the target: the overlay's copy or a redirect's substitute,
    // and the real file even when a redirect names a substitute that doesn't exist.
    let dst_seen = resolve_path(to);
    // A directory only the overlay has is there too, as a real one would be: refused below as
    // one (183 without replace, ERROR_ACCESS_DENIED with it), never a real file masking it
    // (issue 1272).
    let overlay_dir = super::file::overlay_only_dir(to);
    if overlay_dir || host::fs::exists(&dst_seen) || host::fs::exists(&dst.real) {
        if replace == Replace::No {
            return Err(MoveError::Exists);
        }
        // Replacing a directory: ERROR_ACCESS_DENIED (Wine: server/fd.c 2906).
        // (The real target counts too, as delete_file checks it.)
        if overlay_dir || host::fs::is_dir(&dst_seen) || host::fs::is_dir(&dst.real) {
            return Err(MoveError::ReadOnly);
        }
        // A read-only target isn't replaced: ERROR_ACCESS_DENIED (Windows; Wine's
        // NtSetInformationFile(FileRenameInformation) refuses it the same way).
        if read_only_attr(&dst_seen) != 0 || read_only_attr(&dst.real) != 0 {
            return Err(MoveError::ReadOnly);
        }
        // Windows refuses to replace a file that is open, however it is shared (kernel32
        // tests file.c test_move_file 6562-6569; ntdll tests file.c
        // test_file_rename_information), or mapped, as data or as an image
        // (tools/wineprobe/file_mapped.wine.txt).
        if replace == Replace::Unused {
            let why = if super::share::is_open(to) {
                Some("MoveFileEx: the file to replace is open")
            } else if super::k32file3::is_mapped_key(&super::share::key(to)) {
                Some("MoveFileEx: the file to replace is mapped")
            } else {
                None
            };
            if let Some(why) = why {
                return Err(MoveError::Io(super::share::refuse(to, 5, why)));
            }
        }
        remove_if_there(&dst.real).map_err(MoveError::Io)?;
        super::share::moved(&dst.real, None);
    }
    let src_seen = match src.overlay {
        Some(ov) => {
            // (The target may be in a directory only the overlay has.)
            super::file::make_real_parents(super::file::c_root(), &dst.real);
            copy_writable(&ov, &dst.real).map_err(MoveError::Io)?;
            remove_if_there(&src.real).map_err(MoveError::Io)?;
            super::whiteout::add(super::file::c_root(), &src.real);
            ov
        }
        None => {
            let path = resolve_path(from);
            host::fs::rename(&path, &dst.real).map_err(MoveError::Io)?;
            path
        }
    };
    // The target's overlay copy stays masked (it would shadow the renamed file).
    if dst.overlay.is_some() {
        super::whiteout::add(super::file::c_root(), &dst.real);
    }
    super::share::moved(&src.real, Some(&dst.real));
    super::ftime::renamed(&src_seen, &dst.real);
    // The read-only marks go with the file, or with a directory's files (see READ_ONLY).
    rename_read_only(&src_seen, &dst.real);
    Ok((src_seen, dst.real))
}

/// FILE_ATTRIBUTE_READONLY if `path` is marked and still exists (a mark whose file is gone,
/// deleted outside these functions, is dropped).
pub(super) fn read_only_attr(path: &std::path::Path) -> u32 {
    let mut ro = read_only_marks();
    if !ro.iter().any(|p| p == path) {
        return 0;
    }
    if host::fs::exists(path) {
        FILE_ATTRIBUTE_READONLY
    } else {
        ro.retain(|p| p != path);
        0
    }
}

/// SetFileAttributes(A/W). Wine: dlls/kernelbase/file.c SetFileAttributesW: a missing file is
/// ERROR_FILE_NOT_FOUND; FILE_ATTRIBUTE_READONLY is kept (GetFileAttributes then reports it).
fn set_file_attributes(name: &str, attrs: u32) -> bool {
    if file_attributes(name) == INVALID_FILE_ATTRIBUTES {
        return false;
    }
    super::change::notify(
        &resolve_path(name),
        super::change::FILE_NOTIFY_CHANGE_ATTRIBUTES,
    );
    set_read_only(&resolve_path(name), attrs & FILE_ATTRIBUTE_READONLY != 0);
    if attrs & 0x6 != 0 {
        crate::faked::faked!(
            "kernel32",
            "SetFileAttributes: FILE_ATTRIBUTE_HIDDEN/SYSTEM are ignored"
        );
    }
    true
}

// Recorded under Wine: tools/wineprobe null_strings.c (NULL for the string).
#[win32_derive::dllexport]
pub fn GetFileAttributesA(ctx: &mut Context, lpFileName: Ptr<u8>) -> u32 {
    if null_path(lpFileName.addr) {
        return INVALID_FILE_ATTRIBUTES;
    }
    let name = ctx.memory.read_str(lpFileName.addr);
    file_attributes(&name)
}

// Recorded under Wine: tools/wineprobe null_strings.c (NULL for the string).
#[win32_derive::dllexport]
pub fn GetFileAttributesW(ctx: &mut Context, lpFileName: Ptr<u16>) -> u32 {
    if null_path(lpFileName.addr) {
        return INVALID_FILE_ATTRIBUTES;
    }
    let name = wstr(ctx, lpFileName);
    file_attributes(&name)
}

// Wine: dlls/kernelbase/file.c SetFileAttributesA (set_file_attributes)
#[win32_derive::dllexport]
pub fn SetFileAttributesA(ctx: &mut Context, lpFileName: Ptr<u8>, dwFileAttributes: u32) -> bool {
    if null_path(lpFileName.addr) {
        return false;
    }
    let name = ctx.memory.read_str(lpFileName.addr);
    let r = set_file_attributes(&name, dwFileAttributes);
    super::dirchanges::deliver(ctx);
    r
}

// Wine: dlls/kernelbase/file.c SetFileAttributesW (set_file_attributes)
#[win32_derive::dllexport]
pub fn SetFileAttributesW(ctx: &mut Context, lpFileName: Ptr<u16>, dwFileAttributes: u32) -> bool {
    if null_path(lpFileName.addr) {
        return false;
    }
    let name = wstr(ctx, lpFileName);
    let r = set_file_attributes(&name, dwFileAttributes);
    super::dirchanges::deliver(ctx);
    r
}

// Wine: dlls/kernelbase/file.c CreateFileW (the attributes on a created file; a read-only file
// refuses write access: ERROR_ACCESS_DENIED)
#[win32_derive::dllexport(nolock)]
pub fn CreateFileW(
    ctx: &mut Context,
    lpFileName: Ptr<u16>,
    dwDesiredAccess: u32,
    dwShareMode: u32,
    _lpSecurityAttributes: Ptr<()>,
    dwCreationDisposition: Result<CreationDisposition, u32>,
    dwFlagsAndAttributes: u32,
    _hTemplateFile: u32,
) -> crate::HANDLE {
    let Ok(dwCreationDisposition) = dwCreationDisposition else {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return crate::HANDLE::invalid();
    };
    if null_path(lpFileName.addr) {
        return crate::HANDLE::invalid();
    }
    let name = wstr(ctx, lpFileName);
    let h = super::file::create_file_with_attributes(
        &name,
        dwDesiredAccess,
        dwShareMode,
        dwCreationDisposition,
        dwFlagsAndAttributes,
    );
    super::dirchanges::deliver(ctx);
    h
}

// Wine: dlls/kernelbase/file.c GetFileSize
#[win32_derive::dllexport(nolock)]
pub fn GetFileSize(ctx: &mut Context, hFile: crate::HANDLE, lpFileSizeHigh: Ptr<u32>) -> u32 {
    let kernel32 = super::lock_io(hFile.to_raw());
    if matches!(kernel32.objects.get(hFile), Some(Object::Nul(_))) {
        drop(kernel32);
        if lpFileSizeHigh.addr != 0 {
            ctx.memory.write::<u32>(lpFileSizeHigh.addr, 0);
        }
        return 0;
    }
    let Some(Object::File(file)) = kernel32.objects.get(hFile) else {
        log::warn!("GetFileSize({hFile:?}): unknown handle");
        return 0xffff_ffff;
    };
    let file = file.clone();
    let waiting = super::file::start_io_wait(hFile.to_raw());
    drop(kernel32);
    let len = super::file::host_io(|| file.size());
    drop(waiting);
    super::file::finish_nolock_io();
    if lpFileSizeHigh.addr != 0 {
        ctx.memory
            .write::<u32>(lpFileSizeHigh.addr, (len >> 32) as u32);
    }
    len as u32
}

/// Whether `h` is an open file (not a console handle or anything else).
fn is_file(h: crate::HANDLE) -> bool {
    matches!(lock().objects.get(h), Some(Object::File(_)))
}

/// GetFileTime: the times winapi keeps for the file (ftime.rs), each stored where asked.
// provenance: wine-informed dlls/kernelbase/file.c GetFileTime
// Wine: dlls/kernelbase/file.c GetFileTime
#[win32_derive::dllexport]
pub fn GetFileTime(
    ctx: &mut Context,
    hFile: crate::HANDLE,
    lpCreationTime: Ptr<u64>,
    lpLastAccessTime: Ptr<u64>,
    lpLastWriteTime: Ptr<u64>,
) -> bool {
    if !is_file(hFile) {
        set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    let times = super::file::handle_path(hFile.to_raw())
        .map(|p| super::ftime::get(&p))
        .unwrap_or([0; 3]);
    for (p, t) in [lpCreationTime, lpLastAccessTime, lpLastWriteTime]
        .into_iter()
        .zip(times)
    {
        if p.addr != 0 {
            p.write(&mut ctx.memory, t);
        }
    }
    true
}

/// SetFileTime: the given times replace the file's (ftime.rs).
// provenance: wine-informed dlls/kernelbase/file.c SetFileTime
// Wine: dlls/kernelbase/file.c SetFileTime
#[win32_derive::dllexport]
pub fn SetFileTime(
    ctx: &mut Context,
    hFile: crate::HANDLE,
    lpCreationTime: u32,
    lpLastAccessTime: u32,
    lpLastWriteTime: u32,
) -> bool {
    if !is_file(hFile) {
        set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    let read = |p: u32| (p != 0).then(|| ctx.memory.read::<u64>(p));
    let new = [
        read(lpCreationTime),
        read(lpLastAccessTime),
        read(lpLastWriteTime),
    ];
    if let Some(path) = super::file::handle_path(hFile.to_raw()) {
        super::ftime::set(&path, new);
    }
    true
}

/// BY_HANDLE_FILE_INFORMATION for an open file: the attributes, times and size the file
/// information classes report (byhandle_info.rs FileFacts: Wine reads them through
/// FileAllInformation), one link, and the volume serial number and file index
/// GetVolumeInformation and GetFileInformationByHandleEx FileIdInfo report.
// Wine: dlls/kernelbase/file.c GetFileInformationByHandle (FileAllInformation and
// FileFsVolumeInformation: dwVolumeSerialNumber, nFileIndexHigh/Low from IndexNumber)
#[win32_derive::dllexport]
pub fn GetFileInformationByHandle(
    ctx: &mut Context,
    hFile: crate::HANDLE,
    lpFileInformation: Ptr<u8>,
) -> bool {
    if !is_file(hFile) {
        set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    if lpFileInformation.addr < 0x1000 {
        return false;
    }
    // A regular file is FILE_ATTRIBUTE_ARCHIVE (tools/wineprobe/kernel32_k32cov.c), plus
    // READONLY once set; a directory (opened with FILE_FLAG_BACKUP_SEMANTICS)
    // FILE_ATTRIBUTE_DIRECTORY, size 0 (kernel32 tests file.c test_CreateFileA 1436-1442); the
    // times are GetFileTime's (ntdll tests file.c test_file_stat_information 4553-4558 compares
    // them with FileStatInformation's).
    let path = super::file::handle_path(hFile.to_raw());
    let facts = super::byhandle_info::FileFacts::of(hFile.to_raw(), path.as_deref());
    // Wine: dlls/kernelbase/file.c GetFileInformationByHandle stores the structure (a bad
    // pointer faults: guest::bad_pointer).
    let Some(info) = crate::guest::bytes_mut(&mut ctx.memory, lpFileInformation.addr, 52) else {
        crate::guest::bad_pointer("GetFileInformationByHandle", lpFileInformation.addr);
        return false;
    };
    if !facts.is_dir {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "NumberOfLinks (GetFileInformationByHandle) is always 1: the host layer reports no link counts"
        );
    }
    let index = path.as_deref().map_or(1, super::byhandle_info::file_id);
    // BY_HANDLE_FILE_INFORMATION in order: dwFileAttributes; ftCreationTime, ftLastAccessTime,
    // ftLastWriteTime; dwVolumeSerialNumber (ntdll tests file.c test_file_id_information
    // 4446-4456, passing on Windows: the serial and index are FileIdInfo's VolumeSerialNumber
    // and FileId, issue 2536); nFileSizeHigh/Low; nNumberOfLinks; nFileIndexHigh/Low.
    let mut bytes = Vec::with_capacity(52);
    bytes.extend_from_slice(&facts.attributes.to_le_bytes());
    for time in facts.times {
        bytes.extend_from_slice(&time.to_le_bytes());
    }
    for v in [
        facts.volume_serial,
        (facts.len >> 32) as u32,
        facts.len as u32,
        1,
        (index >> 32) as u32,
        index as u32,
    ] {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    if let Err(e) = super::byhandle_info::put(info, 0, &bytes) {
        log::warn!(
            "GetFileInformationByHandle: structure of {} bytes didn't fit",
            bytes.len()
        );
        set_last_error(e);
        return false;
    }
    true
}

#[repr(C)]
#[derive(zerocopy::IntoBytes, zerocopy::Immutable)]
pub struct WIN32_FIND_DATAW {
    dwFileAttributes: u32,
    ftCreationTime: [u32; 2],
    ftLastAccessTime: [u32; 2],
    ftLastWriteTime: [u32; 2],
    nFileSizeHigh: u32,
    nFileSizeLow: u32,
    dwReserved0: u32,
    dwReserved1: u32,
    cFileName: [u16; 260],
    cAlternateFileName: [u16; 14],
}

pub(super) fn find_data_w(entry: &FindEntry) -> WIN32_FIND_DATAW {
    let mut cFileName = [0u16; 260];
    for (i, u) in entry.name.encode_utf16().take(259).enumerate() {
        cFileName[i] = u;
    }
    WIN32_FIND_DATAW {
        // A regular file is FILE_ATTRIBUTE_ARCHIVE, as GetFileAttributes reports it (issue 0634).
        dwFileAttributes: if entry.is_dir {
            FILE_ATTRIBUTE_DIRECTORY
        } else {
            FILE_ATTRIBUTE_ARCHIVE
        },
        ftCreationTime: super::file::filetime_words(entry.times[0]),
        ftLastAccessTime: super::file::filetime_words(entry.times[1]),
        ftLastWriteTime: super::file::filetime_words(entry.times[2]),
        nFileSizeHigh: (entry.size >> 32) as u32,
        nFileSizeLow: entry.size as u32,
        dwReserved0: 0,
        dwReserved1: 0,
        cFileName,
        cAlternateFileName: alt_name_w(&entry.alt),
    }
}

/// WIN32_FIND_DATAW's cAlternateFileName: the short name (at most 12 characters), NUL
/// terminated. Wine: dlls/kernelbase/file.c FindNextFileW copies the directory entry's ShortName.
fn alt_name_w(alt: &str) -> [u16; 14] {
    let mut out = [0u16; 14];
    for (slot, u) in out.iter_mut().zip(alt.encode_utf16().take(13)) {
        *slot = u;
    }
    out
}

// Wine: dlls/kernelbase/file.c FindFirstFileW (FindFirstFileExW at FindExInfoStandard)
#[win32_derive::dllexport]
pub fn FindFirstFileW(
    ctx: &mut Context,
    lpFileName: Ptr<u16>,
    lpFindFileData: Ptr<WIN32_FIND_DATAW>,
) -> crate::HANDLE {
    find_first_w(ctx, lpFileName, lpFindFileData, false)
}

/// FindFirstFileW, and FindFirstFileExW at `basic` FindExInfoBasic, whose entries (this one and
/// FindNextFileW's) have no cAlternateFileName (Wine: dlls/kernelbase/file.c FindNextFileW
/// clears it for FindExInfoBasic; kernel32 tests file.c 3009 CHECK_LEVEL).
pub(super) fn find_first_w(
    ctx: &mut Context,
    lpFileName: Ptr<u16>,
    lpFindFileData: Ptr<WIN32_FIND_DATAW>,
    basic: bool,
) -> crate::HANDLE {
    if null_path(lpFileName.addr) {
        return crate::HANDLE::invalid();
    }
    let pattern = wstr(ctx, lpFileName);
    let mut entries = find_entries(&pattern);
    if basic {
        for e in &mut entries {
            e.alt.clear();
        }
    }
    let Some(first) = entries.first() else {
        return crate::HANDLE::invalid();
    };
    // Wine: dlls/kernelbase/file.c FindFirstFileExW stores *data (a bad pointer faults:
    // guest::bad_pointer).
    if lpFindFileData
        .write(&mut ctx.memory, find_data_w(first))
        .is_none()
    {
        crate::guest::bad_pointer("FindFirstFileW", lpFindFileData.addr);
        return crate::HANDLE::invalid();
    }
    lock()
        .objects
        .add(Object::FindHandle(FindHandle { entries, index: 1 }))
}

#[win32_derive::dllexport]
pub fn FindNextFileW(
    ctx: &mut Context,
    hFindFile: crate::HANDLE,
    lpFindFileData: Ptr<WIN32_FIND_DATAW>,
) -> bool {
    let mut kernel32 = lock();
    // Wine: dlls/kernelbase/file.c FindNextFileW: a handle that isn't a search is
    // ERROR_INVALID_HANDLE.
    let Some(Object::FindHandle(find)) = kernel32.objects.get_mut(hFindFile) else {
        drop(kernel32);
        log::warn!("FindNextFileW({hFindFile:?}): unknown handle");
        set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    };
    let Some(entry) = find.entries.get(find.index) else {
        drop(kernel32);
        set_last_error(18); // ERROR_NO_MORE_FILES
        return false;
    };
    let data = find_data_w(entry);
    find.index += 1;
    drop(kernel32);
    // Wine: dlls/kernelbase/file.c FindNextFileW stores *data (a bad pointer faults).
    if lpFindFileData.write(&mut ctx.memory, data).is_none() {
        crate::guest::bad_pointer("FindNextFileW", lpFindFileData.addr);
        return false;
    }
    true
}

// Recorded under Wine: tools/wineprobe null_strings.c (NULL for the string).
#[win32_derive::dllexport]
pub fn GetEnvironmentVariableW(
    ctx: &mut Context,
    lpName: Ptr<u16>,
    lpBuffer: Ptr<u16>,
    nSize: u32,
) -> u32 {
    let name = wstr(ctx, lpName);
    let Some(value) = super::env_get(&name) else {
        set_last_error(203); // ERROR_ENVVAR_NOT_FOUND
        return 0;
    };
    let units: Vec<u16> = value.encode_utf16().collect();
    if units.len() as u32 >= nSize {
        return units.len() as u32 + 1; // the size needed, with the terminator
    }
    for (i, &u) in units.iter().chain(&[0]).enumerate() {
        ctx.memory.write::<u16>(lpBuffer.addr + 2 * i as u32, u);
    }
    units.len() as u32
}

// Wine: dlls/kernelbase/file.c CreateDirectoryA
#[win32_derive::dllexport]
pub fn CreateDirectoryA(
    ctx: &mut Context,
    lpPathName: Ptr<u8>,
    _lpSecurityAttributes: u32,
) -> bool {
    let name = (lpPathName.addr != 0).then(|| ctx.memory.read_str(lpPathName.addr).to_string());
    let r = create_directory(name.as_deref(), "CreateDirectoryA");
    super::dirchanges::deliver(ctx);
    r
}

// Wine: dlls/kernelbase/file.c CreateDirectoryW
#[win32_derive::dllexport]
pub fn CreateDirectoryW(
    ctx: &mut Context,
    lpPathName: Ptr<u16>,
    _lpSecurityAttributes: u32,
) -> bool {
    let name = (lpPathName.addr != 0).then(|| wstr(ctx, lpPathName));
    let r = create_directory(name.as_deref(), "CreateDirectoryW");
    super::dirchanges::deliver(ctx);
    r
}

/// CreateDirectory of `name` (None: NULL), with Wine's errors (dlls/kernelbase/file.c
/// CreateDirectoryW, kernel32 tests directory.c 185-250): a NULL or empty name doesn't convert
/// to an NT path (ERROR_PATH_NOT_FOUND); a name with a character no file name may hold ('*',
/// '?', '<', '>', '|', '"') is STATUS_OBJECT_NAME_INVALID (ERROR_INVALID_NAME), and nothing is
/// made; a missing parent ERROR_PATH_NOT_FOUND; an existing name ERROR_ALREADY_EXISTS.
fn create_directory(name: Option<&str>, what: &str) -> bool {
    let name = name.unwrap_or_default();
    if name.is_empty() {
        set_last_error(3); // ERROR_PATH_NOT_FOUND
        return false;
    }
    let bare = ["\\\\?\\", "\\\\.\\"]
        .iter()
        .find_map(|p| name.strip_prefix(*p))
        .unwrap_or(name);
    if bare.contains(['*', '?', '<', '>', '|', '"']) {
        log::warn!("{what}({name:?}): not a valid name");
        set_last_error(123); // ERROR_INVALID_NAME
        return false;
    }
    match create_dir_guest(name) {
        Ok(path) => {
            super::change::notify(&path, super::change::FILE_NOTIFY_CHANGE_DIR_NAME);
            true
        }
        Err(err) => {
            log::warn!("{what}({name:?}): {err}");
            set_last_error(match err.kind() {
                std::io::ErrorKind::NotFound => 3, // ERROR_PATH_NOT_FOUND: the parent
                _ => io_error_code(&err),
            });
            false
        }
    }
}

/// What RemoveDirectory refuses before touching the directory: a name with a wildcard ('?' or
/// '*') is ERROR_INVALID_NAME; the current directory is ERROR_SHARING_VIOLATION, as the
/// process keeps a handle to it that doesn't share delete access (directory.c
/// test_RemoveDirectoryA/W 461-484, 510-532).
// Wine: dlls/kernelbase/file.c RemoveDirectoryW (NtOpenFile with DELETE: a wildcard name is
// STATUS_OBJECT_NAME_INVALID; the PEB's CurrentDirectory.Handle makes it
// STATUS_SHARING_VIOLATION)
fn remove_dir_refusal(name: &str) -> Option<u32> {
    // The \\?\ prefix (a path not to be normalised; path.c test_GetLongPathNameW removes one)
    // isn't a wildcard.
    let rest = name.strip_prefix("\\\\?\\").unwrap_or(name);
    if rest.contains(['?', '*']) {
        return Some(123); // ERROR_INVALID_NAME
    }
    let target = resolve_real(name);
    let cwd = resolve_real(&super::cwd::current_dir_win());
    (target == cwd).then_some(32) // ERROR_SHARING_VIOLATION
}

// Wine: dlls/kernelbase/file.c RemoveDirectoryA
#[win32_derive::dllexport]
pub fn RemoveDirectoryA(ctx: &mut Context, lpPathName: Ptr<u8>) -> bool {
    if null_directory(lpPathName.addr) {
        return false;
    }
    let name = ctx.memory.read_str(lpPathName.addr);
    if let Some(code) = remove_dir_refusal(&name) {
        set_last_error(code);
        return false;
    }
    match remove_dir_guest(&name) {
        Ok(path) => {
            super::change::removed_dir(&path);
            super::dirchanges::deliver(ctx);
            true
        }
        Err(e) => ok_or_error(Err::<(), _>(e), "RemoveDirectoryA", &name),
    }
}

// Wine: dlls/kernelbase/file.c RemoveDirectoryW
#[win32_derive::dllexport]
pub fn RemoveDirectoryW(ctx: &mut Context, lpPathName: Ptr<u16>) -> bool {
    if null_directory(lpPathName.addr) {
        return false;
    }
    let name = wstr(ctx, lpPathName);
    if let Some(code) = remove_dir_refusal(&name) {
        set_last_error(code);
        return false;
    }
    match remove_dir_guest(&name) {
        Ok(path) => {
            super::change::removed_dir(&path);
            super::dirchanges::deliver(ctx);
            true
        }
        Err(e) => ok_or_error(Err::<(), _>(e), "RemoveDirectoryW", &name),
    }
}

// Wine: dlls/kernelbase/file.c DeleteFileW
#[win32_derive::dllexport]
pub fn DeleteFileW(ctx: &mut Context, lpFileName: Ptr<u16>) -> bool {
    if null_path(lpFileName.addr) {
        return false;
    }
    let name = wstr(ctx, lpFileName);
    let r = delete_file_w(&name, "DeleteFileW");
    super::dirchanges::deliver(ctx);
    r
}

/// DeleteFileW's work on a name: the file deleted and the change notified, or FALSE with the
/// error set (`call` names the caller in the log).
// Wine: dlls/kernelbase/file.c DeleteFileW
fn delete_file_w(name: &str, call: &str) -> bool {
    match delete_file(name) {
        Ok(path) => {
            super::change::notify(&path, super::change::FILE_NOTIFY_CHANGE_FILE_NAME);
            true
        }
        Err(e) => ok_or_error(Err::<(), _>(e), call, name),
    }
}

/// Whether `name` holds a character no NT file name may (INVALID_NT_CHARS: '*', '?', '<', '>',
/// '|', '"'), a \\?\ or \\.\ prefix aside: ntdll refuses such a name,
/// STATUS_OBJECT_NAME_INVALID (ERROR_INVALID_NAME).
// Wine: dlls/ntdll/unix/file.c INVALID_NT_CHARS, nt_to_unix_file_name_no_root and
// lookup_unix_name
fn invalid_nt_name(name: &str) -> bool {
    let bare = ["\\\\?\\", "\\\\.\\"]
        .iter()
        .find_map(|p| name.strip_prefix(*p))
        .unwrap_or(name);
    bare.contains(['*', '?', '<', '>', '|', '"'])
}

/// MoveFile/MoveFileEx: rename, replacing an existing target only when asked to.
fn move_file(from: &str, to: &str, replace: Replace) -> bool {
    // Wine: dlls/kernelbase/file.c MoveFileWithProgressW opens the source (a wildcard in its
    // name: STATUS_OBJECT_NAME_INVALID), then renames it to the target, whose name ntdll
    // refuses the same way: ERROR_INVALID_NAME, nothing moved or made (kernel32 tests file.c
    // test_MoveFileA 2148-2152, "wild?.*"). A missing source is reported first (move_guest).
    if invalid_nt_name(from) || (invalid_nt_name(to) && host::fs::exists(&resolve_path(from))) {
        set_last_error(123); // ERROR_INVALID_NAME
        return false;
    }
    let kind = if host::fs::is_dir(&resolve_real(from)) {
        super::change::FILE_NOTIFY_CHANGE_DIR_NAME
    } else {
        super::change::FILE_NOTIFY_CHANGE_FILE_NAME
    };
    match rename_guest(from, to, replace) {
        Ok((src, dst)) => {
            super::change::notify_moved(&src, &dst, kind);
            true
        }
        Err(MoveError::Exists) => {
            set_last_error(183); // ERROR_ALREADY_EXISTS
            false
        }
        Err(MoveError::ReadOnly) => {
            set_last_error(5); // ERROR_ACCESS_DENIED
            false
        }
        Err(MoveError::PathNotFound) => {
            set_last_error(3); // ERROR_PATH_NOT_FOUND
            false
        }
        Err(MoveError::Io(e)) => ok_or_error(Err::<(), _>(e), "MoveFile", from),
    }
}

/// MoveFileA/W: MoveFileEx without flags; with a NULL target the file is deleted, as recorded
/// under Wine 12 (tools/wineprobe move_null.c).
// Wine: dlls/kernel32/path.c MoveFileA -> MoveFileWithProgressW (dlls/kernelbase/file.c)
#[win32_derive::dllexport]
pub fn MoveFileA(ctx: &mut Context, lpExistingFileName: Ptr<u8>, lpNewFileName: Ptr<u8>) -> bool {
    if null_path(lpExistingFileName.addr) {
        return false;
    }
    let from = ctx.memory.read_str(lpExistingFileName.addr);
    let to = (lpNewFileName.addr != 0).then(|| ctx.memory.read_str(lpNewFileName.addr));
    let r = move_file_ex(&from, to.as_deref(), 0);
    super::dirchanges::deliver(ctx);
    r
}

// Wine: dlls/kernel32/path.c MoveFileW -> MoveFileWithProgressW (dlls/kernelbase/file.c)
#[win32_derive::dllexport]
pub fn MoveFileW(ctx: &mut Context, lpExistingFileName: Ptr<u16>, lpNewFileName: Ptr<u16>) -> bool {
    if null_path(lpExistingFileName.addr) {
        return false;
    }
    let from = wstr(ctx, lpExistingFileName);
    let to = (lpNewFileName.addr != 0).then(|| wstr(ctx, lpNewFileName));
    let r = move_file_ex(&from, to.as_deref(), 0);
    super::dirchanges::deliver(ctx);
    r
}

/// MoveFileExA: MoveFileExW's work on the ANSI names (Wine: dlls/kernel32/file.c MoveFileExA ->
/// kernelbase MoveFileWithProgressA/W). MOVEFILE_REPLACE_EXISTING replaces; WRITE_THROUGH needs
/// nothing more here (moves complete at once); COPY_ALLOWED is ignored (logged: a rename the host
/// refuses across file systems isn't retried as a copy); DELAY_UNTIL_REBOOT records the move for
/// a reboot that never comes, so nothing moves; a NULL target deletes the file.
// Wine: dlls/kernel32/file.c MoveFileExA
#[win32_derive::dllexport]
pub fn MoveFileExA(
    ctx: &mut Context,
    lpExistingFileName: Ptr<u8>,
    lpNewFileName: Ptr<u8>,
    dwFlags: u32,
) -> bool {
    if null_path(lpExistingFileName.addr) {
        return false;
    }
    let from = ctx.memory.read_str(lpExistingFileName.addr);
    let to = (lpNewFileName.addr != 0).then(|| ctx.memory.read_str(lpNewFileName.addr));
    let r = move_file_ex(&from, to.as_deref(), dwFlags);
    super::dirchanges::deliver(ctx);
    r
}

/// MoveFileEx's flags (Wine: dlls/kernelbase/file.c MoveFileWithProgressW).
fn move_file_ex(from: &str, to: Option<&str>, flags: u32) -> bool {
    const MOVEFILE_REPLACE_EXISTING: u32 = 1;
    const MOVEFILE_COPY_ALLOWED: u32 = 2;
    const MOVEFILE_DELAY_UNTIL_REBOOT: u32 = 4;
    if flags & MOVEFILE_DELAY_UNTIL_REBOOT != 0 {
        // Wine: add_boot_rename_entry (PendingFileRenameOperations), done at the next boot.
        crate::faked::faked!(
            "kernel32",
            "MoveFileEx(MOVEFILE_DELAY_UNTIL_REBOOT): succeeds without moving or recording (no reboot happens)"
        );
        return true;
    }
    // A NULL target deletes the source (Wine: MoveFileWithProgressW,
    // `if (!dest) return DeleteFileW( source );`, after the DELAY_UNTIL_REBOOT check above).
    let Some(to) = to else {
        return delete_file_w(from, "MoveFileEx");
    };
    // Wine: MoveFileWithProgressW copies and deletes when the rename fails with
    // STATUS_NOT_SAME_DEVICE and COPY_ALLOWED is set; here the host's rename error stands.
    crate::faked::flags(
        "kernel32",
        "MoveFileEx",
        flags,
        &[(MOVEFILE_COPY_ALLOWED, "MOVEFILE_COPY_ALLOWED")],
    );
    let replace = if flags & MOVEFILE_REPLACE_EXISTING != 0 {
        Replace::Unused
    } else {
        Replace::No
    };
    move_file(from, to, replace)
}

// Wine: dlls/kernelbase/file.c MoveFileExW -> MoveFileWithProgressW
#[win32_derive::dllexport]
pub fn MoveFileExW(
    ctx: &mut Context,
    lpExistingFileName: Ptr<u16>,
    lpNewFileName: Ptr<u16>,
    dwFlags: u32,
) -> bool {
    if null_path(lpExistingFileName.addr) {
        return false;
    }
    let from = wstr(ctx, lpExistingFileName);
    let to = (lpNewFileName.addr != 0).then(|| wstr(ctx, lpNewFileName));
    let r = move_file_ex(&from, to.as_deref(), dwFlags);
    super::dirchanges::deliver(ctx);
    r
}

/// ReplaceFile: `replacement` takes `replaced`'s name, `replaced` going to `backup` first when
/// one is named. Both must exist; a read-only or directory `replaced` and a replacement that
/// can't be opened for writing and deleting (read-only, open without sharing those, or held by a
/// writable or image mapping) are refused before anything moves, as are a `replaced` not shared for deletion and a backup file
/// in use.
// Wine: dlls/kernelbase/file.c ReplaceFileW. Wine moves `replaced` aside to a temporary file
// and deletes it before moving the replacement in; the host's rename replaces it in one step
// (the same result, and `replaced` survives a failed move). The reserved arguments are ignored,
// as in Wine. Wine FIXMEs any dwReplaceFlags and goes on; here IGNORE_MERGE_ERRORS (0x2) and
// IGNORE_ACL_ERRORS (0x4) need nothing (there's no merge or ACL step to fail), while
// WRITE_THROUGH (0x1) and unknown bits are logged as ignored (faked.rs) and the call goes on.
fn replace_file(
    call: &'static str,
    flags: u32,
    replaced: Option<&str>,
    replacement: Option<&str>,
    backup: Option<&str>,
) -> bool {
    crate::faked::flags(
        "kernel32",
        call,
        flags,
        &[(0x1, "REPLACEFILE_WRITE_THROUGH")],
    );
    let unknown = flags & !0x7;
    if unknown != 0 {
        crate::faked::value(
            "kernel32",
            call,
            format_args!("dwReplaceFlags {unknown:#x}"),
        );
    }
    let (Some(replaced), Some(replacement)) = (replaced, replacement) else {
        set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    };
    let attrs = file_attributes(replaced);
    if attrs == INVALID_FILE_ATTRIBUTES {
        return false; // (its last error: file or path not found)
    }
    if attrs & (FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_DIRECTORY) != 0 {
        set_last_error(5); // ERROR_ACCESS_DENIED
        return false;
    }
    // NtOpenFile(GENERIC_READ | GENERIC_WRITE | DELETE, no sharing, FILE_NON_DIRECTORY_FILE).
    let attrs = file_attributes(replacement);
    if attrs == INVALID_FILE_ATTRIBUTES {
        return false;
    }
    if attrs & (FILE_ATTRIBUTE_READONLY | FILE_ATTRIBUTE_DIRECTORY) != 0 {
        set_last_error(5); // ERROR_ACCESS_DENIED
        return false;
    }
    if super::share::conflicts(&super::share::key(replacement), 0xc001_0000, 0) {
        set_last_error(32); // ERROR_SHARING_VIOLATION
        return false;
    }
    // A writable or image mapping holds the replacement's data as a writer's open would
    // (testdata/replace_more.wine.txt); a read-only one doesn't stop the rename.
    let key = super::share::key(replacement);
    if let Some((error, why)) = super::k32file3::open_refusal(&key, true, false, false, false) {
        super::share::log_refusal(replacement, error, why);
        set_last_error(error);
        return false;
    }
    // What is in the way of `replaced` and `backup` is looked at before either file is renamed
    // (testdata/file_replace.wine.txt): `replaced` must be shared for deletion, and a backup
    // file that is open, however it is shared, or mapped isn't overwritten.
    if super::share::delete_unshared(replaced) {
        let why = "ReplaceFile: a handle on the replaced file doesn't share FILE_SHARE_DELETE";
        super::share::log_refusal(replaced, 32, why);
        set_last_error(32); // ERROR_SHARING_VIOLATION
        return false;
    }
    if let Some(backup) = backup
        && (super::share::is_open(backup)
            || super::k32file3::is_mapped_key(&super::share::key(backup)))
    {
        let why = "ReplaceFile: the backup file is open or mapped";
        super::share::log_refusal(backup, 5, why);
        set_last_error(5); // ERROR_ACCESS_DENIED
        return false;
    }
    if let Some(backup) = backup {
        if !move_file(replaced, backup, Replace::InUse) {
            return false;
        }
    }
    if !move_file(replacement, replaced, Replace::InUse) {
        // ERROR_UNABLE_TO_MOVE_REPLACEMENT(_2): whether `replaced` already went to `backup`.
        set_last_error(if backup.is_some() { 1177 } else { 1176 });
        return false;
    }
    true
}

// Wine: dlls/kernelbase/file.c ReplaceFileW
#[win32_derive::dllexport]
pub fn ReplaceFileW(
    ctx: &mut Context,
    lpReplacedFileName: Ptr<u16>,
    lpReplacementFileName: Ptr<u16>,
    lpBackupFileName: Ptr<u16>,
    dwReplaceFlags: u32,
    _lpExclude: u32,
    _lpReserved: u32,
) -> bool {
    let s = |p: Ptr<u16>| (p.addr != 0).then(|| wstr(ctx, p));
    let (a, b, c) = (
        s(lpReplacedFileName),
        s(lpReplacementFileName),
        s(lpBackupFileName),
    );
    let ok = replace_file(
        "ReplaceFileW",
        dwReplaceFlags,
        a.as_deref(),
        b.as_deref(),
        c.as_deref(),
    );
    super::dirchanges::deliver(ctx);
    ok
}

/// ReplaceFile: kernel32's export of ReplaceFileW under the plain name.
// Wine: dlls/kernel32/kernel32.spec ReplaceFile (-import ReplaceFileW)
#[win32_derive::dllexport]
pub fn ReplaceFile(
    ctx: &mut Context,
    lpReplacedFileName: Ptr<u16>,
    lpReplacementFileName: Ptr<u16>,
    lpBackupFileName: Ptr<u16>,
    dwReplaceFlags: u32,
    lpExclude: u32,
    lpReserved: u32,
) -> bool {
    ReplaceFileW(
        ctx,
        lpReplacedFileName,
        lpReplacementFileName,
        lpBackupFileName,
        dwReplaceFlags,
        lpExclude,
        lpReserved,
    )
}

// Wine: dlls/kernel32/file.c ReplaceFileA (ReplaceFileW of the converted names)
#[win32_derive::dllexport]
pub fn ReplaceFileA(
    ctx: &mut Context,
    lpReplacedFileName: Ptr<u8>,
    lpReplacementFileName: Ptr<u8>,
    lpBackupFileName: Ptr<u8>,
    dwReplaceFlags: u32,
    _lpExclude: u32,
    _lpReserved: u32,
) -> bool {
    let s = |p: Ptr<u8>| (p.addr != 0).then(|| ctx.memory.read_str(p.addr).to_string());
    let (a, b, c) = (
        s(lpReplacedFileName),
        s(lpReplacementFileName),
        s(lpBackupFileName),
    );
    let ok = replace_file(
        "ReplaceFileA",
        dwReplaceFlags,
        a.as_deref(),
        b.as_deref(),
        c.as_deref(),
    );
    super::dirchanges::deliver(ctx);
    ok
}

// Wine: dlls/kernelbase/file.c CopyFileW (copy_file)
#[win32_derive::dllexport]
pub fn CopyFileW(
    ctx: &mut Context,
    lpExistingFileName: Ptr<u16>,
    lpNewFileName: Ptr<u16>,
    bFailIfExists: bool,
) -> bool {
    if lpExistingFileName.addr == 0 || lpNewFileName.addr == 0 {
        set_last_error(3); // ERROR_PATH_NOT_FOUND
        return false;
    }
    let (from, to) = (wstr(ctx, lpExistingFileName), wstr(ctx, lpNewFileName));
    let r = copy_file("CopyFileW", &from, &to, bFailIfExists);
    super::dirchanges::deliver(ctx);
    r
}

#[win32_derive::dllexport]
pub fn SetUnhandledExceptionFilter(_ctx: &mut Context, lpTopLevelExceptionFilter: u32) -> u32 {
    // Wine: dlls/kernelbase/debug.c SetUnhandledExceptionFilter: swaps in the new top-level
    // filter and returns the old one (UnhandledExceptionFilter calls it).
    super::TOP_FILTER.swap(
        lpTopLevelExceptionFilter,
        std::sync::atomic::Ordering::AcqRel,
    )
}

#[win32_derive::dllexport]
pub fn SetErrorMode(_ctx: &mut Context, uMode: u32) -> u32 {
    // Wine: dlls/kernelbase/process.c SetErrorMode: stores the process's mode and returns the
    // previous one, 0 at first (recorded under Wine: tools/wineprobe/kernel32_k32cov.c). No
    // error box is ever shown here, whatever the mode.
    ERROR_MODE.swap(uMode, std::sync::atomic::Ordering::Relaxed)
}

/// The process's error mode (SetErrorMode). Wine: ProcessDefaultHardErrorMode.
pub(crate) static ERROR_MODE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// SYSTEMTIME for now, UTC or local (host::wall_clock).
pub(crate) fn system_time(local: bool) -> [u16; 8] {
    let (ms, offset_min) = host::wall_clock();
    let ms = ms as i64 + if local { offset_min as i64 * 60_000 } else { 0 };
    let (secs, ms) = (ms.div_euclid(1000), ms.rem_euclid(1000) as u16);
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    // provenance-begin: other-LicenseRef-PublicDomain Howard Hinnant, "chrono-Compatible Low-Level Date Algorithms" (howardhinnant.github.io/date_algorithms.html: "Consider these donated to the public domain.") civil_from_days (LicenseRef-PublicDomain)
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    // provenance-end
    let year = yoe + era * 400 + (month <= 2) as i64;
    let dow = (days + 4).rem_euclid(7); // 1970-01-01 was a Thursday
    [
        year as u16,
        month as u16,
        dow as u16,
        day as u16,
        (rem / 3600) as u16,
        (rem / 60 % 60) as u16,
        (rem % 60) as u16,
        ms,
    ]
}

fn write_system_time(ctx: &mut Context, p: Ptr<u16>, local: bool) {
    for (i, v) in system_time(local).iter().enumerate() {
        ctx.memory.write::<u16>(p.addr + 2 * i as u32, *v);
    }
}

// Lock-free in parallel mode (nolock, issue 2011): host wall clock written to caller buffer.
// Wine: dlls/kernelbase/file.c GetLocalTime
#[win32_derive::dllexport(nolock)]
pub fn GetLocalTime(ctx: &mut Context, lpSystemTime: Ptr<u16>) {
    write_system_time(ctx, lpSystemTime, true);
}

// Lock-free in parallel mode (nolock, issue 2011): host wall clock written to caller buffer.
// Wine: dlls/kernelbase/file.c GetSystemTime
#[win32_derive::dllexport(nolock)]
pub fn GetSystemTime(ctx: &mut Context, lpSystemTime: Ptr<u16>) {
    write_system_time(ctx, lpSystemTime, false);
}

// provenance: wine-informed dlls/kernelbase/file.c copy_file
/// CopyFile(A/W). Wine: dlls/kernelbase/file.c copy_file: the source must open (its error
/// otherwise); without COPY_FILE_FAIL_IF_EXISTS a destination that is the source itself is
/// ERROR_SHARING_VIOLATION; with it an existing destination is ERROR_FILE_EXISTS (CREATE_NEW);
/// success sets the last error to 0.
fn copy_file(what: &str, from: &str, to: &str, fail_if_exists: bool) -> bool {
    const GENERIC_READ: u32 = 0x8000_0000;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;
    const FILE_SHARE_DELETE: u32 = 4;
    if from.is_empty() || to.is_empty() {
        set_last_error(3); // ERROR_PATH_NOT_FOUND
        return false;
    }
    let (src, dst) = (resolve_path(from), resolve_path(to));
    // Wine's copy_file opens the source with CreateFileW(GENERIC_READ, OPEN_EXISTING), no
    // FILE_FLAG_BACKUP_SEMANTICS: a directory, also one only the overlay has (issue 1273), is
    // ERROR_ACCESS_DENIED (kernel32 tests file.c test_CreateFile directory loop 4572-4601).
    if super::file::overlay_only_dir(from) {
        set_last_error(5); // ERROR_ACCESS_DENIED
        return false;
    }
    if !host::fs::exists(&src) || host::fs::is_dir(&src) {
        set_last_error(if host::fs::is_dir(&src) { 5 } else { 2 }); // ACCESS_DENIED, FILE_NOT_FOUND
        return false;
    }
    // Wine: kernelbase/file.c copy_file opens source with GENERIC_READ and
    // FILE_SHARE_READ|FILE_SHARE_WRITE|FILE_SHARE_DELETE (kernel32 tests file.c 740-765).
    let src_key = super::share::key(from);
    if super::share::conflicts(
        &src_key,
        GENERIC_READ,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
    ) {
        set_last_error(32); // ERROR_SHARING_VIOLATION
        return false;
    }
    if fail_if_exists && host::fs::exists(&dst) {
        set_last_error(80); // ERROR_FILE_EXISTS
        return false;
    }
    if !fail_if_exists && src == dst {
        set_last_error(32); // ERROR_SHARING_VIOLATION
        return false;
    }
    // Wine's copy_file creates the destination with GENERIC_WRITE and
    // FILE_SHARE_READ|FILE_SHARE_WRITE (no FILE_SHARE_DELETE) (kernel32 tests file.c 767-845):
    // share conflict -> ERROR_SHARING_VIOLATION, active mapping on existing dest ->
    // ERROR_USER_MAPPED_FILE, read-only dest -> ERROR_ACCESS_DENIED.
    if host::fs::exists(&dst) {
        let dst_key = super::share::key(to);
        if super::share::conflicts(&dst_key, GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE) {
            set_last_error(32); // ERROR_SHARING_VIOLATION
            return false;
        }
        if super::k32file3::is_mapped_key(&dst_key) {
            set_last_error(1224); // ERROR_USER_MAPPED_FILE
            return false;
        }
    }
    if read_only_attr(&dst) != 0 {
        set_last_error(5); // ERROR_ACCESS_DENIED
        return false;
    }
    // Never into the shared THESEUS_OVERLAY: an overlaid destination is replaced in the real
    // tree (copy-up, its overlay copy masked).
    let dst = match super::file::resolve_for_write(to, false) {
        Ok(p) => p,
        Err(code) => {
            set_last_error(code); // a directory only the overlay has (issue 1268)
            return false;
        }
    };
    let ok = ok_or_error(host::fs::copy(&src, &dst), what, from);
    if ok {
        set_read_only(&dst, read_only_attr(&src) != 0);
        // Wine: copy_file gives the destination the source's FileBasicInformation (its times).
        let t = super::ftime::get(&src);
        super::ftime::set(&dst, t.map(Some));
        super::change::notify(&dst, super::change::FILE_NOTIFY_CHANGE_FILE_NAME);
        set_last_error(0);
    }
    ok
}

// Wine: dlls/kernel32/path.c CopyFileA (kernelbase/file.c copy_file)
#[win32_derive::dllexport]
pub fn CopyFileA(
    ctx: &mut Context,
    lpExistingFileName: Ptr<u8>,
    lpNewFileName: Ptr<u8>,
    bFailIfExists: bool,
) -> bool {
    if lpExistingFileName.addr == 0 || lpNewFileName.addr == 0 {
        set_last_error(3); // ERROR_PATH_NOT_FOUND
        return false;
    }
    let from = ctx.memory.read_str(lpExistingFileName.addr);
    let to = ctx.memory.read_str(lpNewFileName.addr);
    let r = copy_file("CopyFileA", &from, &to, bFailIfExists);
    super::dirchanges::deliver(ctx);
    r
}

/// Write `s` plus a terminator into a buffer of `size` bytes (see put_wstr).
fn put_str(ctx: &mut Context, buf: Ptr<u8>, size: u32, s: &str) -> u32 {
    if (size as usize) < s.len() + 1 {
        return s.len() as u32 + 1;
    }
    for (i, b) in s.bytes().chain(std::iter::once(0)).enumerate() {
        ctx.memory.write::<u8>(buf.addr + i as u32, b);
    }
    s.len() as u32
}

// The Windows directories, as on Windows 98. Nothing is there: programs ask for them to find
// system files (Unreal's first-run setup looks for DirectX and 3D drivers in them).
pub(crate) const WINDOWS_DIR: &str = "C:\\WINDOWS";
pub const SYSTEM_DIR: &str = "C:\\WINDOWS\\SYSTEM";

#[win32_derive::dllexport]
pub fn GetWindowsDirectoryA(ctx: &mut Context, lpBuffer: Ptr<u8>, uSize: u32) -> u32 {
    put_str(ctx, lpBuffer, uSize, WINDOWS_DIR)
}

#[win32_derive::dllexport]
pub fn GetWindowsDirectoryW(ctx: &mut Context, lpBuffer: Ptr<u16>, uSize: u32) -> u32 {
    put_wstr(ctx, lpBuffer, uSize, WINDOWS_DIR)
}

/// GetSystemWindowsDirectoryA/W: the Windows directory (Wine: dlls/kernelbase/file.c
/// GetSystemWindowsDirectoryW returns GetWindowsDirectoryW's; kernel32 file.c checks it the same
/// way).
// Wine: dlls/kernelbase/file.c GetSystemWindowsDirectoryA
#[win32_derive::dllexport]
pub fn GetSystemWindowsDirectoryA(ctx: &mut Context, lpBuffer: Ptr<u8>, uSize: u32) -> u32 {
    GetWindowsDirectoryA(ctx, lpBuffer, uSize)
}

// Wine: dlls/kernelbase/file.c GetSystemWindowsDirectoryW
#[win32_derive::dllexport]
pub fn GetSystemWindowsDirectoryW(ctx: &mut Context, lpBuffer: Ptr<u16>, uSize: u32) -> u32 {
    GetWindowsDirectoryW(ctx, lpBuffer, uSize)
}

/// GetSystemWow64DirectoryA/W: this is a 32-bit Windows, not WoW64 (IsWow64Process says FALSE),
/// so there's none: 0 with ERROR_CALL_NOT_IMPLEMENTED (Wine: dlls/kernelbase/file.c
/// GetSystemWow64DirectoryA/W, !is_win64 && !is_wow64).
// Wine: dlls/kernelbase/file.c GetSystemWow64DirectoryA
#[win32_derive::dllexport]
pub fn GetSystemWow64DirectoryA(_ctx: &mut Context, _lpBuffer: Ptr<u8>, _uSize: u32) -> u32 {
    super::set_last_error(120); // ERROR_CALL_NOT_IMPLEMENTED
    0
}

// Wine: dlls/kernelbase/file.c GetSystemWow64DirectoryW
#[win32_derive::dllexport]
pub fn GetSystemWow64DirectoryW(_ctx: &mut Context, _lpBuffer: Ptr<u16>, _uSize: u32) -> u32 {
    super::set_last_error(120); // ERROR_CALL_NOT_IMPLEMENTED
    0
}

#[win32_derive::dllexport]
pub fn GetSystemDirectoryA(ctx: &mut Context, lpBuffer: Ptr<u8>, uSize: u32) -> u32 {
    put_str(ctx, lpBuffer, uSize, SYSTEM_DIR)
}

#[win32_derive::dllexport]
pub fn GetSystemDirectoryW(ctx: &mut Context, lpBuffer: Ptr<u16>, uSize: u32) -> u32 {
    put_wstr(ctx, lpBuffer, uSize, SYSTEM_DIR)
}

/// GetFileAttributesExA(GetFileExInfoStandard): WIN32_FILE_ATTRIBUTE_DATA, the attributes, the
/// file times (as GetFileTime) and the size.
// Wine: dlls/kernelbase/file.c GetFileAttributesExA
#[win32_derive::dllexport]
pub fn GetFileAttributesExA(
    ctx: &mut Context,
    lpFileName: Ptr<u8>,
    fInfoLevelId: u32,
    lpFileInformation: u32,
) -> bool {
    if fInfoLevelId != 0 {
        log::warn!("GetFileAttributesExA: info level {fInfoLevelId}");
        set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    if null_path(lpFileName.addr) {
        return false;
    }
    let name = ctx.memory.read_str(lpFileName.addr);
    let attrs = file_attributes(&name);
    if attrs == INVALID_FILE_ATTRIBUTES {
        return false;
    }
    let mut size = 0u64;
    if attrs & FILE_ATTRIBUTE_DIRECTORY == 0 {
        let path = resolve_path(&name);
        if let Ok(mut f) = host::fs::OpenOptions::new().read(true).open(&path) {
            size = f.seek(SeekFrom::End(0)).unwrap_or(0);
        }
    }
    // The times GetFileTime reports (ftime.rs); a directory's aren't kept: 0.
    let times = if attrs & FILE_ATTRIBUTE_DIRECTORY == 0 {
        super::ftime::get(&resolve_path(&name))
    } else {
        [0; 3]
    };
    ctx.memory.write::<u32>(lpFileInformation, attrs);
    for (i, t) in times.iter().enumerate() {
        // Three FILETIMEs, each two DWORDs (4-byte aligned in the structure).
        let at = lpFileInformation
            .wrapping_add(4)
            .wrapping_add((i as u32).wrapping_mul(8));
        ctx.memory.write::<u32>(at, *t as u32);
        ctx.memory
            .write::<u32>(at.wrapping_add(4), (*t >> 32) as u32);
    }
    ctx.memory
        .write::<u32>(lpFileInformation + 28, (size >> 32) as u32);
    ctx.memory.write::<u32>(lpFileInformation + 32, size as u32);
    true
}

// provenance: wine-informed dlls/kernelbase/file.c CompareFileTime
#[win32_derive::dllexport]
pub fn CompareFileTime(ctx: &mut Context, lpFileTime1: u32, lpFileTime2: u32) -> i32 {
    // Wine: dlls/kernelbase/file.c CompareFileTime: either pointer NULL is -1.
    if lpFileTime1 == 0 || lpFileTime2 == 0 {
        return -1;
    }
    let a = ctx.memory.read::<u64>(lpFileTime1);
    let b = ctx.memory.read::<u64>(lpFileTime2);
    a.cmp(&b) as i32
}
