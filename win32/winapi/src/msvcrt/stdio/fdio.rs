//! Descriptor and stream functions Wine's msvcrt file.c conformance test needs (deusex-web issue
//! 1326): _dup, _dup2, _pipe, _setmode, _fstat, the __pioinfo table, setbuf, _getw, _flushall,
//! _fcloseall, _mktemp, tmpnam, fgetws and fputws.
//!
//! Expected behaviour: Microsoft's msvcrt.dll 6.00 and msvcr71.dll 7.10 run natively, and Wine 12
//! (tools/wineprobe/msvcrt_file_exports in deusex-web; copies in ../probes). fgetws, fputws,
//! setbuf and tmpnam are standard C (C99 7.19.5.5, 7.24.3.2-3, 7.19.4.4): written from the
//! standard, with Microsoft's runtimes deciding what it leaves open.

use super::*;
use crate::msvcrt::write_ptr;
use std::sync::atomic::{AtomicU32, Ordering};

/// MSVCRT_MAX_FILES: descriptors are 0..2048 (Microsoft's _NHANDLE_; Wine: dlls/msvcrt/file.c).
const MAX_FDS: i32 = 2048;
/// __pioinfo: 64 pointers to blocks of 32 ioinfo entries (IOINFO_ARRAYS, IOINFO_ARRAY_ELTS).
const PIOINFO_BLOCKS: u32 = 64;
const PIOINFO_PER_BLOCK: u32 = 32;
/// ioinfo's wxflag bits (FOPEN, FPIPE, FAPPEND, FDEV, FTEXT in Microsoft's headers).
const WX_OPEN: u8 = 0x01;
const WX_PIPE: u8 = 0x08;
const WX_APPEND: u8 = 0x20;
const WX_TTY: u8 = 0x40;
const WX_TEXT: u8 = 0x80;
const S_IFIFO: u16 = 0x1000;
const S_IFCHR: u16 = 0x2000;
const EOF: i32 = -1;
/// msvcr80's wide text modes (Microsoft's fcntl.h).
const O_WTEXT: i32 = 0x10000;
const O_U16TEXT: i32 = 0x20000;
const O_U8TEXT: i32 = 0x40000;

/// ioinfo's size: handle, wxflag, pipech (lookahead), padding, lockinitflag and a
/// CRITICAL_SECTION: 36 bytes in 32-bit code (Microsoft's 6.00 and 7.10: the probe reads entries
/// 36 bytes apart), 56 in 64-bit code (an 8-byte handle and a 40-byte CRITICAL_SECTION).
fn ioinfo_size(ctx: &Context) -> u32 {
    if ptr_size(ctx) == 8 { 56 } else { 36 }
}

/// A copy of descriptor `fd`'s state, None when it isn't open.
fn fd_copy(fd: i32) -> Option<Fd> {
    state().fd(fd).map(|f| Fd {
        target: f.target,
        text: f.text,
        append: f.append,
        at_eof: f.at_eof,
        access: f.access,
    })
}

/// The lowest descriptor not open.
fn free_fd() -> i32 {
    let st = state();
    let i = st
        .fds
        .iter()
        .position(|f| f.is_none())
        .unwrap_or(st.fds.len());
    i32::try_from(i).unwrap_or(MAX_FDS)
}

/// _dup2: make `nd` a second descriptor for what `od` refers to, closing `nd` first if it's open.
/// 0 on success, not `nd` (Microsoft's 6.00 and 7.10: "_dup2(fd,10)=0").
// Wine: dlls/msvcrt/file.c _dup2: EBADF for a target outside 0..MSVCRT_MAX_FILES or a source not
// open; the source's flags are copied; the handle is DuplicateHandle's, so both descriptors
// share the file position as Windows' duplicates do. Wine closes `nd` only after the duplicate
// succeeds; Microsoft closes it first (below).
#[win32_derive::dllexport(cdecl)]
pub fn _dup2(ctx: &mut Context, od: i32, nd: i32) -> i32 {
    ensure_std(ctx);
    if !(0..MAX_FDS).contains(&nd) {
        set_errno(ctx, EBADF);
        return -1;
    }
    let Some(copy) = fd_copy(od) else {
        set_errno(ctx, EBADF);
        return -1;
    };
    if od == nd {
        return 0;
    }
    // `nd` closes before the duplicate is made, as in Microsoft's 6.00 and 7.10: when
    // DuplicateHandle then fails, `nd` stays closed (tools/wineprobe/msvcrt_fd_review: "_dup2(closed
    // src, open dst)=-1 errno=9 dst_handle=none"; Wine duplicates first and keeps it: Microsoft
    // wins, issue 1346).
    if state().fd(nd).is_some() {
        fd_close(ctx, nd);
    }
    // The new descriptor's handle: kernel32's duplicate (the same value, one more reference:
    // a file closes with the last of them, a pipe end once its count is gone).
    if let Target::File(h) | Target::Pipe(h) = copy.target {
        const DUPLICATE_SAME_ACCESS: u32 = 2;
        let me = kernel32::CURRENT_PROCESS_HANDLE;
        if !kernel32::DuplicateHandle(ctx, me, h, me, 0, 0, false, DUPLICATE_SAME_ACCESS) {
            super::super::path::set_oserr(ctx, kernel32::last_error());
            return -1;
        }
    }
    let handle = target_handle(&copy.target);
    state().fds_set(nd, copy);
    set_std_handle(ctx, nd, handle);
    pioinfo_sync(ctx, nd);
    0
}

/// _dup: the lowest free descriptor as a second one for `od`.
// Wine: dlls/msvcrt/file.c _dup (_dup2 to the descriptor msvcrt_alloc_fd would give).
#[win32_derive::dllexport(cdecl)]
pub fn _dup(ctx: &mut Context, od: i32) -> i32 {
    ensure_std(ctx);
    let nd = free_fd();
    if _dup2(ctx, od, nd) == 0 { nd } else { -1 }
}

/// _pipe: a pipe's read end in pfds[0] and write end in pfds[1]. `textmode` takes _O_BINARY or
/// _O_TEXT (neither: _fmode's mode); _O_NOINHERIT has nothing to apply to here.
// Wine: dlls/msvcrt/file.c _pipe: EINVAL for a NULL array; CreatePipe; both descriptors
// WX_PIPE with split_oflags' mode.
#[win32_derive::dllexport(cdecl)]
pub fn _pipe(ctx: &mut Context, pfds: u32, psize: u32, textmode: i32) -> i32 {
    if pfds == 0 {
        set_errno(ctx, EINVAL);
        return -1;
    }
    let handles = galloc(ctx, 8);
    if !kernel32::CreatePipe(ctx, handles, handles.wrapping_add(4), 0, psize) {
        super::super::path::set_oserr(ctx, kernel32::last_error());
        return -1;
    }
    let r = ctx.memory.read::<u32>(handles);
    let w = ctx.memory.read::<u32>(handles.wrapping_add(4));
    // Neither mode given: _fmode's, as _sopen does (review of 3af6b4e4).
    let text = if textmode & O_BINARY != 0 {
        false
    } else if textmode & O_TEXT != 0 {
        true
    } else {
        crate::msvcrt::data_export(ctx, "_fmode")
            .map_or(true, |a| ctx.memory.read::<i32>(a) & O_BINARY == 0)
    };
    let rfd = new_fd(ctx, Target::Pipe(r), text, false);
    let wfd = new_fd(ctx, Target::Pipe(w), text, false);
    ctx.memory.write::<i32>(pfds, rfd);
    ctx.memory.write::<i32>(pfds.wrapping_add(4), wfd);
    0
}

/// _setmode: _O_TEXT or _O_BINARY for a descriptor; returns the mode it had.
// Wine: dlls/msvcrt/file.c _setmode: a mode other than the text and binary ones is EINVAL
// (checked first), a descriptor not open is EBADF. Microsoft's 6.00 and 7.10 agree on both.
#[win32_derive::dllexport(cdecl)]
pub fn _setmode(ctx: &mut Context, fd: i32, mode: i32) -> i32 {
    ensure_std(ctx);
    if mode != O_TEXT && mode != O_BINARY {
        if crate::msvcrt::version::msvcr_ver() >= 80
            && matches!(mode, O_WTEXT | O_U16TEXT | O_U8TEXT)
        {
            // msvcr80 added the wide text modes (Wine: _setmode accepts them for
            // _MSVCR_VER >= 80); no descriptor here translates UTF-16 or UTF-8 text.
            crate::faked::faked!(
                kind: "refused",
                "msvcrt",
                "_setmode _O_WTEXT/_O_U16TEXT/_O_U8TEXT (msvcr80+): refused with EINVAL, no wide text descriptors"
            );
        }
        set_errno(ctx, EINVAL);
        return -1;
    }
    let old = state().fd(fd).map(|f| {
        let old = if f.text { O_TEXT } else { O_BINARY };
        f.text = mode == O_TEXT;
        old
    });
    let Some(old) = old else {
        set_errno(ctx, EBADF);
        return -1;
    };
    pioinfo_sync(ctx, fd);
    old
}

/// _fstat: struct _stat for a descriptor: a file's size and mode (read and write for all, as
/// _stat gives), a pipe's _S_IFIFO, the console's _S_IFCHR (st_dev and st_rdev the descriptor).
/// The layout is _stat's (36 bytes in 32-bit code, _stat64i32's 48 in 64-bit code).
// Wine: dlls/msvcrt/file.c _fstat64 (GetFileType's three cases). A descriptor not open is EBADF
// as in Microsoft's 6.00 and 7.10; Wine returns -1 without setting errno (Microsoft wins).
#[win32_derive::dllexport(cdecl)]
pub fn _fstat(ctx: &mut Context, fd: i32, buf: u32) -> i32 {
    ensure_std(ctx);
    let Some((target, _, _)) = fd_info(fd) else {
        set_errno(ctx, EBADF);
        return -1;
    };
    if buf == 0 {
        set_errno(ctx, EINVAL);
        return -1;
    }
    let (mode, dev, size) = match target {
        Target::Pipe(_) => (S_IFIFO, fd as u32, 0),
        Target::Console(_) => (S_IFCHR, fd as u32, 0),
        Target::File(h) => {
            let size = with_file(h, |file| {
                let at = file.stream_position()?;
                let end = file.seek(SeekFrom::End(0))?;
                file.seek(SeekFrom::Start(at))?;
                Ok::<u64, std::io::Error>(end)
            })
            .and_then(Result::ok)
            .unwrap_or(0);
            crate::faked::faked!(
                "msvcrt",
                "_stat/_findfirst times are 0 (host files carry no times)"
            );
            (S_IFREG | 0o444 | 0o222, 0, size)
        }
    };
    let len: u32 = if ctx.cpu.long_mode() { 48 } else { 36 };
    for i in 0..len {
        ctx.memory.write::<u8>(buf.wrapping_add(i), 0);
    }
    ctx.memory.write::<u32>(buf, dev);
    ctx.memory.write::<u16>(buf.wrapping_add(6), mode);
    ctx.memory.write::<i16>(buf.wrapping_add(8), 1);
    ctx.memory.write::<u32>(buf.wrapping_add(16), dev);
    ctx.memory.write::<u32>(
        buf.wrapping_add(20),
        u32::try_from(size).unwrap_or(u32::MAX),
    );
    0
}

/// The __pioinfo data export: the ioinfo table that Microsoft's own headers' _osfile and
/// _osfhnd macros read, kept in step with the descriptors (handle and wxflag: open, pipe,
/// append, tty, text; pipech '\n'). Unused entries hold INVALID_HANDLE_VALUE, as Microsoft's
/// runtimes and Wine set them. The first block of 32 entries exists from the start; later ones
/// are allocated when a descriptor in them opens.
// Wine: dlls/msvcrt/file.c MSVCRT___pioinfo, msvcrt_set_fd (wxflag WX_OPEN | WX_PIPE |
// WX_APPEND | WX_TTY | WX_TEXT; lookahead '\n').
pub(in crate::msvcrt) fn pioinfo_var(ctx: &mut Context) -> u32 {
    ensure_std(ctx);
    if crate::msvcrt::version::msvcr_ver() >= 80 {
        // Wine's _MSVCR_VER >= 80 ioinfo carries more fields after the critical section (the
        // unicode text mode, a second lookahead, startpos, DBCS state): entries are farther
        // apart than these 6.00/7.10 ones (review of 3af6b4e4; no native msvcr80 probe yet).
        crate::faked::faked!(
            kind: "differs",
            "msvcrt",
            "__pioinfo for msvcr80+: entries keep msvcrt 6.00/msvcr71's 36/56-byte layout, not the larger msvcr80 ioinfo"
        );
    }
    let ps = ptr_size(ctx);
    let table = block(
        ctx,
        "__pioinfo",
        PIOINFO_BLOCKS.wrapping_mul(ps),
        |ctx, a| {
            for i in 0..PIOINFO_BLOCKS.wrapping_mul(ps) {
                ctx.memory.write::<u8>(a.wrapping_add(i), 0);
            }
        },
    );
    let n = i32::try_from(state().fds.len()).unwrap_or(0);
    pioinfo_block(ctx, table, 0);
    for fd in 0..n {
        pioinfo_sync(ctx, fd);
    }
    table
}

/// Block `index` of the table, allocated (all entries unused) the first time.
fn pioinfo_block(ctx: &mut Context, table: u32, index: u32) -> u32 {
    let ps = ptr_size(ctx);
    let slot = table.wrapping_add(index.wrapping_mul(ps));
    let have = if ps == 8 {
        ctx.memory.read::<u64>(slot) as u32
    } else {
        ctx.memory.read::<u32>(slot)
    };
    if have != 0 {
        return have;
    }
    let size = ioinfo_size(ctx);
    let b = galloc(ctx, size.wrapping_mul(PIOINFO_PER_BLOCK));
    for e in 0..PIOINFO_PER_BLOCK {
        let at = b.wrapping_add(e.wrapping_mul(size));
        for i in 0..size {
            ctx.memory.write::<u8>(at.wrapping_add(i), 0);
        }
        write_entry(ctx, at, u32::MAX, 0);
    }
    write_ptr(ctx, slot, b);
    b
}

fn write_entry(ctx: &mut Context, at: u32, handle: u32, wxflag: u8) {
    let ps = ptr_size(ctx);
    if ps == 8 {
        // INVALID_HANDLE_VALUE is -1 at the full width.
        let h = if handle == u32::MAX {
            u64::MAX
        } else {
            u64::from(handle)
        };
        ctx.memory.write::<u64>(at, h);
    } else {
        ctx.memory.write::<u32>(at, handle);
    }
    ctx.memory.write::<u8>(at.wrapping_add(ps), wxflag);
    ctx.memory
        .write::<u8>(at.wrapping_add(ps.wrapping_add(1)), b'\n');
}

/// Bring descriptor `fd`'s __pioinfo entry up to date, once a program has imported the table.
pub(in crate::msvcrt) fn pioinfo_sync(ctx: &mut Context, fd: i32) {
    let Some(&table) = state().blocks.get("__pioinfo") else {
        return;
    };
    let Ok(fdu) = u32::try_from(fd) else {
        return;
    };
    if fd >= MAX_FDS {
        return;
    }
    let (handle, wxflag) = match fd_copy(fd) {
        Some(f) => {
            let mut wx = WX_OPEN;
            match f.target {
                Target::Pipe(_) => wx |= WX_PIPE,
                Target::Console(_) => wx |= WX_TTY,
                Target::File(_) => {}
            }
            if f.append {
                wx |= WX_APPEND;
            }
            if f.text {
                wx |= WX_TEXT;
            }
            (target_handle(&f.target), wx)
        }
        None => (u32::MAX, 0),
    };
    let b = pioinfo_block(ctx, table, fdu.checked_div(PIOINFO_PER_BLOCK).unwrap_or(0));
    let at = b.wrapping_add(
        fdu.checked_rem(PIOINFO_PER_BLOCK)
            .unwrap_or(0)
            .wrapping_mul(ioinfo_size(ctx)),
    );
    write_entry(ctx, at, handle, wxflag);
}

/// setbuf: setvbuf with _IOFBF and BUFSIZ (512) for a buffer, _IONBF for NULL (C99 7.19.5.5).
// Wine: dlls/msvcrt/file.c setbuf (setvbuf with _IOFBF/BUFSIZ or _IONBF: the same result).
#[win32_derive::dllexport(cdecl)]
pub fn setbuf(ctx: &mut Context, file: u32, buf: u32) {
    let mode = if buf == 0 { 4 } else { 0 };
    setvbuf(ctx, file, buf, mode, 512);
}

/// _getw: the next int (4 bytes, little-endian) of a stream; EOF when fewer are left, with the
/// stream's end-of-file flag set (Microsoft's documentation; 6.00 and 7.10: "_getw short=ffffffff
/// feof=1").
// Wine: dlls/msvcrt/file.c _getw (four _fgetc_nolock bytes; EOF and _IOEOF on a short read).
#[win32_derive::dllexport(cdecl)]
pub fn _getw(ctx: &mut Context, file: u32) -> i32 {
    let mut v = 0u32;
    for i in 0..4 {
        let c = fgetc(ctx, file);
        if c < 0 {
            return EOF;
        }
        v |= (c as u32 & 0xff).wrapping_shl(8u32.wrapping_mul(i));
    }
    v as i32
}

/// Every open stream: the _iob entries, then the extra FILEs.
fn open_streams(ctx: &mut Context) -> Vec<u32> {
    let base = iob(ctx);
    let size = file_size(ctx);
    let mut v: Vec<u32> = (0..IOB_ENTRIES)
        .map(|i| base.wrapping_add(size.wrapping_mul(i)))
        .collect();
    v.extend(state().extra_files.clone());
    v.retain(|&f| in_use(ctx, f));
    v
}

/// _flushall: flush every stream (streams here are unbuffered) and return how many are open,
/// the standard ones included (Microsoft's 6.00 and 7.10: 6 with three opened).
// Wine: dlls/msvcrt/file.c _flushall (msvcrt_flush_all_buffers counts the streams with
// _IOREAD or _IOWRT).
#[win32_derive::dllexport(cdecl)]
pub fn _flushall(ctx: &mut Context) -> i32 {
    i32::try_from(open_streams(ctx).len()).unwrap_or(i32::MAX)
}

/// _fcloseall: close every stream but stdin, stdout and stderr; returns how many closed.
// Wine: dlls/msvcrt/file.c _fcloseall (from stream 3, counting fclose's successes).
#[win32_derive::dllexport(cdecl)]
pub fn _fcloseall(ctx: &mut Context) -> i32 {
    let base = iob(ctx);
    let size = file_size(ctx);
    let mut closed: i32 = 0;
    for f in open_streams(ctx) {
        if f >= base && f < base.wrapping_add(size.wrapping_mul(3)) {
            continue;
        }
        if fclose(ctx, f) == 0 {
            closed = closed.saturating_add(1);
        }
    }
    closed
}

/// Whether a file of this (guest) name exists.
fn exists(name: &str) -> bool {
    stat_path(name).is_some()
}

/// A guest name's bytes as the path functions see them (Memory::read_str's decoding: UTF-8 when
/// valid, else one char per byte).
fn guest_name(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| char::from(b)).collect(),
    }
}

/// _mktemp: a template's last six 'X's become a letter and the five low decimal digits of an id,
/// the letter the first of 'a'..'z' giving a name no file has. NULL for a template without six
/// trailing 'X's (errno unchanged) or when all 26 names exist. The id is the thread's
/// (tools/wineprobe/msvcrt_file_exports, Microsoft's 6.00: "pid=00048 tid=00052", "_mktemp
/// suffix=a00052"; 7.10: "pid=00212 tid=00216", "_mktemp suffix=a00216").
// Wine: dlls/msvcrt/file.c _mktemp (the same shape, with the process id): Microsoft wins.
// A NULL template faults in Microsoft's 6.00; it gives NULL here, as in Wine.
#[win32_derive::dllexport(cdecl)]
pub fn _mktemp(ctx: &mut Context, template: u32) -> u32 {
    if template == 0 {
        return 0;
    }
    // The template's own bytes (a CP1252 byte stays one byte; review of 3af6b4e4).
    let mut name = ctx.memory.read_cstr(template).to_vec();
    let xs = name.iter().rev().take_while(|&&c| c == b'X').count();
    if xs < 6 {
        return 0;
    }
    let start = name.len().saturating_sub(6);
    let id = kernel32::GetCurrentThreadId(ctx) % 100_000;
    let digits = format!("{id:05}");
    for (slot, d) in name
        .iter_mut()
        .skip(start.saturating_add(1))
        .zip(digits.bytes())
    {
        *slot = d;
    }
    for letter in b'a'..=b'z' {
        if let Some(first) = name.get_mut(start) {
            *first = letter;
        }
        if !exists(&guest_name(&name)) {
            for (i, &c) in name.iter().enumerate().skip(start) {
                ctx.memory.write::<u8>(template.wrapping_add(i as u32), c);
            }
            return template;
        }
    }
    0
}

/// tmpnam's counter: the next name's number (0 gives none).
static TMPNAM_UNIQUE: AtomicU32 = AtomicU32::new(0);
/// TMP_MAX in Microsoft's stdio.h.
const TMP_MAX: u32 = 32767;

fn base32(mut n: u32) -> String {
    let mut s = Vec::new();
    while n != 0 {
        let d = (n % 32) as u8;
        s.push(if d < 10 {
            b'0'.wrapping_add(d)
        } else {
            (b'a' - 10).wrapping_add(d)
        });
        n /= 32;
    }
    s.reverse();
    String::from_utf8_lossy(&s).into_owned()
}

/// tmpnam (C99 7.19.4.4): a name no file has, into `s` (at least L_tmpnam, 14 bytes) or a buffer
/// of msvcrt's own. Microsoft's form: "\s", the process id in base 32, '.', then a counter in
/// base 32 that starts empty ("\s1g.", "\s1g.1", "\s1g.2"; 6.00, 7.10 and Wine agree). NULL once
/// the counter reaches TMP_MAX.
// Wine: dlls/msvcrt/file.c tmpnam_helper (the name's form; the counter skips names in use).
#[win32_derive::dllexport(cdecl)]
pub fn tmpnam(ctx: &mut Context, s: u32) -> u32 {
    let prefix = format!("\\s{}.", base32(kernel32::GetCurrentProcessId(ctx)));
    let name = loop {
        let n = TMPNAM_UNIQUE.load(Ordering::Relaxed);
        if n.saturating_add(1) >= TMP_MAX {
            return 0;
        }
        TMPNAM_UNIQUE.store(n.saturating_add(1), Ordering::Relaxed);
        let name = format!("{prefix}{}", base32(n));
        if !exists(&name) {
            break name;
        }
    };
    let out = if s == 0 {
        block(ctx, "tmpnam", 260, |_, _| {})
    } else {
        s
    };
    for (i, c) in name.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(out.wrapping_add(i as u32), c);
    }
    out
}

/// fgetws (C99 7.24.3.2): up to n - 1 wide characters through fgetwc, ending after a '\n',
/// then a terminating 0; NULL when the end comes before any character (Microsoft's 6.00 and
/// 7.10: "fgetws at eof=NULL"; in binary mode n = 3 gives "ab").
// Wine: dlls/msvcrt/file.c fgetws (the msvcrt behaviour reference: NULL at end before any
// character, stops after L'\n'); written from the standard, not from Wine's code.
#[win32_derive::dllexport(cdecl)]
pub fn fgetws(ctx: &mut Context, s: u32, n: i32, file: u32) -> u32 {
    if s == 0 || n <= 0 {
        return 0;
    }
    let mut at = s;
    let mut got: i32 = 0;
    while got.saturating_add(1) < n {
        let c = fgetwc(ctx, file);
        if c == 0xffff {
            if got == 0 {
                return 0;
            }
            break;
        }
        ctx.memory.write::<u16>(at, c as u16);
        at = at.wrapping_add(2);
        got = got.saturating_add(1);
        if c == u32::from(b'\n') {
            break;
        }
    }
    ctx.memory.write::<u16>(at, 0);
    s
}

/// fputws (C99 7.24.3.3): each wide character through fputwc (one byte per character in text
/// mode, "\n" as "\r\n"; two bytes in binary mode). 0 on success (Microsoft's 6.00 and 7.10),
/// EOF when a character can't be written.
// Wine: dlls/msvcrt/file.c fputws (the msvcrt behaviour reference: text mode through fputwc's
// translation); written from the standard, not from Wine's code.
#[win32_derive::dllexport(cdecl)]
pub fn fputws(ctx: &mut Context, s: u32, file: u32) -> i32 {
    if s == 0 {
        set_errno(ctx, EINVAL);
        return EOF;
    }
    let mut at = s;
    loop {
        let c = ctx.memory.read::<u16>(at);
        if c == 0 {
            return 0;
        }
        if fputwc(ctx, u32::from(c), file) == 0xffff {
            return EOF;
        }
        at = at.wrapping_add(2);
    }
}
