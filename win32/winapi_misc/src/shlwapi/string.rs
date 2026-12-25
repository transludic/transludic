// SPDX-License-Identifier: Apache-2.0
//! Shell string helpers (`wnsprintfA/W`, `StrChr*`, `StrRChr*`, `StrStr*`, `StrCmp*`,
//! `StrCpy*`, `StrToInt*`, `StrDup*`, `ChrCmpI*`, `StrIsIntlEqual*`, `IntlStrEqWorker*`).
// provenance-default: wine-informed

use runtime::Context;

use crate::kernel32;

const STIF_SUPPORT_HEX: u32 = 1;
const LMEM_FIXED: u32 = 0;

fn read_a(ctx: &Context, p: u32) -> Option<Vec<u8>> {
    if p == 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut at = p;
    loop {
        let b = crate::guest::bytes(&ctx.memory, at, 1)?.first().copied()?;
        if b == 0 {
            return Some(out);
        }
        out.push(b);
        at = at.checked_add(1)?;
    }
}

fn read_w(ctx: &Context, p: u32) -> Option<Vec<u16>> {
    if p == 0 {
        return None;
    }
    let mut out = Vec::new();
    let mut at = p;
    loop {
        let b = crate::guest::bytes(&ctx.memory, at, 2)?;
        let u = u16::from_le_bytes([*b.first()?, *b.get(1)?]);
        if u == 0 {
            return Some(out);
        }
        out.push(u);
        at = at.checked_add(2)?;
    }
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
    let Some(s) = read_a(ctx, start) else {
        return 0;
    };
    let limit = if end != 0 && end >= start {
        ((end.wrapping_sub(start)) as usize).min(s.len())
    } else {
        s.len()
    };
    let target = if icase {
        fold_a(needle)
    } else {
        u16::from(needle)
    };
    let slice = s.get(..limit).unwrap_or(&s);
    slice
        .iter()
        .rposition(|&b| {
            let v = if icase { fold_a(b) } else { u16::from(b) };
            v == target
        })
        .map_or(0, |i| start.wrapping_add(i as u32))
}

fn rchr_w(ctx: &Context, start: u32, end: u32, needle: u16, icase: bool) -> u32 {
    let Some(s) = read_w(ctx, start) else {
        return 0;
    };
    let limit = if end != 0 && end >= start {
        ((end.wrapping_sub(start) >> 1) as usize).min(s.len())
    } else {
        s.len()
    };
    let target = if icase { fold_w(needle) } else { needle };
    let slice = s.get(..limit).unwrap_or(&s);
    slice
        .iter()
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
    let (Some(mut h), Some(n)) = (read_w(ctx, hay), read_w(ctx, needle)) else {
        return 0;
    };
    if let Some(m) = max_chars {
        h.truncate(m);
    }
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
    let (Some(h), Some(n)) = (read_a(ctx, lpSource), read_a(ctx, lpSrch)) else {
        return 0;
    };
    if n.is_empty() {
        return 0;
    }
    let limit = if lpLast != 0 && lpLast >= lpSource {
        ((lpLast.wrapping_sub(lpSource)) as usize).min(h.len())
    } else {
        h.len()
    };
    if n.len() > limit {
        return 0;
    }
    for i in (0..=limit.saturating_sub(n.len())).rev() {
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
    let (Some(h), Some(n)) = (read_w(ctx, lpSource), read_w(ctx, lpSrch)) else {
        return 0;
    };
    if n.is_empty() {
        return 0;
    }
    let limit = if lpLast != 0 && lpLast >= lpSource {
        ((lpLast.wrapping_sub(lpSource) >> 1) as usize).min(h.len())
    } else {
        h.len()
    };
    if n.len() > limit {
        return 0;
    }
    for i in (0..=limit.saturating_sub(n.len())).rev() {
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
    let a = read_a(ctx, psz1).unwrap_or_default();
    let b = read_a(ctx, psz2).unwrap_or_default();
    cmp_a_slice(&a, &b, Some(nChar as usize), false)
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
    let a = read_a(ctx, psz1).unwrap_or_default();
    let b = read_a(ctx, psz2).unwrap_or_default();
    cmp_a_slice(&a, &b, Some(nChar as usize), true)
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
    let a = read_w(ctx, psz1).unwrap_or_default();
    let b = read_w(ctx, psz2).unwrap_or_default();
    cmp_w_slice(&a, &b, Some(nChar as usize), false)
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
    let a = read_w(ctx, psz1).unwrap_or_default();
    let b = read_w(ctx, psz2).unwrap_or_default();
    cmp_w_slice(&a, &b, Some(nChar as usize), true)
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
            let mut ni = 0u64;
            let mut nj = 0u64;
            while let Some(&d) = a.get(i).filter(|&&c| is_digit(c)) {
                ni = ni
                    .saturating_mul(10)
                    .saturating_add(u64::from(d.saturating_sub(b'0' as u16)));
                i = i.saturating_add(1);
            }
            while let Some(&d) = b.get(j).filter(|&&c| is_digit(c)) {
                nj = nj
                    .saturating_mul(10)
                    .saturating_add(u64::from(d.saturating_sub(b'0' as u16)));
                j = j.saturating_add(1);
            }
            if ni != nj {
                return if ni < nj { -1 } else { 1 };
            }
            // Equal numeric value: more digits (leading zeros) sorts before fewer.
            let li = i.saturating_sub(si);
            let lj = j.saturating_sub(sj);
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
    let a = read_a(ctx, pszString1).unwrap_or_default();
    let b = read_a(ctx, pszString2).unwrap_or_default();
    cmp_a_slice(&a, &b, Some(nChar as usize), !fCaseSens) == 0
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
    let a = read_w(ctx, pszString1).unwrap_or_default();
    let b = read_w(ctx, pszString2).unwrap_or_default();
    cmp_w_slice(&a, &b, Some(nChar as usize), !fCaseSens) == 0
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
    let mut s = if pszSrc != 0 {
        read_w(ctx, pszSrc).unwrap_or_default()
    } else {
        Vec::new()
    };
    let cap = (cchMax as usize).saturating_sub(1);
    s.truncate(cap);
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
    let mut dst = read_a(ctx, pszDest).unwrap_or_default();
    let src = read_a(ctx, pszSrc).unwrap_or_default();
    let cap = (cchDestBuffSize as usize).saturating_sub(1);
    if dst.len() < cap {
        let take = cap.saturating_sub(dst.len()).min(src.len());
        dst.extend_from_slice(src.get(..take).unwrap_or(&[]));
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
    let mut dst = read_w(ctx, pszDest).unwrap_or_default();
    let src = read_w(ctx, pszSrc).unwrap_or_default();
    let cap = (cchDestBuffSize as usize).saturating_sub(1);
    if dst.len() < cap {
        let take = cap.saturating_sub(dst.len()).min(src.len());
        dst.extend_from_slice(src.get(..take).unwrap_or(&[]));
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

fn parse_i64_ex(chars: &[u16], flags: u32) -> Option<i64> {
    let mut i = 0usize;
    while chars
        .get(i)
        .is_some_and(|&c| matches!(c, 0x20 | 0x09 | 0x0a | 0x0b | 0x0c | 0x0d))
    {
        i = i.saturating_add(1);
    }
    let mut neg = false;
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
        return any.then_some(acc as i64);
    }
    if chars.get(i) == Some(&(b'-' as u16)) {
        neg = true;
        i = i.saturating_add(1);
    } else if chars.get(i) == Some(&(b'+' as u16)) {
        i = i.saturating_add(1);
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
        .and_then(|u| parse_i64_ex(&u, 0))
        .unwrap_or(0) as i32
}

// Wine: dlls/kernelbase/string.c StrToIntW
#[win32_derive::dllexport]
pub fn StrToIntW(ctx: &mut Context, pszSrc: u32) -> i32 {
    read_w(ctx, pszSrc)
        .and_then(|u| parse_i64_ex(&u, 0))
        .unwrap_or(0) as i32
}

// Wine: dlls/kernelbase/string.c StrToIntExA
#[win32_derive::dllexport]
pub fn StrToIntExA(ctx: &mut Context, pszString: u32, dwFlags: u32, piRet: u32) -> bool {
    let Some(u) = read_a_as_units(ctx, pszString) else {
        return false;
    };
    let Some(v) = parse_i64_ex(&u, dwFlags) else {
        return false;
    };
    if piRet != 0 {
        let _ = crate::guest::write_user(&mut ctx.memory, piRet, &(v as i32).to_le_bytes());
    }
    true
}

// Wine: dlls/kernelbase/string.c StrToIntExW
#[win32_derive::dllexport]
pub fn StrToIntExW(ctx: &mut Context, pszString: u32, dwFlags: u32, piRet: u32) -> bool {
    let Some(u) = read_w(ctx, pszString) else {
        return false;
    };
    let Some(v) = parse_i64_ex(&u, dwFlags) else {
        return false;
    };
    if piRet != 0 {
        let _ = crate::guest::write_user(&mut ctx.memory, piRet, &(v as i32).to_le_bytes());
    }
    true
}

// Wine: dlls/kernelbase/string.c StrToInt64ExA
#[win32_derive::dllexport]
pub fn StrToInt64ExA(ctx: &mut Context, pszString: u32, dwFlags: u32, pllRet: u32) -> bool {
    let Some(u) = read_a_as_units(ctx, pszString) else {
        return false;
    };
    let Some(v) = parse_i64_ex(&u, dwFlags) else {
        return false;
    };
    if pllRet != 0 {
        let _ = crate::guest::write_user(&mut ctx.memory, pllRet, &v.to_le_bytes());
    }
    true
}

// Wine: dlls/kernelbase/string.c StrToInt64ExW
#[win32_derive::dllexport]
pub fn StrToInt64ExW(ctx: &mut Context, pszString: u32, dwFlags: u32, pllRet: u32) -> bool {
    let Some(u) = read_w(ctx, pszString) else {
        return false;
    };
    let Some(v) = parse_i64_ex(&u, dwFlags) else {
        return false;
    };
    if pllRet != 0 {
        let _ = crate::guest::write_user(&mut ctx.memory, pllRet, &v.to_le_bytes());
    }
    true
}

// ---- wnsprintfA/W and wvnsprintfA/W ----

fn format_to_string(ctx: &Context, fmt: &[u16], mut argp: u32, wide_fmt: bool) -> String {
    let mut out = String::new();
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

    while let Some(&ch) = fmt.get(i) {
        i = i.saturating_add(1);
        if ch != b'%' as u16 {
            out.push(char::from_u32(u32::from(ch)).unwrap_or('\u{fffd}'));
            continue;
        }
        if fmt.get(i) == Some(&(b'%' as u16)) {
            out.push('%');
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
        let piece = match spec_ch {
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
                let mag = v.unsigned_abs().to_string();
                let body = if let Some(p) = prec {
                    if p == 0 && v == 0 {
                        String::new()
                    } else if mag.len() < p {
                        format!("{}{mag}", "0".repeat(p.saturating_sub(mag.len())))
                    } else {
                        mag
                    }
                } else {
                    mag
                };
                if !left && zero && prec.is_none() && sign.len().saturating_add(body.len()) < width
                {
                    let pad = width.saturating_sub(sign.len().saturating_add(body.len()));
                    format!("{sign}{}{body}", "0".repeat(pad))
                } else {
                    format!("{sign}{body}")
                }
            }
            'u' => {
                let v: u64 = if is_i64 {
                    next_u64(&mut argp)
                } else if is_short {
                    u64::from(next_u32(&mut argp) as u16)
                } else {
                    u64::from(next_u32(&mut argp))
                };
                let s = if prec == Some(0) && v == 0 {
                    String::new()
                } else {
                    v.to_string()
                };
                if let Some(p) = prec.filter(|&p| s.len() < p) {
                    format!("{}{s}", "0".repeat(p.saturating_sub(s.len())))
                } else {
                    s
                }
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
                let prefix = if alt && v != 0 && spec_ch != 'p' {
                    if upper { "0X" } else { "0x" }
                } else {
                    ""
                };
                let mut body = if spec_ch == 'p' {
                    format!("{v:08X}")
                } else if prec == Some(0) && v == 0 {
                    String::new()
                } else if upper {
                    format!("{v:X}")
                } else {
                    format!("{v:x}")
                };
                if let Some(p) = prec.filter(|&p| body.len() < p) {
                    body = format!("{}{body}", "0".repeat(p.saturating_sub(body.len())));
                }
                if !left
                    && zero
                    && prec.is_none()
                    && prefix.len().saturating_add(body.len()) < width
                {
                    let pad = width.saturating_sub(prefix.len().saturating_add(body.len()));
                    format!("{prefix}{}{body}", "0".repeat(pad))
                } else {
                    format!("{prefix}{body}")
                }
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
                let ch = if wide_char {
                    char::from_u32(v & 0xffff).unwrap_or('\0')
                } else {
                    char::from_u32(u32::from(kernel32::cp1252_to_unicode((v & 0xff) as u8)))
                        .unwrap_or('\0')
                };
                ch.to_string()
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
                let mut s = if ptr == 0 {
                    "(null)".to_string()
                } else if wide_str {
                    String::from_utf16_lossy(&read_w(ctx, ptr).unwrap_or_default())
                } else {
                    let b = read_a(ctx, ptr).unwrap_or_default();
                    let u: Vec<u16> = b.into_iter().map(kernel32::cp1252_to_unicode).collect();
                    String::from_utf16_lossy(&u)
                };
                if let Some(p) = prec {
                    s = s.chars().take(p).collect();
                }
                s
            }
            _ => format!("%{spec_ch}"),
        };
        let char_len = piece.chars().count();
        if char_len < width {
            let pad_ch = if !left && zero && matches!(spec_ch, 'u') && prec.is_none() {
                '0'
            } else {
                ' '
            };
            let pad: String = std::iter::repeat_n(pad_ch, width.saturating_sub(char_len)).collect();
            if left {
                out.push_str(&piece);
                out.push_str(&pad);
            } else {
                out.push_str(&pad);
                out.push_str(&piece);
            }
        } else {
            out.push_str(&piece);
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
    if out == 0 || fmt == 0 || limit <= 0 {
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
    let text = format_to_string(ctx, &fmt_units, argp, wide);
    let max_chars = (limit as usize).saturating_sub(1);
    if wide {
        let mut units: Vec<u16> = text.encode_utf16().collect();
        let truncated = units.len() > max_chars;
        units.truncate(max_chars);
        let written = units.len() as i32;
        units.push(0);
        write_w_units(ctx, out, &units);
        if truncated { -1 } else { written }
    } else {
        let mut bytes: Vec<u8> = text.encode_utf16().map(unicode_to_cp1252).collect();
        let truncated = bytes.len() > max_chars;
        bytes.truncate(max_chars);
        let written = bytes.len() as i32;
        bytes.push(0);
        let _ = crate::guest::write_user(&mut ctx.memory, out, &bytes);
        if truncated { -1 } else { written }
    }
}

/// wvnsprintfA: bounded sprintf into an ANSI buffer using a va_list.
// Wine: dlls/shlwapi/wsprintf.c wvnsprintfA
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
// Wine: dlls/shlwapi/wsprintf.c wvnsprintfW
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
// Wine: dlls/shlwapi/wsprintf.c wnsprintfA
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
// Wine: dlls/shlwapi/wsprintf.c wnsprintfW
#[win32_derive::dllexport]
pub fn wnsprintfW(ctx: &mut Context) -> i32 {
    let sp = ctx.cpu.regs.esp;
    let out = ctx.memory.read::<u32>(sp.wrapping_add(4));
    let limit = ctx.memory.read::<i32>(sp.wrapping_add(8));
    let fmt = ctx.memory.read::<u32>(sp.wrapping_add(12));
    wvnsprintf_impl(ctx, out, limit, fmt, sp.wrapping_add(16), true)
}
