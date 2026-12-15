//! kernel32 functions the Visual C++ 5 runtime (translated MSVCRT.dll) and Unreal's Core call
//! while starting up: critical sections, interlocked operations, locale queries, path and
//! drive queries, and system information. (Critical sections and interlocked operations are in
//! sync.rs.)
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

use super::file::current_dir_win;
use super::set_last_error;
use crate::Ptr;

fn write_u16s(ctx: &mut Context, addr: u32, units: &[u16]) {
    for (i, u) in units.iter().enumerate() {
        ctx.memory.write::<u16>(addr + 2 * i as u32, *u);
    }
}

/// Copy a string with terminator into a buffer of `size` units (bytes for A), returning the
/// length without terminator, or 0 if it doesn't fit (GetLocaleInfo/GetComputerName style
/// callers size with a first call of size 0, which returns the needed size with terminator).
fn put_str(ctx: &mut Context, buf: u32, size: u32, s: &str, wide: bool) -> u32 {
    let units: Vec<u16> = s.encode_utf16().collect();
    let need = units.len() as u32 + 1;
    if size == 0 {
        return need;
    }
    if size < need {
        set_last_error(122); // ERROR_INSUFFICIENT_BUFFER
        return 0;
    }
    if wide {
        write_u16s(ctx, buf, &units);
        ctx.memory.write::<u16>(buf + 2 * units.len() as u32, 0);
    } else {
        for (i, u) in units.iter().enumerate() {
            ctx.memory.write::<u8>(buf + i as u32, *u as u8);
        }
        ctx.memory.write::<u8>(buf + units.len() as u32, 0);
    }
    need
}

// Wine: dlls/kernelbase/process.c GetCurrentProcessId (the TEB's ClientId.UniqueProcess)
#[win32_derive::dllexport]
pub fn GetCurrentProcessId(_ctx: &mut Context) -> u32 {
    current_process_id()
}

/// This process's id: 0x100, or for a child process the id its parent's CreateProcess reported
/// (THESEUS_PROCESS_ID, child.rs).
pub(crate) fn current_process_id() -> u32 {
    static ID: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *ID.get_or_init(|| {
        let id = host::env_var(super::PROCESS_ID_VAR)
            .and_then(|v| v.parse().ok())
            .unwrap_or(0x100);
        super::child::init_ids(id);
        id
    })
}

// ---- pointer checks

fn bad_ptr(ctx: &Context, p: u32, n: u32) -> bool {
    p == 0 || (p as usize).saturating_add(n as usize) > ctx.memory.bytes.len()
}

#[win32_derive::dllexport]
pub fn IsBadReadPtr(ctx: &mut Context, lp: u32, ucb: u32) -> bool {
    ucb != 0 && bad_ptr(ctx, lp, ucb)
}

#[win32_derive::dllexport]
pub fn IsBadWritePtr(ctx: &mut Context, lp: u32, ucb: u32) -> bool {
    ucb != 0 && bad_ptr(ctx, lp, ucb)
}

#[win32_derive::dllexport]
pub fn IsBadCodePtr(ctx: &mut Context, lpfn: u32) -> bool {
    bad_ptr(ctx, lpfn, 1)
}

/// IsBadStringPtrA/W: NULL is bad; otherwise the string is read up to its terminator or `max`
/// characters, and a character outside guest memory makes it bad.
// Wine: dlls/kernel32/virtual.c IsBadStringPtrA, dlls/kernelbase/memory.c IsBadStringPtrW
fn bad_string(ctx: &Context, p: u32, max: u32, unit: u32) -> bool {
    if p == 0 {
        return true;
    }
    let len = ctx.memory.bytes.len();
    for i in 0..max as usize {
        let at = (p as usize).saturating_add(i.saturating_mul(unit as usize));
        if at.saturating_add(unit as usize) > len {
            return true;
        }
        let c = if unit == 2 {
            ctx.memory.read::<u16>(at as u32) as u32
        } else {
            ctx.memory.read::<u8>(at as u32) as u32
        };
        if c == 0 {
            break;
        }
    }
    false
}

// Wine: dlls/kernel32/virtual.c IsBadStringPtrA
#[win32_derive::dllexport]
pub fn IsBadStringPtrA(ctx: &mut Context, lpsz: u32, ucchMax: u32) -> bool {
    bad_string(ctx, lpsz, ucchMax, 1)
}

// Wine: dlls/kernelbase/memory.c IsBadStringPtrW
#[win32_derive::dllexport]
pub fn IsBadStringPtrW(ctx: &mut Context, lpsz: u32, ucchMax: u32) -> bool {
    bad_string(ctx, lpsz, ucchMax, 2)
}

// ---- console

#[win32_derive::dllexport]
pub fn SetConsoleCtrlHandler(_ctx: &mut Context, _HandlerRoutine: u32, _Add: bool) -> bool {
    true
}

/// GetConsoleMode/SetConsoleMode: there is no console, so no handle is one (Wine 12, no console:
/// ERROR_INVALID_HANDLE, *mode untouched; tools/wineprobe/kernel32_push_missing.c).
// provenance: wine-informed dlls/kernelbase/console.c GetConsoleMode
// Wine: dlls/kernelbase/console.c GetConsoleMode
#[win32_derive::dllexport]
pub fn GetConsoleMode(_ctx: &mut Context, _hConsoleHandle: u32, _lpMode: u32) -> bool {
    super::set_last_error(6); // ERROR_INVALID_HANDLE
    false
}

// Wine: dlls/kernelbase/console.c SetConsoleMode
#[win32_derive::dllexport]
pub fn SetConsoleMode(_ctx: &mut Context, _hConsoleHandle: u32, _dwMode: u32) -> bool {
    super::set_last_error(6); // ERROR_INVALID_HANDLE
    false
}

// ---- locale: US English (the default locale, locale.rs), code page 1252

const LCID_EN_US: u32 = super::locale::LCID_DEFAULT;

#[win32_derive::dllexport]
pub fn IsValidCodePage(_ctx: &mut Context, CodePage: u32) -> bool {
    matches!(CodePage, 437 | 850 | 1252 | 65001)
}

#[win32_derive::dllexport]
pub fn GetUserDefaultLCID(_ctx: &mut Context) -> u32 {
    LCID_EN_US
}

#[win32_derive::dllexport]
pub fn GetSystemDefaultLangID(_ctx: &mut Context) -> u16 {
    LCID_EN_US as u16
}

#[win32_derive::dllexport]
pub fn GetUserDefaultLangID(_ctx: &mut Context) -> u16 {
    LCID_EN_US as u16
}

// ---- heap extras

#[win32_derive::dllexport]
pub fn HeapValidate(_ctx: &mut Context, _hHeap: u32, _dwFlags: u32, _lpMem: u32) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn HeapCompact(_ctx: &mut Context, _hHeap: u32, _dwFlags: u32) -> u32 {
    // Wine: dlls/kernelbase/memory.c HeapCompact (RtlCompactHeap): 0, the last error left
    // alone (recorded under Wine: tools/wineprobe/kernel32_k32cov.c).
    0
}

#[win32_derive::dllexport]
pub fn HeapWalk(_ctx: &mut Context, _hHeap: u32, _lpEntry: u32) -> bool {
    set_last_error(259); // ERROR_NO_MORE_ITEMS
    false
}

// ---- paths and drives

/// Absolute, normalized Windows path for `name` (relative to the current directory), as
/// GetFullPathName gives it: the guest path model's text (kernel32/cwd.rs), so it names the file
/// resolve_path opens. "\\?\" and "\\.\" device names and UNC names keep their prefix ("\\?\",
/// "\\.\", "\\server\share"), ".." stopping there (Wine: dlls/ntdll/path.c get_full_path_helper,
/// RtlPathTypeLocalDevice / RtlPathTypeUncAbsolute, and collapse_path).
pub(crate) fn full_path(name: &str) -> String {
    let s = name.replace('/', "\\");
    if let Some(rest) = s.strip_prefix("\\\\") {
        // The prefix kept: "\\?\" / "\\.\" (4 characters), or "\\server\share".
        let (prefix, tail) = if rest.starts_with("?\\") || rest.starts_with(".\\") {
            s.split_at_checked(4).unwrap_or((&s, ""))
        } else {
            let mut seps = rest.match_indices('\\').map(|(i, _)| i.saturating_add(2));
            let end = seps.nth(1).unwrap_or(s.len());
            s.split_at_checked(end).unwrap_or((&s, ""))
        };
        let mut parts: Vec<&str> = Vec::new();
        for p in tail.split('\\') {
            match p {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                p => parts.push(p),
            }
        }
        let mut out = prefix.trim_end_matches('\\').to_string();
        // "\\?\" keeps its separator; "\\server\share" gets one only before more.
        if prefix.len() == 4 || !parts.is_empty() {
            out.push('\\');
        }
        out.push_str(&parts.join("\\"));
        if s.ends_with('\\') && !parts.is_empty() {
            out.push('\\');
        }
        return out;
    }
    super::cwd::guest_path(&s).text()
}

fn get_full_path_name(
    ctx: &mut Context,
    name: &str,
    size: u32,
    buf: u32,
    file_part: u32,
    wide: bool,
) -> u32 {
    // Wine: dlls/ntdll/path.c RtlGetFullPathName_UEx: a NULL or empty name is 0, with nothing
    // stored and the last error unchanged (kernel32 tests path.c 1996-2031, 2059-2102).
    if name.is_empty() {
        return 0;
    }
    let full = full_path(name);
    log::debug!("GetFullPathName({name:?}) = {full:?}");
    let len = full.encode_utf16().count() as u32;
    if size < len + 1 {
        return len + 1;
    }
    put_str(ctx, buf, size, &full, wide);
    if file_part != 0 {
        let unit = if wide { 2 } else { 1 };
        let ptr = match full.rfind('\\') {
            Some(i) if i + 1 < full.len() => {
                buf + (full[..i + 1].encode_utf16().count() as u32) * unit
            }
            _ => 0,
        };
        ctx.memory.write::<u32>(file_part, ptr);
    }
    len
}

// Wine: dlls/kernelbase/file.c GetFullPathNameA
#[win32_derive::dllexport]
pub fn GetFullPathNameA(
    ctx: &mut Context,
    lpFileName: Ptr<u8>,
    nBufferLength: u32,
    lpBuffer: u32,
    lpFilePart: u32,
) -> u32 {
    if lpFileName.addr == 0 {
        return 0; // see get_full_path_name
    }
    let name = ctx.memory.read_str(lpFileName.addr);
    get_full_path_name(ctx, &name, nBufferLength, lpBuffer, lpFilePart, false)
}

// Wine: dlls/kernelbase/file.c GetFullPathNameW
#[win32_derive::dllexport]
pub fn GetFullPathNameW(
    ctx: &mut Context,
    lpFileName: Ptr<u16>,
    nBufferLength: u32,
    lpBuffer: u32,
    lpFilePart: u32,
) -> u32 {
    if lpFileName.addr == 0 {
        return 0; // see get_full_path_name
    }
    let name = ctx.memory.read_wstr(lpFileName.addr).to_string_lossy();
    get_full_path_name(ctx, &name, nBufferLength, lpBuffer, lpFilePart, true)
}

/// The drive a root path names (null: the current directory's): the CD-ROM (file::cdrom) or not.
fn is_cdrom(root: Option<String>) -> bool {
    let Some(root) = root else {
        return current_dir_on_cdrom();
    };
    let letter = super::file::drive_letter(&root);
    super::file::cdrom().is_some_and(|cd| letter == Some(cd.letter))
}

/// Whether the current directory is on the CD-ROM. (Its root is a directory of C:, so the
/// current directory reads as a C: path there: compared as host paths.)
fn current_dir_on_cdrom() -> bool {
    let cur = super::cwd::current_drive();
    super::file::cdrom().is_some_and(|cd| cur == cd.letter)
}

/// GetDriveType. Wine: dlls/kernelbase/volume.c GetDriveTypeW opens the root as a directory
/// (NULL: the current directory's root): one that doesn't open is DRIVE_NO_ROOT_DIR, unless the
/// mount manager calls its drive a CD-ROM (a drive without a disc). So a drive that doesn't
/// exist, "C?", "C" (relative names, normally missing) and "" are DRIVE_NO_ROOT_DIR (kernel32
/// tests drive.c 30-135); a directory that exists has its drive's type.
// provenance: wine-informed dlls/kernelbase/volume.c GetDriveTypeW, open_device_root
fn drive_type(root: Option<String>) -> u32 {
    const DRIVE_NO_ROOT_DIR: u32 = 1;
    const DRIVE_FIXED: u32 = 3;
    const DRIVE_CDROM: u32 = 5;
    // NULL: the current directory's drive (a current directory on the CD-ROM is a CD-ROM).
    let Some(root) = root else {
        return if current_dir_on_cdrom() {
            DRIVE_CDROM
        } else {
            DRIVE_FIXED
        };
    };
    let root = strip_device_prefix(&root).to_string();
    if root.is_empty() {
        return DRIVE_NO_ROOT_DIR;
    }
    let full = full_path(&root);
    if is_cdrom(Some(full.clone())) {
        return DRIVE_CDROM;
    }
    if super::file::drive_letter(&full) != Some(b'C') {
        return DRIVE_NO_ROOT_DIR;
    }
    let path = super::resolve_path(&full);
    if host::fs::is_dir(&path) || super::file::is_merged_dir(&path) {
        DRIVE_FIXED
    } else {
        DRIVE_NO_ROOT_DIR
    }
}

#[win32_derive::dllexport]
pub fn GetDriveTypeA(ctx: &mut Context, lpRootPathName: u32) -> u32 {
    drive_type((lpRootPathName != 0).then(|| ctx.memory.read_str(lpRootPathName)))
}

#[win32_derive::dllexport]
pub fn GetDriveTypeW(ctx: &mut Context, lpRootPathName: u32) -> u32 {
    let root =
        (lpRootPathName != 0).then(|| ctx.memory.read_wstr(lpRootPathName).to_string_lossy());
    drive_type(root)
}

// Wine: dlls/kernelbase/volume.c GetLogicalDrives (the mount manager's drive letters)
#[win32_derive::dllexport]
pub fn GetLogicalDrives(_ctx: &mut Context) -> u32 {
    logical_drives_mask()
}

/// "C:\\\0D:\\\0\0" for GetLogicalDrives' drives; the length without the last terminator, or the
/// size needed if the buffer is too small.
#[win32_derive::dllexport]
pub fn GetLogicalDriveStringsA(ctx: &mut Context, nBufferLength: u32, lpBuffer: u32) -> u32 {
    let mask = GetLogicalDrives(ctx);
    let mut out = Vec::new();
    for i in 0..26u8 {
        if mask & (1 << i) != 0 {
            out.extend_from_slice(&[b'A' + i, b':', b'\\', 0]);
        }
    }
    if out.len() as u32 + 1 > nBufferLength {
        return out.len() as u32 + 1;
    }
    out.push(0);
    // Wine: dlls/kernelbase/volume.c GetLogicalDriveStringsW stores the list (a bad pointer
    // faults: guest::bad_pointer, 0 as its failure).
    if !crate::guest::write_user(&mut ctx.memory, lpBuffer, &out) {
        crate::guest::bad_pointer("GetLogicalDriveStringsA", lpBuffer);
        return 0;
    }
    out.len().saturating_sub(1) as u32
}

/// GetLogicalDriveStringsW. Wine: dlls/kernelbase/volume.c GetLogicalDriveStringsW: "C:\\" and
/// the other GetLogicalDrives drives, each NUL-terminated, then a final NUL; the count of WCHARs
/// without that final NUL, or the size needed (with it) when nBufferLength is too small, the
/// buffer then untouched.
#[win32_derive::dllexport]
pub fn GetLogicalDriveStringsW(ctx: &mut Context, nBufferLength: u32, lpBuffer: u32) -> u32 {
    let mask = GetLogicalDrives(ctx);
    let mut units: Vec<u16> = Vec::new();
    for i in 0..26u8 {
        if mask & (1 << i) != 0 {
            units.extend_from_slice(&[
                u16::from(b'A'.saturating_add(i)),
                u16::from(b':'),
                u16::from(b'\\'),
                0,
            ]);
        }
    }
    let count = units.len() as u32;
    if count.saturating_add(1) > nBufferLength {
        return count.saturating_add(1);
    }
    units.push(0);
    let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
    if !crate::guest::write_user(&mut ctx.memory, lpBuffer, &bytes) {
        crate::guest::bad_pointer("GetLogicalDriveStringsW", lpBuffer);
        return 0;
    }
    count
}

const ERROR_FILE_NOT_FOUND: u32 = 2;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INVALID_NAME: u32 = 123;
const ERROR_FILENAME_EXCED_RANGE: u32 = 206;
const ERROR_NOT_A_REPARSE_POINT: u32 = 4390;

/// The volume GUID path of a mount point ("C:\\"). Wine: dlls/kernelbase/volume.c
/// GetVolumeNameForVolumeMountPointW: a path not ending in '\\' is ERROR_INVALID_NAME, a buffer
/// under 50 WCHARs ERROR_FILENAME_EXCED_RANGE, a path longer than 3 (a mounted folder)
/// ERROR_NOT_A_REPARSE_POINT, a drive the mount manager doesn't know ERROR_FILE_NOT_FOUND.
/// Wine's mount manager gives each drive a GUID of its own; winapi has no mount manager, so
/// each drive of GetLogicalDrives gets a fixed GUID whose last byte is its letter.
fn volume_name_for_mount_point(path: &str, size: u32) -> Result<String, u32> {
    if !path.ends_with('\\') {
        return Err(ERROR_INVALID_NAME);
    }
    if size < 50 {
        return Err(ERROR_FILENAME_EXCED_RANGE);
    }
    if path.chars().count() > 3 {
        crate::faked::faked!(
            "kernel32",
            "GetVolumeNameForVolumeMountPoint: mounted folders are not supported (ERROR_NOT_A_REPARSE_POINT), as in Wine"
        );
        return Err(ERROR_NOT_A_REPARSE_POINT);
    }
    let bytes = path.as_bytes();
    let letter = match bytes {
        [l, b':', b'\\'] if l.is_ascii_alphabetic() => l.to_ascii_uppercase(),
        _ => return Err(ERROR_FILE_NOT_FOUND),
    };
    let index = u32::from(letter.saturating_sub(b'A'));
    if logical_drives_mask() & 1u32.checked_shl(index).unwrap_or(0) == 0 {
        return Err(ERROR_FILE_NOT_FOUND);
    }
    Ok(volume_guid_name(letter))
}

/// For a "\\?\Volume{GUID}\" root: Some(the drive letter whose name
/// GetVolumeNameForVolumeMountPoint gives it), Some(None) for a GUID no drive has; None for any
/// other name.
fn volume_guid_drive(name: &str) -> Option<Option<u8>> {
    let guid = name.strip_prefix("\\\\?\\")?;
    if !(guid.len() > 9 && guid.get(..7)?.eq_ignore_ascii_case("Volume{") && guid.ends_with("}\\"))
    {
        return None;
    }
    let mask = logical_drives_mask();
    Some((b'A'..=b'Z').find(|&l| {
        mask & 1u32
            .checked_shl(u32::from(l.saturating_sub(b'A')))
            .unwrap_or(0)
            != 0
            && volume_guid_name(l).eq_ignore_ascii_case(name)
    }))
}

/// The "\\?\Volume{GUID}\" name of drive `letter`.
fn volume_guid_name(letter: u8) -> String {
    format!(
        "\\\\?\\Volume{{6a1c3f40-9b1e-11ef-8000-0000000000{:02x}}}\\",
        letter
    )
}

/// The drive root ("C:\\") whose volume GUID path (volume_name_for_mount_point's) `name` is, if
/// "\\?\Volume{...}\" as the volume's device (kernel32 tests volume.c 568-575: the
/// "\\?\\Volume{...}\\" as the volume's device (kernel32 tests volume.c 568-575: the
/// GetVolumeNameForVolumeMountPointA name of the Windows drive gives its information).
fn drive_of_volume_name(name: &str) -> Option<String> {
    let hex = name
        .strip_prefix("\\\\?\\Volume{6a1c3f40-9b1e-11ef-8000-0000000000")?
        .strip_suffix("}\\")?;
    let letter = u8::from_str_radix(hex, 16).ok()?;
    let root = format!("{}:\\", char::from(letter));
    let canonical = volume_name_for_mount_point(&root, 50).ok()?;
    canonical.eq_ignore_ascii_case(name).then_some(root)
}

/// GetLogicalDrives without a Context: C: and the CD-ROM's letter (file::cdrom).
fn logical_drives_mask() -> u32 {
    let cd = super::file::cdrom().map_or(0, |cd| {
        1u32.checked_shl(u32::from(cd.letter.saturating_sub(b'A')))
            .unwrap_or(0)
    });
    1 << 2 | cd // C:
}

/// GetVolumeNameForVolumeMountPointW: volume_name_for_mount_point's name, NUL-terminated (50
/// WCHARs). A NULL path or volume buffer crashes on Windows XP (volume.c:273-279); here it is
/// ERROR_INVALID_PARAMETER.
// Wine: dlls/kernelbase/volume.c GetVolumeNameForVolumeMountPointW
#[win32_derive::dllexport]
pub fn GetVolumeNameForVolumeMountPointW(
    ctx: &mut Context,
    lpszVolumeMountPoint: u32,
    lpszVolumeName: u32,
    cchBufferLength: u32,
) -> bool {
    if lpszVolumeMountPoint == 0 || lpszVolumeName == 0 {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let path = ctx.memory.read_wstr(lpszVolumeMountPoint).to_string_lossy();
    match volume_name_for_mount_point(&path, cchBufferLength) {
        Ok(name) => {
            let bytes: Vec<u8> = name
                .encode_utf16()
                .chain([0])
                .flat_map(|u| u.to_le_bytes())
                .collect();
            if !crate::guest::write_user(&mut ctx.memory, lpszVolumeName, &bytes) {
                crate::guest::bad_pointer("GetVolumeNameForVolumeMountPointW", lpszVolumeName);
                return false;
            }
            true
        }
        Err(code) => {
            super::set_last_error(code);
            false
        }
    }
}

/// GetVolumeNameForVolumeMountPointA. Wine: dlls/kernel32/volume.c: the W call with
/// min(50, cchBufferLength) as the size, the name converted back to the file code page.
#[win32_derive::dllexport]
pub fn GetVolumeNameForVolumeMountPointA(
    ctx: &mut Context,
    lpszVolumeMountPoint: u32,
    lpszVolumeName: u32,
    cchBufferLength: u32,
) -> bool {
    if lpszVolumeMountPoint == 0 || lpszVolumeName == 0 {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let path = ctx.memory.read_str(lpszVolumeMountPoint);
    match volume_name_for_mount_point(&path, cchBufferLength.min(50)) {
        Ok(name) => {
            let mut bytes = name.into_bytes();
            bytes.push(0);
            if !crate::guest::write_user(&mut ctx.memory, lpszVolumeName, &bytes) {
                crate::guest::bad_pointer("GetVolumeNameForVolumeMountPointA", lpszVolumeName);
                return false;
            }
            true
        }
        Err(code) => {
            super::set_last_error(code);
            false
        }
    }
}

/// GetVolumePathNameW's answer for `path` (None: NULL) with room for `length` characters (and
/// `out`: whether there is an output buffer): the string to store, lstrcpyn-truncated to
/// `length - 1` characters. There are no mount points or reparse points here, so a DOS path's
/// volume is its drive's root, which must exist (GetLogicalDrives). Wine strips the NT name
/// ("\??\C:\...") back to "\??\C:\", checks it exists, and returns it without the "\??\"
/// (the drive letter upper-cased), or after the caller's own "\\?\" / "\\.\" prefix as given;
/// "\??\" names give the current directory's drive (volume.c 767-1040).
// Wine: dlls/kernelbase/volume.c GetVolumePathNameW, is_dos_path
fn volume_path_name(path: Option<&str>, out: bool, length: u32) -> Result<String, u32> {
    const ERROR_FILE_NOT_FOUND: u32 = 2;
    const ERROR_INVALID_NAME: u32 = 123;
    const ERROR_FILENAME_EXCED_RANGE: u32 = 206;
    let keep = |s: &str, n: u32| -> String {
        s.chars()
            .take(usize::try_from(n.saturating_sub(1)).unwrap_or(usize::MAX))
            .collect()
    };
    if let Some(p) = path
        && p.starts_with("\\??\\")
    {
        if length < 3 {
            return Err(ERROR_FILENAME_EXCED_RANGE);
        }
        let drive = current_dir_win().chars().next().unwrap_or('C');
        return Ok(keep(&format!("{drive}:\\"), length));
    }
    // RtlDosPathNameToNtPathName_U fails on an empty name.
    let Some(p) = path.filter(|p| !p.is_empty() && out && length != 0) else {
        return Err(ERROR_INVALID_PARAMETER);
    };
    let prefixed = p.starts_with("\\\\?\\") || p.starts_with("\\\\.\\");
    // The NT name past "\??\": a "\\?\" name as given, a UNC name (not a DOS path), else the
    // full path, of which only the drive part matters.
    let rest: String = if let Some(r) = p.strip_prefix("\\\\?\\") {
        r.to_string()
    } else if prefixed {
        full_path(p).chars().skip(4).collect()
    } else if p.starts_with("\\\\") || p.starts_with("//") {
        return Err(ERROR_INVALID_NAME);
    } else if p.chars().nth(1) == Some(':') {
        // "X:" names, absolute or drive-relative: Wine's full path keeps the drive.
        format!("{}:\\", p.chars().next().unwrap_or('C'))
    } else {
        current_dir_win()
    };
    let mut chars = rest.chars();
    let (Some(drive), Some(':'), Some('\\')) = (chars.next(), chars.next(), chars.next()) else {
        return Err(ERROR_INVALID_NAME);
    };
    let bit = if drive.is_ascii_alphabetic() {
        1u32.checked_shl(u32::from(drive.to_ascii_uppercase()).wrapping_sub(u32::from('A')))
            .unwrap_or(0)
    } else {
        0
    };
    if logical_drives_mask() & bit == 0 {
        return Err(ERROR_FILE_NOT_FOUND);
    }
    if prefixed {
        if length < 7 {
            return Err(ERROR_FILENAME_EXCED_RANGE);
        }
        let head: String = p.chars().take(4).collect();
        let tail = keep(&format!("{drive}:\\"), length.saturating_sub(4));
        return Ok(format!("{head}{tail}"));
    }
    if length < 3 {
        return Err(ERROR_FILENAME_EXCED_RANGE);
    }
    Ok(keep(&format!("{}:\\", drive.to_ascii_uppercase()), length))
}

// Wine: dlls/kernelbase/volume.c GetVolumePathNameW
#[win32_derive::dllexport]
pub fn GetVolumePathNameW(
    ctx: &mut Context,
    lpszFileName: u32,
    lpszVolumePathName: u32,
    cchBufferLength: u32,
) -> bool {
    let path = (lpszFileName != 0).then(|| ctx.memory.read_wstr(lpszFileName).to_string_lossy());
    match volume_path_name(path.as_deref(), lpszVolumePathName != 0, cchBufferLength) {
        Ok(v) => {
            let bytes: Vec<u8> = v
                .encode_utf16()
                .chain([0])
                .flat_map(|u| u.to_le_bytes())
                .collect();
            if !crate::guest::write_user(&mut ctx.memory, lpszVolumePathName, &bytes) {
                crate::guest::bad_pointer("GetVolumePathNameW", lpszVolumePathName);
                return false;
            }
            true
        }
        Err(code) => {
            super::set_last_error(code);
            false
        }
    }
}

/// GetVolumePathNameA: the W call, the path converted back (Wine: FILE_name_WtoA into buflen).
// Wine: dlls/kernel32/volume.c GetVolumePathNameA
#[win32_derive::dllexport]
pub fn GetVolumePathNameA(
    ctx: &mut Context,
    lpszFileName: u32,
    lpszVolumePathName: u32,
    cchBufferLength: u32,
) -> bool {
    let path = (lpszFileName != 0).then(|| ctx.memory.read_str(lpszFileName));
    match volume_path_name(path.as_deref(), lpszVolumePathName != 0, cchBufferLength) {
        Ok(v) => {
            let mut bytes = v.into_bytes();
            bytes.push(0);
            if !crate::guest::write_user(&mut ctx.memory, lpszVolumePathName, &bytes) {
                crate::guest::bad_pointer("GetVolumePathNameA", lpszVolumePathName);
                return false;
            }
            true
        }
        Err(code) => {
            super::set_last_error(code);
            false
        }
    }
}

/// Why GetVolumeInformation refuses `root` (None: NULL), if it does. Wine: dlls/kernelbase/
/// volume.c GetVolumeInformationW: NULL is "\"; the root's full NT path ("\??\C:\") must
/// hold exactly one backslash after the drive, at its end. Otherwise ERROR_DIR_NOT_ROOT when
/// the name, past its drive and leading backslashes, still holds one (a subdirectory named with
/// a trailing '\'), else ERROR_INVALID_NAME ("C:\WINDOWS", or a bare "C:" whose current
/// directory isn't the root) (kernel32 tests volume.c 446-566).
fn volume_root_error(root: Option<&str>) -> Option<u32> {
    const ERROR_INVALID_NAME: u32 = 123;
    const ERROR_DIR_NOT_ROOT: u32 = 144;
    let name = root.unwrap_or("\\");
    // A volume GUID name with its one trailing backslash passes Wine's root check and opens
    // when the volume exists (NtOpenFile of \??\Volume{...}: ERROR_FILE_NOT_FOUND otherwise).
    if let Some(letter) = volume_guid_drive(name) {
        return letter.is_none().then_some(2); // ERROR_FILE_NOT_FOUND
    }
    let full = full_path(strip_device_prefix(name));
    if let [d, b':', b'\\'] = full.as_bytes()
        && d.is_ascii_alphabetic()
    {
        return None;
    }
    let mut rest = name;
    if rest.as_bytes().get(1) == Some(&b':') {
        rest = rest.get(2..).unwrap_or("");
    }
    let rest = rest.trim_start_matches('\\');
    Some(if rest.contains('\\') {
        ERROR_DIR_NOT_ROOT
    } else {
        ERROR_INVALID_NAME
    })
}

/// Volume label, serial number, longest file name component, flags and file system: the
/// CD-ROM's label (file::cdrom) on a CDFS volume, otherwise an unlabelled NTFS volume.
// Wine: dlls/kernelbase/volume.c GetVolumeInformationA/W (the root check: volume_root_error)
#[win32_derive::dllexport]
pub fn GetVolumeInformationA(
    ctx: &mut Context,
    lpRootPathName: u32,
    lpVolumeNameBuffer: u32,
    nVolumeNameSize: u32,
    lpVolumeSerialNumber: u32,
    lpMaximumComponentLength: u32,
    lpFileSystemFlags: u32,
    lpFileSystemNameBuffer: u32,
    nFileSystemNameSize: u32,
) -> bool {
    let root = (lpRootPathName != 0).then(|| ctx.memory.read_str(lpRootPathName));
    // A volume GUID path (GetVolumeNameForVolumeMountPoint's) names its drive's root.
    let root = root.map(|r| drive_of_volume_name(&r).unwrap_or(r));
    if let Some(err) = volume_root_error(root.as_deref()) {
        set_last_error(err);
        return false;
    }
    // A volume GUID name is its drive's root (the CD-ROM's is CDFS).
    let root = match root.as_deref().and_then(volume_guid_drive) {
        Some(Some(letter)) => Some(format!("{}:\\", char::from(letter))),
        _ => root,
    };
    let (label, serial, max_len, flags, fs) = match super::file::cdrom() {
        Some(cd) if is_cdrom(root) => (cd.label.as_str(), 0x1996_1108, 110, 0x8_0004, "CDFS"),
        _ => ("", 0x1234_5678, 255, 0x0000_00ff, "NTFS"),
    };
    for (p, v) in [
        (lpVolumeSerialNumber, serial),
        (lpMaximumComponentLength, max_len),
        (lpFileSystemFlags, flags),
    ] {
        if p != 0 {
            ctx.memory.write::<u32>(p, v);
        }
    }
    let fits = |buf: u32, size: u32, s: &str| buf == 0 || size as usize > s.len();
    if !fits(lpVolumeNameBuffer, nVolumeNameSize, label)
        || !fits(lpFileSystemNameBuffer, nFileSystemNameSize, fs)
    {
        set_last_error(122); // ERROR_INSUFFICIENT_BUFFER
        return false;
    }
    if lpVolumeNameBuffer != 0 {
        put_str(ctx, lpVolumeNameBuffer, nVolumeNameSize, label, false);
    }
    if lpFileSystemNameBuffer != 0 {
        put_str(ctx, lpFileSystemNameBuffer, nFileSystemNameSize, fs, false);
    }
    true
}

/// The root a GetDiskFreeSpace(Ex) call names, checked as far as a hosted tree allows: NULL
/// is the current drive; "" and a drive that doesn't exist (not C: or the CD-ROM's) are FALSE
/// with ERROR_PATH_NOT_FOUND, as Wine's open_device_root fails them (kernel32 tests drive.c
/// 145-185). The \\?\ and \\.\ prefixes name the same path. A directory that doesn't exist
/// on a drive that does still reports the drive's space: Windows and Wine fail it
/// (ERROR_FILE_NOT_FOUND, or ERROR_PATH_NOT_FOUND without its parent), but a hosted game tree
/// may lack the empty directories a game asks about (the Deus Ex demo's save directory), so
/// this differs, reported.
// provenance: wine-informed dlls/kernelbase/volume.c GetDiskFreeSpaceW, GetDiskFreeSpaceExW
fn disk_root_opens(ctx: &Context, root: u32, wide: bool) -> bool {
    if root == 0 {
        return true;
    }
    let name = if wide {
        ctx.memory.read_wstr(root).to_string_lossy()
    } else {
        ctx.memory.read_str(root).to_string()
    };
    let name = strip_device_prefix(&name);
    if name.is_empty() {
        set_last_error(3); // ERROR_PATH_NOT_FOUND
        return false;
    }
    let full = full_path(name);
    let letter = super::file::drive_letter(&full);
    let cd = super::file::cdrom().map(|cd| cd.letter);
    if letter != Some(b'C') && letter != cd {
        set_last_error(3); // ERROR_PATH_NOT_FOUND
        return false;
    }
    if drive_type(Some(full)) == 1 {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "GetDiskFreeSpace(Ex) of a directory missing from the tree: the drive's space (Windows: ERROR_FILE_NOT_FOUND)"
        );
    }
    true
}

/// `name` without a \\?\ or \\.\ prefix (Win32 and device namespace forms of the same path).
fn strip_device_prefix(name: &str) -> &str {
    name.strip_prefix("\\\\?\\")
        .or_else(|| name.strip_prefix("\\\\.\\"))
        .or_else(|| name.strip_prefix("//?/"))
        .or_else(|| name.strip_prefix("//./"))
        .unwrap_or(name)
}

fn disk_free(ctx: &mut Context, spc: u32, bps: u32, free: u32, total: u32) -> bool {
    // Just under 2 GB free and total (0x7fff8000 bytes), what Windows 95 OSR2 reports for large
    // disks: 65535 clusters of 32 KB, as on the largest FAT16 drive. Programs multiplying these
    // into a signed 32-bit byte count don't overflow (exactly 2 GB did: Deus Ex showed -2048 MB
    // free and refused to save), and cluster counts fit in 16 bits (Watcom's diskfree_t keeps
    // them in shorts: with more, Red Alert saw almost no free space).
    for (p, v) in [(spc, 64u32), (bps, 512), (free, 0xffff), (total, 0xffff)] {
        if p != 0 {
            ctx.memory.write::<u32>(p, v);
        }
    }
    true
}

// Wine: dlls/kernelbase/volume.c GetDiskFreeSpaceA
#[win32_derive::dllexport]
pub fn GetDiskFreeSpaceA(
    ctx: &mut Context,
    lpRootPathName: u32,
    lpSectorsPerCluster: u32,
    lpBytesPerSector: u32,
    lpNumberOfFreeClusters: u32,
    lpTotalNumberOfClusters: u32,
) -> bool {
    if !disk_root_opens(ctx, lpRootPathName, false) {
        return false;
    }
    disk_free(
        ctx,
        lpSectorsPerCluster,
        lpBytesPerSector,
        lpNumberOfFreeClusters,
        lpTotalNumberOfClusters,
    )
}

// Wine: dlls/kernelbase/volume.c GetDiskFreeSpaceW
#[win32_derive::dllexport]
pub fn GetDiskFreeSpaceW(
    ctx: &mut Context,
    lpRootPathName: u32,
    lpSectorsPerCluster: u32,
    lpBytesPerSector: u32,
    lpNumberOfFreeClusters: u32,
    lpTotalNumberOfClusters: u32,
) -> bool {
    if !disk_root_opens(ctx, lpRootPathName, true) {
        return false;
    }
    disk_free(
        ctx,
        lpSectorsPerCluster,
        lpBytesPerSector,
        lpNumberOfFreeClusters,
        lpTotalNumberOfClusters,
    )
}

#[win32_derive::dllexport]
pub fn SetEnvironmentVariableW(ctx: &mut Context, lpName: u32, lpValue: u32) -> bool {
    let name = ctx.memory.read_wstr(lpName).to_string_lossy();
    let value = (lpValue != 0).then(|| ctx.memory.read_wstr(lpValue).to_string_lossy());
    super::env_set(&name, value);
    true
}

// ---- system information

#[win32_derive::dllexport]
pub fn GetSystemInfo(ctx: &mut Context, lpSystemInfo: u32) {
    let p = lpSystemInfo;
    ctx.memory.write::<u32>(p, 0); // PROCESSOR_ARCHITECTURE_INTEL, reserved
    ctx.memory.write::<u32>(p + 4, 0x1000); // dwPageSize
    ctx.memory.write::<u32>(p + 8, 0x1_0000); // lpMinimumApplicationAddress
    ctx.memory.write::<u32>(p + 12, 0x7ffe_ffff); // lpMaximumApplicationAddress
    ctx.memory.write::<u32>(p + 16, 1); // dwActiveProcessorMask
    ctx.memory.write::<u32>(p + 20, 1); // dwNumberOfProcessors
    ctx.memory.write::<u32>(p + 24, 586); // dwProcessorType: PROCESSOR_INTEL_PENTIUM
    ctx.memory.write::<u32>(p + 28, 0x1_0000); // dwAllocationGranularity
    ctx.memory.write::<u16>(p + 32, 6); // wProcessorLevel
    ctx.memory.write::<u16>(p + 34, 0x0303); // wProcessorRevision
}

/// GlobalMemoryStatus. Wine: dlls/kernel32/heap.c GlobalMemoryStatus: GlobalMemoryStatusEx's
/// figures as DWORDs (at most MAXDWORD; the total page file at most 0xfff7ffff); for a
/// program without IMAGE_FILE_LARGE_ADDRESS_AWARE the physical and virtual ones at most
/// MAXLONG; the free page file cut so that it and the free physical memory stay below 2 GB;
/// for a program built for Windows before 4.0 the page file ones at most MAXLONG.
///
/// Deliberately not GlobalMemoryStatusEx's figures (faked): those (twice the guest memory,
/// page file four times it) clamp to MAXLONG free physical memory and MAXDWORD free page
/// file, and Halo Trial's hardware check refuses that and exits (issue 457). Main's figures
/// for it stand: 256 MB of physical memory (192 MB free), a 512 MB page file (384 MB free).
#[win32_derive::dllexport]
pub fn GlobalMemoryStatus(ctx: &mut Context, lpBuffer: u32) {
    crate::faked::faked!(
        "kernel32",
        "GlobalMemoryStatus: 256 MB of memory and a 512 MB page file, not GlobalMemoryStatusEx's figures"
    );
    let (_, [_, _, _, _, tv, av]) = super::memory_status();
    let (tp, ap, tpf, apf): (u64, u64, u64, u64) = (256 << 20, 192 << 20, 512 << 20, 384 << 20);
    let load = tp
        .wrapping_sub(ap)
        .checked_div(tp.checked_div(100).unwrap_or(0))
        .unwrap_or(0) as u32;
    // Wine clamps to MAXDWORD (the total page file to 0xfff7ffff) only when GetVersionExW
    // reports major version 5 or later, or a Win9x platform; otherwise the DWORDs are the
    // 64-bit figures truncated (osversion.rs: the per-title version decides it).
    let os = super::osversion::reported(super::osversion::pe_os_version(ctx));
    let clamp = os.major >= 5 || os.platform == 1;
    // The program's PE header (RtlImageNtHeader(GetModuleHandleW(0))).
    let base = super::lock().image_base;
    let rd16 = |ctx: &Context, a: u32| Ptr::<u16>::new(a).read(&ctx.memory);
    let nt = Ptr::<u32>::new(base.wrapping_add(0x3c))
        .read(&ctx.memory)
        .map(|off| base.wrapping_add(off));
    let characteristics = nt.and_then(|nt| rd16(ctx, nt.wrapping_add(0x16)));
    let os_major = nt.and_then(|nt| rd16(ctx, nt.wrapping_add(0x18 + 0x28)));
    let subsys_major = nt.and_then(|nt| rd16(ctx, nt.wrapping_add(0x18 + 0x30)));
    const LARGE_ADDRESS_AWARE: u16 = 0x20;
    let laa = characteristics.is_some_and(|c| c & LARGE_ADDRESS_AWARE != 0);
    let old_binary = subsys_major.is_some_and(|v| v < 4) || os_major.is_some_and(|v| v < 4);
    let [tp, ap, tpf, apf, tv, av] = super::memstatus_wine::memory_status_dwords(
        [tp, ap, tpf, apf, tv, av],
        clamp,
        laa,
        old_binary,
    );
    let vals = [32u32, load, tp, ap, tpf, apf, tv, av];
    let bytes: Vec<u8> = vals.iter().flat_map(|v| v.to_le_bytes()).collect();
    if !crate::guest::write_bytes(&mut ctx.memory, lpBuffer, &bytes) {
        crate::guest::bad_pointer("GlobalMemoryStatus", lpBuffer);
    }
}

/// GetVersionExW. Wine: dlls/kernelbase/version.c GetVersionExW: dwOSVersionInfoSize must be
/// sizeof(OSVERSIONINFOW) (276) or sizeof(OSVERSIONINFOEXW) (284), else FALSE with the last
/// error left alone; the fields are the reported version's (osversion.rs: one source with
/// GetVersion and GetVersionExA), wReserved untouched (recorded under Wine:
/// tools/wineprobe/kernel32_k32cov.c).
#[win32_derive::dllexport]
pub fn GetVersionExW(ctx: &mut Context, lpVersionInformation: u32) -> bool {
    let p = lpVersionInformation;
    let Some(size) = Ptr::<u32>::new(p).read(&ctx.memory) else {
        crate::guest::bad_pointer("GetVersionExW", p);
        return false;
    };
    if size != 276 && size != 284 {
        return false;
    }
    let pe = super::osversion::pe_os_version(ctx);
    let out = super::osversion::info_bytes(&super::osversion::reported(pe), true, size == 284);
    if !crate::guest::write_bytes(&mut ctx.memory, p.wrapping_add(4), &out) {
        crate::guest::bad_pointer("GetVersionExW", p);
        return false;
    }
    true
}

#[win32_derive::dllexport]
pub fn GetComputerNameW(ctx: &mut Context, lpBuffer: u32, nSize: Ptr<u32>) -> bool {
    let size = ctx.memory.read::<u32>(nSize.addr);
    let name = "THESEUS";
    if size < name.len() as u32 + 1 {
        ctx.memory.write::<u32>(nSize.addr, name.len() as u32 + 1);
        set_last_error(111); // ERROR_BUFFER_OVERFLOW
        return false;
    }
    put_str(ctx, lpBuffer, size, name, true);
    ctx.memory.write::<u32>(nSize.addr, name.len() as u32);
    true
}

#[win32_derive::dllexport]
pub fn GetProcessWorkingSetSize(
    ctx: &mut Context,
    _hProcess: u32,
    lpMinimum: u32,
    lpMaximum: u32,
) -> bool {
    ctx.memory.write::<u32>(lpMinimum, 200 << 10);
    ctx.memory.write::<u32>(lpMaximum, 1380 << 10);
    true
}

// ---- arithmetic, atoms, time conversion

#[win32_derive::dllexport]
pub fn MulDiv(_ctx: &mut Context, nNumber: i32, nNumerator: i32, nDenominator: i32) -> i32 {
    if nDenominator == 0 {
        return -1;
    }
    // Rounded to nearest, halves away from zero.
    let p = nNumber as i64 * nNumerator as i64;
    let d = nDenominator as i64;
    let q = (p.abs() + d.abs() / 2) / d.abs();
    let q = if (p < 0) != (d < 0) { -q } else { q };
    i32::try_from(q).unwrap_or(-1)
}

// provenance: other-LicenseRef-PublicDomain Howard Hinnant, "chrono-Compatible Low-Level Date Algorithms" (howardhinnant.github.io/date_algorithms.html: "Consider these donated to the public domain.") days_from_civil (LicenseRef-PublicDomain)

/// FILETIME (100 ns units since 1601) for a SYSTEMTIME.
#[win32_derive::dllexport]
pub fn SystemTimeToFileTime(ctx: &mut Context, lpSystemTime: u32, lpFileTime: u32) -> bool {
    let f = |i: u32| ctx.memory.read::<u16>(lpSystemTime + 2 * i) as i64;
    let (y, m, d) = (f(0), f(1), f(3));
    let (hh, mm, ss, ms) = (f(4), f(5), f(6), f(7));
    // Days since 1970-01-01 (Howard Hinnant's days_from_civil).
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let ms_total = ((days * 86400 + hh * 3600 + mm * 60 + ss) * 1000) + ms;
    let ft = (ms_total * 10_000 + 116_444_736_000_000_000) as u64;
    ctx.memory.write::<u32>(lpFileTime, ft as u32);
    ctx.memory.write::<u32>(lpFileTime + 4, (ft >> 32) as u32);
    true
}

#[win32_derive::dllexport]
pub fn LocalFileTimeToFileTime(ctx: &mut Context, lpLocalFileTime: u32, lpFileTime: u32) -> bool {
    // Local time is UTC plus the host's offset (host::wall_clock), as in GetLocalTime and
    // FileTimeToLocalFileTime.
    let local = ctx.memory.read::<u64>(lpLocalFileTime);
    let ft = super::time::shift_filetime(local, -host::wall_clock().1);
    ctx.memory.write::<u64>(lpFileTime, ft);
    true
}

/// The disk GetDiskFreeSpace describes (disk_free: 65535 clusters of 32 KB, all free), in
/// bytes: on NT GetDiskFreeSpace's total is at least GetDiskFreeSpaceEx's (kernel32 tests
/// drive.c 196-206), so the two report the same disk.
fn disk_free_ex(ctx: &mut Context, caller: u32, total: u32, free: u32) -> bool {
    const BYTES: u64 = 0xffff * 64 * 512; // 0x7fff8000
    for (p, v) in [(caller, BYTES), (total, BYTES), (free, BYTES)] {
        if p != 0 {
            ctx.memory.write::<u64>(p, v);
        }
    }
    true
}

// Wine: dlls/kernelbase/volume.c GetDiskFreeSpaceExA
#[win32_derive::dllexport]
pub fn GetDiskFreeSpaceExA(
    ctx: &mut Context,
    lpDirectoryName: u32,
    lpFreeBytesAvailableToCaller: u32,
    lpTotalNumberOfBytes: u32,
    lpTotalNumberOfFreeBytes: u32,
) -> bool {
    if !disk_root_opens(ctx, lpDirectoryName, false) {
        return false;
    }
    disk_free_ex(
        ctx,
        lpFreeBytesAvailableToCaller,
        lpTotalNumberOfBytes,
        lpTotalNumberOfFreeBytes,
    )
}

/// The Deus Ex demo's save screen (DeusEx.dll) asks for the save directory's free space in KB.
// Wine: dlls/kernelbase/volume.c GetDiskFreeSpaceExW
#[win32_derive::dllexport]
pub fn GetDiskFreeSpaceExW(
    ctx: &mut Context,
    lpDirectoryName: u32,
    lpFreeBytesAvailableToCaller: u32,
    lpTotalNumberOfBytes: u32,
    lpTotalNumberOfFreeBytes: u32,
) -> bool {
    if !disk_root_opens(ctx, lpDirectoryName, true) {
        return false;
    }
    disk_free_ex(
        ctx,
        lpFreeBytesAvailableToCaller,
        lpTotalNumberOfBytes,
        lpTotalNumberOfFreeBytes,
    )
}

/// One processor: every thread runs on it.
// provenance: wine-informed dlls/kernelbase/thread.c SetThreadAffinityMask, server/thread.c
// Wine: dlls/kernel32/thread.c SetThreadAffinityMask
#[win32_derive::dllexport]
pub fn SetThreadAffinityMask(ctx: &mut Context, hThread: u32, dwThreadAffinityMask: u32) -> u32 {
    // One processor (GetProcessAffinityMask: mask 1), so every thread's mask is 1 and that is
    // the previous mask returned. Wine (server set_thread_info): all ones means all the
    // process's processors; 0, or a processor outside the process's mask, is
    // ERROR_INVALID_PARAMETER (kernel32 tests thread.c test_thread_processor 911-925). A handle that isn't a thread is
    // ERROR_INVALID_HANDLE.
    if super::thread::thread_id_of(ctx, crate::HANDLE::from_raw(hThread)).is_none() {
        super::set_last_error(6); // ERROR_INVALID_HANDLE
        return 0;
    }
    let mask = if dwThreadAffinityMask == u32::MAX {
        1
    } else {
        dwThreadAffinityMask
    };
    if mask == 0 || mask & !1 != 0 {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    }
    1
}

#[win32_derive::dllexport]
pub fn GetProcessAffinityMask(
    ctx: &mut Context,
    _hProcess: u32,
    lpProcessAffinityMask: u32,
    lpSystemAffinityMask: u32,
) -> bool {
    for p in [lpProcessAffinityMask, lpSystemAffinityMask] {
        if p != 0 {
            ctx.memory.write::<u32>(p, 1);
        }
    }
    true
}

/// Whether a program's `len`-byte buffer at `addr` can be written: none is needed for 0 bytes,
/// else all of it is mapped guest memory past the null page (the runtime maps page 0 as "null
/// page", which no program pointer points into). Wine: dlls/ntdll/unix/virtual.c
/// virtual_check_buffer_for_write (NtReadVirtualMemory's check: STATUS_ACCESS_VIOLATION).
pub(crate) fn guest_range_mapped(addr: u32, len: u32) -> bool {
    len == 0 || (addr >= crate::guest::NULL_PAGE_END && mapped(super::mappings().vec(), addr, len))
}

/// Whether all of `addr..addr + len` is guest memory the program was given: inside the guest
/// memory and covered by `mappings` (sorted by address, as Mappings keeps them). With
/// `guest-fold` the mappings are recorded where addresses fold to (Mappings::reserve_at), so the
/// range is looked up folded, as the memory access will be.
fn mapped(mappings: &[runtime::Mapping], addr: u32, len: u32) -> bool {
    mapped_folded(mappings, addr, len, runtime::FOLD_MASK)
}

/// `mapped`, with addresses folded by `mask` (runtime::FOLD_MASK; all ones: none).
fn mapped_folded(mappings: &[runtime::Mapping], addr: u32, len: u32, mask: u32) -> bool {
    // A range across a fold boundary isn't contiguous in guest memory.
    if len != 0 && (addr & !mask) != (addr.wrapping_add(len.wrapping_sub(1)) & !mask) {
        return false;
    }
    let addr = addr & mask;
    let end = u64::from(addr).saturating_add(u64::from(len));
    if end > runtime::guest_size() as u64 {
        return false;
    }
    let mut at = addr as u64;
    for m in mappings {
        if at >= end {
            break;
        }
        let (start, stop) = (
            u64::from(m.addr),
            u64::from(m.addr).saturating_add(u64::from(m.size)),
        );
        if stop <= at {
            continue;
        }
        if start > at {
            return false; // a gap
        }
        at = stop;
    }
    at >= end
}

const ERROR_PARTIAL_COPY: u32 = 299;
const ERROR_NOACCESS: u32 = 998;

/// Reading this process's own memory. A buffer not wholly in mapped guest memory past the null
/// page fails first, ERROR_NOACCESS (guest_range_mapped); a source range not wholly in mapped
/// guest memory fails as on Windows, with ERROR_PARTIAL_COPY and nothing copied. A CREATE_SUSPENDED child that hasn't
/// run is read from its image (child_image.rs); a running child's memory is another host
/// process's, so its handle reads this process's (faked).
#[win32_derive::dllexport]
pub fn ReadProcessMemory(
    ctx: &mut Context,
    hProcess: u32,
    lpBaseAddress: u32,
    lpBuffer: u32,
    nSize: u32,
    lpNumberOfBytesRead: u32,
) -> bool {
    // Wine: dlls/ntdll/unix/virtual.c NtReadVirtualMemory checks the buffer first: a NULL (page
    // 0 included) or unmapped one is STATUS_ACCESS_VIOLATION, ERROR_NOACCESS, nothing read.
    if !guest_range_mapped(lpBuffer, nSize) {
        if lpNumberOfBytesRead != 0 && guest_range_mapped(lpNumberOfBytesRead, 4) {
            ctx.memory.write::<u32>(lpNumberOfBytesRead, 0);
        }
        // (The real result, not a stand-in for a fault: no faked line.)
        log::warn!("ReadProcessMemory: buffer {lpBuffer:#x} ({nSize:#x} bytes) isn't writable");
        set_last_error(ERROR_NOACCESS);
        return false;
    }
    match super::suspended_child(hProcess, |image, _| image.read(lpBaseAddress, nSize)) {
        Ok(data) => {
            let ok = data.is_some_and(|d| crate::guest::write_bytes(&mut ctx.memory, lpBuffer, &d));
            if lpNumberOfBytesRead != 0 && mapped(super::mappings().vec(), lpNumberOfBytesRead, 4) {
                ctx.memory
                    .write::<u32>(lpNumberOfBytesRead, if ok { nSize } else { 0 });
            }
            if !ok {
                set_last_error(ERROR_PARTIAL_COPY);
            }
            return ok;
        }
        Err(super::child::Target::Started) => crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "ReadProcessMemory of a running child process: reads this process's memory at that address"
        ),
        Err(super::child::Target::Own) => {}
    }
    let ok = {
        let m = super::mappings();
        mapped(m.vec(), lpBaseAddress, nSize)
    };
    if !ok {
        log::warn!(
            "ReadProcessMemory({lpBaseAddress:#x}, {lpBuffer:#x}, {nSize:#x}): outside guest memory"
        );
        if lpNumberOfBytesRead != 0 && mapped(super::mappings().vec(), lpNumberOfBytesRead, 4) {
            ctx.memory.write::<u32>(lpNumberOfBytesRead, 0);
        }
        set_last_error(ERROR_PARTIAL_COPY);
        return false;
    }
    let data = ctx.memory[lpBaseAddress..][..nSize as usize].to_vec();
    ctx.memory[lpBuffer..][..nSize as usize].copy_from_slice(&data);
    if lpNumberOfBytesRead != 0 {
        ctx.memory.write::<u32>(lpNumberOfBytesRead, nSize);
    }
    true
}

/// OpenEventA: a named event this process made (names are case-sensitive), with one more
/// reference; a name another kind of object has is ERROR_INVALID_HANDLE, an unknown one
/// ERROR_FILE_NOT_FOUND, NULL ERROR_INVALID_PARAMETER (issue 1085; kernel32 tests sync.c
/// 640-675). There are no other processes, so no events of theirs.
// Wine: dlls/kernelbase/sync.c OpenEventA, OpenEventW (get_open_object_attributes, NtOpenEvent)
#[win32_derive::dllexport]
pub fn OpenEventA(
    ctx: &mut Context,
    _dwDesiredAccess: u32,
    _bInheritHandle: bool,
    lpName: u32,
) -> u32 {
    let name = (lpName != 0).then(|| ctx.memory.read_str(lpName).to_string());
    open_event(name)
}

// Wine: dlls/kernelbase/sync.c OpenEventW
#[win32_derive::dllexport]
pub fn OpenEventW(
    ctx: &mut Context,
    _dwDesiredAccess: u32,
    _bInheritHandle: bool,
    lpName: u32,
) -> u32 {
    let name = (lpName != 0).then(|| ctx.memory.read_wstr(lpName).to_string_lossy());
    open_event(name)
}

fn open_event(name: Option<String>) -> u32 {
    let Some(name) = name else {
        set_last_error(87); // ERROR_INVALID_PARAMETER
        return 0;
    };
    let mut k = super::lock();
    let Some(&h) = k.names.get(&name) else {
        drop(k);
        set_last_error(2); // ERROR_FILE_NOT_FOUND
        return 0;
    };
    match k.objects.get_mut(h) {
        Some(obj @ super::Object::Event(_)) => {
            if let Some(refs) = obj.refs() {
                *refs = refs.wrapping_add(1);
            }
            h.to_raw()
        }
        _ => {
            drop(k);
            set_last_error(6); // ERROR_INVALID_HANDLE (another kind of object)
            0
        }
    }
}

/// DisableThreadLibraryCalls. Wine: dlls/kernelbase/loader.c DisableThreadLibraryCalls
/// (LdrDisableThreadCalloutsForDll): a module that isn't loaded (NULL included) is
/// ERROR_MOD_NOT_FOUND; a loaded one is TRUE (winapi calls no DLL's thread notifications to
/// begin with).
#[win32_derive::dllexport]
pub fn DisableThreadLibraryCalls(_ctx: &mut Context, hLibModule: u32) -> bool {
    if hLibModule == 0 || !super::module_known(hLibModule) {
        set_last_error(126); // ERROR_MOD_NOT_FOUND
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::mapped;

    /// Wine's kernel32 tests (virtual.c test_IsBadStringPtr...): NULL is bad, a string in memory
    /// isn't, whatever `max`; one running off the end of guest memory is.
    #[test]
    fn is_bad_string_ptr() {
        let mut ctx = crate::test_util::context();
        for (i, u) in "ab\0".encode_utf16().enumerate() {
            ctx.memory.write::<u16>(0x2000 + 2 * i as u32, u);
        }
        assert!(super::IsBadStringPtrW(&mut ctx, 0, 4));
        assert!(!super::IsBadStringPtrW(&mut ctx, 0x2000, 4));
        assert!(!super::IsBadStringPtrW(&mut ctx, 0x2000, u32::MAX));
        assert!(!super::IsBadStringPtrW(&mut ctx, 0x2000, 0));
        ctx.memory.write::<[u8; 3]>(0x2100, *b"ab\0");
        assert!(!super::IsBadStringPtrA(&mut ctx, 0x2100, u32::MAX));
        assert!(super::IsBadStringPtrA(&mut ctx, 0, 1));
        let end = ctx.memory.bytes.len() as u32 - 2;
        ctx.memory.write::<u16>(end, 0x41);
        assert!(super::IsBadStringPtrW(&mut ctx, end, 4));
        assert!(!super::IsBadStringPtrW(&mut ctx, end, 1));
    }

    fn m(addr: u32, size: u32) -> runtime::Mapping {
        runtime::Mapping {
            addr,
            size,
            ..Default::default()
        }
    }

    /// A range is readable only if mappings cover all of it, across adjacent ones too.
    #[test]
    fn mapped_ranges() {
        let ms = [m(0x10000, 0x1000), m(0x11000, 0x2000), m(0x20000, 0x1000)];
        assert!(mapped(&ms, 0x10000, 0x1000));
        assert!(mapped(&ms, 0x10800, 0x2000)); // across two adjacent mappings
        assert!(mapped(&ms, 0x20000, 0)); // nothing to read
        assert!(!mapped(&ms, 0x12800, 0x1000)); // runs into the gap
        assert!(!mapped(&ms, 0x0, 0x10)); // the null page
        assert!(!mapped(&ms, 0x1f000, 0x2000)); // starts in the gap
        assert!(!mapped(&ms, 0x20800, 0x1000)); // past the last one
        assert!(!mapped(&ms, 0xffff_f000, 0x2000)); // past 4 GB
    }

    /// With guest-fold, an address above the guest's 512 MB is read where it folds to (as the
    /// memory access is), so a mapping there is readable; a range across a fold boundary isn't.
    #[test]
    fn mapped_ranges_folded() {
        use super::mapped_folded;
        let mask = 0x1fff_ffff;
        let ms = [m(0x10000, 0x1000), m(0x11000, 0x2000)];
        assert!(mapped_folded(&ms, 0x2001_0000, 0x1000, mask));
        assert!(mapped_folded(&ms, 0xe001_0800, 0x2000, mask));
        assert!(!mapped_folded(&ms, 0x2001_2800, 0x1000, mask)); // runs into the gap
        assert!(!mapped_folded(&ms, 0x1fff_ff00, 0x200, mask)); // across a fold boundary
        assert!(!mapped_folded(&ms, 0x2001_0000, 0x1000, u32::MAX)); // unfolded: not mapped
    }
}

/// GetThreadLocale. Wine: dlls/kernelbase/thread.c GetThreadLocale: the TEB's CurrentLocale,
/// set to the user default (GetUserDefaultLCID, en-US here) the first time it is still 0.
#[win32_derive::dllexport]
pub fn GetThreadLocale(ctx: &mut Context) -> u32 {
    super::thread_locale(ctx)
}

/// SetThreadLocale. Wine: dlls/kernelbase/thread.c SetThreadLocale: ConvertDefaultLocale first
/// (the defaults are the user locale, a neutral language its default sublanguage); a locale
/// other than the thread's must pass IsValidLocale(LCID_SUPPORTED), else FALSE with
/// ERROR_INVALID_PARAMETER; then the TEB's CurrentLocale. Recorded under Wine 12 (deusex-web
/// tools/wineprobe/codepage_thread.c): 0x400/0x800/0 give 409, 0x19 gives 419, 0x12345 fails
/// with 87; success leaves the last error alone. Locales kernel32 doesn't carry are refused
/// (marked in locale.rs by_lcid).
#[win32_derive::dllexport]
pub fn SetThreadLocale(ctx: &mut Context, Locale: u32) -> bool {
    let lcid = super::ConvertDefaultLocale(ctx, Locale);
    if lcid != super::thread_locale(ctx) {
        if !super::IsValidLocale(ctx, lcid, 2 /* LCID_SUPPORTED */) {
            super::set_last_error(87); // ERROR_INVALID_PARAMETER
            return false;
        }
        super::set_thread_locale(ctx, lcid);
    }
    true
}

/// GetProfileIntA. Wine: dlls/kernel32/profile.c GetProfileIntA: GetPrivateProfileIntA of
/// win.ini.
#[win32_derive::dllexport]
pub fn GetProfileIntA(ctx: &mut Context, lpAppName: u32, lpKeyName: u32, nDefault: i32) -> i32 {
    private_profile_int(ctx, lpAppName, lpKeyName, nDefault, "win.ini")
}

/// GetPrivateProfileIntW of one value. A NULL section or key makes Wine's
/// GetPrivateProfileStringW list the section names or a section's keys (profile.c 1370-1380)
/// and parse the first; here that list isn't built: the default (faked).
fn private_profile_int(ctx: &Context, app: u32, key: u32, default: i32, file: &str) -> i32 {
    if app == 0 || key == 0 {
        crate::faked::faked!(
            "kernel32",
            "GetPrivateProfileIntA/GetProfileIntA with a NULL section or key: the default, not Wine's parse of the first listed name"
        );
        return default;
    }
    // (Decoded as the file is: the same code page as GetPrivateProfileStringA's names.)
    let (app, key) = (
        ansi_text(&cstr_bytes(ctx, app)),
        ansi_text(&cstr_bytes(ctx, key)),
    );
    profile_int(profile_value(file, &app, &key).as_deref(), default)
}

/// An INI file's value: `[app]` sections and `key=value` lines, case-insensitive (a missing
/// file or key: None). The file name is a guest path; a bare name is in the Windows directory
/// (`profile_file`).
///
/// The last error is what Wine's PROFILE_Open leaves (dlls/kernel32/profile.c): its
/// CreateFileW(OPEN_EXISTING) clears it when the file opens, and a missing file leaves
/// ERROR_FILE_NOT_FOUND, or ERROR_PATH_NOT_FOUND without its directory. Windows always has a
/// win.ini; here a missing one reads as that file without the key (the error cleared), counted
/// as faked. Wine first looks up HKLM\\...\\IniFileMapping, which can redirect a file's section to
/// the registry; there are no such mappings here (faked).
fn profile_value(file: &str, app: &str, key: &str) -> Option<String> {
    profile_lookup(file, app, key).ok().flatten()
}

/// Whether Windows' IniFileMapping registry key maps sections of `file` to the registry by
/// default (win.ini and system.ini): only those calls do less than Windows here, so only they
/// report it (a game's own .ini is read and written as a file on Windows too).
pub(crate) fn ini_file_mapped(file: &str) -> bool {
    let name = file.rsplit(['\\', '/']).next().unwrap_or(file);
    name.eq_ignore_ascii_case("win.ini") || name.eq_ignore_ascii_case("system.ini")
}

/// The guest path PROFILE_Open opens for `file`: a bare name (relative, without a separator) is
/// in the Windows directory, as Windows and Wine have it; any other is the name itself. An empty
/// name opens nothing (None: ERROR_ACCESS_DENIED). (Wine: dlls/kernel32/profile.c PROFILE_Open.)
pub(crate) fn profile_file(file: &str) -> Option<String> {
    if file.is_empty() {
        return None;
    }
    let bare = !file.contains(['\\', '/']) && super::file::drive_letter(file).is_none();
    Some(if bare {
        format!("{}\\{file}", super::WINDOWS_DIR)
    } else {
        file.to_string()
    })
}

/// `profile_value`, telling a file that didn't open (Err) from one without the key (Ok(None)):
/// GetPrivateProfileString copies the default differently in the two cases.
fn profile_lookup(file: &str, app: &str, key: &str) -> Result<Option<String>, ()> {
    if ini_file_mapped(file) {
        crate::faked::faked!(
            "kernel32",
            "GetPrivateProfile*: no IniFileMapping registry redirection (Wine's get_mapped_section_key)"
        );
    }
    let name = file;
    let Some(file) = profile_file(file) else {
        set_last_error(5); // ERROR_ACCESS_DENIED (PROFILE_Open)
        return Err(());
    };
    let file = file.as_str();
    let data = match host::fs::read(super::resolve_path(file)) {
        Ok(d) => {
            set_last_error(0);
            d
        }
        Err(_) if name.eq_ignore_ascii_case("win.ini") => {
            crate::faked::faked!(
                "kernel32",
                "GetProfile*/GetPrivateProfile*(win.ini): there is no win.ini, read as one without the key"
            );
            set_last_error(0);
            return Ok(None);
        }
        Err(_) => {
            // CreateFileW's error: ERROR_PATH_NOT_FOUND when the directory is missing too.
            // (The Windows directory a bare name is in always exists on Windows.)
            let path = super::resolve_path(file);
            let dir_ok = file != name
                || std::path::Path::new(&path)
                    .parent()
                    .is_none_or(|d| d.as_os_str().is_empty() || host::fs::is_dir(d));
            set_last_error(if dir_ok { 2 } else { 3 });
            return Err(());
        }
    };
    // The file's ANSI code page (Windows-1252), so an A caller gets the file's bytes back
    // (issue 1089; Wine converts with the ANSI code page both ways). A UTF-8 file with its BOM
    // is decoded as UTF-8, as Wine's PROFILE_Load detects it.
    let text: String = match data.strip_prefix(b"\xef\xbb\xbf") {
        Some(utf8) => String::from_utf8_lossy(utf8).into_owned(),
        None => ansi_text(&data),
    };
    let mut in_app = false;
    for line in text.lines() {
        let line = line.trim();
        if let Some(sec) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            in_app = sec.trim().eq_ignore_ascii_case(app);
        } else if in_app
            && let Some((k, v)) = line.split_once('=')
            && k.trim().eq_ignore_ascii_case(key)
        {
            return Ok(Some(v.trim().to_string()));
        }
    }
    Ok(None)
}

/// Wine: dlls/kernel32/profile.c PROFILE_CopyEntry: the value copied into a buffer of `len`
/// units (at most len - 1 and a terminator), without a pair of matching surrounding quotes
/// (' or "): the opening one is skipped, the closing one dropped when the copy kept it.
pub(crate) fn profile_copy_entry(value: &str, len: usize) -> String {
    let units: Vec<char> = value.chars().collect();
    let mut v: &[char] = &units;
    let mut quoted = false;
    if let [q @ ('\'' | '"'), _, ..] = v
        && v.last() == Some(q)
    {
        quoted = true;
        v = v.get(1..).unwrap_or(&[]);
    }
    let n = v.len().min(len.saturating_sub(1));
    let mut out: Vec<char> = v.get(..n).unwrap_or(v).to_vec();
    if quoted && len >= v.len() {
        out.pop();
    }
    out.into_iter().collect()
}

/// GetPrivateProfileIntW's number. Wine: dlls/kernel32/profile.c GetPrivateProfileIntW: no
/// value or an empty one is the default; otherwise RtlUnicodeStringToInteger base 0
/// (dlls/ntdll/rtlstr.c): leading characters up to ' ' skipped, one sign, a 0b/0o/0x prefix,
/// then digits of the base until the first that isn't one (no digits: 0), wrapping in 32 bits.
pub(crate) fn profile_int(value: Option<&str>, default: i32) -> i32 {
    // Wine reads the value into a WCHAR buffer[30] (PROFILE_CopyEntry).
    let Some(v) = value
        .map(|v| profile_copy_entry(v, 30))
        .filter(|v| !v.is_empty())
    else {
        return default;
    };
    let mut s = v.trim_start_matches(|c: char| c <= ' ');
    let minus = s.starts_with('-');
    s = s
        .strip_prefix('-')
        .or_else(|| s.strip_prefix('+'))
        .unwrap_or(s);
    let mut base = 10;
    for (p, b) in [("0b", 2), ("0o", 8), ("0x", 16)] {
        if let Some(rest) = s.strip_prefix(p) {
            s = rest;
            base = b;
            break;
        }
    }
    let mut total: u32 = 0;
    for c in s.chars() {
        match c.to_digit(36).filter(|&d| d < base) {
            Some(d) => total = total.wrapping_mul(base).wrapping_add(d),
            None => break,
        }
    }
    (if minus { total.wrapping_neg() } else { total }) as i32
}

/// GetPrivateProfileStringA for one value (enumerating sections or keys with a null name gives
/// an empty list).
// Wine: dlls/kernel32/profile.c GetPrivateProfileStringA
#[win32_derive::dllexport]
pub fn GetPrivateProfileStringA(
    ctx: &mut Context,
    lpAppName: u32,
    lpKeyName: u32,
    lpDefault: u32,
    lpReturnedString: u32,
    nSize: u32,
    lpFileName: u32,
) -> u32 {
    // A NULL file name is win.ini (Wine: dlls/kernel32/profile.c PROFILE_Open, issue 1092).
    let file = if lpFileName == 0 {
        "win.ini".to_string()
    } else {
        ctx.memory.read_str(lpFileName).to_string()
    };
    private_profile_string(
        ctx,
        lpAppName,
        lpKeyName,
        lpDefault,
        lpReturnedString,
        nSize,
        &file,
    )
}

/// GetProfileStringA. Wine: dlls/kernel32/profile.c GetProfileStringA: GetPrivateProfileStringA
/// of win.ini.
// provenance: wine-informed dlls/kernel32/profile.c GetProfileStringA
#[win32_derive::dllexport]
pub fn GetProfileStringA(
    ctx: &mut Context,
    lpAppName: u32,
    lpKeyName: u32,
    lpDefault: u32,
    lpReturnedString: u32,
    nSize: u32,
) -> u32 {
    private_profile_string(
        ctx,
        lpAppName,
        lpKeyName,
        lpDefault,
        lpReturnedString,
        nSize,
        "win.ini",
    )
}

fn private_profile_string(
    ctx: &mut Context,
    lpAppName: u32,
    lpKeyName: u32,
    lpDefault: u32,
    lpReturnedString: u32,
    nSize: u32,
    file: &str,
) -> u32 {
    if nSize == 0 {
        return 0;
    }
    let file = file.to_string();
    let found = if lpAppName != 0 && lpKeyName != 0 {
        // (Decoded as the file is: the same code page.)
        let (app, key) = (
            ansi_text(&cstr_bytes(ctx, lpAppName)),
            ansi_text(&cstr_bytes(ctx, lpKeyName)),
        );
        let v = profile_lookup(&file, &app, &key);
        log::debug!("GetPrivateProfileString({file}, [{app}] {key}) = {v:?}");
        v
    } else {
        // Section or key lists: none, as an empty double-NUL-terminated list, cut to nSize
        // bytes (issue 1092: nSize 1 got 2).
        crate::faked::faked!(
            "kernel32",
            "GetPrivateProfileString with a NULL section or key: an empty list (Wine lists the file's sections or the section's keys)"
        );
        let n = nSize.min(2) as usize;
        match crate::guest::bytes_mut(&mut ctx.memory, lpReturnedString, n) {
            Some(b) => b.fill(0),
            None => crate::guest::bad_pointer("GetPrivateProfileStringA", lpReturnedString),
        }
        return 0;
    };
    // The default, decoded as the file is, without trailing spaces (the first character
    // stays) (issue 1088).
    let mut default: String = ansi_text(&cstr_bytes(ctx, lpDefault));
    while default.len() > 1 && default.ends_with(' ') {
        default.pop();
    }
    let len = nSize as usize;
    let out = match found {
        // An opened file: the value, or the default, through PROFILE_CopyEntry (a pair of
        // surrounding quotes dropped).
        Ok(v) => profile_copy_entry(v.as_deref().unwrap_or(&default), len),
        // A file that didn't open: the default as lstrcpyn copies it.
        Err(()) => default.chars().take(len.saturating_sub(1)).collect(),
    };
    // Back to the ANSI code page (a character it lacks, from a UTF-8 file, is '?').
    let mut bytes: Vec<u8> = out
        .encode_utf16()
        .map(|u| super::nls::unicode_to_cp1252(u).unwrap_or(b'?'))
        .collect();
    // At most nSize - 1 bytes and the NUL: a character outside the BMP is two UTF-16 units and
    // so two '?' bytes, which can outgrow the characters counted above. Wine:
    // dlls/kernel32/profile.c GetPrivateProfileStringA converts with WideCharToMultiByte into
    // len - 1 bytes (review of 4cb25af6).
    bytes.truncate(len.saturating_sub(1));
    // Wine: dlls/kernel32/profile.c GetPrivateProfileStringA stores the string (a bad pointer
    // faults: guest::bad_pointer, 0).
    if !crate::guest::write_cstr(&mut ctx.memory, lpReturnedString, &bytes) {
        crate::guest::bad_pointer("GetPrivateProfileStringA", lpReturnedString);
        return 0;
    }
    bytes.len() as u32
}

/// `bytes` in the ANSI code page (Windows-1252) as text.
pub(crate) fn ansi_text(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .iter()
        .map(|&b| super::nls::cp1252_to_unicode(b))
        .collect();
    String::from_utf16_lossy(&units)
}

/// The bytes of the NUL-terminated string at `addr` (none for NULL, or where memory ends).
fn cstr_bytes(ctx: &Context, addr: u32) -> Vec<u8> {
    let mut out = Vec::new();
    if addr == 0 {
        return out;
    }
    let mut at = addr;
    while let Some(&b) = crate::guest::bytes(&ctx.memory, at, 1).and_then(|s| s.first()) {
        if b == 0 {
            break;
        }
        out.push(b);
        at = at.wrapping_add(1);
    }
    out
}

/// GetPrivateProfileIntA. Wine: dlls/kernel32/profile.c GetPrivateProfileIntA
/// (GetPrivateProfileIntW): the value read as `profile_int` reads it.
#[win32_derive::dllexport]
pub fn GetPrivateProfileIntA(
    ctx: &mut Context,
    lpAppName: u32,
    lpKeyName: u32,
    nDefault: i32,
    lpFileName: u32,
) -> i32 {
    // A NULL file name is win.ini (Wine: PROFILE_Open), as for GetPrivateProfileStringA.
    let file = if lpFileName == 0 {
        "win.ini".to_string()
    } else {
        ctx.memory.read_str(lpFileName).to_string()
    };
    private_profile_int(ctx, lpAppName, lpKeyName, nDefault, &file)
}

/// Other programs aren't run: a failure (ERROR_FILE_NOT_FOUND, below 32).
#[win32_derive::dllexport]
pub fn WinExec(ctx: &mut Context, lpCmdLine: u32, _uCmdShow: u32) -> u32 {
    log::warn!("WinExec({:?}): not run", ctx.memory.read_str(lpCmdLine));
    2
}

/// A breakpoint with no debugger attached: logged, and execution goes on.
#[win32_derive::dllexport]
pub fn DebugBreak(_ctx: &mut Context) -> u32 {
    log::warn!("DebugBreak");
    0
}

/// There is no console input: no events.
// Wine: dlls/kernelbase/console.c ReadConsoleInputA
#[win32_derive::dllexport]
pub fn ReadConsoleInputA(
    ctx: &mut Context,
    _hConsoleInput: u32,
    _lpBuffer: u32,
    _nLength: u32,
    lpNumberOfEventsRead: u32,
) -> bool {
    if lpNumberOfEventsRead != 0 {
        ctx.memory.write::<u32>(lpNumberOfEventsRead, 0);
    }
    super::set_last_error(6); // ERROR_INVALID_HANDLE (Wine 12, no console)
    false
}

/// The program ends with a message (logged, as a crash is reported).
#[win32_derive::dllexport]
pub fn FatalAppExitA(ctx: &mut Context, _uAction: u32, lpMessageText: u32) -> u32 {
    let msg = if lpMessageText != 0 {
        ctx.memory.read_str(lpMessageText)
    } else {
        String::new()
    };
    log::error!("FatalAppExit: {msg}");
    crate::crash::report_exit(1);
    std::process::exit(1);
}
