//! Directory change notifications (FindFirstChangeNotification and friends).
//!
//! A notification handle is a manual-reset event that winapi's own file operations signal: a
//! program here is the only writer of its files, so the changes it can be told about are its own
//! (CreateFile, WriteFile, SetEndOfFile, DeleteFile, MoveFile, Create/RemoveDirectory,
//! SetFileAttributes). Changes made on the host behind the program's back aren't seen (counted
//! as faked on the first notification created).

#![allow(non_snake_case)]

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use runtime::Context;

use crate::Ptr;

pub const FILE_NOTIFY_CHANGE_FILE_NAME: u32 = 0x1;
pub const FILE_NOTIFY_CHANGE_DIR_NAME: u32 = 0x2;
pub const FILE_NOTIFY_CHANGE_ATTRIBUTES: u32 = 0x4;
pub const FILE_NOTIFY_CHANGE_SIZE: u32 = 0x8;
pub const FILE_NOTIFY_CHANGE_LAST_WRITE: u32 = 0x10;

struct Watch {
    /// The notification's own number in kernel32's table (event.rs `event_object`).
    event: u32,
    dir: PathBuf,
    subtree: bool,
    filter: u32,
    /// A request is outstanding (FindFirst, or FindNext with nothing pending): the next change
    /// completes it and signals the event.
    armed: bool,
    /// A change came while no request was outstanding: kept for the next FindNext, which it
    /// completes at once (Microsoft's FindNextChangeNotification docs; Wine's server queues it).
    pending: bool,
}

/// A change for `w`: complete its outstanding request (its event to signal), else keep it
/// pending.
fn changed(w: &mut Watch) -> Option<u32> {
    if w.armed {
        w.armed = false;
        Some(w.event)
    } else {
        w.pending = true;
        None
    }
}

static WATCHES: Mutex<Vec<Watch>> = Mutex::new(Vec::new());
/// Whether any watch exists: the file operations' check is one load when none does.
static ANY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn watches() -> std::sync::MutexGuard<'static, Vec<Watch>> {
    WATCHES.lock().unwrap_or_else(|e| e.into_inner())
}

/// A change of `kind` (FILE_NOTIFY_CHANGE_*) the program made to the host path `path`: signal
/// the watches on its directory (or, watching a subtree, on any directory above it).
pub(crate) fn notify(path: &Path, kind: u32) {
    // The file times winapi keeps follow the same changes.
    super::ftime::changed(path, kind);
    // ReadDirectoryChangesW's watches queue it as a record (dirchanges.rs).
    super::dirchanges::record(path, kind);
    signal_watches(path, kind);
}

/// A rename of `src` to `dst` (a change of `kind`): as notify of each, but ReadDirectoryChangesW
/// gets a rename (dirchanges::record_move) rather than a removal and an addition.
pub(crate) fn notify_moved(src: &Path, dst: &Path, kind: u32) {
    super::ftime::changed(src, kind);
    super::ftime::changed(dst, kind);
    super::dirchanges::record_move(src, dst, kind);
    signal_watches(src, kind);
    signal_watches(dst, kind);
}

/// notify's part for FindFirstChangeNotification's watches.
fn signal_watches(path: &Path, kind: u32) {
    if !ANY.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let Some(parent) = path.parent() else {
        return;
    };
    let hits: Vec<u32> = watches()
        .iter_mut()
        .filter(|w| w.filter & kind != 0)
        .filter(|w| parent == w.dir || (w.subtree && parent.starts_with(&w.dir)))
        .filter_map(changed)
        .collect();
    for e in hits {
        super::event::signal_event_object(e);
    }
}

/// The directory `path` was removed: besides its parent's watches (notify), Windows signals a
/// FILE_NOTIFY_CHANGE_DIR_NAME watch on the removed directory itself (kernel32 tests change.c
/// 159-164: a todo_wine check, so Wine doesn't, but Windows passes it).
pub(crate) fn removed_dir(path: &Path) {
    notify(path, FILE_NOTIFY_CHANGE_DIR_NAME);
    if !ANY.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let hits: Vec<u32> = watches()
        .iter_mut()
        .filter(|w| w.filter & FILE_NOTIFY_CHANGE_DIR_NAME != 0 && w.dir == path)
        .filter_map(changed)
        .collect();
    for e in hits {
        super::event::signal_event_object(e);
    }
}

/// FindFirstChangeNotification of a Windows path.
// provenance: wine-informed dlls/kernelbase/file.c FindFirstChangeNotificationW
fn first(ctx: &mut Context, name: Option<String>, subtree: bool, filter: u32) -> u32 {
    // Wine: a NULL path doesn't convert to an NT path: ERROR_PATH_NOT_FOUND; the open of a file
    // (FILE_DIRECTORY_FILE) is ERROR_DIRECTORY; a missing one ERROR_FILE_NOT_FOUND, or
    // ERROR_PATH_NOT_FOUND when its directory is missing too (kernel32 tests change.c 99-139).
    let Some(name) = name else {
        super::set_last_error(3); // ERROR_PATH_NOT_FOUND
        return u32::MAX;
    };
    let dir = super::file::resolve_real(&name);
    if !super::file::is_merged_dir(&dir) {
        let attrs = super::wide::file_attributes(&name);
        if attrs != super::wide::INVALID_FILE_ATTRIBUTES {
            super::set_last_error(267); // ERROR_DIRECTORY
        } // else file_attributes set ERROR_FILE_NOT_FOUND / ERROR_PATH_NOT_FOUND
        return u32::MAX;
    }
    if !ANY.swap(true, std::sync::atomic::Ordering::Relaxed) {
        crate::faked::faked!(
            "kernel32",
            "FindFirstChangeNotification: only the program's own file operations are seen"
        );
    }
    let event = super::CreateEventA(ctx, Ptr::new(0), true, false, Ptr::new(0)).to_raw();
    watches().push(Watch {
        event,
        dir,
        subtree,
        filter,
        armed: true,
        pending: false,
    });
    event
}

// Wine: dlls/kernelbase/file.c FindFirstChangeNotificationA
#[win32_derive::dllexport]
pub fn FindFirstChangeNotificationA(
    ctx: &mut Context,
    lpPathName: u32,
    bWatchSubtree: bool,
    dwNotifyFilter: u32,
) -> u32 {
    let name = (lpPathName != 0).then(|| ctx.memory.read_str(lpPathName).to_string());
    first(ctx, name, bWatchSubtree, dwNotifyFilter)
}

// Wine: dlls/kernelbase/file.c FindFirstChangeNotificationW
#[win32_derive::dllexport]
pub fn FindFirstChangeNotificationW(
    ctx: &mut Context,
    lpPathName: u32,
    bWatchSubtree: bool,
    dwNotifyFilter: u32,
) -> u32 {
    let name = (lpPathName != 0).then(|| ctx.memory.read_wstr(lpPathName).to_string_lossy());
    first(ctx, name, bWatchSubtree, dwNotifyFilter)
}

/// FindNextChangeNotification: wait for the next change (the handle unsignaled and a request
/// outstanding again), unless one came since the last request completed: then the handle stays
/// signaled, that change satisfying the next wait (Microsoft's FindNextChangeNotification docs).
/// A handle that isn't a notification is ERROR_INVALID_HANDLE.
// provenance: wine-informed dlls/kernelbase/file.c FindNextChangeNotification
// Wine: dlls/kernelbase/file.c FindNextChangeNotification
#[win32_derive::dllexport]
pub fn FindNextChangeNotification(ctx: &mut Context, hChangeHandle: u32) -> bool {
    let event = super::event::event_object(hChangeHandle);
    let pending = {
        let mut w = watches();
        let Some(w) = w.iter_mut().find(|w| w.event == event) else {
            drop(w);
            super::set_last_error(6); // ERROR_INVALID_HANDLE
            return false;
        };
        let pending = std::mem::take(&mut w.pending);
        w.armed = !pending;
        pending
    };
    if pending {
        // The pending change completes the new request: the event is (still) signaled.
        super::event::signal_event_object(event);
        true
    } else {
        super::ResetEvent(ctx, crate::HANDLE::from_raw(hChangeHandle))
    }
}

/// FindCloseChangeNotification: CloseHandle of the notification (Wine); a handle that isn't
/// one is ERROR_INVALID_HANDLE.
// provenance: wine-informed dlls/kernelbase/file.c FindCloseChangeNotification
// Wine: dlls/kernelbase/file.c FindCloseChangeNotification
#[win32_derive::dllexport]
pub fn FindCloseChangeNotification(ctx: &mut Context, hChangeHandle: u32) -> bool {
    let event = super::event::event_object(hChangeHandle);
    if !watches().iter().any(|w| w.event == event) {
        super::set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    }
    if !super::CloseHandle(ctx, crate::HANDLE::from_raw(hChangeHandle)) {
        return false;
    }
    // The watch goes with the notification's last handle.
    let gone = super::lock()
        .objects
        .object(crate::HANDLE::from_raw(event))
        .is_none();
    if gone {
        let mut w = watches();
        w.retain(|w| w.event != event);
        if w.is_empty() {
            ANY.store(false, std::sync::atomic::Ordering::Relaxed);
        }
    }
    true
}
