//! CreateFile share modes (issue 1387). Each file handle CreateFileA/W opens is recorded with
//! its data access and its share mode, by the file's name (its real host path, lower case: names
//! match whatever their case). A later open whose access an open handle doesn't share, or whose
//! share mode doesn't allow that handle's access, fails with ERROR_SHARING_VIOLATION before
//! anything is opened, created or truncated. The entry goes with the handle's last close.
//!
//! Wine: the share check is the server's (server/fd.c check_sharing); the rule is the one Wine's
//! kernel32 tests file.c is_sharing_compatible (2538-2556) states: only FILE_READ_DATA,
//! FILE_WRITE_DATA, FILE_APPEND_DATA, FILE_EXECUTE and DELETE count, generic rights mapped
//! (map_file_access), and an open with none of them shares everything.
//!
//! DeleteFile and MoveFile ask for DELETE: a handle that doesn't share it refuses them, and a
//! replacing MoveFileEx is refused over any open file (wide.rs; issue 3504). A file's mappings
//! and views refuse what k32file3.rs says. Each of these refusals is logged (refuse, below).
//!
//! Not enforced: a deleted file's name staying taken until its last handle closes (faked!,
//! wide.rs delete_file), opens that don't go through CreateFileA/W (msvcrt's _sopen opens host
//! files itself, faked! there), and other processes.

// provenance: wine-informed dlls/kernel32/tests/file.c is_sharing_compatible, server/fd.c check_sharing

use std::sync::Mutex;

const GENERIC_READ: u32 = 0x8000_0000;
const GENERIC_WRITE: u32 = 0x4000_0000;
const GENERIC_EXECUTE: u32 = 0x2000_0000;
const GENERIC_ALL: u32 = 0x1000_0000;
const FILE_READ_DATA: u32 = 0x1;
const FILE_WRITE_DATA: u32 = 0x2;
const FILE_APPEND_DATA: u32 = 0x4;
const FILE_EXECUTE: u32 = 0x20;
const DELETE: u32 = 0x1_0000;
const FILE_SHARE_READ: u32 = 1;
const FILE_SHARE_WRITE: u32 = 2;
const FILE_SHARE_DELETE: u32 = 4;
const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

struct Open {
    handle: u32,
    key: String,
    access: u32,
    share: u32,
}

static OPENS: Mutex<Vec<Open>> = Mutex::new(Vec::new());

/// The data access that sharing compares (generic rights mapped as Wine's server maps them:
/// FILE_GENERIC_READ/WRITE/EXECUTE, FILE_ALL_ACCESS).
fn data_access(access: u32) -> u32 {
    let mut a = access;
    if access & GENERIC_READ != 0 {
        a |= 0x12_0089; // FILE_GENERIC_READ
    }
    if access & GENERIC_WRITE != 0 {
        a |= 0x12_0116; // FILE_GENERIC_WRITE
    }
    if access & GENERIC_EXECUTE != 0 {
        a |= 0x12_00a0; // FILE_GENERIC_EXECUTE
    }
    if access & GENERIC_ALL != 0 {
        a |= 0x1f_01ff; // FILE_ALL_ACCESS
    }
    a & (FILE_READ_DATA | FILE_WRITE_DATA | FILE_APPEND_DATA | FILE_EXECUTE | DELETE)
}

/// Whether an open with data access `access` is allowed by share mode `share` of another.
fn allows(access: u32, share: u32) -> bool {
    !(access & (FILE_READ_DATA | FILE_EXECUTE) != 0 && share & FILE_SHARE_READ == 0
        || access & (FILE_WRITE_DATA | FILE_APPEND_DATA) != 0 && share & FILE_SHARE_WRITE == 0
        || access & DELETE != 0 && share & FILE_SHARE_DELETE == 0)
}

/// An open with neither data access shares everything (is_sharing_compatible).
fn effective(access: u32, share: u32) -> (u32, u32) {
    let a = data_access(access);
    (a, if a == 0 { SHARE_ALL } else { share })
}

/// The name files are matched by: `name`'s real host path, lower case.
pub(super) fn key(name: &str) -> String {
    key_of(&super::file::resolve_real(name))
}

/// The name a file at real host path `real` is matched by.
pub(super) fn key_of(real: &std::path::Path) -> String {
    real.to_string_lossy().to_lowercase()
}

/// Whether an open of `key` with `access` and `share` conflicts with an open handle. A handle
/// whose object has gone without a CloseHandle (msvcrt's _close of an _open_osfhandle
/// descriptor removes the object itself) no longer counts, and its entry goes.
pub(super) fn conflicts(key: &str, access: u32, share: u32) -> bool {
    let (a, s) = effective(access, share);
    let against: Vec<u32> = {
        let opens = OPENS.lock().unwrap_or_else(|e| e.into_inner());
        opens
            .iter()
            .filter(|o| o.key == key && (!allows(o.access, s) || !allows(a, o.share)))
            .map(|o| o.handle)
            .collect()
    };
    if against.is_empty() {
        return false;
    }
    // (kernel32's lock is taken with OPENS released.)
    let (live, gone): (Vec<u32>, Vec<u32>) = {
        let k = super::lock();
        against
            .into_iter()
            .partition(|&h| k.objects.object(crate::HANDLE::from_raw(h)).is_some())
    };
    for h in gone {
        forget(h);
    }
    !live.is_empty()
}

/// Whether `access` writes a file's data (FILE_WRITE_DATA, generic rights mapped).
pub(super) fn writes_data(access: u32) -> bool {
    data_access(access) & FILE_WRITE_DATA != 0
}

/// A refusal of this module's kind with its Windows error code, carried as a host error so
/// that callers go on as for any: io_error_code takes the code, msvcrt's errno the kind.
#[derive(Debug)]
pub(super) struct Refused(pub(super) u32);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "refused with Windows error {}", self.0)
    }
}

impl std::error::Error for Refused {}

/// Say which file is refused and why: programs ran without these refusals before (issue 3504).
pub(super) fn log_refusal(name: &str, code: u32, why: &str) {
    log::warn!("{name:?} refused with error {code}: {why}");
}

/// log_refusal, and the refusal as a host error.
pub(super) fn refuse(name: &str, code: u32, why: &str) -> std::io::Error {
    log_refusal(name, code, why);
    let kind = match code {
        3 => std::io::ErrorKind::NotFound, // ERROR_PATH_NOT_FOUND
        _ => std::io::ErrorKind::PermissionDenied,
    };
    std::io::Error::new(kind, Refused(code))
}

/// The file at host path `from` was renamed to `to`, or deleted (None). Its open handles, its
/// mappings and views follow it, and those of the files under a directory; the name is free.
pub(super) fn moved(from: &std::path::Path, to: Option<&std::path::Path>) {
    static DELETED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let from = key_of(from);
    let to = match to {
        Some(to) => key_of(to),
        None => {
            // A key no name has: the handles go on holding their own (deleted) file.
            let n = DELETED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            format!("{from}\0{n}")
        }
    };
    for open in OPENS.lock().unwrap_or_else(|e| e.into_inner()).iter_mut() {
        rekey(&mut open.key, &from, &to);
    }
    super::k32file3::moved_keys(&from, &to);
}

/// `key`, the name `from` or something under it, becomes the same under `to`.
pub(super) fn rekey(key: &mut String, from: &str, to: &str) {
    let Some(rest) = key.strip_prefix(from) else {
        return;
    };
    if rest.is_empty() || rest.starts_with(std::path::MAIN_SEPARATOR) {
        *key = format!("{to}{rest}");
    }
}

/// Record handle `handle`, opened on `key` with `access` and `share`.
pub(super) fn add(handle: u32, key: String, access: u32, share: u32) {
    let (access, share) = effective(access, share);
    OPENS.lock().unwrap_or_else(|e| e.into_inner()).push(Open {
        handle,
        key,
        access,
        share,
    });
}

/// Handle `handle`'s file closed (its last reference): its share entry goes.
pub(crate) fn forget(handle: u32) {
    let mut opens = OPENS.lock().unwrap_or_else(|e| e.into_inner());
    if !opens.is_empty() {
        opens.retain(|o| o.handle != handle);
    }
}

/// Whether a live handle open on guest file `name` doesn't share FILE_SHARE_DELETE (a delete or
/// rename Windows refuses).
pub(super) fn delete_unshared(name: &str) -> bool {
    held(name, |o| o.share & FILE_SHARE_DELETE == 0)
}

/// Whether a live handle is open on guest file `name`.
pub(super) fn is_open(name: &str) -> bool {
    held(name, |_| true)
}

/// Whether a live handle open on guest file `name` is one `which` picks.
fn held(name: &str, which: impl Fn(&Open) -> bool) -> bool {
    let holders: Vec<u32> = {
        let opens = OPENS.lock().unwrap_or_else(|e| e.into_inner());
        if opens.is_empty() {
            return false;
        }
        let key = key(name);
        opens
            .iter()
            .filter(|o| o.key == key && which(o))
            .map(|o| o.handle)
            .collect()
    };
    let k = super::lock();
    holders
        .iter()
        .any(|&h| k.objects.object(crate::HANDLE::from_raw(h)).is_some())
}

/// The key `handle` was recorded under (None: not a CreateFile handle share.rs records).
pub(super) fn key_for(handle: u32) -> Option<String> {
    let handle = crate::handle::key_of(handle);
    let opens = OPENS.lock().unwrap_or_else(|e| e.into_inner());
    opens
        .iter()
        .find(|o| o.handle == handle)
        .map(|o| o.key.clone())
}

/// Whether `handle` is a CreateFile handle share.rs records.
pub(super) fn recorded(handle: u32) -> bool {
    let handle = crate::handle::key_of(handle);
    let opens = OPENS.lock().unwrap_or_else(|e| e.into_inner());
    !opens.is_empty() && opens.iter().any(|o| o.handle == handle)
}

/// From the share check through publication (or rollback), a second CreateFile of this
/// name must wait. Otherwise two exclusive opens could both pass, or a denied open could
/// truncate the file. Only the name is reserved across a host call, never a mutex guard.
pub(super) struct Opening(String);

struct OpeningTable {
    names: Mutex<Vec<(String, bool)>>,
    cv: std::sync::Condvar,
}

static OPENING: OpeningTable = OpeningTable {
    names: Mutex::new(Vec::new()),
    cv: std::sync::Condvar::new(),
};

#[cfg(test)]
pub(super) fn test_key(name: &str) -> String {
    key(name)
}

#[cfg(test)]
pub(super) static TEST_WAIT_OPEN_HOOK: std::sync::Mutex<Option<Box<dyn FnMut() + Send>>> =
    std::sync::Mutex::new(None);

pub(super) fn wait_open_clear(k: &str) {
    let mut pending = OPENING.names.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let mut found = false;
        for (n, waiting) in pending.iter_mut() {
            if n == k {
                *waiting = true;
                found = true;
            }
        }
        if !found {
            break;
        }
        #[cfg(test)]
        if let Some(cb) = TEST_WAIT_OPEN_HOOK
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            cb();
        }
        pending = OPENING.cv.wait(pending).unwrap_or_else(|e| e.into_inner());
    }
}

pub(super) fn begin_open(name: &str) -> Option<Opening> {
    if !crate::gil::parallel() || !crate::gil::threaded() {
        return None;
    }
    loop {
        // Re-resolve after any wait, e.g. for a case-insensitive match just created.
        let k = key(name);
        let busy = {
            let mut pending = OPENING.names.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((_, waiting)) = pending.iter_mut().find(|(n, _)| *n == k) {
                *waiting = true;
                true
            } else {
                pending.push((k.clone(), false));
                false
            }
        };
        if !busy {
            return Some(Opening(k));
        }
        if crate::gil::holding_gil() {
            crate::gil::blocking(|| wait_open_clear(&k));
        } else {
            wait_open_clear(&k);
        }
    }
}

impl Drop for Opening {
    fn drop(&mut self) {
        let mut pending = OPENING.names.lock().unwrap_or_else(|e| e.into_inner());
        let mut wake = false;
        pending.retain(|(k, waiting)| {
            if *k == self.0 {
                wake = *waiting;
                false
            } else {
                true
            }
        });
        drop(pending);
        if wake {
            OPENING.cv.notify_all();
        }
    }
}
