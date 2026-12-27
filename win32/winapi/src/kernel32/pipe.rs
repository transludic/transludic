//! Anonymous pipes (CreatePipe): two handles on one in-process byte buffer. A read returns what
//! is buffered (up to the size asked), waits while the pipe is empty and a write end is open,
//! and fails with ERROR_BROKEN_PIPE once it is empty with every write end closed; a write with
//! every read end closed is ERROR_NO_DATA. Writes don't block when the buffer passes its
//! nominal size (Windows waits for a reader): the data is kept, so only the timing differs.

#![allow(non_snake_case)]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use runtime::Context;

use super::{Object, lock};
use crate::HANDLE;

const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_HANDLE: u32 = 6;
const ERROR_BROKEN_PIPE: u32 = 109;
const ERROR_NO_DATA: u32 = 232;

#[derive(Default)]
pub struct PipeBuf {
    data: VecDeque<u8>,
    readers: u32,
    writers: u32,
}

/// One end of a pipe, as a handle's object.
pub struct PipeEnd {
    buf: Arc<Mutex<PipeBuf>>,
    write: bool,
    /// Open handles to it (DuplicateHandle adds one).
    pub(super) refs: u32,
}

impl PipeEnd {
    /// Whether this is the pipe's write end (CreatePipe's hWritePipe).
    pub(super) fn is_write_end(&self) -> bool {
        self.write
    }
}

fn guard(buf: &Mutex<PipeBuf>) -> std::sync::MutexGuard<'_, PipeBuf> {
    buf.lock().unwrap_or_else(|e| e.into_inner())
}

impl Drop for PipeEnd {
    /// The end's last handle closed: the other end sees it (a waiting reader wakes).
    fn drop(&mut self) {
        let mut b = guard(&self.buf);
        if self.write {
            b.writers = b.writers.saturating_sub(1);
        } else {
            b.readers = b.readers.saturating_sub(1);
        }
        drop(b);
        crate::gil::signal();
    }
}

/// The pipe end behind `h`, if it is one: (its buffer, whether it's the write end).
fn end(h: HANDLE) -> Option<(Arc<Mutex<PipeBuf>>, bool)> {
    match lock().objects.get(h) {
        Some(Object::Pipe(p)) => Some((p.buf.clone(), p.write)),
        _ => None,
    }
}

pub(crate) fn is_pipe(h: HANDLE) -> bool {
    end(h).is_some()
}

/// CreatePipe: a read handle and a write handle. The size is a hint (see the module comment).
// provenance: wine-informed dlls/kernelbase/sync.c CreatePipe
// Wine: dlls/kernelbase/sync.c CreatePipe
#[win32_derive::dllexport]
pub fn CreatePipe(
    ctx: &mut Context,
    hReadPipe: u32,
    hWritePipe: u32,
    _lpPipeAttributes: u32,
    _nSize: u32,
) -> bool {
    let buf = Arc::new(Mutex::new(PipeBuf {
        readers: 1,
        writers: 1,
        ..Default::default()
    }));
    let (r, w) = {
        let mut k = lock();
        let r = k.objects.add(Object::Pipe(PipeEnd {
            buf: buf.clone(),
            write: false,
            refs: 1,
        }));
        let w = k.objects.add(Object::Pipe(PipeEnd {
            buf,
            write: true,
            refs: 1,
        }));
        (r, w)
    };
    for (at, h) in [(hReadPipe, r), (hWritePipe, w)] {
        if !crate::guest::write_handle(ctx, at, h.to_raw()) {
            crate::kernel32::close(r);
            crate::kernel32::close(w);
            crate::guest::bad_pointer("CreatePipe", at);
            super::set_last_error(crate::guest::ERROR_NOACCESS);
            return false;
        }
    }
    true
}

/// ReadFile on a pipe end: Some(result) when `h` is one.
// provenance: wine-informed dlls/ntdll/unix/file.c NtReadFile (pipes: server/named_pipe.c)
pub(crate) fn pipe_read(ctx: &mut Context, h: HANDLE, buf: u32, n: u32, read: u32) -> Option<bool> {
    let bytes = match pipe_read_bytes(h, n)? {
        Ok(bytes) => bytes,
        Err(e) => {
            super::set_last_error(e);
            return Some(false);
        }
    };
    if !crate::guest::write_bytes(&mut ctx.memory, buf, &bytes) {
        crate::guest::bad_pointer("ReadFile", buf);
        return Some(false);
    }
    if read != 0 {
        ctx.memory.write::<u32>(read, bytes.len() as u32);
    }
    Some(true)
}

/// Up to `n` bytes from a pipe's read end, waiting while it's empty and a writer is open: None
/// when `h` isn't a pipe end, Err(ERROR_ACCESS_DENIED) for a write end, Err(ERROR_BROKEN_PIPE)
/// when it's empty with every write end closed. ReadFile's body, for the C runtime's _read.
pub(crate) fn pipe_read_bytes(h: HANDLE, n: u32) -> Option<Result<Vec<u8>, u32>> {
    let (pipe, write) = end(h)?;
    if write {
        return Some(Err(ERROR_ACCESS_DENIED));
    }
    let got = crate::gil::wait_until(
        None,
        || {
            let mut b = guard(&pipe);
            if b.data.is_empty() {
                if b.writers == 0 {
                    return Some(None);
                }
                if n == 0 {
                    return Some(Some(Vec::new()));
                }
                return None;
            }
            let k = (n as usize).min(b.data.len());
            Some(Some(
                std::iter::from_fn(|| b.data.pop_front())
                    .take(k)
                    .collect::<Vec<u8>>(),
            ))
        },
        || None,
    )
    .flatten();
    Some(got.ok_or(ERROR_BROKEN_PIPE))
}

/// WriteFile on a pipe end: Some(result) when `h` is one.
// provenance: wine-informed dlls/ntdll/unix/file.c NtWriteFile (pipes: server/named_pipe.c)
pub(crate) fn pipe_write(
    ctx: &mut Context,
    h: HANDLE,
    buf: u32,
    n: u32,
    written: u32,
) -> Option<bool> {
    let (pipe, write) = end(h)?;
    // Wine: WriteFile stores 0 in *written first.
    if written != 0 {
        ctx.memory.write::<u32>(written, 0);
    }
    if !write {
        super::set_last_error(ERROR_ACCESS_DENIED);
        return Some(false);
    }
    let Some(bytes) = crate::guest::bytes(&ctx.memory, buf, n as usize).map(|b| b.to_vec()) else {
        crate::guest::bad_pointer("WriteFile", buf);
        return Some(false);
    };
    if let Err(e) = write_to(&pipe, &bytes) {
        super::set_last_error(e);
        return Some(false);
    }
    if written != 0 {
        ctx.memory.write::<u32>(written, n);
    }
    Some(true)
}

/// Append to a pipe's buffer: Err(ERROR_NO_DATA) once every read end is closed.
fn write_to(pipe: &Arc<Mutex<PipeBuf>>, bytes: &[u8]) -> Result<(), u32> {
    {
        let mut b = guard(pipe);
        if b.readers == 0 {
            return Err(ERROR_NO_DATA);
        }
        b.data.extend(bytes);
    }
    crate::gil::signal();
    Ok(())
}

/// `bytes` into a pipe's write end: None when `h` isn't a pipe end, Err(ERROR_ACCESS_DENIED)
/// for a read end, Err(ERROR_NO_DATA) once every read end is closed. WriteFile's body, for the
/// C runtime's _write.
pub(crate) fn pipe_write_bytes(h: HANDLE, bytes: &[u8]) -> Option<Result<(), u32>> {
    let (pipe, write) = end(h)?;
    if !write {
        return Some(Err(ERROR_ACCESS_DENIED));
    }
    Some(write_to(&pipe, bytes))
}

/// PeekNamedPipe: copy what's buffered without taking it; the totals where asked. An anonymous
/// pipe is a byte stream: no bytes are left in a message (0, as Microsoft documents for byte
/// pipes; Wine stores MessageLength - count, which underflows for them). Empty with every write end closed is
/// ERROR_BROKEN_PIPE; a handle that isn't a pipe ERROR_INVALID_HANDLE.
// provenance: wine-informed dlls/kernelbase/sync.c PeekNamedPipe
#[win32_derive::dllexport]
pub fn PeekNamedPipe(
    ctx: &mut Context,
    hNamedPipe: u32,
    lpBuffer: u32,
    nBufferSize: u32,
    lpBytesRead: u32,
    lpTotalBytesAvail: u32,
    lpBytesLeftThisMessage: u32,
) -> bool {
    let Some((pipe, _)) = end(HANDLE::from_raw(hNamedPipe)) else {
        super::set_last_error(ERROR_INVALID_HANDLE);
        return false;
    };
    let (bytes, total) = {
        let b = guard(&pipe);
        if b.data.is_empty() && b.writers == 0 {
            drop(b);
            super::set_last_error(ERROR_BROKEN_PIPE);
            return false;
        }
        // Wine: the count is what fits in `nBufferSize`, stored even without a buffer to copy
        // to (server/named_pipe.c pipe_end_peek).
        let k = (nBufferSize as usize).min(b.data.len());
        (
            b.data.iter().take(k).copied().collect::<Vec<u8>>(),
            b.data.len() as u32,
        )
    };
    if lpBuffer != 0
        && !bytes.is_empty()
        && !crate::guest::write_bytes(&mut ctx.memory, lpBuffer, &bytes)
    {
        crate::guest::bad_pointer("PeekNamedPipe", lpBuffer);
        return false;
    }
    for (p, v) in [
        (lpBytesRead, bytes.len() as u32),
        (lpTotalBytesAvail, total),
        (lpBytesLeftThisMessage, 0),
    ] {
        if p != 0 {
            ctx.memory.write::<u32>(p, v);
        }
    }
    true
}
