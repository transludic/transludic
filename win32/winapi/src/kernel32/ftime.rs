//! File times (GetFileTime/SetFileTime). The host file system layer doesn't report times (the
//! web build's has none), so winapi keeps them: a file gets creation, access and write times
//! when the program creates it, its write and access times move when the program writes it,
//! and SetFileTime sets them. A file the program hasn't touched reports the time it was first
//! asked about, for all three (counted as faked).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// (creation, last access, last write) as FILETIMEs.
pub(crate) type Times = [u64; 3];

static TIMES: Mutex<Option<HashMap<PathBuf, Times>>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut HashMap<PathBuf, Times>) -> R) -> R {
    f(TIMES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(Default::default))
}

/// Now as a FILETIME (GetSystemTimeAsFileTime's clock).
pub(crate) fn now() -> u64 {
    let (ms, _) = host::wall_clock();
    ((ms / 1000.0 + 11_644_473_600.0) * 1e7) as u64
}

/// A change the program made to the file at `path` (FILE_NOTIFY_CHANGE_* kinds, as
/// change::notify gets them): a new file gets all three times; a write moves its write and
/// access times; a deleted one is forgotten.
pub(crate) fn changed(path: &Path, kind: u32) {
    use super::change::*;
    if kind & (FILE_NOTIFY_CHANGE_SIZE | FILE_NOTIFY_CHANGE_LAST_WRITE) != 0 {
        let t = now();
        // A known file (the usual case: each WriteFile) updates in place, without allocating.
        with(|m| match m.get_mut(path) {
            Some(e) => {
                e[1] = t;
                e[2] = t;
            }
            None => {
                m.insert(path.to_path_buf(), [t; 3]);
            }
        });
    } else if kind & FILE_NOTIFY_CHANGE_FILE_NAME != 0 {
        if host::fs::exists(path) && !host::fs::is_dir(path) {
            let t = now();
            with(|m| {
                m.entry(path.to_path_buf()).or_insert([t; 3]);
            });
        } else {
            with(|m| m.remove(path));
        }
    }
}

/// MoveFile: the times go with the file.
pub(crate) fn renamed(from: &Path, to: &Path) {
    with(|m| {
        if let Some(t) = m.remove(from) {
            m.insert(to.to_path_buf(), t);
        } else {
            m.remove(to);
        }
    });
}

/// The file's times (see the module comment for one the program hasn't touched).
pub(crate) fn get(path: &Path) -> Times {
    with(|m| {
        *m.entry(path.to_path_buf()).or_insert_with(|| {
            crate::faked::faked!(
                "kernel32",
                "file times: a file the program didn't create or write reports when it was first asked about"
            );
            [now(); 3]
        })
    })
}

/// SetFileTime: each given time replaces the file's; 0 or all ones leaves it as it was (Wine's
/// kernel32 tests file.c test_SetFileTime 6409-6417 for all ones).
// provenance: wine-informed dlls/kernelbase/file.c SetFileTime
pub(crate) fn set(path: &Path, new: [Option<u64>; 3]) {
    let mut t = get(path);
    for (slot, v) in t.iter_mut().zip(new) {
        if let Some(v) = v.filter(|&v| v != 0 && v != u64::MAX) {
            *slot = v;
        }
    }
    with(|m| m.insert(path.to_path_buf(), t));
}
