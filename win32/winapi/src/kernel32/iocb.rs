//! BindIoCompletionCallback: a file opened FILE_FLAG_OVERLAPPED gets a callback that the
//! system thread pool runs for each I/O on it that completes (issue 1571).
//!
//! File I/O here is synchronous, so an overlapped ReadFile/WriteFile has finished when it
//! returns (a completion port associated with the file gets its packet too: iocp.rs). Windows still queues a completion packet
//! for an overlapped operation that succeeds at once, and a pool thread runs the callback;
//! here the completion is queued when the call finishes and pool threads (at most POOL_THREADS,
//! started as needed, each ending when the queue is empty) run the callbacks, never the thread
//! that did the I/O.
// provenance: wine-informed dlls/kernelbase/thread.c BindIoCompletionCallback,
// dlls/ntdll/threadpool.c RtlSetIoCompletionCallback; expected values dlls/kernel32/tests/sync.c
// test_iocp_callback (845-903)

use crate::HANDLE;
use crate::kernel32::{Object, lock, set_last_error};
use runtime::Context;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;

/// Pool threads running callbacks at once; more completions wait for one of them.
const POOL_THREADS: u32 = 4;

/// The handles CreateFile opened with FILE_FLAG_OVERLAPPED.
static OVERLAPPED: Mutex<Option<HashSet<u32>>> = Mutex::new(None);
/// Each bound handle's callback.
static BOUND: Mutex<Option<HashMap<u32, u32>>> = Mutex::new(None);

struct Pool {
    /// (callback, error, bytes, OVERLAPPED) waiting for a pool thread.
    queue: VecDeque<(u32, u32, u32, u32)>,
    /// Pool threads started and not yet ended.
    threads: u32,
}

static POOL: Mutex<Pool> = Mutex::new(Pool {
    queue: VecDeque::new(),
    threads: 0,
});

/// CreateFile opened `handle` with FILE_FLAG_OVERLAPPED.
pub(super) fn note_overlapped(handle: u32) {
    OVERLAPPED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(Default::default)
        .insert(handle);
}

/// CreateFile opened `handle` with FILE_FLAG_OVERLAPPED (iocp.rs: only such a file gets a port).
pub(super) fn is_overlapped(handle: u32) -> bool {
    let handle = crate::handle::key_of(handle);
    OVERLAPPED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|s| s.contains(&handle))
}

/// `handle` closed: its flag and binding go with it (and its completion port, iocp.rs).
pub(super) fn forget(handle: u32) {
    super::iocp::forget(handle);
    if let Some(s) = OVERLAPPED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
    {
        s.remove(&handle);
    }
    if let Some(m) = BOUND.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        m.remove(&handle);
    }
}

// Wine: dlls/kernel32/sync.c BindIoCompletionCallback
/// BindIoCompletionCallback: NULL or a handle that isn't a file is ERROR_INVALID_HANDLE (Vista
/// on: ERROR_INVALID_PARAMETER, which the test also takes), a NULL callback, a file not opened
/// FILE_FLAG_OVERLAPPED and one bound already ERROR_INVALID_PARAMETER. Flags are ignored, as
/// Wine does (win2k3 refused non-zero ones; the test takes either).
#[win32_derive::dllexport]
pub fn BindIoCompletionCallback(
    _ctx: &mut Context,
    FileHandle: HANDLE,
    Function: u32,
    _Flags: u32,
) -> bool {
    let raw = crate::handle::key_of(FileHandle.to_raw());
    if !matches!(lock().objects.get(FileHandle), Some(Object::File(_))) {
        set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    }
    let overlapped = OVERLAPPED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|s| s.contains(&raw));
    let mut bound = BOUND.lock().unwrap_or_else(|e| e.into_inner());
    let bound = bound.get_or_insert_with(Default::default);
    if Function == 0 || !overlapped || bound.contains_key(&raw) {
        set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    bound.insert(raw, Function);
    true
}

/// An overlapped operation on `handle` completed with NTSTATUS `status` and `bytes` (file.rs
/// overlapped_done, dirchanges.rs finish): its callback, if the handle is bound and hEvent's low
/// bit (no completion packet) is clear, is queued for a pool thread. Wine: ntdll/threadpool.c
/// ioqueue_thread_proc: the callback gets RtlNtStatusToDosError(status) and, unless the status is
/// STATUS_SUCCESS, 0 bytes.
pub(super) fn completed(ctx: &mut Context, handle: u32, ov: u32, status: u32, bytes: u32) {
    let handle = crate::handle::key_of(handle);
    // A completion port associated with the handle gets a packet too (iocp.rs).
    super::iocp::completed(ctx, handle, ov, status, bytes);
    let Some(func) = BOUND
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .and_then(|m| m.get(&handle).copied())
    else {
        return;
    };
    if super::overlapped::Overlapped::new(ctx, ov).event(ctx) & 1 != 0 {
        return;
    }
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    let (error, bytes) = if status == 0 {
        (0, bytes)
    } else {
        (super::file::status_to_error(status), 0)
    };
    pool.queue.push_back((func, error, bytes, ov));
    if pool.threads >= POOL_THREADS {
        drop(pool);
        crate::faked::faked!(
            "kernel32",
            "BindIoCompletionCallback: 4 pool threads at most (POOL_THREADS), a completion beyond waits; Windows' pool grows"
        );
        return;
    }
    pool.threads = pool.threads.saturating_add(1);
    drop(pool);
    let mut k = lock();
    let name = format!("io completion pool {}", k.next_thread_id);
    k.create_thread(ctx, name, false, pool_thread);
}

/// A pool thread: runs queued callbacks until there are none, then ends.
fn pool_thread(ctx: &mut Context) {
    #[cfg(test)]
    tests::install_callback_hook();
    loop {
        let next = {
            let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
            let next = pool.queue.pop_front();
            if next.is_none() {
                // (Under the lock: a completion queued now starts a thread of its own.)
                pool.threads = pool.threads.saturating_sub(1);
            }
            next
        };
        let Some((func, error, bytes, ov)) = next else {
            return;
        };
        let f = ctx.indirect32(func);
        ctx.call_guest(f, &[error, bytes, ov]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel32::{
        CloseHandle, CreateDirectoryW, CreateFileW, CreateSemaphoreA, CreationDisposition,
        GetLastError, ReadDirectoryChangesW, ReleaseSemaphore, WaitForSingleObject, WriteFile,
        init_state, mappings,
    };
    use crate::test_util::{CALLBACK_3, ON_CALLBACK, context, in_own_process};
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::time::{Duration, Instant};

    /// (thread id, error, bytes, OVERLAPPED) of each callback run, and the semaphore each run
    /// releases (as the Wine test's iocp_callback does).
    static SEEN: Mutex<Vec<(u32, [u32; 3])>> = Mutex::new(Vec::new());
    static SEM: Mutex<u32> = Mutex::new(0);
    /// The callbacks that run now, the most that ever ran at once, and whether they stay.
    static RUNNING: AtomicU32 = AtomicU32::new(0);
    static MOST: AtomicU32 = AtomicU32::new(0);
    static STAY: AtomicBool = AtomicBool::new(false);

    /// The pool thread's test callbacks (ON_CALLBACK is per thread) record what they got.
    pub(super) fn install_callback_hook() {
        ON_CALLBACK.with(|c| {
            *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
                let running = RUNNING.fetch_add(1, Ordering::SeqCst) + 1;
                MOST.fetch_max(running, Ordering::SeqCst);
                while STAY.load(Ordering::SeqCst) {
                    crate::gil::blocking(|| std::thread::sleep(Duration::from_millis(1)));
                }
                SEEN.lock()
                    .unwrap()
                    .push((ctx.thread_id, [a[0], a[1], a[2]]));
                let sem = *SEM.lock().unwrap();
                ReleaseSemaphore(ctx, HANDLE::from_raw(sem), 1, crate::Ptr::new(0));
                RUNNING.fetch_sub(1, Ordering::SeqCst);
            }))
        });
    }

    fn create(name: &str, flags: u32) -> HANDLE {
        super::super::file::create_file(
            name,
            0xc000_0000, // GENERIC_READ | GENERIC_WRITE
            CreationDisposition::CREATE_ALWAYS,
            flags,
            None,
        )
    }

    /// Wine's sync.c test_iocp_callback: refused on a file not opened FILE_FLAG_OVERLAPPED,
    /// bound on one that is; an overlapped WriteFile's completion runs the callback on another
    /// thread (error 0, the bytes written, the OVERLAPPED); binding again or NULL is refused, a
    /// NULL handle too, and non-zero Flags are accepted.
    #[test]
    fn callback_runs_on_a_pool_thread() {
        in_own_process(
            concat!(module_path!(), "::callback_runs_on_a_pool_thread"),
            || {
                let mut ctx = context();
                // (Room above the image for 4 MB stacks: POOL_THREADS pool threads and a few ending.)
                ctx.memory = runtime::Memory::leak_new(0x300_0000);
                init_state(0x40_0000, 0..0);
                {
                    let mut m = mappings();
                    m.set_limit(0x300_0000);
                    assert!(m.reserve_at("null".into(), 0, 0x10000));
                }
                assert!(mappings().reserve_at("heap".into(), 0x20_0000, 0x4_0000));
                lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x4_0000);
                let sem = CreateSemaphoreA(&mut ctx, crate::Ptr::new(0), 0, 32, crate::Ptr::new(0));
                *SEM.lock().unwrap() = sem.to_raw();
                // A guest-relative name in a scratch working directory (the file layer refuses a
                // host absolute path).
                let root = std::env::temp_dir().join(format!("winapi-iocb-{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&root);
                std::fs::create_dir_all(&root).unwrap();
                std::env::set_current_dir(&root).unwrap();
                let path = "iocb.dat";

                let h = create(path, 0x0800_0000); // FILE_FLAG_RANDOM_ACCESS
                set_last_error(0xdead_beef);
                assert!(!BindIoCompletionCallback(&mut ctx, h, CALLBACK_3, 0));
                assert_eq!(GetLastError(&mut ctx), 87);
                assert!(CloseHandle(&mut ctx, h));

                let h = create(path, 0x4800_0000); // | FILE_FLAG_OVERLAPPED
                assert!(BindIoCompletionCallback(&mut ctx, h, CALLBACK_3, 0));
                const OV: u32 = 0x3000;
                const BUF: u32 = 0x3100;
                ctx.memory.write::<[u32; 5]>(OV, [0; 5]);
                ctx.memory.write::<u32>(BUF, 0x3433_3231);
                let ok = WriteFile(
                    &mut ctx,
                    h.to_raw(),
                    crate::Ptr::new(BUF),
                    4,
                    crate::Ptr::new(0x3200),
                    crate::Ptr::new(OV),
                );
                assert!(ok != 0 || GetLastError(&mut ctx) == 997); // ERROR_IO_PENDING
                assert_eq!(WaitForSingleObject(&mut ctx, sem, u32::MAX), 0);
                let seen = SEEN.lock().unwrap().clone();
                assert_eq!(seen.len(), 1, "{seen:x?}");
                assert_ne!(seen[0].0, ctx.thread_id, "callback on the I/O's own thread");
                assert_eq!(seen[0].1, [0, 4, OV]);

                // A burst of completions: every callback runs, at most POOL_THREADS of them at
                // once, none on the I/O's thread (coordinator: no unbounded threads). A pool thread
                // that finds no work ends and a later completion starts another, so there may be
                // more than POOL_THREADS different ones in all.
                const BURST: u32 = 12;
                STAY.store(true, Ordering::SeqCst);
                for _ in 0..BURST {
                    let ok = WriteFile(
                        &mut ctx,
                        h.to_raw(),
                        crate::Ptr::new(BUF),
                        4,
                        crate::Ptr::new(0x3200),
                        crate::Ptr::new(OV),
                    );
                    assert_ne!(ok, 0);
                    assert!(POOL.lock().unwrap().threads <= POOL_THREADS);
                }
                let end = Instant::now() + Duration::from_secs(30);
                loop {
                    let running = RUNNING.load(Ordering::SeqCst);
                    let queued = POOL.lock().unwrap().queue.len() as u32;
                    if (running, queued) == (POOL_THREADS, BURST - POOL_THREADS) {
                        break;
                    }
                    assert!(Instant::now() < end, "{running} run, {queued} wait");
                    crate::gil::blocking(|| std::thread::sleep(Duration::from_millis(1)));
                }
                STAY.store(false, Ordering::SeqCst);
                for _ in 0..BURST {
                    assert_eq!(WaitForSingleObject(&mut ctx, sem, u32::MAX), 0);
                }
                let seen = SEEN.lock().unwrap().clone();
                assert_eq!(seen.len() as u32, 1 + BURST, "{seen:x?}");
                assert_eq!(MOST.load(Ordering::SeqCst), POOL_THREADS);
                assert!(seen.iter().all(|s| s.0 != ctx.thread_id), "{seen:x?}");

                set_last_error(0xdead_beef);
                assert!(!BindIoCompletionCallback(&mut ctx, h, CALLBACK_3, 0));
                assert_eq!(GetLastError(&mut ctx), 87);
                assert!(!BindIoCompletionCallback(&mut ctx, h, 0, 0));
                assert_eq!(GetLastError(&mut ctx), 87);
                assert!(CloseHandle(&mut ctx, h));

                let h = create(path, 0x4800_0000);
                assert!(BindIoCompletionCallback(&mut ctx, h, CALLBACK_3, 12345));
                assert!(CloseHandle(&mut ctx, h));
                set_last_error(0xdead_beef);
                assert!(!BindIoCompletionCallback(
                    &mut ctx,
                    HANDLE::null(),
                    CALLBACK_3,
                    0
                ));
                assert!(matches!(GetLastError(&mut ctx), 6 | 87));
                std::env::set_current_dir(std::env::temp_dir()).unwrap();
                let _ = std::fs::remove_dir_all(&root);
            },
        );
    }

    /// A directory change request completing with a status other than STATUS_SUCCESS runs the
    /// callback with RtlNtStatusToDosError's error and 0 bytes (Wine: ntdll/threadpool.c
    /// 494-499): a buffer too small, STATUS_NOTIFY_ENUM_DIR, is (ERROR_NOTIFY_ENUM_DIR, 0, ov),
    /// and a request outstanding when the handle closes, STATUS_NOTIFY_CLEANUP, is
    /// (ERROR_NOTIFY_CLEANUP, 0, ov): the binding outlives that completion.
    #[test]
    fn callback_gets_mapped_error_and_no_bytes() {
        in_own_process(
            concat!(module_path!(), "::callback_gets_mapped_error_and_no_bytes"),
            || {
                let mut ctx = context();
                ctx.memory = runtime::Memory::leak_new(0x300_0000);
                init_state(0x40_0000, 0..0);
                {
                    let mut m = mappings();
                    m.set_limit(0x300_0000);
                    assert!(m.reserve_at("null".into(), 0, 0x10000));
                }
                assert!(mappings().reserve_at("heap".into(), 0x20_0000, 0x4_0000));
                lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x4_0000);
                let sem = CreateSemaphoreA(&mut ctx, crate::Ptr::new(0), 0, 32, crate::Ptr::new(0));
                *SEM.lock().unwrap() = sem.to_raw();
                let _dir = super::super::test_tmpdir::fresh_dir("winapi-iocb-dirchanges");
                const OV: u32 = 0x3000;
                const BUF: u32 = 0x3100;
                const W: u32 = 0x3400;
                const SUB: u32 = 0x3500;
                let wide = |ctx: &mut Context, at: u32, s: &str| {
                    for (i, c) in s.encode_utf16().chain([0]).enumerate() {
                        ctx.memory.write::<u16>(at + 2 * i as u32, c);
                    }
                };
                wide(&mut ctx, W, "w");
                wide(&mut ctx, SUB, "w\\a_long_name");
                assert!(CreateDirectoryW(&mut ctx, crate::Ptr::new(W), 0));
                let h = CreateFileW(
                    &mut ctx,
                    crate::Ptr::new(W),
                    0x8000_0000 | 0x10_0000 | 1, // GENERIC_READ | SYNCHRONIZE | FILE_LIST_DIRECTORY
                    1 | 2 | 4,
                    crate::Ptr::new(0),
                    Ok(CreationDisposition::OPEN_EXISTING),
                    0x0200_0000 | 0x4000_0000, // FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED
                    0,
                );
                assert!(!h.is_invalid());
                assert!(BindIoCompletionCallback(&mut ctx, h, CALLBACK_3, 0));

                // 0x10 bytes can't hold the record for "a_long_name".
                ctx.memory.write::<[u32; 5]>(OV, [0; 5]);
                assert!(ReadDirectoryChangesW(
                    &mut ctx, h, BUF, 0x10, false, 2, 0, OV, 0
                ));
                assert!(CreateDirectoryW(&mut ctx, crate::Ptr::new(SUB), 0));
                assert_eq!(WaitForSingleObject(&mut ctx, sem, u32::MAX), 0);
                assert_eq!(SEEN.lock().unwrap()[0].1, [1022, 0, OV]); // ERROR_NOTIFY_ENUM_DIR

                ctx.memory.write::<[u32; 5]>(OV, [0; 5]);
                assert!(ReadDirectoryChangesW(
                    &mut ctx, h, BUF, 0x1000, false, 2, 0, OV, 0
                ));
                assert!(CloseHandle(&mut ctx, h));
                assert_eq!(WaitForSingleObject(&mut ctx, sem, u32::MAX), 0);
                let seen = SEEN.lock().unwrap().clone();
                assert_eq!(seen.len(), 2, "{seen:x?}");
                assert_eq!(seen[1].1, [745, 0, OV]); // ERROR_NOTIFY_CLEANUP
            },
        );
    }
}
