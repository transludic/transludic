//! ReadDirectoryChangesW: the changes under a directory handle, as FILE_NOTIFY_INFORMATION
//! records.
//!
//! As with FindFirstChangeNotification (change.rs), the changes seen are the program's own file
//! operations: change::notify hands each one to `record`, which queues it on every watch it
//! concerns. A watch is made by the first ReadDirectoryChangesW on a directory handle and keeps
//! that call's filter and subtree flag; later calls only queue another request (Wine's server
//! assigns them once). Changes made while no request is outstanding stay queued for the next
//! call, which then completes at once.
//!
//! `record` has no guest memory to write a request's buffer and OVERLAPPED with, so it only
//! queues; `deliver` completes requests and is called by the file operations that change names
//! (CreateFile, Create/RemoveDirectory, DeleteFile, MoveFile, CopyFile, SetFileAttributes,
//! WriteFile, SetEndOfFile) just after they change something, and by ReadDirectoryChangesW
//! itself. So a request is complete, its buffer written and its event set or completion routine
//! queued, before the call that made the change returns.
// provenance: wine-informed dlls/kernelbase/file.c ReadDirectoryChangesW; dlls/ntdll/unix/file.c
// NtNotifyChangeDirectoryFile, read_changes_apc; server/change.c read_directory_changes

#![allow(non_snake_case)]

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use runtime::Context;

use crate::{HANDLE, Ptr};

use super::change::{FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME};
use super::overlapped::Overlapped;

/// Wine: dlls/ntdll/unix/file.c FILE_NOTIFY_ALL (every FILE_NOTIFY_CHANGE_* bit).
const FILE_NOTIFY_ALL: u32 = 0x17f;
pub const FILE_ACTION_ADDED: u32 = 1;
pub const FILE_ACTION_REMOVED: u32 = 2;
pub const FILE_ACTION_MODIFIED: u32 = 3;
pub const FILE_ACTION_RENAMED_OLD_NAME: u32 = 4;
pub const FILE_ACTION_RENAMED_NEW_NAME: u32 = 5;
const STATUS_PENDING: u32 = 0x103;
const STATUS_NOTIFY_CLEANUP: u32 = 0x10b;
const STATUS_NOTIFY_ENUM_DIR: u32 = 0x10c;
const STATUS_CANCELLED: u32 = 0xc000_0120;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;
/// Changes kept for a watch with no request outstanding; past it the next request reports
/// STATUS_NOTIFY_ENUM_DIR ("too many changes: enumerate the directory"), as Windows does once
/// its buffer for the handle fills.
const MAX_QUEUED: usize = 4096;

/// An outstanding ReadDirectoryChangesW.
struct Request {
    buffer: u32,
    len: u32,
    /// The program's OVERLAPPED; 0 for a call without one (it waits on `event` itself).
    ov: u32,
    /// The event to set on completion: the OVERLAPPED's hEvent (as event.rs `event_object` gives
    /// it, so that it is set too when only a duplicate is left), or the waiting call's own.
    event: u32,
    /// The completion routine (an APC to `thread_id`); with one, `event` isn't used.
    routine: u32,
    thread_id: u32,
}

struct Watch {
    handle: u32,
    dir: PathBuf,
    subtree: bool,
    filter: u32,
    /// Latched on the first ReadDirectoryChangesW on this handle (Wine: server/change.c
    /// read_directory_changes): false when the first call passed no buffer (NULL or length 0),
    /// so later calls on the same handle also complete with STATUS_NOTIFY_ENUM_DIR and 0 bytes.
    want_data: bool,
    /// (FILE_ACTION_*, name relative to `dir` with backslashes).
    changes: Vec<(u32, String)>,
    overflowed: bool,
    requests: VecDeque<Request>,
}

static WATCHES: Mutex<Vec<Watch>> = Mutex::new(Vec::new());
/// Whether any watch exists: `record` and `deliver` are one load when none does.
static ANY: AtomicBool = AtomicBool::new(false);
/// Results of completed calls without an OVERLAPPED, by their event: (status, bytes).
static SYNC_RESULTS: Mutex<Vec<(u32, u32, u32)>> = Mutex::new(Vec::new());

/// OVERLAPPEDs of requests taken off their watch whose IO_STATUS_BLOCK isn't written yet: still
/// pending for a thread that looks meanwhile (threads run at once). Added under `watches`.
static COMPLETING: Mutex<Vec<u32>> = Mutex::new(Vec::new());

fn completing() -> std::sync::MutexGuard<'static, Vec<u32>> {
    COMPLETING.lock().unwrap_or_else(|e| e.into_inner())
}

/// The request with OVERLAPPED `ov` is about to get its result (a LockFileEx's too: file.rs).
pub(super) fn result_comes(ov: u32) {
    completing().push(ov);
}

/// It has its result.
pub(super) fn result_written(ov: u32) {
    // (One entry: another request may use the same OVERLAPPED.)
    let mut gone = false;
    completing().retain(|&o| {
        gone || o != ov || {
            gone = true;
            false
        }
    });
}

/// Whether any watch exists (tests: the flag goes with the last watch).
#[cfg(test)]
pub(super) fn any_watch() -> bool {
    ANY.load(Ordering::Relaxed)
}

fn watches() -> std::sync::MutexGuard<'static, Vec<Watch>> {
    WATCHES.lock().unwrap_or_else(|e| e.into_inner())
}

/// `path` relative to `dir`, the way Windows names it in a record ("hoo\ga").
fn relative(path: &Path, dir: &Path) -> Option<String> {
    let rel = path.strip_prefix(dir).ok()?;
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    (!parts.is_empty()).then(|| parts.join("\\"))
}

fn push(w: &mut Watch, action: u32, name: String) {
    if w.changes.len() >= MAX_QUEUED {
        w.overflowed = true;
        w.changes.clear();
    } else if !w.overflowed {
        w.changes.push((action, name));
    }
}

/// Watches that `path` (a change of `kind`) concerns: its directory, or one above it for a
/// subtree watch.
fn concerns(w: &Watch, path: &Path, kind: u32) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    w.filter & kind != 0 && (parent == w.dir || (w.subtree && parent.starts_with(&w.dir)))
}

/// A change of `kind` (FILE_NOTIFY_CHANGE_*) to host path `path`, from change::notify. A name
/// change is an addition when the path exists now and a removal when it doesn't; any other
/// change is a modification.
pub(crate) fn record(path: &Path, kind: u32) {
    if !ANY.load(Ordering::Relaxed) {
        return;
    }
    let action = if kind & (FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME) != 0 {
        if host::fs::exists(path) {
            FILE_ACTION_ADDED
        } else {
            FILE_ACTION_REMOVED
        }
    } else {
        FILE_ACTION_MODIFIED
    };
    for w in watches().iter_mut().filter(|w| concerns(w, path, kind)) {
        if let Some(name) = relative(path, &w.dir) {
            push(w, action, name);
        }
    }
}

/// A rename of `src` to `dst` (a change of `kind`), from change::notify_moved. Within one watched
/// directory it is a RENAMED_OLD_NAME, RENAMED_NEW_NAME pair (kernel32 tests change.c 932-948:
/// Windows passes it, Wine's is a todo_wine); across directories a removal from one and an
/// addition to the other.
pub(crate) fn record_move(src: &Path, dst: &Path, kind: u32) {
    if !ANY.load(Ordering::Relaxed) {
        return;
    }
    for w in watches().iter_mut() {
        let old = concerns(w, src, kind)
            .then(|| relative(src, &w.dir))
            .flatten();
        let new = concerns(w, dst, kind)
            .then(|| relative(dst, &w.dir))
            .flatten();
        match (old, new) {
            (Some(old), Some(new)) => {
                push(w, FILE_ACTION_RENAMED_OLD_NAME, old);
                push(w, FILE_ACTION_RENAMED_NEW_NAME, new);
            }
            (Some(old), None) => push(w, FILE_ACTION_REMOVED, old),
            (None, Some(new)) => push(w, FILE_ACTION_ADDED, new),
            (None, None) => {}
        }
    }
}

/// The directory handle `handle` closed: its watch goes, and requests still outstanding complete
/// with STATUS_NOTIFY_CLEANUP and no data, as Windows completes them. Wine differs: closing the
/// handle ends the requests' asyncs with STATUS_HANDLES_CLOSED (server/async.c 280). A call
/// without an OVERLAPPED waiting on another thread wakes. CloseHandle calls this before
/// iocb::forget, so an associated completion port or bound callback still gets the completion.
pub(crate) fn forget(ctx: &mut Context, handle: u32) {
    if !ANY.load(Ordering::Relaxed) {
        return;
    }
    let mut ended = Vec::new();
    {
        let mut ws = watches();
        ws.retain_mut(|w| {
            if w.handle != handle {
                return true;
            }
            completing().extend(w.requests.iter().map(|r| r.ov).filter(|&ov| ov != 0));
            ended.extend(w.requests.drain(..));
            false
        });
        if ws.is_empty() {
            ANY.store(false, Ordering::Relaxed);
        }
    }
    for req in ended {
        finish(ctx, handle, req, STATUS_NOTIFY_CLEANUP, 0);
    }
}

/// Cancel `handle`'s outstanding requests: those of thread `thread` (CancelIo), or of any
/// thread (CancelIoEx), and only the one with OVERLAPPED `ov` when given. Each completes with
/// STATUS_CANCELLED and no data. The number cancelled.
// Wine: server/async.c cancel_async (async_terminate STATUS_CANCELLED); ntdll/tests/change.c
// 283-310 (both requests STATUS_CANCELLED, Information 0).
pub(crate) fn cancel(
    ctx: &mut Context,
    handle: u32,
    thread: Option<u32>,
    ov: Option<u32>,
) -> usize {
    let handle = crate::handle::key_of(handle);
    if !ANY.load(Ordering::Relaxed) {
        return 0;
    }
    let mut ended = Vec::new();
    for w in watches().iter_mut().filter(|w| w.handle == handle) {
        let (gone, kept) = std::mem::take(&mut w.requests)
            .into_iter()
            .partition::<VecDeque<_>, _>(|r: &Request| {
                thread.is_none_or(|t| r.thread_id == t) && ov.is_none_or(|o| o != 0 && r.ov == o)
            });
        completing().extend(gone.iter().map(|r| r.ov).filter(|&ov| ov != 0));
        w.requests = kept;
        ended.extend(gone);
    }
    let n = ended.len();
    for req in ended {
        finish(ctx, handle, req, STATUS_CANCELLED, 0);
    }
    n
}

/// Whether a request with OVERLAPPED `ov` is outstanding (GetOverlappedResult waits for it).
pub(crate) fn is_pending(ov: u32) -> bool {
    if ov == 0 {
        return false;
    }
    // (With the last watch closed, its requests may still be completing.)
    let ws = watches();
    ws.iter().any(|w| w.requests.iter().any(|r| r.ov == ov)) || completing().contains(&ov)
}

/// FILE_NOTIFY_INFORMATION records of `changes` for a `len`-byte buffer: (status, bytes, data).
/// Each record is NextEntryOffset, Action, FileNameLength (bytes), then the UTF-16 name, the next
/// one starting at a DWORD boundary; the byte count ends at the last name (change.c 627-628).
/// Changes that don't all fit are STATUS_NOTIFY_ENUM_DIR with no data (change.c 568-574).
// Wine: dlls/ntdll/unix/file.c read_changes_apc. (Wine starts the next record right after a
// name; Microsoft's FILE_NOTIFY_INFORMATION docs require DWORD alignment, which Windows keeps.)
fn records(changes: &[(u32, String)], len: u32, overflowed: bool) -> (u32, u32, Vec<u8>) {
    let mut out: Vec<u8> = Vec::new();
    let mut last: Option<usize> = None;
    for (action, name) in changes {
        let name: Vec<u16> = name.encode_utf16().collect();
        let start = out.len().next_multiple_of(4);
        let name_bytes = name.len().saturating_mul(2);
        let end = start.saturating_add(12).saturating_add(name_bytes);
        if overflowed || end > len as usize {
            return (STATUS_NOTIFY_ENUM_DIR, 0, Vec::new());
        }
        if let Some(prev) = last {
            let next = start.saturating_sub(prev) as u32;
            if let Some(slot) = out.get_mut(prev..prev.saturating_add(4)) {
                slot.iter_mut()
                    .zip(next.to_le_bytes())
                    .for_each(|(d, s)| *d = s);
            }
        }
        out.resize(start, 0);
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&action.to_le_bytes());
        out.extend_from_slice(&(name_bytes as u32).to_le_bytes());
        for c in name {
            out.extend_from_slice(&c.to_le_bytes());
        }
        last = Some(start);
    }
    if overflowed {
        return (STATUS_NOTIFY_ENUM_DIR, 0, Vec::new());
    }
    (0, out.len() as u32, out)
}

/// Complete the requests that have changes waiting: write their buffers and OVERLAPPEDs, then
/// set their events or queue their completion routines.
pub(crate) fn deliver(ctx: &mut Context) {
    if !ANY.load(Ordering::Relaxed) {
        return;
    }
    let mut done = Vec::new();
    for w in watches().iter_mut() {
        if (w.changes.is_empty() && !w.overflowed) || w.requests.is_empty() {
            continue;
        }
        let Some(req) = w.requests.pop_front() else {
            continue;
        };
        completing().extend((req.ov != 0).then_some(req.ov));
        let changes = std::mem::take(&mut w.changes);
        let result = if w.want_data {
            records(&changes, req.len, w.overflowed)
        } else {
            (STATUS_NOTIFY_ENUM_DIR, 0, Vec::new())
        };
        w.overflowed = false;
        done.push((w.handle, req, result));
    }
    for (handle, req, (mut status, mut bytes, data)) in done {
        // Wine: read_changes_apc with no buffer (want_data FALSE) reports STATUS_NOTIFY_ENUM_DIR.
        if req.buffer == 0 && status == 0 {
            (status, bytes) = (STATUS_NOTIFY_ENUM_DIR, 0);
        } else if !data.is_empty() {
            match crate::guest::user_bytes_mut(&mut ctx.memory, req.buffer, data.len()) {
                Some(buf) => buf.iter_mut().zip(&data).for_each(|(d, s)| *d = *s),
                None => {
                    crate::guest::bad_pointer("ReadDirectoryChangesW", req.buffer);
                    (status, bytes) = (STATUS_NOTIFY_ENUM_DIR, 0);
                }
            }
        }
        finish(ctx, handle, req, status, bytes);
    }
}

/// Tests: run as a request taken off its watch is about to get its result.
#[cfg(test)]
pub(super) static BEFORE_FINISH: Mutex<Option<fn()>> = Mutex::new(None);

/// Complete `req` with `status` and `bytes` (its buffer already written): a waiting call without
/// an OVERLAPPED gets the result; otherwise the OVERLAPPED's IO_STATUS_BLOCK is written and the
/// completion routine queued, or the event set and a completion packet queued. The request was
/// pending, so this happens whatever the status (Wine: server/async.c async_set_result).
fn finish(ctx: &mut Context, handle: u32, req: Request, status: u32, bytes: u32) {
    #[cfg(test)]
    if let Some(f) = *BEFORE_FINISH.lock().unwrap_or_else(|e| e.into_inner()) {
        f();
    }
    if req.ov == 0 {
        SYNC_RESULTS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((req.event, status, bytes));
        super::event::signal_event_object(req.event);
        return;
    }
    // The IO_STATUS_BLOCK at the start of the OVERLAPPED: Internal, InternalHigh.
    Overlapped::new(ctx, req.ov).set_result(ctx, status, bytes);
    result_written(req.ov);
    if req.routine != 0 {
        // Wine: kernelbase invoke_completion(RtlNtStatusToDosError(status), bytes, ov).
        let error = super::file::status_to_error(status);
        super::apc::queue(
            req.thread_id,
            req.routine,
            vec![error.into(), bytes.into(), req.ov.into()],
        );
        return;
    }
    if req.event != 0 {
        super::event::signal_event_object(req.event);
    }
    super::iocb::completed(ctx, handle, req.ov, status, bytes);
}

/// Queue a request on `handle`'s watch, making the watch (with this call's filter and subtree
/// flag) on the first call. Whether `handle` is a directory handle.
fn queue_request(handle: u32, subtree: bool, filter: u32, req: Request) -> bool {
    // The watch is the directory object's. (A closed handle names nothing, though a duplicate may
    // keep the object.)
    let handle = super::lock()
        .objects
        .resolve(HANDLE::from_raw(handle))
        .to_raw();
    let Some(dir) = super::file::handle_path(handle) else {
        return false;
    };
    if !super::file::is_merged_dir(&dir) {
        return false;
    }
    let mut ws = watches();
    if let Some(w) = ws.iter_mut().find(|w| w.handle == handle) {
        w.requests.push_back(req);
        return true;
    }
    if !ANY.swap(true, Ordering::Relaxed) {
        crate::faked::faked!(
            "kernel32",
            "ReadDirectoryChangesW: only the program's own file operations are seen"
        );
    }
    let want_data = req.buffer != 0 && req.len != 0;
    ws.push(Watch {
        handle,
        dir,
        subtree,
        filter,
        want_data,
        changes: Vec::new(),
        overflowed: false,
        requests: VecDeque::from([req]),
    });
    true
}

// Wine: dlls/kernelbase/file.c ReadDirectoryChangesW -> NtNotifyChangeDirectoryFile
// (dlls/ntdll/unix/file.c) -> server/change.c read_directory_changes. The OVERLAPPED's Internal is
// STATUS_PENDING from the start, even for a call that fails (kernelbase sets it first); a filter
// of 0 or with unknown bits is ERROR_INVALID_PARAMETER before the handle is looked at (change.c
// 429-467); a handle that isn't a directory's is STATUS_OBJECT_TYPE_MISMATCH (ERROR_INVALID_HANDLE).
#[win32_derive::dllexport]
pub fn ReadDirectoryChangesW(
    ctx: &mut Context,
    hDirectory: HANDLE,
    lpBuffer: u32,
    nBufferLength: u32,
    bWatchSubtree: bool,
    dwNotifyFilter: u32,
    lpBytesReturned: u32,
    lpOverlapped: u32,
    lpCompletionRoutine: u32,
) -> bool {
    if lpOverlapped != 0 {
        ctx.memory.write::<u32>(lpOverlapped, STATUS_PENDING);
    }
    if dwNotifyFilter == 0 || dwNotifyFilter & !FILE_NOTIFY_ALL != 0 {
        super::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    let sync = lpOverlapped == 0;
    let (event, routine) = if sync {
        // Wine: a call without an OVERLAPPED waits (alertably) on an event of its own.
        let e = super::CreateEventA(ctx, Ptr::new(0), false, false, Ptr::new(0));
        (e.to_raw(), 0)
    } else if lpCompletionRoutine != 0 {
        (0, lpCompletionRoutine)
    } else {
        (Overlapped::new(ctx, lpOverlapped).event(ctx), 0)
    };
    let req = Request {
        buffer: lpBuffer,
        len: nBufferLength,
        ov: lpOverlapped,
        event: super::event::event_object(event),
        routine,
        thread_id: ctx.thread_id,
    };
    if !queue_request(hDirectory.to_raw(), bWatchSubtree, dwNotifyFilter, req) {
        if sync {
            super::CloseHandle(ctx, HANDLE::from_raw(event));
        }
        super::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    // Wine: server/async.c create_async resets the request's event (change.c 497-503: an event
    // set before the call isn't signaled after it).
    if !sync && event != 0 {
        super::ResetEvent(ctx, HANDLE::from_raw(event));
    }
    // Wine's server completes the request at once when changes are queued already.
    deliver(ctx);
    if !sync {
        return true;
    }
    // Wine: WaitForSingleObjectEx(ov.hEvent, INFINITE, TRUE), then the IO_STATUS_BLOCK's result.
    let result = loop {
        let taken = {
            let mut r = SYNC_RESULTS.lock().unwrap_or_else(|e| e.into_inner());
            r.iter()
                .position(|&(e, _, _)| e == event)
                .map(|i| r.remove(i))
        };
        if let Some((_, status, bytes)) = taken {
            break (status, bytes);
        }
        super::WaitForSingleObjectEx(ctx, HANDLE::from_raw(event), u32::MAX, true);
    };
    super::CloseHandle(ctx, HANDLE::from_raw(event));
    let (status, bytes) = result;
    if lpBytesReturned != 0 {
        ctx.memory.write::<u32>(lpBytesReturned, bytes);
    }
    // Wine: set_ntstatus(status) sets the last error only for a nonzero status, but the call's
    // CreateEventW (kernelbase/sync.c CreateEventExW: SetLastError(RtlNtStatusToDosError(0)))
    // has already made it 0, so a success leaves 0.
    if status != 0 {
        super::set_last_error(super::file::status_to_error(status));
        return false;
    }
    super::set_last_error(0);
    true
}
