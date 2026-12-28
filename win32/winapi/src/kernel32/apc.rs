//! Asynchronous procedure calls: the completion routines of ReadFileEx/WriteFileEx and
//! QueueUserAPC's functions, run on their thread when it next waits alertably (SleepEx,
//! WaitFor*ObjectEx, MsgWaitForMultipleObjectsEx with MWMO_ALERTABLE), which then returns
//! WAIT_IO_COMPLETION.
//!
//! File I/O here is synchronous, so ReadFileEx has finished by the time it returns and its
//! completion routine is queued at once; on Windows it would be queued once the read finished.
//! Either way it only runs in a later alertable wait, which is what programs rely on (Halo reads
//! its maps with ReadFileEx and waits with SleepEx(…, TRUE)).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use super::overlapped::Overlapped;
use crate::{HANDLE, Uptr, kernel32::set_last_error};
use runtime::Context;
use std::sync::Mutex;

pub const WAIT_IO_COMPLETION: u32 = 0xc0;

struct Apc {
    thread_id: u32,
    func: u32,
    args: Vec<u64>,
}

static QUEUE: Mutex<Vec<Apc>> = Mutex::new(Vec::new());

pub(crate) fn queue(thread_id: u32, func: u32, args: Vec<u64>) {
    QUEUE.lock().unwrap().push(Apc {
        thread_id,
        func,
        args,
    });
    // The thread may be in an alertable wait already (queued from another thread): wake both
    // any parallel per-object waiter and legacy global waiters (wait_handles_ex).
    super::event::wake_thread(thread_id);
    crate::gil::signal();
}

/// A thread ended: its queued APCs never run (Wine frees a dead thread's APCs with it, issue
/// 1081: they stayed queued forever).
pub(crate) fn drop_thread_apcs(thread_id: u32) {
    QUEUE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .retain(|a| a.thread_id != thread_id);
}

/// Whether thread `thread_id` has APCs queued (an alertable wait then ends).
pub fn apc_pending(thread_id: u32) -> bool {
    QUEUE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .iter()
        .any(|a| a.thread_id == thread_id)
}

/// Runs the calling thread's queued APCs, in order; whether there were any. For an alertable wait
/// to call before waiting (it then returns WAIT_IO_COMPLETION without waiting).
pub fn run_apcs(ctx: &mut Context) -> bool {
    let mut ran = false;
    loop {
        let next = {
            let mut q = QUEUE.lock().unwrap();
            let i = q.iter().position(|a| a.thread_id == ctx.thread_id);
            i.map(|i| q.remove(i))
        };
        let Some(apc) = next else { break };
        let f = ctx.indirect32(apc.func);
        super::thread::call_with_values(ctx, f, &apc.args);
        ran = true;
    }
    ran
}

// provenance: wine-informed dlls/kernelbase/file.c ReadFileEx
// Wine: dlls/kernelbase/file.c ReadFileEx (NtReadFile: the handle must grant FILE_READ_DATA)
#[win32_derive::dllexport]
pub fn ReadFileEx(
    ctx: &mut Context,
    hFile: HANDLE,
    lpBuffer: u32,
    nNumberOfBytesToRead: u32,
    lpOverlapped: u32,
    lpCompletionRoutine: u32,
) -> bool {
    use std::io::{Seek, SeekFrom};
    // Wine: dlls/kernelbase/file.c ReadFileEx: no OVERLAPPED is ERROR_INVALID_PARAMETER.
    if lpOverlapped == 0 {
        set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    let offset = Overlapped::new(ctx, lpOverlapped).offset(ctx);
    // (After a ReadFile of the handle waiting for a download: lock_io.)
    let mut kernel32 = super::lock_io(hFile.to_raw());
    let Some(super::Object::File(file)) = kernel32.objects.get_mut(hFile) else {
        static WARNED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = WARNED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if n < 4 || n.is_power_of_two() {
            log::warn!("ReadFileEx({hFile:?}): unknown handle (call {})", n + 1);
        }
        set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    };
    // As ReadFile: a handle without read access is ERROR_ACCESS_DENIED (issue 0745).
    if !super::file::file_access_allows(hFile.to_raw(), false) {
        return false; // (its error set)
    }
    if let Err(err) = file.seek(SeekFrom::Start(offset)) {
        log::warn!("ReadFileEx({hFile:?}): seek to {offset:#x}: {err}");
        set_last_error(87); // ERROR_INVALID_PARAMETER (an offset the file can't seek to, 1081)
        return false;
    }
    // Wine: ReadFileEx -> NtReadFile, whose check of the user buffer fails the call with
    // STATUS_ACCESS_VIOLATION (FALSE, ERROR_NOACCESS: guest::bad_pointer), as ReadFile's.
    let Some(buf) =
        crate::guest::user_bytes_mut(&mut ctx.memory, lpBuffer, nNumberOfBytesToRead as usize)
    else {
        drop(kernel32);
        crate::guest::bad_pointer("ReadFileEx", lpBuffer);
        return false;
    };
    let (total, result) = super::file::read_host(file.clone(), kernel32, hFile, buf, false);
    // The I/O's NTSTATUS and the error the routine gets for it.
    let (mut status, mut error) = (0, 0);
    if let Some(err) = result {
        log::warn!("ReadFileEx({hFile:?}): {err}");
        (status, error) = (0xc000_0001, 31); // STATUS_UNSUCCESSFUL, ERROR_GEN_FAILURE
    }
    crate::idle::progress(crate::idle::Progress::Read);
    // Reading at or past the end. A handle opened with FILE_FLAG_OVERLAPPED takes the request,
    // which completes with STATUS_END_OF_FILE (testdata/overlapped_apc.wine.txt, "ReadFileEx 4
    // at end"); another fails the call, and no completion routine runs.
    if total == 0 && nNumberOfBytesToRead != 0 && error == 0 {
        if !super::iocb::is_overlapped(hFile.to_raw()) {
            // (testdata/dup_review.wine.txt, "ReadFileEx at the end, synchronous handle")
            Overlapped::new(ctx, lpOverlapped).set_result(ctx, 0xc000_0011, 0);
            set_last_error(38); // ERROR_HANDLE_EOF
            return false;
        }
        (status, error) = (0xc000_0011, 38); // STATUS_END_OF_FILE, ERROR_HANDLE_EOF
    }
    complete(
        ctx,
        lpOverlapped,
        lpCompletionRoutine,
        (status, error),
        total as u32,
    );
    true
}

// provenance: clean (Microsoft's WriteFileEx page; testdata/overlapped_apc.wine.txt, the
// "WriteFileEx" rows: hEvent is the program's and stays as it was)
#[win32_derive::dllexport]
pub fn WriteFileEx(
    ctx: &mut Context,
    hFile: HANDLE,
    lpBuffer: u32,
    nNumberOfBytesToWrite: u32,
    lpOverlapped: u32,
    lpCompletionRoutine: u32,
) -> bool {
    if lpOverlapped == 0 {
        set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    if crate::guest::bytes(&ctx.memory, lpBuffer, nNumberOfBytesToWrite as usize).is_none() {
        crate::guest::bad_pointer("WriteFileEx", lpBuffer);
        return false;
    }
    if super::pipe::is_pipe(hFile) {
        crate::faked::faked!(
            "kernel32",
            "WriteFileEx on a pipe: fails with ERROR_INVALID_HANDLE"
        );
    }
    let offset = super::file::overlapped_pos(ctx, lpOverlapped, true);
    let raw = hFile.to_raw();
    if !super::file::write_file_at(ctx, raw, lpBuffer, nNumberOfBytesToWrite, offset) {
        return false; // (its error set)
    }
    complete(
        ctx,
        lpOverlapped,
        lpCompletionRoutine,
        (0, 0),
        nNumberOfBytesToWrite,
    );
    true
}

/// A finished ReadFileEx or WriteFileEx: its OVERLAPPED's Internal and InternalHigh (hEvent is
/// neither read nor signaled), its completion routine queued for this thread, and last error 0.
fn complete(
    ctx: &mut Context,
    overlapped: u32,
    routine: u32,
    (status, error): (u32, u32),
    bytes: u32,
) {
    Overlapped::new(ctx, overlapped).set_result(ctx, status, bytes);
    if routine != 0 {
        queue(
            ctx.thread_id,
            routine,
            vec![error.into(), bytes.into(), overlapped.into()],
        );
    }
    set_last_error(0);
}

/// The id of the thread `h` names (the calling thread's own handle included).
pub(crate) fn thread_of(ctx: &Context, h: HANDLE) -> Option<u32> {
    if h.to_raw() == ctx.thread_handle || h.to_raw() == super::thread::CURRENT_THREAD {
        return Some(ctx.thread_id);
    }
    match super::lock().objects.get(h) {
        Some(super::Object::Thread(t)) => Some(t.id),
        _ => None,
    }
}

/// Whether thread handle `h` names a thread that has ended (it takes no APC).
pub(crate) fn thread_has_ended(ctx: &Context, h: HANDLE) -> bool {
    matches!(
        super::lock().objects.get(super::thread::real_thread_handle(ctx, h)),
        Some(super::Object::Thread(t)) if t.exit_code.is_some()
    )
}

// Wine: dlls/kernelbase/thread.c QueueUserAPC (NtQueueApcThread with the function as argument)
#[win32_derive::dllexport(nolock)]
pub fn QueueUserAPC(ctx: &mut Context, pfnAPC: u32, hThread: HANDLE, dwData: Uptr) -> u32 {
    let Some(tid) = thread_of(ctx, hThread) else {
        log::warn!("QueueUserAPC({hThread:?}): not a thread");
        // Wine: NtQueueApcThread on a handle that isn't a thread: ERROR_INVALID_HANDLE (1081).
        set_last_error(6);
        return 0;
    };
    // A thread that has ended takes no APC (it would never run): Wine's server queue_apc
    // returns 0 for a TERMINATED thread and the queue_apc handler sets STATUS_UNSUCCESSFUL,
    // ERROR_GEN_FAILURE (31) (issue 1081).
    if thread_has_ended(ctx, hThread) {
        set_last_error(31);
        return 0;
    }
    queue(tid, pfnAPC, vec![dwData.0]);
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::{CALLBACK_A, ON_CALLBACK, context, in_own_process};

    /// An APC queued by another thread while this one sleeps alertably (SleepEx(…, TRUE)) ends
    /// the sleep at once: the APC runs and SleepEx returns WAIT_IO_COMPLETION, long before its
    /// timeout. (Before, an alertable wait only looked at the queue before waiting.)
    #[test]
    fn apc_from_another_thread_wakes_alertable_sleep() {
        in_own_process(
            concat!(
                module_path!(),
                "::apc_from_another_thread_wakes_alertable_sleep"
            ),
            || {
                let mut ctx = context();
                crate::kernel32::init_state(0, 0..0);
                let me = ctx.thread_id;
                let ran = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
                let seen = ran.clone();
                ON_CALLBACK.with(|c| {
                    *c.borrow_mut() = Some(Box::new(move |_, addr, args| {
                        seen.lock().unwrap().push((addr, args[0]));
                    }))
                });
                let ticket = crate::gil::thread_created();
                let other = std::thread::spawn(move || {
                    crate::gil::thread_body(ticket, || {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                        queue(me, CALLBACK_A, vec![42, 0, 0, 0, 0]);
                    })
                });
                // The sleep's own timeout (120 s) is past the hang guard (60 s), so a sleep the
                // APC didn't end fails it, and a loaded machine that is slow to run the other
                // thread doesn't (issue 2569).
                let start = std::time::Instant::now();
                let r = crate::kernel32::SleepEx(&mut ctx, 120_000, true);
                let took = start.elapsed();
                other.join().unwrap();
                assert_eq!(r, WAIT_IO_COMPLETION);
                assert!(
                    took.as_secs() < 60,
                    "the APC didn't end the sleep ({took:?})"
                );
                assert_eq!(*ran.lock().unwrap(), vec![(CALLBACK_A, 42)]);
                assert!(!apc_pending(me));
            },
        );
    }

    /// ReadFileEx as Wine's kernelbase/file.c: no OVERLAPPED is FALSE with
    /// ERROR_INVALID_PARAMETER, before the handle is looked at (it read the offset at address 8).
    #[test]
    fn read_file_ex_needs_an_overlapped() {
        let mut ctx = context();
        crate::kernel32::set_last_error(0);
        assert!(!ReadFileEx(
            &mut ctx,
            HANDLE::from_raw(0x1234),
            0x2000,
            16,
            0,
            0
        ));
        assert_eq!(crate::kernel32::last_error(), 87);
    }
}
