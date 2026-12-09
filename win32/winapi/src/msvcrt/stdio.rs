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

use super::{EBADF, EINVAL, ENOENT, block, galloc, io_errno, ptr_size, set_errno, state};
use crate::kernel32::{self, Object};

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
}

#[derive(Clone, Copy, PartialEq)]
enum Target {
    /// 0, 1, 2: the console (the host's standard output for 1 and 2).
    Console(u8),
    /// A kernel32 file handle.
    File(u32),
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
                },
            );
            let file = iob + size * i as u32;
            init_file(ctx, file, flag, i as i32);
        }
        for i in 3..IOB_ENTRIES {
            ctx.memory
                .write::<i32>(iob + size * i + 3 * ptr_size(ctx) + 4, -1);
        }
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

fn new_fd(target: Target, text: bool, append: bool) -> i32 {
    let mut st = state();
    let fd = (3..)
        .find(|&i| st.fds.get(i).is_none_or(|f| f.is_none()))
        .unwrap();
    st.fds_set(
        fd as i32,
        Fd {
            target,
            text,
            append,
            at_eof: false,
        },
    );
    fd as i32
}

/// A free FILE: one of _iob's, else a new one.
fn new_file(ctx: &mut Context) -> u32 {
    let base = iob(ctx);
    let size = file_size(ctx);
    for i in 3..IOB_ENTRIES {
        let f = base + size * i;
        if flags(ctx, f) == 0 {
            return f;
        }
    }
    let extra = state().extra_files.clone();
    for f in extra {
        if flags(ctx, f) == 0 {
            return f;
        }
    }
    let f = galloc(ctx, size);
    state().extra_files.push(f);
    f
}

/// The host side of a descriptor's I/O.
fn with_file<R>(handle: u32, f: impl FnOnce(&mut host::fs::File) -> R) -> Option<R> {
    let mut k = kernel32::lock();
    match k.objects.get_mut(crate::HANDLE::from_raw(handle)) {
        Some(Object::File(file)) => Some(f(file)),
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
    }
}

/// _read: up to `count` bytes into guest memory at `dst`; text mode drops the "\r" of
/// "\r\n" and ends at Ctrl-Z. Returns the bytes stored (0 at the end).
fn fd_read(ctx: &mut Context, fd: i32, dst: u32, count: u32) -> Result<u32, i32> {
    ensure_std(ctx);
    let Some((target, text, _)) = fd_info(fd) else {
        return Err(EBADF);
    };
    let Target::File(h) = target else {
        return Ok(0); // no console input
    };
    if count == 0 || state().fd(fd).is_some_and(|f| f.at_eof) {
        return Ok(0);
    }
    let buf = &mut ctx.memory[dst..][..count as usize];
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

fn fd_close(fd: i32) -> bool {
    let Some(f) = state()
        .fds
        .get_mut(fd.max(0) as usize)
        .and_then(|f| f.take())
    else {
        return false;
    };
    if let Target::File(h) = f.target {
        kernel32::lock().objects.remove(crate::HANDLE::from_raw(h));
    }
    true
}

/// Where printf-style output goes.
pub(super) enum FileOut {
    Stdout,
    File(u32),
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
    let fd = file_fd(ctx, file);
    let mut total = 0;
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
    for c in mode[1..].split(',').next().unwrap_or("").chars() {
        match c {
            'b' | 'B' => text = false,
            't' => text = true,
            _ => {}
        }
    }
    let host_path = kernel32::resolve_path(path);
    match opts.open(&host_path) {
        Ok(file) => {
            let h = kernel32::lock().objects.add(Object::File(file)).to_raw();
            let fd = new_fd(Target::File(h), text, append);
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
    let fd = file_fd(ctx, file);
    if fd > 2 {
        fd_close(fd);
    }
    set_flags(ctx, file, 0);
    match open(ctx, &path, &mode) {
        Some((fd, stream)) => file_from(ctx, file, fd, stream),
        None => 0,
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn freopen(ctx: &mut Context, path: u32, mode: u32, file: u32) -> u32 {
    let (path, mode) = (ctx.memory.read_str(path), ctx.memory.read_str(mode));
    reopen(ctx, path, mode, file)
}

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

#[win32_derive::dllexport(cdecl)]
pub fn fclose(ctx: &mut Context, file: u32) -> i32 {
    if file == 0 || flags(ctx, file) == 0 {
        set_errno(ctx, EINVAL);
        return -1;
    }
    let fd = file_fd(ctx, file);
    let err = flags(ctx, file) & IOERR != 0;
    set_flags(ctx, file, 0);
    let at = fd_at(ctx, file);
    ctx.memory.write::<i32>(at, -1);
    if !fd_close(fd) || err { -1 } else { 0 }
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

#[win32_derive::dllexport(cdecl)]
pub fn fwrite(ctx: &mut Context, buf: u32, size: u32, count: u32, file: u32) -> u32 {
    let total = size.saturating_mul(count);
    if total == 0 {
        return 0;
    }
    let data = ctx.memory[buf..][..total as usize].to_vec();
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

#[win32_derive::dllexport(cdecl)]
pub fn fgetc(ctx: &mut Context, file: u32) -> i32 {
    let tmp = super::tls(ctx) + super::Tls::SIZE - 4;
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
    let fd = file_fd(ctx, file);
    match fd_seek(fd, pos) {
        Ok(_) => {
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
    match whence(offset as i64, origin) {
        Some(pos) => seek_file(ctx, file, pos),
        None => {
            set_errno(ctx, EINVAL);
            -1
        }
    }
}

fn tell(ctx: &mut Context, file: u32) -> i64 {
    let fd = file_fd(ctx, file);
    match fd_seek(fd, SeekFrom::Current(0)) {
        Ok(p) => p as i64,
        Err(e) => {
            set_errno(ctx, e);
            -1
        }
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn ftell(ctx: &mut Context, file: u32) -> i32 {
    tell(ctx, file) as i32
}

#[win32_derive::dllexport(cdecl)]
pub fn rewind(ctx: &mut Context, file: u32) {
    seek_file(ctx, file, SeekFrom::Start(0));
    clearerr(ctx, file);
}

#[win32_derive::dllexport(cdecl)]
pub fn fgetpos(ctx: &mut Context, file: u32, pos: u32) -> i32 {
    let p = tell(ctx, file);
    if p < 0 {
        return -1;
    }
    ctx.memory.write::<i64>(pos, p);
    0
}

#[win32_derive::dllexport(cdecl)]
pub fn fsetpos(ctx: &mut Context, file: u32, pos: u32) -> i32 {
    let p = ctx.memory.read::<i64>(pos);
    match whence(p, 0) {
        Some(pos) => seek_file(ctx, file, pos),
        None => -1,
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

#[win32_derive::dllexport(cdecl)]
pub fn _write(ctx: &mut Context, fd: i32, buf: u32, count: u32) -> i32 {
    let data = ctx.memory[buf..][..count as usize].to_vec();
    match fd_write(ctx, fd, &data) {
        Ok(n) => n as i32,
        Err(e) => {
            set_errno(ctx, e);
            -1
        }
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn _close(ctx: &mut Context, fd: i32) -> i32 {
    if fd_close(fd) {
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
    let p = kernel32::resolve_path(path.trim_end_matches(['\\', '/']));
    if host::fs::is_dir(&p) {
        return Some((0, true));
    }
    let mut f = host::fs::OpenOptions::new().read(true).open(&p).ok()?;
    Some((f.seek(SeekFrom::End(0)).ok()?, false))
}

// provenance: wine-informed dlls/msvcrt/file.c _wstat64 (lines 3188-3259) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// struct _stat64 (the same in 32-bit and 64-bit code). Times aren't known: 0.
#[win32_derive::dllexport(cdecl)]
pub fn _stat64(ctx: &mut Context, path: u32, buf: u32) -> i32 {
    let name = ctx.memory.read_str(path);
    let Some((size, dir)) = stat_path(&name) else {
        set_errno(ctx, ENOENT);
        return -1;
    };
    ctx.memory[buf..][..56].fill(0);
    let drive = kernel32::drive_letter(&name).map_or(2, |d| (d - b'A') as u32);
    let mode = if dir { S_IFDIR | 0o111 } else { S_IFREG } | 0o444 | 0o222;
    ctx.memory.write::<u32>(buf, drive);
    ctx.memory.write::<u16>(buf + 6, mode);
    ctx.memory.write::<i16>(buf + 8, 1);
    ctx.memory.write::<u32>(buf + 16, drive);
    ctx.memory.write::<u64>(buf + 24, size);
    0
}

/// _findfirst64's struct _finddata64_t: attrib, three times, size, name[260].
fn write_find(ctx: &mut Context, buf: u32, e: &kernel32::FindEntry) {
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

#[win32_derive::dllexport(cdecl)]
pub fn _findclose(ctx: &mut Context, handle: u32) -> i32 {
    match kernel32::lock()
        .objects
        .remove(crate::HANDLE::from_raw(handle))
    {
        Some(_) => 0,
        None => {
            set_errno(ctx, EINVAL);
            -1
        }
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn remove(ctx: &mut Context, path: u32) -> i32 {
    let name = ctx.memory.read_str(path);
    match host::fs::remove_file(&kernel32::resolve_path(&name)) {
        Ok(()) => 0,
        Err(e) => {
            set_errno(ctx, io_errno(&e));
            -1
        }
    }
}

/// Windows doesn't replace an existing file.
#[win32_derive::dllexport(cdecl)]
pub fn rename(ctx: &mut Context, from: u32, to: u32) -> i32 {
    let (from, to) = (
        kernel32::resolve_path(&ctx.memory.read_str(from)),
        kernel32::resolve_path(&ctx.memory.read_str(to)),
    );
    if host::fs::exists(&to) {
        set_errno(ctx, super::EEXIST);
        return -1;
    }
    match host::fs::rename(&from, &to) {
        Ok(()) => 0,
        Err(e) => {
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

#[win32_derive::dllexport(cdecl)]
pub fn _mkdir(ctx: &mut Context, path: u32) -> i32 {
    let p = kernel32::resolve_path(&ctx.memory.read_str(path));
    match host::fs::create_dir(&p) {
        Ok(()) => 0,
        Err(e) => {
            set_errno(ctx, io_errno(&e));
            -1
        }
    }
}
