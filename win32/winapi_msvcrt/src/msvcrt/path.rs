//! Paths and directories: _splitpath/_makepath, _fullpath, _access, _searchenv, _unlink,
//! _tempnam, _rmdir, _chdir.
//! Files are kernel32's (paths resolve as CreateFile's do); OS errors become errno and _doserrno
//! as msvcrt maps them.

use runtime::Context;

use super::string::at;
use super::{EINVAL, ERANGE, Tls, set_errno, tls};
use crate::kernel32;

/// msvcrt_set_errno: _doserrno gets the Win32 error, errno its C equivalent.
// Wine: dlls/msvcrt/errno.c msvcrt_set_errno (the same table; anything else is EINVAL).
pub(super) fn set_oserr(ctx: &mut Context, err: u32) {
    let at = tls(ctx).wrapping_add(Tls::DOSERRNO);
    ctx.memory.write::<u32>(at, err);
    let e = match err {
        5 | 65 | 82 | 132 | 167 | 83 | 16 | 108 | 158 | 12 | 32 | 33 => 13, // EACCES
        2 | 18 | 161 | 53 | 15 | 67 | 206 | 3 => 2,                         // ENOENT
        1117 => 5,                                                          // EIO
        11 => 8,                                                            // ENOEXEC
        6 => 9,                                                             // EBADF
        14 | 9 | 1816 | 7 => 12,                                            // ENOMEM
        170 => 16,                                                          // EBUSY
        183 | 80 => 17,                                                     // EEXIST
        1200 => 19,                                                         // ENODEV
        4 => 24,                                                            // EMFILE
        112 => 28,                                                          // ENOSPC
        109 => 32,                                                          // EPIPE
        1131 => 36,                                                         // EDEADLK
        145 => 41,                                                          // ENOTEMPTY
        10 => 7,                                                            // E2BIG
        128 | 129 => 10,                                                    // ECHILD
        89 | 164 | 215 => 11,                                               // EAGAIN
        _ => EINVAL,
    };
    set_errno(ctx, e);
}

/// set_oserr for a host I/O error, through kernel32's Win32 error for it.
fn set_ioerr(ctx: &mut Context, e: &std::io::Error) {
    set_oserr(ctx, kernel32::io_error_code(e));
}

/// The text of a narrow or wide string at `s`, as bytes (wide characters above 0xff become '?').
fn text(ctx: &Context, s: u32, wide: bool) -> Vec<u16> {
    if wide {
        ctx.memory.read_wstr(s).into_vec()
    } else {
        ctx.memory.read_cstr(s).iter().map(|&c| c as u16).collect()
    }
}

/// Store `s` and a NUL as narrow or wide characters.
fn put(ctx: &mut Context, dst: u32, s: &[u16], wide: bool) {
    for (i, &c) in s.iter().chain(std::iter::once(&0)).enumerate() {
        if wide {
            ctx.memory.write::<u16>(at(dst, i.wrapping_mul(2)), c);
        } else {
            ctx.memory.write::<u8>(at(dst, i), c as u8);
        }
    }
}

/// _MAX_DRIVE, _MAX_DIR, _MAX_FNAME, _MAX_EXT.
const MAX_DRIVE: usize = 3;
const MAX_DIR: usize = 256;
const MAX_FNAME: usize = 256;
const MAX_EXT: usize = 256;

/// _splitpath/_wsplitpath: the drive ("X:"), the directory up to its last slash, the name up to
/// its last dot, and the extension from it. A part that doesn't fit its _MAX_ size empties
/// every part (ERANGE).
// Wine: dlls/msvcrt/dir.c _splitpath (_splitpath_s with the _MAX_ sizes; a NULL part has size 0
// and isn't checked) and _wsplitpath_s. The narrow one skips a lead byte's trail when looking for
// slashes, which the C locale (no lead bytes) never has.
fn splitpath(ctx: &mut Context, wide: bool, path: u32, drv: u32, dir: u32, fname: u32, ext: u32) {
    if path == 0 {
        set_errno(ctx, EINVAL);
        return;
    }
    let p = text(ctx, path, wide);
    let (drive, rest): (&[u16], &[u16]) = match p.get(1) {
        Some(&c) if c == b':' as u16 => p.split_at(2),
        _ => (&[], &p[..]),
    };
    let slash = if wide {
        rest.iter()
            .rposition(|&c| c == b'/' as u16 || c == b'\\' as u16)
            .map_or(0, |i| i.wrapping_add(1))
    } else {
        // Skip trail bytes of MBCS lead characters so a 0x5c trail byte isn't a '\\' separator
        // (msvcrt tests dir.c test_splitpath 383-389).
        let mut last = 0usize;
        let mut i = 0usize;
        while let Some(&c) = rest.get(i) {
            if super::mbcp::is_lead_byte(c as u8) && i.saturating_add(1) < rest.len() {
                i = i.saturating_add(2);
                continue;
            }
            if c == b'/' as u16 || c == b'\\' as u16 {
                last = i.saturating_add(1);
            }
            i = i.saturating_add(1);
        }
        last
    };
    let (d, name) = rest.split_at_checked(slash).unwrap_or((&[], rest));
    let dot = if wide {
        name.iter()
            .rposition(|&c| c == b'.' as u16)
            .unwrap_or(name.len())
    } else {
        let mut last = name.len();
        let mut i = 0usize;
        while let Some(&c) = name.get(i) {
            if super::mbcp::is_lead_byte(c as u8) && i.saturating_add(1) < name.len() {
                i = i.saturating_add(2);
                continue;
            }
            if c == b'.' as u16 {
                last = i;
            }
            i = i.saturating_add(1);
        }
        last
    };
    let (f, e) = name.split_at_checked(dot).unwrap_or((name, &[]));
    // (Only the parts asked for are checked against their sizes.)
    let fits = [
        (drv, drive.len(), MAX_DRIVE),
        (dir, d.len(), MAX_DIR),
        (fname, f.len(), MAX_FNAME),
        (ext, e.len(), MAX_EXT),
    ]
    .iter()
    .all(|&(dst, len, max)| dst == 0 || len < max);
    for (dst, part) in [(drv, drive), (dir, d), (fname, f), (ext, e)] {
        if dst != 0 {
            put(ctx, dst, if fits { part } else { &[] }, wide);
        }
    }
    if !fits {
        set_errno(ctx, ERANGE);
    }
}

// Wine: dlls/msvcrt/dir.c _splitpath
#[win32_derive::dllexport(cdecl)]
pub fn _splitpath(ctx: &mut Context, path: u32, drv: u32, dir: u32, fname: u32, ext: u32) {
    splitpath(ctx, false, path, drv, dir, fname, ext)
}

// Wine: dlls/msvcrt/dir.c _wsplitpath
#[win32_derive::dllexport(cdecl)]
pub fn _wsplitpath(ctx: &mut Context, path: u32, drv: u32, dir: u32, fname: u32, ext: u32) {
    splitpath(ctx, true, path, drv, dir, fname, ext)
}

/// _makepath/_wmakepath: drive letter and ':', the directory with a '\\' added unless it ends in
/// a slash, the name, then the extension with a '.' added unless it has one. Unchecked length,
/// as msvcrt's.
// Wine: dlls/msvcrt/dir.c _makepath and _wmakepath.
fn makepath(ctx: &mut Context, wide: bool, path: u32, drive: u32, dir: u32, fname: u32, ext: u32) {
    if path == 0 {
        return;
    }
    let part = |ctx: &Context, s: u32| {
        if s == 0 {
            Vec::new()
        } else {
            text(ctx, s, wide)
        }
    };
    let mut out: Vec<u16> = Vec::new();
    if let Some(&d) = part(ctx, drive).first() {
        out.push(d);
        out.push(b':' as u16);
    }
    let d = part(ctx, dir);
    if let Some(&last) = d.last() {
        out.extend_from_slice(&d);
        if last != b'/' as u16 && last != b'\\' as u16 {
            out.push(b'\\' as u16);
        }
    }
    out.extend(part(ctx, fname));
    let e = part(ctx, ext);
    if let Some(&first) = e.first() {
        if first != b'.' as u16 {
            out.push(b'.' as u16);
        }
        out.extend_from_slice(&e);
    }
    put(ctx, path, &out, wide);
}

// Wine: dlls/msvcrt/dir.c _makepath
#[win32_derive::dllexport(cdecl)]
pub fn _makepath(ctx: &mut Context, path: u32, drive: u32, dir: u32, fname: u32, ext: u32) {
    makepath(ctx, false, path, drive, dir, fname, ext)
}

// Wine: dlls/msvcrt/dir.c _wmakepath
#[win32_derive::dllexport(cdecl)]
pub fn _wmakepath(ctx: &mut Context, path: u32, drive: u32, dir: u32, fname: u32, ext: u32) {
    makepath(ctx, true, path, drive, dir, fname, ext)
}

/// MAX_PATH: the size _fullpath allocates for a NULL buffer.
const MAX_PATH: u32 = 260;

/// _fullpath/_wfullpath: GetFullPathName into `buf` (`size` characters), or a malloc'ed
/// buffer when `buf` is NULL; an empty or NULL path is the current directory.
// Wine: dlls/msvcrt/dir.c _wfullpath: an empty path is _wgetcwd(buf, size) (ERANGE when the
// directory and its NUL don't fit); NULL buf mallocs MAX_PATH; size < 4 is ERANGE; a result
// GetFullPathNameW can't fit is NULL with errno untouched. _fullpath instead resolves into a
// MAX_PATH wide buffer, then: NULL buf is a strdup of the result, and a result whose length with
// its NUL is over `size` is NULL with ERANGE.
fn fullpath(ctx: &mut Context, wide: bool, buf: u32, rel: u32, size: u32) -> u32 {
    let rel_text = if rel == 0 {
        Vec::new()
    } else {
        text(ctx, rel, wide)
    };
    let full: Vec<u16> = if rel_text.is_empty() {
        kernel32::current_dir_win().bytes().map(u16::from).collect()
    } else {
        kernel32::full_path(&String::from_utf16_lossy(&rel_text))
            .encode_utf16()
            .collect()
    };
    let needed = u32::try_from(full.len())
        .unwrap_or(u32::MAX)
        .saturating_add(1);
    if !wide {
        // _fullpath resolves into abs_pathW[MAX_PATH] first: a longer result is NULL there
        // (GetFullPathNameW doesn't fit, errno untouched), whatever the caller's buffer.
        if !rel_text.is_empty() && needed > MAX_PATH {
            return 0;
        }
        if buf == 0 {
            let p = super::heap::alloc(ctx, needed);
            if p != 0 {
                put(ctx, p, &full, false);
            }
            return p;
        }
        if needed > size {
            set_errno(ctx, ERANGE);
            return 0;
        }
        put(ctx, buf, &full, false);
        return buf;
    }
    if rel_text.is_empty() {
        // _wgetcwd(buf, size): NULL buf is a copy of the directory's own length.
        let (dst, room) = if buf == 0 {
            (super::heap::alloc(ctx, needed.saturating_mul(2)), needed)
        } else {
            (buf, size)
        };
        if dst == 0 {
            return 0;
        }
        if needed > room {
            set_errno(ctx, ERANGE);
            return 0;
        }
        put(ctx, dst, &full, true);
        return dst;
    }
    let (dst, size) = if buf == 0 {
        let p = super::heap::alloc(ctx, MAX_PATH.wrapping_mul(2));
        if p == 0 {
            return 0;
        }
        (p, MAX_PATH)
    } else {
        (buf, size)
    };
    if size < 4 || needed > size {
        if buf == 0 {
            super::heap::release(ctx, dst);
        }
        if size < 4 {
            set_errno(ctx, ERANGE);
        }
        return 0;
    }
    put(ctx, dst, &full, true);
    dst
}

// Wine: dlls/msvcrt/dir.c _fullpath
#[win32_derive::dllexport(cdecl)]
pub fn _fullpath(ctx: &mut Context, buf: u32, rel: u32, #[size_t] size: u32) -> u32 {
    fullpath(ctx, false, buf, rel, size)
}

// Wine: dlls/msvcrt/dir.c _wfullpath
#[win32_derive::dllexport(cdecl)]
pub fn _wfullpath(ctx: &mut Context, buf: u32, rel: u32, #[size_t] size: u32) -> u32 {
    fullpath(ctx, true, buf, rel, size)
}

fn path_of(ctx: &Context, s: u32, wide: bool) -> String {
    String::from_utf16_lossy(&text(ctx, s, wide))
}

/// _access/_waccess: 0 if the file or directory exists (mode 0, 2 write, 4 read, 6 both), -1
/// with errno ENOENT if not. Files carry no read-only attribute here (kernel32's
/// GetFileAttributes has none), so W_OK always passes, as it does for any writable file.
// Wine: dlls/msvcrt/file.c _waccess: GetFileAttributesW; INVALID_FILE_ATTRIBUTES is
// msvcrt_set_errno(GetLastError()); a read-only file refuses W_OK (EACCES).
fn access(ctx: &mut Context, wide: bool, path: u32, _mode: i32) -> i32 {
    if path == 0 {
        set_oserr(ctx, 2);
        return -1;
    }
    let p = kernel32::resolve_path(&path_of(ctx, path, wide));
    if host::fs::exists(&p) {
        return 0;
    }
    // GetFileAttributes' error: the file's (ERROR_FILE_NOT_FOUND) when its directory exists, else
    // the path's (ERROR_PATH_NOT_FOUND).
    let dir_exists = p.parent().is_none_or(host::fs::is_dir);
    set_oserr(ctx, if dir_exists { 2 } else { 3 });
    -1
}

// Wine: dlls/msvcrt/file.c _access
#[win32_derive::dllexport(cdecl)]
pub fn _access(ctx: &mut Context, path: u32, mode: i32) -> i32 {
    access(ctx, false, path, mode)
}

// Wine: dlls/msvcrt/file.c _waccess
#[win32_derive::dllexport(cdecl)]
pub fn _waccess(ctx: &mut Context, path: u32, mode: i32) -> i32 {
    access(ctx, true, path, mode)
}

/// Whether a file or directory of this (guest) path exists, without touching errno.
fn exists(path: &[u16]) -> bool {
    !path.is_empty() && host::fs::exists(&kernel32::resolve_path(&String::from_utf16_lossy(path)))
}

/// _searchenv/_wsearchenv: the full path of `file` in the current directory, else the first
/// directory of the `env` variable's ';'-separated list that holds it (that entry joined with
/// a backslash and the name, so a relative entry gives a relative result), else "" with
/// ENOENT. `buf` is MAX_PATH characters. Microsoft's 6.00 and 7.10 (msvcrt_dir_exports probe):
/// empty entries are skipped, double quotes in an entry are dropped, an entry already ending in
/// a slash or backslash gets none, a directory counts as found, and the current directory's
/// failed _access leaves its errno (ENOENT) set even when a listed directory has the file.
// Wine: dlls/msvcrt/dir.c _searchenv (_searchenv_s with MAX_PATH): the same search, with an
// entry or result of MAX_PATH or more skipped; NULL file or buf is EINVAL. Wine restores errno
// after each _access, so a file found through the list leaves errno 0: Microsoft wins.
fn searchenv(ctx: &mut Context, wide: bool, file: u32, env: u32, buf: u32) {
    const ENOENT: i32 = 2;
    if file == 0 || buf == 0 {
        set_errno(ctx, EINVAL);
        return;
    }
    let name = text(ctx, file, wide);
    put(ctx, buf, &[], wide);
    if !name.is_empty() && access(ctx, wide, file, 0) == 0 {
        fullpath(ctx, wide, buf, file, MAX_PATH);
        return;
    }
    if name.is_empty() {
        // GetFileAttributes("") fails: _access's ENOENT.
        set_oserr(ctx, 3);
    }
    let value = if wide {
        super::_wgetenv(ctx, env)
    } else {
        super::getenv(ctx, env)
    };
    if value == 0 {
        set_errno(ctx, ENOENT);
        return;
    }
    let list = text(ctx, value, wide);
    let max = MAX_PATH as usize;
    // Split on ';' outside double quotes, stripping '"' characters (dir.c:578).
    let mut entries: Vec<Vec<u16>> = Vec::new();
    let mut cur: Vec<u16> = Vec::new();
    let mut in_quotes = false;
    for &c in &list {
        if c == u16::from(b'"') {
            in_quotes = !in_quotes;
        } else if c == u16::from(b';') && !in_quotes {
            entries.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    entries.push(cur);
    for mut path in entries {
        if path.is_empty() || path.len() >= max {
            continue;
        }
        if !matches!(path.last(), Some(&c) if c == u16::from(b'/') || c == u16::from(b'\\')) {
            path.push(u16::from(b'\\'));
        }
        if path.len().saturating_add(name.len()) >= max {
            continue;
        }
        path.extend_from_slice(&name);
        if exists(&path) {
            put(ctx, buf, &path, wide);
            return;
        }
    }
    set_errno(ctx, ENOENT);
}

// Wine: dlls/msvcrt/dir.c _searchenv
#[win32_derive::dllexport(cdecl)]
pub fn _searchenv(ctx: &mut Context, file: u32, env: u32, buf: u32) {
    searchenv(ctx, false, file, env, buf);
}

// Wine: dlls/msvcrt/dir.c _wsearchenv
#[win32_derive::dllexport(cdecl)]
pub fn _wsearchenv(ctx: &mut Context, file: u32, env: u32, buf: u32) {
    searchenv(ctx, true, file, env, buf);
}

/// _tempnam: a unique file name in a malloc'd block, NULL when none can be made. The directory,
/// as Microsoft documents it: TMP when that names a directory; else `dir` when that does; else,
/// when `dir` is NULL, the current directory; and NULL when neither TMP nor `dir` exists.
/// Windows always defines TMP (the user's temp directory); winapi's environment doesn't, so an
/// unset TMP stands for GetTempPath's directory, which it names on Windows.
// Wine: dlls/msvcrt/file.c _tempnam and _wtempnam: TMP when set (whether or not it exists), else
// `dir`, with no current-directory fallback; GetTempFileName(dir, prefix, 0) makes the file,
// DeleteFile removes it again. The name is GetTempFileName's, as Wine's: Microsoft's CRT
// keeps the whole prefix where GetTempFileName takes 3 characters (logged when that cuts it).
// Microsoft's d3dx9_27 imports it.
#[win32_derive::dllexport(cdecl)]
pub fn _tempnam(ctx: &mut Context, dir: u32, prefix: u32) -> u32 {
    let tmp = super::environ::getenv_bytes(ctx, b"TMP");
    let tmp = if tmp == 0 {
        kernel32::temp_dir().to_string()
    } else {
        ctx.memory.read_str(tmp).to_string()
    };
    let fallback = if dir == 0 {
        kernel32::current_dir_win()
    } else {
        ctx.memory.read_str(dir).to_string()
    };
    let prefix = if prefix == 0 {
        String::new()
    } else {
        ctx.memory.read_str(prefix).to_string()
    };
    if prefix.chars().count() > 3 {
        crate::faked::faked!(
            kind: "differs",
            "msvcrt",
            "_tempnam: GetTempFileName's name (3 prefix characters, <hex>.tmp); Microsoft's CRT keeps the whole prefix"
        );
    }
    for d in [tmp, fallback] {
        let (name, n) = kernel32::temp_file_name(&d, &prefix, 0);
        if n == 0 {
            // A directory that doesn't exist (ERROR_DIRECTORY) or a name too long for one
            // (ERROR_BUFFER_OVERFLOW) moves on to the next.
            if matches!(kernel32::last_error(), 267 | 111) {
                continue;
            }
            return 0;
        }
        // The file GetTempFileName just made (it fails rather than name one it didn't).
        let host_path = kernel32::resolve_path(&name);
        if let Err(e) = host::fs::remove_file(&host_path) {
            log::warn!("_tempnam: removing {}: {e}", host_path.display());
        }
        let mut bytes = name.into_bytes();
        bytes.push(0);
        let p = super::heap::alloc(ctx, bytes.len() as u32);
        let written = p != 0 && crate::guest::write_bytes(&mut ctx.memory, p, &bytes);
        if !written {
            if p != 0 {
                super::heap::release(ctx, p);
            }
            return 0;
        }
        return p;
    }
    0
}

/// Deletes a file.
// Wine: dlls/msvcrt/file.c _wunlink: DeleteFileW, else msvcrt_set_errno(GetLastError()) (a
// directory is ERROR_ACCESS_DENIED: EACCES).
#[win32_derive::dllexport(cdecl)]
pub fn _unlink(ctx: &mut Context, path: u32) -> i32 {
    unlink(ctx, false, path)
}

/// _unlink/_wunlink: through kernel32's DeleteFile (`delete_file`), a directory EACCES.
fn unlink(ctx: &mut Context, wide: bool, path: u32) -> i32 {
    if path == 0 {
        set_oserr(ctx, 2);
        return -1;
    }
    let name = path_of(ctx, path, wide);
    let r = if host::fs::is_dir(&kernel32::resolve_path(&name)) {
        Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
    } else {
        kernel32::delete_file(&name).map(|_| ())
    };
    match r {
        Ok(()) => 0,
        Err(e) => {
            set_ioerr(ctx, &e);
            -1
        }
    }
}

// Wine: dlls/msvcrt/file.c _wunlink
#[win32_derive::dllexport(cdecl)]
pub fn _wunlink(ctx: &mut Context, path: u32) -> i32 {
    unlink(ctx, true, path)
}

/// Removes an empty directory.
// Wine: dlls/msvcrt/dir.c _rmdir/_wrmdir: RemoveDirectoryW, else msvcrt_set_errno(GetLastError()).
#[win32_derive::dllexport(cdecl)]
pub fn _rmdir(ctx: &mut Context, path: u32) -> i32 {
    if path == 0 {
        set_oserr(ctx, 2);
        return -1;
    }
    // Through kernel32's RemoveDirectory (THESEUS_OVERLAY's directories are whited out).
    match kernel32::remove_dir_guest(&path_of(ctx, path, false)) {
        Ok(_) => 0,
        Err(e) => {
            set_ioerr(ctx, &e);
            -1
        }
    }
}

/// The available drives as a bitmask, bit 0 for A: (Microsoft's documentation of _getdrives).
/// Microsoft's msvcr80.dll imports it from msvcrt.dll (Crysis's CRT).
// Wine: dlls/msvcrt/msvcrt.spec `@ cdecl _getdrives() kernel32.GetLogicalDrives` (a forward).
#[win32_derive::dllexport(cdecl)]
pub fn _getdrives(ctx: &mut Context) -> u32 {
    kernel32::GetLogicalDrives(ctx)
}

/// Changes the current directory.
// Wine: dlls/msvcrt/dir.c _chdir/_wchdir: SetCurrentDirectoryW; on failure
// msvcrt_set_errno(GetLastError()), and ERROR_INVALID_NAME becomes ENOENT.
#[win32_derive::dllexport(cdecl)]
pub fn _chdir(ctx: &mut Context, path: u32) -> i32 {
    if path == 0 {
        set_oserr(ctx, 0); // Wine: msvcrt_set_errno(newdir ? GetLastError() : 0): EINVAL
        return -1;
    }
    let name = path_of(ctx, path, false);
    let p = kernel32::resolve_real(&name);
    if !host::fs::is_dir(&p) {
        set_oserr(ctx, 2);
        return -1;
    }
    // Through kernel32 (its CURRENT_DIR), so GetCurrentDirectory, _getcwd and relative paths
    // see the change (Wine: msvcrt _chdir calls SetCurrentDirectoryW).
    match kernel32::set_current_dir(&name) {
        Ok(()) => 0,
        Err(e) => {
            set_ioerr(ctx, &e);
            -1
        }
    }
}
