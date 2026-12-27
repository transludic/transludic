//! The 16-bit-era file functions Win32 kept (_lopen, _lcreat, _lread, _hwrite, _llseek, ...,
//! OpenFile) and SearchPath: thin layers over CreateFile, ReadFile, WriteFile and
//! SetFilePointer, as Wine's are (dlls/kernel32/file.c, dlls/kernelbase/file.c).

#![allow(non_snake_case)]

use runtime::Context;

use crate::Ptr;

const HFILE_ERROR: u32 = 0xffff_ffff;
const INVALID_HANDLE: u32 = 0xffff_ffff;

const OF_READ: u32 = 0x0;
const OF_WRITE: u32 = 0x1;
const OF_READWRITE: u32 = 0x2;
const OF_SHARE_EXCLUSIVE: u32 = 0x10;
const OF_SHARE_DENY_WRITE: u32 = 0x20;
const OF_SHARE_DENY_READ: u32 = 0x30;
const OF_PARSE: u32 = 0x100;
const OF_DELETE: u32 = 0x200;
const OF_VERIFY: u32 = 0x400;
const OF_CREATE: u32 = 0x1000;
const OF_EXIST: u32 = 0x4000;
const OF_REOPEN: u32 = 0x8000;

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;

fn create_file(ctx: &mut Context, path: u32, access: u32, share: u32, creation: u32) -> u32 {
    super::CreateFileA(
        ctx,
        Ptr::new(path),
        access,
        share,
        Ptr::new(0),
        super::CreationDisposition::try_from(creation),
        0x80, // FILE_ATTRIBUTE_NORMAL
        0,
    )
    .to_raw()
}

/// Wine's create_file_OF: an OF_* mode as CreateFileA's access, sharing and disposition.
// provenance: wine-informed dlls/kernel32/file.c create_file_OF
fn create_file_of(ctx: &mut Context, path: u32, mode: u32) -> u32 {
    let (creation, access) = if mode & OF_CREATE != 0 {
        (2, GENERIC_READ | GENERIC_WRITE) // CREATE_ALWAYS
    } else {
        let access = match mode & 3 {
            OF_READ => GENERIC_READ,
            OF_WRITE => GENERIC_WRITE,
            OF_READWRITE => GENERIC_READ | GENERIC_WRITE,
            _ => 0,
        };
        (3, access) // OPEN_EXISTING
    };
    let share = match mode & 0x70 {
        OF_SHARE_EXCLUSIVE => 0,
        OF_SHARE_DENY_WRITE => 1, // FILE_SHARE_READ
        OF_SHARE_DENY_READ => 2,  // FILE_SHARE_WRITE
        _ => 3,
    };
    create_file(ctx, path, access, share, creation)
}

/// _lcreat: CreateFileA(GENERIC_READ | GENERIC_WRITE, CREATE_ALWAYS).
// provenance: wine-informed dlls/kernel32/file.c _lcreat
// Wine: dlls/kernel32/file.c _lcreat
#[win32_derive::dllexport]
pub fn _lcreat(ctx: &mut Context, lpPathName: u32, iAttribute: i32) -> u32 {
    // Wine: CreateFileA(path, GENERIC_READ | GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE,
    // NULL, CREATE_ALWAYS, attr & 7, 0): read-only (1) is kept on the new file, though this
    // handle still writes (kernel32 tests file.c 331-348); HIDDEN/SYSTEM aren't kept.
    super::CreateFileA(
        ctx,
        Ptr::new(lpPathName),
        GENERIC_READ | GENERIC_WRITE,
        3,
        Ptr::new(0),
        Ok(super::CreationDisposition::CREATE_ALWAYS),
        (iAttribute & 7) as u32,
        0,
    )
    .to_raw()
}

// provenance: wine-informed dlls/kernel32/file.c _lopen
// Wine: dlls/kernel32/file.c _lopen
#[win32_derive::dllexport]
pub fn _lopen(ctx: &mut Context, lpPathName: u32, iReadWrite: u32) -> u32 {
    create_file_of(ctx, lpPathName, iReadWrite & !OF_CREATE)
}

// provenance: wine-informed dlls/kernel32/file.c _lclose
// Wine: dlls/kernel32/file.c _lclose
#[win32_derive::dllexport]
pub fn _lclose(ctx: &mut Context, hFile: u32) -> u32 {
    if super::CloseHandle(ctx, crate::HANDLE::from_raw(hFile)) {
        0
    } else {
        HFILE_ERROR
    }
}

// provenance: wine-informed dlls/kernel32/file.c _lread
// Wine: dlls/kernel32/file.c _lread
#[win32_derive::dllexport]
pub fn _lread(ctx: &mut Context, hFile: u32, lpBuffer: u32, uBytes: u32) -> u32 {
    let scratch = scratch_u32(ctx);
    if !super::ReadFile(
        ctx,
        crate::HANDLE::from_raw(hFile),
        Ptr::new(lpBuffer),
        uBytes,
        Ptr::new(scratch),
        Ptr::new(0),
    ) {
        return HFILE_ERROR;
    }
    ctx.memory.read::<u32>(scratch)
}

// provenance: wine-informed dlls/kernel32/file.c _hread
// Wine: dlls/kernel32/file.c _hread
#[win32_derive::dllexport]
pub fn _hread(ctx: &mut Context, hFile: u32, lpBuffer: u32, lBytes: u32) -> u32 {
    _lread(ctx, hFile, lpBuffer, lBytes)
}

/// _hwrite: a count of 0 truncates (or extends) the file at the current position.
// provenance: wine-informed dlls/kernel32/file.c _hwrite
// Wine: dlls/kernel32/file.c _hwrite
#[win32_derive::dllexport]
pub fn _hwrite(ctx: &mut Context, hFile: u32, lpBuffer: u32, lBytes: u32) -> u32 {
    if lBytes == 0 {
        return if super::SetEndOfFile(ctx, crate::HANDLE::from_raw(hFile)) {
            0
        } else {
            HFILE_ERROR
        };
    }
    let scratch = scratch_u32(ctx);
    if super::WriteFile(
        ctx,
        hFile,
        Ptr::new(lpBuffer),
        lBytes,
        Ptr::new(scratch),
        Ptr::new(0),
    ) == 0
    {
        return HFILE_ERROR;
    }
    ctx.memory.read::<u32>(scratch)
}

// provenance: wine-informed dlls/kernel32/file.c _lwrite
// Wine: dlls/kernel32/file.c _lwrite
#[win32_derive::dllexport]
pub fn _lwrite(ctx: &mut Context, hFile: u32, lpBuffer: u32, uBytes: u32) -> u32 {
    _hwrite(ctx, hFile, lpBuffer, uBytes)
}

// provenance: wine-informed dlls/kernel32/file.c _llseek
// Wine: dlls/kernel32/file.c _llseek
#[win32_derive::dllexport]
pub fn _llseek(ctx: &mut Context, hFile: u32, lOffset: i32, iOrigin: u32) -> u32 {
    super::SetFilePointer(
        ctx,
        crate::HANDLE::from_raw(hFile),
        lOffset,
        Ptr::new(0),
        super::MoveMethod::try_from(iOrigin),
    )
}

/// A u32 of guest scratch below the stack, for the count the wrapped call stores.
fn scratch_u32(ctx: &mut Context) -> u32 {
    ctx.cpu.regs.esp.wrapping_sub(0x200) & !3
}

/// Whether a name holds a path of its own (Wine's contains_path: not a plain relative name,
/// or one starting with ".\" or "..\"), so SearchPath doesn't search for it.
fn contains_path(name: &str) -> bool {
    let b = name.as_bytes();
    let sep = |c: u8| c == b'\\' || c == b'/';
    if b.first().copied().is_some_and(sep) || b.get(1) == Some(&b':') {
        return true;
    }
    if b.first() != Some(&b'.') {
        return false;
    }
    b.get(1).copied().is_some_and(sep)
        || (b.get(1) == Some(&b'.') && b.get(2).copied().is_some_and(sep))
}

/// `name` with `ext` appended when its last component has no '.' (Wine's append_ext).
fn append_ext(name: &str, ext: Option<&str>) -> Option<String> {
    let ext = ext?;
    match name.rfind('.') {
        Some(i) if !name.get(i..).unwrap_or("").contains(['\\', '/']) => None,
        _ => Some(format!("{name}{ext}")),
    }
}

fn exists(name: &str) -> bool {
    super::wide::file_attributes(name) != super::wide::INVALID_FILE_ATTRIBUTES
}

// provenance: wine-informed dlls/ntdll/loader.c RtlGetSearchPath
/// The directories SearchPath looks in by default (Wine: RtlGetSearchPath): the program's
/// directory, the current directory, the system and Windows directories, then PATH.
pub(crate) fn default_search_path() -> Vec<String> {
    let mut dirs = Vec::new();
    if let Some(exe) = super::dll::module_path(0) {
        if let Some((dir, _)) = exe.rsplit_once('\\') {
            dirs.push(dir.to_string());
        }
    }
    dirs.push(".".to_string());
    dirs.extend(system_search_path());
    dirs
}

// provenance: wine-informed dlls/ntdll/loader.c RtlGetSearchPath
/// The end of `default_search_path`, after the program's and the current directory: the system and
/// Windows directories, then PATH's.
pub(crate) fn system_search_path() -> Vec<String> {
    let mut dirs = vec![
        super::wide::SYSTEM_DIR.to_string(),
        super::wide::WINDOWS_DIR.to_string(),
    ];
    if let Some(path) = super::env::env_get("PATH") {
        dirs.extend(
            path.split(';')
                .filter(|d| !d.is_empty())
                .map(str::to_string),
        );
    }
    dirs
}

/// SearchPath's search: the full path of the file found, or None (ERROR_FILE_NOT_FOUND).
// provenance: wine-informed dlls/kernelbase/file.c SearchPathW
pub(crate) fn search_path(path: Option<&str>, name: &str, ext: Option<&str>) -> Option<String> {
    if contains_path(name) {
        if exists(name) {
            return Some(super::extra::full_path(name));
        }
        let with_ext = append_ext(name, ext)?;
        return exists(&with_ext).then(|| super::extra::full_path(&with_ext));
    }
    let dirs: Vec<String> = match path {
        Some(p) if !p.is_empty() => p.split(';').map(str::to_string).collect(),
        _ => default_search_path(),
    };
    let name = append_ext(name, ext).unwrap_or_else(|| name.to_string());
    dirs.iter().find_map(|dir| {
        let candidate = format!("{}\\{name}", dir.trim_end_matches(['\\', '/']));
        exists(&candidate).then(|| super::extra::full_path(&candidate))
    })
}

// Wine: dlls/kernelbase/file.c SearchPathA
#[win32_derive::dllexport]
pub fn SearchPathA(
    ctx: &mut Context,
    lpPath: u32,
    lpFileName: u32,
    lpExtension: u32,
    nBufferLength: u32,
    lpBuffer: u32,
    lpFilePart: u32,
) -> u32 {
    let read = |ctx: &Context, p: u32| (p != 0).then(|| ctx.memory.read_str(p).to_string());
    let (path, ext) = (read(ctx, lpPath), read(ctx, lpExtension));
    let Some(name) = read(ctx, lpFileName).filter(|n| !n.trim_start_matches(' ').is_empty()) else {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    };
    put_search_result(
        ctx,
        search_path(path.as_deref(), &name, ext.as_deref()),
        nBufferLength,
        lpBuffer,
        lpFilePart,
        false,
    )
}

// Wine: dlls/kernelbase/file.c SearchPathW
#[win32_derive::dllexport]
pub fn SearchPathW(
    ctx: &mut Context,
    lpPath: u32,
    lpFileName: u32,
    lpExtension: u32,
    nBufferLength: u32,
    lpBuffer: u32,
    lpFilePart: u32,
) -> u32 {
    let read = |ctx: &Context, p: u32| (p != 0).then(|| ctx.memory.read_wstr(p).to_string_lossy());
    let (path, ext) = (read(ctx, lpPath), read(ctx, lpExtension));
    let Some(name) = read(ctx, lpFileName).filter(|n| !n.trim_start_matches(' ').is_empty()) else {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    };
    put_search_result(
        ctx,
        search_path(path.as_deref(), &name, ext.as_deref()),
        nBufferLength,
        lpBuffer,
        lpFilePart,
        true,
    )
}

/// Store SearchPath's result as GetFullPathName does: the length without the terminator, or
/// the size needed with it when the buffer is too small; *lpFilePart at the name.
fn put_search_result(
    ctx: &mut Context,
    found: Option<String>,
    size: u32,
    buf: u32,
    file_part: u32,
    wide: bool,
) -> u32 {
    let Some(full) = found else {
        super::set_last_error(2); // ERROR_FILE_NOT_FOUND
        return 0;
    };
    let units: Vec<u16> = full.encode_utf16().collect();
    let len = units.len() as u32;
    if size <= len {
        return len.saturating_add(1);
    }
    let unit = if wide { 2 } else { 1 };
    for (i, &u) in units.iter().chain(std::iter::once(&0)).enumerate() {
        if wide {
            ctx.memory
                .write::<u16>(buf.wrapping_add(2u32.wrapping_mul(i as u32)), u);
        } else {
            ctx.memory.write::<u8>(buf.wrapping_add(i as u32), u as u8);
        }
    }
    if file_part != 0 {
        let at = full.rsplit_once('\\').map_or(0, |(dir, _)| {
            (dir.encode_utf16().count() as u32).wrapping_add(1)
        });
        let part = buf.wrapping_add(at.wrapping_mul(unit));
        if !crate::guest::write_ptr(ctx, file_part, u64::from(part)) {
            crate::guest::bad_pointer("SearchPath", file_part);
        }
    }
    len
}

/// OpenFile: OFSTRUCT { cBytes u8, fFixedDisk u8, nErrCode u16, Reserved1 u16, Reserved2 u16,
/// szPathName[128] }.
// provenance: wine-informed dlls/kernel32/file.c OpenFile
// Wine: dlls/kernel32/file.c OpenFile
#[win32_derive::dllexport]
pub fn OpenFile(ctx: &mut Context, lpFileName: u32, lpReOpenBuff: u32, uStyle: u32) -> u32 {
    let ofs = lpReOpenBuff;
    if ofs == 0 {
        return HFILE_ERROR;
    }
    let path_at = ofs.wrapping_add(8);
    ctx.memory.write::<u8>(ofs, 136); // sizeof(OFSTRUCT)
    ctx.memory.write::<u16>(ofs.wrapping_add(2), 0);
    let name = if uStyle & OF_REOPEN != 0 {
        ctx.memory.read_str(path_at).to_string()
    } else if lpFileName != 0 {
        ctx.memory.read_str(lpFileName).to_string()
    } else {
        return HFILE_ERROR;
    };
    let fail = |ctx: &mut Context| {
        let err = super::last_error();
        ctx.memory.write::<u16>(ofs.wrapping_add(2), err as u16);
        HFILE_ERROR
    };
    let full = super::extra::full_path(&name);
    if full.len() >= 128 {
        super::set_last_error(13); // ERROR_INVALID_DATA
        return fail(ctx);
    }
    put_path(ctx, path_at, &full);
    if uStyle & OF_PARSE != 0 {
        ctx.memory.write::<u8>(ofs.wrapping_add(1), 1); // fFixedDisk: not DRIVE_REMOVABLE
        return 0;
    }
    let handle = if uStyle & OF_CREATE != 0 {
        let h = create_file_of(ctx, path_at, uStyle);
        if h == INVALID_HANDLE {
            return fail(ctx);
        }
        h
    } else {
        let Some(found) = search_path(None, &name, None) else {
            super::set_last_error(2); // ERROR_FILE_NOT_FOUND
            return fail(ctx);
        };
        if found.len() >= 128 {
            super::set_last_error(13); // ERROR_INVALID_DATA
            return fail(ctx);
        }
        put_path(ctx, path_at, &found);
        if uStyle & OF_DELETE != 0 {
            if !super::DeleteFileA(ctx, Ptr::new(path_at)) {
                return fail(ctx);
            }
            return 1;
        }
        let h = _lopen(ctx, path_at, uStyle);
        if h == INVALID_HANDLE {
            return fail(ctx);
        }
        // Reserved1/2: the file's DOS date and time (its last write, as GetFileTime gives it);
        // an OF_VERIFY reopen whose OFSTRUCT holds others fails with ERROR_FILE_NOT_FOUND.
        let write = super::ftime::get(&super::resolve_path(&found))[2];
        let (date, time) = super::time::dos_date_time(write);
        if uStyle & OF_VERIFY != 0
            && uStyle & OF_REOPEN != 0
            && (ctx.memory.read::<u16>(ofs.wrapping_add(4)) != date
                || ctx.memory.read::<u16>(ofs.wrapping_add(6)) != time)
        {
            super::CloseHandle(ctx, crate::HANDLE::from_raw(h));
            super::set_last_error(2); // ERROR_FILE_NOT_FOUND
            return fail(ctx);
        }
        ctx.memory.write::<u16>(ofs.wrapping_add(4), date);
        ctx.memory.write::<u16>(ofs.wrapping_add(6), time);
        h
    };
    if uStyle & OF_EXIST != 0 {
        super::CloseHandle(ctx, crate::HANDLE::from_raw(handle));
        return 1;
    }
    handle
}

fn put_path(ctx: &mut Context, at: u32, path: &str) {
    for (i, b) in path.bytes().chain(std::iter::once(0)).enumerate() {
        ctx.memory.write::<u8>(at.wrapping_add(i as u32), b);
    }
}

// Wine: dlls/kernelbase/memory.c LocalLock
#[win32_derive::dllexport(nolock)]
pub fn LocalLock(ctx: &mut Context, hMem: u32) -> u32 {
    super::hlocal::local_lock(ctx, hMem)
}

/// LocalUnlock: a fixed block is FALSE with ERROR_NOT_LOCKED (GlobalUnlock's TRUE is
/// kernel32's own), a moveable one's lock count goes down.
// Wine: dlls/kernelbase/memory.c LocalUnlock
#[win32_derive::dllexport(nolock)]
pub fn LocalUnlock(ctx: &mut Context, hMem: u32) -> bool {
    super::hlocal::local_unlock(ctx, hMem)
}

/// Whether a name component is a legal DOS 8.3 name (RtlIsNameLegalDOS8Dot3's rule, as far
/// as names here go): at most 8 characters, optionally a dot and at most 3 more, no spaces and
/// none of the characters 8.3 names forbid.
pub(super) fn is_8dot3(name: &str) -> bool {
    let bad = |c: char| !c.is_ascii() || c.is_ascii_control() || " \"*+,/:;<=>?[\\]|".contains(c);
    let (base, ext) = match name.split_once('.') {
        Some((b, e)) => (b, Some(e)),
        None => (name, None),
    };
    !base.is_empty()
        && base.len() <= 8
        && ext.is_none_or(|e| e.len() <= 3 && !e.contains('.'))
        && !name.chars().any(bad)
}

/// GetLongPathName's walk: each component checked to exist (FindFirstFile), an 8.3-legal one
/// replaced by the name on disk (a short name such as LONGDI~1 by the long one it names); the
/// separators and "." / ".." kept as given. `short` (GetShortPathName) keeps an 8.3-legal
/// component as given and gives any other its short name (shortname.rs). Err is the error code.
// provenance: wine-informed dlls/kernelbase/file.c GetLongPathNameW
fn long_path(name: &str, short: bool) -> Result<String, u32> {
    long_path_inner(name, short, false)
}

fn long_path_inner(name: &str, short: bool, allow_long: bool) -> Result<String, u32> {
    if name.is_empty() {
        return Err(3); // ERROR_PATH_NOT_FOUND
    }
    if let Some(rest) = name.strip_prefix("\\\\?\\")
        && !rest
            .get(..4)
            .is_some_and(|p| p.eq_ignore_ascii_case("UNC\\"))
    {
        let walked = long_path_inner(rest, short, true)?;
        return Ok(format!("\\\\?\\{walked}"));
    }
    if !allow_long && name.len() >= 260 {
        return Err(3); // ERROR_PATH_NOT_FOUND (path.c:1296, 1321-1322)
    }
    if name.starts_with("\\\\") {
        // GetLongPathName: Windows walks \\<this computer>\<X>$\... as the X: path it names
        // (Wine's path.c 1208-1240, todo_wine: the short components come back long). Wine
        // returns every UNC path as given (kernelbase/file.c GetLongPathNameW's FIXME), as we
        // do for other hosts.
        if !short && let Some((share, drive_path)) = local_admin_share(name) {
            let walked = long_path_inner(&drive_path, false, allow_long)?;
            return Ok(format!("{share}{}", walked.get(2..).unwrap_or("")));
        }
        if short {
            // Wine's GetShortPathNameW has no UNC case (it looks the server up as a component
            // and fails), and no test pins Windows' answer: a UNC path is returned as given
            // (issue 2510).
            crate::faked::faked!(
                kind: "differs",
                "kernel32",
                "GetShortPathName: a UNC path (\\\\server\\share\\...) is returned as given, its components not shortened"
            );
        }
        return Ok(name.to_string());
    }
    let b = name.as_bytes();
    let mut out = String::new();
    let mut rest = name;
    if b.first() != Some(&b'/')
        && b.get(1) == Some(&b':')
        && let Some((drive, after)) = name.split_at_checked(2)
    {
        out.push_str(drive);
        rest = after;
    }
    if rest.contains(['*', '?']) {
        return Err(123); // ERROR_INVALID_NAME
    }
    // Each piece is a component and the separator after it (the last may have none; a
    // separator alone is an empty component).
    for piece in rest.split_inclusive(['\\', '/']) {
        let (comp, sep) = match piece.char_indices().last() {
            Some((k, c)) if c == '\\' || c == '/' => {
                piece.split_at_checked(k).unwrap_or((piece, ""))
            }
            _ => (piece, ""),
        };
        if !comp.is_empty() {
            if comp == "." || comp == ".." {
                out.push_str(comp);
            } else {
                let probe = format!("{out}{comp}");
                let entries = super::file::find_entries(&probe);
                let Some(found) = entries.first() else {
                    return Err(2); // ERROR_FILE_NOT_FOUND
                };
                if !short && is_8dot3(comp) {
                    out.push_str(&found.name);
                } else if short && !is_8dot3(comp) {
                    // Wine: GetShortPathNameW takes FindFirstFileW's cAlternateFileName (none:
                    // the name as found).
                    let alt = if found.alt.is_empty() {
                        &found.name
                    } else {
                        &found.alt
                    };
                    out.push_str(alt);
                } else {
                    out.push_str(comp);
                }
            }
        }
        out.push_str(sep);
    }
    Ok(out)
}

/// `\\<host>\<X>$\<rest>` with <host> this computer's name (GetComputerName, any case):
/// the share prefix `\\<host>\<X>$` as given and the drive path `X:\<rest>` it stands for.
/// Other hosts, other shares and the bare share root are None.
fn local_admin_share(name: &str) -> Option<(&str, String)> {
    let after = name.strip_prefix("\\\\")?;
    let (host, rest) = after.split_once('\\')?;
    if !host.eq_ignore_ascii_case(super::COMPUTER_NAME) {
        return None;
    }
    let b = rest.as_bytes();
    let letter = *b.first()?;
    if !letter.is_ascii_alphabetic() || b.get(1) != Some(&b'$') || b.get(2) != Some(&b'\\') {
        return None;
    }
    let tail = rest.get(2..)?;
    let share = name.get(..name.len().checked_sub(tail.len())?)?;
    Some((share, format!("{}:{tail}", letter as char)))
}

fn put_path_result(
    ctx: &mut Context,
    r: Result<String, u32>,
    buf: u32,
    size: u32,
    wide: bool,
) -> u32 {
    let path = match r {
        Ok(p) => p,
        Err(e) => {
            super::set_last_error(e);
            return 0;
        }
    };
    let units: Vec<u16> = path.encode_utf16().collect();
    let len = units.len() as u32;
    if buf == 0 || len.wrapping_add(1) > size {
        return len.wrapping_add(1);
    }
    for (i, &u) in units.iter().chain(std::iter::once(&0)).enumerate() {
        if wide {
            ctx.memory
                .write::<u16>(buf.wrapping_add(2u32.wrapping_mul(i as u32)), u);
        } else {
            ctx.memory.write::<u8>(buf.wrapping_add(i as u32), u as u8);
        }
    }
    len
}

// provenance: wine-informed dlls/kernelbase/file.c GetLongPathNameA
#[win32_derive::dllexport]
pub fn GetLongPathNameA(
    ctx: &mut Context,
    lpszShortPath: u32,
    lpszLongPath: u32,
    cchBuffer: u32,
) -> u32 {
    if lpszShortPath == 0 {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    let name = ctx.memory.read_str(lpszShortPath).to_string();
    // Wine: the A form works in a MAX_PATH buffer: a longer result is ERROR_FILENAME_EXCED_RANGE.
    let r = long_path(&name, false).and_then(|p| {
        if p.encode_utf16().count() >= 260 {
            Err(206)
        } else {
            Ok(p)
        }
    });
    put_path_result(ctx, r, lpszLongPath, cchBuffer, false)
}

// Wine: dlls/kernelbase/file.c GetLongPathNameW
#[win32_derive::dllexport]
pub fn GetLongPathNameW(
    ctx: &mut Context,
    lpszShortPath: u32,
    lpszLongPath: u32,
    cchBuffer: u32,
) -> u32 {
    if lpszShortPath == 0 {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    let name = ctx.memory.read_wstr(lpszShortPath).to_string_lossy();
    put_path_result(ctx, long_path(&name, false), lpszLongPath, cchBuffer, true)
}

/// GetShortPathName: the path checked as GetLongPathName checks it; an 8.3-legal component kept
/// as given, any other replaced by its short name (shortname.rs: NTFS's LONGDI~1 form; Wine's
/// names are hashed).
// provenance: wine-informed dlls/kernelbase/file.c GetShortPathNameW
// Wine: dlls/kernelbase/file.c GetShortPathNameA, GetShortPathNameW
#[win32_derive::dllexport]
pub fn GetShortPathNameA(
    ctx: &mut Context,
    lpszLongPath: u32,
    lpszShortPath: u32,
    cchBuffer: u32,
) -> u32 {
    if lpszLongPath == 0 {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    let name = ctx.memory.read_str(lpszLongPath).to_string();
    put_path_result(ctx, long_path(&name, true), lpszShortPath, cchBuffer, false)
}

// Wine: dlls/kernelbase/file.c GetShortPathNameW
#[win32_derive::dllexport]
pub fn GetShortPathNameW(
    ctx: &mut Context,
    lpszLongPath: u32,
    lpszShortPath: u32,
    cchBuffer: u32,
) -> u32 {
    if lpszLongPath == 0 {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    let name = ctx.memory.read_wstr(lpszLongPath).to_string_lossy();
    put_path_result(ctx, long_path(&name, true), lpszShortPath, cchBuffer, true)
}
