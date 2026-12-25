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

fn read_a_opt(ctx: &Context, call: &str, p: u32, max: usize) -> Result<Option<Vec<u8>>, ()> {
    if p == 0 {
        return Ok(None);
    }
    let mut out = Vec::new();
    let mut at = p;
    while out.len() < max {
        let Some(b) = crate::guest::user_bytes(&ctx.memory, at, 1).and_then(|s| s.first().copied())
        else {
            crate::guest::bad_pointer(call, at);
            return Err(());
        };
        if b == 0 {
            return Ok(Some(out));
        }
        out.push(b);
        let Some(next) = at.checked_add(1) else {
            return Ok(Some(out));
        };
        at = next;
    }
    Ok(Some(out))
}

fn read_w_opt(ctx: &Context, call: &str, p: u32, max: usize) -> Result<Option<Vec<u16>>, ()> {
    if p == 0 {
        return Ok(None);
    }
    let mut out = Vec::new();
    let mut at = p;
    while out.len() < max {
        let Some(b) = crate::guest::user_bytes(&ctx.memory, at, 2) else {
            crate::guest::bad_pointer(call, at);
            return Err(());
        };
        let Some(u) = b
            .first()
            .zip(b.get(1))
            .map(|(&lo, &hi)| u16::from_le_bytes([lo, hi]))
        else {
            crate::guest::bad_pointer(call, at);
            return Err(());
        };
        if u == 0 {
            return Ok(Some(out));
        }
        out.push(u);
        let Some(next) = at.checked_add(2) else {
            return Ok(Some(out));
        };
        at = next;
    }
    Ok(Some(out))
}

fn read_a_max(ctx: &Context, p: u32, max: usize) -> Option<Vec<u8>> {
    read_a_opt(ctx, "shlwapi", p, max).ok().flatten()
}

fn read_a(ctx: &Context, p: u32) -> Option<Vec<u8>> {
    read_a_max(ctx, p, usize::MAX)
}

fn read_w_max(ctx: &Context, p: u32, max: usize) -> Option<Vec<u16>> {
    read_w_opt(ctx, "shlwapi", p, max).ok().flatten()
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

/// ChrCmpIA: case-insensitive ANSI character comparison through kernel32 CompareString sort order.
// Wine: dlls/kernelbase/string.c ChrCmpIA
#[win32_derive::dllexport]
pub fn ChrCmpIA(ctx: &mut Context, w1: u32, w2: u32) -> i32 {
    let b1 = (w1 & 0xff) as u8;
    let b2 = (w2 & 0xff) as u8;
    let a: &[u16] = if b1 == 0 {
        &[]
    } else {
        &[kernel32::cp1252_to_unicode(b1)]
    };
    let b: &[u16] = if b2 == 0 {
        &[]
    } else {
        &[kernel32::cp1252_to_unicode(b2)]
    };
    let lcid = kernel32::GetThreadLocale(ctx);
    match kernel32::ms_sort::compare_lcid(lcid, NORM_IGNORECASE, a, b) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    }
}

/// ChrCmpIW: case-insensitive UTF-16 character comparison through kernel32 CompareString sort order.
// Wine: dlls/kernelbase/string.c ChrCmpIW
#[win32_derive::dllexport]
pub fn ChrCmpIW(ctx: &mut Context, w1: u32, w2: u32) -> i32 {
    let a = [(w1 & 0xffff) as u16];
    let b = [(w2 & 0xffff) as u16];
    let lcid = kernel32::GetThreadLocale(ctx);
    match kernel32::ms_sort::compare_lcid(lcid, NORM_IGNORECASE, &a, &b) {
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
    let Ok(a) = read_a_opt(ctx, "StrCmpCA", psz1, usize::MAX) else {
        return -2;
    };
    let Ok(b) = read_a_opt(ctx, "StrCmpCA", psz2, usize::MAX) else {
        return -2;
    };
    cmp_a_slice(&a.unwrap_or_default(), &b.unwrap_or_default(), None, false)
}

// Wine: dlls/kernelbase/string.c StrCmpCW
#[win32_derive::dllexport]
pub fn StrCmpCW(ctx: &mut Context, psz1: u32, psz2: u32) -> i32 {
    let Ok(a) = read_w_opt(ctx, "StrCmpCW", psz1, usize::MAX) else {
        return -2;
    };
    let Ok(b) = read_w_opt(ctx, "StrCmpCW", psz2, usize::MAX) else {
        return -2;
    };
    cmp_w_slice(&a.unwrap_or_default(), &b.unwrap_or_default(), None, false)
}

// Wine: dlls/kernelbase/string.c StrCmpICA
#[win32_derive::dllexport]
pub fn StrCmpICA(ctx: &mut Context, psz1: u32, psz2: u32) -> i32 {
    let Ok(a) = read_a_opt(ctx, "StrCmpICA", psz1, usize::MAX) else {
        return -2;
    };
    let Ok(b) = read_a_opt(ctx, "StrCmpICA", psz2, usize::MAX) else {
        return -2;
    };
    cmp_a_slice(&a.unwrap_or_default(), &b.unwrap_or_default(), None, true)
}

// Wine: dlls/kernelbase/string.c StrCmpICW
#[win32_derive::dllexport]
pub fn StrCmpICW(ctx: &mut Context, psz1: u32, psz2: u32) -> i32 {
    let Ok(a) = read_w_opt(ctx, "StrCmpICW", psz1, usize::MAX) else {
        return -2;
    };
    let Ok(b) = read_w_opt(ctx, "StrCmpICW", psz2, usize::MAX) else {
        return -2;
    };
    cmp_w_slice(&a.unwrap_or_default(), &b.unwrap_or_default(), None, true)
}

fn cmp_nc_a(ctx: &Context, call: &str, psz1: u32, psz2: u32, n_char: i32, icase: bool) -> i32 {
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
    let cap = max.unwrap_or(usize::MAX);
    let Ok(Some(a)) = read_a_opt(ctx, call, psz1, cap) else {
        return -2;
    };
    let Ok(Some(b)) = read_a_opt(ctx, call, psz2, cap) else {
        return -2;
    };
    cmp_a_slice(&a, &b, max, icase)
}

fn cmp_nc_w(ctx: &Context, call: &str, psz1: u32, psz2: u32, n_char: i32, icase: bool) -> i32 {
    if psz1 == 0 || psz2 == 0 {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return -2;
    }
    if n_char == 0 {
        return 0;
    }
    let max = (n_char > 0).then_some(n_char as usize);
    let cap = max.unwrap_or(usize::MAX);
    let Ok(Some(a)) = read_w_opt(ctx, call, psz1, cap) else {
        return -2;
    };
    let Ok(Some(b)) = read_w_opt(ctx, call, psz2, cap) else {
        return -2;
    };
    cmp_w_slice(&a, &b, max, icase)
}

// Wine: dlls/kernelbase/string.c StrCmpNCA
#[win32_derive::dllexport]
pub fn StrCmpNCA(ctx: &mut Context, psz1: u32, psz2: u32, nChar: i32) -> i32 {
    cmp_nc_a(ctx, "StrCmpNCA", psz1, psz2, nChar, false)
}

// Wine: dlls/kernelbase/string.c StrCmpNCW
#[win32_derive::dllexport]
pub fn StrCmpNCW(ctx: &mut Context, psz1: u32, psz2: u32, nChar: i32) -> i32 {
    cmp_nc_w(ctx, "StrCmpNCW", psz1, psz2, nChar, false)
}

// Wine: dlls/kernelbase/string.c StrCmpNICA
#[win32_derive::dllexport]
pub fn StrCmpNICA(ctx: &mut Context, psz1: u32, psz2: u32, nChar: i32) -> i32 {
    cmp_nc_a(ctx, "StrCmpNICA", psz1, psz2, nChar, true)
}

// Wine: dlls/kernelbase/string.c StrCmpNICW
#[win32_derive::dllexport]
pub fn StrCmpNICW(ctx: &mut Context, psz1: u32, psz2: u32, nChar: i32) -> i32 {
    cmp_nc_w(ctx, "StrCmpNICW", psz1, psz2, nChar, true)
}

/// StrCmpLogicalW: compares strings numerically on embedded digit runs through kernel32
/// CompareString collation (`SORT_DIGITSASNUMBERS | NORM_IGNORECASE`).
// Wine: dlls/kernelbase/string.c StrCmpLogicalW
#[win32_derive::dllexport]
pub fn StrCmpLogicalW(ctx: &mut Context, psz1: u32, psz2: u32) -> i32 {
    if psz1 == 0 || psz2 == 0 {
        kernel32::set_last_error(ERROR_INVALID_PARAMETER);
        return -2;
    }
    let Ok(Some(a)) = read_w_opt(ctx, "StrCmpLogicalW", psz1, usize::MAX) else {
        return -2;
    };
    let Ok(Some(b)) = read_w_opt(ctx, "StrCmpLogicalW", psz2, usize::MAX) else {
        return -2;
    };
    let lcid = kernel32::GetThreadLocale(ctx);
    let flags = NORM_IGNORECASE | kernel32::ms_sort::SORT_DIGITSASNUMBERS;
    match kernel32::ms_sort::compare_lcid(lcid, flags, &a, &b) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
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
    let Ok(Some(mut s)) = read_w_opt(ctx, "StrCpyW", psz2, usize::MAX) else {
        return 0;
    };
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
        let Ok(Some(v)) = read_w_opt(ctx, "StrCpyNW", pszSrc, cap) else {
            return 0;
        };
        v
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
    let Ok(Some(mut dst)) = read_a_opt(ctx, "StrCatBuffA", pszDest, cap) else {
        return 0;
    };
    if dst.len() < cap {
        let take = cap.saturating_sub(dst.len());
        let Ok(Some(src)) = read_a_opt(ctx, "StrCatBuffA", pszSrc, take) else {
            return 0;
        };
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
    let Ok(Some(mut dst)) = read_w_opt(ctx, "StrCatBuffW", pszDest, cap) else {
        return 0;
    };
    if dst.len() < cap {
        let take = cap.saturating_sub(dst.len());
        let Ok(Some(src)) = read_w_opt(ctx, "StrCatBuffW", pszSrc, take) else {
            return 0;
        };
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

/// Fixed upper bound on per-specifier width/precision padding so huge widths (even with
/// `cchLimitIn = 0x7fffffff`) cannot OOM the host.
const MAX_FMT_PAD: usize = 65_536;

/// Checked variadic argument reader over guest user memory (never reads raw past memory).
struct CheckedArgs {
    addr: u32,
    long_mode: bool,
}

impl CheckedArgs {
    fn stack(ctx: &Context, index: u32) -> Self {
        let slot: u32 = if ctx.cpu.long_mode() { 8 } else { 4 };
        let sp: u32 = ctx.cpu.regs.esp;
        let off = slot.saturating_mul(index.saturating_add(1));
        Self {
            addr: sp.wrapping_add(off),
            long_mode: ctx.cpu.long_mode(),
        }
    }

    fn va_list(ctx: &Context, va: u32) -> Self {
        Self {
            addr: va,
            long_mode: ctx.cpu.long_mode(),
        }
    }

    fn take(&mut self, ctx: &Context, size: u32, call: &str) -> Result<[u8; 8], ()> {
        let at = self.addr;
        let step = if self.long_mode { 8 } else { size };
        self.addr = at.wrapping_add(step);
        let Some(raw) = crate::guest::user_bytes(&ctx.memory, at, size as usize) else {
            crate::guest::bad_pointer(call, at);
            return Err(());
        };
        let mut buf = [0u8; 8];
        for (dst, &src) in buf.iter_mut().zip(raw.iter()) {
            *dst = src;
        }
        Ok(buf)
    }

    fn read_u32(&mut self, ctx: &Context, call: &str) -> Result<u32, ()> {
        let b = self.take(ctx, 4, call)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_i32(&mut self, ctx: &Context, call: &str) -> Result<i32, ()> {
        self.read_u32(ctx, call).map(|v| v as i32)
    }

    fn read_u64(&mut self, ctx: &Context, call: &str) -> Result<u64, ()> {
        let b = self.take(ctx, 8, call)?;
        Ok(u64::from_le_bytes(b))
    }

    fn read_native(&mut self, ctx: &Context, call: &str) -> Result<u64, ()> {
        if self.long_mode {
            self.read_u64(ctx, call)
        } else {
            self.read_u32(ctx, call).map(u64::from)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FmtIntLen {
    Default,
    Short,
    Long,
}

#[derive(Default)]
struct FmtSpec {
    left_align: bool,
    alt: bool,
    pad_zero: bool,
    sign: Option<u8>,
    width: usize,
    width_clamped: bool,
    prec: Option<usize>,
    prec_clamped: bool,
    int_len: Option<FmtIntLen>,
    int_64: bool,
    int_native: bool,
    wide_str: bool,
}

impl FmtSpec {
    fn int_len(&self) -> FmtIntLen {
        self.int_len.unwrap_or(FmtIntLen::Default)
    }

    /// Whether `%s`/`%S`/`%c`/`%C` reads UTF-16 under `ntdll`/`shlwapi` rules:
    /// - Wide API: short (`h`) forces ANSI; uppercase (`S`/`C`) without `l`/`w` is ANSI; else UTF-16.
    /// - Narrow API: `l`/`w` forces UTF-16; uppercase (`S`/`C`) without `h` is UTF-16; else ANSI.
    /// Note that `ll` and `I64` only affect integer size and do NOT set `wide_str`.
    fn arg_is_wide(&self, upper: bool, wide_api: bool) -> bool {
        if wide_api {
            !(self.int_len() == FmtIntLen::Short || (upper && !self.wide_str))
        } else {
            self.wide_str || (upper && self.int_len() != FmtIntLen::Short)
        }
    }
}

/// Read up to `max_units` bytes of an ANSI string from user memory, stopping at NUL.
fn read_user_a_prec(
    ctx: &Context,
    call: &str,
    addr: u32,
    max_units: Option<usize>,
) -> Result<Vec<u8>, ()> {
    let cap = max_units.unwrap_or(usize::MAX);
    let mut out = Vec::new();
    let mut at = addr;
    while out.len() < cap {
        let Some(b) = crate::guest::user_bytes(&ctx.memory, at, 1).and_then(|s| s.first().copied())
        else {
            crate::guest::bad_pointer(call, at);
            return Err(());
        };
        if b == 0 {
            break;
        }
        out.push(b);
        let Some(next) = at.checked_add(1) else {
            crate::guest::bad_pointer(call, at);
            return Err(());
        };
        at = next;
    }
    Ok(out)
}

/// Read up to `max_units` UTF-16 code units from user memory, stopping at NUL.
fn read_user_w_prec(
    ctx: &Context,
    call: &str,
    addr: u32,
    max_units: Option<usize>,
) -> Result<Vec<u16>, ()> {
    let cap = max_units.unwrap_or(usize::MAX);
    let mut out = Vec::new();
    let mut at = addr;
    while out.len() < cap {
        let Some(raw) = crate::guest::user_bytes(&ctx.memory, at, 2) else {
            crate::guest::bad_pointer(call, at);
            return Err(());
        };
        let Some(u) = raw
            .first()
            .zip(raw.get(1))
            .map(|(&lo, &hi)| u16::from_le_bytes([lo, hi]))
        else {
            crate::guest::bad_pointer(call, at);
            return Err(());
        };
        if u == 0 {
            break;
        }
        out.push(u);
        let Some(next) = at.checked_add(2) else {
            crate::guest::bad_pointer(call, at);
            return Err(());
        };
        at = next;
    }
    Ok(out)
}

fn format_unsigned_radix(mut v: u64, base: u64, upper: bool) -> Vec<u16> {
    let digits: &[u8] = if upper {
        b"0123456789ABCDEF"
    } else {
        b"0123456789abcdef"
    };
    let mut rev = Vec::with_capacity(24);
    while v != 0 {
        let Some(rem) = v.checked_rem(base) else {
            break;
        };
        if let Some(&d) = digits.get(rem as usize) {
            rev.push(u16::from(d));
        }
        let Some(q) = v.checked_div(base) else {
            break;
        };
        v = q;
    }
    rev.reverse();
    rev
}

enum FormatOutcome {
    /// Formatted cleanly: `units` holds all characters (fits in `limit` or exact `limit`).
    Fit(Vec<u16>),
    /// Output exceeded `limit`: `prefix` holds `limit - 1` characters to be NUL-terminated.
    Overflow(Vec<u16>),
    /// Hard formatting error (bad pointer, unsupported positional `$` or `%Z`): caller writes `buf[0] = 0` and returns `-1`.
    Error,
}

/// Format `fmt` using `shlwapi`/`ntdll` semantics (code page 1252 narrow<->wide conversions,
/// checked guest memory reads, fixed padding cap, exact `%n` running total across `*` widths,
/// and Wine `test_printf_format` modifier rules).
// Wine: dlls/ntdll/printf.h, dlls/shlwapi/shlwapi_main.c wvnsprintfA/W
fn format_shlwapi(
    ctx: &mut Context,
    call: &str,
    fmt: &[u16],
    args: &mut CheckedArgs,
    limit: usize,
    wide_api: bool,
) -> FormatOutcome {
    let mut out: Vec<u16> = Vec::with_capacity(limit.min(256));
    let mut overflow = false;
    let mut i = 0usize;

    let ch_at = |idx: usize| -> u8 {
        fmt.get(idx)
            .copied()
            .filter(|&u| u < 0x80)
            .map_or(0xff, |u| u as u8)
    };

    let push_units = |out: &mut Vec<u16>, overflow: &mut bool, units: &[u16]| {
        if *overflow {
            return;
        }
        let space = limit.saturating_sub(out.len());
        if units.len() > space {
            if let Some(head) = units.get(..space) {
                out.extend_from_slice(head);
            }
            *overflow = true;
        } else {
            out.extend_from_slice(units);
        }
    };

    let push_repeat = |out: &mut Vec<u16>, overflow: &mut bool, ch: u16, count: usize| {
        if *overflow || count == 0 {
            return;
        }
        let space = limit.saturating_sub(out.len());
        if count > space {
            out.extend(std::iter::repeat_n(ch, space));
            *overflow = true;
        } else {
            out.extend(std::iter::repeat_n(ch, count));
        }
    };

    let emit_padded = |out: &mut Vec<u16>,
                       overflow: &mut bool,
                       spec: &FmtSpec,
                       sign: Option<u8>,
                       body: &[u16]| {
        let sign_len = usize::from(sign.is_some());
        let width_target = spec.width;
        let pad_len = width_target.saturating_sub(body.len().saturating_add(sign_len));

        if let Some(s) = sign
            && spec.pad_zero
            && !spec.left_align
        {
            push_units(out, overflow, &[u16::from(s)]);
        }
        if !spec.left_align {
            let fill = if spec.pad_zero {
                b'0' as u16
            } else {
                b' ' as u16
            };
            push_repeat(out, overflow, fill, pad_len);
            if spec.width_clamped {
                *overflow = true;
            }
        }
        if let Some(s) = sign
            && (!spec.pad_zero || spec.left_align)
        {
            push_units(out, overflow, &[u16::from(s)]);
        }
        push_units(out, overflow, body);
        if spec.left_align {
            push_repeat(out, overflow, b' ' as u16, pad_len);
            if spec.width_clamped {
                *overflow = true;
            }
        }
    };

    while i < fmt.len() {
        if overflow {
            break;
        }
        let Some(&u) = fmt.get(i) else {
            break;
        };
        if u != b'%' as u16 {
            push_units(&mut out, &mut overflow, &[u]);
            i = i.saturating_add(1);
            continue;
        }
        i = i.saturating_add(1);
        if fmt.get(i) == Some(&(b'%' as u16)) {
            push_units(&mut out, &mut overflow, &[b'%' as u16]);
            i = i.saturating_add(1);
            continue;
        }

        let mut spec = FmtSpec::default();

        // Flags.
        loop {
            match ch_at(i) {
                b'+' => spec.sign = Some(b'+'),
                b' ' => {
                    if spec.sign != Some(b'+') {
                        spec.sign = Some(b' ');
                    }
                }
                b'-' => spec.left_align = true,
                b'0' => spec.pad_zero = true,
                b'#' => spec.alt = true,
                _ => break,
            }
            i = i.saturating_add(1);
        }

        // Field width: '*' or decimal digits.
        if ch_at(i) == b'*' {
            i = i.saturating_add(1);
            let Ok(raw_w) = args.read_i32(ctx, call) else {
                return FormatOutcome::Error;
            };
            let abs_w = if raw_w < 0 {
                spec.left_align = true;
                usize::try_from(raw_w.unsigned_abs()).unwrap_or(usize::MAX)
            } else {
                usize::try_from(raw_w).unwrap_or(0)
            };
            if abs_w > MAX_FMT_PAD {
                spec.width = MAX_FMT_PAD;
                spec.width_clamped = true;
            } else {
                spec.width = abs_w;
            }
        } else {
            let mut w = 0usize;
            while ch_at(i).is_ascii_digit() {
                w = w
                    .saturating_mul(10)
                    .saturating_add(usize::from(ch_at(i).saturating_sub(b'0')));
                i = i.saturating_add(1);
            }
            if w > MAX_FMT_PAD {
                spec.width = MAX_FMT_PAD;
                spec.width_clamped = true;
            } else {
                spec.width = w;
            }
        }

        // Positional parameter check right after width (e.g. %1$s).
        if ch_at(i) == b'$' {
            crate::faked::faked!(
                "shlwapi",
                "wvnsprintf: positional format parameters ($ syntax) are not supported"
            );
            return FormatOutcome::Error;
        }

        // Precision: '.' followed by '*' or decimal digits.
        if ch_at(i) == b'.' {
            i = i.saturating_add(1);
            if ch_at(i) == b'*' {
                i = i.saturating_add(1);
                let Ok(raw_p) = args.read_i32(ctx, call) else {
                    return FormatOutcome::Error;
                };
                if raw_p >= 0 {
                    let p = usize::try_from(raw_p).unwrap_or(0);
                    if p > MAX_FMT_PAD {
                        spec.prec = Some(MAX_FMT_PAD);
                        spec.prec_clamped = true;
                    } else {
                        spec.prec = Some(p);
                    }
                }
            } else {
                let mut p = 0usize;
                while ch_at(i).is_ascii_digit() {
                    p = p
                        .saturating_mul(10)
                        .saturating_add(usize::from(ch_at(i).saturating_sub(b'0')));
                    i = i.saturating_add(1);
                }
                if p > MAX_FMT_PAD {
                    spec.prec = Some(MAX_FMT_PAD);
                    spec.prec_clamped = true;
                } else {
                    spec.prec = Some(p);
                }
            }
        }

        // Length modifiers matching ntdll / shlwapi test_printf_format.
        loop {
            match ch_at(i) {
                b'l' if ch_at(i.saturating_add(1)) == b'l' => {
                    spec.int_64 = true;
                    i = i.saturating_add(2);
                }
                b'l' => {
                    if spec.int_len() != FmtIntLen::Short {
                        spec.int_len = Some(FmtIntLen::Long);
                    }
                    spec.wide_str = true;
                    i = i.saturating_add(1);
                }
                b'L' | b'F' => {
                    i = i.saturating_add(1);
                }
                b'h' => {
                    spec.int_len = Some(FmtIntLen::Short);
                    i = i.saturating_add(1);
                }
                b'I' => {
                    let c1 = ch_at(i.saturating_add(1));
                    let c2 = ch_at(i.saturating_add(2));
                    if c1 == b'6' && c2 == b'4' {
                        spec.int_64 = true;
                        i = i.saturating_add(3);
                    } else if c1 == b'3' && c2 == b'2' {
                        i = i.saturating_add(3);
                    } else if matches!(c1, b'd' | b'i' | b'o' | b'u' | b'x' | b'X') {
                        spec.int_native = true;
                        i = i.saturating_add(1);
                    } else if c1.is_ascii_digit() || i.saturating_add(1) >= fmt.len() {
                        break;
                    } else {
                        i = i.saturating_add(1);
                    }
                }
                b'w' => {
                    spec.wide_str = true;
                    i = i.saturating_add(1);
                }
                b'z' | b't'
                    if matches!(
                        ch_at(i.saturating_add(1)),
                        b'd' | b'i' | b'o' | b'u' | b'x' | b'X'
                    ) =>
                {
                    spec.int_native = true;
                    i = i.saturating_add(1);
                }
                b'j' => {
                    spec.int_64 = true;
                    i = i.saturating_add(1);
                }
                _ => break,
            }
        }

        let Some(&conv_u) = fmt.get(i) else {
            break;
        };
        let conv = ch_at(i);
        i = i.saturating_add(1);

        match conv {
            b'$' => {
                crate::faked::faked!(
                    "shlwapi",
                    "wvnsprintf: positional format parameters ($ syntax) are not supported"
                );
                return FormatOutcome::Error;
            }
            b'Z' => {
                crate::faked::faked!(
                    "shlwapi",
                    "wvnsprintf: %Z counted-string conversion is not supported"
                );
                return FormatOutcome::Error;
            }
            b's' | b'S' => {
                let Ok(addr) = args.read_u32(ctx, call) else {
                    return FormatOutcome::Error;
                };
                let body: Vec<u16> = if addr == 0 {
                    let s: Vec<u16> = b"(null)".iter().copied().map(u16::from).collect();
                    if let Some(p) = spec.prec {
                        s.get(..p.min(s.len())).unwrap_or(&[]).to_vec()
                    } else {
                        s
                    }
                } else if spec.arg_is_wide(conv == b'S', wide_api) {
                    let Ok(units) = read_user_w_prec(ctx, call, addr, spec.prec) else {
                        return FormatOutcome::Error;
                    };
                    if wide_api {
                        units
                    } else {
                        units
                            .into_iter()
                            .map(|u| u16::from(unicode_to_cp1252(u)))
                            .collect()
                    }
                } else {
                    let Ok(bytes) = read_user_a_prec(ctx, call, addr, spec.prec) else {
                        return FormatOutcome::Error;
                    };
                    if wide_api {
                        bytes.into_iter().map(kernel32::cp1252_to_unicode).collect()
                    } else {
                        bytes.into_iter().map(u16::from).collect()
                    }
                };
                emit_padded(&mut out, &mut overflow, &spec, None, &body);
            }
            b'c' | b'C' => {
                let Ok(raw) = args.read_i32(ctx, call) else {
                    return FormatOutcome::Error;
                };
                let body: Vec<u16> = if spec.prec == Some(0) {
                    Vec::new()
                } else if spec.arg_is_wide(conv == b'C', wide_api) {
                    let ch = raw as u16;
                    if wide_api {
                        vec![ch]
                    } else {
                        vec![u16::from(unicode_to_cp1252(ch))]
                    }
                } else {
                    let ch = raw as u8;
                    if wide_api {
                        vec![kernel32::cp1252_to_unicode(ch)]
                    } else {
                        vec![u16::from(ch)]
                    }
                };
                emit_padded(&mut out, &mut overflow, &spec, None, &body);
            }
            b'n' => {
                let Ok(dst) = args.read_u32(ctx, call) else {
                    return FormatOutcome::Error;
                };
                let written = out.len() as i32;
                if !crate::guest::write_user(&mut ctx.memory, dst, &written.to_le_bytes()) {
                    crate::guest::bad_pointer(call, dst);
                    return FormatOutcome::Error;
                }
            }
            b'p' => {
                let Ok(val) = args.read_native(ctx, call) else {
                    return FormatOutcome::Error;
                };
                let digits = if ctx.cpu.long_mode() { 16 } else { 8 };
                let raw_hex = format_unsigned_radix(val, 16, true);
                let mut body = Vec::with_capacity(digits.max(raw_hex.len()));
                let pad = digits.saturating_sub(raw_hex.len());
                body.extend(std::iter::repeat_n(b'0' as u16, pad));
                body.extend_from_slice(&raw_hex);
                let slice = if let Some(p) = spec.prec {
                    body.get(..p.min(body.len())).unwrap_or(&[])
                } else {
                    body.as_slice()
                };
                let mut p_spec = spec;
                p_spec.pad_zero = false;
                emit_padded(&mut out, &mut overflow, &p_spec, None, slice);
            }
            b'd' | b'i' | b'o' | b'u' | b'x' | b'X' => {
                let is_signed = matches!(conv, b'd' | b'i');
                let (neg, mag): (bool, u64) =
                    if spec.int_64 || (spec.int_native && ctx.cpu.long_mode()) {
                        let Ok(v) = args.read_u64(ctx, call) else {
                            return FormatOutcome::Error;
                        };
                        if is_signed {
                            let sv = v as i64;
                            (sv < 0, sv.unsigned_abs())
                        } else {
                            (false, v)
                        }
                    } else if is_signed {
                        let Ok(v) = args.read_i32(ctx, call) else {
                            return FormatOutcome::Error;
                        };
                        let sv: i64 = if spec.int_len() == FmtIntLen::Short {
                            i64::from(v as i16)
                        } else {
                            i64::from(v)
                        };
                        (sv < 0, sv.unsigned_abs())
                    } else {
                        let Ok(v) = args.read_u32(ctx, call) else {
                            return FormatOutcome::Error;
                        };
                        let uv: u64 = if spec.int_len() == FmtIntLen::Short {
                            u64::from(v as u16)
                        } else {
                            u64::from(v)
                        };
                        (false, uv)
                    };

                let base: u64 = match conv {
                    b'o' => 8,
                    b'x' | b'X' => 16,
                    _ => 10,
                };
                let sign = if is_signed {
                    if neg { Some(b'-') } else { spec.sign }
                } else {
                    None
                };

                let mut prec = spec.prec;
                if matches!(conv, b'x' | b'X')
                    && spec.pad_zero
                    && spec.alt
                    && !spec.left_align
                    && prec.unwrap_or(0) < spec.width.saturating_sub(2)
                    && prec.is_none()
                {
                    prec = Some(spec.width.saturating_sub(2));
                }

                let mut digits = if mag == 0 {
                    if prec == Some(0) {
                        Vec::new()
                    } else {
                        vec![b'0' as u16]
                    }
                } else {
                    format_unsigned_radix(mag, base, conv == b'X')
                };

                let min_digits = prec.unwrap_or(0);
                let mut body = Vec::with_capacity(digits.len().max(min_digits).saturating_add(2));
                if spec.alt && mag != 0 {
                    if base == 16 {
                        body.push(b'0' as u16);
                        body.push(u16::from(conv));
                    } else if base == 8 && digits.first() != Some(&(b'0' as u16)) {
                        digits.insert(0, b'0' as u16);
                    }
                }
                let zero_pad = min_digits.saturating_sub(digits.len());
                body.extend(std::iter::repeat_n(b'0' as u16, zero_pad));
                body.extend_from_slice(&digits);

                emit_padded(&mut out, &mut overflow, &spec, sign, &body);
                if spec.prec_clamped {
                    overflow = true;
                }
            }
            _ => {
                // Unknown conversion: emit the conversion character literally, consuming 0 args.
                push_units(&mut out, &mut overflow, &[conv_u]);
            }
        }
    }

    if overflow {
        out.truncate(limit.saturating_sub(1));
        FormatOutcome::Overflow(out)
    } else {
        FormatOutcome::Fit(out)
    }
}

fn wvnsprintf_impl(
    ctx: &mut Context,
    out: u32,
    limit: i32,
    fmt: u32,
    mut args: CheckedArgs,
    wide: bool,
) -> i32 {
    let call = if wide { "wvnsprintfW" } else { "wvnsprintfA" };
    if out == 0 || fmt == 0 || limit == 0 {
        return -1;
    }
    let write_empty = |ctx: &mut Context| {
        let nul: &[u8] = if wide { &[0, 0] } else { &[0] };
        if !crate::guest::write_user(&mut ctx.memory, out, nul) {
            crate::guest::bad_pointer(call, out);
        }
    };
    if limit < 0 {
        write_empty(ctx);
        return -1;
    }
    let fmt_units: Vec<u16> = if wide {
        let Ok(u) = read_user_w_prec(ctx, call, fmt, None) else {
            write_empty(ctx);
            return -1;
        };
        u
    } else {
        let Ok(b) = read_user_a_prec(ctx, call, fmt, None) else {
            write_empty(ctx);
            return -1;
        };
        b.into_iter().map(u16::from).collect()
    };

    let limit_usize = limit as usize;
    match format_shlwapi(ctx, call, &fmt_units, &mut args, limit_usize, wide) {
        FormatOutcome::Error => {
            write_empty(ctx);
            -1
        }
        FormatOutcome::Overflow(mut units) => {
            // Wine: if ntdll__vsnprintf returns -1, buffer[maxlen - 1] = 0.
            let max_chars = limit_usize.saturating_sub(1);
            units.truncate(max_chars);
            units.push(0);
            let ok = if wide {
                write_w_units(ctx, out, &units)
            } else {
                let bytes: Vec<u8> = units.into_iter().map(|u| (u & 0xff) as u8).collect();
                crate::guest::write_user(&mut ctx.memory, out, &bytes)
            };
            if !ok {
                crate::guest::bad_pointer(call, out);
            }
            -1
        }
        FormatOutcome::Fit(mut units) => {
            // Wine: when used < limit, append NUL; when used == limit, write `limit` chars with NO NUL
            // and return `limit`.
            let written = units.len() as i32;
            if units.len() < limit_usize {
                units.push(0);
            }
            let ok = if wide {
                write_w_units(ctx, out, &units)
            } else {
                let bytes: Vec<u8> = units.into_iter().map(|u| (u & 0xff) as u8).collect();
                crate::guest::write_user(&mut ctx.memory, out, &bytes)
            };
            if !ok {
                crate::guest::bad_pointer(call, out);
                return -1;
            }
            written
        }
    }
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
    let args = CheckedArgs::va_list(ctx, arglist);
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
    let args = CheckedArgs::va_list(ctx, arglist);
    wvnsprintf_impl(ctx, lpOut, cchLimitIn, pszFmt, args, true)
}

/// wnsprintfA: cdecl varargs bounded sprintf into an ANSI buffer.
// Wine: dlls/shlwapi/shlwapi_main.c wnsprintfA
#[win32_derive::dllexport]
pub fn wnsprintfA(ctx: &mut Context) -> i32 {
    let mut a = CheckedArgs::stack(ctx, 0);
    let Ok(out) = a.read_u32(ctx, "wnsprintfA") else {
        return -1;
    };
    let Ok(limit) = a.read_i32(ctx, "wnsprintfA") else {
        return -1;
    };
    let Ok(fmt) = a.read_u32(ctx, "wnsprintfA") else {
        return -1;
    };
    wvnsprintf_impl(ctx, out, limit, fmt, a, false)
}

/// wnsprintfW: cdecl varargs bounded sprintf into a UTF-16 buffer.
// Wine: dlls/shlwapi/shlwapi_main.c wnsprintfW
#[win32_derive::dllexport]
pub fn wnsprintfW(ctx: &mut Context) -> i32 {
    let mut a = CheckedArgs::stack(ctx, 0);
    let Ok(out) = a.read_u32(ctx, "wnsprintfW") else {
        return -1;
    };
    let Ok(limit) = a.read_i32(ctx, "wnsprintfW") else {
        return -1;
    };
    let Ok(fmt) = a.read_u32(ctx, "wnsprintfW") else {
        return -1;
    };
    wvnsprintf_impl(ctx, out, limit, fmt, a, true)
}
