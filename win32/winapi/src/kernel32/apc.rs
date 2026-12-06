//! Asynchronous procedure calls: the completion routines of ReadFileEx/WriteFileEx and
//! QueueUserAPC's functions, run on their thread when it next waits alertably (SleepEx,
//! WaitFor*ObjectEx, MsgWaitForMultipleObjectsEx with MWMO_ALERTABLE), which then returns
//! WAIT_IO_COMPLETION.
//!
//! File I/O here is synchronous, so ReadFileEx has finished by the time it returns and its
//! completion routine is queued at once; on Windows it would be queued once the read finished.
//! Either way it only runs in a later alertable wait, which is what programs rely on (Halo reads
//! its maps with ReadFileEx and waits with SleepEx(…, TRUE)).

use crate::{HANDLE, kernel32::set_last_error};
use runtime::{Cont, Context};
use std::sync::Mutex;

pub const WAIT_IO_COMPLETION: u32 = 0xc0;

struct Apc {
    thread_id: u32,
    func: u32,
    args: Vec<u32>,
}

static QUEUE: Mutex<Vec<Apc>> = Mutex::new(Vec::new());

fn queue(thread_id: u32, func: u32, args: Vec<u32>) {
    QUEUE.lock().unwrap().push(Apc {
        thread_id,
        func,
        args,
    });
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
        ctx.call_guest(Cont(Context::enter_func, apc.func), &apc.args);
        ran = true;
    }
    ran
}

/// The OVERLAPPED's file offset (Offset, OffsetHigh).
fn overlapped_offset(ctx: &Context, overlapped: u32) -> u64 {
    let lo = ctx.memory.read::<u32>(overlapped + 8) as u64;
    let hi = ctx.memory.read::<u32>(overlapped + 12) as u64;
    (hi << 32) | lo
}

#[win32_derive::dllexport]
pub fn ReadFileEx(
    ctx: &mut Context,
    hFile: HANDLE,
    lpBuffer: u32,
    nNumberOfBytesToRead: u32,
    lpOverlapped: u32,
    lpCompletionRoutine: u32,
) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let offset = overlapped_offset(ctx, lpOverlapped);
    let mut kernel32 = super::lock();
    let Some(super::Object::File(file)) = kernel32.objects.get_mut(hFile) else {
        static WARNED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = WARNED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if n < 4 || n.is_power_of_two() {
            log::warn!("ReadFileEx({hFile:?}): unknown handle (call {})", n + 1);
        }
        set_last_error(6); // ERROR_INVALID_HANDLE
        return false;
    };
    if let Err(err) = file.seek(SeekFrom::Start(offset)) {
        log::warn!("ReadFileEx({hFile:?}): seek to {offset:#x}: {err}");
        return false;
    }
    let buf = &mut ctx.memory[lpBuffer..][..nNumberOfBytesToRead as usize];
    let mut total = 0;
    let mut error = 0;
    while total < buf.len() {
        match file.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(err) => {
                log::warn!("ReadFileEx({hFile:?}): {err}");
                error = 0x1f; // ERROR_GEN_FAILURE
                break;
            }
        }
    }
    drop(kernel32);
    crate::idle::progress(crate::idle::Progress::Read);
    // Reading at or past the end: ERROR_HANDLE_EOF, and no completion routine.
    if total == 0 && nNumberOfBytesToRead != 0 && error == 0 {
        set_last_error(38); // ERROR_HANDLE_EOF
        return false;
    }
    // Internal (status) and InternalHigh (bytes transferred), as the kernel fills them.
    ctx.memory.write::<u32>(lpOverlapped, error);
    ctx.memory.write::<u32>(lpOverlapped + 4, total as u32);
    if lpCompletionRoutine != 0 {
        queue(
            ctx.thread_id,
            lpCompletionRoutine,
            vec![error, total as u32, lpOverlapped],
        );
    }
    set_last_error(0);
    true
}

#[win32_derive::dllexport]
pub fn QueueUserAPC(ctx: &mut Context, pfnAPC: u32, hThread: HANDLE, dwData: u32) -> u32 {
    let tid = if hThread.to_raw() == ctx.thread_handle {
        Some(ctx.thread_id)
    } else {
        match super::lock().objects.get(hThread) {
            Some(super::Object::Thread(t)) => Some(t.id),
            _ => None,
        }
    };
    let Some(tid) = tid else {
        log::warn!("QueueUserAPC({hThread:?}): not a thread");
        return 0;
    };
    queue(tid, pfnAPC, vec![dwData]);
    1
}
