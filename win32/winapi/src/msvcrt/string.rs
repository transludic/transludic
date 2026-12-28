// SPDX-License-Identifier: Apache-2.0 AND BSD-3-Clause AND LGPL-2.1-or-later
// The function parse_int is a port of FreeBSD libc's strtoll (its notice is at it); strtok is
// a port of Wine's dlls/msvcrt/string.c strtok (LGPL-2.1-or-later; Copyright 1996 Marcus
// Meissner, 2000 Alexandre Julliard and others); the rest is Apache-2.0. See NOTICE and
// doc/LICENSING.md.

//! Strings, memory, character classes (the C locale) and number parsing.

use runtime::Context;

use super::{EINVAL, ERANGE, Tls, set_errno, state, tls};

fn cstr(ctx: &Context, addr: u32) -> &[u8] {
    ctx.memory.read_cstr(addr)
}

fn strlen_at(ctx: &Context, addr: u32) -> u32 {
    cstr(ctx, addr).len() as u32
}

/// Copy `n` bytes within guest memory (overlap allowed), clamped to guest memory bounds.
fn copy(ctx: &mut Context, dst: u32, src: u32, n: u32) {
    if n == 0 {
        return;
    }
    let s = runtime::fold(src) as usize;
    let d = runtime::fold(dst) as usize;
    let len = ctx.memory.bytes.len();
    let avail = len.saturating_sub(s).min(len.saturating_sub(d));
    let count = (n as usize).min(avail);
    if count != 0
        && let Some(end) = s.checked_add(count)
    {
        ctx.memory.bytes.copy_within(s..end, d);
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn strlen(ctx: &mut Context, s: u32) -> u32 {
    strlen_at(ctx, s)
}

// Wine: dlls/msvcrt/string.c strnlen
#[win32_derive::dllexport(cdecl)]
pub fn strnlen(ctx: &mut Context, s: u32, #[size_t] max: u32) -> u32 {
    let start = runtime::fold(s) as usize;
    let Some(rest) = ctx.memory.bytes.get(start..) else {
        return 0;
    };
    let limit = (max as usize).min(rest.len());
    rest.get(..limit)
        .unwrap_or(&[])
        .iter()
        .position(|&b| b == 0)
        .unwrap_or(limit) as u32
}

// Wine: dlls/msvcrt/string.c strcpy
#[win32_derive::dllexport(cdecl)]
pub fn strcpy(ctx: &mut Context, dst: u32, src: u32) -> u32 {
    let n = strlen_at(ctx, src).saturating_add(1);
    copy(ctx, dst, src, n);
    dst
}

/// Copies at most n bytes and pads with NULs to n; no terminator if src is that long.
// Wine: dlls/msvcrt/string.c strncpy
#[win32_derive::dllexport(cdecl)]
pub fn strncpy(ctx: &mut Context, dst: u32, src: u32, #[size_t(nothing)] n: u32) -> u32 {
    let len = strnlen(ctx, src, n);
    copy(ctx, dst, src, len);
    let rem = n.saturating_sub(len) as usize;
    if rem != 0 {
        let start = runtime::fold(dst.wrapping_add(len)) as usize;
        if let Some(rest) = ctx.memory.bytes.get_mut(start..) {
            let fill = rem.min(rest.len());
            if let Some(slot) = rest.get_mut(..fill) {
                slot.fill(0);
            }
        }
    }
    dst
}

// Wine: dlls/msvcrt/string.c strcat
#[win32_derive::dllexport(cdecl)]
pub fn strcat(ctx: &mut Context, dst: u32, src: u32) -> u32 {
    let end = dst.wrapping_add(strlen_at(ctx, dst));
    strcpy(ctx, end, src);
    dst
}

// Wine: dlls/msvcrt/string.c strncat
#[win32_derive::dllexport(cdecl)]
pub fn strncat(ctx: &mut Context, dst: u32, src: u32, #[size_t] n: u32) -> u32 {
    let end = dst.wrapping_add(strlen_at(ctx, dst));
    let len = strnlen(ctx, src, n);
    copy(ctx, end, src, len);
    let term = end.wrapping_add(len);
    if (runtime::fold(term) as usize) < ctx.memory.bytes.len() {
        ctx.memory.write::<u8>(term, 0);
    }
    dst
}

fn sign(o: std::cmp::Ordering) -> i32 {
    o as i32
}

#[win32_derive::dllexport(cdecl)]
pub fn strcmp(ctx: &mut Context, a: u32, b: u32) -> i32 {
    sign(cstr(ctx, a).cmp(cstr(ctx, b)))
}

#[win32_derive::dllexport(cdecl)]
pub fn strncmp(ctx: &mut Context, a: u32, b: u32, #[size_t] n: u32) -> i32 {
    // Wine: dlls/msvcrt/string.c strncmp: msvcrt.dll (_MSVCR_VER 0) returns the difference of the
    // first differing bytes, unsigned (tools/wineprobe/msvcrt_batch2: "abc" against "ABD" is 32);
    // msvcr70/71 and msvcr110 on return -1/0/1.
    let (a, b) = (cstr(ctx, a), cstr(ctx, b));
    for i in 0..n as usize {
        let (c1, c2) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if c1 != c2 || c1 == 0 {
            return i32::from(c1).wrapping_sub(i32::from(c2));
        }
    }
    0
}

/// The difference of the first differing characters, lowercased.
fn icmp(a: &[u8], b: &[u8], n: usize) -> i32 {
    for i in 0..n {
        let c1 = a.get(i).copied().unwrap_or(0).to_ascii_lowercase() as i32;
        let c2 = b.get(i).copied().unwrap_or(0).to_ascii_lowercase() as i32;
        if c1 != c2 || c1 == 0 {
            return c1 - c2;
        }
    }
    0
}

#[win32_derive::dllexport(cdecl)]
pub fn _stricmp(ctx: &mut Context, a: u32, b: u32) -> i32 {
    icmp(cstr(ctx, a), cstr(ctx, b), usize::MAX)
}

// Wine: include/msvcrt/string.h declares the lengths size_t, of the caller's width.
#[win32_derive::dllexport(cdecl)]
pub fn _strnicmp(ctx: &mut Context, a: u32, b: u32, #[size_t] n: u32) -> i32 {
    icmp(cstr(ctx, a), cstr(ctx, b), n as usize)
}

#[win32_derive::dllexport(cdecl)]
pub fn _strcmpi(ctx: &mut Context, a: u32, b: u32) -> i32 {
    _stricmp(ctx, a, b)
}

/// strchr finds the terminator too.
#[win32_derive::dllexport(cdecl)]
pub fn strchr(ctx: &mut Context, s: u32, c: i32) -> u32 {
    let bytes = cstr(ctx, s);
    let c = c as u8;
    match bytes.iter().position(|&b| b == c) {
        Some(i) => s + i as u32,
        None if c == 0 => s + bytes.len() as u32,
        None => 0,
    }
}

#[win32_derive::dllexport(cdecl)]
pub fn strrchr(ctx: &mut Context, s: u32, c: i32) -> u32 {
    let bytes = cstr(ctx, s);
    let c = c as u8;
    if c == 0 {
        return s + bytes.len() as u32;
    }
    bytes
        .iter()
        .rposition(|&b| b == c)
        .map_or(0, |i| s + i as u32)
}

#[win32_derive::dllexport(cdecl)]
pub fn strstr(ctx: &mut Context, s: u32, sub: u32) -> u32 {
    let (hay, needle) = (cstr(ctx, s), cstr(ctx, sub));
    if needle.is_empty() {
        return s;
    }
    hay.windows(needle.len())
        .position(|w| w == needle)
        .map_or(0, |i| s + i as u32)
}

#[win32_derive::dllexport(cdecl)]
pub fn strpbrk(ctx: &mut Context, s: u32, accept: u32) -> u32 {
    let set = cstr(ctx, accept);
    cstr(ctx, s)
        .iter()
        .position(|c| set.contains(c))
        .map_or(0, |i| s + i as u32)
}

#[win32_derive::dllexport(cdecl)]
pub fn strspn(ctx: &mut Context, s: u32, accept: u32) -> u32 {
    let set = cstr(ctx, accept);
    cstr(ctx, s).iter().take_while(|c| set.contains(c)).count() as u32
}

#[win32_derive::dllexport(cdecl)]
pub fn strcspn(ctx: &mut Context, s: u32, reject: u32) -> u32 {
    let set = cstr(ctx, reject);
    cstr(ctx, s).iter().take_while(|c| !set.contains(c)).count() as u32
}

// provenance: wine-port dlls/msvcrt/string.c strtok (lines 287-306) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
// Wine: dlls/msvcrt/string.c strtok
/// strtok keeps its position per thread, as msvcrt does.
#[win32_derive::dllexport(cdecl)]
pub fn strtok(ctx: &mut Context, s: u32, delim: u32) -> u32 {
    let id = ctx.thread_id;
    let mut p = if s != 0 {
        s
    } else {
        match state().strtok.get(&id) {
            Some(&p) if p != 0 => p,
            _ => return 0,
        }
    };
    let set = cstr(ctx, delim).to_vec();
    let is_delim = |ctx: &Context, p: u32| {
        let c = ctx.memory.read::<u8>(p);
        c != 0 && set.contains(&c)
    };
    while is_delim(ctx, p) {
        p += 1;
    }
    if ctx.memory.read::<u8>(p) == 0 {
        state().strtok.insert(id, p);
        return 0;
    }
    let token = p;
    p += 1;
    while ctx.memory.read::<u8>(p) != 0 && !is_delim(ctx, p) {
        p += 1;
    }
    if ctx.memory.read::<u8>(p) != 0 {
        ctx.memory.write::<u8>(p, 0);
        p += 1;
    }
    state().strtok.insert(id, p);
    token
}

// Wine: include/msvcrt/corecrt_wstring.h declares the lengths size_t, of the caller's width.
#[win32_derive::dllexport(cdecl)]
pub fn memcpy(ctx: &mut Context, dst: u32, src: u32, #[size_t(nothing)] n: u32) -> u32 {
    copy(ctx, dst, src, n);
    dst
}

// Wine: include/msvcrt/corecrt_wstring.h declares the lengths size_t, of the caller's width.
#[win32_derive::dllexport(cdecl)]
pub fn memmove(ctx: &mut Context, dst: u32, src: u32, #[size_t(nothing)] n: u32) -> u32 {
    copy(ctx, dst, src, n);
    dst
}

// Wine: dlls/msvcrt/string.c memset
#[win32_derive::dllexport(cdecl)]
pub fn memset(ctx: &mut Context, dst: u32, c: i32, #[size_t(nothing)] n: u32) -> u32 {
    let start = runtime::fold(dst) as usize;
    if let Some(rest) = ctx.memory.bytes.get_mut(start..) {
        let fill = (n as usize).min(rest.len());
        if let Some(slot) = rest.get_mut(..fill) {
            slot.fill(c as u8);
        }
    }
    dst
}

// Wine: dlls/msvcrt/string.c memcmp
#[win32_derive::dllexport(cdecl)]
pub fn memcmp(ctx: &mut Context, a: u32, b: u32, #[size_t] n: u32) -> i32 {
    if n == 0 {
        return 0;
    }
    let sa = ctx
        .memory
        .bytes
        .get(runtime::fold(a) as usize..)
        .unwrap_or(&[]);
    let sb = ctx
        .memory
        .bytes
        .get(runtime::fold(b) as usize..)
        .unwrap_or(&[]);
    let n = n as usize;
    let avail = n.min(sa.len()).min(sb.len());
    if let (Some(xa), Some(xb)) = (sa.get(..avail), sb.get(..avail)) {
        let ord = xa.cmp(xb);
        if ord != std::cmp::Ordering::Equal {
            return sign(ord);
        }
    }
    if avail < n {
        let ba = sa.get(avail).copied().unwrap_or(0);
        let bb = sb.get(avail).copied().unwrap_or(0);
        return sign(ba.cmp(&bb));
    }
    0
}

// Wine: dlls/msvcrt/string.c memchr
#[win32_derive::dllexport(cdecl)]
pub fn memchr(ctx: &mut Context, s: u32, c: i32, #[size_t] n: u32) -> u32 {
    let rest = ctx
        .memory
        .bytes
        .get(runtime::fold(s) as usize..)
        .unwrap_or(&[]);
    let limit = (n as usize).min(rest.len());
    rest.get(..limit)
        .unwrap_or(&[])
        .iter()
        .position(|&b| b == c as u8)
        .map_or(0, |i| s.wrapping_add(i as u32))
}

/// Under a named LC_CTYPE (setlocale "English", "German"...): the locale's pctype[c] & mask, as
/// Wine's is*() return it; None in the C locale.
// provenance: wine-informed dlls/msvcrt/ctype.c _isctype_l isalnum isalpha iscntrl isdigit isgraph islower isprint ispunct isspace isupper isxdigit
// Wine: dlls/msvcrt/ctype.c _isctype_l (pctype[c] & type for -1..255, 0 beyond with mb_cur_max
// 1); the masks of isalnum (_ALPHA|_DIGIT), isalpha (_ALPHA = 0x103), iscntrl, isdigit, isgraph
// (_ALPHA|_DIGIT|_PUNCT), islower, isprint (_ALPHA|_DIGIT|_BLANK|_PUNCT), ispunct, isspace,
// isupper, isxdigit (tools/wineprobe/locale_named: isalpha(0xe4) is true under English).
fn named_class(c: i32, mask: u16) -> Option<i32> {
    super::locale::ctype_named().then(|| i32::from(super::locale::named_class(c) & mask))
}

/// Under a named LC_CTYPE: tolower/toupper through the locale's case maps; a value outside
/// 0..=255 maps its low byte, with errno EILSEQ (it isn't a lead byte: 1252 has none).
// provenance: wine-informed dlls/msvcrt/ctype.c _tolower_l _toupper_l tolower toupper
// Wine: dlls/msvcrt/ctype.c _tolower_l/_toupper_l: pclmap[c] for an _UPPER c (pcumap for _LOWER)
// below 256, otherwise EILSEQ and LCMapStringA of the byte (tools/wineprobe/locale_named:
// toupper(0xe4) is 0xc4 and tolower(0xc4) 0xe4 under English).
fn named_case(ctx: &mut Context, c: i32, upper: bool) -> Option<i32> {
    if !super::locale::ctype_named() {
        return None;
    }
    if let Ok(b) = u8::try_from(c) {
        return Some(i32::from(super::locale::named_case(b, upper)));
    }
    set_errno(ctx, 42); // EILSEQ
    Some(i32::from(super::locale::named_case(c as u8, upper)))
}

/// Character classes of the C locale: ASCII only, nothing above 127 or for EOF.
fn class(c: i32, f: fn(u8) -> bool) -> bool {
    (0..128).contains(&c) && f(c as u8)
}

// provenance: wine-informed dlls/msvcrt/ctype.c isalnum _isctype_l
// Wine: dlls/msvcrt/ctype.c isalnum _isctype_l (the C locale's classes, or a named LC_CTYPE's pctype)
#[win32_derive::dllexport(cdecl)]
pub fn isalnum(_ctx: &mut Context, c: i32) -> i32 {
    if let Some(r) = named_class(c, 0x103 | 0x4) {
        return r;
    }
    class(c, |c| c.is_ascii_alphanumeric()) as i32
}

// provenance: wine-informed dlls/msvcrt/ctype.c isalpha _isctype_l
// Wine: dlls/msvcrt/ctype.c isalpha _isctype_l (the C locale's classes, or a named LC_CTYPE's pctype)
#[win32_derive::dllexport(cdecl)]
pub fn isalpha(_ctx: &mut Context, c: i32) -> i32 {
    if let Some(r) = named_class(c, 0x103) {
        return r;
    }
    class(c, |c| c.is_ascii_alphabetic()) as i32
}

// provenance: wine-informed dlls/msvcrt/ctype.c isdigit _isctype_l
// Wine: dlls/msvcrt/ctype.c isdigit _isctype_l (the C locale's classes, or a named LC_CTYPE's pctype)
#[win32_derive::dllexport(cdecl)]
pub fn isdigit(_ctx: &mut Context, c: i32) -> i32 {
    if let Some(r) = named_class(c, 0x4) {
        return r;
    }
    class(c, |c| c.is_ascii_digit()) as i32
}

// provenance: wine-informed dlls/msvcrt/ctype.c isgraph _isctype_l
// Wine: dlls/msvcrt/ctype.c isgraph _isctype_l (the C locale's classes, or a named LC_CTYPE's pctype)
#[win32_derive::dllexport(cdecl)]
pub fn isgraph(_ctx: &mut Context, c: i32) -> i32 {
    if let Some(r) = named_class(c, 0x103 | 0x4 | 0x10) {
        return r;
    }
    class(c, |c| c.is_ascii_graphic()) as i32
}

// provenance: wine-informed dlls/msvcrt/ctype.c islower _isctype_l
// Wine: dlls/msvcrt/ctype.c islower _isctype_l (the C locale's classes, or a named LC_CTYPE's pctype)
#[win32_derive::dllexport(cdecl)]
pub fn islower(_ctx: &mut Context, c: i32) -> i32 {
    if let Some(r) = named_class(c, 0x2) {
        return r;
    }
    class(c, |c| c.is_ascii_lowercase()) as i32
}

// provenance: wine-informed dlls/msvcrt/ctype.c isupper _isctype_l
// Wine: dlls/msvcrt/ctype.c isupper _isctype_l (the C locale's classes, or a named LC_CTYPE's pctype)
#[win32_derive::dllexport(cdecl)]
pub fn isupper(_ctx: &mut Context, c: i32) -> i32 {
    if let Some(r) = named_class(c, 0x1) {
        return r;
    }
    class(c, |c| c.is_ascii_uppercase()) as i32
}

// provenance: wine-informed dlls/msvcrt/ctype.c isprint _isctype_l
// Wine: dlls/msvcrt/ctype.c isprint _isctype_l (the C locale's classes, or a named LC_CTYPE's pctype)
#[win32_derive::dllexport(cdecl)]
pub fn isprint(_ctx: &mut Context, c: i32) -> i32 {
    if let Some(r) = named_class(c, 0x103 | 0x4 | 0x40 | 0x10) {
        return r;
    }
    class(c, |c| (0x20..0x7f).contains(&c)) as i32
}

// provenance: wine-informed dlls/msvcrt/ctype.c ispunct _isctype_l
// Wine: dlls/msvcrt/ctype.c ispunct _isctype_l (the C locale's classes, or a named LC_CTYPE's pctype)
#[win32_derive::dllexport(cdecl)]
pub fn ispunct(_ctx: &mut Context, c: i32) -> i32 {
    if let Some(r) = named_class(c, 0x10) {
        return r;
    }
    class(c, |c| c.is_ascii_punctuation()) as i32
}

// provenance: wine-informed dlls/msvcrt/ctype.c iscntrl _isctype_l
// Wine: dlls/msvcrt/ctype.c iscntrl _isctype_l (the C locale's classes, or a named LC_CTYPE's pctype)
#[win32_derive::dllexport(cdecl)]
pub fn iscntrl(_ctx: &mut Context, c: i32) -> i32 {
    if let Some(r) = named_class(c, 0x20) {
        return r;
    }
    class(c, |c| c.is_ascii_control()) as i32
}

/// Space, \t \n \v \f \r.
pub(super) fn is_space(c: u8) -> bool {
    c == b' ' || (9..=13).contains(&c)
}

// provenance: wine-informed dlls/msvcrt/ctype.c isspace _isctype_l
// Wine: dlls/msvcrt/ctype.c isspace _isctype_l (the C locale's classes, or a named LC_CTYPE's pctype)
#[win32_derive::dllexport(cdecl)]
pub fn isspace(_ctx: &mut Context, c: i32) -> i32 {
    if let Some(r) = named_class(c, 0x8) {
        return r;
    }
    class(c, is_space) as i32
}

// provenance: wine-informed dlls/msvcrt/ctype.c isxdigit _isctype_l
// Wine: dlls/msvcrt/ctype.c isxdigit _isctype_l (the C locale's classes, or a named LC_CTYPE's pctype)
#[win32_derive::dllexport(cdecl)]
pub fn isxdigit(_ctx: &mut Context, c: i32) -> i32 {
    if let Some(r) = named_class(c, 0x80) {
        return r;
    }
    class(c, |c| c.is_ascii_hexdigit()) as i32
}

// provenance: wine-informed dlls/msvcrt/ctype.c tolower _tolower_l
// Wine: dlls/msvcrt/ctype.c tolower _tolower_l (the C locale's classes, or a named LC_CTYPE's pctype)
#[win32_derive::dllexport(cdecl)]
pub fn tolower(ctx: &mut Context, c: i32) -> i32 {
    if let Some(r) = named_case(ctx, c, false) {
        return r;
    }
    if (b'A' as i32..=b'Z' as i32).contains(&c) {
        c + 32
    } else {
        c
    }
}

// provenance: wine-informed dlls/msvcrt/ctype.c toupper _toupper_l
// Wine: dlls/msvcrt/ctype.c toupper _toupper_l (the C locale's classes, or a named LC_CTYPE's pctype)
#[win32_derive::dllexport(cdecl)]
pub fn toupper(ctx: &mut Context, c: i32) -> i32 {
    if let Some(r) = named_case(ctx, c, true) {
        return r;
    }
    if (b'a' as i32..=b'z' as i32).contains(&c) {
        c - 32
    } else {
        c
    }
}

use super::ms::ERRLIST;

pub(super) const SYS_NERR: u32 = ERRLIST.len() as u32 - 1;

/// The guest array of ERRLIST's messages (_sys_errlist), allocated once.
pub(super) fn errlist_block(ctx: &mut Context) -> u32 {
    let ps = super::ptr_size(ctx);
    super::block(
        ctx,
        "_sys_errlist array",
        ps.wrapping_mul(ERRLIST.len() as u32),
        |ctx, a| {
            for (i, msg) in ERRLIST.iter().enumerate() {
                let text = super::galloc(ctx, (msg.len() as u32).wrapping_add(1));
                crate::guest::write_bytes(&mut ctx.memory, text, msg.as_bytes());
                ctx.memory
                    .write::<u8>(text.wrapping_add(msg.len() as u32), 0);
                super::write_ptr(ctx, a.wrapping_add(ps.wrapping_mul(i as u32)), text);
            }
        },
    )
}

#[win32_derive::dllexport(cdecl)]
pub fn strerror(ctx: &mut Context, err: i32) -> u32 {
    let i = if (0..=SYS_NERR as i32).contains(&err) {
        err as usize
    } else {
        SYS_NERR as usize
    };
    let msg = ERRLIST[i].as_bytes();
    let buf = tls(ctx) + Tls::STRERROR;
    ctx.memory[buf..][..msg.len()].copy_from_slice(msg);
    ctx.memory.write::<u8>(buf + msg.len() as u32, 0);
    buf
}

// provenance: other-BSD-3-Clause lib/libc/stdlib/strtoll.c [strtoll] (BSD-3-Clause)
// provenance: other-BSD-3-Clause FreeBSD lib/libc/stdlib/strtoll.c strtoll_l (lines 50-153) (BSD-3-Clause)
/// strtol's parsing, in 64 bits (_strtoi64): a port of FreeBSD libc's
/// lib/libc/stdlib/strtoll.c (Copyright (c) 1992, 1993 The Regents of the University of
/// California; Copyright (c) 2011 The FreeBSD Foundation, portions by David Chisnall; under
/// the BSD-3-Clause terms reproduced in printf.rs): blanks, sign, 0x for base 16 (and base
/// 0), digits, saturating at the 64-bit limits with ERANGE. For msvcrt: no 0b prefix, no
/// EINVAL when nothing converts, and a "0x" not followed by a digit is no number at all (C
/// would take the 0). Returns the value and the bytes taken (0: no number).
fn parse_int(ctx: &mut Context, s: &[u8], base: u32) -> (i64, usize) {
    let at = |i: usize| s.get(i).copied().unwrap_or(0);
    let mut i = 0;
    while is_space(at(i)) {
        i += 1;
    }
    let neg = at(i) == b'-';
    if neg || at(i) == b'+' {
        i += 1;
    }
    let mut base = base;
    if (base == 0 || base == 16) && at(i) == b'0' && (at(i + 1) | 0x20) == b'x' {
        i += 2;
        base = 16;
    }
    if base == 0 {
        base = if at(i) == b'0' { 8 } else { 10 };
    }
    if !(2..=36).contains(&base) {
        return (0, 0);
    }
    // The largest legal magnitude divided by the base, and the last digit allowed after it.
    let limit: u64 = if neg { 1 << 63 } else { i64::MAX as u64 };
    let (cutoff, cutlim) = (limit / base as u64, limit % base as u64);
    // `any`: digits consumed; negative after an overflow.
    let (mut acc, mut any) = (0u64, 0i32);
    while let Some(c) = (at(i) as char).to_digit(36).filter(|&c| c < base) {
        let c = c as u64;
        if any < 0 || acc > cutoff || (acc == cutoff && c > cutlim) {
            any = -1;
        } else {
            any = 1;
            acc = acc * base as u64 + c;
        }
        i += 1;
    }
    let v = if any < 0 {
        set_errno(ctx, ERANGE);
        if neg { i64::MIN } else { i64::MAX }
    } else if neg {
        (acc as i64).wrapping_neg()
    } else {
        acc as i64
    };
    (v, if any != 0 { i } else { 0 })
}

/// strtol, strtoul and _strtoi64 of a NULL string: Wine's MSVCRT_CHECK_PMT answer, EINVAL (the
/// caller returns 0, *end untouched). Microsoft's msvcrt 6.00 and msvcr71 7.10 fault there
/// (tools/wineprobe/msvcrt_retro_minor stops at strtol(NULL)).
fn null_string(ctx: &mut Context, s: u32) -> bool {
    if s != 0 {
        return false;
    }
    crate::faked::faked!(
        kind: "differs",
        "msvcrt",
        "strtol/strtoul/_strtoi64(NULL): 0 with EINVAL (Wine's answer; Microsoft's runtimes fault)"
    );
    set_errno(ctx, EINVAL);
    true
}

fn store_end(ctx: &mut Context, end: u32, s: u32, used: usize) {
    if end != 0 {
        super::write_ptr(ctx, end, s + used as u32);
    }
}

// Wine: dlls/msvcrt/string.c strtol (_strtol_l -> _strtoi64_l, clamped to 32 bits with ERANGE).
// A base outside 0 and 2..36 follows Microsoft, not Wine (issue 0913): 0, errno untouched and
// *end = the string (msvcrt 6.00 and msvcr71 7.10, tools/wineprobe/msvcrt_retro_minor). A NULL
// string faults in Microsoft's runtimes; Wine's MSVCRT_CHECK_PMT answer is kept: 0, EINVAL, *end
// untouched.
#[win32_derive::dllexport(cdecl)]
pub fn strtol(ctx: &mut Context, s: u32, end: u32, base: i32) -> i32 {
    if null_string(ctx, s) {
        return 0;
    }
    let text = cstr(ctx, s).to_vec();
    let (v, used) = parse_int(ctx, &text, base as u32);
    store_end(ctx, end, s, used);
    if v > i32::MAX as i64 {
        set_errno(ctx, ERANGE);
        i32::MAX
    } else if v < i32::MIN as i64 {
        set_errno(ctx, ERANGE);
        i32::MIN
    } else {
        v as i32
    }
}

// Wine: dlls/msvcrt/string.c strtoul (_strtoi64_l: a NULL string is EINVAL and 0, *end untouched).
#[win32_derive::dllexport(cdecl)]
pub fn strtoul(ctx: &mut Context, s: u32, end: u32, base: i32) -> u32 {
    if null_string(ctx, s) {
        return 0;
    }
    let text = cstr(ctx, s).to_vec();
    let (v, used) = parse_int(ctx, &text, base as u32);
    store_end(ctx, end, s, used);
    if v > u32::MAX as i64 {
        set_errno(ctx, ERANGE);
        u32::MAX
    } else if v < -(u32::MAX as i64) {
        set_errno(ctx, ERANGE);
        1
    } else {
        v as u32
    }
}

// Wine: dlls/msvcrt/string.c _strtoi64 (_strtoi64_l: a NULL string is EINVAL and 0, *end untouched).
#[win32_derive::dllexport(cdecl)]
pub fn _strtoi64(ctx: &mut Context, s: u32, end: u32, base: i32) -> i64 {
    if null_string(ctx, s) {
        return 0;
    }
    let text = cstr(ctx, s).to_vec();
    let (v, used) = parse_int(ctx, &text, base as u32);
    store_end(ctx, end, s, used);
    v
}

/// msvcrt's atoi: no overflow check (the value wraps).
#[win32_derive::dllexport(cdecl)]
pub fn atoi(ctx: &mut Context, s: u32) -> i32 {
    let s = cstr(ctx, s);
    let mut i = s.iter().take_while(|&&c| is_space(c)).count();
    let minus = s.get(i) == Some(&b'-');
    if matches!(s.get(i), Some(b'-' | b'+')) {
        i += 1;
    }
    let mut v = 0i32;
    while let Some(c) = s.get(i).filter(|c| c.is_ascii_digit()) {
        v = v.wrapping_mul(10).wrapping_add((c - b'0') as i32);
        i += 1;
    }
    if minus { v.wrapping_neg() } else { v }
}

#[win32_derive::dllexport(cdecl)]
pub fn atol(ctx: &mut Context, s: u32) -> i32 {
    atoi(ctx, s)
}

#[win32_derive::dllexport(cdecl)]
pub fn _atoi64(ctx: &mut Context, s: u32) -> i64 {
    let text = cstr(ctx, s).to_vec();
    parse_int(ctx, &text, 10).0
}

/// msvcrt's strtod syntax (decimal only: no inf, nan or hexadecimal, unlike C99):
/// [sign] digits [. digits] [e|E|d|D [sign] digits], '.' being LC_NUMERIC's decimal point. Returns the correctly rounded value, the
/// bytes taken (0 if there is no number) and whether it over- or underflowed (ERANGE).
pub(super) fn parse_float(s: &[u8]) -> (f64, usize, bool) {
    let at = |i: usize| s.get(i).copied().unwrap_or(0);
    let mut i = 0;
    let negative = at(i) == b'-';
    if matches!(at(i), b'-' | b'+') {
        i += 1;
    }
    let int_start = i;
    while at(i).is_ascii_digit() {
        i += 1;
    }
    let int = &s[int_start..i];
    let mut frac: &[u8] = &[];
    // The locale's decimal point (',' under German), as Wine's strtod_helper reads it.
    if at(i) == super::locale::decimal_point() {
        let start = i + 1;
        let mut j = start;
        while at(j).is_ascii_digit() {
            j += 1;
        }
        frac = &s[start..j];
        if !int.is_empty() || !frac.is_empty() {
            i = j;
        }
    }
    if int.is_empty() && frac.is_empty() {
        return (0.0, 0, false);
    }
    let mut exp: i64 = 0;
    if matches!(at(i), b'e' | b'E' | b'd' | b'D') {
        let mut j = i + 1;
        let neg_exp = at(j) == b'-';
        if matches!(at(j), b'-' | b'+') {
            j += 1;
        }
        if at(j).is_ascii_digit() {
            while at(j).is_ascii_digit() {
                exp = (exp * 10 + (at(j) - b'0') as i64).min(1 << 40);
                j += 1;
            }
            if neg_exp {
                exp = -exp;
            }
            i = j;
        }
    }
    let text = format!(
        "{}{}.{}e{}",
        if negative { "-" } else { "" },
        if int.is_empty() {
            "0"
        } else {
            std::str::from_utf8(int).unwrap()
        },
        if frac.is_empty() {
            "0"
        } else {
            std::str::from_utf8(frac).unwrap()
        },
        exp.clamp(-100_000, 100_000)
    );
    let v: f64 = text.parse().unwrap();
    let nonzero = int.iter().chain(frac).any(|&c| c != b'0');
    let erange = v.is_infinite() || (v == 0.0 && nonzero);
    (v, i, erange)
}

/// strtod and atof: leading blanks, then parse_float. msvcrt clears errno first.
fn strtod_at(ctx: &mut Context, s: u32, end: u32) -> f64 {
    set_errno(ctx, 0);
    let text = cstr(ctx, s);
    let blanks = text.iter().take_while(|&&c| is_space(c)).count();
    let (v, used, erange) = parse_float(&text[blanks..]);
    store_end(ctx, end, s, if used == 0 { 0 } else { blanks + used });
    if erange {
        set_errno(ctx, ERANGE);
    }
    v
}

#[win32_derive::dllexport(cdecl)]
pub fn strtod(ctx: &mut Context, s: u32, end: u32) -> f64 {
    strtod_at(ctx, s, end)
}

#[win32_derive::dllexport(cdecl)]
pub fn atof(ctx: &mut Context, s: u32) -> f64 {
    strtod_at(ctx, s, 0)
}

fn wstr(ctx: &Context, addr: u32) -> Vec<u16> {
    if (runtime::fold(addr) as usize) >= ctx.memory.bytes.len() {
        return Vec::new();
    }
    ctx.memory.read_wstr(addr).into_vec()
}

#[win32_derive::dllexport(cdecl)]
pub fn wcslen(ctx: &mut Context, s: u32) -> u32 {
    wstr(ctx, s).len() as u32
}

// Wine: dlls/msvcrt/wcs.c wcscpy
#[win32_derive::dllexport(cdecl)]
pub fn wcscpy(ctx: &mut Context, dst: u32, src: u32) -> u32 {
    let n = (wstr(ctx, src).len() as u32).saturating_add(1);
    copy(ctx, dst, src, n.saturating_mul(2));
    dst
}

// Wine: dlls/msvcrt/wcs.c wcscat
#[win32_derive::dllexport(cdecl)]
pub fn wcscat(ctx: &mut Context, dst: u32, src: u32) -> u32 {
    let end = dst.wrapping_add((wstr(ctx, dst).len() as u32).saturating_mul(2));
    wcscpy(ctx, end, src);
    dst
}

#[win32_derive::dllexport(cdecl)]
pub fn wcscmp(ctx: &mut Context, a: u32, b: u32) -> i32 {
    sign(wstr(ctx, a).cmp(&wstr(ctx, b)))
}

/// The C locale's multibyte characters are bytes.
// Wine: include/msvcrt/corecrt_wstdlib.h declares the lengths size_t, of the caller's width.
#[win32_derive::dllexport(cdecl)]
pub fn mbstowcs(ctx: &mut Context, dst: u32, src: u32, #[size_t] n: u32) -> u32 {
    let s = cstr(ctx, src).to_vec();
    if dst == 0 {
        return s.len() as u32;
    }
    let count = (s.len() as u32).min(n);
    for i in 0..count {
        ctx.memory.write::<u16>(dst + 2 * i, s[i as usize] as u16);
    }
    if count < n {
        ctx.memory.write::<u16>(dst + 2 * count, 0);
    }
    count
}

/// Characters above U+00FF have no C-locale byte: -1 (EILSEQ).
// Wine: include/msvcrt/corecrt_wstdlib.h declares the lengths size_t, of the caller's width.
#[win32_derive::dllexport(cdecl)]
pub fn wcstombs(ctx: &mut Context, dst: u32, src: u32, #[size_t] n: u32) -> u32 {
    let s = wstr(ctx, src);
    if s.iter().any(|&c| c > 0xff) {
        set_errno(ctx, 42); // EILSEQ
        return u32::MAX;
    }
    if dst == 0 {
        return s.len() as u32;
    }
    let count = (s.len() as u32).min(n);
    for i in 0..count {
        ctx.memory.write::<u8>(dst + i, s[i as usize] as u8);
    }
    if count < n {
        ctx.memory.write::<u8>(dst + count, 0);
    }
    count
}

/// `addr + i`, wrapping as guest pointer arithmetic does.
pub(super) fn at(addr: u32, i: usize) -> u32 {
    addr.wrapping_add(i as u32)
}

/// Write `s` and a NUL at `dst`.
pub(super) fn put_cstr(ctx: &mut Context, dst: u32, s: &[u8]) {
    for (i, &c) in s.iter().chain(std::iter::once(&0)).enumerate() {
        ctx.memory.write::<u8>(at(dst, i), c);
    }
}

/// The digits of `v` in `radix` (lowercase letters above 9), most significant first.
fn digits(mut v: u32, radix: u32) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let d = v.checked_rem(radix).unwrap_or(0) as u8;
        v = v.checked_div(radix).unwrap_or(0);
        out.push(if d < 10 {
            b'0'.wrapping_add(d)
        } else {
            b'a'.wrapping_add(d).wrapping_sub(10)
        });
        if v == 0 {
            break;
        }
    }
    out.reverse();
    out
}

/// A radix outside 2..36: Wine's _itoa/_ltoa/_ultoa don't check it (0 divides by zero, 1
/// never ends, above 36 writes characters past 'z'); here the result is an empty string, as
/// _itoa_s leaves the buffer for one.
fn bad_radix(ctx: &mut Context, s: u32) -> u32 {
    crate::faked::faked!(
        kind: "differs",
        "msvcrt",
        "_itoa/_ltoa/_ultoa radix outside 2..36: an empty string (Wine and Windows don't check it)"
    );
    ctx.memory.write::<u8>(s, 0);
    s
}

/// _itoa/_ltoa: a minus sign only in base 10; other bases print the 32-bit two's complement.
// Wine: dlls/msvcrt/string.c _itoa/_ltoa (ltoa_helper).
fn ltoa(ctx: &mut Context, value: i32, s: u32, radix: i32) -> u32 {
    if !(2..=36).contains(&radix) {
        return bad_radix(ctx, s);
    }
    let neg = value < 0 && radix == 10;
    let mag = if neg {
        value.unsigned_abs()
    } else {
        value as u32
    };
    let mut text = if neg { vec![b'-'] } else { Vec::new() };
    text.extend(digits(mag, radix as u32));
    put_cstr(ctx, s, &text);
    s
}

// Wine: dlls/msvcrt/string.c _itoa
#[win32_derive::dllexport(cdecl)]
pub fn _itoa(ctx: &mut Context, value: i32, s: u32, radix: i32) -> u32 {
    ltoa(ctx, value, s, radix)
}

// Wine: dlls/msvcrt/string.c _ltoa
#[win32_derive::dllexport(cdecl)]
pub fn _ltoa(ctx: &mut Context, value: i32, s: u32, radix: i32) -> u32 {
    ltoa(ctx, value, s, radix)
}

// Wine: dlls/msvcrt/string.c _ultoa (no sign; the radix: see bad_radix).
#[win32_derive::dllexport(cdecl)]
pub fn _ultoa(ctx: &mut Context, value: u32, s: u32, radix: i32) -> u32 {
    if !(2..=36).contains(&radix) {
        return bad_radix(ctx, s);
    }
    let text = digits(value, radix as u32);
    put_cstr(ctx, s, &text);
    s
}

/// Map each byte of the string at `s` in place.
fn map_in_place(ctx: &mut Context, s: u32, f: fn(&mut u8)) -> u32 {
    let mut i = 0;
    loop {
        let mut c = ctx.memory.read::<u8>(at(s, i));
        if c == 0 {
            return s;
        }
        f(&mut c);
        ctx.memory.write::<u8>(at(s, i), c);
        i = i.wrapping_add(1);
    }
}

/// Lower-cases the string in place (the C locale: A-Z only) and returns it.
// Wine: dlls/msvcrt/string.c _strlwr (_strlwr_s_l with the C locale's tolower).
#[win32_derive::dllexport(cdecl)]
pub fn _strlwr(ctx: &mut Context, s: u32) -> u32 {
    if s == 0 {
        set_errno(ctx, super::EINVAL);
        return 0;
    }
    map_in_place(ctx, s, u8::make_ascii_lowercase)
}

/// Upper-cases the string in place (the C locale) and returns it.
// Wine: dlls/msvcrt/string.c _strupr.
#[win32_derive::dllexport(cdecl)]
pub fn _strupr(ctx: &mut Context, s: u32) -> u32 {
    if s == 0 {
        set_errno(ctx, super::EINVAL);
        return 0;
    }
    map_in_place(ctx, s, u8::make_ascii_uppercase)
}

/// Reverses the string in place.
// Wine: dlls/msvcrt/string.c _strrev.
#[win32_derive::dllexport(cdecl)]
pub fn _strrev(ctx: &mut Context, s: u32) -> u32 {
    if s == 0 {
        return 0;
    }
    let mut text = cstr(ctx, s).to_vec();
    text.reverse();
    put_cstr(ctx, s, &text);
    s
}

/// Compares `n` bytes, case-insensitively (the C locale): the difference of the first
/// differing lowercased bytes.
// Wine: dlls/msvcrt/string.c _memicmp (_memicmp_l): NULL with n != 0 is _NLSCMPERROR, EINVAL.
#[win32_derive::dllexport(cdecl)]
pub fn _memicmp(ctx: &mut Context, a: u32, b: u32, #[size_t] n: u32) -> i32 {
    if n == 0 {
        return 0;
    }
    if a == 0 || b == 0 {
        set_errno(ctx, super::EINVAL);
        return NLSCMPERROR;
    }
    for i in 0..n as usize {
        let (b1, b2) = (
            ctx.memory.read::<u8>(at(a, i)),
            ctx.memory.read::<u8>(at(b, i)),
        );
        // A byte from 0x80 reaches _tolower_l as a negative int, which isn't a lead byte in
        // the code page: EILSEQ (Wine: ctype.c _tolower_l).
        if b1 >= 0x80 || b2 >= 0x80 {
            set_errno(ctx, 42); // EILSEQ
        }
        let c1 = i32::from(lower_ansi(b1));
        let c2 = i32::from(lower_ansi(b2));
        if c1 != c2 {
            return c1.wrapping_sub(c2);
        }
    }
    0
}

/// tolower as _memicmp sees it: A-Z, and above 0x7f code page 1252's lower case.
// Wine: dlls/msvcrt/string.c _memicmp_l passes each signed char to _tolower_l, which sends the
// negative ones (bytes from 0x80) through LCMapStringA(LCMAP_LOWERCASE) in the ANSI code page
// (1252) and returns the byte unsigned: tools/wineprobe/msvcrt_batch1 has 0xe9 equal to 0xc9 and
// 0x80 - 0x01 = 127.
pub(super) fn lower_ansi(c: u8) -> u8 {
    match c {
        b'A'..=b'Z' => c.wrapping_add(32),
        0xc0..=0xde if c != 0xd7 => c.wrapping_add(32),
        0x8a | 0x8c | 0x8e => c.wrapping_add(0x10),
        0x9f => 0xff,
        _ => c,
    }
}

/// _NLSCMPERROR: what the comparison functions return for a NULL argument.
pub(super) const NLSCMPERROR: i32 = 0x7fff_ffff;

/// The C locale's character classes (msvcrt's _ctype table without its leading EOF entry):
/// _UPPER 1, _LOWER 2, _DIGIT 4, _SPACE 8, _PUNCT 0x10, _CONTROL 0x20, _BLANK 0x40, _HEX 0x80.
// Wine: dlls/msvcrt/ctype.c MSVCRT__ctype (the same classes, written out as a table).
pub(super) fn ctype(c: u8) -> u16 {
    let mut t = 0u16;
    if c.is_ascii_uppercase() {
        t |= 0x1;
    }
    if c.is_ascii_lowercase() {
        t |= 0x2;
    }
    if c.is_ascii_digit() {
        t |= 0x4;
    }
    if is_space(c) {
        t |= 0x8;
    }
    if c.is_ascii_punctuation() {
        t |= 0x10;
    }
    if c < 0x20 || c == 0x7f {
        t |= 0x20;
    }
    if c == b' ' {
        t |= 0x40;
    }
    if c.is_ascii_hexdigit() {
        t |= 0x80;
    }
    t
}

/// The 257-entry table _pctype points into (at its second entry: index -1 is EOF).
pub(super) fn pctype_table(ctx: &mut Context) -> u32 {
    let base = super::block(ctx, "_ctype", 2 * 257, |ctx, a| {
        for c in 0..=255u8 {
            ctx.memory.write::<u16>(
                a.wrapping_add(2).wrapping_add(u32::from(c).wrapping_mul(2)),
                ctype(c),
            );
        }
    });
    base.wrapping_add(2)
}

/// Whether `c` has any of the classes in `mask` (the C locale; EOF and others outside -1..255
/// have none).
// Wine: dlls/msvcrt/ctype.c _isctype_l: pctype[c] & type for -1..255; a multibyte code page's
// two-byte characters go to GetStringTypeExA, which the C locale (mb_cur_max 1) never reaches.
#[win32_derive::dllexport(cdecl)]
pub fn _isctype(_ctx: &mut Context, c: i32, mask: i32) -> i32 {
    if let Some(r) = named_class(c, mask as u16) {
        return r;
    }
    match u8::try_from(c) {
        Ok(c) => (ctype(c) as i32) & mask,
        Err(_) => 0,
    }
}

/// The C locale has no lead bytes.
// Wine: dlls/msvcrt/ctype.c isleadbyte (_isctype(c, _LEADBYTE)); _LEADBYTE (0x8000) is never
// set in the C locale's table.
#[win32_derive::dllexport(cdecl)]
pub fn isleadbyte(_ctx: &mut Context, _c: i32) -> i32 {
    0
}

/// _M1 (4) when the low byte of `c` leads a two-byte character in _setmbcp's code page (none in a
/// single-byte one, the C locale's start).
// Wine: dlls/msvcrt/mbcs.c _ismbblead (_ismbblead_l): mbctype[c + 1] & _M1, which only a
// multibyte code page (_setmbcp(932) and the like) sets. Microsoft's 6.00 and 7.10: 0x81, 0x83
// and 0xE0 lead in 932, 936, 949 and 950, 0xA1 in all but 932 (msvcrt_dir_exports probe).
#[win32_derive::dllexport(cdecl)]
pub fn _ismbblead(_ctx: &mut Context, c: u32) -> i32 {
    // _M1 (mbctype.h), the flag Wine returns (mbctype[c + 1] & _M1).
    if super::mbcp::is_lead_byte(c as u8) {
        4
    } else {
        0
    }
}

/// strcmp, as _mbscmp is in a single-byte code page.
// Wine: dlls/msvcrt/mbcs.c _mbscmp (_mbscmp_l): NULL is _NLSCMPERROR with EINVAL; without a
// multibyte code page it is strcmp.
#[win32_derive::dllexport(cdecl)]
pub fn _mbscmp(ctx: &mut Context, a: u32, b: u32) -> i32 {
    if a == 0 || b == 0 {
        set_errno(ctx, super::EINVAL);
        return NLSCMPERROR;
    }
    strcmp(ctx, a, b)
}

/// _stricmp, as _mbsicmp is in a single-byte code page.
// Wine: dlls/msvcrt/mbcs.c _mbsicmp (_mbsicmp_l): _stricmp without a multibyte code page.
#[win32_derive::dllexport(cdecl)]
pub fn _mbsicmp(ctx: &mut Context, a: u32, b: u32) -> i32 {
    if a == 0 || b == 0 {
        set_errno(ctx, super::EINVAL);
        return NLSCMPERROR;
    }
    _stricmp(ctx, a, b)
}

/// One C-locale multibyte character (a byte) to a wide character: 1, or 0 for the NUL, a NULL
/// string or an empty buffer.
// Wine: dlls/msvcrt/mbcs.c mbtowc (_mbtowc_l): n 0 or NULL str is 0; the NUL stores 0 and is 0;
// the C locale's character is the byte, zero-extended (lc_codepage 0).
#[win32_derive::dllexport(cdecl)]
pub fn mbtowc(ctx: &mut Context, dst: u32, s: u32, #[size_t] n: u32) -> i32 {
    if s == 0 || n == 0 {
        return 0;
    }
    let c = ctx.memory.read::<u8>(s);
    if dst != 0 {
        ctx.memory.write::<u16>(dst, c as u16);
    }
    (c != 0) as i32
}

/// A wide character to its C-locale multibyte character (a byte): 1, or -1 above U+00FF
/// (EILSEQ) or for a NULL buffer (ERANGE).
// Wine: dlls/msvcrt/wcs.c wctomb (_wctomb_l -> _wctomb_s_l with size MB_LEN_MAX, 0 for NULL):
// the C locale refuses wch > 0xff with EILSEQ, then a zero size with ERANGE; len stays -1.
#[win32_derive::dllexport(cdecl)]
pub fn wctomb(ctx: &mut Context, dst: u32, wc: u32) -> i32 {
    let wc = wc as u16;
    if wc > 0xff {
        // (Wine clears the MB_LEN_MAX (5) bytes of a buffer it refuses.)
        if dst != 0 {
            for i in 0..5 {
                ctx.memory.write::<u8>(at(dst, i), 0);
            }
        }
        set_errno(ctx, 42); // EILSEQ
        return -1;
    }
    if dst == 0 {
        set_errno(ctx, ERANGE);
        return -1;
    }
    ctx.memory.write::<u8>(dst, wc as u8);
    1
}

/// _strtoui64: an unsigned 64-bit number in `base` (0: by prefix); a minus sign negates it,
/// overflow is UI64_MAX with ERANGE; *end after the digits, or at the start without any.
// Wine: dlls/msvcrt/string.c _strtoui64_l (NULL string or a base of 1 or above 36: EINVAL, 0).
#[win32_derive::dllexport(cdecl)]
pub fn _strtoui64(ctx: &mut Context, s: u32, end: u32, base: i32) -> u64 {
    if s == 0 || base == 1 || !(0..=36).contains(&base) {
        set_errno(ctx, super::EINVAL);
        return 0;
    }
    let text = cstr(ctx, s).to_vec();
    let at = |i: usize| text.get(i).copied().unwrap_or(0);
    let mut i = 0usize;
    while is_space(at(i)) {
        i = i.wrapping_add(1);
    }
    let neg = at(i) == b'-';
    if neg || at(i) == b'+' {
        i = i.wrapping_add(1);
    }
    let mut base = base as u64;
    if (base == 0 || base == 16)
        && at(i) == b'0'
        && at(i.wrapping_add(1)).to_ascii_lowercase() == b'x'
    {
        base = 16;
        i = i.wrapping_add(2);
    }
    if base == 0 {
        base = if at(i) == b'0' { 8 } else { 10 };
    }
    let mut ret: u64 = 0;
    let mut got = false;
    while at(i) != 0 {
        let c = at(i).to_ascii_lowercase();
        let v = match c {
            b'0'..=b'9' => u64::from(c.wrapping_sub(b'0')),
            b'a'..=b'z' => u64::from(c.wrapping_sub(b'a')).wrapping_add(10),
            _ => break,
        };
        if v >= base {
            break;
        }
        got = true;
        i = i.wrapping_add(1);
        match ret.checked_mul(base).and_then(|r| r.checked_add(v)) {
            Some(r) => ret = r,
            None => {
                ret = u64::MAX;
                set_errno(ctx, super::ERANGE);
            }
        }
    }
    store_end(ctx, end, s, if got { i } else { 0 });
    if neg { ret.wrapping_neg() } else { ret }
}
