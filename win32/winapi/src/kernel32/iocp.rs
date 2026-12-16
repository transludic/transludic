//! I/O completion ports: CreateIoCompletionPort, GetQueuedCompletionStatus,
//! PostQueuedCompletionStatus, and CancelIo (Crysis's CryNetwork runs its local session over
//! one).
//!
//! A port is a queue of packets (key, OVERLAPPED, bytes, status). A file opened
//! FILE_FLAG_OVERLAPPED can be associated with one port, with a key; each of its overlapped
//! operations that succeeds queues a packet there (iocb.rs `completed`, from file.rs). File I/O
//! here finishes inside the call, so the packet is queued before ReadFile/WriteFile return, as
//! Windows queues one for an overlapped operation that completes at once.
//!
//! The port's handle is a kernel32 object (an event that is never set) so that handles stay
//! unique and CloseHandle/DuplicateHandle count it; its queue lives here, keyed by the handle,
//! and goes when the last handle is closed (iocb.rs `forget`).
// provenance: wine-informed dlls/kernelbase/sync.c CreateIoCompletionPort,
// GetQueuedCompletionStatus, PostQueuedCompletionStatus; server/fd.c set_completion_info;
// expected values dlls/kernel32/tests/file.c test_post_completion, test_overlapped,
// test_read_write (5201-5250), CreateFile2 (1816-1818)

use crate::kernel32::{Object, lock, set_last_error};
use crate::{HANDLE, Ptr};
use runtime::Context;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

const INVALID_HANDLE_VALUE: u32 = 0xffff_ffff;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_INVALID_PARAMETER: u32 = 87;
const WAIT_TIMEOUT: u32 = 258;
const ERROR_ABANDONED_WAIT_0: u32 = 735;
const INFINITE: u32 = 0xffff_ffff;

/// One completion: what GetQueuedCompletionStatus hands out.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Packet {
    key: u32,
    overlapped: u32,
    bytes: u32,
    /// A Win32 error: 0 for success.
    error: u32,
}

/// Each open port's queue, by its handle.
static PORTS: Mutex<Option<HashMap<u32, VecDeque<Packet>>>> = Mutex::new(None);
/// Each associated file's port and key, by the file's handle.
static ASSOCIATED: Mutex<Option<HashMap<u32, (u32, u32)>>> = Mutex::new(None);

fn is_port(port: u32) -> bool {
    PORTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|p| p.contains_key(&port))
}

/// Queue `packet` on `port`, if it is still open; waiters look again.
fn queue(port: u32, packet: Packet) -> bool {
    let queued = PORTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .and_then(|p| p.get_mut(&port))
        .map(|q| q.push_back(packet))
        .is_some();
    if queued {
        crate::gil::signal();
    }
    queued
}

/// A new port: its handle (an event no one sets: see the module comment).
fn new_port(ctx: &mut Context) -> u32 {
    let saved = super::last_error();
    let h = super::CreateEventA(ctx, Ptr::new(0), true, false, Ptr::new(0)).to_raw();
    set_last_error(saved);
    if h != 0 {
        PORTS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_or_insert_with(Default::default)
            .insert(h, VecDeque::new());
    }
    h
}

/// An overlapped operation on `handle` succeeded with `bytes` (iocb.rs `completed`): a packet
/// for its port, if it has one.
pub(super) fn completed(ctx: &mut Context, handle: u32, ov: u32, bytes: u32) {
    let Some((port, key)) = ASSOCIATED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|m| m.get(&handle).copied())
    else {
        return;
    };
    // On Windows a set low bit in hEvent means "no packet"; handles here are numbered 1, 2,
    // 3..., so the bit is part of an ordinary event handle and can't be read as that flag.
    if ctx.memory.read::<u32>(ov.wrapping_add(16)) & 1 != 0 {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "completion port: an OVERLAPPED whose hEvent has its low bit set still queues a packet (handles here are odd as often as even)"
        );
    }
    queue(
        port,
        Packet {
            key,
            overlapped: ov,
            bytes,
            error: 0,
        },
    );
}

/// `handle`'s last handle is closed: a port's queue goes (its waiters get
/// ERROR_ABANDONED_WAIT_0), a file's association too.
pub(super) fn forget(handle: u32) {
    let closed = PORTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .and_then(|p| p.remove(&handle))
        .is_some();
    if closed {
        crate::gil::signal();
    }
    if let Some(m) = ASSOCIATED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
    {
        m.remove(&handle);
    }
}

/// Associate file `file` with port `port` under `key`: 0, or the Win32 error. Wine:
/// server/fd.c set_completion_info: only an overlapped file without a port already
/// (STATUS_INVALID_PARAMETER), then the port handle (STATUS_INVALID_HANDLE or
/// STATUS_OBJECT_TYPE_MISMATCH: ERROR_INVALID_HANDLE); not a file at all:
/// STATUS_OBJECT_TYPE_MISMATCH.
fn associate(file: u32, port: u32, key: u32) -> u32 {
    if !matches!(
        lock().objects.get(HANDLE::from_raw(file)),
        Some(Object::File(_))
    ) {
        return ERROR_INVALID_HANDLE;
    }
    let mut assoc = ASSOCIATED.lock().unwrap_or_else(|e| e.into_inner());
    let assoc = assoc.get_or_insert_with(Default::default);
    if !super::iocb::is_overlapped(file) || assoc.contains_key(&file) {
        return ERROR_INVALID_PARAMETER;
    }
    if !is_port(port) {
        return ERROR_INVALID_HANDLE;
    }
    assoc.insert(file, (port, key));
    0
}

// Wine: dlls/kernelbase/sync.c CreateIoCompletionPort
/// CreateIoCompletionPort: with no ExistingCompletionPort a new port, otherwise that one
/// (then INVALID_HANDLE_VALUE as the file is ERROR_INVALID_PARAMETER); with a file, the file
/// associated with it under CompletionKey (a new port is closed again if that fails).
/// NumberOfConcurrentThreads isn't enforced (faked!).
#[win32_derive::dllexport]
pub fn CreateIoCompletionPort(
    ctx: &mut Context,
    FileHandle: HANDLE,
    ExistingCompletionPort: HANDLE,
    CompletionKey: u32,
    NumberOfConcurrentThreads: u32,
) -> HANDLE {
    let file = FileHandle.to_raw();
    let existing = ExistingCompletionPort.to_raw();
    if existing != 0 && file == INVALID_HANDLE_VALUE {
        set_last_error(ERROR_INVALID_PARAMETER);
        return HANDLE::null();
    }
    if NumberOfConcurrentThreads > 1 {
        crate::faked::faked!(
            "kernel32",
            "CreateIoCompletionPort: NumberOfConcurrentThreads isn't enforced (any waiting thread takes a packet)"
        );
    }
    let port = if existing == 0 {
        new_port(ctx)
    } else {
        existing
    };
    if port == 0 {
        return HANDLE::null();
    }
    if file != INVALID_HANDLE_VALUE {
        let err = associate(file, port, CompletionKey);
        if err != 0 {
            if existing == 0 {
                super::CloseHandle(ctx, HANDLE::from_raw(port));
            }
            set_last_error(err);
            return HANDLE::null();
        }
    }
    HANDLE::from_raw(port)
}

// Wine: dlls/kernelbase/sync.c GetQueuedCompletionStatus (NtRemoveIoCompletion)
/// GetQueuedCompletionStatus: *lpOverlapped is NULL until a packet comes; then its bytes, key
/// and OVERLAPPED, TRUE (or FALSE with the operation's error). No packet within
/// dwMilliseconds: FALSE, WAIT_TIMEOUT; the port closed meanwhile: ERROR_ABANDONED_WAIT_0;
/// not a port: ERROR_INVALID_HANDLE.
#[win32_derive::dllexport]
pub fn GetQueuedCompletionStatus(
    ctx: &mut Context,
    CompletionPort: HANDLE,
    lpNumberOfBytesTransferred: Ptr<u32>,
    lpCompletionKey: Ptr<u32>,
    lpOverlapped: Ptr<u32>,
    dwMilliseconds: u32,
) -> bool {
    let port = CompletionPort.to_raw();
    if lpOverlapped.addr != 0 {
        ctx.memory.write::<u32>(lpOverlapped.addr, 0);
    }
    if !is_port(port) {
        set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    let deadline =
        (dwMilliseconds != INFINITE).then(|| host::host().time().wrapping_add(dwMilliseconds));
    let got = crate::gil::wait_until(
        deadline,
        || {
            let mut ports = PORTS.lock().unwrap_or_else(|e| e.into_inner());
            match ports.as_mut().and_then(|p| p.get_mut(&port)) {
                None => Some(Err(ERROR_ABANDONED_WAIT_0)),
                Some(q) => q.pop_front().map(Ok),
            }
        },
        || None,
    );
    let packet = match got {
        None => {
            set_last_error(WAIT_TIMEOUT);
            return false;
        }
        Some(Err(e)) => {
            set_last_error(e);
            return false;
        }
        Some(Ok(p)) => p,
    };
    if lpNumberOfBytesTransferred.addr != 0 {
        ctx.memory
            .write::<u32>(lpNumberOfBytesTransferred.addr, packet.bytes);
    }
    if lpCompletionKey.addr != 0 {
        ctx.memory.write::<u32>(lpCompletionKey.addr, packet.key);
    }
    if lpOverlapped.addr != 0 {
        ctx.memory
            .write::<u32>(lpOverlapped.addr, packet.overlapped);
    }
    if packet.error != 0 {
        set_last_error(packet.error);
        return false;
    }
    true
}

// Wine: dlls/kernelbase/sync.c PostQueuedCompletionStatus (NtSetIoCompletion, STATUS_SUCCESS)
/// PostQueuedCompletionStatus: a packet of the caller's (a success) on the port; not a port:
/// FALSE, ERROR_INVALID_HANDLE.
#[win32_derive::dllexport]
pub fn PostQueuedCompletionStatus(
    _ctx: &mut Context,
    CompletionPort: HANDLE,
    dwNumberOfBytesTransferred: u32,
    dwCompletionKey: u32,
    lpOverlapped: u32,
) -> bool {
    let packet = Packet {
        key: dwCompletionKey,
        overlapped: lpOverlapped,
        bytes: dwNumberOfBytesTransferred,
        error: 0,
    };
    if !queue(CompletionPort.to_raw(), packet) {
        set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    true
}

// Wine: dlls/kernelbase/file.c CancelIo (NtCancelIoFile: STATUS_INVALID_HANDLE for a handle
// that isn't open)
/// CancelIo: I/O here finishes inside the call that starts it, so nothing is ever pending:
/// TRUE for an open handle, FALSE with ERROR_INVALID_HANDLE otherwise.
#[win32_derive::dllexport]
pub fn CancelIo(_ctx: &mut Context, hFile: HANDLE) -> bool {
    if lock().objects.get(hFile).is_none() {
        set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel32::{CloseHandle, CreationDisposition, GetLastError, WriteFile, init_state};
    use crate::test_util::{context, in_own_process};

    fn create(name: &str, flags: u32) -> HANDLE {
        super::super::file::create_file(
            name,
            0xc000_0000, // GENERIC_READ | GENERIC_WRITE
            CreationDisposition::CREATE_ALWAYS,
            flags,
            None,
        )
    }

    /// GetQueuedCompletionStatus into fixed slots: (ok, last error, bytes, key, OVERLAPPED).
    fn get(ctx: &mut Context, port: HANDLE, ms: u32) -> (bool, u32, u32, u32, u32) {
        const OUT: u32 = 0x5000;
        ctx.memory.write::<[u32; 3]>(OUT, [0xdead_beef; 3]);
        set_last_error(0xdead_beef);
        let ok = GetQueuedCompletionStatus(
            ctx,
            port,
            Ptr::new(OUT),
            Ptr::new(OUT + 4),
            Ptr::new(OUT + 8),
            ms,
        );
        let [b, k, o] = ctx.memory.read::<[u32; 3]>(OUT);
        (ok, GetLastError(ctx), b, k, o)
    }

    /// Wine's file.c test_post_completion (6128-6146): an empty port times out (WAIT_TIMEOUT,
    /// OVERLAPPED NULL); a posted packet comes back as posted, once. Port errors from Wine's
    /// kernelbase/sync.c: an existing port with INVALID_HANDLE_VALUE is ERROR_INVALID_PARAMETER;
    /// a closed one ERROR_INVALID_HANDLE.
    #[test]
    fn posted_packets() {
        in_own_process(concat!(module_path!(), "::posted_packets"), || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let inv = HANDLE::from_raw(INVALID_HANDLE_VALUE);
            let port = CreateIoCompletionPort(&mut ctx, inv, HANDLE::null(), 999, 0);
            assert!(!port.is_null());

            let (ok, err, _, _, ov) = get(&mut ctx, port, 0);
            assert!(!ok);
            assert_eq!(err, WAIT_TIMEOUT);
            assert_eq!(ov, 0);

            assert!(PostQueuedCompletionStatus(&mut ctx, port, 123, 456, 0x6000));
            assert_eq!(
                get(&mut ctx, port, 0),
                (true, 0xdead_beef, 123, 456, 0x6000)
            );
            let (ok, err, ..) = get(&mut ctx, port, 0);
            assert!(!ok);
            assert_eq!(err, WAIT_TIMEOUT);

            // A short wait times out too.
            let (ok, err, ..) = get(&mut ctx, port, 20);
            assert!(!ok);
            assert_eq!(err, WAIT_TIMEOUT);

            set_last_error(0xdead_beef);
            assert!(CreateIoCompletionPort(&mut ctx, inv, port, 1, 0).is_null());
            assert_eq!(GetLastError(&mut ctx), ERROR_INVALID_PARAMETER);

            assert!(CloseHandle(&mut ctx, port));
            set_last_error(0xdead_beef);
            assert!(!PostQueuedCompletionStatus(&mut ctx, port, 1, 2, 3));
            assert_eq!(GetLastError(&mut ctx), ERROR_INVALID_HANDLE);
            let (ok, err, ..) = get(&mut ctx, port, 0);
            assert!(!ok);
            assert_eq!(err, ERROR_INVALID_HANDLE);
        });
    }

    /// Wine's file.c: a file not opened FILE_FLAG_OVERLAPPED can't be associated
    /// (ERROR_INVALID_PARAMETER, 1816-1817), one that is can (last error untouched, 1818); its
    /// overlapped write's packet carries the association's key, the bytes and the OVERLAPPED
    /// (5201-5225: povl == &ovl). A second association is refused (server/fd.c
    /// set_completion_info); CancelIo succeeds on an open handle and not on a closed one.
    #[test]
    fn file_completions() {
        in_own_process(concat!(module_path!(), "::file_completions"), || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let root = std::env::temp_dir().join(format!("winapi-iocp-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            std::env::set_current_dir(&root).unwrap();

            let plain = create("plain.dat", 0x80); // FILE_ATTRIBUTE_NORMAL
            set_last_error(0xdead_beef);
            assert!(CreateIoCompletionPort(&mut ctx, plain, HANDLE::null(), 0, 2).is_null());
            assert_eq!(GetLastError(&mut ctx), ERROR_INVALID_PARAMETER);
            assert!(CloseHandle(&mut ctx, plain));

            let inv = HANDLE::from_raw(INVALID_HANDLE_VALUE);
            let port1 = CreateIoCompletionPort(&mut ctx, inv, HANDLE::null(), 999, 0);
            let h = create("ov.dat", 0x4000_0080); // FILE_FLAG_OVERLAPPED
            set_last_error(0);
            let port2 = CreateIoCompletionPort(&mut ctx, h, port1, 777, 0);
            assert_eq!(port2, port1);
            assert_eq!(GetLastError(&mut ctx), 0);

            const OV: u32 = 0x3000;
            const BUF: u32 = 0x3100;
            ctx.memory.write::<[u32; 5]>(OV, [0; 5]);
            ctx.memory.write::<u32>(BUF, 0x3433_3231);
            let ok = WriteFile(
                &mut ctx,
                h.to_raw(),
                Ptr::new(BUF),
                4,
                Ptr::new(0),
                Ptr::new(OV),
            );
            assert!(ok != 0 || GetLastError(&mut ctx) == 997); // ERROR_IO_PENDING
            assert_eq!(get(&mut ctx, port1, 1000), (true, 0xdead_beef, 4, 777, OV));
            let (ok, err, ..) = get(&mut ctx, port1, 0);
            assert!(!ok);
            assert_eq!(err, WAIT_TIMEOUT);

            set_last_error(0xdead_beef);
            assert!(CreateIoCompletionPort(&mut ctx, h, port1, 1, 0).is_null());
            assert_eq!(GetLastError(&mut ctx), ERROR_INVALID_PARAMETER);

            assert!(CancelIo(&mut ctx, h));
            assert!(CloseHandle(&mut ctx, h));
            set_last_error(0xdead_beef);
            assert!(!CancelIo(&mut ctx, h));
            assert_eq!(GetLastError(&mut ctx), ERROR_INVALID_HANDLE);
            assert!(CloseHandle(&mut ctx, port1));

            std::env::set_current_dir(std::env::temp_dir()).unwrap();
            let _ = std::fs::remove_dir_all(&root);
        });
    }
}
