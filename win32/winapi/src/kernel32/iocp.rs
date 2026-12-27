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
//! and goes when the last handle is closed (iocb.rs `forget`), or, when a wait's reference was
//! the last, at the next use (`with_queue`).
// provenance: wine-informed dlls/kernelbase/sync.c CreateIoCompletionPort,
// GetQueuedCompletionStatus, PostQueuedCompletionStatus; server/fd.c set_completion_info;
// expected values dlls/kernel32/tests/file.c test_post_completion, test_overlapped,
// test_read_write (5201-5250), CreateFile2 (1816-1818); dlls/ntdll/tests/sync.c
// test_completion_port_scheduling (950-955, 987-999)

use crate::guest::write_ptr;
use crate::kernel32::{Object, lock, set_last_error};
use crate::{HANDLE, Ptr, Uptr};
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
    /// ULONG_PTR and LPOVERLAPPED, both given back as they came (a posted packet's needn't
    /// be an address).
    key: u64,
    overlapped: u64,
    bytes: u32,
    /// A Win32 error: 0 for success.
    error: u32,
}

/// Each open port's queue, by its handle.
static PORTS: Mutex<Option<HashMap<u32, VecDeque<Packet>>>> = Mutex::new(None);
/// Each associated file's port and key, by the file's handle.
static ASSOCIATED: Mutex<Option<HashMap<u32, (u32, u64)>>> = Mutex::new(None);

/// `f` on `port`'s queue if the port is open: in PORTS and still an object in the handle table.
/// `port` is the object's key (`port_key`), here and in PORTS and ASSOCIATED.
/// An object can go without CloseHandle's `forget` (its last reference a wait's: event.rs
/// WaitRefs); its stale queue is dropped here, and waiters look again. Handle values are never
/// reused (handle.rs `reserve`), so a live object under the handle is the port's own.
fn with_queue<R>(port: u32, f: impl FnOnce(&mut VecDeque<Packet>) -> R) -> Option<R> {
    // The kernel32 lock is taken and dropped before PORTS: never both at once.
    let live = matches!(
        lock().objects.object(HANDLE::from_raw(port)),
        Some(Object::Event(_))
    );
    let mut ports = PORTS.lock().unwrap_or_else(|e| e.into_inner());
    let p = ports.as_mut()?;
    if !live {
        let stale = p.remove(&port).is_some();
        drop(ports);
        if stale {
            crate::gil::signal();
        }
        return None;
    }
    p.get_mut(&port).map(f)
}

/// The key of the port the handle `port` names, if it names one.
fn port_key(port: u32) -> Option<u32> {
    let key = {
        let k = lock();
        let handle = HANDLE::from_raw(port);
        k.objects.get(handle)?;
        k.objects.resolve(handle).to_raw()
    };
    with_queue(key, |_| ()).map(|()| key)
}

/// Queue `packet` on `port`, if it is still open; waiters look again.
fn queue(port: u32, packet: Packet) -> bool {
    let queued = with_queue(port, |q| q.push_back(packet)).is_some();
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

/// An overlapped operation on `handle` completed with NTSTATUS `status` and `bytes` (iocb.rs
/// `completed`): a packet for its port, if it has one. Wine: kernelbase/sync.c
/// GetQueuedCompletionStatus is TRUE for any status >= 0 (STATUS_NOTIFY_ENUM_DIR among them),
/// else FALSE with RtlNtStatusToDosError(status).
pub(super) fn completed(ctx: &mut Context, handle: u32, ov: u32, status: u32, bytes: u32) {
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
            overlapped: ov.into(),
            bytes,
            error: if (status as i32) >= 0 {
                0
            } else {
                super::file::status_to_error(status)
            },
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
/// A handle that isn't a kernel32 object at all (a socket's: Crysis's CryNetwork associates
/// its sockets for AcceptEx/WSARecv) is refused too, and logged.
fn associate(file: u32, port: u32, key: u64) -> u32 {
    match lock().objects.get(HANDLE::from_raw(file)) {
        Some(Object::File(_)) => {}
        Some(_) => return ERROR_INVALID_HANDLE,
        None => {
            crate::faked::faked!(
                "kernel32",
                "CreateIoCompletionPort: a handle that isn't a kernel32 object (a socket's, for AcceptEx/WSARecv) is refused with ERROR_INVALID_HANDLE: no socket completions"
            );
            return ERROR_INVALID_HANDLE;
        }
    }
    let overlapped = super::iocb::is_overlapped(file);
    let file = crate::handle::key_of(file);
    // port_key takes the kernel32 lock: before ASSOCIATED, never under it.
    let port = port_key(port);
    let mut assoc = ASSOCIATED.lock().unwrap_or_else(|e| e.into_inner());
    let assoc = assoc.get_or_insert_with(Default::default);
    if !overlapped || assoc.contains_key(&file) {
        return ERROR_INVALID_PARAMETER;
    }
    let Some(port) = port else {
        return ERROR_INVALID_HANDLE;
    };
    assoc.insert(file, (port, key));
    0
}

// Wine: dlls/kernelbase/sync.c CreateIoCompletionPort
/// CreateIoCompletionPort: with no ExistingCompletionPort a new port, otherwise that one
/// (then INVALID_HANDLE_VALUE as the file is ERROR_INVALID_PARAMETER); with a file, the file
/// associated with it under CompletionKey (a new port is closed again if that fails).
/// NumberOfConcurrentThreads (0: the number of processors) isn't enforced, whatever its value:
/// every new port logs it (faked!); with an existing port it is ignored (MS docs).
#[win32_derive::dllexport]
pub fn CreateIoCompletionPort(
    ctx: &mut Context,
    FileHandle: HANDLE,
    ExistingCompletionPort: HANDLE,
    CompletionKey: Uptr,
    NumberOfConcurrentThreads: u32,
) -> HANDLE {
    let file = FileHandle.to_raw();
    let existing = ExistingCompletionPort.to_raw();
    if existing != 0 && file == INVALID_HANDLE_VALUE {
        set_last_error(ERROR_INVALID_PARAMETER);
        return HANDLE::null();
    }
    let port = if existing == 0 {
        let _ = NumberOfConcurrentThreads;
        crate::faked::faked!(
            "kernel32",
            "CreateIoCompletionPort: NumberOfConcurrentThreads isn't enforced, 0 and 1 included (any waiting thread takes a packet)"
        );
        new_port(ctx)
    } else {
        existing
    };
    if port == 0 {
        return HANDLE::null();
    }
    if file != INVALID_HANDLE_VALUE {
        let err = associate(file, port, CompletionKey.0);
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
    // *lpCompletionKey and *lpOverlapped are a ULONG_PTR and a pointer (8 bytes in a 64-bit
    // program); *lpNumberOfBytesTransferred is a DWORD.
    if lpOverlapped.addr != 0 {
        write_ptr(ctx, lpOverlapped.addr, 0);
    }
    let Some(port) = port_key(port) else {
        set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    let deadline =
        (dwMilliseconds != INFINITE).then(|| host::host().time().wrapping_add(dwMilliseconds));
    let got = crate::gil::wait_until(
        deadline,
        || match with_queue(port, |q| q.pop_front()) {
            None => Some(Err(ERROR_ABANDONED_WAIT_0)),
            Some(p) => p.map(Ok),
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
        write_ptr(ctx, lpCompletionKey.addr, packet.key);
    }
    if lpOverlapped.addr != 0 {
        write_ptr(ctx, lpOverlapped.addr, packet.overlapped);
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
    dwCompletionKey: Uptr,
    lpOverlapped: Uptr,
) -> bool {
    let packet = Packet {
        key: dwCompletionKey.0,
        overlapped: lpOverlapped.0,
        bytes: dwNumberOfBytesTransferred,
        error: 0,
    };
    if !port_key(CompletionPort.to_raw()).is_some_and(|port| queue(port, packet)) {
        set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    true
}

// Wine: dlls/kernelbase/file.c CancelIo -> NtCancelIoFile (server/async.c cancel_async: this
// thread's asyncs on the handle; none is still success; STATUS_INVALID_HANDLE for a handle that
// isn't open)
/// CancelIo: reads and writes here finish inside the call that starts them; this thread's
/// ReadDirectoryChangesW requests on the handle complete with STATUS_CANCELLED (dirchanges.rs).
#[win32_derive::dllexport]
pub fn CancelIo(ctx: &mut Context, hFile: HANDLE) -> bool {
    if lock().objects.get(hFile).is_none() {
        set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    super::dirchanges::cancel(ctx, hFile.to_raw(), Some(ctx.thread_id), None);
    true
}

// Wine: dlls/kernelbase/file.c CancelIoEx -> NtCancelIoFileEx (server/async.c cancel_async: any
// thread's asyncs on the handle, only lpOverlapped's when given; none is STATUS_NOT_FOUND,
// kernel32/tests/pipe.c 3093-3098)
/// CancelIoEx: as CancelIo for every thread's requests, or the one with lpOverlapped; none
/// pending is FALSE with ERROR_NOT_FOUND.
#[win32_derive::dllexport]
pub fn CancelIoEx(ctx: &mut Context, hFile: HANDLE, lpOverlapped: u32) -> bool {
    if lock().objects.get(hFile).is_none() {
        set_last_error(ERROR_INVALID_HANDLE);
        return false;
    }
    let ov = (lpOverlapped != 0).then_some(lpOverlapped);
    if super::dirchanges::cancel(ctx, hFile.to_raw(), None, ov) == 0 {
        set_last_error(1168); // ERROR_NOT_FOUND
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel32::{
        CloseHandle, CreationDisposition, GetLastError, Sleep, WaitForSingleObject, WriteFile,
        init_state,
    };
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
        get_at(ctx, port, ms, 0x5000)
    }

    /// `get` with its slots at `out` (a second thread's own).
    fn get_at(ctx: &mut Context, port: HANDLE, ms: u32, out: u32) -> (bool, u32, u32, u32, u32) {
        ctx.memory.write::<[u32; 3]>(out, [0xdead_beef; 3]);
        set_last_error(0xdead_beef);
        let ok = GetQueuedCompletionStatus(
            ctx,
            port,
            Ptr::new(out),
            Ptr::new(out + 4),
            Ptr::new(out + 8),
            ms,
        );
        let [b, k, o] = ctx.memory.read::<[u32; 3]>(out);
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
            let port = CreateIoCompletionPort(&mut ctx, inv, HANDLE::null(), crate::Uptr(999), 0);
            assert!(!port.is_null());

            let (ok, err, _, _, ov) = get(&mut ctx, port, 0);
            assert!(!ok);
            assert_eq!(err, WAIT_TIMEOUT);
            assert_eq!(ov, 0);

            assert!(PostQueuedCompletionStatus(
                &mut ctx,
                port,
                123,
                crate::Uptr(456),
                crate::Uptr(0x6000)
            ));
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
            assert!(CreateIoCompletionPort(&mut ctx, inv, port, crate::Uptr(1), 0).is_null());
            assert_eq!(GetLastError(&mut ctx), ERROR_INVALID_PARAMETER);

            assert!(CloseHandle(&mut ctx, port));
            set_last_error(0xdead_beef);
            assert!(!PostQueuedCompletionStatus(
                &mut ctx,
                port,
                1,
                crate::Uptr(2),
                crate::Uptr(3)
            ));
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
            assert!(
                CreateIoCompletionPort(&mut ctx, plain, HANDLE::null(), crate::Uptr(0), 2)
                    .is_null()
            );
            assert_eq!(GetLastError(&mut ctx), ERROR_INVALID_PARAMETER);
            assert!(CloseHandle(&mut ctx, plain));

            let inv = HANDLE::from_raw(INVALID_HANDLE_VALUE);
            let port1 = CreateIoCompletionPort(&mut ctx, inv, HANDLE::null(), crate::Uptr(999), 0);
            let h = create("ov.dat", 0x4000_0080); // FILE_FLAG_OVERLAPPED
            set_last_error(0);
            let port2 = CreateIoCompletionPort(&mut ctx, h, port1, crate::Uptr(777), 0);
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
            assert_eq!(
                get(&mut ctx, port1, INFINITE),
                (true, 0xdead_beef, 4, 777, OV)
            );
            let (ok, err, ..) = get(&mut ctx, port1, 0);
            assert!(!ok);
            assert_eq!(err, WAIT_TIMEOUT);

            set_last_error(0xdead_beef);
            assert!(CreateIoCompletionPort(&mut ctx, h, port1, crate::Uptr(1), 0).is_null());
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

    type Got = Option<(bool, u32, u32, u32, u32)>;
    /// The waiter thread's GetQueuedCompletionStatus result, once it returns.
    static WAITER: Mutex<Got> = Mutex::new(None);

    /// Don't close or post until GetQueuedCompletionStatus has checked the empty queue.
    /// Closing before it entered would give INVALID_HANDLE instead of ABANDONED_WAIT_0.
    fn start_waiter(ctx: &mut Context, port: HANDLE) -> HANDLE {
        use std::sync::atomic::{AtomicBool, Ordering};
        static WAITING: AtomicBool = AtomicBool::new(false);
        let (thread, _) = lock().create_thread(ctx, "waiter".into(), false, move |ctx| {
            crate::gil::after_ready::set(|| WAITING.store(true, Ordering::Release));
            let got = get_at(ctx, port, INFINITE, 0x5100);
            *WAITER.lock().unwrap() = Some(got);
        });
        assert!(!thread.is_null());
        while !WAITING.load(Ordering::Acquire) {
            assert_eq!(*WAITER.lock().unwrap(), None, "returned without waiting");
            Sleep(ctx, 1);
        }
        assert_eq!(*WAITER.lock().unwrap(), None, "the waiter is still waiting");
        thread
    }

    /// Wine's ntdll/tests/sync.c test_completion_port_scheduling (950-955): a thread blocked in
    /// GetQueuedCompletionStatus(INFINITE) gets the packet another thread posts: TRUE, with the
    /// posted key, bytes and OVERLAPPED (MS docs, GetQueuedCompletionStatus), the last error
    /// untouched (kernelbase/sync.c sets none on success).
    #[test]
    fn post_wakes_a_waiter() {
        in_own_process(concat!(module_path!(), "::post_wakes_a_waiter"), || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let inv = HANDLE::from_raw(INVALID_HANDLE_VALUE);
            let port = CreateIoCompletionPort(&mut ctx, inv, HANDLE::null(), crate::Uptr(0), 0);
            assert!(!port.is_null());
            let thread = start_waiter(&mut ctx, port);
            assert!(PostQueuedCompletionStatus(
                &mut ctx,
                port,
                42,
                crate::Uptr(7),
                crate::Uptr(0x6000)
            ));
            assert_eq!(WaitForSingleObject(&mut ctx, thread, INFINITE), 0);
            assert_eq!(
                *WAITER.lock().unwrap(),
                Some((true, 0xdead_beef, 42, 7, 0x6000))
            );
        });
    }

    /// Wine's ntdll/tests/sync.c test_completion_port_scheduling (987-999): the port closed
    /// while a thread waits in GetQueuedCompletionStatus: FALSE, ERROR_ABANDONED_WAIT_0; MS docs
    /// and kernelbase/sync.c (1260): *lpOverlapped NULL.
    #[test]
    fn close_abandons_a_waiter() {
        in_own_process(concat!(module_path!(), "::close_abandons_a_waiter"), || {
            let mut ctx = context();
            init_state(0x40_0000, 0..0);
            let inv = HANDLE::from_raw(INVALID_HANDLE_VALUE);
            let port = CreateIoCompletionPort(&mut ctx, inv, HANDLE::null(), crate::Uptr(0), 0);
            assert!(!port.is_null());
            let thread = start_waiter(&mut ctx, port);
            assert!(CloseHandle(&mut ctx, port));
            assert_eq!(WaitForSingleObject(&mut ctx, thread, INFINITE), 0);
            let (ok, err, _, _, ov) = WAITER.lock().unwrap().expect("the waiter returned");
            assert!(!ok);
            assert_eq!(err, ERROR_ABANDONED_WAIT_0);
            assert_eq!(ov, 0);
        });
    }

    /// A port whose last reference was a wait's (CloseHandle during a WaitForMultipleObjects on
    /// it: event.rs WaitRefs) is gone when the wait ends, so GetQueuedCompletionStatus,
    /// PostQueuedCompletionStatus and an association with it give ERROR_INVALID_HANDLE (Wine:
    /// kernelbase/sync.c on STATUS_INVALID_HANDLE from NtRemoveIoCompletion/NtSetIoCompletion;
    /// server/fd.c set_completion_info).
    #[test]
    fn port_closed_through_a_wait_is_invalid() {
        in_own_process(
            concat!(module_path!(), "::port_closed_through_a_wait_is_invalid"),
            || {
                let mut ctx = context();
                init_state(0x40_0000, 0..0);
                let inv = HANDLE::from_raw(INVALID_HANDLE_VALUE);
                let port = CreateIoCompletionPort(&mut ctx, inv, HANDLE::null(), crate::Uptr(0), 0);
                assert!(!port.is_null());
                let tid = ctx.thread_id;
                let (closer, _) =
                    lock().create_thread(&mut ctx, "closer".into(), false, move |ctx| {
                        while !super::super::event::test_event_waiters(port).contains(&tid) {
                            Sleep(ctx, 1);
                        }
                        assert!(CloseHandle(ctx, port));
                        assert!(lock().objects.object(port).is_some(), "held by the wait");
                    });
                // Wait for the closer alongside the port. The wait must hold its reference
                // until after CloseHandle, even if the closer takes a long time to run.
                assert_eq!(
                    super::super::event::wait_handles(&mut ctx, &[port, closer], false, INFINITE),
                    1
                );
                assert!(lock().objects.object(port).is_none());

                let (ok, err, _, _, ov) = get(&mut ctx, port, 0);
                assert!(!ok);
                assert_eq!(err, ERROR_INVALID_HANDLE);
                assert_eq!(ov, 0);
                set_last_error(0xdead_beef);
                assert!(!PostQueuedCompletionStatus(
                    &mut ctx,
                    port,
                    1,
                    crate::Uptr(2),
                    crate::Uptr(3)
                ));
                assert_eq!(GetLastError(&mut ctx), ERROR_INVALID_HANDLE);

                let root =
                    std::env::temp_dir().join(format!("winapi-iocp3-{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&root);
                std::fs::create_dir_all(&root).unwrap();
                std::env::set_current_dir(&root).unwrap();
                let h = create("ov.dat", 0x4000_0080); // FILE_FLAG_OVERLAPPED
                set_last_error(0xdead_beef);
                assert!(CreateIoCompletionPort(&mut ctx, h, port, crate::Uptr(1), 0).is_null());
                assert_eq!(GetLastError(&mut ctx), ERROR_INVALID_HANDLE);
                assert!(CloseHandle(&mut ctx, h));
                std::env::set_current_dir(std::env::temp_dir()).unwrap();
                let _ = std::fs::remove_dir_all(&root);
            },
        );
    }

    /// The faked! log's count for the site whose text starts with `what`.
    fn faked_count(what: &str) -> u64 {
        crate::faked::snapshot()
            .iter()
            .filter(|s| s.2.starts_with(what))
            .map(|s| s.3)
            .sum()
    }

    /// NumberOfConcurrentThreads isn't enforced whatever its value, 0 (the number of
    /// processors, MS docs) and 1 included: each new port logs it. A handle that isn't a kernel32
    /// object (a socket's) is refused with ERROR_INVALID_HANDLE (Wine: server/fd.c
    /// set_completion_info, get_handle_obj STATUS_INVALID_HANDLE) and logged.
    #[test]
    fn unenforced_and_refused_are_logged() {
        in_own_process(
            concat!(module_path!(), "::unenforced_and_refused_are_logged"),
            || {
                let mut ctx = context();
                init_state(0x40_0000, 0..0);
                const THREADS: &str = "CreateIoCompletionPort: NumberOfConcurrentThreads";
                const SOCKET: &str = "CreateIoCompletionPort: a handle that isn't";
                let inv = HANDLE::from_raw(INVALID_HANDLE_VALUE);
                assert_eq!(faked_count(THREADS), 0);
                let p0 = CreateIoCompletionPort(&mut ctx, inv, HANDLE::null(), crate::Uptr(0), 0);
                assert!(!p0.is_null());
                assert_eq!(faked_count(THREADS), 1);
                let p1 = CreateIoCompletionPort(&mut ctx, inv, HANDLE::null(), crate::Uptr(0), 1);
                assert!(!p1.is_null());
                assert_eq!(faked_count(THREADS), 2);

                assert_eq!(faked_count(SOCKET), 0);
                set_last_error(0xdead_beef);
                let sock = HANDLE::from_raw(0x100); // wsock32's first socket handle
                assert!(CreateIoCompletionPort(&mut ctx, sock, p0, crate::Uptr(1), 0).is_null());
                assert_eq!(GetLastError(&mut ctx), ERROR_INVALID_HANDLE);
                assert_eq!(faked_count(SOCKET), 1);
                assert!(CloseHandle(&mut ctx, p0));
                assert!(CloseHandle(&mut ctx, p1));
            },
        );
    }
}
