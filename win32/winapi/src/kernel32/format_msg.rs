// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// The message formatter is Wine's (RtlFormatMessageEx, add_format, get_arg), ported; the
// message lookup and the rest are this project's.
// See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/ntdll/rtlstr.c:
//   Copyright (C) 1996-1998 Marcus Meissner
//   Copyright (C) 2000 Alexandre Julliard
//   Copyright (C) 2003 Thomas Mertes
// Wine 12.0-rc1 dlls/kernelbase/locale.c:
//   Copyright 1995 Martin von Loewis
//   Copyright 1998 David Lee Lambert
//   Copyright 2000 Julio César Gázquez
//   Copyright 2003 Jon Griffiths
//   Copyright 2005 Dmitry Timoshkov
//   Copyright 2002, 2019 Alexandre Julliard
// The parts derived from Wine are under the GNU Lesser General Public License,
// version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

//! FormatMessageA/W: Wine's message formatter (RtlFormatMessageEx) and message lookup.
//!
//! Wine: dlls/kernelbase/locale.c FormatMessageA, FormatMessageW, get_message;
//! dlls/ntdll/rtlstr.c RtlFormatMessageEx, add_format, get_arg. Inserts (%1!d! ...) are
//! printed by msvcrt's printf engine (msvcrt/printf.rs), as Wine prints them with
//! _snwprintf_s. Where we do less than Wine: the system message table (sysmsg.rs) carries only
//! some ids, in English (FORMAT_MESSAGE_FROM_SYSTEM finds no other message, faked!), and a
//! message table's language isn't matched (the first one found).

use runtime::Context;

use super::{lock, set_last_error};
use crate::msvcrt::printf;

const FORMAT_MESSAGE_ALLOCATE_BUFFER: u32 = 0x100;
const FORMAT_MESSAGE_IGNORE_INSERTS: u32 = 0x200;
const FORMAT_MESSAGE_FROM_STRING: u32 = 0x400;
const FORMAT_MESSAGE_FROM_HMODULE: u32 = 0x800;
const FORMAT_MESSAGE_FROM_SYSTEM: u32 = 0x1000;
const FORMAT_MESSAGE_ARGUMENT_ARRAY: u32 = 0x2000;
const FORMAT_MESSAGE_MAX_WIDTH_MASK: u32 = 0xff;

const ERROR_NOT_ENOUGH_MEMORY: u32 = 8;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
const ERROR_NO_WORK_DONE: u32 = 235;
const ERROR_MR_MID_NOT_FOUND: u32 = 317;
const ERROR_RESOURCE_TYPE_NOT_FOUND: u32 = 1813;

/// Why formatting stopped (RtlFormatMessageEx's NTSTATUS).
#[derive(Debug, PartialEq)]
enum Fail {
    /// STATUS_BUFFER_OVERFLOW
    Overflow,
    /// STATUS_INVALID_PARAMETER
    Invalid,
}

// provenance-begin: wine-port dlls/ntdll/rtlstr.c get_arg (lines 1726-1733) (LGPL-2.1-or-later)
/// Where the inserts' arguments come from (format_message_args).
struct ArgSource {
    /// FORMAT_MESSAGE_ARGUMENT_ARRAY: an array of pointer-sized values.
    array: Option<u32>,
    /// A va_list: its current position.
    list: Option<u32>,
    /// The last argument used (1-based).
    last: usize,
    /// The arguments read from the va_list so far.
    fetched: Vec<u64>,
    long_mode: bool,
}

// provenance: wine-port dlls/ntdll/rtlstr.c [get_arg] (LGPL-2.1-or-later)
impl ArgSource {
    /// get_arg: argument `nr` (1-based; None: the one after the last), reading the va_list up
    /// to it.
    fn get(&mut self, ctx: &Context, nr: Option<usize>, is64: bool) -> u64 {
        let nr = nr.unwrap_or(self.last.saturating_add(1));
        while nr > self.last {
            let at = self.list.unwrap_or(0);
            let (v, step) = if self.long_mode || is64 {
                (ctx.memory.read::<u64>(at), 8)
            } else {
                (ctx.memory.read::<u32>(at) as u64, 4)
            };
            self.list = Some(at.wrapping_add(step));
            // arglist[last++] = v: `last` can have been moved back (a '*' width), so the
            // value goes at `last`, not after everything fetched so far.
            if let Some(slot) = self.fetched.get_mut(self.last) {
                *slot = v;
            } else {
                self.fetched.push(v);
            }
            self.last = self.last.saturating_add(1);
        }
        nr.checked_sub(1)
            .and_then(|i| self.fetched.get(i))
            .copied()
            .unwrap_or(0)
    }

    fn array_at(&self, ctx: &Context, i: usize) -> u64 {
        let base = self.array.unwrap_or(0);
        if self.long_mode {
            ctx.memory
                .read::<u64>(base.wrapping_add((i as u32).wrapping_mul(8)))
        } else {
            ctx.memory
                .read::<u32>(base.wrapping_add((i as u32).wrapping_mul(4))) as u64
        }
    }
}
// provenance-end

/// The formatter's output: a buffer of at most `cap` UTF-16 units.
struct Out {
    buf: Vec<u16>,
    cap: usize,
}

impl Out {
    fn add(&mut self, s: &[u16]) -> Result<(), Fail> {
        if s.len() > self.cap.saturating_sub(self.buf.len()) {
            return Err(Fail::Overflow);
        }
        self.buf.extend_from_slice(s);
        Ok(())
    }
}

const fn w(c: u8) -> u16 {
    c as u16
}

// provenance: wine-port dlls/ntdll/rtlstr.c [add_format] (LGPL-2.1-or-later)
/// add_format: insert number `insert` at src[i..] (i just past its digits). Returns where
/// the message continues.
fn add_format(
    ctx: &mut Context,
    out: &mut Out,
    src: &[u16],
    i: usize,
    insert: usize,
    ansi: bool,
    args: &mut ArgSource,
    scratch: &mut Option<u32>,
) -> Result<usize, Fail> {
    let at = |k: usize| src.get(k).copied().unwrap_or(0);
    let mut fmt: Vec<u16> = vec![w(b'%')];
    let mut is_64 = false;
    let mut stars: u32 = 0;
    let mut next = i;
    if at(i) == w(b'!') {
        let start = i.saturating_add(1);
        let Some(len) = src
            .get(start..)
            .and_then(|s| s.iter().position(|&c| c == w(b'!')))
        else {
            return Err(Fail::Invalid);
        };
        // (fmt holds 32 units: '%', the spec and the nul.)
        if len > 30 {
            return Err(Fail::Invalid);
        }
        let end = start.saturating_add(len);
        next = end.saturating_add(1);
        let mut k = start;
        while k < end && b"0123456789 +-*#.".iter().any(|&c| w(c) == at(k)) {
            if at(k) == w(b'*') {
                stars = stars.saturating_add(1);
            }
            fmt.push(at(k));
            k = k.saturating_add(1);
        }
        if stars > 2 {
            return Err(Fail::Invalid);
        }
        let c = at(k);
        if k < end && [b'c', b'C', b's', b'S'].iter().any(|&x| w(x) == c) {
            // The A function's strings are narrow: %s and %S swap (Wine: add_format).
            if ansi {
                fmt.push(c ^ 0x20);
                k = k.saturating_add(1);
            }
        } else if c == w(b'I')
            && !args.long_mode
            && at(k.saturating_add(1)) == w(b'6')
            && at(k.saturating_add(2)) == w(b'4')
        {
            is_64 = true;
        }
        fmt.extend(src.get(k..end).unwrap_or_default());
    } else {
        fmt.push(if ansi { w(b'S') } else { w(b's') });
    }

    // The values printf reads: up to two widths/precisions, then the value (a 64-bit one as two
    // slots in 32-bit code).
    let mut vals: Vec<u64> = Vec::with_capacity(5);
    if args.list.is_some() {
        if insert > 1 {
            args.get(ctx, Some(insert.saturating_sub(1)), is_64); // the previous ones read first
        }
        let mut nr = Some(insert);
        for _ in 0..stars {
            vals.push(args.get(ctx, nr, false));
            nr = None;
        }
        // Windows' bug, as Wine replicates: with a va_list, a width or precision drops an
        // argument.
        if nr.is_none() {
            args.last = args.last.saturating_sub(1);
        }
        let v = args.get(ctx, nr, is_64);
        if args.long_mode {
            vals.push(v); // one 8-byte slot holds it whole
        } else {
            vals.push(v & 0xffff_ffff);
            vals.push(v >> 32);
        }
    } else if args.array.is_some() {
        vals.push(args.array_at(ctx, insert.saturating_sub(1)));
        args.last = args.last.max(insert);
        // Windows' bug, as Wine replicates: I64 takes the first value as 64-bit even when it is
        // a width or precision.
        if is_64 {
            vals.push(0);
        }
        for _ in 0..stars {
            vals.push(args.array_at(ctx, args.last));
            args.last = args.last.saturating_add(1);
        }
    } else {
        return Err(Fail::Invalid);
    }
    vals.resize(5, 0);

    // printf reads them from guest memory, as a va_list.
    let scratch = *scratch.get_or_insert_with(|| lock().process_heap.alloc(&mut ctx.memory, 40));
    let slot = if args.long_mode { 8 } else { 4 };
    for (n, v) in vals.iter().enumerate() {
        let a = scratch.wrapping_add((n as u32).wrapping_mul(slot));
        if args.long_mode {
            ctx.memory.write::<u64>(a, *v);
        } else {
            ctx.memory.write::<u32>(a, *v as u32);
        }
    }
    fmt.push(0);
    let mut pa = printf::Args::va_list(ctx, scratch);
    let text = printf::format(ctx, &fmt, &mut pa, true).map_err(|_| Fail::Invalid)?;
    // _snwprintf_s with count = room - 1: what doesn't fit (with its nul) overflows.
    if text.len() >= out.cap.saturating_sub(out.buf.len()) {
        return Err(Fail::Overflow);
    }
    out.add(&text)?;
    Ok(next)
}

// provenance-begin: wine-port dlls/ntdll/rtlstr.c RtlFormatMessageEx (lines 1823-1946) (LGPL-2.1-or-later)
/// RtlFormatMessageEx: format `src` (UTF-16, nul-terminated or not) into at most `cap` units,
/// the nul included. On overflow the output so far comes back with the error.
fn format_message(
    ctx: &mut Context,
    src: &[u16],
    width: u32,
    ignore_inserts: bool,
    ansi: bool,
    args: &mut ArgSource,
    cap: usize,
) -> (Vec<u16>, Result<(), Fail>) {
    let mut scratch = None;
    let mut out = Out {
        buf: Vec::new(),
        cap,
    };
    let r = format_into(
        ctx,
        &mut out,
        src,
        width as usize,
        ignore_inserts,
        ansi,
        args,
        &mut scratch,
    );
    if let Some(scratch) = scratch {
        lock().process_heap.free(&mut ctx.memory, scratch);
    }
    (out.buf, r)
}

// provenance: wine-port dlls/ntdll/rtlstr.c [RtlFormatMessageEx] (LGPL-2.1-or-later)
fn format_into(
    ctx: &mut Context,
    out: &mut Out,
    src: &[u16],
    width: usize,
    ignore_inserts: bool,
    ansi: bool,
    args: &mut ArgSource,
    scratch: &mut Option<u32>,
) -> Result<(), Fail> {
    const CRLF: [u16; 2] = [w(b'\r'), w(b'\n')];
    let at = |k: usize| src.get(k).copied().unwrap_or(0);
    let mut line = 0usize; // where the last line starts
    let mut space: Option<usize> = None; // the last space
    let mut i = 0usize;
    while at(i) != 0 {
        let c = at(i);
        let newline = |out: &mut Out, line: &mut usize, space: &mut Option<usize>| {
            let r = out.add(&CRLF);
            *line = out.buf.len();
            *space = None;
            r
        };
        if c == w(b'\r') || c == w(b'\n') {
            if c == w(b'\r') && at(i.saturating_add(1)) == w(b'\n') {
                i = i.saturating_add(1);
            }
            if width == 0 {
                newline(out, &mut line, &mut space)?;
            } else {
                space = Some(out.buf.len());
                out.add(&[w(b' ')])?;
            }
            i = i.saturating_add(1);
        } else if c == w(b' ') {
            space = Some(out.buf.len());
            out.add(&[w(b' ')])?;
            i = i.saturating_add(1);
        } else if c == w(b'\t') {
            if out
                .buf
                .len()
                .checked_sub(1)
                .is_some_and(|l| space == Some(l))
            {
                space = Some(out.buf.len());
            }
            out.add(&[w(b'\t')])?;
            i = i.saturating_add(1);
        } else if c == w(b'%') {
            i = i.saturating_add(1);
            let e = at(i);
            match e {
                0 => return Err(Fail::Invalid),
                _ if e == w(b't') && width == 0 => {
                    out.add(&[w(b'\t')])?;
                    i = i.saturating_add(1);
                }
                _ if e == w(b't') || e == w(b'n') => {
                    newline(out, &mut line, &mut space)?;
                    i = i.saturating_add(1);
                }
                _ if e == w(b'r') => {
                    out.add(&[w(b'\r')])?;
                    line = out.buf.len();
                    space = None;
                    i = i.saturating_add(1);
                }
                _ if e == w(b'0') => {
                    // The message ends here, with no newline.
                    break;
                }
                _ if (w(b'1')..=w(b'9')).contains(&e) && !ignore_inserts => {
                    let mut nr = e.saturating_sub(w(b'0')) as usize;
                    i = i.saturating_add(1);
                    if (w(b'0')..=w(b'9')).contains(&at(i)) {
                        nr = nr
                            .saturating_mul(10)
                            .saturating_add(at(i).saturating_sub(w(b'0')) as usize);
                        i = i.saturating_add(1);
                    }
                    i = add_format(ctx, out, src, i, nr, ansi, args, scratch)?;
                }
                _ => {
                    if ignore_inserts {
                        out.add(&[w(b'%'), e])?;
                    } else {
                        out.add(&[e])?;
                    }
                    i = i.saturating_add(1);
                }
            }
        } else {
            out.add(&[c])?;
            i = i.saturating_add(1);
        }

        // Wrap at the width: at the last space, or at the end of the output.
        if width != 0 && out.buf.len().saturating_sub(line) >= width {
            let (mut sp, next) = match space {
                Some(sp) => (sp, sp.saturating_add(1)),
                None => (out.buf.len(), out.buf.len()),
            };
            if space.is_some() {
                while sp > line
                    && out
                        .buf
                        .get(sp.saturating_sub(1))
                        .is_some_and(|&c| c == w(b' ') || c == w(b'\t'))
                {
                    sp = sp.saturating_sub(1);
                }
            }
            let grows = 2usize.saturating_sub(next.saturating_sub(sp));
            if out.cap.saturating_sub(out.buf.len()) < grows {
                return Err(Fail::Overflow);
            }
            out.buf.splice(sp..next.min(out.buf.len()), CRLF);
            line = sp.saturating_add(2);
            space = None;
        }
    }
    out.add(&[0])
}
// provenance-end

/// ANSI (Windows-1252) bytes as UTF-16, and back ('?' for what it can't hold).
fn from_ansi(b: &[u8]) -> Vec<u16> {
    b.iter()
        .map(|&c| super::nls::cp1252_to_unicode(c))
        .collect()
}

fn to_ansi(u: &[u16]) -> Vec<u8> {
    u.iter()
        .map(|&c| super::nls::unicode_to_cp1252(c).unwrap_or(b'?'))
        .collect()
}

/// A message's text from a module's RT_MESSAGETABLE (RtlFindMessage): Err is the error code.
fn find_message(ctx: &Context, module: u32, id: u32) -> Result<Vec<u16>, u32> {
    let data: Vec<u8> = {
        let state = lock();
        match state.find_resource_in(
            ctx,
            module,
            exe::ResourceName::Id(11), // RT_MESSAGETABLE
            exe::ResourceName::Id(1),
        ) {
            Some(d) => d.to_vec(),
            None => return Err(ERROR_RESOURCE_TYPE_NOT_FOUND),
        }
    };
    let u32_at = |o: usize| -> Option<u32> {
        Some(u32::from_le_bytes(
            data.get(o..o.checked_add(4)?)?.try_into().ok()?,
        ))
    };
    let u16_at = |o: usize| -> Option<u16> {
        Some(u16::from_le_bytes(
            data.get(o..o.checked_add(2)?)?.try_into().ok()?,
        ))
    };
    let blocks = u32_at(0).ok_or(ERROR_MR_MID_NOT_FOUND)?;
    for b in 0..blocks.min(0x10000) as usize {
        let o = 4usize.saturating_add(b.saturating_mul(12));
        let (Some(low), Some(high), Some(off)) = (
            u32_at(o),
            u32_at(o.saturating_add(4)),
            u32_at(o.saturating_add(8)),
        ) else {
            break;
        };
        if !(low..=high).contains(&id) {
            continue;
        }
        let mut e = off as usize;
        for _ in low..id {
            e = e.saturating_add(u16_at(e).unwrap_or(0).max(1) as usize);
        }
        let len = u16_at(e).ok_or(ERROR_MR_MID_NOT_FOUND)? as usize;
        let flags = u16_at(e.saturating_add(2)).ok_or(ERROR_MR_MID_NOT_FOUND)?;
        let text = data
            .get(e.saturating_add(4)..e.saturating_add(len.max(4)))
            .unwrap_or_default();
        return Ok(if flags & 1 != 0 {
            // MESSAGE_RESOURCE_UNICODE
            text.chunks_exact(2)
                .map(|p| p.iter().rev().fold(0u16, |a, &b| (a << 8) | b as u16))
                .take_while(|&c| c != 0)
                .collect()
        } else {
            from_ansi(text.split(|&c| c == 0).next().unwrap_or_default())
        });
    }
    Err(ERROR_MR_MID_NOT_FOUND)
}

// provenance: wine-port dlls/kernelbase/locale.c get_message (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// get_message: the message's text (UTF-16, without a nul). Err is the error code.
fn get_message(
    ctx: &Context,
    flags: u32,
    source: u32,
    id: u32,
    ansi: bool,
) -> Result<Vec<u16>, u32> {
    if flags & FORMAT_MESSAGE_FROM_STRING != 0 {
        if source == 0 {
            return Err(ERROR_INVALID_PARAMETER);
        }
        return Ok(if ansi {
            from_ansi(ctx.memory.read_cstr(source))
        } else {
            ctx.memory.read_wstr(source).into_vec()
        });
    }
    let mut err = ERROR_INVALID_PARAMETER;
    if flags & FORMAT_MESSAGE_FROM_HMODULE != 0 {
        let module = if source == 0 {
            lock().image_base
        } else {
            source
        };
        match find_message(ctx, module, id) {
            Ok(m) => return Ok(m),
            Err(e) => err = e,
        }
    }
    if flags & FORMAT_MESSAGE_FROM_SYSTEM != 0 {
        // The table and its lookup are this project's (sysmsg.rs, Apache-2.0).
        if let Some(text) = super::sysmsg::system_message(id) {
            return Ok(text.encode_utf16().collect());
        }
        crate::faked::faked!(
            "kernel32",
            "FormatMessage FROM_SYSTEM: message id not in the system table (ERROR_MR_MID_NOT_FOUND)"
        );
        err = ERROR_MR_MID_NOT_FOUND;
    }
    Err(err)
}

fn arg_source(ctx: &Context, flags: u32, args: u32, force_array: bool) -> ArgSource {
    let long_mode = ctx.cpu.long_mode();
    let (array, list) = if args == 0 {
        (None, None)
    } else if flags & FORMAT_MESSAGE_ARGUMENT_ARRAY != 0 || force_array {
        (Some(args), None)
    } else {
        // A va_list*: the va_list is a pointer to the arguments.
        let p = if long_mode {
            ctx.memory.read::<u64>(args) as u32
        } else {
            ctx.memory.read::<u32>(args)
        };
        (None, Some(p))
    };
    ArgSource {
        array,
        list,
        last: 0,
        fetched: Vec::new(),
        long_mode,
    }
}

/// Store a va_list's advanced position back through `args` (the caller's va_list*): Wine's
/// RtlFormatMessage reads its inserts with va_arg on the caller's own va_list, so the arguments
/// it got through stay eaten (Wine: dlls/ntdll/rtlstr.c get_arg; kernel32/tests/format_msg.c
/// test_message_arg_eaten). An argument array or a copied va_list (ALLOCATE_BUFFER) isn't moved,
/// nor is a va_list nothing was read from (every read advances it and is kept in `fetched`).
fn write_back_list(ctx: &mut Context, args: u32, src: &ArgSource) {
    if let Some(pos) = src.list
        && args != 0
        && !src.fetched.is_empty()
    {
        if src.long_mode {
            ctx.memory.write::<u64>(args, pos as u64);
        } else {
            ctx.memory.write::<u32>(args, pos);
        }
    }
}

fn width_of(flags: u32) -> u32 {
    match flags & FORMAT_MESSAGE_MAX_WIDTH_MASK {
        0xff => u32::MAX,
        w => w,
    }
}

fn write_ptr(ctx: &mut Context, at: u32, v: u32) {
    if ctx.cpu.long_mode() {
        ctx.memory.write::<u64>(at, v as u64);
    } else {
        ctx.memory.write::<u32>(at, v);
    }
}

fn write_units(ctx: &mut Context, at: u32, units: &[u16]) -> bool {
    let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
    crate::guest::write_bytes(&mut ctx.memory, at, &bytes)
}

// provenance: wine-port dlls/kernelbase/locale.c FormatMessageA (lines 5427-5505) (LGPL-2.1-or-later)
// Wine: dlls/kernelbase/locale.c FormatMessageA
#[win32_derive::dllexport]
pub fn FormatMessageA(
    ctx: &mut Context,
    dwFlags: u32,
    lpSource: u32,
    dwMessageId: u32,
    _dwLanguageId: u32,
    lpBuffer: u32,
    nSize: u32,
    Arguments: u32,
) -> u32 {
    let allocate = dwFlags & FORMAT_MESSAGE_ALLOCATE_BUFFER != 0;
    if allocate {
        if lpBuffer == 0 {
            set_last_error(ERROR_NOT_ENOUGH_MEMORY);
            return 0;
        }
        write_ptr(ctx, lpBuffer, 0);
    }
    if nSize >= 32768 {
        set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let src = match get_message(ctx, dwFlags, lpSource, dwMessageId, true) {
        Ok(s) => s,
        Err(e) => {
            set_last_error(e);
            return 0;
        }
    };
    let mut args = arg_source(ctx, dwFlags, Arguments, false);
    let (result, r) = format_message(
        ctx,
        &src,
        width_of(dwFlags),
        dwFlags & FORMAT_MESSAGE_IGNORE_INSERTS != 0,
        true,
        &mut args,
        32768, // 65536 bytes
    );
    write_back_list(ctx, Arguments, &args);
    match r {
        Err(Fail::Overflow) => {
            set_last_error(ERROR_INSUFFICIENT_BUFFER);
            return 0;
        }
        Err(Fail::Invalid) => {
            set_last_error(ERROR_INVALID_PARAMETER);
            return 0;
        }
        Ok(()) => {}
    }
    let bytes = to_ansi(&result); // with its nul
    let len = bytes.len() as u32;
    if len <= 1 {
        set_last_error(ERROR_NO_WORK_DONE);
        return 0;
    }
    if allocate {
        let buf = super::LocalAlloc(ctx, 0x40 /* LMEM_ZEROINIT */, nSize.max(len));
        if buf == 0 {
            set_last_error(ERROR_NOT_ENOUGH_MEMORY);
            return 0;
        }
        crate::guest::write_bytes(&mut ctx.memory, buf, &bytes);
        write_ptr(ctx, lpBuffer, buf);
    } else if len > nSize {
        set_last_error(ERROR_INSUFFICIENT_BUFFER);
        return 0;
    } else {
        crate::guest::write_bytes(&mut ctx.memory, lpBuffer, &bytes);
    }
    len.saturating_sub(1)
}

// provenance: wine-port dlls/kernelbase/locale.c FormatMessageW (lines 5510-5575) (LGPL-2.1-or-later)
// Wine: dlls/kernelbase/locale.c FormatMessageW
#[win32_derive::dllexport]
pub fn FormatMessageW(
    ctx: &mut Context,
    dwFlags: u32,
    lpSource: u32,
    dwMessageId: u32,
    _dwLanguageId: u32,
    lpBuffer: u32,
    nSize: u32,
    Arguments: u32,
) -> u32 {
    if lpBuffer == 0 {
        set_last_error(ERROR_INVALID_PARAMETER);
        return 0;
    }
    let allocate = dwFlags & FORMAT_MESSAGE_ALLOCATE_BUFFER != 0;
    if allocate {
        write_ptr(ctx, lpBuffer, 0);
    }
    let src = match get_message(ctx, dwFlags, lpSource, dwMessageId, false) {
        Ok(s) => s,
        Err(e) => {
            set_last_error(e);
            return 0;
        }
    };
    let width = width_of(dwFlags);
    let ignore = dwFlags & FORMAT_MESSAGE_IGNORE_INSERTS != 0;
    let (result, r) = if allocate {
        // As much as it takes, from 64 KiB up. A va_list is read afresh each time (va_copy).
        let mut cap = (nSize as usize).max(32768);
        loop {
            let mut args = arg_source(ctx, dwFlags, Arguments, false);
            let (result, r) = format_message(ctx, &src, width, ignore, false, &mut args, cap);
            if r != Err(Fail::Overflow) || cap >= 1 << 24 {
                break (result, r);
            }
            cap = cap.saturating_mul(2);
        }
    } else {
        let mut args = arg_source(ctx, dwFlags, Arguments, false);
        let out = format_message(ctx, &src, width, ignore, false, &mut args, nSize as usize);
        write_back_list(ctx, Arguments, &args);
        out
    };
    match r {
        Err(Fail::Overflow) => {
            if !allocate {
                // What fit is in the buffer, and buffer[size - 1] = 0 even when nothing did
                // (Wine: FormatMessageW; format_msg.c test_message_arg_eaten).
                let n = result.len().min(nSize as usize);
                write_units(ctx, lpBuffer, result.get(..n).unwrap_or_default());
                if let Some(last) = nSize.checked_sub(1) {
                    write_units(ctx, lpBuffer.wrapping_add(last.wrapping_mul(2)), &[0]);
                }
            }
            set_last_error(ERROR_INSUFFICIENT_BUFFER);
            return 0;
        }
        Err(Fail::Invalid) => {
            set_last_error(ERROR_INVALID_PARAMETER);
            return 0;
        }
        Ok(()) => {}
    }
    let units = result.len() as u32; // with its nul
    if allocate {
        if units > 1 {
            let bytes = units.max(nSize).saturating_mul(2);
            let buf = super::LocalAlloc(ctx, 0, bytes);
            write_units(ctx, buf, &result);
            write_ptr(ctx, lpBuffer, buf);
        }
    } else {
        write_units(ctx, lpBuffer, &result);
    }
    if units <= 1 {
        set_last_error(ERROR_NO_WORK_DONE);
    }
    units.saturating_sub(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fmt(src: &str, width: u32, ignore: bool) -> (String, Result<(), Fail>) {
        let mut ctx = crate::test_util::context();
        let src: Vec<u16> = src.encode_utf16().chain([0]).collect();
        let mut args = ArgSource {
            array: None,
            list: None,
            last: 0,
            fetched: Vec::new(),
            long_mode: false,
        };
        let (out, r) = format_message(&mut ctx, &src, width, ignore, false, &mut args, 4096);
        let s = String::from_utf16_lossy(out.split(|&c| c == 0).next().unwrap_or_default());
        (s, r)
    }

    /// Wine's format_msg.c: escapes, %0, line breaks, inserts ignored, width wrapping.
    #[test]
    fn format_message_as_wine() {
        assert_eq!(fmt("a%%b%.c%!d", 0, false).0, "a%b.c!d");
        assert_eq!(fmt("x%ny%tz", 0, false).0, "x\r\ny\tz");
        assert_eq!(fmt("ab%0cd", 0, false).0, "ab");
        assert_eq!(fmt("a\nb\r\nc", 0, false).0, "a\r\nb\r\nc");
        assert_eq!(fmt("%1 and %2", 0, true).0, "%1 and %2");
        assert_eq!(fmt("trailing%", 0, false).1, Err(Fail::Invalid));
        // An insert without arguments is an invalid parameter.
        assert_eq!(fmt("%1", 0, false).1, Err(Fail::Invalid));
        // Width 0xff (u32::MAX): newlines become spaces, no breaks.
        assert_eq!(fmt("a\nb", u32::MAX, false).0, "a b");
        // Width 5: broken at the last space.
        assert_eq!(fmt("aaa bbb ccc", 5, false).0, "aaa\r\nbbb\r\nccc");
    }
}
