// SPDX-License-Identifier: Apache-2.0
//! Shell string helpers (`wnsprintfA/W`, `StrChr*`, `StrRChr*`, `StrStr*`, `StrCmp*`,
//! `StrCpy*`, `StrToInt*`, `StrDup*`, `ChrCmpI*`, `StrIsIntlEqual*`, `IntlStrEqWorker*`).
// provenance-default: wine-informed

use runtime::Context;

use crate::kernel32;

const STIF_SUPPORT_HEX: u32 = 1;
const LMEM_FIXED: u32 = 0;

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

fn write_w_units(ctx: &mut Context, dst: u32, units: &[u16]) {
    let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
    let _ = crate::guest::write_user(&mut ctx.memory, dst, &bytes);
}

// ---- ChrCmpI ----

/// ChrCmpIA: case-insensitive ANSI character comparison (0 if equal, nonzero otherwise).
// Wine: dlls/kernelbase/string.c ChrCmpIA
#[win32_derive::dllexport]
pub fn ChrCmpIA(_ctx: &mut Context, w1: u32, w2: u32) -> u32 {
    let a = fold_a((w1 & 0xff) as u8);
    let b = fold_a((w2 & 0xff) as u8);
    u32::from(a != b)
}

/// ChrCmpIW: case-insensitive UTF-16 character comparison (0 if equal, nonzero otherwise).
// Wine: dlls/kernelbase/string.c ChrCmpIW
#[win32_derive::dllexport]
pub fn ChrCmpIW(_ctx: &mut Context, w1: u32, w2: u32) -> u32 {
    let a = fold_w((w1 & 0xffff) as u16);
    let b = fold_w((w2 & 0xffff) as u16);
    u32::from(a != b)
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

/// StrChrW: first occurrence of UTF-16 `wMatch` in `lpStart`, or NULL.
// Wine: dlls/kernelbase/string.c StrChrW
#[win32_derive::dllexport]
pub fn StrChrW(ctx: &mut Context, lpStart: u32, wMatch: u32) -> u32 {
    let Some(s) = read_w(ctx, lpStart) else {
        return 0;
    };
    let needle = (wMatch & 0xffff) as u16;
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
    let s = if end != 0 {
        if end <= start {
            return 0;
        }
        let Some(s) = read_a_max(ctx, start, end.wrapping_sub(start) as usize) else {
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
    let s = if end != 0 {
        if end <= start {
            return 0;
        }
        let Some(s) = read_w_max(ctx, start, (end.wrapping_sub(start) >> 1) as usize) else {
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
    let h = match max_chars {
        Some(m) => read_w_max(ctx, hay, m),
        None => read_w(ctx, hay),
    };
    let (Some(h), Some(n)) = (h, read_w(ctx, needle)) else {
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
    let h = if lpLast != 0 {
        if lpLast <= lpSource {
            return 0;
        }
        read_a_max(ctx, lpSource, lpLast.wrapping_sub(lpSource) as usize)
    } else {
        read_a(ctx, lpSource)
    };
    let (Some(h), Some(n)) = (h, read_a(ctx, lpSrch)) else {
        return 0;
    };
    if n.is_empty() || n.len() > h.len() {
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
    let h = if lpLast != 0 {
        if lpLast <= lpSource {
            return 0;
        }
        read_w_max(ctx, lpSource, (lpLast.wrapping_sub(lpSource) >> 1) as usize)
    } else {
        read_w(ctx, lpSource)
    };
    let (Some(h), Some(n)) = (h, read_w(ctx, lpSrch)) else {
        return 0;
    };
    if n.is_empty() || n.len() > h.len() {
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
    let a = read_w(ctx, psz1).unwrap_or_default();
    let b = read_w(ctx, psz2).unwrap_or_default();
    cmp_w_slice(&a, &b, None, false)
}

// Wine: dlls/kernelbase/string.c StrCmpIW
#[win32_derive::dllexport]
pub fn StrCmpIW(ctx: &mut Context, psz1: u32, psz2: u32) -> i32 {
    let a = read_w(ctx, psz1).unwrap_or_default();
    let b = read_w(ctx, psz2).unwrap_or_default();
    cmp_w_slice(&a, &b, None, true)
}

// Wine: dlls/kernelbase/string.c StrCmpNA
#[win32_derive::dllexport]
pub fn StrCmpNA(ctx: &mut Context, psz1: u32, psz2: u32, nChar: i32) -> i32 {
    if nChar <= 0 || psz1 == 0 || psz2 == 0 {
        if psz1 == 0 || psz2 == 0 {
            kernel32::set_last_error(87);
            return -2;
        }
        return 0;
    }
    let n = nChar as usize;
    let a = read_a_max(ctx, psz1, n).unwrap_or_default();
    let b = read_a_max(ctx, psz2, n).unwrap_or_default();
    cmp_a_slice(&a, &b, Some(n), false)
}

// Wine: dlls/kernelbase/string.c StrCmpNIA
#[win32_derive::dllexport]
pub fn StrCmpNIA(ctx: &mut Context, psz1: u32, psz2: u32, nChar: i32) -> i32 {
    if nChar <= 0 || psz1 == 0 || psz2 == 0 {
        if psz1 == 0 || psz2 == 0 {
            kernel32::set_last_error(87);
            return -2;
        }
        return 0;
    }
    let n = nChar as usize;
    let a = read_a_max(ctx, psz1, n).unwrap_or_default();
    let b = read_a_max(ctx, psz2, n).unwrap_or_default();
    cmp_a_slice(&a, &b, Some(n), true)
}

// Wine: dlls/kernelbase/string.c StrCmpNW
#[win32_derive::dllexport]
pub fn StrCmpNW(ctx: &mut Context, psz1: u32, psz2: u32, nChar: i32) -> i32 {
    if nChar <= 0 || psz1 == 0 || psz2 == 0 {
        if psz1 == 0 || psz2 == 0 {
            kernel32::set_last_error(87);
            return -2;
        }
        return 0;
    }
    let n = nChar as usize;
    let a = read_w_max(ctx, psz1, n).unwrap_or_default();
    let b = read_w_max(ctx, psz2, n).unwrap_or_default();
    cmp_w_slice(&a, &b, Some(n), false)
}

// Wine: dlls/kernelbase/string.c StrCmpNIW
#[win32_derive::dllexport]
pub fn StrCmpNIW(ctx: &mut Context, psz1: u32, psz2: u32, nChar: i32) -> i32 {
    if nChar <= 0 || psz1 == 0 || psz2 == 0 {
        if psz1 == 0 || psz2 == 0 {
            kernel32::set_last_error(87);
            return -2;
        }
        return 0;
    }
    let n = nChar as usize;
    let a = read_w_max(ctx, psz1, n).unwrap_or_default();
    let b = read_w_max(ctx, psz2, n).unwrap_or_default();
    cmp_w_slice(&a, &b, Some(n), true)
}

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
    StrCmpW(ctx, psz1, psz2)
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
    StrCmpIW(ctx, psz1, psz2)
}

// Wine: dlls/kernelbase/string.c StrCmpNCA
#[win32_derive::dllexport]
pub fn StrCmpNCA(ctx: &mut Context, psz1: u32, psz2: u32, nChar: i32) -> i32 {
    StrCmpNA(ctx, psz1, psz2, nChar)
}

// Wine: dlls/kernelbase/string.c StrCmpNCW
#[win32_derive::dllexport]
pub fn StrCmpNCW(ctx: &mut Context, psz1: u32, psz2: u32, nChar: i32) -> i32 {
    StrCmpNW(ctx, psz1, psz2, nChar)
}

// Wine: dlls/kernelbase/string.c StrCmpNICA
#[win32_derive::dllexport]
pub fn StrCmpNICA(ctx: &mut Context, psz1: u32, psz2: u32, nChar: i32) -> i32 {
    StrCmpNIA(ctx, psz1, psz2, nChar)
}

// Wine: dlls/kernelbase/string.c StrCmpNICW
#[win32_derive::dllexport]
pub fn StrCmpNICW(ctx: &mut Context, psz1: u32, psz2: u32, nChar: i32) -> i32 {
    StrCmpNIW(ctx, psz1, psz2, nChar)
}

/// StrCmpLogicalW: compares strings numerically on embedded digit runs, case-insensitively otherwise.
// Wine: dlls/kernelbase/string.c StrCmpLogicalW
#[win32_derive::dllexport]
pub fn StrCmpLogicalW(ctx: &mut Context, psz1: u32, psz2: u32) -> i32 {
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
    if nChar <= 0 {
        return true;
    }
    let n = nChar as usize;
    let a = read_a_max(ctx, pszString1, n).unwrap_or_default();
    let b = read_a_max(ctx, pszString2, n).unwrap_or_default();
    cmp_a_slice(&a, &b, Some(n), !fCaseSens) == 0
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
    if nChar <= 0 {
        return true;
    }
    let n = nChar as usize;
    let a = read_w_max(ctx, pszString1, n).unwrap_or_default();
    let b = read_w_max(ctx, pszString2, n).unwrap_or_default();
    cmp_w_slice(&a, &b, Some(n), !fCaseSens) == 0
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
    write_w_units(ctx, psz1, &s);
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
    write_w_units(ctx, pszDst, &s);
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
        let _ = crate::guest::write_user(&mut ctx.memory, pszDest, &dst);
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
        write_w_units(ctx, pszDest, &dst);
    }
    pszDest
}

/// StrDupA: duplicates an ANSI string using LocalAlloc.
// Wine: dlls/kernelbase/string.c StrDupA
#[win32_derive::dllexport]
pub fn StrDupA(ctx: &mut Context, pszSrch: u32) -> u32 {
    let Some(mut s) = read_a(ctx, pszSrch) else {
        return 0;
    };
    s.push(0);
    let p = kernel32::LocalAlloc(ctx, LMEM_FIXED, s.len() as u32);
    if p != 0 {
        let _ = crate::guest::write_user(&mut ctx.memory, p, &s);
    }
    p
}

/// StrDupW: duplicates a UTF-16 string using LocalAlloc.
// Wine: dlls/kernelbase/string.c StrDupW
#[win32_derive::dllexport]
pub fn StrDupW(ctx: &mut Context, pszSrch: u32) -> u32 {
    let Some(mut s) = read_w(ctx, pszSrch) else {
        return 0;
    };
    s.push(0);
    let byte_len = (s.len() as u32).saturating_mul(2);
    let p = kernel32::LocalAlloc(ctx, LMEM_FIXED, byte_len);
    if p != 0 {
        write_w_units(ctx, p, &s);
    }
    p
}

// Wine: dlls/shcore/main.c SHStrDupA
#[win32_derive::dllexport]
pub fn SHStrDupA(ctx: &mut Context, pszSource: u32, ppwsz: u32) -> u32 {
    if ppwsz == 0 {
        return 0x8007_0057;
    }
    let _ = crate::guest::write_user(&mut ctx.memory, ppwsz, &0u32.to_le_bytes());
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
    write_w_units(ctx, p, &units);
    let _ = crate::guest::write_user(&mut ctx.memory, ppwsz, &p.to_le_bytes());
    0
}

// Wine: dlls/shcore/main.c SHStrDupW
#[win32_derive::dllexport]
pub fn SHStrDupW(ctx: &mut Context, pszSource: u32, ppwsz: u32) -> u32 {
    if ppwsz == 0 {
        return 0x8007_0057;
    }
    let _ = crate::guest::write_user(&mut ctx.memory, ppwsz, &0u32.to_le_bytes());
    let Some(mut s) = read_w(ctx, pszSource) else {
        return 0x8007_0057;
    };
    s.push(0);
    let p = crate::ole32::CoTaskMemAlloc(ctx, (s.len() as u32).saturating_mul(2));
    if p == 0 {
        return 0x8007_000e;
    }
    write_w_units(ctx, p, &s);
    let _ = crate::guest::write_user(&mut ctx.memory, ppwsz, &p.to_le_bytes());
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
    crate::guest::write_user(&mut ctx.memory, piRet, &(v as i32).to_le_bytes())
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
    crate::guest::write_user(&mut ctx.memory, piRet, &(v as i32).to_le_bytes())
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
    crate::guest::write_user(&mut ctx.memory, pllRet, &v.to_le_bytes())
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
    crate::guest::write_user(&mut ctx.memory, pllRet, &v.to_le_bytes())
}

// ---- wnsprintfA/W and wvnsprintfA/W ----

fn push_u16_capped(out: &mut Vec<u16>, cap: usize, ch: u16) {
    if out.len() < cap {
        out.push(ch);
    }
}

fn push_repeat_capped(out: &mut Vec<u16>, cap: usize, ch: u16, count: usize) {
    let take = count.min(cap.saturating_sub(out.len()));
    if take > 0 {
        out.resize(out.len().saturating_add(take), ch);
    }
}

fn push_ascii_capped(out: &mut Vec<u16>, cap: usize, s: &str) {
    let take = s.len().min(cap.saturating_sub(out.len()));
    out.extend(s.bytes().take(take).map(u16::from));
}

fn push_slice_capped(out: &mut Vec<u16>, cap: usize, s: &[u16]) {
    let take = s.len().min(cap.saturating_sub(out.len()));
    out.extend_from_slice(s.get(..take).unwrap_or(&[]));
}

fn format_to_utf16(
    ctx: &Context,
    fmt: &[u16],
    mut argp: u32,
    wide_fmt: bool,
    max_out: usize,
) -> Vec<u16> {
    let mut out = Vec::new();
    let mut i = 0usize;
    let next_u32 = |ap: &mut u32| -> u32 {
        let v = crate::guest::bytes(&ctx.memory, *ap, 4)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map_or(0, u32::from_le_bytes);
        *ap = ap.wrapping_add(4);
        v
    };
    let next_u64 = |ap: &mut u32| -> u64 {
        let lo = next_u32(ap);
        let hi = next_u32(ap);
        (u64::from(hi) << 32) | u64::from(lo)
    };

    while out.len() < max_out {
        let Some(&ch) = fmt.get(i) else {
            break;
        };
        i = i.saturating_add(1);
        if ch != b'%' as u16 {
            push_u16_capped(&mut out, max_out, ch);
            continue;
        }
        if fmt.get(i) == Some(&(b'%' as u16)) {
            push_u16_capped(&mut out, max_out, b'%' as u16);
            i = i.saturating_add(1);
            continue;
        }
        // Flags.
        let (mut left, mut plus, mut space, mut zero, mut alt) =
            (false, false, false, false, false);
        while let Some(&c) = fmt.get(i) {
            match c {
                x if x == b'-' as u16 => left = true,
                x if x == b'+' as u16 => plus = true,
                x if x == b' ' as u16 => space = true,
                x if x == b'0' as u16 => zero = true,
                x if x == b'#' as u16 => alt = true,
                _ => break,
            }
            i = i.saturating_add(1);
        }
        // Width.
        let mut width = 0usize;
        while let Some(&c) = fmt
            .get(i)
            .filter(|&&c| (b'0' as u16..=b'9' as u16).contains(&c))
        {
            width = width
                .saturating_mul(10)
                .saturating_add(usize::from(c.saturating_sub(b'0' as u16)));
            i = i.saturating_add(1);
        }
        // Precision.
        let mut prec: Option<usize> = None;
        if fmt.get(i) == Some(&(b'.' as u16)) {
            i = i.saturating_add(1);
            let mut p = 0usize;
            while let Some(&c) = fmt
                .get(i)
                .filter(|&&c| (b'0' as u16..=b'9' as u16).contains(&c))
            {
                p = p
                    .saturating_mul(10)
                    .saturating_add(usize::from(c.saturating_sub(b'0' as u16)));
                i = i.saturating_add(1);
            }
            prec = Some(p);
        }
        // Length prefix.
        let (mut is_short, mut is_long, mut is_i64) = (false, false, false);
        if fmt.get(i) == Some(&(b'h' as u16)) {
            is_short = true;
            i = i.saturating_add(1);
        } else if fmt.get(i) == Some(&(b'l' as u16)) {
            is_long = true;
            i = i.saturating_add(1);
            if fmt.get(i) == Some(&(b'l' as u16)) {
                is_i64 = true;
                i = i.saturating_add(1);
            }
        } else if fmt.get(i) == Some(&(b'I' as u16)) {
            i = i.saturating_add(1);
            if fmt.get(i) == Some(&(b'6' as u16))
                && fmt.get(i.saturating_add(1)) == Some(&(b'4' as u16))
            {
                is_i64 = true;
                i = i.saturating_add(2);
            } else if fmt.get(i) == Some(&(b'3' as u16))
                && fmt.get(i.saturating_add(1)) == Some(&(b'2' as u16))
            {
                i = i.saturating_add(2);
            }
        }
        let Some(&spec) = fmt.get(i) else {
            break;
        };
        i = i.saturating_add(1);
        let spec_ch = char::from_u32(u32::from(spec)).unwrap_or('\0');
        let (prefix, zero_pad, body_units): (&str, usize, Vec<u16>) = match spec_ch {
            'd' | 'i' => {
                let v: i64 = if is_i64 {
                    next_u64(&mut argp) as i64
                } else if is_short {
                    i64::from(next_u32(&mut argp) as i16)
                } else {
                    i64::from(next_u32(&mut argp) as i32)
                };
                let sign = if v < 0 {
                    "-"
                } else if plus {
                    "+"
                } else if space {
                    " "
                } else {
                    ""
                };
                let mag = if prec == Some(0) && v == 0 {
                    String::new()
                } else {
                    v.unsigned_abs().to_string()
                };
                let zp = if let Some(p) = prec {
                    p.saturating_sub(mag.len())
                } else if !left && zero {
                    width.saturating_sub(sign.len().saturating_add(mag.len()))
                } else {
                    0
                };
                (sign, zp, mag.bytes().map(u16::from).collect())
            }
            'u' => {
                let v: u64 = if is_i64 {
                    next_u64(&mut argp)
                } else if is_short {
                    u64::from(next_u32(&mut argp) as u16)
                } else {
                    u64::from(next_u32(&mut argp))
                };
                let mag = if prec == Some(0) && v == 0 {
                    String::new()
                } else {
                    v.to_string()
                };
                let zp = if let Some(p) = prec {
                    p.saturating_sub(mag.len())
                } else if !left && zero {
                    width.saturating_sub(mag.len())
                } else {
                    0
                };
                ("", zp, mag.bytes().map(u16::from).collect())
            }
            'x' | 'X' | 'p' => {
                let upper = spec_ch == 'X' || spec_ch == 'p';
                let v: u64 = if is_i64 {
                    next_u64(&mut argp)
                } else if is_short && spec_ch != 'p' {
                    u64::from(next_u32(&mut argp) as u16)
                } else {
                    u64::from(next_u32(&mut argp))
                };
                let pref = if alt && v != 0 && spec_ch != 'p' {
                    if upper { "0X" } else { "0x" }
                } else {
                    ""
                };
                let mag = if spec_ch == 'p' {
                    format!("{v:08X}")
                } else if prec == Some(0) && v == 0 {
                    String::new()
                } else if upper {
                    format!("{v:X}")
                } else {
                    format!("{v:x}")
                };
                let zp = if let Some(p) = prec {
                    p.saturating_sub(mag.len())
                } else if !left && zero {
                    width.saturating_sub(pref.len().saturating_add(mag.len()))
                } else {
                    0
                };
                (pref, zp, mag.bytes().map(u16::from).collect())
            }
            'c' | 'C' => {
                let v = next_u32(&mut argp);
                let wide_char = if is_long {
                    true
                } else if is_short {
                    false
                } else {
                    (spec_ch == 'c') == wide_fmt
                };
                let unit = if wide_char {
                    (v & 0xffff) as u16
                } else {
                    kernel32::cp1252_to_unicode((v & 0xff) as u8)
                };
                ("", 0, vec![unit])
            }
            's' | 'S' => {
                let ptr = next_u32(&mut argp);
                let wide_str = if is_long {
                    true
                } else if is_short {
                    false
                } else {
                    (spec_ch == 's') == wide_fmt
                };
                let mut units: Vec<u16> = if ptr == 0 {
                    "(null)".bytes().map(u16::from).collect()
                } else if wide_str {
                    match prec {
                        Some(p) => read_w_max(ctx, ptr, p).unwrap_or_default(),
                        None => read_w(ctx, ptr).unwrap_or_default(),
                    }
                } else {
                    let b = match prec {
                        Some(p) => read_a_max(ctx, ptr, p).unwrap_or_default(),
                        None => read_a(ctx, ptr).unwrap_or_default(),
                    };
                    b.into_iter().map(kernel32::cp1252_to_unicode).collect()
                };
                if let Some(p) = prec {
                    units.truncate(p);
                }
                ("", 0, units)
            }
            _ => ("", 0, vec![b'%' as u16, spec]),
        };

        let logical_len = prefix
            .len()
            .saturating_add(zero_pad)
            .saturating_add(body_units.len());
        let space_pad = width.saturating_sub(logical_len);
        if !left && space_pad > 0 {
            push_repeat_capped(&mut out, max_out, b' ' as u16, space_pad);
        }
        push_ascii_capped(&mut out, max_out, prefix);
        if zero_pad > 0 {
            push_repeat_capped(&mut out, max_out, b'0' as u16, zero_pad);
        }
        push_slice_capped(&mut out, max_out, &body_units);
        if left && space_pad > 0 {
            push_repeat_capped(&mut out, max_out, b' ' as u16, space_pad);
        }
    }
    out
}

fn wvnsprintf_impl(
    ctx: &mut Context,
    out: u32,
    limit: i32,
    fmt: u32,
    argp: u32,
    wide: bool,
) -> i32 {
    if out == 0 || fmt == 0 {
        return -1;
    }
    if limit < 0 {
        if wide {
            let _ = crate::guest::write_user(&mut ctx.memory, out, &[0u8, 0u8]);
        } else {
            let _ = crate::guest::write_user(&mut ctx.memory, out, &[0u8]);
        }
        return -1;
    }
    if limit == 0 {
        return -1;
    }
    let fmt_units = if wide {
        read_w(ctx, fmt).unwrap_or_default()
    } else {
        read_a(ctx, fmt)
            .unwrap_or_default()
            .into_iter()
            .map(kernel32::cp1252_to_unicode)
            .collect()
    };
    let max_chars = (limit as usize).saturating_sub(1);
    let mem_avail = ctx.memory.bytes.len().saturating_sub(out as usize);
    let mem_max = if wide { mem_avail >> 1 } else { mem_avail };
    let cap = max_chars.min(mem_max).saturating_add(1);
    let mut units = format_to_utf16(ctx, &fmt_units, argp, wide, cap);
    let truncated = units.len() > max_chars;
    units.truncate(max_chars);
    let written = units.len() as i32;
    if wide {
        units.push(0);
        write_w_units(ctx, out, &units);
    } else {
        let mut bytes: Vec<u8> = units.into_iter().map(unicode_to_cp1252).collect();
        bytes.push(0);
        let _ = crate::guest::write_user(&mut ctx.memory, out, &bytes);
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
    wvnsprintf_impl(ctx, lpOut, cchLimitIn, pszFmt, arglist, false)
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
    wvnsprintf_impl(ctx, lpOut, cchLimitIn, pszFmt, arglist, true)
}

/// wnsprintfA: cdecl varargs bounded sprintf into an ANSI buffer.
// Wine: dlls/shlwapi/shlwapi_main.c wnsprintfA
#[win32_derive::dllexport]
pub fn wnsprintfA(ctx: &mut Context) -> i32 {
    // Cdecl varargs: declared with no args so wrapper leaves caller's stack untouched.
    // [esp+4] = lpOut, [esp+8] = cchLimitIn, [esp+12] = pszFmt, [esp+16..] = args.
    let sp = ctx.cpu.regs.esp;
    let out = ctx.memory.read::<u32>(sp.wrapping_add(4));
    let limit = ctx.memory.read::<i32>(sp.wrapping_add(8));
    let fmt = ctx.memory.read::<u32>(sp.wrapping_add(12));
    wvnsprintf_impl(ctx, out, limit, fmt, sp.wrapping_add(16), false)
}

/// wnsprintfW: cdecl varargs bounded sprintf into a UTF-16 buffer.
// Wine: dlls/shlwapi/shlwapi_main.c wnsprintfW
#[win32_derive::dllexport]
pub fn wnsprintfW(ctx: &mut Context) -> i32 {
    let sp = ctx.cpu.regs.esp;
    let out = ctx.memory.read::<u32>(sp.wrapping_add(4));
    let limit = ctx.memory.read::<i32>(sp.wrapping_add(8));
    let fmt = ctx.memory.read::<u32>(sp.wrapping_add(12));
    wvnsprintf_impl(ctx, out, limit, fmt, sp.wrapping_add(16), true)
}
