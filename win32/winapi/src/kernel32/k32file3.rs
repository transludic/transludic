//! CreateFile's refusals of a name by its shape, before anything is looked up or made:
//! a colon inside a directory part of the path, and a trailing separator on a directory opened
//! as a file or on a file being created (kernel32 tests file.c test_CreateFileA 1282-1412,
//! _lcreat of "testfi/" 435-439).
// provenance: wine-informed dlls/kernelbase/file.c CreateFileW, dlls/ntdll/unix/file.c
// lookup_unix_name

/// ERROR_INVALID_NAME for a name with a ':' in a directory component past its drive
/// ("C:c:\windows" is "c:\windows" under C:'s current directory, whose "c:" component can't
/// name a directory). Windows' result (kernel32 tests file.c test_CreateFileA, the "c:c:\\windows"
/// row: ERROR_INVALID_NAME); Wine's name lookup has no such check and answers
/// ERROR_PATH_NOT_FOUND there (todo_wine), so Windows is followed. A colon in the last
/// component (a stream name) is left to the open.
// Wine: dlls/ntdll/unix/file.c lookup_unix_name (INVALID_NT_CHARS only; the ':' row is todo_wine)
pub(super) fn name_refusal(name: &str) -> Option<u32> {
    let b = name.as_bytes();
    let sep = |c: u8| c == b'\\' || c == b'/';
    let bare = if b.len() >= 4
        && b.first().copied().is_some_and(sep)
        && b.get(3).copied().is_some_and(sep)
        && ((b.get(1).copied().is_some_and(sep) && matches!(b.get(2), Some(b'?' | b'.')))
            || (b.get(1) == Some(&b'?') && b.get(2) == Some(&b'?')))
    {
        name.get(4..).unwrap_or("")
    } else {
        name
    };
    let rest = match bare.as_bytes() {
        [d, b':', ..] if d.is_ascii_alphabetic() => bare.get(2..).unwrap_or(""),
        _ => bare,
    };
    let mut parts: Vec<&str> = rest.split(['\\', '/']).collect();
    parts.pop();
    parts.iter().any(|p| p.contains(':')).then_some(123) // ERROR_INVALID_NAME
}

/// ERROR_PATH_NOT_FOUND for a name ending in '\' or '/' that CreateFile can't open as given:
/// - an existing directory opened without FILE_FLAG_BACKUP_SEMANTICS: ntdll's STATUS_FILE_IS_A_DIRECTORY, which
///   kernelbase's CreateFileW turns into ERROR_PATH_NOT_FOUND for a name with a trailing
///   backslash (ERROR_ACCESS_DENIED without one: open_directory);
/// - anything else being created (CREATE_NEW, CREATE_ALWAYS, OPEN_ALWAYS): the host's open of
///   "name/" with O_CREAT fails (EISDIR, ENOTDIR for an existing file), the same answer.
///
/// Opening an existing non-directory name with a trailing separator is left to the open.
// Wine: dlls/kernelbase/file.c CreateFileW (`status == STATUS_FILE_IS_A_DIRECTORY && name ends
// in '\\'` -> ERROR_PATH_NOT_FOUND); dlls/ntdll/unix/file.c lookup_unix_name keeps the
// trailing '/' on a name to create
pub(super) fn trailing_separator_refusal(
    name: &str,
    is_dir: bool,
    creates: bool,
    backup_semantics: bool,
) -> Option<u32> {
    if !name.ends_with(['\\', '/']) {
        return None;
    }
    // A directory asked to be created is left to open_directory (CREATE_NEW: ERROR_FILE_EXISTS
    // from STATUS_OBJECT_NAME_COLLISION first).
    let refuse = if is_dir {
        !backup_semantics && !creates
    } else {
        creates
    };
    refuse.then_some(3) // ERROR_PATH_NOT_FOUND
}

/// Where `name`'s DOS device name is, as RtlIsDosDeviceName_U finds it: (byte offset, length)
/// of "CON", "PRN", "AUX", "NUL", "COM1"-"COM9", "LPT1"-"LPT9", "CONIN$" or "CONOUT$" as the
/// last component, an extension, a ':' and trailing spaces allowed after it ("C:\nul",
/// "lpt1.txt", "nul :"); "\\.\CON" too. None for anything else, a UNC or other "\\" name included.
// Wine: dlls/ntdll/path.c RtlIsDosDeviceName_U (behaviour; our own structure)
pub(super) fn dos_device(name: &str) -> Option<(usize, usize)> {
    let b = name.as_bytes();
    let sep = |c: u8| c == b'\\' || c == b'/';
    if b.len() >= 2 && b.first().copied().is_some_and(sep) && b.get(1).copied().is_some_and(sep) {
        return name.eq_ignore_ascii_case("\\\\.\\CON").then_some((4, 3));
    }
    let skip = match b {
        [d, b':', ..] if d.is_ascii_alphabetic() => 2,
        _ => 0,
    };
    let start = b
        .iter()
        .enumerate()
        .skip(skip)
        .filter(|&(_, &c)| sep(c))
        .map(|(i, _)| i.saturating_add(1))
        .last()
        .unwrap_or(skip);
    let tail = name.get(start..)?;
    let base = tail
        .split(['.', ':'])
        .next()
        .unwrap_or("")
        .trim_end_matches(' ');
    let up = base.to_ascii_uppercase();
    let device = match up.len() {
        3 => matches!(up.as_str(), "AUX" | "CON" | "NUL" | "PRN"),
        4 => {
            (up.starts_with("COM") || up.starts_with("LPT"))
                && matches!(up.as_bytes().get(3), Some(b'1'..=b'9'))
        }
        6 => up == "CONIN$",
        7 => up == "CONOUT$",
        _ => false,
    };
    device.then_some((start, base.len()))
}

/// FindFirstFile of a DOS device name ("C:\nul", "lpt1"): one entry, the device's name as the
/// path spells it, FILE_ATTRIBUTE_ARCHIVE, size and times 0, and nothing after it
/// (FindNextFile: ERROR_NO_MORE_FILES). The directory before the name must exist
/// (ERROR_PATH_NOT_FOUND). None: `pattern` doesn't name a device.
// Wine: dlls/kernelbase/file.c FindFirstFileExW (`!mask && RtlIsDosDeviceName_U`: "we still need
// to check that the directory can be opened"; the entry it fills); kernel32 tests file.c
// test_FindFirstFileA 2870-2909
pub(super) fn device_entries(pattern: &str) -> Option<Vec<super::file::FindEntry>> {
    let (start, len) = dos_device(pattern)?;
    let dir = pattern.get(..start).unwrap_or("");
    if !dir.is_empty() && !super::file::is_merged_dir(&super::file::resolve_real(dir)) {
        super::set_last_error(3); // ERROR_PATH_NOT_FOUND
        return Some(Vec::new());
    }
    let name = pattern.get(start..start.saturating_add(len))?.to_string();
    Some(vec![super::file::FindEntry {
        name,
        size: 0,
        is_dir: false,
        times: [0; 3],
        alt: String::new(),
    }])
}

/// FindFirstFile's error when nothing is listed: ERROR_FILE_NOT_FOUND in a directory that
/// exists, ERROR_DIRECTORY when the "directory" is a file, ERROR_PATH_NOT_FOUND when it is
/// missing ("C:\foo\bar.txt", "C:\foo\*.*", "C:\foo\" with no C:\foo: Windows' results; Wine
/// answers ERROR_FILE_NOT_FOUND for the last, todo_wine).
// Wine: dlls/kernelbase/file.c FindFirstFileExW (NtOpenFile of the directory first:
// STATUS_OBJECT_NAME_NOT_FOUND -> ERROR_PATH_NOT_FOUND, STATUS_NOT_A_DIRECTORY ->
// ERROR_DIRECTORY); kernel32 tests file.c test_FindFirstFileA 2812-2868
pub(super) fn empty_find_error(dir: &std::path::Path) -> u32 {
    if super::file::is_merged_dir(dir) {
        2 // ERROR_FILE_NOT_FOUND
    } else if host::fs::exists(dir) {
        267 // ERROR_DIRECTORY
    } else {
        3 // ERROR_PATH_NOT_FOUND
    }
}

/// Files with a live file mapping or view, by share.rs's key: (key, holders). A mapping holds
/// its file from CreateFileMapping until its last handle closes; a view holds it until
/// UnmapViewOfFile, after the mapping's handles are closed too.
static MAPPED: std::sync::Mutex<Vec<(String, u32)>> = std::sync::Mutex::new(Vec::new());
/// The holders: a mapping by its handle, a view by its address (whose file's key each holds).
static HOLDERS: std::sync::Mutex<Vec<(Holder, String)>> = std::sync::Mutex::new(Vec::new());

#[derive(PartialEq, Clone, Copy)]
enum Holder {
    Mapping(u32),
    View(u32),
}

fn hold(holder: Holder, key: String) {
    {
        let mut m = MAPPED.lock().unwrap_or_else(|e| e.into_inner());
        match m.iter_mut().find(|(k, _)| *k == key) {
            Some((_, n)) => *n = n.saturating_add(1),
            None => m.push((key.clone(), 1)),
        }
    }
    HOLDERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((holder, key));
}

fn release(holder: Holder) {
    let mut key = None;
    HOLDERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|(x, k)| {
            let this = key.is_none() && *x == holder;
            if this {
                key = Some(k.clone());
            }
            !this
        });
    let Some(key) = key else {
        return;
    };
    let mut m = MAPPED.lock().unwrap_or_else(|e| e.into_inner());
    for (k, n) in m.iter_mut() {
        if *k == key {
            *n = n.saturating_sub(1);
        }
    }
    m.retain(|(_, n)| *n > 0);
}

/// CreateFileMapping made mapping `mapping` of file handle `file`.
pub(super) fn mapping_made(mapping: u32, file: u32) {
    if let Some(key) = super::share::key_for(file) {
        hold(Holder::Mapping(mapping), key);
    }
}

/// Mapping `mapping`'s last handle closed.
pub(super) fn mapping_closed(mapping: u32) {
    release(Holder::Mapping(mapping));
}

/// MapViewOfFile mapped a view at `addr` of mapping `mapping`.
pub(super) fn view_mapped(mapping: u32, addr: u32) {
    let key = HOLDERS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .find(|(h, _)| *h == Holder::Mapping(mapping))
        .map(|(_, k)| k.clone());
    if let Some(key) = key {
        hold(Holder::View(addr), key);
    }
}

/// The view at `addr` unmapped.
pub(super) fn view_unmapped(addr: u32) {
    release(Holder::View(addr));
}

/// Whether any live file mapping or view currently holds `key` (share.rs key).
pub(super) fn is_mapped_key(key: &str) -> bool {
    let m = MAPPED.lock().unwrap_or_else(|e| e.into_inner());
    m.iter().any(|(k, _)| k == key)
}

/// ERROR_USER_MAPPED_FILE for SetEndOfFile shrinking (`new_len` below `len`) a file that a
/// mapping or a view still holds; growing it, or setting the size it has, is allowed.
// Wine: server/fd.c set_fd_eof (`eof < st.st_size` with an fd of the inode holding
// FILE_MAPPING_ACCESS: STATUS_USER_MAPPED_FILE); kernel32 tests file.c test_eof 6715-6790
pub(super) fn shrink_refusal(file: u32, len: u64, new_len: u64) -> Option<u32> {
    if new_len >= len {
        return None;
    }
    let key = super::share::key_for(file)?;
    is_mapped_key(&key).then_some(1224) // ERROR_USER_MAPPED_FILE
}
