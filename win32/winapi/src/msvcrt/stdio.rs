// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// open follows Wine (found by the provenance review, issue 628 follow-up); the rest is this
// project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/msvcrt/file.c:
//   Copyright 1996,1998 Marcus Meissner
//   Copyright 1996 Jukka Iivonen
//   Copyright 1997,2000 Uwe Bonnes
//   Copyright 2000 Jon Griffiths
//   Copyright 2004 Eric Pouech
//   Copyright 2004 Juan Lang
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! stdio and low-level I/O. FILE structures live in guest memory (the _iob array for the
//! first 20, as msvcrt has them) and carry the descriptor and EOF/error flags; descriptors map
//! to kernel32 file handles, so paths resolve as CreateFile's do. Streams are unbuffered:
//! every call reaches the host file, so positions are always the file's. Text mode translates
//! "\n" to "\r\n" on write, "\r\n" to "\n" on read and stops at Ctrl-Z, as msvcrt does.

use std::io::{Read, Seek, SeekFrom, Write};

use runtime::Context;

use super::{EBADF, EILSEQ, EINVAL, ENOENT, block, galloc, io_errno, ptr_size, set_errno, state};
use crate::kernel32::{self, Object};

mod fdio;
pub(super) use fdio::pioinfo_var;
pub use fdio::*;
mod fileextra;
pub use fileextra::*;

/// kernel32 errors a pipe end gives (winerror.h).
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_BROKEN_PIPE: u32 = 109;

const IOB_ENTRIES: u32 = 20;
/// FILE._flag bits.
const IOREAD: u32 = 0x1;
const IOWRT: u32 = 0x2;
const IOEOF: u32 = 0x10;
const IOERR: u32 = 0x20;
const IORW: u32 = 0x80;
const O_TEXT: i32 = 0x4000;
const O_BINARY: i32 = 0x8000;

/// A file descriptor.
pub(super) struct Fd {
    target: Target,
    text: bool,
    append: bool,
    /// A Ctrl-Z or the end was reached in text mode: reads give 0 until a seek.
    at_eof: bool,
    /// What _open asked for (1 read, 2 write, 3 both; access mode 3 is refused, issue 1324):
    /// reading or writing without it fails with EBADF, as the GENERIC_READ/WRITE handle's
    /// ReadFile/WriteFile does (tools/wineprobe/msvcrt_batch3).
    access: u8,
}

#[derive(Clone, Copy, PartialEq)]
enum Target {
    /// 0, 1, 2: the console (the host's standard output for 1 and 2).
    Console(u8),
    /// A kernel32 file handle.
    File(u32),
    /// A kernel32 pipe end (CreatePipe's, given to _open_osfhandle).
    Pipe(u32),
}

fn file_size(ctx: &Context) -> u32 {
    4 * ptr_size(ctx) + 16
}
/// Offsets of FILE's int fields: _ptr, _cnt, _base come first, pointer-sized.
fn flag_at(ctx: &Context, file: u32) -> u32 {
    file + 3 * ptr_size(ctx)
}
fn fd_at(ctx: &Context, file: u32) -> u32 {
    file + 3 * ptr_size(ctx) + 4
}

fn flags(ctx: &Context, file: u32) -> u32 {
    ctx.memory.read::<u32>(flag_at(ctx, file))
}
fn set_flags(ctx: &mut Context, file: u32, f: u32) {
    let at = flag_at(ctx, file);
    ctx.memory.write::<u32>(at, f);
}
fn file_fd(ctx: &Context, file: u32) -> i32 {
    ctx.memory.read::<i32>(fd_at(ctx, file))
}
/// Whether a FILE is open: _IOREAD, _IOWRT or _IORW set. Other bits don't count: a closed or
/// never-opened stream keeps _IOERR from a write to it, and fclose keeps its _file (Microsoft's
/// inuse(); Wine: dlls/msvcrt/file.c _fclose_nolock's test).
fn in_use(ctx: &Context, file: u32) -> bool {
    flags(ctx, file) & (IOREAD | IOWRT | IORW) != 0
}

/// The _iob array: stdin, stdout, stderr and 17 free FILEs.
pub(super) fn iob(ctx: &mut Context) -> u32 {
    let size = file_size(ctx);
    block(ctx, "_iob", size * IOB_ENTRIES, |ctx, iob| {
        let mut st = state();
        for (i, flag) in [IOREAD, IOWRT, IOWRT].into_iter().enumerate() {
            st.fds_set(
                i as i32,
                Fd {
                    target: Target::Console(i as u8),
                    text: true,
                    append: false,
                    at_eof: false,
                    access: 3,
                },
            );
            let file = iob + size * i as u32;
            init_file(ctx, file, flag, i as i32);
        }
        // The other entries stay zero, _file included (issue 0821: Microsoft's msvcrt.dll 6.00
        // and msvcr71 7.10, run natively, and Wine 12 all show iob[3..] file=0 flag=0:
        // tools/wineprobe/msvcrt_stdio_ms). A free entry is one with no flags (new_file).
    })
}

/// Set a FILE's flags and descriptor.
fn init_file(ctx: &mut Context, file: u32, flag: u32, fd: i32) {
    set_flags(ctx, file, flag);
    let at = fd_at(ctx, file);
    ctx.memory.write::<i32>(at, fd);
}

impl super::State {
    fn fds_set(&mut self, fd: i32, value: Fd) {
        let i = fd as usize;
        if self.fds.len() <= i {
            self.fds.resize_with(i + 1, || None);
        }
        self.fds[i] = Some(value);
    }

    fn fd(&mut self, fd: i32) -> Option<&mut Fd> {
        if fd < 0 {
            return None;
        }
        self.fds.get_mut(fd as usize).and_then(|f| f.as_mut())
    }
}

/// The standard descriptors exist from the start.
fn ensure_std(ctx: &mut Context) {
    iob(ctx);
}

/// A descriptor for `target`: the lowest free one (Wine: dlls/msvcrt/file.c msvcrt_alloc_fd,
/// fdstart), 0-2 included once closed; the standard ones are set up first.
fn new_fd(ctx: &mut Context, target: Target, text: bool, append: bool) -> i32 {
    ensure_std(ctx);
    let handle = target_handle(&target);
    let mut st = state();
    let fd = st
        .fds
        .iter()
        .position(|f| f.is_none())
        .unwrap_or(st.fds.len());
    st.fds_set(
        fd as i32,
        Fd {
            target,
            text,
            append,
            at_eof: false,
            access: 3,
        },
    );
    drop(st);
    set_std_handle(ctx, fd as i32, handle);
    fdio::pioinfo_sync(ctx, fd as i32);
    fd as i32
}

/// A free FILE: the first _iob entry not in use, then the extra ones, then a new one. The search
/// starts at _iob[0] (issue 1316): fclose(stdout) then fopen gives stdout's entry back, with
/// descriptor 1 (Microsoft's msvcrt 6.00 and msvcr71 7.10 and Wine: "fopen iob=1 fileno=1",
/// tools/wineprobe/msvcrt_iob_controlfp).
// Wine: dlls/msvcrt/file.c msvcrt_alloc_fp (from 0, or from 3 for _MSVCR_VER >= 140).
fn new_file(ctx: &mut Context) -> u32 {
    let base = iob(ctx);
    let size = file_size(ctx);
    let first = if super::version::msvcr_ver() >= 140 {
        3
    } else {
        0
    };
    for i in first..IOB_ENTRIES {
        let f = base + size * i;
        if !in_use(ctx, f) {
            return f;
        }
    }
    let extra = state().extra_files.clone();
    for f in extra {
        if !in_use(ctx, f) {
            return f;
        }
    }
    let f = galloc(ctx, size);
    state().extra_files.push(f);
    f
}

/// The host side of a descriptor's I/O.
fn with_file<R>(handle: u32, f: impl FnOnce(&mut host::fs::File) -> R) -> Option<R> {
    // (After a ReadFile of the handle waiting for a download: kernel32::lock_io.)
    let mut k = kernel32::lock_io(handle);
    match k.objects.get_mut(crate::HANDLE::from_raw(handle)) {
        Some(Object::File(file)) => Some(f(&mut file.get())),
        _ => None,
    }
}

fn fd_info(fd: i32) -> Option<(Target, bool, bool)> {
    let mut st = state();
    st.fd(fd).map(|f| (f.target, f.text, f.append))
}

/// _write: bytes to a descriptor, "\n" as "\r\n" in text mode. Returns `data.len()`.
fn fd_write(ctx: &mut Context, fd: i32, data: &[u8]) -> Result<usize, i32> {
    ensure_std(ctx);
    if state().fd(fd).is_some_and(|f| f.access & 2 == 0) {
        return Err(EBADF);
    }
    let Some((target, text, append)) = fd_info(fd) else {
        return Err(EBADF);
    };
    let translated;
    let bytes = if text && data.contains(&b'\n') {
        translated = data
            .iter()
            .flat_map(|&c| {
                if c == b'\n' {
                    vec![b'\r', b'\n']
                } else {
                    vec![c]
                }
            })
            .collect::<Vec<u8>>();
        &translated[..]
    } else {
        data
    };
    match target {
        Target::Console(0) => Err(EBADF),
        Target::Console(_) => {
            host::host().console_write(bytes);
            Ok(data.len())
        }
        Target::File(h) => with_file(h, |file| {
            if append {
                file.seek(SeekFrom::End(0))?;
            }
            file.write_all(bytes)
        })
        .unwrap_or(Err(std::io::ErrorKind::NotFound.into()))
        .map(|()| data.len())
        .map_err(|e| io_errno(&e)),
        // Wine: dlls/msvcrt/file.c _write (WriteFile; a read end's ERROR_ACCESS_DENIED is
        // EBADF, and msvcrt_set_errno maps ERROR_NO_DATA, no reader left, to EINVAL).
        Target::Pipe(h) => {
            match kernel32::pipe::pipe_write_bytes(crate::HANDLE::from_raw(h), bytes) {
                Some(Ok(())) => Ok(data.len()),
                Some(Err(ERROR_ACCESS_DENIED)) | None => Err(EBADF),
                Some(Err(_)) => Err(EINVAL),
            }
        }
    }
}

/// _read: up to `count` bytes into guest memory at `dst`; text mode drops the "\r" of
/// "\r\n" and ends at Ctrl-Z. Returns the bytes stored (0 at the end).
fn fd_read(ctx: &mut Context, fd: i32, dst: u32, count: u32) -> Result<u32, i32> {
    ensure_std(ctx);
    if state().fd(fd).is_some_and(|f| f.access & 1 == 0) {
        return Err(EBADF);
    }
    let Some((target, text, _)) = fd_info(fd) else {
        return Err(EBADF);
    };
    if count == 0 || state().fd(fd).is_some_and(|f| f.at_eof) {
        return Ok(0);
    }
    let h = match target {
        Target::Pipe(h) => return pipe_read(ctx, fd, h, dst, count, text),
        Target::File(h) => h,
        Target::Console(_) => return Ok(0), // no console input
    };
    // A buffer running past guest memory makes ReadFile fail with ERROR_NOACCESS, which the
    // CRT's error mapping turns into EINVAL (as pipe_read does): nothing is read, no host panic
    // (issue 1345).
    let Some(buf) = crate::guest::bytes_mut(&mut ctx.memory, dst, count as usize) else {
        crate::guest::bad_pointer("_read", dst);
        return Err(EINVAL);
    };
    let raw = with_file(h, |file| read_full(file, buf))
        .unwrap_or(Ok(0))
        .map_err(|e| io_errno(&e))?;
    if !text {
        return Ok(raw as u32);
    }
    // Text mode, as Microsoft documents _read: each "\r\n" becomes "\n" and Ctrl-Z ends the
    // file. A "\r" that is the last byte read needs the next one to tell: it is read, and
    // given back to the file unless it is the "\n".
    let mut kept = 0;
    let mut eof = raw == 0;
    for i in 0..raw {
        let c = buf[i];
        if c == 0x1a {
            eof = true;
            break;
        }
        if c == b'\r' {
            let next = if i + 1 < raw {
                Some(buf[i + 1])
            } else {
                let mut one = [0u8];
                match with_file(h, |file| file.read(&mut one)) {
                    Some(Ok(1)) if one[0] == b'\n' => {
                        buf[kept] = b'\n';
                        kept += 1;
                        continue;
                    }
                    Some(Ok(1)) => {
                        let _ = with_file(h, |file| file.seek(SeekFrom::Current(-1)));
                        None
                    }
                    _ => None,
                }
            };
            if next == Some(b'\n') {
                continue; // the "\n" comes next
            }
        }
        buf[kept] = c;
        kept += 1;
    }
    if eof {
        if let Some(f) = state().fd(fd) {
            f.at_eof = true;
        }
    }
    Ok(kept as u32)
}

/// _read from a pipe end: what the pipe holds (waiting for a writer while it's empty), 0 once
/// it's empty with no writer left.
// Wine: dlls/msvcrt/file.c read (ERROR_BROKEN_PIPE is the end of the file). Text mode turns "\r\n" into "\n" and ends at Ctrl-Z.
fn pipe_read(
    ctx: &mut Context,
    fd: i32,
    h: u32,
    dst: u32,
    count: u32,
    text: bool,
) -> Result<u32, i32> {
    let bytes = match kernel32::pipe::pipe_read_bytes(crate::HANDLE::from_raw(h), count) {
        Some(Ok(bytes)) => bytes,
        Some(Err(ERROR_BROKEN_PIPE)) => return Ok(0),
        // Wine: ERROR_ACCESS_DENIED (a write end) is EBADF.
        Some(Err(_)) | None => return Err(EBADF),
    };
    let mut out = Vec::with_capacity(bytes.len());
    if text {
        // A "\r" that ends what the pipe held stays: Wine reads one more byte to look (and
        // keeps it in the descriptor's lookahead), which this doesn't (issue 1335).
        if bytes.last() == Some(&b'\r') {
            crate::faked::faked!(
                kind: "differs",
                "msvcrt",
                "_read of a text-mode pipe: a CR ending the data read stays CR (Wine looks at the next byte for LF)"
            );
        }
        for (i, &c) in bytes.iter().enumerate() {
            if c == 0x1a {
                // Wine: WX_ATEOF, so later reads give 0.
                if let Some(f) = state().fd(fd) {
                    f.at_eof = true;
                }
                break;
            }
            if c == b'\r' && bytes.get(i.wrapping_add(1)) == Some(&b'\n') {
                continue;
            }
            out.push(c);
        }
        // The raw bytes go into the buffer first and are translated in place, so what follows
        // the count is what was read there (Microsoft's 6.00 and 7.10: "_read(text pipe)=4 61
        // 0d 0a 62 62 1a 63", tools/wineprobe/msvcrt_file_exports).
        if !crate::guest::write_bytes(&mut ctx.memory, dst, &bytes) {
            return Err(EINVAL);
        }
    } else {
        out = bytes;
    }
    if !crate::guest::write_bytes(&mut ctx.memory, dst, &out) {
        return Err(EINVAL);
    }
    Ok(out.len() as u32)
}

fn read_full(file: &mut host::fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut total = 0;
    while total < buf.len() {
        match file.read(&mut buf[total..])? {
            0 => break,
            n => total += n,
        }
    }
    Ok(total)
}

/// Seek a descriptor; a real move (not a query of the position) clears its EOF state.
fn fd_seek(fd: i32, pos: SeekFrom) -> Result<u64, i32> {
    let Some((target, _, _)) = fd_info(fd) else {
        return Err(EBADF);
    };
    let Target::File(h) = target else {
        return Err(EBADF);
    };
    let r = with_file(h, |file| file.seek(pos)).unwrap_or(Ok(0));
    if pos != SeekFrom::Current(0) {
        if let Some(f) = state().fd(fd) {
            f.at_eof = false;
        }
    }
    r.map_err(|_| EINVAL)
}

/// Point kernel32's standard handle for descriptor 0, 1 or 2 at `handle` (0: none).
// Wine: dlls/msvcrt/file.c msvcrt_set_fd and msvcrt_free_fd (SetStdHandle for fd < 3).
fn set_std_handle(ctx: &mut Context, fd: i32, handle: u32) {
    let which = match fd {
        0 => -10i32,
        1 => -11,
        2 => -12,
        _ => return,
    };
    kernel32::SetStdHandle(ctx, which as u32, handle);
}

/// The handle kernel32 knows a descriptor's target by (the console's are GetStdHandle's values).
fn target_handle(target: &Target) -> u32 {
    match *target {
        Target::Console(i) => 0xF11E_0001u32.wrapping_add(u32::from(i)),
        Target::File(h) | Target::Pipe(h) => h,
    }
}

fn fd_close(ctx: &mut Context, fd: i32) -> bool {
    let Ok(i) = usize::try_from(fd) else {
        return false;
    };
    let Some(f) = state().fds.get_mut(i).and_then(|f| f.take()) else {
        return false;
    };
    match f.target {
        // The OS handle goes with the descriptor unless DuplicateHandle made another reference
        // to it (the same value: kernel32's count, review of 4cb25af6).
        Target::File(h) => {
            if !kernel32::take_duplicate(h) {
                kernel32::lock_io(h)
                    .objects
                    .remove(crate::HANDLE::from_raw(h));
            }
        }
        // Wine: dlls/msvcrt/file.c _close (CloseHandle: a duplicated pipe end stays open).
        Target::Pipe(h) => {
            kernel32::CloseHandle(ctx, crate::HANDLE::from_raw(h));
        }
        Target::Console(_) => {}
    }
    set_std_handle(ctx, fd, 0);
    fdio::pioinfo_sync(ctx, fd);
    true
}

/// Where printf-style output goes.
pub(super) enum FileOut {
    Stdout,
    File(u32),
}

/// Whether `out` is open in text mode (false for binary streams).
pub(super) fn is_text_out(ctx: &mut Context, out: &FileOut) -> bool {
    let file = match *out {
        FileOut::Stdout => iob(ctx).wrapping_add(file_size(ctx)),
        FileOut::File(f) => f,
    };
    text_stream(ctx, file)
}

pub(super) fn write_out(ctx: &mut Context, out: FileOut, data: &[u8]) -> Result<(), ()> {
    let file = match out {
        FileOut::Stdout => iob(ctx) + file_size(ctx),
        FileOut::File(f) => f,
    };
    if file_write(ctx, file, data) == data.len() {
        Ok(())
    } else {
        Err(())
    }
}

fn file_write(ctx: &mut Context, file: u32, data: &[u8]) -> usize {
    if file == 0 {
        return 0;
    }
    // A stream that isn't open: nothing written, _IOERR set, errno untouched (Microsoft's
    // msvcrt.dll 6.00 and msvcr71 7.10 natively: "unused fputc=-1 errno=0 flag=20",
    // tools/wineprobe/msvcrt_iob_unused).
    if !in_use(ctx, file) {
        set_flags(ctx, file, IOERR);
        return 0;
    }
    let fd = file_fd(ctx, file);
    match fd_write(ctx, fd, data) {
        Ok(n) => n,
        Err(e) => {
            let f = flags(ctx, file);
            set_flags(ctx, file, f | IOERR);
            set_errno(ctx, e);
            0
        }
    }
}

/// Read into guest memory through a FILE, setting its EOF and error flags.
fn file_read(ctx: &mut Context, file: u32, dst: u32, count: u32) -> u32 {
    // A stream that isn't open reads nothing, flags and errno untouched (Microsoft's _filbuf
    // returns EOF for a stream not in use: msvcrt.dll 6.00 and msvcr71 7.10 natively, "unused
    // fgetc=-1 errno=0 flag=0", tools/wineprobe/msvcrt_iob_unused). Its _file 0 is not stdin.
    if !in_use(ctx, file) {
        return 0;
    }
    let fd = file_fd(ctx, file);
    let mut total = 0;
    // ungetc's bytes come first (Wine: they sit in the stream buffer ahead of _ptr).
    while total < count {
        let Some(c) = super::state().pushback.get_mut(&file).and_then(|v| v.pop()) else {
            break;
        };
        ctx.memory.write::<u8>(dst.wrapping_add(total), c);
        total = total.wrapping_add(1);
    }
    while total < count {
        match fd_read(ctx, fd, dst + total, count - total) {
            Ok(0) => {
                let f = flags(ctx, file);
                set_flags(ctx, file, f | IOEOF);
                break;
            }
            Ok(n) => total += n,
            Err(e) => {
                let f = flags(ctx, file);
                set_flags(ctx, file, f | IOERR);
                set_errno(ctx, e);
                break;
            }
        }
    }
    total
}

/// Everything is written through at once: nothing to flush.
pub(super) fn flush_all(_ctx: &mut Context) {}

// provenance: wine-port dlls/msvcrt/file.c msvcrt_get_flags (lines 1687-1760) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// msvcrt's fopen modes: r w a, +, b t (else _fmode's default).
fn open(ctx: &mut Context, path: &str, mode: &str) -> Option<(i32, u32)> {
    let mode = mode.trim_start_matches(' ');
    let plus = mode.contains('+');
    let (mut opts, stream) = (host::fs::OpenOptions::new(), if plus { IORW } else { 0 });
    let (stream, append) = match mode.chars().next() {
        Some('r' | 'R') => {
            opts.read(true).write(plus);
            (stream | if plus { 0 } else { IOREAD }, false)
        }
        Some('w' | 'W') => {
            opts.read(plus).write(true).create(true).truncate(true);
            (stream | if plus { 0 } else { IOWRT }, false)
        }
        Some('a' | 'A') => {
            opts.read(plus).write(true).create(true);
            (stream | if plus { 0 } else { IOWRT }, true)
        }
        _ => {
            set_errno(ctx, EINVAL);
            return None;
        }
    };
    let fmode = super::data_export(ctx, "_fmode")
        .map(|a| ctx.memory.read::<i32>(a))
        .unwrap_or(O_TEXT);
    let mut text = fmode & O_BINARY == 0;
    if mode.contains("ccs=") {
        // Wine: dlls/msvcrt/file.c msvcrt_get_flags (ccs=UNICODE, UTF-8, UTF-16LE: a BOM and
        // wide text translation).
        crate::faked::faked!(
            kind: "flag",
            "msvcrt",
            "fopen ccs= ignored: opened as plain text (no BOM, no UTF-16/UTF-8 translation; issue 1352)"
        );
    }
    for c in mode[1..].split(',').next().unwrap_or("").chars() {
        match c {
            'b' | 'B' => text = false,
            't' => text = true,
            _ => {}
        }
    }
    // A change to a file THESEUS_OVERLAY supplies goes to a real copy, never the shared
    // overlay ("w" replaces it; "a" and "+" keep its contents).
    let host_path = if mode.starts_with(['r', 'R']) && !plus {
        // A directory only the overlay has: EACCES, as _open gives (issue 1268).
        if kernel32::overlay_only_dir(path) {
            super::path::set_oserr(ctx, 5);
            return None;
        }
        kernel32::resolve_path(path)
    } else {
        match kernel32::resolve_for_write(path, !mode.starts_with(['w', 'W'])) {
            Ok(p) => p,
            Err(code) => {
                // A directory only the overlay has (issue 1268): EACCES.
                super::path::set_oserr(ctx, code);
                return None;
            }
        }
    };
    match opts.open(&host_path) {
        Ok(file) => {
            let h = kernel32::lock()
                .objects
                .add(Object::File(file.into()))
                .to_raw();
            let fd = new_fd(ctx, Target::File(h), text, append);
            Some((fd, stream))
        }
        Err(e) => {
            log::trace!("fopen({path:?} => {host_path:?}, {mode:?}): {e}");
            set_errno(ctx, io_errno(&e));
            None
        }
    }
}

fn file_from(ctx: &mut Context, file: u32, fd: i32, stream: u32) -> u32 {
    let size = file_size(ctx);
    ctx.memory[file..][..size as usize].fill(0);
    init_file(ctx, file, stream, fd);
    file
}

fn read_wide(ctx: &Context, addr: u32) -> String {
    String::from_utf16_lossy(&ctx.memory.read_wstr(addr).into_vec())
}

#[win32_derive::dllexport(cdecl)]
pub fn fopen(ctx: &mut Context, path: u32, mode: u32) -> u32 {
    let (path, mode) = (ctx.memory.read_str(path), ctx.memory.read_str(mode));
    let Some((fd, stream)) = open(ctx, &path, &mode) else {
        return 0;
    };
    let file = new_file(ctx);
    file_from(ctx, file, fd, stream)
}

#[win32_derive::dllexport(cdecl)]
pub fn _wfopen(ctx: &mut Context, path: u32, mode: u32) -> u32 {
    let (path, mode) = (read_wide(ctx, path), read_wide(ctx, mode));
    let Some((fd, stream)) = open(ctx, &path, &mode) else {
        return 0;
    };
    let file = new_file(ctx);
    file_from(ctx, file, fd, stream)
}

fn reopen(ctx: &mut Context, path: String, mode: String, file: u32) -> u32 {
    if file == 0 {
        return 0;
    }
    // Wine: _wfreopen fcloses the stream first, which leaves a stream not in use alone: its kept
    // _file may be another stream's descriptor by now (crtcov13 review round 2). A stream in use
    // has its descriptor closed whatever its number, so the new file takes the lowest free one:
    // freopen of stdout keeps descriptor 1 (issue 0912; Microsoft's msvcrt 6.00 and msvcr71 7.10
    // and Wine: tools/wineprobe/msvcrt_retro_minor2).
    if in_use(ctx, file) {
        let fd = file_fd(ctx, file);
        fd_close(ctx, fd);
    }
    super::state().pushback.remove(&file);
    set_flags(ctx, file, 0);
    match open(ctx, &path, &mode) {
        Some((fd, stream)) => file_from(ctx, file, fd, stream),
        None => 0,
    }
}

// Wine: dlls/msvcrt/file.c freopen (_wfreopen: the stream is closed, its descriptor with it,
// then opened again on the lowest free descriptor).
#[win32_derive::dllexport(cdecl)]
pub fn freopen(ctx: &mut Context, path: u32, mode: u32, file: u32) -> u32 {
    let (path, mode) = (ctx.memory.read_str(path), ctx.memory.read_str(mode));
    reopen(ctx, path, mode, file)
}

// Wine: dlls/msvcrt/file.c _wfreopen (as freopen).
#[win32_derive::dllexport(cdecl)]
pub fn _wfreopen(ctx: &mut Context, path: u32, mode: u32, file: u32) -> u32 {
    let (path, mode) = (read_wide(ctx, path), read_wide(ctx, mode));
    reopen(ctx, path, mode, file)
}

#[win32_derive::dllexport(cdecl)]
pub fn _fdopen(ctx: &mut Context, fd: i32, mode: u32) -> u32 {
    ensure_std(ctx);
    if fd_info(fd).is_none() {
        set_errno(ctx, EBADF);
        return 0;
    }
    let mode = ctx.memory.read_str(mode);
    let plus = mode.contains('+');
    let stream = match mode.chars().next() {
        _ if plus => IORW,
        Some('r') => IOREAD,
        _ => IOWRT,
    };
    let file = new_file(ctx);
    file_from(ctx, file, fd, stream)
}

// Wine: dlls/msvcrt/file.c fclose (_fclose_nolock: the stream buffer, and with it ungetc's
// bytes, is released; NULL is EOF and EINVAL; a stream not in use gets _flag 0 and EOF, errno
// untouched, and its descriptor stays: "stale fclose=-1 errno=0 flag=0",
// tools/wineprobe/msvcrt_stale_file).
#[win32_derive::dllexport(cdecl)]
pub fn fclose(ctx: &mut Context, file: u32) -> i32 {
    if file == 0 {
        set_errno(ctx, EINVAL);
        return -1;
    }
    if !in_use(ctx, file) {
        set_flags(ctx, file, 0);
        return -1;
    }
    let fd = file_fd(ctx, file);
    let err = flags(ctx, file) & IOERR != 0;
    super::state().pushback.remove(&file);
    // _file keeps the closed descriptor (Microsoft natively and Wine 12: "after fclose file=3
    // flag=0", tools/wineprobe/msvcrt_iob_unused); the cleared flags mark the entry free.
    set_flags(ctx, file, 0);
    if !fd_close(ctx, fd) || err { -1 } else { 0 }
}

#[win32_derive::dllexport(cdecl)]
pub fn fflush(_ctx: &mut Context, _file: u32) -> i32 {
    0
}

/// Buffering modes don't apply to unbuffered streams.
#[win32_derive::dllexport(cdecl)]
pub fn setvbuf(_ctx: &mut Context, _file: u32, _buf: u32, mode: i32, _size: u32) -> i32 {
    if matches!(mode, 0 | 0x40 | 4) { 0 } else { -1 }
}

#[win32_derive::dllexport(cdecl)]
pub fn fread(ctx: &mut Context, buf: u32, size: u32, count: u32, file: u32) -> u32 {
    let total = size.saturating_mul(count);
    if total == 0 {
        return 0;
    }
    file_read(ctx, file, buf, total) / size
}

// Wine: dlls/msvcrt/file.c fwrite (_fwrite_nolock: size * count bytes, the count of whole items
// written).
#[win32_derive::dllexport(cdecl)]
pub fn fwrite(ctx: &mut Context, buf: u32, size: u32, count: u32, file: u32) -> u32 {
    let total = size.saturating_mul(count);
    if total == 0 {
        return 0;
    }
    // A size * count past guest memory (Wine's file.c test passes a failed conversion's
    // length) faults in Microsoft's and Wine's memcpy: nothing is written here.
    let Some(data) = crate::guest::bytes(&ctx.memory, buf, total as usize).map(<[u8]>::to_vec)
    else {
        crate::guest::bad_pointer("fwrite", buf);
        return 0;
    };
    file_write(ctx, file, &data) as u32 / size
}

#[win32_derive::dllexport(cdecl)]
pub fn fputs(ctx: &mut Context, s: u32, file: u32) -> i32 {
    let data = ctx.memory.read_cstr(s).to_vec();
    if file_write(ctx, file, &data) == data.len() {
        0
    } else {
        -1
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn puts(ctx: &mut Context, s: u32) -> i32 {
    let mut data = ctx.memory.read_cstr(s).to_vec();
    data.push(b'\n');
    let out = iob(ctx) + file_size(ctx);
    if file_write(ctx, out, &data) == data.len() {
        0
    } else {
        -1
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn fputc(ctx: &mut Context, c: i32, file: u32) -> i32 {
    if file_write(ctx, file, &[c as u8]) == 1 {
        c & 0xff
    } else {
        -1
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn putc(ctx: &mut Context, c: i32, file: u32) -> i32 {
    fputc(ctx, c, file)
}

// Wine: dlls/msvcrt/file.c fgetc (the next byte of the stream, EOF at its end or on an error).
// The byte is read into the thread block's own scratch slot, past _wasctime's text (issue 0910).
#[win32_derive::dllexport(cdecl)]
pub fn fgetc(ctx: &mut Context, file: u32) -> i32 {
    let tmp = super::tls(ctx).wrapping_add(super::Tls::SCRATCH);
    if file_read(ctx, file, tmp, 1) == 1 {
        ctx.memory.read::<u8>(tmp) as i32
    } else {
        -1
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn getc(ctx: &mut Context, file: u32) -> i32 {
    fgetc(ctx, file)
}

/// A line, with its "\n", of at most n-1 characters.
#[win32_derive::dllexport(cdecl)]
pub fn fgets(ctx: &mut Context, buf: u32, n: i32, file: u32) -> u32 {
    let mut i = 0u32;
    while (i as i32) < n - 1 {
        if file_read(ctx, file, buf + i, 1) != 1 {
            break;
        }
        i += 1;
        if ctx.memory.read::<u8>(buf + i - 1) == b'\n' {
            break;
        }
    }
    if i == 0 && n > 1 {
        return 0;
    }
    if n > 0 {
        ctx.memory.write::<u8>(buf + i, 0);
    }
    buf
}

#[win32_derive::dllexport(cdecl)]
pub fn feof(ctx: &mut Context, file: u32) -> i32 {
    (flags(ctx, file) & IOEOF) as i32
}

#[win32_derive::dllexport(cdecl)]
pub fn ferror(ctx: &mut Context, file: u32) -> i32 {
    (flags(ctx, file) & IOERR) as i32
}

#[win32_derive::dllexport(cdecl)]
pub fn clearerr(ctx: &mut Context, file: u32) {
    let f = flags(ctx, file);
    set_flags(ctx, file, f & !(IOEOF | IOERR));
}

fn seek_file(ctx: &mut Context, file: u32, pos: SeekFrom) -> i32 {
    // A stream that isn't open: -1 and EINVAL (Microsoft natively: "unused fseek=-1 errno=22",
    // tools/wineprobe/msvcrt_iob_unused; Wine 12 gives 0).
    if !in_use(ctx, file) {
        set_errno(ctx, EINVAL);
        return -1;
    }
    let fd = file_fd(ctx, file);
    match fd_seek(fd, pos) {
        Ok(_) => {
            // Wine: fseek discards the buffer, and with it what ungetc pushed back.
            super::state().pushback.remove(&file);
            let f = flags(ctx, file) & !IOEOF;
            // A read/write stream can switch direction after a seek.
            let f = if f & IORW != 0 {
                f & !(IOREAD | IOWRT)
            } else {
                f
            };
            set_flags(ctx, file, f);
            0
        }
        Err(e) => {
            set_errno(ctx, e);
            -1
        }
    }
}

fn whence(offset: i64, origin: i32) -> Option<SeekFrom> {
    Some(match origin {
        0 if offset >= 0 => SeekFrom::Start(offset as u64),
        1 => SeekFrom::Current(offset),
        2 => SeekFrom::End(offset),
        _ => return None,
    })
}

#[win32_derive::dllexport(cdecl)]
pub fn fseek(ctx: &mut Context, file: u32, offset: i32, origin: i32) -> i32 {
    // Wine: dlls/msvcrt/file.c _fseeki64_nolock turns SEEK_CUR into SEEK_SET from _ftelli64, so
    // the position ungetc's bytes stand for counts (issue 0597).
    let (offset, origin) = if origin == 1 {
        let p = logical_tell(ctx, file);
        if p < 0 {
            return -1;
        }
        (p.saturating_add(offset as i64), 0)
    } else {
        (offset as i64, origin)
    };
    match whence(offset, origin) {
        Some(pos) => seek_file(ctx, file, pos),
        None => {
            set_errno(ctx, EINVAL);
            -1
        }
    }
}

fn tell(ctx: &mut Context, file: u32) -> i64 {
    // A stream that isn't open is at 0 (Microsoft natively and Wine 12: "unused ftell=0
    // errno=0", tools/wineprobe/msvcrt_iob_unused), not wherever descriptor 0 is.
    if !in_use(ctx, file) {
        return 0;
    }
    let fd = file_fd(ctx, file);
    match fd_seek(fd, SeekFrom::Current(0)) {
        Ok(p) => p as i64,
        Err(e) => {
            set_errno(ctx, e);
            -1
        }
    }
}

/// The stream's position: the descriptor's less the bytes ungetc pushed back (Wine's _ftelli64:
/// less _cnt), -1 on error.
fn logical_tell(ctx: &mut Context, file: u32) -> i64 {
    let p = tell(ctx, file);
    if p < 0 {
        return -1;
    }
    // Wine: dlls/msvcrt/file.c _ftelli64_nolock: in text mode each '\n' still buffered stood
    // for "\r\n" on disk, so it counts twice (issue 0597).
    let text = text_stream(ctx, file);
    let back = super::state().pushback.get(&file).map_or(0i64, |v| {
        v.iter().fold(0i64, |n, &b| {
            n.saturating_add(if text && b == b'\n' { 2 } else { 1 })
        })
    });
    p.saturating_sub(back).max(0)
}

// Wine: dlls/msvcrt/file.c ftell (_ftelli64: the descriptor's position less what the stream
// buffer still holds, here ungetc's bytes) (tools/wineprobe/msvcrt_batch7).
#[win32_derive::dllexport(cdecl)]
pub fn ftell(ctx: &mut Context, file: u32) -> i32 {
    logical_tell(ctx, file) as i32
}

// provenance: wine-informed dlls/msvcrt/file.c _ungetc_nolock _fgetwc_nolock _fputwc_nolock _ungetwc_nolock _fseeki64_nolock (LGPL-2.1-or-later)
/// ungetc: push `c` back for the next read. Streams here are unbuffered, so the pushback is a
/// host-side stack rather than the bytes before _ptr; Wine accepts as many as were read from the
/// current buffer, here there is no limit.
// Wine: dlls/msvcrt/file.c _ungetc_nolock: EOF for c == EOF or a stream that isn't reading
// (_IOREAD, or _IORW without _IOWRT); stores (char)c, clears _IOERR|_IOEOF, sets _IOREAD,
// returns c (tools/wineprobe/msvcrt_batch7).
#[win32_derive::dllexport(cdecl)]
pub fn ungetc(ctx: &mut Context, c: i32, file: u32) -> i32 {
    if file == 0 {
        set_errno(ctx, EINVAL);
        return -1;
    }
    let f = flags(ctx, file);
    if c == -1 || !(f & IOREAD != 0 || (f & IORW != 0 && f & IOWRT == 0)) {
        return -1;
    }
    let depth = {
        let mut st = super::state();
        let v = st.pushback.entry(file).or_default();
        v.push(c as u8);
        v.len()
    };
    if depth > 1 {
        crate::faked::faked!(
            kind: "differs",
            "msvcrt",
            "ungetc: pushback depth has no limit (Wine: as many bytes as were read from the stream buffer)"
        );
    }
    set_flags(ctx, file, (f & !(IOERR | IOEOF)) | IOREAD);
    // provenance: clean Microsoft msvcrt.dll 6.00 / msvcr71.dll 7.10 ungetc (observed)
    // Microsoft's runtimes return the byte pushed back ((unsigned char)c: ungetc(0x141) is 65,
    // ungetc(-2) 254); Wine returns c (issue 0732, tools/wineprobe/msvcrt_ms).
    if super::ms::ms_crt_for(ctx) {
        c & 0xff
    } else {
        c
    }
}

/// Whether the stream's descriptor converts characters through the ANSI code page (text mode),
/// as against reading and writing wchar_t's two bytes (binary).
fn text_stream(ctx: &Context, file: u32) -> bool {
    let fd = file_fd(ctx, file);
    let st = super::state();
    usize::try_from(fd)
        .ok()
        .and_then(|i| st.fds.get(i))
        .and_then(|f| f.as_ref())
        .is_some_and(|f| f.text)
}

/// fgetwc: in text mode one byte widened as the C locale's mbtowc does (Latin-1); in binary mode
/// two bytes, little-endian. WEOF (0xffff) at the end.
// Wine: dlls/msvcrt/file.c _fgetwc_nolock (mbtowc of one or, for a lead byte, two bytes in
// text mode; else the two bytes of a wchar_t) (tools/wineprobe/msvcrt_batch7).
#[win32_derive::dllexport(cdecl)]
pub fn fgetwc(ctx: &mut Context, file: u32) -> u32 {
    if text_stream(ctx, file) {
        let c = fgetc(ctx, file);
        if c < 0 {
            return 0xffff;
        }
        return c as u32; // mbtowc in the C locale: the byte itself
    }
    let lo = fgetc(ctx, file);
    if lo < 0 {
        return 0xffff;
    }
    let hi = fgetc(ctx, file);
    if hi < 0 {
        return 0xffff;
    }
    (lo as u32) | ((hi as u32) << 8)
}

// Wine: dlls/msvcrt/file.c getwc (fgetwc).
#[win32_derive::dllexport(cdecl)]
pub fn getwc(ctx: &mut Context, file: u32) -> u32 {
    fgetwc(ctx, file)
}

/// fputwc: in text mode the C locale's byte for the character (WEOF above U+00FF), in
/// binary mode its two bytes.
// Wine: dlls/msvcrt/file.c _fputwc_nolock (wctomb then fwrite in ANSI text mode, else the
// wchar_t's bytes) (tools/wineprobe/msvcrt_batch7).
#[win32_derive::dllexport(cdecl)]
pub fn fputwc(ctx: &mut Context, wc: u32, file: u32) -> u32 {
    let wc = wc & 0xffff;
    let data = if text_stream(ctx, file) {
        // wctomb in the C locale (lc_codepage 0): the low byte, EILSEQ above U+00FF.
        match u8::try_from(wc) {
            Ok(b) => vec![b],
            Err(_) => {
                set_errno(ctx, EILSEQ);
                return 0xffff;
            }
        }
    } else {
        (wc as u16).to_le_bytes().to_vec()
    };
    if file_write(ctx, file, &data) == data.len() {
        wc
    } else {
        0xffff
    }
}

// Wine: dlls/msvcrt/file.c fputwc (msvcrt.spec: putwc is fputwc).
#[win32_derive::dllexport(cdecl)]
pub fn putwc(ctx: &mut Context, wc: u32, file: u32) -> u32 {
    fputwc(ctx, wc, file)
}

/// ungetwc: the character's C-locale byte in text mode, its two bytes in binary mode.
// Wine: dlls/msvcrt/file.c _ungetwc_nolock (WEOF for WEOF or an unmappable character; the bytes
// are pushed back last first) (tools/wineprobe/msvcrt_batch7).
#[win32_derive::dllexport(cdecl)]
pub fn ungetwc(ctx: &mut Context, wc: u32, file: u32) -> u32 {
    if file == 0 {
        set_errno(ctx, EINVAL);
        return 0xffff;
    }
    let wc = wc & 0xffff;
    if wc == 0xffff {
        return 0xffff;
    }
    let bytes = if text_stream(ctx, file) {
        // wctomb in the C locale (lc_codepage 0): the low byte, EILSEQ above U+00FF.
        match u8::try_from(wc) {
            Ok(b) => vec![b],
            Err(_) => {
                set_errno(ctx, EILSEQ);
                return 0xffff;
            }
        }
    } else {
        (wc as u16).to_le_bytes().to_vec()
    };
    for &b in bytes.iter().rev() {
        if ungetc(ctx, i32::from(b), file) != i32::from(b) {
            return 0xffff;
        }
    }
    wc
}

#[win32_derive::dllexport(cdecl)]
pub fn rewind(ctx: &mut Context, file: u32) {
    seek_file(ctx, file, SeekFrom::Start(0));
    clearerr(ctx, file);
}

// Wine: dlls/msvcrt/file.c fgetpos (*pos = _ftelli64(file)) (issue 0597).
#[win32_derive::dllexport(cdecl)]
pub fn fgetpos(ctx: &mut Context, file: u32, pos: u32) -> i32 {
    let p = logical_tell(ctx, file);
    if p < 0 {
        return -1;
    }
    ctx.memory.write::<i64>(pos, p);
    0
}

// Wine: dlls/msvcrt/file.c fsetpos (_fseeki64 to *pos, SEEK_SET)
#[win32_derive::dllexport(cdecl)]
pub fn fsetpos(ctx: &mut Context, file: u32, pos: u32) -> i32 {
    let p = ctx.memory.read::<i64>(pos);
    match whence(p, 0) {
        Some(pos) => seek_file(ctx, file, pos),
        // A negative position: -1 and EINVAL (issue 0835: Microsoft 6.00/7.10 natively and Wine
        // 12, fsetpos(-5)=-1 errno=22: tools/wineprobe/msvcrt_stdio_ms).
        None => {
            set_errno(ctx, EINVAL);
            -1
        }
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn _fileno(ctx: &mut Context, file: u32) -> i32 {
    file_fd(ctx, file)
}

#[win32_derive::dllexport(cdecl)]
pub fn __iob_func(ctx: &mut Context) -> u32 {
    iob(ctx)
}

#[win32_derive::dllexport(cdecl)]
pub fn _read(ctx: &mut Context, fd: i32, buf: u32, count: u32) -> i32 {
    match fd_read(ctx, fd, buf, count) {
        Ok(n) => n as i32,
        Err(e) => {
            set_errno(ctx, e);
            -1
        }
    }
}

// Wine: dlls/msvcrt/file.c _write
#[win32_derive::dllexport(cdecl)]
pub fn _write(ctx: &mut Context, fd: i32, buf: u32, count: u32) -> i32 {
    // A descriptor that can't be written is EBADF whatever the buffer (issue 1359).
    ensure_std(ctx);
    if state().fd(fd).is_some_and(|f| f.access & 2 == 0) || fd_info(fd).is_none() {
        set_errno(ctx, EBADF);
        return -1;
    }
    // As fd_read: a buffer past guest memory is EINVAL with nothing written (issue 1345); a
    // count of 0 touches no memory, so any pointer gives 0.
    let data = if count == 0 {
        Some(Vec::new())
    } else {
        crate::guest::bytes(&ctx.memory, buf, count as usize).map(<[u8]>::to_vec)
    };
    let Some(data) = data else {
        crate::guest::bad_pointer("_write", buf);
        set_errno(ctx, EINVAL);
        return -1;
    };
    match fd_write(ctx, fd, &data) {
        Ok(n) => n as i32,
        Err(e) => {
            set_errno(ctx, e);
            -1
        }
    }
}

// Wine: dlls/msvcrt/file.c _close (-1 with EBADF for a descriptor not open, negative ones
// included; msvcrt_free_fd clears the standard handle of descriptor 0-2).
#[win32_derive::dllexport(cdecl)]
pub fn _close(ctx: &mut Context, fd: i32) -> i32 {
    if fd_close(ctx, fd) {
        0
    } else {
        set_errno(ctx, EBADF);
        -1
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn _lseek(ctx: &mut Context, fd: i32, offset: i32, origin: i32) -> i32 {
    match whence(offset as i64, origin).map(|p| fd_seek(fd, p)) {
        Some(Ok(p)) => p as i32,
        Some(Err(e)) => {
            set_errno(ctx, e);
            -1
        }
        None => {
            set_errno(ctx, EINVAL);
            -1
        }
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn _filelengthi64(ctx: &mut Context, fd: i32) -> i64 {
    let cur = fd_seek(fd, SeekFrom::Current(0));
    let end = fd_seek(fd, SeekFrom::End(0));
    match (cur, end) {
        (Ok(cur), Ok(end)) => {
            let _ = fd_seek(fd, SeekFrom::Start(cur));
            end as i64
        }
        (_, Err(e)) | (Err(e), _) => {
            set_errno(ctx, e);
            -1
        }
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn _filelength(ctx: &mut Context, fd: i32) -> i32 {
    _filelengthi64(ctx, fd) as i32
}

/// msvcrt's st_mode bits.
const S_IFDIR: u16 = 0o040000;
const S_IFREG: u16 = 0o100000;

/// The size and kind of a path, if it exists.
fn stat_path(path: &str) -> Option<(u64, bool)> {
    let p = kernel32::resolve_path(path);
    if host::fs::is_dir(&p) {
        return Some((0, true));
    }
    let mut f = host::fs::OpenOptions::new().read(true).open(&p).ok()?;
    Some((f.seek(SeekFrom::End(0)).ok()?, false))
}

// provenance: wine-informed dlls/msvcrt/file.c _wstat64
/// What _stat and _stat64 report: (size, st_mode, drive number), or None for ENOENT.
// Wine: dlls/msvcrt/file.c _wstat64: trailing blanks are dropped; "X:" alone and (msvcrt before
// msvcr140) a trailing '\' or '/' not after ':' are ENOENT; mode is read for all, write unless
// read-only, exec for directories and for .exe/.bat/.cmd/.com; st_dev = st_rdev = the drive
// letter's number, else _getdrive() - 1. Times come from GetFileAttributesExW; host files
// here carry none, so they stay 0 (faked).
fn stat_info(path: &str) -> Option<(u64, u16, u32)> {
    let p = path.trim_end_matches(' ');
    let b = p.as_bytes();
    if b.len() == 2 && b.get(1) == Some(&b':') {
        return None;
    }
    if b.len() >= 2
        && b.get(b.len().wrapping_sub(2)) != Some(&b':')
        && matches!(b.last(), Some(b'\\' | b'/'))
    {
        return None;
    }
    let (size, dir) = stat_path(p)?;
    crate::faked::faked!(
        "msvcrt",
        "_stat/_findfirst times are 0 (host files carry no times)"
    );
    let exec = !dir
        && b.len() > 6
        && b.get(b.len().wrapping_sub(4)) == Some(&b'.')
        && p.get(p.len().wrapping_sub(3)..).is_some_and(|e| {
            ["exe", "bat", "cmd", "com"]
                .iter()
                .any(|x| e.eq_ignore_ascii_case(x))
        });
    let mut mode = 0o444 | 0o222;
    if dir {
        mode |= S_IFDIR | 0o111;
    } else {
        mode |= S_IFREG;
        if exec {
            mode |= 0o111;
        }
    }
    let letter = kernel32::drive_letter(p)
        .or_else(|| {
            kernel32::current_dir_win()
                .bytes()
                .next()
                .map(|c| c.to_ascii_uppercase())
        })
        .unwrap_or(b'C');
    Some((size, mode, u32::from(letter.wrapping_sub(b'A'))))
}

/// struct _stat64 (the same in 32-bit and 64-bit code).
// Wine: dlls/msvcrt/file.c _stat64 (_wstat64; see stat_info).
#[win32_derive::dllexport(cdecl)]
pub fn _stat64(ctx: &mut Context, path: u32, buf: u32) -> i32 {
    let name = ctx.memory.read_str(path);
    let Some((size, mode, drive)) = stat_info(&name) else {
        set_errno(ctx, ENOENT);
        return -1;
    };
    for i in 0..56u32 {
        ctx.memory.write::<u8>(buf.wrapping_add(i), 0);
    }
    ctx.memory.write::<u32>(buf, drive);
    ctx.memory.write::<u16>(buf.wrapping_add(6), mode);
    ctx.memory.write::<i16>(buf.wrapping_add(8), 1);
    ctx.memory.write::<u32>(buf.wrapping_add(16), drive);
    ctx.memory.write::<u64>(buf.wrapping_add(24), size);
    0
}

/// _findfirst64's struct _finddata64_t: attrib, three times, size, name[260].
fn write_find(ctx: &mut Context, buf: u32, e: &kernel32::FindEntry) {
    crate::faked::faked!(
        "msvcrt",
        "_stat/_findfirst times are 0 (host files carry no times)"
    );
    ctx.memory[buf..][..304].fill(0);
    ctx.memory
        .write::<u32>(buf, if e.is_dir { 0x10 } else { 0x20 });
    ctx.memory.write::<u64>(buf + 32, e.size);
    let name = e.name.as_bytes();
    let n = name.len().min(259);
    ctx.memory[buf + 40..][..n].copy_from_slice(&name[..n]);
}

#[win32_derive::dllexport(cdecl)]
pub fn _findfirst64(ctx: &mut Context, pattern: u32, buf: u32) -> i64 {
    let pattern = ctx.memory.read_str(pattern);
    let entries = kernel32::find_entries(&pattern);
    let Some(first) = entries.first() else {
        set_errno(ctx, ENOENT);
        return -1;
    };
    write_find(ctx, buf, first);
    kernel32::lock()
        .objects
        .add(Object::FindHandle(kernel32::FindHandle {
            entries,
            index: 1,
        }))
        .to_raw() as i64
}

// Wine: dlls/msvcrt/dir.c _findnext64
#[win32_derive::dllexport(cdecl)]
pub fn _findnext64(ctx: &mut Context, handle: u32, buf: u32) -> i32 {
    let entry = {
        let mut k = kernel32::lock();
        let Some(Object::FindHandle(find)) = k.objects.get_mut(crate::HANDLE::from_raw(handle))
        else {
            drop(k);
            set_errno(ctx, EINVAL);
            return -1;
        };
        let e = find.entries.get(find.index).map(|e| kernel32::FindEntry {
            name: e.name.clone(),
            size: e.size,
            is_dir: e.is_dir,
            times: e.times,
            alt: e.alt.clone(),
        });
        find.index += 1;
        e
    };
    match entry {
        Some(e) => {
            write_find(ctx, buf, &e);
            0
        }
        None => {
            set_errno(ctx, ENOENT);
            -1
        }
    }
}

/// _findclose: close a _findfirst handle (only a find handle: another kernel32 object with that
/// value is left alone). Microsoft's msvcrt.dll 6.00 and msvcr71 7.10 (run natively under Wine
/// 12: tools/wineprobe/msvcrt_stdio_ms) give 0 with errno untouched for a find handle already
/// closed (issue 0824; Wine 12 the same: its FindClose of the stale handle succeeds), and -1 with
/// EINVAL when FindClose fails, -1 among them (Microsoft's runtime sets EINVAL on any failure;
/// Wine: EBADF from ERROR_INVALID_HANDLE).
// Wine: dlls/msvcrt/dir.c _findclose (FindClose; on failure msvcrt_set_errno, -1)
#[win32_derive::dllexport(cdecl)]
pub fn _findclose(ctx: &mut Context, handle: u32) -> i32 {
    let h = crate::HANDLE::from_raw(handle);
    let closed = {
        let mut k = kernel32::lock();
        match k.objects.get_mut(h) {
            Some(Object::FindHandle(_)) => {
                k.objects.remove(h);
                true
            }
            _ => false,
        }
    };
    if closed {
        state().closed_finds.insert(handle);
        return 0;
    }
    if state().closed_finds.contains(&handle) {
        return 0;
    }
    set_errno(ctx, EINVAL);
    -1
}

#[win32_derive::dllexport(cdecl)]
pub fn remove(ctx: &mut Context, path: u32) -> i32 {
    let name = ctx.memory.read_str(path);
    // Wine: dlls/msvcrt/file.c remove -> DeleteFileW (a read-only file is EACCES).
    match kernel32::delete_file(&name) {
        Ok(_) => 0,
        Err(e) => {
            set_errno(ctx, io_errno(&e));
            -1
        }
    }
}

/// Windows doesn't replace an existing file.
#[win32_derive::dllexport(cdecl)]
pub fn rename(ctx: &mut Context, from: u32, to: u32) -> i32 {
    let (from, to) = (ctx.memory.read_str(from), ctx.memory.read_str(to));
    // Through kernel32's rename, which keeps THESEUS_OVERLAY's shared copies untouched and
    // moves the read-only marks (Wine: dlls/msvcrt/file.c _wrename -> MoveFileExW).
    match kernel32::move_guest(&from, &to, false) {
        Ok(_) => 0,
        Err(kernel32::MoveError::Exists) => {
            set_errno(ctx, super::EEXIST);
            -1
        }
        Err(kernel32::MoveError::ReadOnly) => {
            set_errno(ctx, super::EACCES);
            -1
        }
        Err(kernel32::MoveError::PathNotFound) => {
            // ERROR_PATH_NOT_FOUND: ENOENT, as msvcrt's _dosmaperr maps it.
            super::path::set_oserr(ctx, 3);
            -1
        }
        Err(kernel32::MoveError::Io(e)) => {
            set_errno(ctx, io_errno(&e));
            -1
        }
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn _getcwd(ctx: &mut Context, buf: u32, size: i32) -> u32 {
    let cwd = kernel32::current_dir_win();
    let bytes = cwd.as_bytes();
    if buf == 0 {
        let n = (bytes.len() as i32 + 1).max(size) as u32;
        let p = super::heap::alloc(ctx, n);
        ctx.memory[p..][..bytes.len()].copy_from_slice(bytes);
        ctx.memory.write::<u8>(p + bytes.len() as u32, 0);
        return p;
    }
    if bytes.len() as i32 >= size {
        set_errno(ctx, super::ERANGE);
        return 0;
    }
    ctx.memory[buf..][..bytes.len()].copy_from_slice(bytes);
    ctx.memory.write::<u8>(buf + bytes.len() as u32, 0);
    buf
}

// Wine: dlls/msvcrt/dir.c _mkdir (_wmkdir: CreateDirectoryW, errno from the Win32 error).
#[win32_derive::dllexport(cdecl)]
pub fn _mkdir(ctx: &mut Context, path: u32) -> i32 {
    match kernel32::create_dir_guest(&ctx.memory.read_str(path)) {
        Ok(_) => 0,
        Err(e) => {
            set_errno(ctx, io_errno(&e));
            -1
        }
    }
}

/// putchar: fputc to stdout.
// Wine: dlls/msvcrt/file.c putchar (fputc(c, stdout)).
#[win32_derive::dllexport(cdecl)]
pub fn putchar(ctx: &mut Context, c: i32) -> i32 {
    let stdout = iob(ctx).wrapping_add(file_size(ctx));
    fputc(ctx, c, stdout)
}

/// _O_ flags (fcntl.h).
const O_WRONLY: i32 = 0x1;
const O_RDWR: i32 = 0x2;
const O_APPEND: i32 = 0x8;
const O_CREAT: i32 = 0x100;
const O_TRUNC: i32 = 0x200;
const O_EXCL: i32 = 0x400;
const O_TEMPORARY: i32 = 0x40;
const O_NOINHERIT: i32 = 0x80;
const O_WTEXT: i32 = 0x1_0000;
const O_U16TEXT: i32 = 0x2_0000;
const O_U8TEXT: i32 = 0x4_0000;

/// _sopen's work: open `path` with _O_ flags (the share mode isn't enforced: see below) and
/// give it a descriptor; -1 with errno and _doserrno as msvcrt_set_errno maps the error.
// Wine: dlls/msvcrt/file.c _wsopen_dispatch: access from _O_RDONLY/_O_WRONLY/_O_RDWR; creation
// CREATE_NEW (_O_CREAT|_O_EXCL), CREATE_ALWAYS (_O_CREAT|_O_TRUNC), OPEN_ALWAYS (_O_CREAT),
// TRUNCATE_EXISTING (_O_TRUNC), else OPEN_EXISTING; text unless _O_BINARY, or _fmode's default
// when neither _O_TEXT nor _O_BINARY is given (split_oflags); CreateFileW's error through
// msvcrt_set_errno. The share flags become CreateFileW's sharing, which kernel32's host files
// don't enforce (a faked site when a program asks to deny access).
fn sopen(ctx: &mut Context, path: &str, oflag: i32, shflag: i32, pmode: i32) -> i32 {
    // Access mode 3 (_O_WRONLY|_O_RDWR) is no access mode: Microsoft's msvcrt 6.00 and msvcr71
    // 7.10 refuse it with EINVAL before touching the file, whatever _O_CREAT and _O_TRUNC say
    // (tools/wineprobe/msvcrt_file_misc: "3|TRUNC: _open=-1 errno=22 size=5", "3|CREAT missing:
    // _open=-1 errno=22 size=-1"). Wine opens it with no access (and truncates): Microsoft
    // wins (issue 1324).
    if oflag & 3 == 3 {
        set_errno(ctx, EINVAL);
        return -1;
    }
    // Wine: file.c _wsopen_dispatch maps these to CreateFileW flags and attributes; host
    // files have neither, so each one we can't honour is a faked site.
    if oflag & O_TEMPORARY != 0 {
        crate::faked::faked!(
            kind: "flag",
            "msvcrt",
            "_open _O_TEMPORARY ignored (the file isn't deleted on close)"
        );
    }
    if oflag & (O_WTEXT | O_U16TEXT | O_U8TEXT) != 0 {
        crate::faked::faked!(
            kind: "flag",
            "msvcrt",
            "_open _O_WTEXT/_O_U16TEXT/_O_U8TEXT opened as plain text (no Unicode translation)"
        );
    }
    if oflag & O_NOINHERIT != 0 {
        crate::faked::faked!(
            kind: "flag",
            "msvcrt",
            "_open _O_NOINHERIT ignored (no child processes inherit descriptors)"
        );
    }
    if oflag & O_CREAT != 0 && pmode & 0x80 == 0 {
        // _S_IWRITE clear: Wine creates the file FILE_ATTRIBUTE_READONLY.
        crate::faked::faked!(
            kind: "flag",
            "msvcrt",
            "_open read-only pmode ignored (files carry no read-only attribute)"
        );
    }
    // _O_RANDOM, _O_SEQUENTIAL and _O_SHORT_LIVED are caching hints (FILE_FLAG_RANDOM_ACCESS,
    // FILE_FLAG_SEQUENTIAL_SCAN, FILE_ATTRIBUTE_TEMPORARY): no visible behaviour to match.
    // Wine: _wsopen_dispatch refuses a share mode outside _SH_DENYRW/WR/RD/NO/_SH_SECURE (ERR,
    // EINVAL from the dispatch, -1 from _sopen).
    if !matches!(shflag, 0x10 | 0x20 | 0x30 | 0x40 | 0x80) {
        return -1;
    }
    let mut opts = host::fs::OpenOptions::new();
    match oflag & 3 {
        0 => opts.read(true),
        O_WRONLY => opts.write(true),
        // O_RDWR; access mode 3 was refused above.
        _ => opts.read(true).write(true),
    };
    // A change to an overlaid file goes to a real copy (kernel32 resolve_for_write), but only
    // when nothing after it can fail on the file being there: _O_CREAT|_O_EXCL (CREATE_NEW in
    // Wine's _wsopen_dispatch) fails EEXIST on an existing file whatever _O_TRUNC says, so it
    // never copies up; _O_RDONLY|_O_CREAT (OPEN_ALWAYS with GENERIC_READ) opens an existing
    // file for reading as it is and only creates a missing one, in real directories, as
    // CreateFile does.
    let excl = oflag & O_CREAT != 0 && oflag & O_EXCL != 0;
    // Whether the open empties the file: _O_TRUNC in any access mode (with write access or
    // _O_CREAT, and _O_RDONLY|_O_TRUNC below); access mode 3 was refused above (issue 1324).
    let truncates = oflag & O_TRUNC != 0;
    // A directory only the overlay has is EACCES for every open (issue 1268; kernel32
    // overlay_only_dir), never a real file made to mask it.
    let resolved = if excl {
        kernel32::resolve_for_create(path)
    } else if oflag & 3 != 0 || oflag & O_TRUNC != 0 {
        kernel32::resolve_for_write(path, !truncates)
    } else if oflag & O_CREAT != 0 {
        kernel32::resolve_for_create(path)
    } else if kernel32::overlay_only_dir(path) {
        Err(5)
    } else {
        Ok(kernel32::resolve_path(path))
    };
    let host_path = match resolved {
        Ok(p) => p,
        Err(code) => {
            super::path::set_oserr(ctx, code);
            return -1;
        }
    };
    // Microsoft: _O_RDONLY|_O_TRUNC is TRUNCATE_EXISTING with GENERIC_READ, which succeeds,
    // empties the file and gives a read-only descriptor (native msvcrt 6.00 and msvcr71,
    // probes/msvcrt_stdio_ms*.native.txt: "_open(RDONLY|TRUNC)>2=1 errno=0", size 0 after; Wine's
    // tools/wineprobe/msvcrt_batch3 agrees). The host file is cut first, then opened for
    // reading; a missing file fails as TRUNCATE_EXISTING does (ENOENT).
    if oflag & 3 == 0 && oflag & O_TRUNC != 0 && oflag & O_CREAT == 0 {
        let cut = host::fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(&host_path);
        if let Err(e) = cut {
            super::path::set_oserr(ctx, kernel32::io_error_code(&e));
            return -1;
        }
    }
    if excl {
        opts.write(true).create_new(true);
    } else if oflag & O_CREAT != 0 && (oflag & 3 != 0 || !host::fs::exists(&host_path)) {
        opts.write(true).create(true);
    }
    if oflag & O_TRUNC != 0 && (oflag & 3 != 0 || oflag & O_CREAT != 0) {
        opts.write(true).truncate(true);
    }
    if shflag != 0x40 {
        // _SH_DENYNO is 0x40; _SH_DENYRW/_SH_DENYWR/_SH_DENYRD/_SH_SECURE ask for exclusion.
        crate::faked::faked!(
            kind: "flag",
            "msvcrt",
            "_sopen/_fsopen share mode other than _SH_DENYNO ignored (host files aren't locked)"
        );
    }
    let text = if oflag & O_BINARY != 0 {
        false
    } else if oflag & O_TEXT != 0 {
        true
    } else {
        super::data_export(ctx, "_fmode")
            .map_or(true, |a| ctx.memory.read::<i32>(a) & O_BINARY == 0)
    };
    match opts.open(host_path) {
        Ok(file) => {
            let h = kernel32::lock()
                .objects
                .add(Object::File(file.into()))
                .to_raw();
            let fd = new_fd(ctx, Target::File(h), text, oflag & O_APPEND != 0);
            let access = match oflag & 3 {
                0 => 1,
                O_WRONLY => 2,
                O_RDWR => 3,
                _ => 0,
            };
            if let Some(f) = state().fds.get_mut(fd as usize).and_then(|f| f.as_mut()) {
                f.access = access;
            }
            fd
        }
        Err(e) => {
            super::path::set_oserr(ctx, kernel32::io_error_code(&e));
            -1
        }
    }
}

/// _open(path, oflag[, pmode]): _sopen with _SH_DENYNO.
// Wine: dlls/msvcrt/file.c _open (pmode only with _O_CREAT; read-only creation isn't modelled).
#[win32_derive::dllexport(cdecl)]
pub fn _open(ctx: &mut Context, path: u32, oflag: i32, pmode: i32) -> i32 {
    // The variadic pmode is read only with _O_CREAT, as Wine's va_arg.
    let pmode = if oflag & O_CREAT != 0 { pmode } else { 0x180 };
    let p = ctx.memory.read_str(path);
    sopen(ctx, &p, oflag, 0x40, pmode)
}

/// _creat(path, pmode): equivalent to _open(path, _O_CREAT | _O_TRUNC | _O_RDWR, pmode).
// C / MSDN: _creat
// Wine: dlls/msvcrt/file.c _creat
#[win32_derive::dllexport(cdecl)]
pub fn _creat(ctx: &mut Context, path: u32, pmode: i32) -> i32 {
    _open(ctx, path, O_CREAT | O_TRUNC | O_RDWR, pmode)
}

// Wine: dlls/msvcrt/file.c _wopen (_wsopen_dispatch with _SH_DENYNO).
#[win32_derive::dllexport(cdecl)]
pub fn _wopen(ctx: &mut Context, path: u32, oflag: i32, pmode: i32) -> i32 {
    let pmode = if oflag & O_CREAT != 0 { pmode } else { 0x180 };
    let p = read_wide(ctx, path);
    sopen(ctx, &p, oflag, 0x40, pmode)
}

// Wine: dlls/msvcrt/file.c _sopen (_sopen_dispatch with the share mode).
#[win32_derive::dllexport(cdecl)]
pub fn _sopen(ctx: &mut Context, path: u32, oflag: i32, shflag: i32, pmode: i32) -> i32 {
    let pmode = if oflag & O_CREAT != 0 { pmode } else { 0x180 };
    let p = ctx.memory.read_str(path);
    sopen(ctx, &p, oflag, shflag, pmode)
}

// Wine: dlls/msvcrt/file.c _wsopen.
#[win32_derive::dllexport(cdecl)]
pub fn _wsopen(ctx: &mut Context, path: u32, oflag: i32, shflag: i32, pmode: i32) -> i32 {
    let pmode = if oflag & O_CREAT != 0 { pmode } else { 0x180 };
    let p = read_wide(ctx, path);
    sopen(ctx, &p, oflag, shflag, pmode)
}

/// _fsopen: fopen with a share mode (not enforced: see sopen).
// Wine: dlls/msvcrt/file.c _fsopen/_wfsopen (msvcrt_get_flags, then _wsopen with the share mode).
#[win32_derive::dllexport(cdecl)]
pub fn _fsopen(ctx: &mut Context, path: u32, mode: u32, shflag: i32) -> u32 {
    if shflag != 0x40 {
        crate::faked::faked!(
            kind: "flag",
            "msvcrt",
            "_sopen/_fsopen share mode other than _SH_DENYNO ignored (host files aren't locked)"
        );
    }
    fopen(ctx, path, mode)
}

#[win32_derive::dllexport(cdecl)]
pub fn _wfsopen(ctx: &mut Context, path: u32, mode: u32, shflag: i32) -> u32 {
    if shflag != 0x40 {
        crate::faked::faked!(
            kind: "flag",
            "msvcrt",
            "_sopen/_fsopen share mode other than _SH_DENYNO ignored (host files aren't locked)"
        );
    }
    _wfopen(ctx, path, mode)
}

/// _isatty: 0 for files; the console descriptors are a terminal (0x40, WX_TTY).
// Wine: dlls/msvcrt/file.c _isatty: the descriptor's WX_TTY flag (GetFileType == FILE_TYPE_CHAR
// at startup); an unknown descriptor has none.
#[win32_derive::dllexport(cdecl)]
pub fn _isatty(ctx: &mut Context, fd: i32) -> i32 {
    ensure_std(ctx);
    match fd_info(fd) {
        Some((Target::Console(_), _, _)) => 0x40,
        _ => 0,
    }
}

/// _eof: 1 at the end of the file, 0 before it, -1 for no file (errno untouched).
// Wine: dlls/msvcrt/file.c _eof: the EOF flag of a text descriptor, else whether the position is
// the file's size.
#[win32_derive::dllexport(cdecl)]
pub fn _eof(_ctx: &mut Context, fd: i32) -> i32 {
    if state().fd(fd).is_some_and(|f| f.at_eof) {
        return 1;
    }
    // A console: SetFilePointer fails for both the current and the end position, which then
    // compare equal (Wine's _eof gives TRUE).
    if matches!(fd_info(fd), Some((Target::Console(_), _, _))) {
        return 1;
    }
    let cur = fd_seek(fd, SeekFrom::Current(0));
    let end = fd_seek(fd, SeekFrom::End(0));
    match (cur, end) {
        (Ok(cur), Ok(end)) => {
            let _ = fd_seek(fd, SeekFrom::Start(cur));
            (cur >= end) as i32
        }
        // Wine: an unknown descriptor gives -1 without touching errno.
        _ => -1,
    }
}

/// _tell: _lseek(fd, 0, SEEK_CUR).
// Wine: dlls/msvcrt/file.c _tell.
#[win32_derive::dllexport(cdecl)]
pub fn _tell(ctx: &mut Context, fd: i32) -> i32 {
    _lseek(ctx, fd, 0, 1)
}

/// _telli64: _lseeki64(fd, 0, SEEK_CUR).
// C / MSDN: _telli64
// Wine: dlls/msvcrt/file.c _telli64
#[win32_derive::dllexport(cdecl)]
pub fn _telli64(ctx: &mut Context, fd: i32) -> i64 {
    _lseeki64(ctx, fd, 0, 0, 1)
}

/// _lseeki64: _lseek with a 64-bit offset and result.
// Wine: dlls/msvcrt/file.c _lseeki64: EINVAL for a negative result or a bad origin, EBADF.
#[win32_derive::dllexport(cdecl)]
pub fn _lseeki64(ctx: &mut Context, fd: i32, offset_lo: u32, offset_hi: u32, origin: i32) -> i64 {
    // The __int64 offset arrives as two stack words, low first.
    let offset = ((u64::from(offset_hi) << 32) | u64::from(offset_lo)) as i64;
    match whence(offset, origin).map(|p| fd_seek(fd, p)) {
        Some(Ok(p)) => p as i64,
        Some(Err(e)) => {
            set_errno(ctx, e);
            -1
        }
        None => {
            set_errno(ctx, EINVAL);
            -1
        }
    }
}

/// _chsize: set the file's size, zero-filling when it grows; the position stays.
// Wine: dlls/msvcrt/file.c _chsize (_chsize_s: EINVAL for a negative size, then SetEndOfFile at
// the size, the position restored).
#[win32_derive::dllexport(cdecl)]
pub fn _chsize(ctx: &mut Context, fd: i32, size: i32) -> i32 {
    // The descriptor is checked before the size (Microsoft natively: "_chsize(99, -1)=-1
    // errno=9", tools/wineprobe/msvcrt_iob_unused; Wine 12 checks the size first: EINVAL).
    let Some((Target::File(h), _, _)) = fd_info(fd) else {
        // Microsoft's msvcrt.dll 6.00 and msvcr71 7.10 (run natively: tools/wineprobe/
        // msvcrt_stdio_ms) give -1 and EBADF for a descriptor that isn't open, whatever errno
        // was (issue 1191). Wine's _chsize_s returns *_errno() without setting it (0 when errno
        // was 0); Microsoft's behaviour wins.
        set_errno(ctx, EBADF);
        return -1;
    };
    let Ok(size) = u64::try_from(size) else {
        set_errno(ctx, EINVAL);
        return -1;
    };
    match with_file(h, |f| f.set_len(size)) {
        Some(Ok(())) => 0,
        Some(Err(e)) => {
            set_errno(ctx, io_errno(&e));
            -1
        }
        None => {
            set_errno(ctx, EBADF);
            -1
        }
    }
}

/// _get_osfhandle: the descriptor's kernel32 handle; the console's are the standard handles.
// Wine: dlls/msvcrt/file.c _get_osfhandle: INVALID_HANDLE_VALUE (-1) with EBADF for no handle.
#[win32_derive::dllexport(cdecl)]
pub fn _get_osfhandle(ctx: &mut Context, fd: i32) -> u32 {
    ensure_std(ctx);
    match fd_info(fd) {
        Some((Target::File(h) | Target::Pipe(h), _, _)) => h,
        // The console's own handle, fixed: not GetStdHandle's value now, which a _dup2 onto
        // descriptor 0, 1 or 2 changes under a saved duplicate (review of 3af6b4e4; Wine keeps
        // each descriptor's handle in its ioinfo entry).
        Some((target @ Target::Console(_), _, _)) => target_handle(&target),
        None => {
            set_errno(ctx, EBADF);
            u32::MAX
        }
    }
}

/// _open_osfhandle: a descriptor for a kernel32 file handle (_O_APPEND, _O_TEXT, _O_RDONLY).
// Wine: dlls/msvcrt/file.c _open_osfhandle: -1 with msvcrt_set_errno(GetLastError()) for a
// handle GetFileType doesn't know; a character device (the console) gets WX_TTY;
// binary unless _O_TEXT is given (Wine adds _O_BINARY when neither mode is).
#[win32_derive::dllexport(cdecl)]
pub fn _open_osfhandle(ctx: &mut Context, handle: u32, flags: i32) -> i32 {
    // The standard handles (GetStdHandle's) are the console: GetFileType FILE_TYPE_CHAR, WX_TTY.
    let target = match handle {
        0xF11E_0001 => Target::Console(0),
        0xF11E_0002 => Target::Console(1),
        0xF11E_0003 => Target::Console(2),
        h if matches!(
            kernel32::lock().objects.get(crate::HANDLE::from_raw(h)),
            Some(Object::File(_))
        ) =>
        {
            Target::File(h)
        }
        // GetFileType FILE_TYPE_PIPE: WX_PIPE (issue 1321; Wine's conformance file.c
        // test__open_osfhandle, which ran on into a fault when this was -1).
        h if kernel32::pipe::is_pipe(crate::HANDLE::from_raw(h)) => Target::Pipe(h),
        // GetFileType fails with ERROR_INVALID_HANDLE: msvcrt_set_errno gives EBADF.
        _ => {
            super::path::set_oserr(ctx, 6);
            return -1;
        }
    };
    new_fd(ctx, target, flags & O_TEXT != 0, flags & O_APPEND != 0)
}

/// _filbuf: the next character of an empty stream buffer (EOF at the end). Streams here are
/// unbuffered (_cnt stays 0), so getc's inline expansion always lands here.
// Wine: dlls/msvcrt/file.c _filbuf (refills the buffer and returns its first byte).
#[win32_derive::dllexport(cdecl)]
pub fn _filbuf(ctx: &mut Context, file: u32) -> i32 {
    fgetc(ctx, file)
}

/// _flsbuf: write `c` when the stream buffer is full (putc's inline expansion); unbuffered here.
// Wine: dlls/msvcrt/file.c _flsbuf (flushes the buffer and writes c, returning it or EOF).
#[win32_derive::dllexport(cdecl)]
pub fn _flsbuf(ctx: &mut Context, c: i32, file: u32) -> i32 {
    fputc(ctx, c, file)
}

/// struct _stat: st_dev, st_ino, st_mode, st_nlink, st_uid, st_gid, st_rdev, st_size (32 bits),
/// st_atime, st_mtime, st_ctime (see stat_info). In a 32-bit program _stat32 (4-byte times, 36
/// bytes); in a 64-bit one _stat64i32 (8-byte times from offset 24, 48 bytes; issue 1297).
// Wine: dlls/msvcrt/file.c _stat (_stat64 converted): -1 with ENOENT for no such path;
// dlls/msvcrt/msvcrt.spec maps _stat to _stat64i32 with -arch=win64 (include/msvcrt/sys/stat.h
// struct _stat64i32).
#[win32_derive::dllexport(cdecl)]
pub fn _stat(ctx: &mut Context, path: u32, buf: u32) -> i32 {
    let name = ctx.memory.read_str(path);
    let Some((size, mode, drive)) = stat_info(&name) else {
        set_errno(ctx, ENOENT);
        return -1;
    };
    let len: u32 = if ctx.cpu.long_mode() { 48 } else { 36 };
    for i in 0..len {
        ctx.memory.write::<u8>(buf.wrapping_add(i), 0);
    }
    ctx.memory.write::<u32>(buf, drive);
    ctx.memory.write::<u16>(buf.wrapping_add(6), mode);
    ctx.memory.write::<i16>(buf.wrapping_add(8), 1);
    ctx.memory.write::<u32>(buf.wrapping_add(16), drive);
    ctx.memory.write::<u32>(
        buf.wrapping_add(20),
        u32::try_from(size).unwrap_or(u32::MAX),
    );
    0
}

/// struct _finddata_t: attrib, time_create, time_access, time_write, size (32 bits), name[260].
/// In a 32-bit program _finddata32_t (4-byte times: size at 16, name at 20, 280 bytes); in a
/// 64-bit one _finddata64i32_t (8-byte times from offset 8: size at 32, name at 36, 296 bytes;
/// issue 1297).
fn write_find32(ctx: &mut Context, buf: u32, e: &kernel32::FindEntry) {
    crate::faked::faked!(
        "msvcrt",
        "_stat/_findfirst times are 0 (host files carry no times)"
    );
    let (size_at, len) = if ctx.cpu.long_mode() {
        (32u32, 296u32)
    } else {
        (16, 280)
    };
    for i in 0..len {
        ctx.memory.write::<u8>(buf.wrapping_add(i), 0);
    }
    ctx.memory
        .write::<u32>(buf, if e.is_dir { 0x10 } else { 0x20 });
    ctx.memory.write::<u32>(
        buf.wrapping_add(size_at),
        u32::try_from(e.size).unwrap_or(u32::MAX),
    );
    let name_at = size_at.wrapping_add(4);
    for (i, &c) in e.name.as_bytes().iter().take(259).enumerate() {
        ctx.memory
            .write::<u8>(buf.wrapping_add(name_at).wrapping_add(i as u32), c);
    }
}

/// _findfirst: the first match of a pattern, and a handle for _findnext; -1 with ENOENT. The
/// handle is an intptr_t: 64 bits in a 64-bit program.
// Wine: dlls/msvcrt/dir.c _findfirst (FindFirstFileA, msvcrt_fttofd for the entry) fills a
// struct _finddata_t, which include/msvcrt/corecrt_io.h makes _finddata64i32_t on win64 (no
// _USE_32BIT_TIME_T there: corecrt.h); issue 1297.
#[win32_derive::dllexport(cdecl)]
pub fn _findfirst(ctx: &mut Context, pattern: u32, buf: u32) -> i64 {
    let pattern = ctx.memory.read_str(pattern);
    let entries = kernel32::find_entries(&pattern);
    let Some(first) = entries.first() else {
        set_errno(ctx, ENOENT);
        return -1;
    };
    write_find32(ctx, buf, first);
    kernel32::lock()
        .objects
        .add(Object::FindHandle(kernel32::FindHandle {
            entries,
            index: 1,
        }))
        .to_raw() as i64
}

/// _findnext: the next match; -1 with ENOENT after the last.
// Wine: dlls/msvcrt/dir.c _findnext (FindNextFileA), its struct _finddata_t _finddata64i32_t on
// win64 as _findfirst's (issue 1297).
#[win32_derive::dllexport(cdecl)]
pub fn _findnext(ctx: &mut Context, handle: u32, buf: u32) -> i32 {
    let entry = {
        let mut k = kernel32::lock();
        match k.objects.get_mut(crate::HANDLE::from_raw(handle)) {
            Some(Object::FindHandle(find)) => {
                let e = find.entries.get(find.index).map(|e| kernel32::FindEntry {
                    name: e.name.clone(),
                    size: e.size,
                    is_dir: e.is_dir,
                    times: e.times,
                    alt: e.alt.clone(),
                });
                find.index = find.index.wrapping_add(1);
                e
            }
            _ => None,
        }
    };
    match entry {
        Some(e) => {
            write_find32(ctx, buf, &e);
            0
        }
        None => {
            set_errno(ctx, ENOENT);
            -1
        }
    }
}

/// _chmod: only _S_IWRITE (0x80) matters on Windows (read-only or not); files here carry no
/// read-only attribute, so making one read-only is a faked site. -1 with ENOENT for no file.
// Wine: dlls/msvcrt/file.c _chmod/_wchmod: GetFileAttributesW, then SetFileAttributesW with
// FILE_ATTRIBUTE_READONLY set or cleared.
#[win32_derive::dllexport(cdecl)]
pub fn _chmod(ctx: &mut Context, path: u32, mode: i32) -> i32 {
    let name = ctx.memory.read_str(path);
    if !host::fs::exists(&kernel32::resolve_path(&name)) {
        super::path::set_oserr(ctx, 2);
        return -1;
    }
    if mode & 0x80 == 0 {
        crate::faked::faked!(
            kind: "flag",
            "msvcrt",
            "_chmod read-only ignored (files carry no read-only attribute)"
        );
    }
    0
}
