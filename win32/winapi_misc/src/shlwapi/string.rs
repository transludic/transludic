// SPDX-License-Identifier: Apache-2.0
//! Shell string helpers (`wnsprintfA/W`, `StrChr*`, `StrRChr*`, `StrStr*`, `StrCmp*`,
//! `StrCpy*`, `StrToInt*`, `StrDup*`, `ChrCmpI*`, `StrIsIntlEqual*`, `IntlStrEqWorker*`).
// provenance-default: wine-informed

use runtime::Context;

use crate::{Ptr, kernel32};

const STIF_SUPPORT_HEX: u32 = 1;
const LMEM_FIXED: u32 = 0;
const NORM_IGNORECASE: u32 = 1;
const CSTR_EQUAL: i32 = 2;
const ERROR_INVALID_PARAMETER: u32 = 87;
const E_POINTER: u32 = 0x8000_4003;

fn read_a_max(ctx: &Context, p: u32, max: usize) -> Option<Vec<u8>> {
    if p == 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut at = p;
    while out.len() < max {
        let b = crate::guest::bytes(&ctx.memory, at, 1)?.first().copied()?;
        if b == 0 {
            return Some(out);
        }
        out.push(b);
        let Some(next) = at.checked_add(1) else {
            return Some(out);
        };
        at = next;
    }
    Some(out)
}

fn read_a(ctx: &Context, p: u32) -> Option<Vec<u8>> {
    read_a_max(ctx, p, usize::MAX)
}

fn read_w_max(ctx: &Context, p: u32, max: usize) -> Option<Vec<u16>> {
    if p == 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut at = p;
    while out.len() < max {
        let b = crate::guest::bytes(&ctx.memory, at, 2)?;
        let u = u16::from_le_bytes([*b.first()?, *b.get(1)?]);
        if u == 0 {
            return Some(out);
        }
        out.push(u);
        let Some(next) = at.checked_add(2) else {
            return Some(out);
        };
        at = next;
    }
    Some(out)
}

fn read_w(ctx: &Context, p: u32) -> Option<Vec<u16>> {
    read_w_max(ctx, p, usize::MAX)
}

pub(super) fn unicode_to_cp1252(u: u16) -> u8 {
    if u < 0x80 || (0xa0..=0xff).contains(&u) {
        return u as u8;
    }
    for b in 0x80u8..=0x9fu8 {
        if kernel32::cp1252_to_unicode(b) == u {
            return b;
        }
    }
    b'?'
}

fn upcase_unit(u: u16) -> u16 {
    if let Some(c) = char::from_u32(u as u32) {
        let mut up = c.to_uppercase();
        if let (Some(first), None) = (up.next(), up.next())
            && (first as u32) <= 0xffff
        {
            return first as u16;
        }
    }
    u
}

fn fold_a(b: u8) -> u16 {
    upcase_unit(kernel32::cp1252_to_unicode(b))
}

fn fold_w(u: u16) -> u16 {
    upcase_unit(u)
}

fn write_w_units(ctx: &mut Context, dst: u32, units: &[u16]) -> bool {
    let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
    crate::guest::write_user(&mut ctx.memory, dst, &bytes)
}

/// Number of ANSI bytes before NUL, scanning at most `max` bytes (stopping at guest memory end).
fn strnlen_a(ctx: &Context, p: u32, max: usize) -> usize {
    let mut n = 0usize;
    while n < max {
        let Some(at) = p.checked_add(n as u32) else {
            break;
        };
        let Some(b) = crate::guest::bytes(&ctx.memory, at, 1) else {
            break;
        };
        if b.first().copied().unwrap_or(0) == 0 {
            break;
        }
        n = n.saturating_add(1);
    }
    n
}

/// Number of UTF-16 code units before NUL, scanning at most `max` units (stopping at memory end).
fn wcsnlen_w(ctx: &Context, p: u32, max: usize) -> usize {
    let mut n = 0usize;
    while n < max {
        let Some(off) = (n as u32).checked_mul(2) else {
            break;
        };
        let Some(at) = p.checked_add(off) else {
            break;
        };
        let Some(b) = crate::guest::bytes(&ctx.memory, at, 2) else {
            break;
        };
        let u = u16::from_le_bytes([
            b.first().copied().unwrap_or(0),
            b.get(1).copied().unwrap_or(0),
        ]);
        if u == 0 {
            break;
        }
        n = n.saturating_add(1);
    }
    n
}

/// Read up to `max` ANSI bytes stopping at NUL or guest memory end (never fails mid-buffer).
fn read_a_up_to(ctx: &Context, p: u32, max: usize) -> Option<Vec<u8>> {
    if p == 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut at = p;
    while out.len() < max {
        let Some(b) = crate::guest::bytes(&ctx.memory, at, 1) else {
            break;
        };
        let c = b.first().copied().unwrap_or(0);
        if c == 0 {
            break;
        }
        out.push(c);
        let Some(next) = at.checked_add(1) else {
            break;
        };
        at = next;
    }
    Some(out)
}

/// Read up to `max` UTF-16 units stopping at NUL or guest memory end (never fails mid-buffer).
fn read_w_up_to(ctx: &Context, p: u32, max: usize) -> Option<Vec<u16>> {
    if p == 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut at = p;
    while out.len() < max {
        let Some(b) = crate::guest::bytes(&ctx.memory, at, 2) else {
            break;
        };
        let u = u16::from_le_bytes([
            b.first().copied().unwrap_or(0),
            b.get(1).copied().unwrap_or(0),
        ]);
        if u == 0 {
            break;
        }
        out.push(u);
        let Some(next) = at.checked_add(2) else {
            break;
        };
        at = next;
    }
    Some(out)
}

/// Read `count` raw UTF-16 units (including embedded NULs), stopping at guest memory end.
fn read_w_raw(ctx: &Context, p: u32, count: usize) -> Option<Vec<u16>> {
    if p == 0 {
        return None;
    }
    let mut out = Vec::with_capacity(count.min(1024));
    let mut at = p;
    while out.len() < count {
        let Some(b) = crate::guest::bytes(&ctx.memory, at, 2) else {
            break;
        };
        let u = u16::from_le_bytes([
            b.first().copied().unwrap_or(0),
            b.get(1).copied().unwrap_or(0),
        ]);
        out.push(u);
        let Some(next) = at.checked_add(2) else {
            break;
        };
        at = next;
    }
    Some(out)
}

fn bounded_cch_a(ctx: &Context, p: u32, n: usize) -> i32 {
    let avail = ctx
        .memory
        .bytes
        .len()
        .saturating_sub(runtime::fold(p) as usize);
    n.min(avail).min(i32::MAX as usize) as i32
}

fn bounded_cch_w(ctx: &Context, p: u32, n: usize) -> i32 {
    let avail = ctx
        .memory
        .bytes
        .len()
        .saturating_sub(runtime::fold(p) as usize)
        >> 1;
    n.min(avail).min(i32::MAX as usize) as i32
}

// ---- ChrCmpI ----

/// ChrCmpIA: case-insensitive ANSI character comparison (0 if equal, <0 or >0 otherwise).
// Wine: dlls/kernelbase/string.c ChrCmpIA
#[win32_derive::dllexport]
pub fn ChrCmpIA(_ctx: &mut Context, w1: u32, w2: u32) -> i32 {
    let a = fold_a((w1 & 0xff) as u8);
    let b = fold_a((w2 & 0xff) as u8);
    match a.cmp(&b) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

/// ChrCmpIW: case-insensitive UTF-16 character comparison (0 if equal, <0 or >0 otherwise).
// Wine: dlls/kernelbase/string.c ChrCmpIW
#[win32_derive::dllexport]
pub fn ChrCmpIW(_ctx: &mut Context, w1: u32, w2: u32) -> i32 {
    let a = fold_w((w1 & 0xffff) as u16);
    let b = fold_w((w2 & 0xffff) as u16);
    match a.cmp(&b) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

// ---- StrChr / StrRChr ----

/// StrChrA: first occurrence of `wMatch` in `lpStart`, or NULL.
// Wine: dlls/kernelbase/string.c StrChrA
#[win32_derive::dllexport]
pub fn StrChrA(ctx: &mut Context, lpStart: u32, wMatch: u32) -> u32 {
    let Some(s) = read_a(ctx, lpStart) else {
        return 0;
    };
    let needle = (wMatch & 0xff) as u8;
    s.iter()
        .position(|&b| b == needle)
        .map_or(0, |i| lpStart.wrapping_add(i as u32))
}

/// StrChrIA: case-insensitive first occurrence of `wMatch` in `lpStart`, or NULL.
// Wine: dlls/kernelbase/string.c StrChrIA
#[win32_derive::dllexport]
pub fn StrChrIA(ctx: &mut Context, lpStart: u32, wMatch: u32) -> u32 {
    let Some(s) = read_a(ctx, lpStart) else {
        return 0;
    };
    let needle = fold_a((wMatch & 0xff) as u8);
    s.iter()
        .position(|&b| fold_a(b) == needle)
        .map_or(0, |i| lpStart.wrapping_add(i as u32))
}

/// StrChrW: first occurrence of UTF-16 `wMatch` in `lpStart` (including terminating NUL), or NULL.
// Wine: dlls/kernelbase/string.c StrChrW (calls wcschr, so wMatch == 0 returns end of string)
#[win32_derive::dllexport]
pub fn StrChrW(ctx: &mut Context, lpStart: u32, wMatch: u32) -> u32 {
    let Some(s) = read_w(ctx, lpStart) else {
        return 0;
    };
    let needle = (wMatch & 0xffff) as u16;
    if needle == 0 {
        return lpStart.wrapping_add((s.len() as u32).wrapping_mul(2));
    }
    s.iter()
        .position(|&u| u == needle)
        .map_or(0, |i| lpStart.wrapping_add((i as u32).wrapping_mul(2)))
}

/// StrChrNW: first occurrence of `wMatch` in at most `cchMax` WCHARs of `lpStart`, or NULL.
// Wine: dlls/kernelbase/string.c StrChrNW
#[win32_derive::dllexport]
pub fn StrChrNW(ctx: &mut Context, lpStart: u32, wMatch: u32, cchMax: u32) -> u32 {
    if lpStart == 0 {
        return 0;
    }
    let needle = (wMatch & 0xffff) as u16;
    let mut i = 0u32;
    while i < cchMax {
        let addr = lpStart.wrapping_add(i.wrapping_mul(2));
        let Some(b) = crate::guest::bytes(&ctx.memory, addr, 2) else {
            return 0;
        };
        let u = u16::from_le_bytes([
            b.first().copied().unwrap_or(0),
            b.get(1).copied().unwrap_or(0),
        ]);
        if u == 0 {
            return 0;
        }
        if u == needle {
            return addr;
        }
        i = i.wrapping_add(1);
    }
    0
}

/// StrChrIW: case-insensitive first occurrence of UTF-16 `wMatch` in `lpStart`, or NULL.
// Wine: dlls/kernelbase/string.c StrChrIW
#[win32_derive::dllexport]
pub fn StrChrIW(ctx: &mut Context, lpStart: u32, wMatch: u32) -> u32 {
    let Some(s) = read_w(ctx, lpStart) else {
        return 0;
    };
    let needle = fold_w((wMatch & 0xffff) as u16);
    s.iter()
        .position(|&u| fold_w(u) == needle)
        .map_or(0, |i| lpStart.wrapping_add((i as u32).wrapping_mul(2)))
}

fn rchr_a(ctx: &Context, start: u32, end: u32, needle: u8, icase: bool) -> u32 {
    // Wine: dlls/kernelbase/string.c StrRChrA/StrRChrIA: `while (*str && str <= end)` includes
    // the character at `end` itself when `end != NULL`.
    let s = if end != 0 {
        if end < start {
            return 0;
        }
        let max = (end.wrapping_sub(start) as usize).saturating_add(1);
        let Some(s) = read_a_up_to(ctx, start, max) else {
            return 0;
        };
        s
    } else {
        let Some(s) = read_a(ctx, start) else {
            return 0;
        };
        s
    };
    let target = if icase {
        fold_a(needle)
    } else {
        u16::from(needle)
    };
    s.iter()
        .rposition(|&b| {
            let v = if icase { fold_a(b) } else { u16::from(b) };
            v == target
        })
        .map_or(0, |i| start.wrapping_add(i as u32))
}

fn rchr_w(ctx: &Context, start: u32, end: u32, needle: u16, icase: bool) -> u32 {
    // Wine: dlls/kernelbase/string.c StrRChrW/StrRChrIW: `while (str < end)` scans the whole
    // range up to `end` without stopping at embedded NULs.
    let s = if end != 0 {
        if end <= start {
            return 0;
        }
        let count = (end.wrapping_sub(start) >> 1) as usize;
        let Some(s) = read_w_raw(ctx, start, count) else {
            return 0;
        };
        s
    } else {
        let Some(s) = read_w(ctx, start) else {
            return 0;
        };
        s
    };
    let target = if icase { fold_w(needle) } else { needle };
    s.iter()
        .rposition(|&u| {
            let v = if icase { fold_w(u) } else { u };
            v == target
        })
        .map_or(0, |i| start.wrapping_add((i as u32).wrapping_mul(2)))
}

// Wine: dlls/kernelbase/string.c StrRChrA
#[win32_derive::dllexport]
pub fn StrRChrA(ctx: &mut Context, lpStart: u32, lpEnd: u32, wMatch: u32) -> u32 {
    rchr_a(ctx, lpStart, lpEnd, (wMatch & 0xff) as u8, false)
}

// Wine: dlls/kernelbase/string.c StrRChrIA
#[win32_derive::dllexport]
pub fn StrRChrIA(ctx: &mut Context, lpStart: u32, lpEnd: u32, wMatch: u32) -> u32 {
    rchr_a(ctx, lpStart, lpEnd, (wMatch & 0xff) as u8, true)
}

// Wine: dlls/kernelbase/string.c StrRChrW
#[win32_derive::dllexport]
pub fn StrRChrW(ctx: &mut Context, lpStart: u32, lpEnd: u32, wMatch: u32) -> u32 {
    rchr_w(ctx, lpStart, lpEnd, (wMatch & 0xffff) as u16, false)
}

// Wine: dlls/kernelbase/string.c StrRChrIW
#[win32_derive::dllexport]
pub fn StrRChrIW(ctx: &mut Context, lpStart: u32, lpEnd: u32, wMatch: u32) -> u32 {
    rchr_w(ctx, lpStart, lpEnd, (wMatch & 0xffff) as u16, true)
}

// ---- StrStr / StrRStr ----

fn str_str_a(ctx: &Context, hay: u32, needle: u32, icase: bool) -> u32 {
    let (Some(h), Some(n)) = (read_a(ctx, hay), read_a(ctx, needle)) else {
        return 0;
    };
    if n.is_empty() || n.len() > h.len() {
        return 0;
    }
    let last = h.len().saturating_sub(n.len());
    for i in 0..=last {
        let eq = h.get(i..i.saturating_add(n.len())).is_some_and(|w| {
            w.iter().zip(n.iter()).all(|(&a, &b)| {
                if icase {
                    fold_a(a) == fold_a(b)
                } else {
                    a == b
                }
            })
        });
        if eq {
            return hay.wrapping_add(i as u32);
        }
    }
    0
}

fn str_str_w(ctx: &Context, hay: u32, needle: u32, max_chars: Option<usize>, icase: bool) -> u32 {
    let Some(n) = read_w(ctx, needle) else {
        return 0;
    };
    if n.is_empty() || hay == 0 {
        return 0;
    }
    // Wine: dlls/kernelbase/string.c StrStrNW/StrStrNIW: cchMax limits only where a match may
    // start; a match starting within cchMax may extend up to needle.len() - 1 past cchMax.
    let (h, max_starts) = match max_chars {
        Some(0) => return 0,
        Some(m) => {
            let read_cap = m.saturating_add(n.len().saturating_sub(1));
            let Some(h) = read_w_up_to(ctx, hay, read_cap) else {
                return 0;
            };
            (h, m)
        }
        None => {
            let Some(h) = read_w(ctx, hay) else {
                return 0;
            };
            let len = h.len();
            (h, len)
        }
    };
    if n.len() > h.len() {
        return 0;
    }
    let last = h
        .len()
        .saturating_sub(n.len())
        .min(max_starts.saturating_sub(1));
    for i in 0..=last {
        let eq = h.get(i..i.saturating_add(n.len())).is_some_and(|w| {
            w.iter().zip(n.iter()).all(|(&a, &b)| {
                if icase {
                    fold_w(a) == fold_w(b)
                } else {
                    a == b
                }
            })
        });
        if eq {
            return hay.wrapping_add((i as u32).wrapping_mul(2));
        }
    }
    0
}

// Wine: dlls/kernelbase/string.c StrStrA
#[win32_derive::dllexport]
pub fn StrStrA(ctx: &mut Context, lpFirst: u32, lpSrch: u32) -> u32 {
    str_str_a(ctx, lpFirst, lpSrch, false)
}

// Wine: dlls/kernelbase/string.c StrStrIA
#[win32_derive::dllexport]
pub fn StrStrIA(ctx: &mut Context, lpFirst: u32, lpSrch: u32) -> u32 {
    str_str_a(ctx, lpFirst, lpSrch, true)
}

// Wine: dlls/kernelbase/string.c StrStrW
#[win32_derive::dllexport]
pub fn StrStrW(ctx: &mut Context, lpFirst: u32, lpSrch: u32) -> u32 {
    str_str_w(ctx, lpFirst, lpSrch, None, false)
}

// Wine: dlls/kernelbase/string.c StrStrNW
#[win32_derive::dllexport]
pub fn StrStrNW(ctx: &mut Context, lpFirst: u32, lpSrch: u32, cchMax: u32) -> u32 {
    str_str_w(ctx, lpFirst, lpSrch, Some(cchMax as usize), false)
}

// Wine: dlls/kernelbase/string.c StrStrNIW
#[win32_derive::dllexport]
pub fn StrStrNIW(ctx: &mut Context, lpFirst: u32, lpSrch: u32, cchMax: u32) -> u32 {
    str_str_w(ctx, lpFirst, lpSrch, Some(cchMax as usize), true)
}

// Wine: dlls/kernelbase/string.c StrRStrIA
#[win32_derive::dllexport]
pub fn StrRStrIA(ctx: &mut Context, lpSource: u32, lpLast: u32, lpSrch: u32) -> u32 {
    let Some(n) = read_a(ctx, lpSrch) else {
        return 0;
    };
    if n.is_empty() || lpSource == 0 {
        return 0;
    }
    // Wine: `end += min(len - 1, lstrlenA(end))`: a match starting before lpLast may extend
    // up to needle.len() - 1 bytes past lpLast (up to NUL or guest memory end).
    let h = if lpLast != 0 {
        if lpLast <= lpSource {
            return 0;
        }
        let max_len =
            (lpLast.wrapping_sub(lpSource) as usize).saturating_add(n.len().saturating_sub(1));
        let Some(h) = read_a_up_to(ctx, lpSource, max_len) else {
            return 0;
        };
        h
    } else {
        let Some(h) = read_a(ctx, lpSource) else {
            return 0;
        };
        h
    };
    if n.len() > h.len() {
        return 0;
    }
    for i in (0..=h.len().saturating_sub(n.len())).rev() {
        let eq = h.get(i..i.saturating_add(n.len())).is_some_and(|w| {
            w.iter()
                .zip(n.iter())
                .all(|(&a, &b)| fold_a(a) == fold_a(b))
        });
        if eq {
            return lpSource.wrapping_add(i as u32);
        }
    }
    0
}

// Wine: dlls/kernelbase/string.c StrRStrIW
#[win32_derive::dllexport]
pub fn StrRStrIW(ctx: &mut Context, lpSource: u32, lpLast: u32, lpSrch: u32) -> u32 {
    let Some(n) = read_w(ctx, lpSrch) else {
        return 0;
    };
    if n.is_empty() || lpSource == 0 {
        return 0;
    }
    // Wine: `end += min(len - 1, lstrlenW(end))`: allow match starting before lpLast to extend
    // past lpLast up to NUL or guest memory end.
    let h = if lpLast != 0 {
        if lpLast <= lpSource {
            return 0;
        }
        let max_len = ((lpLast.wrapping_sub(lpSource) >> 1) as usize)
            .saturating_add(n.len().saturating_sub(1));
        let Some(h) = read_w_up_to(ctx, lpSource, max_len) else {
            return 0;
        };
        h
    } else {
        let Some(h) = read_w(ctx, lpSource) else {
            return 0;
        };
        h
    };
    if n.len() > h.len() {
        return 0;
    }
    for i in (0..=h.len().saturating_sub(n.len())).rev() {
        let eq = h.get(i..i.saturating_add(n.len())).is_some_and(|w| {
            w.iter()
                .zip(n.iter())
                .all(|(&a, &b)| fold_w(a) == fold_w(b))
        });
        if eq {
            return lpSource.wrapping_add((i as u32).wrapping_mul(2));
        }
    }
    0
}

// ---- StrCmp / StrIsIntlEqual / IntlStrEqWorker ----

fn cmp_a_slice(a: &[u8], b: &[u8], max: Option<usize>, icase: bool) -> i32 {
    let limit = max.unwrap_or(usize::MAX);
    let mut i = 0usize;
    while i < limit {
        let ca = a.get(i).copied().unwrap_or(0);
        let cb = b.get(i).copied().unwrap_or(0);
        let va = if icase { fold_a(ca) } else { u16::from(ca) };
        let vb = if icase { fold_a(cb) } else { u16::from(cb) };
        if va != vb {
            return if va < vb { -1 } else { 1 };
        }
        if ca == 0 {
            return 0;
        }
        i = i.saturating_add(1);
    }
    0
}

fn cmp_w_slice(a: &[u16], b: &[u16], max: Option<usize>, icase: bool) -> i32 {
    let limit = max.unwrap_or(usize::MAX);
    let mut i = 0usize;
    while i < limit {
        let ca = a.get(i).copied().unwrap_or(0);
        let cb = b.get(i).copied().unwrap_or(0);
        let va = if icase { fold_w(ca) } else { ca };
        let vb = if icase { fold_w(cb) } else { cb };
        if va != vb {
            return if va < vb { -1 } else { 1 };
        }
        if ca == 0 {
            return 0;
        }
        i = i.saturating_add(1);
    }
    0
}

// Wine: dlls/kernelbase/string.c StrCmpW
#[win32_derive::dllexport]
pub fn StrCmpW(ctx: &mut Context, psz1: u32, psz2: u32) -> i32 {
    let lcid = kernel32::GetThreadLocale(ctx);
    kernel32::CompareStringW(ctx, lcid, 0, Ptr::new(psz1), -1, Ptr::new(psz2), -1)
        .wrapping_sub(CSTR_EQUAL)
}

// Wine: dlls/kernelbase/string.c StrCmpIW
#[win32_derive::dllexport]
pub fn StrCmpIW(ctx: &mut Context, psz1: u32, psz2: u32) -> i32 {
    let lcid = kernel32::GetThreadLocale(ctx);
    kernel32::CompareStringW(
        ctx,
        lcid,
        NORM_IGNORECASE,
        Ptr::new(psz1),
        -1,
        Ptr::new(psz2),
        -1,
    )
    .wrapping_sub(CSTR_EQUAL)
}

// Wine: dlls/kernelbase/string.c StrCmpNA
#[win32_derive::dllexport]
pub fn StrCmpNA(ctx: &mut Context, psz1: u32, psz2: u32, nChar: i32) -> i32 {
    if psz1 == 0 || psz2 == 0 || nChar == 0 {
        return 0;
    }
    let max1 = if nChar < 0 {
        usize::MAX
    } else {
        (nChar as usize).saturating_sub(1)
    };
    let len1 = strnlen_a(ctx, psz1, max1).saturating_add(1);
    let len2 = strnlen_a(ctx, psz2, len1.saturating_sub(1)).saturating_add(1);
    let cch1 = bounded_cch_a(ctx, psz1, len2);
    let cch2 = bounded_cch_a(ctx, psz2, len2);
    let lcid = kernel32::GetThreadLocale(ctx);
    kernel32::CompareStringA(ctx, lcid, 0, Ptr::new(psz1), cch1, Ptr::new(psz2), cch2)
        .wrapping_sub(CSTR_EQUAL)
}

// Wine: dlls/kernelbase/string.c StrCmpNIA
#[win32_derive::dllexport]
pub fn StrCmpNIA(ctx: &mut Context, psz1: u32, psz2: u32, nChar: i32) -> i32 {
    if psz1 == 0 || psz2 == 0 {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return -2;
    }
    if nChar == 0 {
        return 0;
    }
    let max = if nChar < 0 {
        usize::MAX
    } else {
        (nChar as usize).saturating_sub(1)
    };
    let cch1 = bounded_cch_a(ctx, psz1, strnlen_a(ctx, psz1, max).saturating_add(1));
    let cch2 = bounded_cch_a(ctx, psz2, strnlen_a(ctx, psz2, max).saturating_add(1));
    let lcid = kernel32::GetThreadLocale(ctx);
    kernel32::CompareStringA(
        ctx,
        lcid,
        NORM_IGNORECASE,
        Ptr::new(psz1),
        cch1,
        Ptr::new(psz2),
        cch2,
    )
    .wrapping_sub(CSTR_EQUAL)
}

// Wine: dlls/kernelbase/string.c StrCmpNW
#[win32_derive::dllexport]
pub fn StrCmpNW(ctx: &mut Context, psz1: u32, psz2: u32, nChar: i32) -> i32 {
    if psz1 == 0 || psz2 == 0 {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return -2;
    }
    if nChar == 0 {
        return 0;
    }
    let max = if nChar < 0 {
        usize::MAX
    } else {
        (nChar as usize).saturating_sub(1)
    };
    let cch1 = bounded_cch_w(ctx, psz1, wcsnlen_w(ctx, psz1, max).saturating_add(1));
    let cch2 = bounded_cch_w(ctx, psz2, wcsnlen_w(ctx, psz2, max).saturating_add(1));
    let lcid = kernel32::GetThreadLocale(ctx);
    kernel32::CompareStringW(ctx, lcid, 0, Ptr::new(psz1), cch1, Ptr::new(psz2), cch2)
        .wrapping_sub(CSTR_EQUAL)
}

// Wine: dlls/kernelbase/string.c StrCmpNIW
#[win32_derive::dllexport]
pub fn StrCmpNIW(ctx: &mut Context, psz1: u32, psz2: u32, nChar: i32) -> i32 {
    if psz1 == 0 || psz2 == 0 {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return -2;
    }
    if nChar == 0 {
        return 0;
    }
    let max = if nChar < 0 {
        usize::MAX
    } else {
        (nChar as usize).saturating_sub(1)
    };
    let cch1 = bounded_cch_w(ctx, psz1, wcsnlen_w(ctx, psz1, max).saturating_add(1));
    let cch2 = bounded_cch_w(ctx, psz2, wcsnlen_w(ctx, psz2, max).saturating_add(1));
    let lcid = kernel32::GetThreadLocale(ctx);
    kernel32::CompareStringW(
        ctx,
        lcid,
        NORM_IGNORECASE,
        Ptr::new(psz1),
        cch1,
        Ptr::new(psz2),
        cch2,
    )
    .wrapping_sub(CSTR_EQUAL)
}

// C-locale forms: Microsoft documents raw code-unit order (ordinal comparison) for StrCmpC/IC/NC/NIC.
// Wine: dlls/kernelbase/string.c StrCmpCA
#[win32_derive::dllexport]
pub fn StrCmpCA(ctx: &mut Context, psz1: u32, psz2: u32) -> i32 {
    let a = read_a(ctx, psz1).unwrap_or_default();
    let b = read_a(ctx, psz2).unwrap_or_default();
    cmp_a_slice(&a, &b, None, false)
}

// Wine: dlls/kernelbase/string.c StrCmpCW
#[win32_derive::dllexport]
pub fn StrCmpCW(ctx: &mut Context, psz1: u32, psz2: u32) -> i32 {
    let a = read_w(ctx, psz1).unwrap_or_default();
    let b = read_w(ctx, psz2).unwrap_or_default();
    cmp_w_slice(&a, &b, None, false)
}

// Wine: dlls/kernelbase/string.c StrCmpICA
#[win32_derive::dllexport]
pub fn StrCmpICA(ctx: &mut Context, psz1: u32, psz2: u32) -> i32 {
    let a = read_a(ctx, psz1).unwrap_or_default();
    let b = read_a(ctx, psz2).unwrap_or_default();
    cmp_a_slice(&a, &b, None, true)
}

// Wine: dlls/kernelbase/string.c StrCmpICW
#[win32_derive::dllexport]
pub fn StrCmpICW(ctx: &mut Context, psz1: u32, psz2: u32) -> i32 {
    let a = read_w(ctx, psz1).unwrap_or_default();
    let b = read_w(ctx, psz2).unwrap_or_default();
    cmp_w_slice(&a, &b, None, true)
}

fn cmp_nc_a(ctx: &Context, psz1: u32, psz2: u32, n_char: i32, icase: bool) -> i32 {
    if psz1 == 0 || psz2 == 0 {
        if !icase {
            return 0;
        }
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return -2;
    }
    if n_char == 0 {
        return 0;
    }
    let max = (n_char > 0).then_some(n_char as usize);
    let a = match max {
        Some(n) => read_a_max(ctx, psz1, n).unwrap_or_default(),
        None => read_a(ctx, psz1).unwrap_or_default(),
    };
    let b = match max {
        Some(n) => read_a_max(ctx, psz2, n).unwrap_or_default(),
        None => read_a(ctx, psz2).unwrap_or_default(),
    };
    cmp_a_slice(&a, &b, max, icase)
}

fn cmp_nc_w(ctx: &Context, psz1: u32, psz2: u32, n_char: i32, icase: bool) -> i32 {
    if psz1 == 0 || psz2 == 0 {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return -2;
    }
    if n_char == 0 {
        return 0;
    }
    let max = (n_char > 0).then_some(n_char as usize);
    let a = match max {
        Some(n) => read_w_max(ctx, psz1, n).unwrap_or_default(),
        None => read_w(ctx, psz1).unwrap_or_default(),
    };
    let b = match max {
        Some(n) => read_w_max(ctx, psz2, n).unwrap_or_default(),
        None => read_w(ctx, psz2).unwrap_or_default(),
    };
    cmp_w_slice(&a, &b, max, icase)
}

// Wine: dlls/kernelbase/string.c StrCmpNCA
#[win32_derive::dllexport]
pub fn StrCmpNCA(ctx: &mut Context, psz1: u32, psz2: u32, nChar: i32) -> i32 {
    cmp_nc_a(ctx, psz1, psz2, nChar, false)
}

// Wine: dlls/kernelbase/string.c StrCmpNCW
#[win32_derive::dllexport]
pub fn StrCmpNCW(ctx: &mut Context, psz1: u32, psz2: u32, nChar: i32) -> i32 {
    cmp_nc_w(ctx, psz1, psz2, nChar, false)
}

// Wine: dlls/kernelbase/string.c StrCmpNICA
#[win32_derive::dllexport]
pub fn StrCmpNICA(ctx: &mut Context, psz1: u32, psz2: u32, nChar: i32) -> i32 {
    cmp_nc_a(ctx, psz1, psz2, nChar, true)
}

// Wine: dlls/kernelbase/string.c StrCmpNICW
#[win32_derive::dllexport]
pub fn StrCmpNICW(ctx: &mut Context, psz1: u32, psz2: u32, nChar: i32) -> i32 {
    cmp_nc_w(ctx, psz1, psz2, nChar, true)
}

/// StrCmpLogicalW: compares strings numerically on embedded digit runs, case-insensitively otherwise.
// Wine: dlls/kernelbase/string.c StrCmpLogicalW
#[win32_derive::dllexport]
pub fn StrCmpLogicalW(ctx: &mut Context, psz1: u32, psz2: u32) -> i32 {
    if psz1 == 0 || psz2 == 0 {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return -2;
    }
    let a = read_w(ctx, psz1).unwrap_or_default();
    let b = read_w(ctx, psz2).unwrap_or_default();
    let is_digit = |u: u16| (b'0' as u16..=b'9' as u16).contains(&u);
    let (mut i, mut j) = (0usize, 0usize);
    while i < a.len() && j < b.len() {
        let ca = a.get(i).copied().unwrap_or(0);
        let cb = b.get(j).copied().unwrap_or(0);
        if is_digit(ca) && is_digit(cb) {
            let (si, sj) = (i, j);
            while a.get(i).is_some_and(|&c| is_digit(c)) {
                i = i.saturating_add(1);
            }
            while b.get(j).is_some_and(|&c| is_digit(c)) {
                j = j.saturating_add(1);
            }
            let run_a = a.get(si..i).unwrap_or(&[]);
            let run_b = b.get(sj..j).unwrap_or(&[]);
            let sig_a = run_a
                .iter()
                .position(|&c| c != b'0' as u16)
                .and_then(|p| run_a.get(p..))
                .unwrap_or(&[]);
            let sig_b = run_b
                .iter()
                .position(|&c| c != b'0' as u16)
                .and_then(|p| run_b.get(p..))
                .unwrap_or(&[]);
            match sig_a.len().cmp(&sig_b.len()).then_with(|| sig_a.cmp(sig_b)) {
                std::cmp::Ordering::Less => return -1,
                std::cmp::Ordering::Greater => return 1,
                std::cmp::Ordering::Equal => {}
            }
            // Equal numeric value: more digits (leading zeros) sorts before fewer.
            let li = run_a.len();
            let lj = run_b.len();
            if li != lj {
                return if li > lj { -1 } else { 1 };
            }
        } else {
            let va = fold_w(ca);
            let vb = fold_w(cb);
            if va != vb {
                return if va < vb { -1 } else { 1 };
            }
            i = i.saturating_add(1);
            j = j.saturating_add(1);
        }
    }
    if i < a.len() {
        1
    } else if j < b.len() {
        -1
    } else {
        0
    }
}

// Wine: dlls/kernelbase/string.c StrIsIntlEqualA (shlwapi forwards IntlStrEqWorkerA)
#[win32_derive::dllexport]
pub fn IntlStrEqWorkerA(
    ctx: &mut Context,
    fCaseSens: bool,
    pszString1: u32,
    pszString2: u32,
    nChar: i32,
) -> bool {
    if pszString1 == 0 || pszString2 == 0 {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if nChar == 0 {
        return true;
    }
    let max = if nChar < 0 {
        usize::MAX
    } else {
        (nChar as usize).saturating_sub(1)
    };
    let cch1 = bounded_cch_a(
        ctx,
        pszString1,
        strnlen_a(ctx, pszString1, max).saturating_add(1),
    );
    let cch2 = bounded_cch_a(
        ctx,
        pszString2,
        strnlen_a(ctx, pszString2, max).saturating_add(1),
    );
    let flags = if fCaseSens { 0 } else { NORM_IGNORECASE };
    let lcid = kernel32::GetThreadLocale(ctx);
    kernel32::CompareStringA(
        ctx,
        lcid,
        flags,
        Ptr::new(pszString1),
        cch1,
        Ptr::new(pszString2),
        cch2,
    ) == CSTR_EQUAL
}

// Wine: dlls/kernelbase/string.c StrIsIntlEqualW (shlwapi forwards IntlStrEqWorkerW)
#[win32_derive::dllexport]
pub fn IntlStrEqWorkerW(
    ctx: &mut Context,
    fCaseSens: bool,
    pszString1: u32,
    pszString2: u32,
    nChar: i32,
) -> bool {
    if pszString1 == 0 || pszString2 == 0 {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return false;
    }
    if nChar == 0 {
        return true;
    }
    let max = if nChar < 0 {
        usize::MAX
    } else {
        (nChar as usize).saturating_sub(1)
    };
    let cch1 = bounded_cch_w(
        ctx,
        pszString1,
        wcsnlen_w(ctx, pszString1, max).saturating_add(1),
    );
    let cch2 = bounded_cch_w(
        ctx,
        pszString2,
        wcsnlen_w(ctx, pszString2, max).saturating_add(1),
    );
    let flags = if fCaseSens { 0 } else { NORM_IGNORECASE };
    let lcid = kernel32::GetThreadLocale(ctx);
    kernel32::CompareStringW(
        ctx,
        lcid,
        flags,
        Ptr::new(pszString1),
        cch1,
        Ptr::new(pszString2),
        cch2,
    ) == CSTR_EQUAL
}

// Wine: dlls/kernelbase/string.c StrIsIntlEqualA
#[win32_derive::dllexport]
pub fn StrIsIntlEqualA(
    ctx: &mut Context,
    fCaseSens: bool,
    pszString1: u32,
    pszString2: u32,
    nChar: i32,
) -> bool {
    IntlStrEqWorkerA(ctx, fCaseSens, pszString1, pszString2, nChar)
}

// Wine: dlls/kernelbase/string.c StrIsIntlEqualW
#[win32_derive::dllexport]
pub fn StrIsIntlEqualW(
    ctx: &mut Context,
    fCaseSens: bool,
    pszString1: u32,
    pszString2: u32,
    nChar: i32,
) -> bool {
    IntlStrEqWorkerW(ctx, fCaseSens, pszString1, pszString2, nChar)
}

// ---- StrCpy / StrCatBuff / StrDup ----

// Wine: dlls/shlwapi/string.c StrCpyW
#[win32_derive::dllexport]
pub fn StrCpyW(ctx: &mut Context, psz1: u32, psz2: u32) -> u32 {
    if psz1 == 0 || psz2 == 0 {
        return psz1;
    }
    let mut s = read_w(ctx, psz2).unwrap_or_default();
    s.push(0);
    if !write_w_units(ctx, psz1, &s) {
        crate::guest::bad_pointer("StrCpyW", psz1);
        return 0;
    }
    psz1
}

// Wine: dlls/kernelbase/string.c StrCpyNW
#[win32_derive::dllexport]
pub fn StrCpyNW(ctx: &mut Context, pszDst: u32, pszSrc: u32, cchMax: i32) -> u32 {
    if pszDst == 0 || cchMax <= 0 {
        return pszDst;
    }
    let cap = (cchMax as usize).saturating_sub(1);
    let mut s = if pszSrc != 0 && cap > 0 {
        read_w_max(ctx, pszSrc, cap).unwrap_or_default()
    } else {
        Vec::new()
    };
    s.push(0);
    if !write_w_units(ctx, pszDst, &s) {
        crate::guest::bad_pointer("StrCpyNW", pszDst);
        return 0;
    }
    pszDst
}

// Wine: dlls/kernelbase/string.c StrCatBuffA
#[win32_derive::dllexport]
pub fn StrCatBuffA(ctx: &mut Context, pszDest: u32, pszSrc: u32, cchDestBuffSize: i32) -> u32 {
    if pszDest == 0 || pszSrc == 0 || cchDestBuffSize <= 0 {
        return pszDest;
    }
    let cap = (cchDestBuffSize as usize).saturating_sub(1);
    let mut dst = read_a_max(ctx, pszDest, cap).unwrap_or_default();
    if dst.len() < cap {
        let take = cap.saturating_sub(dst.len());
        let src = read_a_max(ctx, pszSrc, take).unwrap_or_default();
        dst.extend_from_slice(&src);
        dst.push(0);
        if !crate::guest::write_user(&mut ctx.memory, pszDest, &dst) {
            crate::guest::bad_pointer("StrCatBuffA", pszDest);
            return 0;
        }
    }
    pszDest
}

// Wine: dlls/kernelbase/string.c StrCatBuffW
#[win32_derive::dllexport]
pub fn StrCatBuffW(ctx: &mut Context, pszDest: u32, pszSrc: u32, cchDestBuffSize: i32) -> u32 {
    if pszDest == 0 || pszSrc == 0 || cchDestBuffSize <= 0 {
        return pszDest;
    }
    let cap = (cchDestBuffSize as usize).saturating_sub(1);
    let mut dst = read_w_max(ctx, pszDest, cap).unwrap_or_default();
    if dst.len() < cap {
        let take = cap.saturating_sub(dst.len());
        let src = read_w_max(ctx, pszSrc, take).unwrap_or_default();
        dst.extend_from_slice(&src);
        dst.push(0);
        if !write_w_units(ctx, pszDest, &dst) {
            crate::guest::bad_pointer("StrCatBuffW", pszDest);
            return 0;
        }
    }
    pszDest
}

/// StrDupA: duplicates an ANSI string using LocalAlloc (NULL yields an allocated empty string).
// Wine: dlls/kernelbase/string.c StrDupA
#[win32_derive::dllexport]
pub fn StrDupA(ctx: &mut Context, pszSrch: u32) -> u32 {
    let mut s = if pszSrch == 0 {
        Vec::new()
    } else {
        let Some(s) = read_a(ctx, pszSrch) else {
            crate::guest::bad_pointer("StrDupA", pszSrch);
            return 0;
        };
        s
    };
    s.push(0);
    let p = kernel32::LocalAlloc(ctx, LMEM_FIXED, s.len() as u32);
    if p != 0 && !crate::guest::write_user(&mut ctx.memory, p, &s) {
        crate::guest::bad_pointer("StrDupA", p);
        kernel32::LocalFree(ctx, p);
        return 0;
    }
    p
}

/// StrDupW: duplicates a UTF-16 string using LocalAlloc (NULL yields an allocated empty string).
// Wine: dlls/kernelbase/string.c StrDupW
#[win32_derive::dllexport]
pub fn StrDupW(ctx: &mut Context, pszSrch: u32) -> u32 {
    let mut s = if pszSrch == 0 {
        Vec::new()
    } else {
        let Some(s) = read_w(ctx, pszSrch) else {
            crate::guest::bad_pointer("StrDupW", pszSrch);
            return 0;
        };
        s
    };
    s.push(0);
    let byte_len = (s.len() as u32).saturating_mul(2);
    let p = kernel32::LocalAlloc(ctx, LMEM_FIXED, byte_len);
    if p != 0 && !write_w_units(ctx, p, &s) {
        crate::guest::bad_pointer("StrDupW", p);
        kernel32::LocalFree(ctx, p);
        return 0;
    }
    p
}

// Wine: dlls/shcore/main.c SHStrDupA
#[win32_derive::dllexport]
pub fn SHStrDupA(ctx: &mut Context, pszSource: u32, ppwsz: u32) -> u32 {
    if ppwsz == 0 {
        return 0x8007_0057;
    }
    if !crate::guest::write_user(&mut ctx.memory, ppwsz, &0u32.to_le_bytes()) {
        crate::guest::bad_pointer("SHStrDupA", ppwsz);
        return E_POINTER;
    }
    let Some(s) = read_a(ctx, pszSource) else {
        return 0x8007_0057;
    };
    let units: Vec<u16> = s
        .iter()
        .map(|&b| kernel32::cp1252_to_unicode(b))
        .chain(std::iter::once(0))
        .collect();
    let p = crate::ole32::CoTaskMemAlloc(ctx, (units.len() as u32).saturating_mul(2));
    if p == 0 {
        return 0x8007_000e;
    }
    if !write_w_units(ctx, p, &units)
        || !crate::guest::write_user(&mut ctx.memory, ppwsz, &p.to_le_bytes())
    {
        crate::guest::bad_pointer("SHStrDupA", ppwsz);
        crate::ole32::CoTaskMemFree(ctx, p);
        return E_POINTER;
    }
    0
}

// Wine: dlls/shcore/main.c SHStrDupW
#[win32_derive::dllexport]
pub fn SHStrDupW(ctx: &mut Context, pszSource: u32, ppwsz: u32) -> u32 {
    if ppwsz == 0 {
        return 0x8007_0057;
    }
    if !crate::guest::write_user(&mut ctx.memory, ppwsz, &0u32.to_le_bytes()) {
        crate::guest::bad_pointer("SHStrDupW", ppwsz);
        return E_POINTER;
    }
    let Some(mut s) = read_w(ctx, pszSource) else {
        return 0x8007_0057;
    };
    s.push(0);
    let p = crate::ole32::CoTaskMemAlloc(ctx, (s.len() as u32).saturating_mul(2));
    if p == 0 {
        return 0x8007_000e;
    }
    if !write_w_units(ctx, p, &s)
        || !crate::guest::write_user(&mut ctx.memory, ppwsz, &p.to_le_bytes())
    {
        crate::guest::bad_pointer("SHStrDupW", ppwsz);
        crate::ole32::CoTaskMemFree(ctx, p);
        return E_POINTER;
    }
    0
}

// ---- StrToInt* ----

fn parse_str_to_int(chars: &[u16]) -> i32 {
    let mut i = 0usize;
    let neg = if chars.get(i) == Some(&(b'-' as u16)) {
        i = 1;
        true
    } else {
        false
    };
    let mut acc: u32 = 0;
    while let Some(&c) = chars.get(i) {
        if !(b'0' as u16..=b'9' as u16).contains(&c) {
            break;
        }
        acc = acc
            .wrapping_mul(10)
            .wrapping_add(u32::from(c.saturating_sub(b'0' as u16)));
        i = i.saturating_add(1);
    }
    if neg {
        (acc as i32).wrapping_neg()
    } else {
        acc as i32
    }
}

fn parse_i64_ex(chars: &[u16], flags: u32) -> Option<i64> {
    let mut i = 0usize;
    while chars
        .get(i)
        .is_some_and(|&c| matches!(c, 0x20 | 0x09 | 0x0a))
    {
        i = i.saturating_add(1);
    }
    let mut neg = false;
    if chars.get(i) == Some(&(b'-' as u16)) {
        neg = true;
        i = i.saturating_add(1);
    } else if chars.get(i) == Some(&(b'+' as u16)) {
        i = i.saturating_add(1);
    }
    if flags & STIF_SUPPORT_HEX != 0
        && chars.get(i) == Some(&(b'0' as u16))
        && chars
            .get(i.saturating_add(1))
            .is_some_and(|&c| c == b'x' as u16 || c == b'X' as u16)
    {
        i = i.saturating_add(2);
        let mut acc: u64 = 0;
        let mut any = false;
        while let Some(&c) = chars.get(i) {
            let d = if (b'0' as u16..=b'9' as u16).contains(&c) {
                u64::from(c.saturating_sub(b'0' as u16))
            } else if (b'a' as u16..=b'f' as u16).contains(&c) {
                u64::from(c.saturating_sub(b'a' as u16).saturating_add(10))
            } else if (b'A' as u16..=b'F' as u16).contains(&c) {
                u64::from(c.saturating_sub(b'A' as u16).saturating_add(10))
            } else {
                break;
            };
            acc = acc.wrapping_mul(16).wrapping_add(d);
            any = true;
            i = i.saturating_add(1);
        }
        // Windows StrToIntEx accepts a leading '+'/'-' before 0x but treats hex as unsigned.
        return any.then_some(acc as i64);
    }
    let mut acc: u64 = 0;
    let mut any = false;
    while let Some(&c) = chars.get(i) {
        if !(b'0' as u16..=b'9' as u16).contains(&c) {
            break;
        }
        acc = acc
            .wrapping_mul(10)
            .wrapping_add(u64::from(c.saturating_sub(b'0' as u16)));
        any = true;
        i = i.saturating_add(1);
    }
    if !any {
        return None;
    }
    Some(if neg {
        (acc as i64).wrapping_neg()
    } else {
        acc as i64
    })
}

fn read_a_as_units(ctx: &Context, p: u32) -> Option<Vec<u16>> {
    Some(read_a(ctx, p)?.into_iter().map(u16::from).collect())
}

// Wine: dlls/kernelbase/string.c StrToIntA
#[win32_derive::dllexport]
pub fn StrToIntA(ctx: &mut Context, pszSrc: u32) -> i32 {
    read_a_as_units(ctx, pszSrc)
        .map(|u| parse_str_to_int(&u))
        .unwrap_or(0)
}

// Wine: dlls/kernelbase/string.c StrToIntW
#[win32_derive::dllexport]
pub fn StrToIntW(ctx: &mut Context, pszSrc: u32) -> i32 {
    read_w(ctx, pszSrc)
        .map(|u| parse_str_to_int(&u))
        .unwrap_or(0)
}

// Wine: dlls/kernelbase/string.c StrToIntExA
#[win32_derive::dllexport]
pub fn StrToIntExA(ctx: &mut Context, pszString: u32, dwFlags: u32, piRet: u32) -> bool {
    if piRet == 0 {
        return false;
    }
    let Some(u) = read_a_as_units(ctx, pszString) else {
        return false;
    };
    let Some(v) = parse_i64_ex(&u, dwFlags) else {
        return false;
    };
    if !crate::guest::write_user(&mut ctx.memory, piRet, &(v as i32).to_le_bytes()) {
        crate::guest::bad_pointer("StrToIntExA", piRet);
        return false;
    }
    true
}

// Wine: dlls/kernelbase/string.c StrToIntExW
#[win32_derive::dllexport]
pub fn StrToIntExW(ctx: &mut Context, pszString: u32, dwFlags: u32, piRet: u32) -> bool {
    if piRet == 0 {
        return false;
    }
    let Some(u) = read_w(ctx, pszString) else {
        return false;
    };
    let Some(v) = parse_i64_ex(&u, dwFlags) else {
        return false;
    };
    if !crate::guest::write_user(&mut ctx.memory, piRet, &(v as i32).to_le_bytes()) {
        crate::guest::bad_pointer("StrToIntExW", piRet);
        return false;
    }
    true
}

// Wine: dlls/kernelbase/string.c StrToInt64ExA
#[win32_derive::dllexport]
pub fn StrToInt64ExA(ctx: &mut Context, pszString: u32, dwFlags: u32, pllRet: u32) -> bool {
    if pllRet == 0 {
        return false;
    }
    let Some(u) = read_a_as_units(ctx, pszString) else {
        return false;
    };
    let Some(v) = parse_i64_ex(&u, dwFlags) else {
        return false;
    };
    if !crate::guest::write_user(&mut ctx.memory, pllRet, &v.to_le_bytes()) {
        crate::guest::bad_pointer("StrToInt64ExA", pllRet);
        return false;
    }
    true
}

// Wine: dlls/kernelbase/string.c StrToInt64ExW
#[win32_derive::dllexport]
pub fn StrToInt64ExW(ctx: &mut Context, pszString: u32, dwFlags: u32, pllRet: u32) -> bool {
    if pllRet == 0 {
        return false;
    }
    let Some(u) = read_w(ctx, pszString) else {
        return false;
    };
    let Some(v) = parse_i64_ex(&u, dwFlags) else {
        return false;
    };
    if !crate::guest::write_user(&mut ctx.memory, pllRet, &v.to_le_bytes()) {
        crate::guest::bad_pointer("StrToInt64ExW", pllRet);
        return false;
    }
    true
}

// ---- wnsprintfA/W and wvnsprintfA/W ----

/// Format `fmt` via `msvcrt::format` with bounded widths/precisions:
/// - Clamps both literal and dynamic (`*`) widths/precisions above `max_chars + 4096` so
///   guest-supplied `%999999999d`, `%.999999999d`, `%*d`, or `%.*d` cannot OOM the host while
///   keeping the truncated prefix and overflow result identical.
/// - Rewrites `ll` before integer conversions to `I64` so shlwapi matches `ntdll` 64-bit arg
///   consumption even when msvcrt is in 6.0 / 7.1 mode.
/// - Logs `faked!` for format extensions `msvcrt::format` does not handle (positional `$` or
///   NT counted-string `%Z`).
fn format_bounded(
    ctx: &mut Context,
    fmt: &[u16],
    args: &mut crate::msvcrt::Args,
    max_chars: usize,
    wide: bool,
) -> Result<(Vec<u16>, bool), ()> {
    let width_cap = max_chars.saturating_add(4096);
    let prec_cap = width_cap.saturating_add(1);
    let mut result = Vec::new();
    let mut truncated = false;
    let mut seg = Vec::with_capacity(fmt.len());
    let mut i = 0usize;
    let ch_at = |idx: usize| -> u8 {
        fmt.get(idx)
            .copied()
            .filter(|&u| u < 0x80)
            .map_or(0xff, |u| u as u8)
    };
    let flush = |ctx: &mut Context,
                 seg: &mut Vec<u16>,
                 args: &mut crate::msvcrt::Args,
                 result: &mut Vec<u16>,
                 truncated: &mut bool|
     -> Result<(), ()> {
        if seg.is_empty() {
            return Ok(());
        }
        let chunk = crate::msvcrt::format(ctx, seg, args, wide).map_err(|_| ())?;
        seg.clear();
        let remaining = max_chars.saturating_sub(result.len());
        if chunk.len() > remaining {
            *truncated = true;
            if let Some(head) = chunk.get(..remaining) {
                result.extend_from_slice(head);
            }
        } else {
            result.extend_from_slice(&chunk);
        }
        Ok(())
    };

    while i < fmt.len() {
        let Some(&u) = fmt.get(i) else {
            break;
        };
        if u != b'%' as u16 {
            seg.push(u);
            i = i.saturating_add(1);
            continue;
        }
        if fmt.get(i.saturating_add(1)) == Some(&(b'%' as u16)) {
            seg.push(b'%' as u16);
            seg.push(b'%' as u16);
            i = i.saturating_add(2);
            continue;
        }
        // Scan specifier starting at `i` ('%'); flush `seg` before consuming any dynamic `*` arg
        // so `args` is positioned at the exact `*` slot.
        i = i.saturating_add(1);
        let flags_start = i;
        while matches!(ch_at(i), b' ' | b'+' | b'-' | b'#' | b'0') {
            i = i.saturating_add(1);
        }
        let flags_end = i;

        let has_star_width = ch_at(i) == b'*' && ch_at(i.saturating_add(1)) != b'$';
        if has_star_width {
            flush(ctx, &mut seg, args, &mut result, &mut truncated)?;
        }
        let mut spec_buf = Vec::with_capacity(16);
        spec_buf.push(b'%' as u16);
        if let Some(flags) = fmt.get(flags_start..flags_end) {
            spec_buf.extend_from_slice(flags);
        }

        // Width: '*' (dynamic) and/or literal digits.
        if has_star_width {
            i = i.saturating_add(1);
            let raw_w = args.int(ctx);
            let mut w_val: usize = if raw_w < 0 {
                spec_buf.push(b'-' as u16);
                usize::try_from(raw_w.unsigned_abs()).unwrap_or(usize::MAX)
            } else {
                usize::try_from(raw_w).unwrap_or(0)
            };
            while ch_at(i).is_ascii_digit() {
                w_val = w_val
                    .saturating_mul(10)
                    .saturating_add(usize::from(ch_at(i).saturating_sub(b'0')));
                i = i.saturating_add(1);
            }
            let clamped = w_val.min(width_cap);
            spec_buf.extend(clamped.to_string().bytes().map(u16::from));
        } else {
            if ch_at(i) == b'*' {
                spec_buf.push(b'*' as u16);
                i = i.saturating_add(1);
            }
            let w_start = i;
            let mut w_val: usize = 0;
            while ch_at(i).is_ascii_digit() {
                w_val = w_val
                    .saturating_mul(10)
                    .saturating_add(usize::from(ch_at(i).saturating_sub(b'0')));
                i = i.saturating_add(1);
            }
            if i > w_start {
                if w_val > width_cap {
                    spec_buf.extend(width_cap.to_string().bytes().map(u16::from));
                } else if let Some(slice) = fmt.get(w_start..i) {
                    spec_buf.extend_from_slice(slice);
                }
            }
        }

        // Positional parameter check (e.g. %1$d).
        if ch_at(i) == b'$' {
            crate::faked::faked!(
                "shlwapi",
                "wvnsprintf: positional format parameters (%) are not supported"
            );
            spec_buf.push(b'$' as u16);
            i = i.saturating_add(1);
            seg.extend_from_slice(&spec_buf);
            continue;
        }

        // Precision: '.' followed by '*' (dynamic) or digits.
        if ch_at(i) == b'.' {
            i = i.saturating_add(1);
            let has_star_prec = ch_at(i) == b'*' && ch_at(i.saturating_add(1)) != b'$';
            if has_star_prec {
                if !has_star_width {
                    flush(ctx, &mut seg, args, &mut result, &mut truncated)?;
                }
                i = i.saturating_add(1);
                let raw_p = args.int(ctx);
                if raw_p >= 0 {
                    let clamped = usize::try_from(raw_p).unwrap_or(0).min(prec_cap);
                    spec_buf.push(b'.' as u16);
                    spec_buf.extend(clamped.to_string().bytes().map(u16::from));
                }
            } else {
                spec_buf.push(b'.' as u16);
                if ch_at(i) == b'*' {
                    spec_buf.push(b'*' as u16);
                    i = i.saturating_add(1);
                } else {
                    let p_start = i;
                    let mut p_val: usize = 0;
                    while ch_at(i).is_ascii_digit() {
                        p_val = p_val
                            .saturating_mul(10)
                            .saturating_add(usize::from(ch_at(i).saturating_sub(b'0')));
                        i = i.saturating_add(1);
                    }
                    if i > p_start {
                        if p_val > prec_cap {
                            spec_buf.extend(prec_cap.to_string().bytes().map(u16::from));
                        } else if let Some(slice) = fmt.get(p_start..i) {
                            spec_buf.extend_from_slice(slice);
                        }
                    }
                }
            }
        }

        // Length modifiers: rewrite `ll` before integer conversions to `I64` so shlwapi matches
        // ntdll's 64-bit `ll` consumption even when msvcrt is in msvcrt.dll 6.0 / msvcr71 mode.
        let mod_start = i;
        let mut l_count = 0usize;
        while matches!(
            ch_at(i),
            b'h' | b'l' | b'j' | b'w' | b'I' | b'z' | b't' | b'L' | b'F' | b'N'
        ) {
            if ch_at(i) == b'I'
                && ((ch_at(i.saturating_add(1)) == b'6' && ch_at(i.saturating_add(2)) == b'4')
                    || (ch_at(i.saturating_add(1)) == b'3' && ch_at(i.saturating_add(2)) == b'2'))
            {
                i = i.saturating_add(3);
                continue;
            }
            if ch_at(i) == b'l' {
                l_count = l_count.saturating_add(1);
            }
            i = i.saturating_add(1);
        }
        let conv = ch_at(i);
        if l_count >= 2 && matches!(conv, b'd' | b'i' | b'o' | b'u' | b'x' | b'X') {
            spec_buf.extend([b'I' as u16, b'6' as u16, b'4' as u16]);
        } else if let Some(slice) = fmt.get(mod_start..i) {
            spec_buf.extend_from_slice(slice);
        }
        // Conversion letter: log faked! on NT counted-string %Z (not in msvcrt::format).
        if conv == b'Z' {
            crate::faked::faked!(
                "shlwapi",
                "wvnsprintf: %Z counted-string conversion is not supported"
            );
        }
        if let Some(&c) = fmt.get(i) {
            spec_buf.push(c);
            i = i.saturating_add(1);
        }
        seg.extend_from_slice(&spec_buf);
    }
    flush(ctx, &mut seg, args, &mut result, &mut truncated)?;
    Ok((result, truncated))
}

fn wvnsprintf_impl(
    ctx: &mut Context,
    out: u32,
    limit: i32,
    fmt: u32,
    mut args: crate::msvcrt::Args,
    wide: bool,
) -> i32 {
    if out == 0 || fmt == 0 {
        return -1;
    }
    if limit == 0 {
        return -1;
    }
    if limit < 0 {
        let nul: &[u8] = if wide { &[0, 0] } else { &[0] };
        if !crate::guest::write_user(&mut ctx.memory, out, nul) {
            crate::guest::bad_pointer("wvnsprintf", out);
        }
        return -1;
    }
    let fmt_units: Vec<u16> = if wide {
        let Some(u) = read_w(ctx, fmt) else {
            crate::guest::bad_pointer("wvnsprintfW", fmt);
            return -1;
        };
        u
    } else {
        let Some(b) = read_a(ctx, fmt) else {
            crate::guest::bad_pointer("wvnsprintfA", fmt);
            return -1;
        };
        b.into_iter().map(u16::from).collect()
    };
    let max_chars = (limit as usize).saturating_sub(1);
    let Ok((mut units, truncated)) = format_bounded(ctx, &fmt_units, &mut args, max_chars, wide)
    else {
        let nul_off = (max_chars as u32).saturating_mul(if wide { 2 } else { 1 });
        let nul: &[u8] = if wide { &[0, 0] } else { &[0] };
        if !crate::guest::write_user(&mut ctx.memory, out.wrapping_add(nul_off), nul) {
            crate::guest::bad_pointer("wvnsprintf", out);
        }
        return -1;
    };
    units.truncate(max_chars);
    let written = units.len() as i32;
    let ok = if wide {
        units.push(0);
        write_w_units(ctx, out, &units)
    } else {
        let mut bytes: Vec<u8> = units.into_iter().map(|u| (u & 0xff) as u8).collect();
        bytes.push(0);
        crate::guest::write_user(&mut ctx.memory, out, &bytes)
    };
    if !ok {
        crate::guest::bad_pointer("wvnsprintf", out);
        return -1;
    }
    if truncated { -1 } else { written }
}

/// wvnsprintfA: bounded sprintf into an ANSI buffer using a va_list.
// Wine: dlls/shlwapi/shlwapi_main.c wvnsprintfA
#[win32_derive::dllexport]
pub fn wvnsprintfA(
    ctx: &mut Context,
    lpOut: u32,
    cchLimitIn: i32,
    pszFmt: u32,
    arglist: u32,
) -> i32 {
    let args = crate::msvcrt::Args::va_list(ctx, arglist);
    wvnsprintf_impl(ctx, lpOut, cchLimitIn, pszFmt, args, false)
}

/// wvnsprintfW: bounded sprintf into a UTF-16 buffer using a va_list.
// Wine: dlls/shlwapi/shlwapi_main.c wvnsprintfW
#[win32_derive::dllexport]
pub fn wvnsprintfW(
    ctx: &mut Context,
    lpOut: u32,
    cchLimitIn: i32,
    pszFmt: u32,
    arglist: u32,
) -> i32 {
    let args = crate::msvcrt::Args::va_list(ctx, arglist);
    wvnsprintf_impl(ctx, lpOut, cchLimitIn, pszFmt, args, true)
}

/// wnsprintfA: cdecl varargs bounded sprintf into an ANSI buffer.
// Wine: dlls/shlwapi/shlwapi_main.c wnsprintfA
#[win32_derive::dllexport]
pub fn wnsprintfA(ctx: &mut Context) -> i32 {
    let mut a = crate::msvcrt::Args::stack(ctx, 0);
    let (out, limit, fmt) = (a.ptr(ctx), a.int(ctx), a.ptr(ctx));
    wvnsprintf_impl(ctx, out, limit, fmt, a, false)
}

/// wnsprintfW: cdecl varargs bounded sprintf into a UTF-16 buffer.
// Wine: dlls/shlwapi/shlwapi_main.c wnsprintfW
#[win32_derive::dllexport]
pub fn wnsprintfW(ctx: &mut Context) -> i32 {
    let mut a = crate::msvcrt::Args::stack(ctx, 0);
    let (out, limit, fmt) = (a.ptr(ctx), a.int(ctx), a.ptr(ctx));
    wvnsprintf_impl(ctx, out, limit, fmt, a, true)
}
